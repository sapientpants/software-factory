//! The commands that a stage execution runs in its instance: the setup
//! commands of every activity that builds (WS-4), and the verify commands
//! (11.2). Each runs with `/bin/sh -c` in the working directory of the
//! instance, with its stdout and its stderr in a log of the host's, under a
//! deadline, and the stop sequence of AG-12 ends it at the deadline or at a
//! shutdown (19.3). Whatever a command left in the instance is killed before
//! the next one starts (AG-18).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use factory_proc::{Line, Process, StopTimes};
use factory_sandbox::{ExecSpec, SandboxInstance};
use tokio::io::AsyncWriteExt as _;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::sandbox_exec::WORK;

/// How one command ended.
pub(super) enum Ended {
    /// It exited by itself, with this status.
    Exited(ExitStatus),
    /// It ran into its deadline, and the stop sequence ended it with this
    /// status.
    TimedOut(ExitStatus),
    /// SIGINT or SIGTERM reached `sf run`, and the stop sequence ended it.
    Interrupted,
}

/// Runs `command` in `instance` with `env`, with its output appended to
/// `file`, the log at `log`, until it exits, `deadline` passes or `shutdown`
/// is cancelled; then kills what it left in the instance. `first` is given
/// the process once it is spawned.
///
/// # Errors
///
/// Where the command cannot start, its output cannot be read or written, or
/// the instance cannot be swept.
pub(super) async fn run(
    instance: &dyn SandboxInstance,
    (command, env): (&str, &[(OsString, OsString)]),
    (file, log): (&mut tokio::fs::File, &Path),
    deadline: Instant,
    shutdown: &CancellationToken,
    first: &mut impl FnMut(&Process) -> Result<(), String>,
) -> Result<Ended, String> {
    let written = |error: std::io::Error| format!("cannot write {}: {error}", log.display());
    let mut exec = ExecSpec::new("/bin/sh", ["-c", command], WORK);
    exec.env = env.to_vec();
    let mut spawn = instance.command(&exec).map_err(|error| error.to_string())?;
    spawn.raw_stdout();
    let stderr = file.try_clone().await.map_err(written)?;
    let mut process = spawn
        .spawn(stderr)
        .await
        .map_err(|error| format!("the command `{command}` cannot start: {error}"))?;
    first(&process)?;
    let ended = loop {
        tokio::select! {
            biased;
            () = shutdown.cancelled() => {
                stop(&mut process, file, log).await?;
                break Ended::Interrupted;
            }
            line = process.next_line() => match line.map_err(|error| error.to_string())? {
                Some(Line::Bytes(bytes)) => file.write_all(&bytes).await.map_err(written)?,
                Some(_) => {}
                None => break Ended::Exited(process.wait().await.map_err(|error| error.to_string())?),
            },
            () = tokio::time::sleep_until(deadline) => {
                break Ended::TimedOut(stop(&mut process, file, log).await?);
            }
        }
    };
    file.flush().await.map_err(written)?;
    // AG-18: a process that the command left is killed before the next
    // command, or the session, starts.
    instance
        .kill_all()
        .await
        .map_err(|error| format!("the sweep after `{command}` failed: {error}"))?;
    Ok(ended)
}

/// Stops `process` by the stop sequence of AG-12, with what it wrote
/// meanwhile appended to `file`.
async fn stop(
    process: &mut Process,
    file: &mut tokio::fs::File,
    log: &Path,
) -> Result<ExitStatus, String> {
    let stopped = process
        .stop(StopTimes::AG_12, |_| false)
        .await
        .map_err(|error| error.to_string())?;
    for line in stopped.lines {
        if let Line::Bytes(bytes) = line {
            file.write_all(&bytes)
                .await
                .map_err(|error| format!("cannot write {}: {error}", log.display()))?;
        }
    }
    Ok(stopped.status)
}

/// The setup commands of an activity (WS-4).
pub(super) struct Setup<'a> {
    pub(super) commands: &'a [String],
    /// The timeout of the setup step, which bounds the commands together.
    pub(super) timeout: Duration,
    pub(super) env: &'a [(OsString, OsString)],
    /// The log of the setup step.
    pub(super) log: PathBuf,
}

/// How the setup step ended.
pub(super) enum SetupEnded {
    Done,
    /// The first that failed, with how it failed and the log (WS-4).
    Failed((String, String, PathBuf)),
    /// SIGINT or SIGTERM stopped one by the stop sequence, or came before
    /// one started (19.3).
    Interrupted,
}

/// Runs the setup commands one after another under the setup timeout, each
/// with its output in the log of the setup, until one fails or a shutdown
/// comes.
///
/// # Errors
///
/// As [`run`], and where the log cannot be created.
pub(super) async fn setup(
    setup: &Setup<'_>,
    instance: &dyn SandboxInstance,
    shutdown: &CancellationToken,
    first: &mut impl FnMut(&Process) -> Result<(), String>,
) -> Result<SetupEnded, String> {
    if setup.commands.is_empty() {
        return Ok(SetupEnded::Done);
    }
    let log = &setup.log;
    let deadline = Instant::now() + setup.timeout;
    let mut file = tokio::fs::File::create(log)
        .await
        .map_err(|error| format!("cannot create {}: {error}", log.display()))?;
    for command in setup.commands {
        if shutdown.is_cancelled() {
            return Ok(SetupEnded::Interrupted);
        }
        let ended = run(
            instance,
            (command, setup.env),
            (&mut file, log),
            deadline,
            shutdown,
            first,
        )
        .await?;
        let failed = match ended {
            Ended::Interrupted => return Ok(SetupEnded::Interrupted),
            Ended::TimedOut(_) => format!(
                "it ran into the setup timeout of {} s",
                setup.timeout.as_secs()
            ),
            Ended::Exited(status) if status.success() => continue,
            Ended::Exited(status) => format!("it exited with {status}"),
        };
        return Ok(SetupEnded::Failed((command.clone(), failed, log.clone())));
    }
    Ok(SetupEnded::Done)
}
