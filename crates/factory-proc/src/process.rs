//! A started command: its output (AG-13) and its stop sequence (AG-12).

use std::io::PipeWriter;
use std::pin::Pin;
use std::process::ExitStatus;
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::{Pid, getpgrp, getpid};
use process_wrap::tokio::ChildWrapper;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::unix::pipe::Receiver;
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_util::bytes::BytesMut;
use tokio_util::codec::Decoder as _;

use crate::Error;
use crate::codec::{Line, LineCodec};

/// How long output is drained after the leader exits, before the pipes are
/// closed (AG-13).
pub const DRAIN: Duration = Duration::from_secs(2);

/// The waits of the stop sequence (AG-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopTimes {
    /// After the interrupt, for the result message or the leader's exit.
    pub interrupt: Duration,
    /// After SIGTERM, for the leader's exit, before SIGKILL.
    pub terminate: Duration,
}

impl StopTimes {
    /// The times of AG-12: 10 s, then 5 s.
    pub const AG_12: Self = Self {
        interrupt: Duration::from_secs(10),
        terminate: Duration::from_secs(5),
    };
}

impl Default for StopTimes {
    fn default() -> Self {
        Self::AG_12
    }
}

/// The step of the stop sequence after which the leader had exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoppedBy {
    /// It had exited before the sequence started.
    Itself,
    /// SIGINT.
    Interrupt,
    /// SIGTERM, after the interrupt and the close of stdin.
    Terminate,
    /// SIGKILL.
    Kill,
}

/// What a stop sequence ended with.
#[derive(Debug)]
pub struct Stopped {
    /// The step after which the leader had exited.
    pub by: StoppedBy,
    /// The leader's exit status.
    pub status: ExitStatus,
    /// The lines of stdout read during the sequence and the drain after it.
    pub lines: Vec<Line>,
}

/// What the stop sequence of a [`Process`] signals (AG-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signalled {
    /// The process group of this pid: the command's, which it leads
    /// (AG-11).
    Group(u32),
    /// The one process of this pid, which the program reported
    /// ([`crate::Command::signal_reported`]): the first process of a sandbox
    /// at level `process`, which passes SIGINT and SIGTERM on to the
    /// command's group (SEC-10a).
    Process(u32),
}

/// A command that [`crate::Command::spawn`] has started, with what it knows
/// of its processes.
pub(crate) struct Started {
    /// The process that was started.
    pub(crate) child: Box<dyn ChildWrapper>,
    /// Its pid.
    pub(crate) leader: Pid,
    /// The command's group, or that of what the shim started.
    pub(crate) group: Pid,
    /// What the stop sequence signals.
    pub(crate) signalled: Signalled,
    /// The leader's status, where it has exited already.
    pub(crate) status: Option<ExitStatus>,
    /// The pipe of the program's report, which stays open while the process
    /// lives.
    pub(crate) report: Option<Receiver>,
}

/// What the pump of the output saw.
enum Event {
    Line(Line),
    Exited,
}

/// A command started by [`crate::Command::spawn`], the leader of a process
/// group of its own. The leader of this type is the process that was
/// started: the command, or the shim that started it (AG-16), whose exit the
/// output ends after; the group is the command's.
///
/// Stdout is read through [`Process::next_line`], and stderr is written to
/// its sink while it is. After the leader exits, output is drained for at
/// most [`DRAIN`], so a process that holds a pipe does not hang the reader;
/// then the pipes are closed and what is left of the group is killed. A
/// `Process` that is dropped first kills the group, and closes the shim's
/// pipe, so the shim kills it too.
pub struct Process {
    /// The process that was started, which the output ends after: the
    /// command, or the shim that started it.
    child: Box<dyn ChildWrapper>,
    leader: Pid,
    /// The command's group, or that of what the shim started, which the end
    /// of the output and a drop kill.
    group: Pid,
    /// What the stop sequence signals.
    signalled: Signalled,
    /// The pipe of the program's report, held open.
    _report: Option<Receiver>,
    stdin: Option<ChildStdin>,
    /// The bytes of [`Process::queue_input`] that are not written yet.
    input: Vec<u8>,
    stdout: Option<Lines>,
    stderr: Option<ChildStderr>,
    sink: Pin<Box<dyn AsyncWrite + Send>>,
    buffer: Box<[u8]>,
    /// The bytes read from stderr and not yet written to the sink.
    pending: Vec<u8>,
    status: Option<ExitStatus>,
    drain_until: Option<Instant>,
    /// Whether the group was killed after the output ended.
    swept: bool,
    /// The writing end of the shim's pipe, where the command was started
    /// through it (AG-16). Closing it kills the tree.
    supervisor: Option<PipeWriter>,
}

impl Process {
    pub(crate) fn new(
        started: Started,
        codec: LineCodec,
        sink: Pin<Box<dyn AsyncWrite + Send>>,
        supervisor: Option<PipeWriter>,
    ) -> Self {
        let Started {
            mut child,
            leader,
            group,
            signalled,
            status,
            report,
        } = started;
        Self {
            leader,
            group,
            signalled,
            _report: report,
            stdin: child.stdin().take(),
            input: Vec::new(),
            stdout: child
                .stdout()
                .take()
                .map(|stdout| Lines::new(stdout, codec)),
            stderr: child.stderr().take(),
            child,
            sink,
            buffer: vec![0; 8192].into_boxed_slice(),
            pending: Vec::new(),
            status,
            drain_until: status.map(|_| Instant::now() + DRAIN),
            swept: false,
            supervisor,
        }
    }

    /// The pid of the process that was started: the command, or the shim
    /// that started it.
    pub fn id(&self) -> u32 {
        self.leader.as_raw().unsigned_abs()
    }

    /// The process group that the shim reports, or [`Process::id`] where
    /// there is no shim: the command's, which it leads (AG-11). The end of
    /// the output and a drop kill it. Where the program reported a process
    /// ([`crate::Command::signal_reported`]), it is the group of what the
    /// shim started, and not the command's.
    pub fn group(&self) -> u32 {
        self.group.as_raw().unsigned_abs()
    }

    /// What the stop sequence signals: the group of [`Process::group`], or
    /// the process that the program reported.
    pub fn signalled(&self) -> Signalled {
        self.signalled
    }

    /// The pipe on stdin, where the command was given one and it is open.
    pub fn stdin(&mut self) -> Option<&mut ChildStdin> {
        self.stdin.as_mut()
    }

    /// Takes the pipe on stdin, where the command was given one and it is
    /// open, so that it can be written while stdout is read. Dropping it
    /// closes stdin.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// Queues `bytes` for stdin, which are written while the output is read,
    /// so that a command that reads no input, or writes output first, stalls
    /// neither. Stdin stays open after them. A command that has closed its
    /// stdin is given none of what is left, and its output is read on.
    pub fn queue_input(&mut self, bytes: &[u8]) {
        self.input.extend_from_slice(bytes);
    }

    /// Closes stdin.
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// The leader's exit status, once it has exited.
    pub fn status(&self) -> Option<ExitStatus> {
        self.status
    }

    /// The next line of stdout, or `None` once the output has ended: the
    /// leader has exited and both pipes are at their end or were closed after
    /// [`DRAIN`].
    ///
    /// # Errors
    ///
    /// Where a pipe cannot be read, stderr cannot be written to its sink, or
    /// the leader cannot be waited for.
    pub async fn next_line(&mut self) -> Result<Option<Line>, Error> {
        loop {
            match self.pump().await? {
                Some(Event::Line(line)) => return Ok(Some(line)),
                Some(Event::Exited) => {}
                None => return Ok(None),
            }
        }
    }

    /// Reads the output to its end, discarding the lines of stdout, and
    /// returns the leader's exit status.
    ///
    /// # Errors
    ///
    /// As [`Process::next_line`].
    pub async fn wait(&mut self) -> Result<ExitStatus, Error> {
        while self.next_line().await?.is_some() {}
        self.status
            .ok_or_else(|| Error::Wait(std::io::Error::other("the output ended before the leader")))
    }

    /// Stops the command as [`Process::stop_each`] does, and returns the
    /// lines of stdout that were read meanwhile.
    ///
    /// # Errors
    ///
    /// As [`Process::stop_each`].
    pub async fn stop(
        &mut self,
        times: StopTimes,
        mut result: impl FnMut(&Line) -> bool,
    ) -> Result<Stopped, Error> {
        let mut lines = Vec::new();
        let (by, status) = self
            .stop_each(times, |line| {
                let accepted = result(&line);
                lines.push(line);
                accepted
            })
            .await?;
        Ok(Stopped { by, status, lines })
    }

    /// Stops the command by the sequence of AG-12: SIGINT to what
    /// [`Process::signalled`] names, and a
    /// wait of `times.interrupt` for the leader to exit or for a line that
    /// `each` accepts; then stdin is closed, SIGTERM goes to it, and after
    /// `times.terminate` SIGKILL. The output is read throughout and
    /// drained after the leader exits, and `each` is given every line as it
    /// is read. What it returns counts in the first wait alone.
    ///
    /// # Errors
    ///
    /// As [`Process::next_line`], and where a signal cannot be sent.
    pub async fn stop_each(
        &mut self,
        times: StopTimes,
        mut each: impl FnMut(Line) -> bool,
    ) -> Result<(StoppedBy, ExitStatus), Error> {
        let mut by = StoppedBy::Itself;
        if self.status.is_none() {
            by = StoppedBy::Interrupt;
            self.signal(Signal::SIGINT)?;
            let deadline = Instant::now() + times.interrupt;
            if !self.until(Some(deadline), &mut each).await? {
                by = StoppedBy::Terminate;
                self.close_stdin();
                self.signal(Signal::SIGTERM)?;
                let deadline = Instant::now() + times.terminate;
                let mut unaccepted = |line| {
                    each(line);
                    false
                };
                if !self.until(Some(deadline), &mut unaccepted).await? {
                    by = StoppedBy::Kill;
                    self.signal(Signal::SIGKILL)?;
                    // The shim, which is no member of the group, then
                    // exits after the command; the close would make it kill
                    // the group too (AG-16).
                    self.supervisor = None;
                    self.until(None, &mut unaccepted).await?;
                }
            }
        }
        while let Some(line) = self.next_line().await? {
            each(line);
        }
        Ok((by, self.wait().await?))
    }

    /// Reads the output until the leader exits (`true`), or until a line that
    /// `each` accepts or the deadline (`false`).
    async fn until(
        &mut self,
        deadline: Option<Instant>,
        each: &mut impl FnMut(Line) -> bool,
    ) -> Result<bool, Error> {
        loop {
            // A timeout polls the output first, so it never ends while a
            // line is always ready.
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(false);
            }
            let event = match deadline {
                Some(deadline) => match timeout_at(deadline, self.pump()).await {
                    Ok(event) => event?,
                    Err(_) => return Ok(false),
                },
                None => self.pump().await?,
            };
            match event {
                Some(Event::Line(line)) => {
                    if each(line) {
                        return Ok(false);
                    }
                }
                Some(Event::Exited) | None => return Ok(true),
            }
        }
    }

    /// Sends `signal` to what the stop sequence signals. A process or a group
    /// that has ended is no error.
    fn signal(&self, signal: Signal) -> Result<(), Error> {
        match self.signalled {
            Signalled::Group(_) => self.kill_group(signal),
            Signalled::Process(pid) => {
                let refused = || {
                    Error::Signal(std::io::Error::other(format!(
                        "{pid} is no process that a command reported"
                    )))
                };
                let pid = i32::try_from(pid)
                    .map(Pid::from_raw)
                    .map_err(|_| refused())?;
                if !signalable(pid, getpid()) {
                    return Err(refused());
                }
                match kill(pid, signal) {
                    Ok(()) | Err(Errno::ESRCH) => Ok(()),
                    Err(errno) => Err(Error::Signal(errno.into())),
                }
            }
        }
    }

    /// Sends `signal` to the group. A group with no process left is no
    /// error.
    fn kill_group(&self, signal: Signal) -> Result<(), Error> {
        if !signalable(self.group, getpgrp()) {
            return Err(Error::Signal(std::io::Error::other(format!(
                "{} is no group that a command leads",
                self.group
            ))));
        }
        match killpg(self.group, signal) {
            Ok(()) | Err(Errno::ESRCH) => Ok(()),
            // macOS answers EPERM where each process left of the group is a
            // zombie that its parent has not reaped yet.
            #[cfg(target_os = "macos")]
            Err(Errno::EPERM) => Ok(()),
            Err(errno) => Err(Error::Signal(errno.into())),
        }
    }

    /// Reads the output until a line of stdout or the leader's exit, or
    /// `None` once the output has ended. Each branch is cancel-safe, so a
    /// caller may drop the future at a deadline.
    async fn pump(&mut self) -> Result<Option<Event>, Error> {
        loop {
            if self.status.is_some() && self.stdout.is_none() && self.stderr.is_none() {
                self.end().await?;
                return Ok(None);
            }
            let Self {
                child,
                stdin,
                input,
                stdout,
                stderr,
                sink,
                buffer,
                pending,
                status,
                drain_until,
                ..
            } = self;
            let drain = *drain_until;
            tokio::select! {
                line = next_line(stdout), if stdout.is_some() => match line {
                    Some(Ok(line)) => return Ok(Some(Event::Line(line))),
                    Some(Err(error)) => return Err(Error::Read(error)),
                    None => *stdout = None,
                },
                read = read(stderr, buffer), if stderr.is_some() && pending.is_empty() => {
                    match read.map_err(Error::Read)? {
                        0 => *stderr = None,
                        n => pending.extend_from_slice(buffer.get(..n).unwrap_or_default()),
                    }
                }
                written = sink.write(pending),
                    if !pending.is_empty() =>
                {
                    match written.map_err(Error::Sink)? {
                        0 => return Err(Error::Sink(std::io::ErrorKind::WriteZero.into())),
                        n => drop(pending.drain(..n.min(pending.len()))),
                    }
                }
                written = write(stdin, input), if stdin.is_some() && !input.is_empty() => {
                    match written {
                        Ok(n) if n > 0 => drop(input.drain(..n.min(input.len()))),
                        // The command has closed its stdin.
                        _ => {
                            *stdin = None;
                            input.clear();
                        }
                    }
                }
                exited = child.wait(), if status.is_none() => {
                    *status = Some(exited.map_err(Error::Wait)?);
                    *drain_until = Some(Instant::now() + DRAIN);
                    return Ok(Some(Event::Exited));
                }
                () = sleep_until(drain.unwrap_or_else(Instant::now)), if drain.is_some() => {
                    // A process that holds a pipe does not hang the reader
                    // (AG-13).
                    *stdout = None;
                    *stderr = None;
                    pending.clear();
                }
            }
        }
    }

    /// Ends the output: flushes the sink once and kills what is left of the
    /// group.
    async fn end(&mut self) -> Result<(), Error> {
        if self.swept {
            return Ok(());
        }
        self.swept = true;
        self.kill_group(Signal::SIGKILL)?;
        self.sink.flush().await.map_err(Error::Sink)
    }
}

/// Whether the group `target` may be signalled by a process of the group
/// `own`, or the process `target` by the process `own`. Group 0 is the caller's own, group 1
/// is every process that the caller may signal, and a negative one is no
/// group; the caller's own group is refused too, and pid 1 and the caller
/// as a process. This is the second guard behind the report of a shim or of
/// a program, which takes no pid below 2, so that no single fault signals
/// the whole host.
fn signalable(target: Pid, own: Pid) -> bool {
    target.as_raw() > 1 && target != own
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.swept {
            let _ = self.kill_group(Signal::SIGKILL);
        }
    }
}

/// Stdout, decoded by the codec as it is read. Unlike `FramedRead`, it
/// needs no `Stream` trait: [`Lines::next`] is one cancel-safe read at a time.
struct Lines {
    reader: ChildStdout,
    codec: LineCodec,
    buffer: BytesMut,
    eof: bool,
}

impl Lines {
    fn new(reader: ChildStdout, codec: LineCodec) -> Self {
        Self {
            reader,
            codec,
            buffer: BytesMut::new(),
            eof: false,
        }
    }

    /// The next line, or `None` at the end of the pipe.
    async fn next(&mut self) -> Option<std::io::Result<Line>> {
        loop {
            if self.eof {
                return self.codec.decode_eof(&mut self.buffer).transpose();
            }
            match self.codec.decode(&mut self.buffer) {
                Ok(Some(line)) => return Some(Ok(line)),
                Ok(None) => {}
                Err(error) => return Some(Err(error)),
            }
            self.buffer.reserve(8192);
            match self.reader.read_buf(&mut self.buffer).await {
                Ok(0) => self.eof = true,
                Ok(_) => {}
                Err(error) => return Some(Err(error)),
            }
        }
    }
}

async fn next_line(stdout: &mut Option<Lines>) -> Option<std::io::Result<Line>> {
    stdout.as_mut()?.next().await
}

async fn write(stdin: &mut Option<ChildStdin>, input: &[u8]) -> std::io::Result<usize> {
    match stdin {
        Some(stdin) => stdin.write(input).await,
        None => Ok(0),
    }
}

async fn read(
    stderr: &mut Option<impl AsyncRead + Unpin>,
    buffer: &mut [u8],
) -> std::io::Result<usize> {
    match stderr {
        Some(stderr) => stderr.read(buffer).await,
        None => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use nix::unistd::Pid;

    use super::signalable;

    #[test]
    fn a_group_that_is_none_of_a_command_is_not_signalled() {
        let own = Pid::from_raw(500);
        for (group, expected) in [
            (-7, false),
            (0, false),
            (1, false),
            (500, false),
            (2, true),
            (501, true),
        ] {
            assert_eq!(signalable(Pid::from_raw(group), own), expected, "{group}");
        }
    }
}
