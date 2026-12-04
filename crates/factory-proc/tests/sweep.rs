//! The sweep for survivors of SPEC AG-18, against processes of this host.

mod common;

use std::path::PathBuf;

use common::within;

use factory_proc::sweep;

/// A directory of its own for the test `name`, standing in for a run
/// directory.
fn run_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-sweep-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("workspace")).unwrap_or_else(|error| panic!("{error}"));
    dir
}

#[test]
fn a_sweep_of_a_directory_that_nothing_runs_in_kills_nothing() {
    within(async {
        let dir = run_dir("empty");
        let killed = sweep::sweep(None, &dir)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(killed, [] as [u32; 0]);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// Off Linux the sweep reads no table of processes (4.4).
#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;

    use super::{run_dir, sweep, within};
    use crate::common::{sh, spawn};
    use factory_proc::sweep::Journalled;

    #[test]
    fn a_process_whose_directory_is_in_the_run_directory_is_killed() {
        within(async {
            let dir = run_dir("cwd");
            let mut command = sh("exec sleep 30");
            command.current_dir(dir.join("workspace"));
            let mut process = spawn(&mut command).await;
            let killed = sweep::sweep(None, &dir)
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(killed, [process.id()]);
            let status = process
                .wait()
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert!(!status.success(), "{status}");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn the_journalled_group_is_killed_while_its_process_lives() {
        within(async {
            let dir = run_dir("group");
            // Elsewhere than the run directory: the group alone names it.
            let mut command = sh("sleep 30 & wait");
            command.current_dir("/");
            let mut process = spawn(&mut command).await;
            let journalled = Journalled {
                pid: process.id(),
                pgid: process.group(),
                start_time: sweep::start_time(process.id()),
            };
            assert!(journalled.start_time > 0);
            // A start time that is not the journalled one names another process.
            let other = Journalled {
                start_time: journalled.start_time + 1,
                ..journalled
            };
            assert_eq!(
                sweep::sweep(Some(other), &dir)
                    .await
                    .unwrap_or_else(|error| panic!("{error}")),
                [] as [u32; 0]
            );
            let killed = sweep::sweep(Some(journalled), &dir)
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert!(killed.contains(&process.id()), "{killed:?}");
            // The shell and its `sleep`.
            assert_eq!(killed.len(), 2, "{killed:?}");
            let status = process
                .wait()
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert!(!status.success(), "{status}");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn a_kill_is_confirmed_only_for_a_process_of_the_group_or_the_directory() {
        within(async {
            let dir = run_dir("confirmed");
            let elsewhere = run_dir("confirmed-elsewhere");
            let own = std::process::id();
            let own_group = nix::unistd::getpgrp().as_raw().unsigned_abs();
            let mut command = sh("exec sleep 30");
            command.current_dir(dir.join("workspace"));
            let mut process = spawn(&mut command).await;
            let pid = process.id();
            let group = |pid, pgid| {
                Some(Journalled {
                    pid,
                    pgid,
                    start_time: 1,
                })
            };
            // By its directory, and by its group or its pid.
            assert!(sweep::confirmed(pid, None, &dir, own, own_group));
            assert!(!sweep::confirmed(pid, None, &elsewhere, own, own_group));
            assert!(sweep::confirmed(
                pid,
                group(0, pid),
                &elsewhere,
                own,
                own_group
            ));
            assert!(sweep::confirmed(
                pid,
                group(pid, 0),
                &elsewhere,
                own,
                own_group
            ));
            assert!(!sweep::confirmed(
                pid,
                group(0, 0),
                &elsewhere,
                own,
                own_group
            ));
            // Never the sweeper, its group, init, or a process that is gone.
            assert!(!sweep::confirmed(pid, None, &dir, pid, own_group));
            assert!(!sweep::confirmed(pid, None, &dir, own, pid));
            assert!(!sweep::confirmed(
                1,
                group(1, 1),
                Path::new("/"),
                own,
                own_group
            ));
            assert!(!sweep::confirmed(
                u32::MAX,
                None,
                Path::new("/"),
                own,
                own_group
            ));
            drop(
                process
                    .stop(factory_proc::StopTimes::AG_12, |_| false)
                    .await,
            );
            // By its executable, wherever it runs.
            let program = dir.join("sleep");
            std::fs::copy("/bin/sleep", &program).unwrap_or_else(|error| panic!("{error}"));
            let mut command = factory_proc::Command::new(&program);
            command.arg("30").current_dir("/");
            let mut process = spawn(&mut command).await;
            assert!(sweep::confirmed(process.id(), None, &dir, own, own_group));
            assert!(!sweep::confirmed(
                process.id(),
                None,
                &elsewhere,
                own,
                own_group
            ));
            drop(
                process
                    .stop(factory_proc::StopTimes::AG_12, |_| false)
                    .await,
            );
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_dir_all(&elsewhere);
        });
    }
}
