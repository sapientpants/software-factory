//! The Store trait, SQLite journal, outbox and migrations (SPEC 19.1).
//!
//! The store is SQLite in WAL mode, which one writer thread reads and writes
//! (18.1). Through M1 it holds four tables of 18.1, in the form that they
//! have there (ORCH-6): `runs`, `events`, `activities` and `spend`. The
//! outbox arrives with M2.
//!
//! The `runs` row is the authoritative run state (ORCH-2), and `events` is an
//! audit record: the [`Store`] has no call that reads an event back. One
//! [`Transition`] is committed in one transaction: its event is appended,
//! the run row is inserted or updated, and the activity and spend records
//! that it carries are written (ORCH-3). Either all of it is in the store or
//! none of it is.
//!
//! [`SqliteStore::open`] takes the store lock first, an exclusive lock on the
//! data directory, so a second process that opens the same store fails with
//! [`StoreError::Locked`] (8.2, CLI-3).

mod codec;
mod lock;
mod schema;
mod sqlite;

use std::path::PathBuf;

use factory_core::enforcement::Mode;
use factory_core::engine::{
    ActivityId, ActivityOutcome, IssueKey, ReviewId, Rounds, RunId, RunStatus, Sha, Stage,
    Timestamp,
};

pub use factory_core::usage::{SpendKind, Usage};
pub use sqlite::{STORE_FILE, SqliteStore};

/// The version of the form in which this release writes a `runs` row
/// (18.1). A row of another version is reported as
/// [`StoreError::UnknownStateVersion`].
pub const STATE_VERSION: u32 = 1;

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
    /// The deadline of the current stage, where it has one (ORCH-3). One
    /// run waits on one stage at a time, so one column holds the deadlines of
    /// 18.1.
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
    /// The sums of the run's `spend` rows (ORCH-6). The store keeps them: a
    /// row that is inserted or updated has its sums left as the store holds
    /// them, and a new row starts at zero.
    pub spend: Usage,
}

/// What a transition does to the `runs` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunWrite {
    /// The claim inserts the row (step 2 of 8.2).
    Insert(RunRow),
    /// Every other transition updates it. The issue, the claim time and the
    /// sums of spend are not changed.
    Update(RunRow),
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
    /// A record of a transition is of another run than its event.
    #[error("a record of the transition of run {0:?} is of another run")]
    OtherRun(RunId),
    /// The row was written in a form that this release does not know (18.1).
    /// The run and its issue are given, so that the caller can move the run
    /// to `needs-human` with `infrastructure`.
    #[error("run {run:?} has state version {version}, which this release does not know")]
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
    ///
    /// # Errors
    ///
    /// As [`Store::run`].
    fn active_runs(&self) -> Result<Vec<RunRow>, StoreError>;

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
}
