//! The driver interface of 10.1, and the session that a driver starts: its
//! stream is recorded and read line by line (AG-6), and it is ended by the
//! stop sequence (AG-12), with no process left in its sandbox instance.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use factory_core::policy::Model;
use factory_proc::{Line, Process, StopTimes, StoppedBy};
use factory_sandbox::{BoxFuture, ExecSpec, SandboxInstance};
use serde_json::Value;

use crate::event::{AgentEvent, Reader, ResultMessage};
use crate::record::Record;
use crate::session::{Caps, SessionId};
use crate::stream::user_message;

/// The longest line of a stream, in bytes: a longer one fails the session
/// (AG-6).
pub const MAX_LINE: usize = 10 * 1024 * 1024;

/// A driver of one agent CLI (10.1).
pub trait AgentDriver: Send + Sync {
    /// What its CLI can do.
    fn capabilities(&self) -> Capabilities;

    /// Starts the session of `spec` in `sandbox`.
    fn start<'a>(
        &'a self,
        spec: &'a SessionSpec,
        sandbox: &'a dyn SandboxInstance,
    ) -> BoxFuture<'a, Result<SessionHandle<'a>, Error>>;
}

/// What the CLI of a driver can do (10.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// It resumes a session (AG-9).
    pub resume: bool,
    /// It answers an interrupt with its result message (AG-12).
    pub interrupt: bool,
    /// It holds its result to a schema (AG-6).
    pub structured_output: bool,
    /// It has a cap of dollars of its own (AG-14).
    pub budget_cap: bool,
    /// It reports the dollars of a session (BUD-4).
    pub reports_cost: bool,
}

/// The role of a session (10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The planner.
    Planner,
    /// The test author.
    TestAuthor,
    /// The implementer.
    Implementer,
    /// The reviewer.
    Reviewer,
}

/// The limits of a session (section 14, 8.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Its turns.
    pub turns: u32,
    /// Its dollars.
    pub usd: f64,
    /// Its wall clock.
    pub wall_clock: Duration,
    /// The time without an event.
    pub idle: Duration,
    /// The time of one tool call.
    pub tool_call: Duration,
}

impl Limits {
    /// The caps that the CLI is given: the limits themselves, so that the
    /// control plane stops a session first, at its threshold (AG-14, BUD-1).
    #[must_use]
    pub const fn caps(&self) -> Caps {
        Caps {
            turns: self.turns,
            usd: self.usd,
        }
    }
}

/// The files of the run directory that a session is recorded in, on the
/// host. No worker sees either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logs {
    /// `events.jsonl`, which the session is appended to (AG-6).
    pub events: PathBuf,
    /// The log file of the session's stderr (AG-13), which is created anew.
    pub stderr: PathBuf,
}

/// A session to start (10.1). It has no debug form, since its environment
/// holds the model credential (13.5).
#[derive(Clone)]
pub struct SessionSpec {
    /// Its id.
    pub session_id: SessionId,
    /// Its role.
    pub role: Role,
    /// Its working directory, as the worker sees it.
    pub cwd: PathBuf,
    /// The text of its system prompt file (10.4).
    pub system_prompt: String,
    /// Its one message.
    pub prompt: String,
    /// The schema of its result (10.5).
    pub result_schema: Value,
    /// The tools that it has, and no other (AG-22).
    pub tools: Vec<String>,
    /// Its model and effort.
    pub model: Model,
    /// Its limits.
    pub limits: Limits,
    /// Its environment, of the allowlist of AG-11.
    pub env: BTreeMap<String, String>,
    /// Where it is recorded.
    pub logs: Logs,
}

/// How a session ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// With the structured result of its final `result` line (AG-6), which
    /// its schema is yet to be checked against (10.5).
    Completed(Value),
    /// At a cap of the CLI's own, which is a Budget failure (AG-14).
    Capped(Cap),
    /// Without a structured result, which is an agent failure (8.6).
    Failed(Failure),
    /// The caller stopped it.
    Stopped(Stop),
}

/// A cap of the CLI's own (AG-14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// `--max-turns`.
    Turns,
    /// `--max-budget-usd`.
    Budget,
}

/// Why a session has no structured result.
///
/// Its text is the failure summary of the handoff (ORCH-10).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// Its output ended without a `result` line.
    #[error("its output ended without a `result` line")]
    NoResult,
    /// Its final `result` line is no success: the subtype is another than
    /// `success`, or `is_error` is not false.
    #[error("its `result` line is an error, of subtype `{subtype}`")]
    Error {
        /// The line's subtype.
        subtype: String,
    },
    /// Its final `result` line is a success without a structured result.
    #[error("its `result` line has no structured result")]
    NoStructuredOutput,
    /// It wrote a line over [`MAX_LINE`].
    #[error("it wrote a line over {MAX_LINE} bytes")]
    LineTooLong,
    /// It wrote a line that is no UTF-8, whose bytes are not kept.
    #[error("it wrote a line that is no UTF-8")]
    NotUtf8,
}

/// How the caller stopped a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// By [`SessionHandle::interrupt`].
    Interrupted,
    /// By [`SessionHandle::kill`].
    Killed,
}

/// What [`SessionHandle::wait`] gives of an ended session.
#[derive(Debug)]
pub struct SessionOutcome {
    /// How it ended.
    pub outcome: Outcome,
    /// Its final `result` line, whatever the outcome: a session that was
    /// interrupted can have one, with its dollars (BUD-4).
    pub result: Option<ResultMessage>,
    /// The step of the stop sequence after which the CLI had exited.
    pub by: StoppedBy,
    /// The exit status of what the sandbox started.
    pub status: ExitStatus,
    /// The chain digest of its record (ORCH-4).
    pub chain_digest: String,
    /// The `capabilities` of its first `system/init` line, where it had one:
    /// what the CLI says it can do (AG-5).
    pub capabilities: Option<Vec<String>>,
}

/// Why a session could not be started, read or ended. None is a failure of
/// the agent.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The session's effort is none that the CLI knows (AG-1).
    #[error("the agent CLI knows no effort {effort:?}; it knows {}", .known.join(", "))]
    Effort {
        /// The effort of the session's model.
        effort: String,
        /// The efforts that the CLI knows.
        known: &'static [&'static str],
    },
    /// A log of the session cannot be opened or written.
    #[error("cannot write {}: {source}", .file.display())]
    Log {
        /// The file.
        file: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// The CLI could not be started, read or stopped.
    #[error(transparent)]
    Process(#[from] factory_proc::Error),
    /// The sandbox instance failed.
    #[error(transparent)]
    Sandbox(#[from] factory_sandbox::Error),
}

/// A started session, which its caller drives: nothing is read of it but in
/// [`SessionHandle::next_event`] and [`SessionHandle::wait`].
///
/// [`SessionHandle::wait`] alone leaves no process behind. A handle that is
/// dropped kills the group of what it started, and what left that group ends
/// with the sandbox instance.
pub struct SessionHandle<'a> {
    process: Process,
    sandbox: &'a dyn SandboxInstance,
    times: StopTimes,
    reading: Reading,
}

impl<'a> SessionHandle<'a> {
    /// Starts `exec`, the CLI of a driver, as the session of `spec` in
    /// `sandbox`, and gives it the prompt as its one message. The message is
    /// written while the stream is read. Stdin stays open until the stop
    /// sequence, whose times are `times`, closes it.
    ///
    /// # Errors
    ///
    /// Where a log cannot be opened, or the CLI does not start.
    pub async fn start(
        exec: &ExecSpec,
        spec: &SessionSpec,
        times: StopTimes,
        sandbox: &'a dyn SandboxInstance,
    ) -> Result<Self, Error> {
        let Logs { events, stderr } = &spec.logs;
        let log = |file: &PathBuf, source| Error::Log {
            file: file.clone(),
            source,
        };
        let record = Record::open(events, spec.session_id).map_err(|error| log(events, error))?;
        let stderr = tokio::fs::File::create(stderr)
            .await
            .map_err(|error| log(stderr, error))?;
        let mut command = sandbox.command(exec)?;
        command.stdin_piped().max_line_length(MAX_LINE);
        let mut process = command.spawn(stderr).await?;
        process.queue_input(user_message(&spec.prompt).as_bytes());
        Ok(Self {
            process,
            sandbox,
            times,
            reading: Reading {
                file: events.clone(),
                record,
                reader: Reader::default(),
                events: VecDeque::new(),
                result: None,
                capabilities: None,
                end: None,
            },
        })
    }

    /// The process that was started, whose pid and group are journalled
    /// (AG-15).
    #[must_use]
    pub fn process(&self) -> &Process {
        &self.process
    }

    /// The next event, or none once the session is to be ended, which
    /// [`SessionHandle::wait`] then does: after a `result` line, after the
    /// end of the output, after a failure, and after an interrupt or a kill.
    /// A caller may drop the future at a deadline and lose no event. A timeout
    /// does not end it where an event is ready, so a caller checks its
    /// deadlines between the events too.
    pub async fn next_event(&mut self) -> Option<AgentEvent> {
        loop {
            if let Some(event) = self.reading.events.pop_front() {
                return Some(event);
            }
            if self.reading.end.is_some() {
                return None;
            }
            match self.process.next_line().await {
                Ok(Some(line)) => {
                    self.reading.record_and_read(line);
                }
                Ok(None) => self.reading.end = Some(End::Output),
                Err(error) => self.reading.end = Some(End::Broken(error.into())),
            }
        }
    }

    /// Has [`SessionHandle::wait`] end the session by the stop sequence, as
    /// one that the caller interrupted. A session that is to be ended already
    /// keeps its outcome.
    pub fn interrupt(&mut self) {
        self.reading
            .end
            .get_or_insert(End::Stopped(Stop::Interrupted));
    }

    /// Has [`SessionHandle::wait`] end the session at once, as one that the
    /// caller killed, without the waits of the stop sequence. A session that
    /// is to be ended already keeps its outcome, and loses the waits.
    pub fn kill(&mut self) {
        self.times = StopTimes {
            interrupt: Duration::ZERO,
            terminate: Duration::ZERO,
        };
        self.reading.end.get_or_insert(End::Stopped(Stop::Killed));
    }

    /// Reads the session to its end, ends it by the stop sequence (AG-12),
    /// kills every process that is left in its sandbox instance, and says how
    /// it ended. `each` is given every event that
    /// [`SessionHandle::next_event`] has not returned, those of the lines
    /// that come during the stop sequence among them.
    ///
    /// # Errors
    ///
    /// Where the record cannot be written, or the CLI cannot be read or
    /// stopped, or processes of the instance outlive their kill. The
    /// processes are killed before an error is returned.
    pub async fn wait(mut self, mut each: impl FnMut(AgentEvent)) -> Result<SessionOutcome, Error> {
        while let Some(event) = self.next_event().await {
            each(event);
        }
        let Self {
            mut process,
            sandbox,
            times,
            mut reading,
        } = self;
        let stopped = process
            .stop_each(times, |line| {
                let result = reading.record_and_read(line);
                reading.events.drain(..).for_each(&mut each);
                result
            })
            .await;
        // Where the stop sequence failed, this kills the group.
        drop(process);
        let killed = sandbox.kill_all().await;
        let chain_digest = reading.record.digest().to_owned();
        let capabilities = reading.capabilities.take();
        let (outcome, result) = reading.outcome()?;
        let (by, status) = stopped?;
        killed?;
        Ok(SessionOutcome {
            outcome,
            result,
            by,
            status,
            chain_digest,
            capabilities,
        })
    }
}

/// Why a session is to be ended.
enum End {
    /// Its `result` line was read.
    Result,
    /// Its output ended.
    Output,
    /// A line failed it.
    Failed(Failure),
    /// The caller stopped it.
    Stopped(Stop),
    /// It cannot be recorded or read any more.
    Broken(Error),
}

/// What was read of a session's stream.
struct Reading {
    /// The file of `record`.
    file: PathBuf,
    record: Record,
    reader: Reader,
    /// The events that the caller was not given yet.
    events: VecDeque<AgentEvent>,
    /// The last `result` line, which is the final one once the output ended
    /// (AG-6, BUD-10).
    result: Option<ResultMessage>,
    /// The `capabilities` of the first `system/init` line (AG-5).
    capabilities: Option<Vec<String>>,
    end: Option<End>,
}

impl Reading {
    /// Records `line` and then reads it. Whether it is a `result` line.
    fn record_and_read(&mut self, line: Line) -> bool {
        // What could not be recorded is not read, and nor is what follows it.
        if matches!(self.end, Some(End::Broken(_))) {
            return false;
        }
        let text = match line {
            Line::Text(text) => Ok(text),
            Line::TooLong => Err(Failure::LineTooLong),
            // The stdout of a session is not raw, so it gives no `Bytes`.
            Line::NotUtf8 | Line::Bytes(_) => Err(Failure::NotUtf8),
        };
        if let Err(source) = self.record.append(text.as_deref().ok()) {
            let file = self.file.clone();
            self.end = Some(End::Broken(Error::Log { file, source }));
            return false;
        }
        let text = match text {
            Ok(text) => text,
            Err(failure) => {
                // It fails a session whose `result` line was read too. What
                // ended the session otherwise stands.
                if matches!(self.end, None | Some(End::Result | End::Output)) {
                    self.end = Some(End::Failed(failure));
                }
                return false;
            }
        };
        let mut is_result = false;
        for event in self.reader.read(&text) {
            if let AgentEvent::Init { capabilities, .. } = &event {
                self.capabilities
                    .get_or_insert_with(|| capabilities.clone());
            }
            if let AgentEvent::Result(result) = &event {
                is_result = true;
                self.result = Some(result.clone());
                self.end.get_or_insert(End::Result);
            }
            self.events.push_back(event);
        }
        is_result
    }

    /// How the session ended, and its final `result` line.
    fn outcome(self) -> Result<(Outcome, Option<ResultMessage>), Error> {
        let outcome = match self.end {
            Some(End::Broken(error)) => return Err(error),
            Some(End::Failed(failure)) => Outcome::Failed(failure),
            Some(End::Stopped(stop)) => Outcome::Stopped(stop),
            Some(End::Result | End::Output) | None => match &self.result {
                Some(result) => outcome(result),
                None => Outcome::Failed(Failure::NoResult),
            },
        };
        Ok((outcome, self.result))
    }
}

/// The outcome of a session whose final `result` line is `result` (AG-6,
/// AG-14). The subtype of a session that the API refused is `success` too, with
/// an `is_error` that is true (P-37).
fn outcome(result: &ResultMessage) -> Outcome {
    match (result.subtype.as_str(), result.is_error) {
        ("error_max_turns", _) => Outcome::Capped(Cap::Turns),
        ("error_max_budget_usd", _) => Outcome::Capped(Cap::Budget),
        ("success", Some(false)) => match &result.structured_output {
            Some(output) => Outcome::Completed(output.clone()),
            None => Outcome::Failed(Failure::NoStructuredOutput),
        },
        (subtype, _) => Outcome::Failed(Failure::Error {
            subtype: subtype.to_owned(),
        }),
    }
}
