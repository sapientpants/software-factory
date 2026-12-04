//! The sweep for survivors of AG-18, on the host's side of the sandbox: what
//! is left of a stage execution once its instance is gone, which `sf run`
//! looks for when it reaps an activity that a killed `sf run` left live
//! (ORCH-8, step 2 of 8.4).
//!
//! A process survives a stage execution where it belongs to the group that
//! the activity journalled (AG-15), or where its working directory or its
//! executable lies under the run directory. The group is taken only while it
//! is still the journalled one: while the journalled process lives with the
//! start time that the row holds. A group id is free again once the last of
//! its members is gone, and after a reboot every id is, so a group whose
//! journalled process is gone may be another program's. The journalled
//! session is not looked for: the row holds none (AG-15).
//!
//! The table of processes is read from `/proc`, which Linux alone has (4.4).
//! Elsewhere the sweep finds nothing, and the instance's own reap and the
//! shim (AG-16) are what end a worker.

use std::path::{Path, PathBuf};
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, getpgrp, getpid};
use tokio::time::Instant;

use crate::Error;

/// How long the sweep may take to see every process that it killed gone.
pub const KILL_WAIT: Duration = Duration::from_secs(5);

/// The process of a stage execution as its `activities` row journals it
/// (AG-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Journalled {
    /// The process that the stop sequence signals.
    pub pid: u32,
    /// Its group, or the group that the shim reports.
    pub pgid: u32,
    /// The start time of `pid` in clock ticks after the boot, or 0 where it
    /// could not be read.
    pub start_time: u64,
}

/// One process of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    pub pgid: u32,
    /// Field 22 of its `stat`.
    pub start_time: u64,
    /// A zombie has ended and holds nothing; it is no survivor.
    pub zombie: bool,
    pub cwd: Option<PathBuf>,
    pub exe: Option<PathBuf>,
}

/// The start time of `pid` in clock ticks after the boot, field 22 of
/// `/proc/<pid>/stat`, which tells a pid that was used again from the one
/// journalled. Where it cannot be read, 0.
#[must_use]
pub fn start_time(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| parse_stat(&stat))
        .map_or(0, |stat| stat.start_time)
}

/// The fields of a `/proc/<pid>/stat` that the sweep reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub pid: u32,
    pub pgid: u32,
    pub start_time: u64,
    pub zombie: bool,
}

/// Reads a `/proc/<pid>/stat`. The name in parentheses may hold spaces and
/// parentheses; the fields after its last `)` do not.
#[must_use]
pub fn parse_stat(stat: &str) -> Option<Stat> {
    let (head, rest) = stat.rsplit_once(')')?;
    let pid = head.split_once(' ')?.0.trim().parse().ok()?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After the name: 3 the state, 5 the group, 22 the start time.
    Some(Stat {
        pid,
        zombie: *fields.first()? == "Z",
        pgid: fields.get(2)?.parse().ok()?,
        start_time: fields.get(19)?.parse().ok()?,
    })
}

/// The journalled process's group, where `table` shows that it is still the
/// journalled one: the journalled process is there, with the start time that
/// the row holds, and has not ended.
#[must_use]
pub fn trusted(table: &[Entry], journalled: Option<Journalled>) -> Option<Journalled> {
    journalled.filter(|journalled| {
        journalled.start_time != 0
            && table.iter().any(|entry| {
                entry.pid == journalled.pid
                    && entry.start_time == journalled.start_time
                    && !entry.zombie
            })
    })
}

/// The processes of `table` that survive a stage execution in the run
/// directory `under`: the members of `group`, which [`trusted`] gave, and
/// each process whose working directory or executable lies under `under`.
/// Never `own_pid`, a member of `own_group`, init or a zombie.
#[must_use]
pub fn survivors(
    table: &[Entry],
    group: Option<Journalled>,
    under: &Path,
    own_pid: u32,
    own_group: u32,
) -> Vec<u32> {
    let inside = |path: &Option<PathBuf>| path.as_ref().is_some_and(|path| path.starts_with(under));
    table
        .iter()
        .filter(|entry| !entry.zombie && entry.pid > 1)
        .filter(|entry| entry.pid != own_pid && entry.pgid != own_group)
        .filter(|entry| {
            group.is_some_and(|group| entry.pid == group.pid || entry.pgid == group.pgid)
                || inside(&entry.cwd)
                || inside(&entry.exe)
        })
        .map(|entry| entry.pid)
        .collect()
}

/// The processes of this host, where `/proc` lists them. Off Linux no table
/// is read, and the sweep finds nothing.
///
/// # Errors
///
/// Where `/proc` cannot be listed.
pub fn processes() -> Result<Vec<Entry>, Error> {
    #[cfg(target_os = "linux")]
    {
        linux_table()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Vec::new())
    }
}

#[cfg(target_os = "linux")]
fn linux_table() -> Result<Vec<Entry>, Error> {
    use std::os::unix::ffi::OsStrExt as _;

    let entries = std::fs::read_dir("/proc").map_err(Error::Processes)?;
    let mut table = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.as_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let dir = entry.path();
        // A process that ended meanwhile is no entry.
        let Some(stat) = std::fs::read_to_string(dir.join("stat"))
            .ok()
            .and_then(|stat| parse_stat(&stat))
        else {
            continue;
        };
        table.push(Entry {
            pid: stat.pid,
            pgid: stat.pgid,
            start_time: stat.start_time,
            zombie: stat.zombie,
            cwd: std::fs::read_link(dir.join("cwd")).ok(),
            exe: std::fs::read_link(dir.join("exe")).ok(),
        });
    }
    Ok(table)
}

/// The second guard before a kill, apart from [`survivors`], so that no
/// single fault, a mutant of the mutation step among them (DEV-2a), kills
/// every process of the user: `pid` is read again from `/proc`, and it is
/// confirmed only where it is no init, not the sweeper nor of its group, and
/// is of `group` or in `under`. Off Linux nothing is confirmed.
#[must_use]
pub fn confirmed(
    pid: u32,
    group: Option<Journalled>,
    under: &Path,
    own_pid: u32,
    own_group: u32,
) -> bool {
    #[cfg(target_os = "linux")]
    {
        if pid <= 1 || pid == own_pid {
            return false;
        }
        let dir = PathBuf::from(format!("/proc/{pid}"));
        let Some(stat) = std::fs::read_to_string(dir.join("stat"))
            .ok()
            .and_then(|stat| parse_stat(&stat))
        else {
            return false;
        };
        if stat.pgid == own_group {
            return false;
        }
        let of_group = group.is_some_and(|group| pid == group.pid || stat.pgid == group.pgid);
        let in_dir = |name: &str| {
            std::fs::read_link(dir.join(name)).is_ok_and(|path| path.starts_with(under))
        };
        of_group || in_dir("cwd") || in_dir("exe")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, group, under, own_pid, own_group);
        false
    }
}

/// Kills, with SIGKILL, every process that survives the stage execution of
/// `journalled` in the run directory `under`, again until none is left, for
/// at most [`KILL_WAIT`]. Whether the group is the journalled one is decided
/// once, before the first kill. It returns the survivors that it killed.
///
/// # Errors
///
/// [`Error::Survivors`] where some are left at the end, or
/// [`Error::Processes`] where the table cannot be read.
pub async fn sweep(journalled: Option<Journalled>, under: &Path) -> Result<Vec<u32>, Error> {
    let own_pid = getpid().as_raw().unsigned_abs();
    let own_group = getpgrp().as_raw().unsigned_abs();
    let table = processes()?;
    // The group is decided once: the kill ends the journalled process.
    let group = trusted(&table, journalled);
    let found = |table: &[Entry]| survivors(table, group, under, own_pid, own_group);
    let mut killed: Vec<u32> = Vec::new();
    let deadline = Instant::now() + KILL_WAIT;
    let mut live = found(&table);
    loop {
        if live.is_empty() {
            return Ok(killed);
        }
        if Instant::now() >= deadline {
            return Err(Error::Survivors(live));
        }
        for pid in &live {
            if !confirmed(*pid, group, under, own_pid, own_group) {
                continue;
            }
            if let Ok(raw) = i32::try_from(*pid) {
                // One that has ended meanwhile is no failure.
                let _ = kill(Pid::from_raw(raw), Signal::SIGKILL);
            }
            if !killed.contains(pid) {
                killed.push(*pid);
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        // The journalled process is gone by now; the group stays trusted, so
        // that a member that outlives one pass is killed in the next.
        live = found(&processes()?);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: u32, pgid: u32, start_time: u64) -> Entry {
        Entry {
            pid,
            pgid,
            start_time,
            zombie: false,
            cwd: Some("/home/someone".into()),
            exe: Some("/usr/bin/thing".into()),
        }
    }

    const UNDER: &str = "/data/runs/0190";

    #[test]
    fn the_stat_is_read_whatever_the_name_holds() {
        let stat = "42 (a (b) c) S 1 40 41 0 -1 4194304 10 0 0 0 1 2 0 0 20 0 1 0 98765 1000 \
                    100 18446744073709551615";
        assert_eq!(
            parse_stat(stat),
            Some(Stat {
                pid: 42,
                pgid: 40,
                start_time: 98_765,
                zombie: false
            })
        );
        let zombie = "7 (x) Z 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0";
        assert!(parse_stat(zombie).is_some_and(|stat| stat.zombie));
        assert_eq!(parse_stat("42 (x) S"), None);
        assert_eq!(parse_stat("no stat"), None);
    }

    #[test]
    fn a_process_that_is_not_there_has_no_start_time() {
        assert_eq!(start_time(u32::MAX), 0);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_start_time_of_this_process_is_read_from_proc() {
        assert!(start_time(std::process::id()) > 1);
    }

    #[test]
    fn the_group_is_taken_while_its_journalled_process_lives() {
        let journalled = Journalled {
            pid: 100,
            pgid: 100,
            start_time: 5,
        };
        let table = [entry(100, 100, 5), entry(101, 100, 6), entry(200, 200, 1)];
        let group = trusted(&table, Some(journalled));
        assert_eq!(group, Some(journalled));
        assert_eq!(
            survivors(&table, group, Path::new(UNDER), 1_000, 1_000),
            [100, 101]
        );
    }

    #[test]
    fn a_group_whose_journalled_process_is_gone_or_another_is_not_taken() {
        let journalled = Journalled {
            pid: 100,
            pgid: 100,
            start_time: 5,
        };
        // The pid was used again, by a process that started later.
        let reused = [entry(100, 100, 9), entry(101, 100, 9)];
        assert_eq!(trusted(&reused, Some(journalled)), None);
        // The journalled process is gone, and the group id is another's.
        let gone = [entry(101, 100, 9)];
        assert_eq!(trusted(&gone, Some(journalled)), None);
        // It has ended.
        let mut ended = entry(100, 100, 5);
        ended.zombie = true;
        assert_eq!(trusted(&[ended], Some(journalled)), None);
        // A start time that was not read proves nothing.
        let unread = Journalled {
            start_time: 0,
            ..journalled
        };
        assert_eq!(trusted(&[entry(100, 100, 0)], Some(unread)), None);
        assert_eq!(trusted(&[entry(100, 100, 5)], None), None);
        // Without the group, its members survive only in the directory.
        assert_eq!(
            survivors(&reused, None, Path::new(UNDER), 1_000, 1_000),
            [] as [u32; 0]
        );
    }

    #[test]
    fn a_process_in_the_run_directory_survives_whatever_its_group() {
        let mut by_cwd = entry(300, 300, 1);
        by_cwd.cwd = Some(format!("{UNDER}/workspace/src").into());
        let mut by_exe = entry(301, 301, 1);
        by_exe.exe = Some(format!("{UNDER}/workspace/target/debug/x").into());
        let mut beside = entry(302, 302, 1);
        beside.cwd = Some("/data/runs/01900".into());
        let mut zombie = entry(303, 303, 1);
        zombie.cwd = by_cwd.cwd.clone();
        zombie.zombie = true;
        let table = [by_cwd, by_exe, beside, zombie];
        assert_eq!(
            survivors(&table, None, Path::new(UNDER), 1_000, 1_000),
            [300, 301]
        );
    }

    #[test]
    fn the_sweeper_and_its_own_group_and_init_are_never_survivors() {
        let mut own = entry(1_000, 900, 1);
        own.cwd = Some(UNDER.into());
        let mut grouped = entry(1_001, 900, 1);
        grouped.cwd = Some(UNDER.into());
        let mut init = entry(1, 1, 1);
        init.cwd = Some(UNDER.into());
        let journalled = Journalled {
            pid: 1_001,
            pgid: 900,
            start_time: 1,
        };
        let table = [own, grouped, init];
        assert_eq!(
            survivors(&table, Some(journalled), Path::new(UNDER), 1_000, 900),
            [] as [u32; 0]
        );
    }
}
