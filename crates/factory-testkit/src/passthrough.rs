//! A sandbox instance of level `none`, for the fake agent alone (13.3).

use std::path::{Path, PathBuf};
use std::time::Duration;

use factory_core::engine::RunId;
use factory_proc::Command;
use factory_sandbox::{BoxFuture, Error, ExecSpec, Level, SandboxInstance, SandboxRecord};
use nix::errno::Errno;
use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, getpid};

/// How long a killed process may take to be gone: one whose parent died is
/// reaped by the system's init.
const GONE: Duration = Duration::from_secs(5);

/// An instance that runs each command on the host as its spec says, with the
/// spec's environment alone. It knows its processes by the file to which the
/// fake agent appends their pids, where an instance of a level that isolates
/// processes knows them by its namespace.
#[derive(Debug)]
pub struct Passthrough {
    pids: PathBuf,
}

impl Passthrough {
    /// An instance of the fake agent whose file of pids is `pids`, on the
    /// host.
    #[must_use]
    pub fn new(pids: &Path) -> Self {
        Self {
            pids: pids.to_owned(),
        }
    }

    /// The processes in the file that are there. It need not exist.
    ///
    /// # Errors
    ///
    /// Where the file holds what is no pid of another process, so that no
    /// other process is signalled.
    pub fn live(&self) -> Result<Vec<i32>, Error> {
        let mut live = Vec::new();
        for line in std::fs::read_to_string(&self.pids)
            .unwrap_or_default()
            .lines()
        {
            let pid = line
                .parse()
                .ok()
                .filter(|pid| *pid > 1 && *pid != getpid().as_raw())
                .ok_or_else(|| Error::Host {
                    what: "read the pids of the fake agent".to_owned(),
                    source: std::io::Error::other(format!("`{line}` is none")),
                })?;
            if kill(Pid::from_raw(pid), None) != Err(Errno::ESRCH) {
                live.push(pid);
            }
        }
        Ok(live)
    }
}

/// Whether the process `pid` may be killed by the process `own`. A negative
/// pid names a group, and -1 every process that the caller may signal; 0 is
/// the caller's own group, and 1 is init. This is the second guard behind
/// that of [`Passthrough::live`], so that no single fault, a mutant of the
/// mutation step among them (DEV-2a), kills every process of the user.
fn killable(pid: i32, own: i32) -> bool {
    pid > 1 && pid != own
}

impl SandboxInstance for Passthrough {
    /// Its temporary directory is none: the file of the pids, which names
    /// its processes, stands in its place, and no run is named.
    fn record(&self) -> SandboxRecord {
        SandboxRecord {
            run: RunId(0),
            level: Level::None,
            tmp: self.pids.clone(),
        }
    }

    fn command(&self, spec: &ExecSpec) -> Result<Command, Error> {
        let mut command = Command::new(&spec.program);
        command.args(&spec.args).current_dir(&spec.dir);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        Ok(command)
    }

    fn kill_all(&self) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async {
            for pid in self.live()? {
                if !killable(pid, getpid().as_raw()) {
                    return Err(Error::Survivors(vec![pid]));
                }
                // One that has ended meanwhile is no error.
                let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
            }
            let gone = async {
                while !self.live()?.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Ok(())
            };
            match tokio::time::timeout(GONE, gone).await {
                Ok(outcome) => outcome,
                Err(_) => Err(Error::Survivors(self.live()?)),
            }
        })
    }

    fn destroy(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>> {
        Box::pin(async move { self.kill_all().await })
    }
}

#[cfg(test)]
mod tests {
    use super::killable;

    // No test gives `kill_all` such a pid: it would be killed where the
    // guards fail.
    #[test]
    fn a_pid_that_is_no_other_process_is_not_killed() {
        for (pid, expected) in [
            (i32::MIN, false),
            (-2, false),
            (-1, false),
            (0, false),
            (1, false),
            (500, false),
            (2, true),
            (501, true),
        ] {
            assert_eq!(killable(pid, 500), expected, "{pid}");
        }
    }
}
