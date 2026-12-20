//! The Store trait, SQLite journal, outbox and migrations (SPEC 19.1).
//!
//! The store is SQLite in WAL mode, which one writer thread reads and writes
//! (18.1). M1a created four tables of 18.1, in the form that they have
//! there (ORCH-6): `runs`, `events`, `activities` and `spend`, and M2 adds
//! `outbox`, the external writes that a transition records (ORCH-3), with
//! the other tables of 18.1, `probes` among them, the last capability probe
//! of each repository (4.3).
//!
//! The `runs` row is the authoritative run state (ORCH-2), and `events` is an
//! audit record: the [`Store`] has no call that reads an event back. One
//! [`Transition`] is committed in one transaction: its event is appended,
//! the run row is inserted or updated, and the activity and spend records
//! that it carries are written, and so are its external writes, each with
//! its effect id (ORCH-3). Either all of it is in the store or none of it
//! is. A write is completed by [`Store::complete`], one transaction that
//! marks its row done and commits the transition of its result event, which
//! carries the effect id. The executor of `sf run` and `sf daemon` delivers
//! the writes from the table (ORCH-7). An effect id is unique among the
//! pending writes of its run: the id of a done write is taken again by a
//! later advance, which numbers its effects anew (ORCH-3).
//!
//! [`SqliteStore::open`] takes the store lock first, an exclusive lock on the
//! data directory, so a second process that opens the same store fails with
//! [`StoreError::Locked`] (8.2, CLI-3).

mod codec;
mod lock;
mod reader;
mod schema;
mod sqlite;

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;

use factory_core::enforcement::Mode;
use factory_core::enforcement::Record;
use factory_core::engine::{
    self, ActivityId, ActivityOutcome, Approval, Backoff, EffectId, EscalationCategory, Feedback,
    IssueKey, RepoId, Rest, Returned, ReviewId, Rounds, RunId, RunStatus, Sha, Stage, Timestamp,
    Write,
};
use factory_core::probe::{self, Probe};
use serde::{Deserialize, Serialize};

pub use factory_core::usage::{SpendKind, Usage};
pub use reader::{EventRow, Reader};
pub use sqlite::{Etags, STORE_FILE, SqliteStore};

/// The version of the form in which this release writes a `runs` row
/// (18.1). Version 1 is the row of M1a and M1b, which held no
/// [`EngineRun`]: it is converted on load ([`EngineRun::of_version_1`]). A
/// row of any other version is reported as
/// [`StoreError::UnknownStateVersion`].
pub const STATE_VERSION: u32 = 2;

/// What the engine keeps of a run that no other column of the `runs` row
/// holds (ORCH-6): the counts of 8.6 and CLI-4, the escalation with its
/// category (7.5), the write whose result the run awaits and those queued
/// behind it (ORCH-3, ORCH-7), the approval (PR-2), and the rest of
/// [`engine::Run`] but the run's id, its issue, its claim time, `base_sha`,
/// the attempt, the stage, the status and the rounds, which have columns
/// of their own.
///
/// The row holds it as one value, the JSON object of the column `engine`,
/// whose form is that of the row's `state_version` (ORCH-6, 18.1). Each
/// field is that of [`engine::Run`] of the same name.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineRun {
    /// Whether the run plans (7.3). A value of a row that holds `false`
    /// leaves it out, as a build before it wrote it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plans: bool,
    pub escalation: Option<EscalationCategory>,
    pub rest: Option<Rest>,
    pub restarts: u32,
    pub abandoned: u32,
    pub activity: Option<ActivityId>,
    pub starting: Option<ActivityId>,
    pub awaiting: Option<EffectId>,
    pub awaited: Option<Write>,
    pub queued: VecDeque<Write>,
    pub cancelling: bool,
    pub candidate: Option<Sha>,
    pub feedback: Option<Feedback>,
    pub hit: bool,
    pub flagged: bool,
    pub head: Option<Sha>,
    pub pushed: BTreeSet<Sha>,
    pub pull_request: bool,
    pub status_comment: bool,
    pub returned_from: Option<Box<Returned>>,
    pub approval: Option<Approval>,
    /// Whether the reviewer's result passed the gate on the head. A value of
    /// a row that holds `false` leaves it out, as a build before it wrote it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reviewed: bool,
    pub reviews: BTreeSet<ReviewId>,
    pub edited: bool,
    pub next_seq: u64,
    /// The backoff of 8.6, a deadline of the row (ORCH-3). A value of a
    /// row that holds none leaves it out, as a build before it wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff: Option<Backoff>,
}

impl EngineRun {
    /// What the row holds of `run`.
    #[must_use]
    pub fn of(run: &engine::Run) -> Self {
        Self {
            plans: run.plans,
            escalation: run.escalation,
            rest: run.rest,
            restarts: run.restarts,
            abandoned: run.abandoned,
            activity: run.activity,
            starting: run.starting,
            awaiting: run.awaiting,
            awaited: run.awaited.clone(),
            queued: run.queued.clone(),
            cancelling: run.cancelling,
            candidate: run.candidate.clone(),
            feedback: run.feedback,
            hit: run.hit,
            flagged: run.flagged,
            head: run.head.clone(),
            pushed: run.pushed.clone(),
            pull_request: run.pull_request,
            status_comment: run.status_comment,
            returned_from: run.returned_from.clone(),
            approval: run.approval.clone(),
            reviewed: run.reviewed,
            reviews: run.reviews.clone(),
            edited: run.edited,
            next_seq: run.next_seq,
            backoff: run.backoff,
        }
    }

    /// The value of a row of version 1, which a build of M1a or M1b wrote
    /// without one (18.1): what its columns say, as `sf run` read them
    /// through M1, and nothing in flight, since through M1 an effect id
    /// lived within one `sf run` and the next started the stage over
    /// (ORCH-7, ORCH-8). `next_seq` is one above the last stage execution
    /// that the store records of the run. The feedback of a return is left
    /// out: the row names its file and not the stage execution and the cause
    /// that the engine keeps, and `sf run` reads the file (ORCH-10).
    #[must_use]
    pub fn of_version_1(row: &RunRow, next_seq: u64) -> Self {
        Self {
            candidate: row
                .candidate
                .as_ref()
                .map(|candidate| candidate.sha.clone()),
            hit: row.hit.is_some(),
            head: row.pushed_head.clone(),
            pushed: row.pushed_head.iter().cloned().collect(),
            pull_request: row.pull_request.is_some(),
            status_comment: row.status_comment.is_some(),
            reviews: row.review.into_iter().collect(),
            next_seq,
            ..Self::default()
        }
    }
}

/// The snapshot of the issue as the run row holds it (8.2, SEC-4): its
/// encoded bytes, which the store does not read, and its two hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSnapshot {
    pub bytes: Vec<u8>,
    /// The SHA-256 of the snapshot as sanitised (5.4).
    pub snapshot_sha256: String,
    /// The SHA-256 of the title and the body as read from GitHub (5.4).
    pub title_body_sha256: String,
}

/// The candidate of the current round, by its SHA and the SHA of its tree
/// (ORCH-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub sha: Sha,
    pub tree: Sha,
}

/// A `runs` row: what 18.1 lists, and what ORCH-6 adds to it for M1a.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub id: RunId,
    pub issue: IssueKey,
    pub claimed_at: Timestamp,
    /// The recorded stage.
    pub stage: Stage,
    /// Active or terminal. One active row of an issue at a time (8.2).
    pub status: RunStatus,
    /// The attempt of the run (7.6).
    pub attempt: u32,
    pub rounds: Rounds,
    /// The deadline of the current stage, where it has one (ORCH-3): the
    /// end of the `ci` wait (8.2). One run waits on one stage at a time, so
    /// one column holds the stage deadlines of 18.1. The backoff of 8.6 is
    /// the other deadline of the row, in [`EngineRun::backoff`].
    pub deadline: Option<Timestamp>,
    /// The work branch, once the run holds its ref: its create succeeded or
    /// its replay found it (8.2).
    pub branch: Option<String>,
    /// The number of the pull request, once it exists.
    pub pull_request: Option<u64>,
    /// The id of the status comment, once it exists.
    pub status_comment: Option<u64>,
    pub snapshot: StoredSnapshot,
    pub base_sha: Sha,
    pub policy_sha: Sha,
    /// Whether the create of the ref was attempted: on the row before the
    /// ref is created (8.2, 8.5).
    pub ref_attempted: bool,
    /// The candidate of the current round, before any push (ORCH-6).
    pub candidate: Option<Candidate>,
    /// The tree that the workspace was last captured from (9.4).
    pub captured_tree: Option<Sha>,
    /// The head that the factory last pushed (8.5).
    pub pushed_head: Option<Sha>,
    /// The name of the feedback file of the last return to `implement`
    /// (ORCH-10).
    pub feedback: Option<String>,
    /// Where the literal-token scan found the value, where a hit stopped the
    /// run (SEC-13). It never holds the value.
    pub hit: Option<String>,
    /// The enforcement mode that the claim detected (4.1, DEP-1), or `None`
    /// for a run claimed by a build that detected none.
    pub enforcement_mode: Option<Mode>,
    /// How many times the size budget has failed the run (11.3, ORCH-10):
    /// it moves in the transaction of a return that it failed.
    pub size_strikes: u32,
    /// The id of the review that last started a round (ORCH-6, ORCH-10): a
    /// review whose id the row holds starts no second one.
    pub review: Option<ReviewId>,
    /// What the engine keeps of the run beyond the columns above (ORCH-2,
    /// ORCH-6).
    pub engine: EngineRun,
    /// The sums of the run's `spend` rows (ORCH-6). The store keeps them: a
    /// row that is inserted or updated has its sums left as the store holds
    /// them, and a new row starts at zero.
    pub spend: Usage,
}

impl RunRow {
    /// The engine's run of the row (ORCH-2): what a run that goes on is
    /// stepped from.
    #[must_use]
    pub fn engine_run(&self) -> engine::Run {
        let engine = self.engine.clone();
        engine::Run {
            id: self.id,
            issue: self.issue,
            claimed_at: self.claimed_at,
            base_sha: self.base_sha.clone(),
            plans: engine.plans,
            attempt: self.attempt,
            stage: self.stage,
            status: self.status,
            escalation: engine.escalation,
            rest: engine.rest,
            rounds: self.rounds,
            restarts: engine.restarts,
            abandoned: engine.abandoned,
            activity: engine.activity,
            starting: engine.starting,
            awaiting: engine.awaiting,
            awaited: engine.awaited,
            queued: engine.queued,
            cancelling: engine.cancelling,
            candidate: engine.candidate,
            feedback: engine.feedback,
            hit: engine.hit,
            flagged: engine.flagged,
            head: engine.head,
            pushed: engine.pushed,
            pull_request: engine.pull_request,
            status_comment: engine.status_comment,
            returned_from: engine.returned_from,
            approval: engine.approval,
            reviewed: engine.reviewed,
            reviews: engine.reviews,
            edited: engine.edited,
            next_seq: engine.next_seq,
            backoff: engine.backoff,
        }
    }
}

/// What a transition does to the `runs` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunWrite {
    /// The claim inserts the row (step 2 of 8.2).
    Insert(RunRow),
    /// `sf rebuild` inserts the row of a run that it rebuilt from GitHub
    /// (8.4, step 4), with the sums of spend that the row holds, the spend
    /// of the marker as their lower bound (GH-5b). No `spend` row stands
    /// behind them, so the daily sums of 8.3, which the `spend` rows give,
    /// leave them out.
    Rebuild(RunRow),
    /// Every other transition updates it. The issue, the claim time and the
    /// sums of spend are not changed.
    Update(RunRow),
}

/// A plan-limit pause (8.3, BUD-9): a session of `sf daemon` met the limit
/// of the plan, and no session starts until `until`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPause {
    /// The stage execution whose session reported it.
    pub activity: ActivityId,
    /// The repository of its run, where the run could be read.
    pub repo: Option<RepoId>,
    /// When the daemon took the report in.
    pub at: Timestamp,
    /// The time until which it holds.
    pub until: Timestamp,
    /// The `rate_limit_info` of the line that reported it, as it was read
    /// (BUD-9).
    pub info: String,
}

/// How `sf pause` or `sf drain` stopped the daemon's dispatch (13.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// `sf pause`: the stage executions under way were interrupted.
    Paused,
    /// `sf drain`: they go on to their checkpoint.
    Draining,
}

impl Stopped {
    /// The name of the stop, as the store and the control API write it.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::Draining => "draining",
        }
    }

    /// The stop that `key` names, as [`Stopped::key`] writes it.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "paused" => Some(Self::Paused),
            "draining" => Some(Self::Draining),
            _ => None,
        }
    }
}

/// The stop of the daemon's dispatch that the store records (13.7, 18.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispatchStop {
    pub stopped: Stopped,
    /// When dispatch was stopped so.
    pub since: Timestamp,
}

/// The event that a transition appends to `events`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    pub run: RunId,
    pub at: Timestamp,
    /// The name of the event.
    pub kind: String,
    /// Its detail for the audit (13.8), encoded by the caller.
    pub detail: String,
}

/// The process of a stage execution, journalled before its first exec
/// (AG-15): the pid, the group and the start time of the first process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessRecord {
    pub pid: u32,
    pub pgid: u32,
    pub start_time: u64,
}

/// A stage execution that starts: committed as live (ORCH-6) before the
/// first exec of the stage's commands. Where its first process is not
/// spawned yet, the row takes it with [`ActivityWrite::Process`], so that it
/// holds the pid that the stop sequence signals (AG-15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewActivity {
    pub id: ActivityId,
    /// The stage that it executes.
    pub kind: Stage,
    /// The sandbox record, encoded by the caller (AG-15).
    pub sandbox: String,
    pub process: Option<ProcessRecord>,
    /// The model of an agent session.
    pub model: Option<String>,
    pub started_at: Timestamp,
}

/// How a stage execution ended (ORCH-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityEnd {
    pub at: Timestamp,
    pub outcome: ActivityOutcome,
    /// What the stage execution spent, as its session reported it. The
    /// dollars of a session are those of its last `result` and not a sum of
    /// its calls (BUD-4), so this need not equal the sum of its `spend` rows.
    pub usage: Usage,
    /// The digest of the hash chain of `events.jsonl`, for a session.
    pub chain_digest: Option<String>,
}

/// What a transition does to an `activities` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityWrite {
    /// The row is committed as live.
    Start(NewActivity),
    /// The live row takes its outcome, its usage and its chain digest.
    End { id: ActivityId, end: ActivityEnd },
    /// The live row is marked abandoned (ORCH-8).
    Abandon { id: ActivityId, at: Timestamp },
    /// The live row takes its first process, once that is spawned, where it
    /// was committed without one: the row is live before anything of the
    /// stage execution is started (AG-15, ORCH-6).
    Process {
        id: ActivityId,
        process: ProcessRecord,
    },
}

/// A record of usage, written from a `UsageBatch` (ORCH-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendRecord {
    /// The stage execution that spent it.
    pub activity: ActivityId,
    pub at: Timestamp,
    pub model: String,
    pub kind: SpendKind,
    pub usage: Usage,
}

/// What one transaction commits (ORCH-3): an event, and the records that go
/// with it. Every record is of the event's run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub event: NewEvent,
    pub run: Option<RunWrite>,
    pub activity: Option<ActivityWrite>,
    pub spend: Vec<SpendRecord>,
    /// The external writes that the transition requests, in the order in
    /// which `step` returned them (ORCH-3).
    pub writes: Vec<OutboxWrite>,
}

impl Transition {
    /// A transition that appends the event alone.
    #[must_use]
    pub fn event(event: NewEvent) -> Self {
        Self {
            event,
            run: None,
            activity: None,
            spend: Vec::new(),
            writes: Vec::new(),
        }
    }

    /// With this write of the run row.
    #[must_use]
    pub fn with_run(mut self, run: RunWrite) -> Self {
        self.run = Some(run);
        self
    }

    /// With this write of an activity row.
    #[must_use]
    pub fn with_activity(mut self, activity: ActivityWrite) -> Self {
        self.activity = Some(activity);
        self
    }

    /// With these records of usage.
    #[must_use]
    pub fn with_spend(mut self, spend: Vec<SpendRecord>) -> Self {
        self.spend = spend;
        self
    }

    /// With these external writes, recorded in the outbox (ORCH-3).
    #[must_use]
    pub fn with_writes(mut self, writes: Vec<OutboxWrite>) -> Self {
        self.writes = writes;
        self
    }
}

/// An external write that a transition records in the outbox, with the
/// effect id that its result event carries (ORCH-3, 8.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxWrite {
    pub id: EffectId,
    pub write: Write,
}

/// The retry state of a write of the outbox (18.1): the backoff of 8.6 for
/// a Transient failure, kept on the row once the writes are delivered from
/// the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Retry {
    /// How many times the write was sent and failed Transiently.
    pub attempts: u32,
    /// The time before which it is not sent again.
    pub not_before: Option<Timestamp>,
}

/// A write of the outbox that has no result yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWrite {
    pub id: EffectId,
    pub write: Write,
    /// The time of the event of the transition that recorded it.
    pub recorded_at: Timestamp,
    pub retry: Retry,
}

/// What [`Store::complete`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    /// The row is marked done, and the transition is committed with it.
    Completed,
    /// The row was done already: nothing is changed and no event is
    /// appended (ORCH-3).
    AlreadyDone,
}

/// Where a stage execution is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityState {
    /// Started and not ended: a process may be running.
    Live,
    /// Ended, with what it ended with.
    Ended(ActivityEnd),
    /// Found live and reaped (ORCH-8).
    Abandoned { at: Timestamp },
}

/// An `activities` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    pub id: ActivityId,
    pub kind: Stage,
    pub sandbox: String,
    pub process: Option<ProcessRecord>,
    pub model: Option<String>,
    pub started_at: Timestamp,
    pub state: ActivityState,
}

/// A non-terminal run whose row is of a version that this release does not
/// know (18.1): it is not driven, and `sf run` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownRun {
    pub run: RunId,
    pub issue: IssueKey,
    pub version: u32,
}

/// A failure of the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Another process holds the store lock (8.2, CLI-3).
    #[error(
        "another sf process holds the store lock {}; only one sf process may use a store at a time",
        path.display()
    )]
    Locked { path: PathBuf },
    /// A file of the data directory could not be opened or locked.
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// SQLite failed.
    #[error("the store: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// SQLite did not put the store in WAL mode (18.1).
    #[error("the store did not enter WAL mode; its journal mode is {0}")]
    NotWal(String),
    /// A newer release migrated the store.
    #[error("the store is at version {found}, and this release knows {known}")]
    NewerSchema { found: usize, known: usize },
    /// The issue has a non-terminal run already (8.2).
    #[error("issue #{} of repository {} has a non-terminal run already", issue.number, issue.repo.0)]
    ActiveRunExists { issue: IssueKey },
    /// A record names a run that has no row.
    #[error("the store has no run {0:?}")]
    RunMissing(RunId),
    /// An end or an abandon names an activity that is not live.
    #[error("the activity {0:?} is not live")]
    ActivityNotLive(ActivityId),
    /// A completion or a retry names an effect that the outbox does not
    /// hold, or, for a retry, holds as done.
    #[error("the outbox holds no pending write {0:?}")]
    WriteMissing(EffectId),
    /// A transition records a write under an effect id that the outbox
    /// holds pending already.
    #[error("the outbox holds the write {0:?} pending already")]
    WriteRecorded(EffectId),
    /// A record of a transition is of another run than its event.
    #[error("a record of the transition of run {0:?} is of another run")]
    OtherRun(RunId),
    /// The row was written in a form that this release does not know (18.1).
    /// The run and its issue are given, so that the caller can move the run
    /// to `needs-human` with `infrastructure`.
    #[error(
        "run {run:?} of issue #{} of repository {} has state version {version}, which this \
         build does not know, so it is not driven (18.1)",
        issue.number,
        issue.repo.0
    )]
    UnknownStateVersion {
        run: RunId,
        issue: IssueKey,
        version: u32,
    },
    /// A value in the store that no release writes.
    #[error("the store holds a value it cannot read: {0}")]
    Corrupt(String),
    /// The writer thread is gone; it panicked (ORCH-5).
    #[error("the store's writer thread has stopped")]
    WriterGone,
}

/// How long a row of `etags` is kept after it was stored (18.2)
/// *(tunable)*: an installation token lasts about an hour (13.5), and
/// GitHub answers a 304 only to the token whose answer gave the `ETag`
/// (P-53), so an older row is of a token that has expired.
pub const ETAG_RETENTION: std::time::Duration = std::time::Duration::from_secs(3_600);

/// A row of `etags`, the gateway's cache (GH-14, 18.1): the last answer to
/// a read, a 200 with an `ETag`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtagRow {
    /// The `ETag` of the answer, as GitHub sent it.
    pub etag: String,
    /// Its `Link`, where it had one: GitHub sends none with a 304 (P-53).
    pub link: Option<String>,
    /// Its body.
    pub body: Vec<u8>,
}

/// The dashboard issue of a repository, and the last write of its body
/// that was recorded (15.5, 8.5, 18.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardRow {
    /// The number of the issue, once the create had its result or the
    /// lookup of 8.5 found it.
    pub issue: Option<u64>,
    /// The body of the write.
    pub body: String,
    /// Whether the write has no result yet: it may or may not have reached
    /// GitHub.
    pub pending: bool,
    /// When the write was recorded.
    pub recorded_at: Timestamp,
}

/// The store of the journal (19.1).
pub trait Store {
    /// Commits one transition in one transaction (ORCH-3).
    ///
    /// # Errors
    ///
    /// [`StoreError::ActiveRunExists`] where a claim meets a non-terminal run
    /// of the issue, [`StoreError::RunMissing`] where the run has no row,
    /// [`StoreError::ActivityNotLive`] where an end or an abandon finds no
    /// live row, or a process finds no live row that lacks one, [`StoreError::OtherRun`] where a record is of another run
    /// than the event, and [`StoreError::Sqlite`] otherwise. Nothing of the
    /// transition is then in the store.
    fn commit(&self, transition: Transition) -> Result<(), StoreError>;

    /// Completes the write `effect` of the outbox: one transaction marks its
    /// row done and commits `transition`, which appends the result event
    /// carrying the effect id (ORCH-3). A write that is done already changes
    /// nothing, and the transition is not committed.
    ///
    /// The result event is that of `transition`, and the store records the
    /// effect id with it.
    ///
    /// # Errors
    ///
    /// [`StoreError::WriteMissing`] where the outbox has no row of
    /// `effect`, [`StoreError::OtherRun`] where it is of another run than
    /// the event, and the errors of [`Store::commit`]. Nothing is then
    /// changed.
    fn complete(&self, effect: EffectId, transition: Transition) -> Result<Completion, StoreError>;

    /// Keeps `retry` as the retry state of the pending write `effect`
    /// (18.1).
    ///
    /// # Errors
    ///
    /// [`StoreError::WriteMissing`] where the outbox holds no pending write
    /// of `effect`.
    fn retry(&self, effect: EffectId, retry: Retry) -> Result<(), StoreError>;

    /// The writes of a run that the outbox holds with no result, in the
    /// order in which they were recorded (ORCH-3).
    ///
    /// # Errors
    ///
    /// Where SQLite fails or a row cannot be read.
    fn pending_writes(&self, run: RunId) -> Result<Vec<PendingWrite>, StoreError>;

    /// The run row of this id.
    ///
    /// # Errors
    ///
    /// [`StoreError::UnknownStateVersion`] where the row is of a version this
    /// release does not know.
    fn run(&self, id: RunId) -> Result<Option<RunRow>, StoreError>;

    /// The non-terminal run of an issue, if there is one.
    ///
    /// # Errors
    ///
    /// As [`Store::run`].
    fn active_run(&self, issue: IssueKey) -> Result<Option<RunRow>, StoreError>;

    /// Every non-terminal run of the store, of whichever issue, in the
    /// order of their claims, which `sf run` names at its start (ORCH-12).
    /// A run whose row is of a version this release does not know is left
    /// out: [`Store::unknown_runs`] names it.
    ///
    /// # Errors
    ///
    /// Where SQLite fails or a row cannot be read.
    fn active_runs(&self) -> Result<Vec<RunRow>, StoreError>;

    /// Every non-terminal run whose row is of a version this release does
    /// not know, in the order of their claims (18.1): none is driven.
    ///
    /// # Errors
    ///
    /// As [`Store::active_runs`].
    fn unknown_runs(&self) -> Result<Vec<UnknownRun>, StoreError>;

    /// Every run of an issue, terminal or not, in the order of their
    /// claims: the claim reads it for the ref that a cancelled run left
    /// (8.2).
    ///
    /// # Errors
    ///
    /// As [`Store::run`].
    fn issue_runs(&self, issue: IssueKey) -> Result<Vec<RunRow>, StoreError>;

    /// The activity row of this id.
    ///
    /// # Errors
    ///
    /// Where SQLite fails or the row cannot be read.
    fn activity(&self, id: ActivityId) -> Result<Option<ActivityRow>, StoreError>;

    /// Every activity that is recorded as live, of whichever run (ORCH-8).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn live_activities(&self) -> Result<Vec<ActivityRow>, StoreError>;

    /// Every activity of a run, live, ended or abandoned, in the order of
    /// their sequence numbers: a new stage execution takes a `<seq>` that
    /// none of them has (ORCH-8).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn activities(&self, run: RunId) -> Result<Vec<ActivityRow>, StoreError>;

    /// The `spend` rows of a run, in the order written.
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn spend(&self, run: RunId) -> Result<Vec<SpendRecord>, StoreError>;

    /// The spend of an issue: the sum over its runs, the cancelled ones among
    /// them (BUD-7).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn issue_spend(&self, issue: IssueKey) -> Result<Usage, StoreError>;

    /// The dollars, in millionths, of the `spend` rows whose time lies from
    /// `from` to before `to`, summed for each repository that spent in that
    /// span, the runs that ended among them: the spend of a UTC day that
    /// the daily limits of section 14 hold (BUD-2, BUD-4).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn spend_by_repository(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(RepoId, u64)>, StoreError>;

    /// Records a plan-limit pause (8.3).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn record_pause(&self, pause: &PlanPause) -> Result<(), StoreError>;

    /// The latest time until which a plan-limit pause that the store records
    /// holds, past or not, or `None` where it records none (8.3).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn pause_until(&self) -> Result<Option<Timestamp>, StoreError>;

    /// Every plan-limit pause that the store records, in the order recorded.
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn pauses(&self) -> Result<Vec<PlanPause>, StoreError>;

    /// Records `stop` as the stop of the daemon's dispatch, in place of the
    /// one recorded, or with `None` that dispatch is not stopped (13.7).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn record_dispatch(&self, stop: Option<DispatchStop>) -> Result<(), StoreError>;

    /// The stop of the daemon's dispatch that the store records, or `None`
    /// where it records none (13.7).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`], and [`StoreError::Corrupt`] for a stop that
    /// this build does not know.
    fn dispatch(&self) -> Result<Option<DispatchStop>, StoreError>;

    /// Records `probe` as the last capability probe of `repo`, in place of
    /// the one recorded (4.3).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn record_probe(&self, repo: RepoId, probe: &Probe) -> Result<(), StoreError>;

    /// The last capability probe of `repo`, or `None` where the store
    /// records none (4.3).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`], and [`StoreError::Corrupt`] for a label or
    /// a feature that this build does not know.
    fn probe(&self, repo: RepoId) -> Result<Option<Probe>, StoreError>;

    /// Whether the capability probe of `repo` is due at `now`: where the
    /// store records none, and where the last is a day old (4.3).
    ///
    /// # Errors
    ///
    /// As [`Store::probe`].
    fn probe_due(&self, repo: RepoId, now: Timestamp) -> Result<bool, StoreError> {
        Ok(probe::due(self.probe(repo)?.map(|probe| probe.at), now))
    }

    /// Records `record` as the last detection of the enforcement mode of
    /// `repo`, in place of the one recorded (4.1, 18.1).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn record_mode(&self, repo: RepoId, record: &Record) -> Result<(), StoreError>;

    /// The last detection of the enforcement mode of `repo`, or `None`
    /// where the store records none (4.1, 18.1).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`], and [`StoreError::Corrupt`] for a mode that
    /// this build does not know or rulesets that do not read.
    fn mode(&self, repo: RepoId) -> Result<Option<Record>, StoreError>;

    /// Records `row` as the dashboard issue of `repo` and the last write of
    /// its body, in place of the one recorded (15.5, 18.1).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn record_dashboard(&self, repo: RepoId, row: &DashboardRow) -> Result<(), StoreError>;

    /// The dashboard issue of `repo` and the last write of its body that
    /// was recorded, or `None` where the store records none (15.5, 18.1).
    ///
    /// # Errors
    ///
    /// As [`Store::activity`].
    fn dashboard(&self, repo: RepoId) -> Result<Option<DashboardRow>, StoreError>;
}
