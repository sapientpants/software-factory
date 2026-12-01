//! The fake agent (19.4): a program that replays a scripted stream and
//! misbehaves on demand, and the driver that starts it in the place of the
//! agent CLI.
//!
//! Its arguments are the file of its script and a file to which it appends
//! the pid of each of its processes, a line each. Each line of the script is
//! written to stdout as it stands, so that a recorded stream is a script,
//! but for a line that is one of these:
//!
//! - `!message` waits for a line on stdin and writes it to stdout.
//! - `!interrupt` waits for a SIGINT, which a script that holds this line
//!   does not end at.
//! - `!ignore-interrupt` ignores SIGINT from there on.
//! - `!long <bytes>` writes a line of that many bytes.
//! - `!flood` writes lines without end.
//! - `!loop <period>` writes tool calls without end, each with its result.
//!   A call has an id of its own, and the name and the arguments of the call
//!   that many before it.
//! - `!pause <milliseconds>` waits before the next line.
//! - `!garbage` writes a line that is no UTF-8.
//! - `!grandchild` starts a process in a session of its own (`setsid`), which
//!   holds stdout and outlives the fake agent.
//! - `!stderr <text>` writes a line to stderr.
//! - `!hang` does nothing more, and does not read stdin.
//! - `!exit <code>` exits.
//!
//! At the end of the script it waits for the end of stdin and exits with 0,
//! as the agent CLI does with stream-JSON input (P-26).

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use factory_agent::driver::{AgentDriver, Capabilities, Error, SessionHandle, SessionSpec};
use factory_proc::StopTimes;
use factory_sandbox::{BoxFuture, ExecSpec, SandboxInstance};
use nix::sys::signal::{SigHandler, SigSet, Signal, signal};
use nix::unistd::{ForkResult, fork, setsid};
use serde_json::json;

/// How long a process that hangs lives, so that a test that fails leaves
/// none for good.
const HANG: Duration = Duration::from_secs(60);

/// The exit code of a fake agent that cannot run its script.
pub const FAILED: u8 = 2;

/// The driver of the fake agent.
#[derive(Debug, Clone)]
pub struct FakeAgent {
    /// The program, as the worker sees it: the binary `fake-agent`, or one
    /// that calls [`main`].
    pub program: PathBuf,
    /// The file of the script, as the worker sees it.
    pub script: PathBuf,
    /// The file of the pids, as the worker sees it.
    pub pids: PathBuf,
    /// The times of the stop sequence.
    pub times: StopTimes,
}

impl AgentDriver for FakeAgent {
    /// What a script can play: the fake agent itself resumes nothing and
    /// holds itself to no cap.
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: false,
            interrupt: true,
            structured_output: true,
            budget_cap: false,
            reports_cost: true,
        }
    }

    fn start<'a>(
        &'a self,
        spec: &'a SessionSpec,
        sandbox: &'a dyn SandboxInstance,
    ) -> BoxFuture<'a, Result<SessionHandle<'a>, Error>> {
        Box::pin(async move {
            let mut exec = ExecSpec::new(&self.program, [&self.script, &self.pids], &spec.cwd);
            for (key, value) in &spec.env {
                exec = exec.with_env(key, value);
            }
            SessionHandle::start(&exec, spec, self.times, sandbox).await
        })
    }
}

/// Runs the fake agent with `args`, the two files. The process has one
/// thread, since `!grandchild` forks it.
pub fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args: Vec<PathBuf> = args.into_iter().map(PathBuf::from).collect();
    let [script, pids] = &args[..] else {
        eprintln!("usage: fake-agent <script> <pids>");
        return ExitCode::from(FAILED);
    };
    run(script, pids).unwrap_or_else(|error| {
        eprintln!("fake-agent: {error}");
        ExitCode::from(FAILED)
    })
}

fn run(script: &Path, pids: &Path) -> std::io::Result<ExitCode> {
    let script = std::fs::read_to_string(script)?;
    let mut interrupt = SigSet::empty();
    interrupt.add(Signal::SIGINT);
    if script.lines().any(|line| line == "!interrupt") {
        // Blocked from the start, so that one that comes early is waited for
        // too.
        interrupt.thread_block()?;
    }
    append_pid(pids)?;
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    for line in script.lines() {
        let (word, argument) = line.split_once(' ').unwrap_or((line, ""));
        let number = || argument.parse::<usize>().map_err(std::io::Error::other);
        match word {
            "!message" => {
                let mut message = String::new();
                stdin.read_line(&mut message)?;
                stdout.write_all(message.as_bytes())?;
            }
            "!interrupt" => {
                interrupt.wait()?;
            }
            "!ignore-interrupt" => {
                // SAFETY: no handler is installed: the signal is ignored.
                unsafe { signal(Signal::SIGINT, SigHandler::SigIgn) }?;
            }
            "!long" => {
                stdout.write_all(&vec![b'x'; number()?])?;
                stdout.write_all(b"\n")?;
            }
            "!flood" => loop {
                stdout.write_all(b"flood\n")?;
            },
            "!loop" => tool_calls(&mut stdout, number()?)?,
            "!pause" => {
                let pause = number()?.try_into().map_err(std::io::Error::other)?;
                std::thread::sleep(Duration::from_millis(pause));
            }
            "!garbage" => stdout.write_all(b"\xff\xfe\n")?,
            "!grandchild" => grandchild(pids)?,
            "!stderr" => eprintln!("{argument}"),
            "!hang" => std::thread::sleep(HANG),
            "!exit" => {
                return u8::try_from(number()?)
                    .map(ExitCode::from)
                    .map_err(std::io::Error::other);
            }
            _ => writeln!(stdout, "{line}")?,
        }
        stdout.flush()?;
    }
    stdin.read_to_end(&mut Vec::new())?;
    Ok(ExitCode::SUCCESS)
}

/// Writes the tool calls of `!loop`, each in the shapes of P-26.
fn tool_calls(stdout: &mut impl std::io::Write, period: usize) -> std::io::Result<()> {
    for call in 0_usize.. {
        let id = format!("toolu_{call}");
        let step = call
            .checked_rem(period)
            .ok_or_else(|| std::io::Error::other("a loop has a period"))?;
        let block = json!({
            "type": "tool_use", "id": id, "name": "Bash",
            "input": {"command": format!("step {step}")},
        });
        let result = json!({"type": "tool_result", "tool_use_id": id, "content": ""});
        for (kind, block) in [("assistant", block), ("user", result)] {
            writeln!(
                stdout,
                "{}",
                json!({"type": kind, "message": {"content": [block]}})
            )?;
        }
        stdout.flush()?;
    }
    Ok(())
}

/// Starts a process in a session of its own that does nothing, and returns
/// once it is in that session and its pid is in `pids`.
fn grandchild(pids: &Path) -> std::io::Result<()> {
    let (mut reader, writer) = std::io::pipe()?;
    // SAFETY: the process has one thread (`main`), so the child may go on as
    // any process does.
    match unsafe { fork() }? {
        ForkResult::Parent { .. } => {
            drop(writer);
            reader.read_to_end(&mut Vec::new())?;
            Ok(())
        }
        ForkResult::Child => {
            drop(reader);
            let started = setsid()
                .map_err(std::io::Error::from)
                .and_then(|_| append_pid(pids));
            drop(writer);
            if started.is_ok() {
                std::thread::sleep(HANG);
            }
            std::process::exit(0)
        }
    }
}

/// Appends the pid of this process to the file at `path`.
fn append_pid(path: &Path) -> std::io::Result<()> {
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(format!("{}\n", std::process::id()).as_bytes())
}
