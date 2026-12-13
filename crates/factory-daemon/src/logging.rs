//! The log of `sf run` and the trace context of its workers (15.1).
//!
//! - **Where it goes.** Every event is written twice: as one JSON object on
//!   a line of `<data_dir>/logs/sf.jsonl` (9.1), which each `sf run`
//!   appends to, and in a human-readable form to the standard error. The
//!   standard output holds the report alone (CLI-3, CLI-6). Events below
//!   `INFO` are written nowhere.
//! - **When the file opens.** `sf run` creates nothing in the data
//!   directory before its refusals (SEC-13), so [`install`] opens no file:
//!   the lines wait in memory until `sf run` has created the data directory
//!   and calls [`open`], and an `sf run` refused before it writes them to
//!   the standard error alone.
//! - **What a line names.** The driver advances each stage of a run inside a
//!   span, `stage`, whose fields are the repository, the issue, the run id,
//!   the attempt and the stage. A JSON line written within it carries that
//!   span under `span`.
//! - **`TRACEPARENT`.** Every command of a sandbox instance is started with
//!   the variable in its environment (AG-11), in the form of W3C Trace
//!   Context, version `00`. The trace id is the run id, and the parent id the
//!   stage execution's sequence number plus one, since an id of zeros is
//!   invalid; an instance outside any run takes a new id of its own as its
//!   trace id. No span is exported: OpenTelemetry is M5 work (22).

use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use factory_core::engine::{ActivityId, IdGen as _, RunId};
use factory_sandbox::{BoxFuture, Error, ExecSpec, SandboxInstance, SandboxRecord};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt as _;

use crate::run::{SystemClock, Uuid7};

/// The directory of the log, in the data directory (9.1).
pub const DIRECTORY: &str = "logs";

/// The file of the log in [`DIRECTORY`].
pub const FILE: &str = "sf.jsonl";

/// The variable of the trace context (AG-11).
pub const TRACEPARENT: &str = "TRACEPARENT";

/// The log file of the data directory `data_dir`.
#[must_use]
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(DIRECTORY).join(FILE)
}

/// Where the JSON lines of this process go: nowhere before [`install`],
/// into memory after it, and into the file once [`open`] has opened it.
struct Sink {
    installed: bool,
    waiting: Vec<u8>,
    file: Option<File>,
}

static SINK: Mutex<Sink> = Mutex::new(Sink {
    installed: false,
    waiting: Vec::new(),
    file: None,
});

fn sink() -> MutexGuard<'static, Sink> {
    SINK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The writer of the JSON lines, which writes each to [`SINK`] whole.
struct Disk;

impl Write for Disk {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut sink = sink();
        match &mut sink.file {
            Some(file) => file.write_all(bytes)?,
            None => sink.waiting.extend_from_slice(bytes),
        }
        Ok(bytes.len())
    }

    /// Nothing waits: a line is written to the file whole, unbuffered.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Writes every event of this process from now on as the module says: to
/// the standard error at once, and as JSON lines to the log that [`open`]
/// opens.
///
/// # Errors
///
/// Where this process already writes its events somewhere.
pub fn install() -> Result<(), String> {
    let subscriber = tracing_subscriber::registry()
        .with(LevelFilter::INFO)
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .flatten_event(true)
                .with_current_span(true)
                .with_span_list(false)
                .with_writer(|| Disk),
        )
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr));
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|error| format!("cannot write the log: {error}"))?;
    sink().installed = true;
    Ok(())
}

/// Opens the log of `data_dir` for the lines of [`install`], and writes
/// the lines that waited for it. The directory is created with mode 0700
/// and the file with 0600. Where nothing was installed, or a log is open
/// already, it does nothing.
///
/// # Errors
///
/// Where the directory or the file cannot be created, opened or written.
pub fn open(data_dir: &Path) -> Result<(), String> {
    let mut sink = sink();
    if !sink.installed || sink.file.is_some() {
        return Ok(());
    }
    let path = path(data_dir);
    if let Some(directory) = path.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    }
    let cannot =
        |error: std::io::Error| format!("cannot write the log {}: {error}", path.display());
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .map_err(cannot)?;
    let waiting = std::mem::take(&mut sink.waiting);
    file.write_all(&waiting).map_err(cannot)?;
    sink.file = Some(file);
    Ok(())
}

/// The value of `TRACEPARENT` with the trace id `trace` and the parent id
/// `parent`, sampled.
#[must_use]
pub fn traceparent(trace: RunId, parent: u64) -> String {
    format!("00-{:032x}-{parent:016x}-01", trace.0)
}

/// The value of `TRACEPARENT` for the commands of the stage execution `id`.
#[must_use]
pub fn of_stage(id: ActivityId) -> String {
    traceparent(id.run, id.seq.saturating_add(1))
}

/// The value of `TRACEPARENT` for an instance outside any run, whose trace
/// id is a new id.
#[must_use]
pub fn outside_a_run() -> String {
    traceparent(Uuid7::new(SystemClock).run_id(), 1)
}

/// `instance`, whose every command is started with `TRACEPARENT` at
/// `traceparent`, in place of any value that its spec gives.
#[must_use]
pub fn traced(instance: Box<dyn SandboxInstance>, traceparent: String) -> Box<dyn SandboxInstance> {
    Box::new(Traced {
        instance,
        traceparent: traceparent.into(),
    })
}

/// The instance of [`traced`].
struct Traced {
    instance: Box<dyn SandboxInstance>,
    traceparent: OsString,
}

impl SandboxInstance for Traced {
    fn record(&self) -> SandboxRecord {
        self.instance.record()
    }

    fn command(&self, spec: &ExecSpec) -> Result<factory_proc::Command, Error> {
        let mut spec = spec.clone();
        spec.env.retain(|(key, _)| key != TRACEPARENT);
        spec.env
            .push((TRACEPARENT.into(), self.traceparent.clone()));
        self.instance.command(&spec)
    }

    fn kill_all(&self) -> BoxFuture<'_, Result<(), Error>> {
        self.instance.kill_all()
    }

    fn destroy(self: Box<Self>) -> BoxFuture<'static, Result<(), Error>> {
        self.instance.destroy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_traceparent_holds_the_run_and_the_stage_execution() {
        let id = ActivityId {
            run: RunId(0x0193_0000_0000_7000_8000_0000_0000_002a),
            seq: 0,
        };
        assert_eq!(
            of_stage(id),
            "00-0193000000007000800000000000002a-0000000000000001-01"
        );
        assert_eq!(
            of_stage(ActivityId { seq: 9, ..id }),
            "00-0193000000007000800000000000002a-000000000000000a-01"
        );
    }

    /// Each test of nextest is a process of its own, so this one installs
    /// the log of its process alone.
    #[test]
    fn the_log_opens_once_and_only_where_it_was_installed() {
        let root = std::env::temp_dir().join(format!("sf-logging-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (before, first, second) = (root.join("a"), root.join("b"), root.join("c"));

        open(&before).unwrap();
        assert!(!before.exists());

        install().unwrap();
        tracing::info!("waits for the file");
        open(&first).unwrap();
        tracing::info!("written at once");
        open(&second).unwrap();

        let log = std::fs::read_to_string(path(&first)).unwrap();
        let messages: Vec<String> = log
            .lines()
            .map(|line| {
                let line: serde_json::Value = serde_json::from_str(line).unwrap();
                line["message"].as_str().unwrap().to_owned()
            })
            .collect();
        assert_eq!(messages, ["waits for the file", "written at once"]);
        assert!(!second.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_instance_outside_a_run_has_a_trace_id_of_its_own() {
        let one = outside_a_run();
        let other = outside_a_run();
        assert_ne!(one, other);
        let parts: Vec<&str> = one.split('-').collect();
        assert_eq!(parts.len(), 4, "{one}");
        assert_eq!(
            (parts[0], parts[2], parts[3]),
            ("00", "0000000000000001", "01")
        );
        assert_eq!(parts[1].len(), 32);
        assert_ne!(parts[1], "0".repeat(32));
    }
}
