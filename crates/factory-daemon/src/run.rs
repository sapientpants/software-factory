//! `sf run <owner/repo#n>` (CLI-3, 8.8), as far as this build has made it:
//! the start of ORCH-8, the claim (8.2) with its status comment (5.4), the
//! stages of M1a's pipeline to `publish`, the wait at `ci` (ORCH-12), the
//! stage `ready` (7.3), the wait at `human_review` with the test-merge of
//! 12.3 and the return of a review that requests changes (ORCH-10), and the
//! finish of a run whose pull request is merged, in `done` (ORCH-9). It is
//! the first join of the engine, the store and the GitHub adapter.
//!
//! - Before anything else the value of the subscription token is read, and
//!   a value that is too short ends the command (SEC-13).
//! - The store lock is taken (ORCH-8, step 1), and every activity that the
//!   store records as live, of whichever run, is reaped, as [`reap`] says,
//!   before anything is read of GitHub (ORCH-8, step 2). No stage starts
//!   until the sweep is empty, and what was reaped is reported first.
//! - Every other non-terminal run of the store is named, with its issue and
//!   its stage (ORCH-12), from the store alone.
//! - The capability probe of the repository is made and recorded in the
//!   store (4.3), which reads its labels (GH-3a), as `sf run` does at its
//!   start. A label that is missing ends the claim.
//! - Where the store holds a non-terminal run of the issue at the stage
//!   `claim`, the claim is completed (ORCH-8, step 3). Where it holds one at
//!   another stage, nothing is claimed anew.
//! - On a run that exists, the claim of which is complete, GitHub is read
//!   before any stage starts, and the rows of 7.7 that the read finds are
//!   answered as ORCH-9 says, as its module `observe` says: a merged pull
//!   request finishes the run with the writes of step 4 of 12.3, a closed
//!   issue or `state:triage` cancels it, a title or a body changed after
//!   the pull request is ready is noted in the status comment, and each of
//!   the other rows but `state:ready` stops it (ORCH-11). A run that is
//!   finished or cancelled is reported, and `sf run` exits with 0 and
//!   claims nothing in the same invocation.
//! - Otherwise step 1 of 8.2 is made in its order: the rules on the name of
//!   the work branch (GH-22); the issue as GH-21 reads it, held to rules 1,
//!   2, 6 and 7 of 5.3 under SEC-1; the snapshot, with the tier, the risk
//!   and the type under SEC-1; the head of the default branch, both
//!   `base_sha` and `policy_sha`; the base tree (WS-13); the toolchain and
//!   the check tools that the policy at that commit names (WS-7, WS-7a) and
//!   the row of the price table for the model of each stage that this build
//!   runs a session of (BUD-3); and the sanitisation of the snapshot, with
//!   the rules of WI-4 over the title and the body as
//!   sanitised (SEC-4). A claim that ends there writes nothing, to the store
//!   or to GitHub, and the report names every failed rule and every entry of
//!   a rule list (ORCH-11).
//! - Step 2 inserts the run row with what the claim read, in one transaction
//!   with its event (ORCH-3, ORCH-6). The run's state is the engine's: the row
//!   is made from what [`engine::step`] makes of [`Event::Claim`].
//! - Steps 3 to 5 are the writes that [`engine::step`] returns, each made
//!   by the one executor of `sf run`, as its module `execute` says, in the
//!   order returned, through the serial queue of GH-13 and under its key of
//!   8.5, with no outbox (ORCH-7). The attempt of
//!   the create is on the row before the create is sent. The result of each
//!   write is an [`Event::WriteCompleted`], committed with the row in one
//!   transaction, and the row leaves `claim` only when every write has its
//!   result. A Transient failure that the gateway's retries did not end
//!   reaches no engine (8.6): the command ends, the row keeps `claim`, and
//!   the next `sf run` completes the claim.
//! - The status comment is edited in place at the start of each stage,
//!   before its stage execution starts, at `ci`, at each return and stop,
//!   whose report it takes as its last error before the transaction that
//!   commits it, and when the run ends, as its module `status` says (GH-4,
//!   ORCH-10, ORCH-11). Every write of every stage, of a return, of a stop,
//!   of `done` and of a cancel is made by the one executor, as the claim's
//!   are.
//!
//! `sf run` goes on with a run through its module `driver`, which advances
//! the run from its row by one stage execution or as far as one wait, finds
//! its repository from the run, and returns what happened as data. What
//! belongs to this invocation stays here: the issue that the command names,
//! the claim of a new run of it, the start from which the `ci` wait is
//! counted, the other non-terminal runs that it names, the report made from
//! what the advances came to, and the exit status (CLI-3).
//!
//! A claim that is complete leaves the run at `implement`, and `sf run` goes
//! on there in the same invocation, as it does on a run of the store at
//! `implement` (ORCH-8, step 3): one implementer session, as
//! [`implement`] says. A session that returns a result with the status
//! `success` leaves the run at `capture`, and `sf run` goes on there, as it
//! does on a run of the store at `capture`: one capture, as its module
//! `capture` says. A capture that builds a candidate leaves the run at
//! `integrity`, and `sf run` goes on there, as it does on a run of the store
//! at `integrity`: the path rules and the literal-token scan, as its module
//! `integrity` says. A check that passes or flags leaves the run at
//! `verify`, and `sf run` goes on there, as it does on a run of the store at
//! `verify`: the setup and the verify commands on an export of the
//! candidate, as its module `verify` says. A verify that passes leaves the
//! run at `publish`, and `sf run` goes on there, as it does on a run of the
//! store at `publish`: the push of the candidate, the draft pull request
//! and the three factory checks, as its module `publish` says. A publish
//! leaves the run at `ci`, and `sf run` waits there, as it does on a run of
//! the store at `ci`: it polls the check runs of the head and reads GitHub as ORCH-9 says, as its
//! module `ci` says (ORCH-12). Every required check satisfied leaves the run
//! at `ready`, and `sf run` goes on there, as it does on a run of the store
//! at `ready`: the manifest, the mark of ready, `state:in-review` and the
//! review request, as its module `ready` says (7.3). The run then enters
//! `human_review`, and `sf run` reports that the pull request is ready for
//! review and exits with 0 (ORCH-12). On a run of the store at
//! `human_review` it makes the test-merge of 12.3 once, as its module
//! `review` says: a clean one leaves the run waiting for the human's merge,
//! and `sf run` reports that and exits with 0; one that conflicts stops the
//! run (ORCH-11). A check still missing at the end of the wait stops the run at
//! `ci` (ORCH-11). A session that returns no result to capture, a capture
//! that rejects, one that finds nothing changed, an integrity `fail`, a
//! failed verify and a red required check return the run to `implement`
//! (ORCH-10), the last with the tail of the failing step of its job (VAL-9),
//! and the next round publishes to the same pull request (7.6); a failed
//! setup command, a result with the
//! status `needs_human`, a capture that runs into its timeout, a capture or
//! a verify that cannot run, a hit of the scan and a workflow change in a
//! `type:ci` issue stop it (ORCH-11), as do a foreign commit on the work
//! branch, a push that GitHub refuses and a hit in the title or the body of
//! the pull request. A run whose row
//! records a hit reports it again and starts no stage (SEC-13). Each is
//! reported, and `sf run` exits with a failure. A stage execution that a
//! reap or a shutdown cut off starts again as a new one, whose handoff says
//! so where it is a session's (ORCH-8).
//!
//! SIGINT and SIGTERM cancel [`Inputs::shutdown`] (19.3). Before an activity
//! is live, what `sf run` was doing is dropped, as a kill would end it, and
//! the next `sf run` goes on from the store (ORCH-7). A live activity is
//! stopped by the stop sequence (AG-12) and recorded as ended, with the
//! outcome `interrupted`; the run keeps its stage. The lock is released as
//! the process exits.

use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use factory_agent::session::Token;
use factory_core::base_tree::{self, Fault};
use factory_core::ci::CheckState;
use factory_core::config::{OperatorConfig, RequiredCheck};
use factory_core::ecosystem::HostTriple;
use factory_core::enforcement::Detection;
use factory_core::engine::{
    self, CancelCause, CiConclusion, Clock, Effect, EngineConfig, Event, IdGen, IssueKey, Mode,
    RepoId, Rest, Return, RunId, RunStatus, Sha, Stage, State, Timestamp, WriteOutcome,
};
use factory_core::integrity::Listing;
use factory_core::issue::{ClaimRule, IdFault, Reason, claim_rules};
use factory_core::labels::{IN_PROGRESS, Missing as MissingLabel};
use factory_core::literal_scan::Scan;
use factory_core::policy::{self, EcosystemName, SessionStage};
use factory_core::probe::Probe;
use factory_core::readiness::{
    Account, Authority, Classes, Place, Refusal, Risk, Tier, accounts, approval, classes,
};
use factory_core::snapshot::{Content, Removed, Sanitised, Snapshot, SnapshotComment, snapshot};
use factory_github::app::{App, Repository};
use factory_github::commit::PolicyFault;
use factory_github::gateway::{Backoff, Budget, Cache, Cached, Failure, Gateway, Scope};
use factory_github::key::AppKey;
use factory_github::reads::{BranchRule, work_branch};
use factory_github::timer::{SystemTimer, Timer};
use factory_store::{
    EngineRun, NewEvent, RunRow, RunWrite, SqliteStore, Store, StoredSnapshot, Transition,
    UnknownRun, Usage,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::advisory;
use crate::failpoint;
use crate::host::{self, Directories};
use crate::sandbox_exec;

mod at_commit;
mod capture;
mod checks;
mod ci;
mod command;
pub mod driver;
mod execute;
mod follow_ups;
pub mod implement;
mod integrity;
mod manifest;
mod observe;
mod planner;
pub(crate) use observe::Settled;
mod publish;
mod ready;
pub mod reap;
mod review;
mod reviewer;
mod status;
mod verify;

use driver::{Advanced, Driver, Going, Parts};
use execute::{Executor, Pass};
use implement::Sessions;
use reap::Reaped;

/// The issue that `sf run` is given, `owner/repo#n` (17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub repository: Repository,
    pub number: u64,
}

impl Target {
    /// The target that `text` writes, where it has the form `owner/repo#n`
    /// with a number above 0.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (repository, digits) = text.rsplit_once('#')?;
        if digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(Self {
            repository: Repository::parse(repository)?,
            number: digits.parse().ok()?,
        })
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}#{}", self.repository, self.number)
    }
}

/// A non-terminal run of the store other than that of the issue named,
/// which `sf run` names at its start (ORCH-12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherRun {
    pub run: RunId,
    pub issue: IssueKey,
    pub stage: Stage,
}

/// Why step 1 of the claim ended, with no run row and nothing written to
/// GitHub (8.2, ORCH-11).
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    /// The repository lacks labels of 5.2 (GH-3a).
    Labels(Vec<MissingLabel>),
    /// GitHub lists rules for the name of the work branch (GH-22).
    BranchRules {
        branch: String,
        rules: Vec<BranchRule>,
    },
    /// The issue fails rules of 5.3 (SEC-1, SEC-2).
    Issue(Vec<Refusal>),
    /// The base tree holds what WS-13 refuses.
    BaseTree { commit: Sha, faults: Vec<Fault> },
    /// The commit holds no valid policy (16.3).
    Policy { commit: Sha, fault: PolicyFault },
    /// The host lacks the toolchain or a check tool (WS-7, WS-7a), or the
    /// price table a row (BUD-3): each thing missing, in that order.
    Host { commit: Sha, missing: Vec<String> },
    /// The issue fails rules of WI-4.
    Rules(Vec<ClaimRule>),
}

/// How `sf run` came out.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The command did nothing: the operator configuration, the token, the
    /// target or the store refused it.
    Refused(String),
    /// A request to GitHub, or the store, failed during the claim.
    Failed(String),
    /// Step 1 of the claim ended (8.2).
    Ended(Ended),
    /// The claim is complete: the ref and the labels are written, and the
    /// run stands at `implement` (8.2). `sf run` reports this where it was
    /// given nothing to run a session with ([`Inputs::sessions`]).
    Claimed {
        run: RunId,
        stage: Stage,
        branch: String,
    },
    /// A write of the claim stopped the run (ORCH-11): the row keeps its
    /// stage, or is closed as `cancelled` for a ref that the run did not
    /// make (8.2).
    Stopped {
        run: RunId,
        stage: Stage,
        status: RunStatus,
        stop: WriteStop,
    },
    /// The store holds a non-terminal run of the issue at a stage past
    /// `ci`, so nothing was claimed anew. Going on from that stage is not
    /// built.
    Exists { run: RunId, stage: Stage },
    /// The session of `implement` returned a result with the status
    /// `success`, and the run stands at the stage that follows, `capture`,
    /// which this build does not start.
    Implemented {
        run: RunId,
        stage: Stage,
        /// The result's summary.
        summary: String,
        session: SessionReport,
    },
    /// The candidate is pushed and the draft pull request written, and the
    /// run waited at `ci` (ORCH-12): every required check satisfied, the
    /// writes of `ready` made the pull request ready for review, the run
    /// stands at `human_review`, and `sf run` exits with 0. A check still
    /// missing at the end of the wait (ORCH-11) leaves the run at `ci`, and
    /// `sf run` exits with a failure.
    /// A red check is a [`Outcome::Returned`].
    Published {
        run: RunId,
        stage: Stage,
        published: Published,
        /// The verify that this `sf run` made before it published, where it
        /// made one.
        verified: Option<Box<Verified>>,
        /// The `ci` wait that this `sf run` made, where it made one: none of
        /// a run that it found at `ready`.
        wait: Option<Wait>,
    },
    /// The session returned no result to capture, capture rejected or
    /// found nothing changed, a gate failed, or a required check is red, and
    /// the run returned to `implement` with its feedback (ORCH-10).
    Returned {
        run: RunId,
        cause: Return,
        /// The feedback file, which the next session's handoff block takes.
        feedback: PathBuf,
        /// The session that returned, or whose work capture returned, where
        /// this `sf run` ran it.
        session: Option<SessionReport>,
        /// The `ci` wait that found the red check, of a return from `ci`.
        wait: Option<Box<Wait>>,
    },
    /// The stage execution of `implement` stopped the run in its stage
    /// (ORCH-11).
    Halted {
        run: RunId,
        stage: Stage,
        halt: Halt,
    },
    /// The run's pull request is merged, and the run entered `done` with
    /// the writes of step 4 of 12.3: the issue closed where it was open, the
    /// work branch deleted and the final status comment (7.7, ORCH-9). `sf
    /// run` exits with 0.
    Finished {
        run: RunId,
        pull_request: u64,
        /// The head of the pull request that was merged.
        head: Option<Sha>,
        /// Whether that head is not the one that the factory last pushed.
        foreign_merge: bool,
        /// Whether this `sf run` closed the issue, which the merge had not.
        issue_closed: bool,
        /// The work branch, where this `sf run` deleted it, which GitHub had
        /// not.
        branch_deleted: Option<String>,
    },
    /// The run rests in `human_review`: the read of ORCH-9 ended nothing,
    /// and the test-merge of 12.3 is clean. The human merges, so `sf run`
    /// reports that the run waits and exits with 0 (ORCH-12).
    Waiting {
        run: RunId,
        /// The pull request that is ready for review.
        published: Published,
        /// The head of the default branch that the head was merged into.
        onto: Sha,
        /// The tree of the test-merge.
        tree: Sha,
        /// Whether the title or the body changed after the pull request
        /// was ready, which the status comment notes (ORCH-9).
        edited: bool,
    },
    /// The test-merge of 12.3 conflicts, or its tree fails a test of WS-12
    /// or WS-13, and the run stops in `human_review` (ORCH-11).
    Conflicted {
        run: RunId,
        published: Published,
        conflict: Conflict,
    },
    /// The review that would start a round holds the value of the
    /// literal-token scan, and the run stops in `human_review` (SEC-13,
    /// ORCH-11). No session and no text for GitHub is given the review.
    Withheld {
        run: RunId,
        published: Published,
        /// The id of the review.
        review: u64,
        /// Where the review holds the value, never the value.
        places: Vec<String>,
    },
    /// The issue was closed, or carries `state:triage`, and the run is
    /// cancelled: its pull request is closed and the state label that it
    /// had set is taken from the issue (7.7, ORCH-9). `sf run` exits with 0.
    Cancelled {
        run: RunId,
        stage: Stage,
        cause: CancelCause,
        /// The pull request that the cancel closed, where the run had one.
        pull_request: Option<u64>,
        /// The run's pull request where GitHub did not give it to the App,
        /// which the cancel left as it is (ORCH-9, D-63).
        unreadable: Option<u64>,
        /// The labels that the cancel took from the issue.
        removed: Vec<String>,
    },
    /// The read of GitHub found a row of 7.7 that stops the run in its stage
    /// (ORCH-9, ORCH-11).
    Found {
        run: RunId,
        stage: Stage,
        found: Found,
    },
    /// SIGINT or SIGTERM reached `sf run` (19.3, ORCH-8). The run, where one
    /// was claimed or found, keeps its stage, which the next `sf run` starts
    /// over.
    Interrupted {
        run: Option<RunId>,
        stage: Option<Stage>,
        /// The stage execution that the stop sequence ended and that is
        /// recorded as ended, where one was live.
        seq: Option<u64>,
    },
}

/// A row of 7.7 that the read of ORCH-9 found, and that stops the run in
/// its stage (ORCH-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The issue carries `state:needs-human`.
    NeedsHuman,
    /// The issue carries `factory:hold`, in the place of the freeze.
    Hold,
    /// The issue carries `factory:restart`; the reset is M2's, and the
    /// label is left as it is.
    Restart,
    /// The `tier:*`, `risk:*` and `type:*` labels are not those that the
    /// claim recorded: both sets, sorted.
    Classes {
        claimed: Vec<String>,
        carried: Vec<String>,
    },
    /// The title or the body changed since the claim (SEC-4).
    TitleOrBody,
    /// The pull request was closed without a merge.
    PullRequestClosed { number: u64 },
    /// The head of the work branch is none that the factory created or
    /// pushed, or the branch is gone: the head, where there is one.
    ForeignCommit { branch: String, sha: Option<Sha> },
}

/// A test-merge that counts as a conflict (12.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The head of the pull request, which the factory last pushed.
    pub head: Sha,
    /// The head of the default branch that it was merged into.
    pub onto: Sha,
    /// The paths that conflict, of a merge that conflicts.
    pub paths: Vec<String>,
    /// What WS-12 and WS-13 rejected in the tree of a clean merge.
    pub rejections: Vec<String>,
}

/// A verify that passed on the export of the candidate (11.2), with what
/// this `sf run` made before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub candidate: Sha,
    pub tree: Sha,
    /// The stage execution of the verify.
    pub seq: u64,
    /// The export that it ran on (WS-14).
    pub export: PathBuf,
    /// The verify commands, in the order run.
    pub commands: Vec<String>,
    /// Each rule that flagged the candidate, with its listing (VAL-3), where
    /// this `sf run` made the integrity check.
    pub flags: Option<Vec<Flag>>,
    /// The capture that built the candidate, where this `sf run` made it.
    pub captured: Option<Capture>,
}

/// The draft pull request of a published run (9.4, ORCH-12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    /// The work branch.
    pub branch: String,
    pub pull_request: u64,
    /// Its page.
    pub url: String,
    /// The head that the factory last pushed.
    pub head: Option<Sha>,
    /// Whether this `sf run` published it, and not an earlier one.
    pub now: bool,
    /// Whether this `sf run` created the pull request, and found none open.
    pub created: bool,
    /// The approver from whom review is requested, once the pull request
    /// is ready for review and the run stands at `human_review` (4.2).
    pub reviewer: Option<String>,
}

/// A rule of 11.3 that flagged the candidate, with the listing that the
/// pull request names (VAL-3, VAL-3b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flag {
    /// The rule, by its name.
    pub rule: &'static str,
    pub listing: Listing,
}

/// What the `ci` wait of this `sf run` read, and how it ended (ORCH-12,
/// VAL-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// The head that the factory last pushed, whose check runs were read.
    pub head: Sha,
    /// Each required check, with where it stood at the last poll.
    pub checks: Vec<(RequiredCheck, CheckState)>,
    /// How the wait ended.
    pub ended: CiConclusion,
    /// `[ci] timeout_secs` of the policy.
    pub timeout_secs: u64,
    /// How many polls this `sf run` made.
    pub polls: u32,
}

/// A capture that built the candidate, journalled on the run row before
/// any push (9.4, ORCH-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    /// The stage execution of the capture.
    pub seq: u64,
    /// The session whose work was captured, with the summary of its result,
    /// where this `sf run` ran it.
    pub session: Option<(String, SessionReport)>,
}

/// Where a session of `implement` left its records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionReport {
    /// The stage execution's `<seq>`.
    pub seq: u64,
    /// The session's id, the UUID of `--session-id` (AG-1), which names it in
    /// `events.jsonl` (AG-6). It is no credential.
    pub uuid: String,
    /// `events.jsonl` of the run (AG-6).
    pub events: PathBuf,
    /// The log of the session's stderr (AG-13).
    pub stderr: PathBuf,
    /// How many requests the egress proxy refused during the activity.
    pub denied: usize,
    /// The run's denied-request log (SEC-10b).
    pub denied_log: PathBuf,
}

/// Why the stage execution of `implement` stopped the run (ORCH-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Halt {
    /// A setup command failed (WS-4): the command, how it failed and the log
    /// of the setup.
    SetupFailed {
        command: String,
        how: String,
        log: PathBuf,
    },
    /// The session returned a result with the status `needs_human` (7.5),
    /// with its questions.
    NeedsHuman {
        questions: Vec<String>,
        session: SessionReport,
    },
    /// The staging step of a capture ran into its timeout, of this many
    /// seconds: the activity is abandoned, and the next `sf run` starts
    /// `capture` over (9.4, ORCH-11).
    CaptureTimedOut { seconds: u64 },
    /// A capture could not run (8.6): what failed.
    CouldNotRun { error: String },
    /// The reviewer's session gave no result that the gate reads (8.6), and
    /// the run stops at `review` (ORCH-11): why, and the session.
    Reviewer {
        cause: Return,
        session: SessionReport,
    },
    /// The planner's session gave no plan (8.6), and the run stops at
    /// `plan` (ORCH-11): why, what the checks refused of its result where
    /// they refused it, and the session.
    Planner {
        cause: Return,
        failure: Option<String>,
        session: SessionReport,
    },
    /// The literal-token scan found the value in the candidate (SEC-13):
    /// the places, never the value. A run of the store whose row records a
    /// hit is reported so again, and starts no stage.
    Hit { places: Vec<String> },
    /// The integrity check failed for a workflow change in a `type:ci`
    /// issue (11.3, ORCH-11): the candidate, which lies in `host.git`, and
    /// the paths of the workflow rule.
    WorkflowChange {
        candidate: Sha,
        host_git: PathBuf,
        paths: Vec<String>,
    },
}

/// Why a write of the claim or of `publish` stopped the run.
#[derive(Debug, Clone, PartialEq)]
pub enum WriteStop {
    /// A Deterministic failure (8.6): a 401, a 403, a 422 or another
    /// status that no retry helps, with what GitHub said.
    Failed { error: String },
    /// GitHub refused the create while the ref is absent (8.2): its
    /// message, and what a second read of the rules on the name of the work
    /// branch listed, or why that read failed (GH-22).
    CreateRefused {
        branch: String,
        message: String,
        rules: Result<Vec<BranchRule>, String>,
    },
    /// The ref exists and this run did not make it (8.2): the run is closed
    /// as `cancelled` and the issue keeps `state:ready` (ORCH-11).
    ForeignRef { branch: String, sha: Sha },
    /// GitHub refused the push (GH-22, 8.6): the lines that git printed
    /// from it, which name the rule, and git's line of the ref.
    PushRefused { branch: String, lines: Vec<String> },
    /// The head of the work branch is none that the factory pushed or
    /// created, or the branch is gone, so nothing is pushed over it (8.5,
    /// ORCH-9): the head, where there is one.
    ForeignCommit { branch: String, sha: Option<Sha> },
}

/// What `sf run` reports (CLI-3).
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The issue, `owner/repo#n`.
    pub target: String,
    /// What step 2 of the start reaped (ORCH-8).
    pub reaped: Vec<Reaped>,
    /// The other non-terminal runs of the store (ORCH-12).
    pub others: Vec<OtherRun>,
    /// The non-terminal runs whose rows are of a version this build does
    /// not know, which are not driven (18.1).
    pub unknown: Vec<UnknownRun>,
    /// The fetch of the advisory database, where it failed (VAL-1a).
    pub advisory: Option<advisory::Failure>,
    pub outcome: Outcome,
}

impl Report {
    fn refused(target: &Target, text: String) -> Self {
        Self {
            target: target.to_string(),
            reaped: Vec::new(),
            others: Vec::new(),
            unknown: Vec::new(),
            advisory: None,
            outcome: Outcome::Refused(text),
        }
    }

    /// Whether `sf run` exits with 0: a run whose required checks are
    /// satisfied, which stands at `human_review` once the writes of `ready`
    /// have their results, where `sf run` ends (ORCH-12), and one that is
    /// finished or cancelled (ORCH-9).
    /// Every other outcome of this build is a failure (CLI-3, ORCH-10,
    /// ORCH-11).
    #[must_use]
    pub fn succeeded(&self) -> bool {
        match &self.outcome {
            Outcome::Published { wait, .. } => wait
                .as_ref()
                .is_none_or(|wait| wait.ended == CiConclusion::Green),
            Outcome::Finished { .. } | Outcome::Cancelled { .. } | Outcome::Waiting { .. } => true,
            _ => false,
        }
    }

    /// The status to exit with ([`Report::succeeded`]).
    pub fn exit_code(&self) -> ExitCode {
        if self.succeeded() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    /// The report for the terminal.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for reaped in &self.reaped {
            let _ = writeln!(text, "{}", reaped.text());
        }
        if let Some(failure) = &self.advisory {
            let _ = writeln!(text, "{}", failure.text());
        }
        for unknown in &self.unknown {
            let _ = writeln!(
                text,
                "sf run: run {} of issue #{} of repository {} has state version {}, which this \
                 build does not know; it is not driven (18.1)",
                run_id_text(unknown.run),
                unknown.issue.number,
                unknown.issue.repo.0,
                unknown.version,
            );
        }
        for other in &self.others {
            let _ = writeln!(
                text,
                "sf run: run {} of issue #{} of repository {} is not terminal; its stage is `{}`",
                run_id_text(other.run),
                other.issue.number,
                other.issue.repo.0,
                other.stage.name(),
            );
        }
        text.push_str(&outcome_text(&self.target, &self.outcome));
        text
    }

    /// The report as data (CLI-3).
    #[must_use]
    pub fn json(&self) -> String {
        let target = &self.target;
        let others: Vec<Value> = self
            .others
            .iter()
            .map(|other| {
                json!({
                    "run": run_id_text(other.run),
                    "repository_id": other.issue.repo.0,
                    "issue": other.issue.number,
                    "stage": other.stage.name(),
                })
            })
            .collect();
        let outcome = match &self.outcome {
            Outcome::Refused(why) => json!({ "outcome": "refused", "error": why }),
            Outcome::Failed(why) => json!({ "outcome": "failed", "error": why }),
            Outcome::Ended(ended) => {
                let mut value = json!({
                    "outcome": "claim_ended",
                    "reason": ended.kind(),
                    "text": ended.headline(),
                    "items": ended.items().into_iter().map(Item::json).collect::<Vec<_>>(),
                });
                if let Ended::BaseTree { commit, .. }
                | Ended::Policy { commit, .. }
                | Ended::Host { commit, .. } = ended
                {
                    value["commit"] = json!(commit.0);
                }
                if let Ended::BranchRules { branch, .. } = ended {
                    value["branch"] = json!(branch);
                }
                value
            }
            Outcome::Claimed { run, stage, branch } => json!({
                "outcome": "claimed",
                "run": run_id_text(*run),
                "stage": stage.name(),
                "branch": branch,
                "text": "the claim is complete; the session of `implement` is not built, so the \
                         run stops here",
            }),
            Outcome::Stopped {
                run,
                stage,
                status,
                stop,
            } => {
                let mut value = json!({
                    "outcome": if *status == RunStatus::Cancelled { "cancelled" } else { "stopped" },
                    "run": run_id_text(*run),
                    "stage": stage.name(),
                    "reason": stop.kind(),
                    "text": stop.headline(target, *run, *stage),
                    "way_on": stop.way_on(),
                    "items": stop.items().into_iter().map(Item::json).collect::<Vec<_>>(),
                });
                match stop {
                    WriteStop::Failed { error } => value["error"] = json!(error),
                    WriteStop::CreateRefused {
                        branch, message, ..
                    } => {
                        value["branch"] = json!(branch);
                        value["error"] = json!(message);
                    }
                    WriteStop::ForeignRef { branch, sha } => {
                        value["branch"] = json!(branch);
                        value["sha"] = json!(sha.0);
                    }
                    WriteStop::PushRefused { branch, lines } => {
                        value["branch"] = json!(branch);
                        value["lines"] = json!(lines);
                    }
                    WriteStop::ForeignCommit { branch, sha } => {
                        value["branch"] = json!(branch);
                        value["sha"] = json!(sha.as_ref().map(|sha| &sha.0));
                    }
                }
                value
            }
            Outcome::Exists { run, stage } => json!({
                "outcome": "exists",
                "run": run_id_text(*run),
                "stage": stage.name(),
                "text": "the issue has a non-terminal run, so nothing is claimed anew; going on \
                         from its stage is not built",
            }),
            Outcome::Implemented {
                run,
                stage,
                summary,
                session,
            } => json!({
                "outcome": "implemented",
                "run": run_id_text(*run),
                "stage": stage.name(),
                "summary": summary,
                "session": session_json(session),
                "text": "the session ended with `success`; the next stage is not built, so the \
                         run stops here",
            }),
            Outcome::Published {
                run,
                stage,
                published,
                verified,
                wait,
            } => {
                let (outcome, reason) = match wait.as_ref().map(|wait| wait.ended) {
                    None | Some(CiConclusion::Green) => ("published", None),
                    Some(CiConclusion::Red) => ("red_check", Some("red_check")),
                    Some(CiConclusion::Missing) => ("stopped", Some("checks_missing")),
                };
                json!({
                    "outcome": outcome,
                    "reason": reason,
                    "run": run_id_text(*run),
                    "stage": stage.name(),
                    "branch": published.branch,
                    "pull_request": published.pull_request,
                    "url": published.url,
                    "head": published.head.as_ref().map(|head| &head.0),
                    "now": published.now,
                    "created": published.created,
                    "verified": verified.as_deref().map(verified_json),
                    "checks": wait.as_ref().map(|wait| json!({
                        "head": wait.head.0,
                        "conclusion": ci::conclusion_name(wait.ended),
                        "required": ci::checks_json(&wait.checks),
                        "timeout_secs": wait.timeout_secs,
                        "polls": wait.polls,
                    })),
                    "reviewer": published.reviewer,
                    "text": wait_text(wait.as_ref(), published.reviewer.as_deref()),
                })
            }
            Outcome::Returned {
                run,
                cause,
                feedback,
                session,
                wait,
            } => json!({
                "outcome": "returned",
                "run": run_id_text(*run),
                "stage": Stage::Implement.name(),
                "reason": return_name(*cause),
                "text": return_text(*cause),
                "feedback": feedback,
                "session": session.as_ref().map(session_json),
                "checks": wait.as_ref().map(|wait| json!({
                    "head": wait.head.0,
                    "conclusion": ci::conclusion_name(wait.ended),
                    "required": ci::checks_json(&wait.checks),
                    "timeout_secs": wait.timeout_secs,
                    "polls": wait.polls,
                })),
            }),
            Outcome::Finished {
                run,
                pull_request,
                head,
                foreign_merge,
                issue_closed,
                branch_deleted,
            } => json!({
                "outcome": "done",
                "run": run_id_text(*run),
                "stage": Stage::Done.name(),
                "pull_request": pull_request,
                "head": head.as_ref().map(|head| &head.0),
                "foreign_merge": foreign_merge,
                "issue_closed": issue_closed,
                "branch_deleted": branch_deleted.is_some(),
                "branch": branch_deleted,
                "text": "the pull request is merged, and the run is done (7.7, ORCH-9)",
            }),
            Outcome::Waiting {
                run,
                published,
                onto,
                tree,
                edited,
            } => json!({
                "outcome": "waiting",
                "run": run_id_text(*run),
                "stage": Stage::HumanReview.name(),
                "branch": published.branch,
                "pull_request": published.pull_request,
                "url": published.url,
                "head": published.head.as_ref().map(|head| &head.0),
                "reviewer": published.reviewer,
                "test_merge": { "onto": onto.0, "tree": tree.0, "conflict": false },
                "edited": edited,
                "text": "the run waits in `human_review` for the human to merge its pull \
                         request (ORCH-12, 12.3)",
            }),
            Outcome::Conflicted {
                run,
                published,
                conflict,
            } => json!({
                "outcome": "stopped",
                "reason": "merge_conflict",
                "run": run_id_text(*run),
                "stage": Stage::HumanReview.name(),
                "branch": published.branch,
                "pull_request": published.pull_request,
                "url": published.url,
                "test_merge": {
                    "head": conflict.head.0,
                    "onto": conflict.onto.0,
                    "conflict": true,
                    "paths": conflict.paths,
                    "rejections": conflict.rejections,
                },
                "text": CONFLICT_HEADLINE,
                "way_on": CONFLICT_WAY_ON,
            }),
            Outcome::Withheld {
                run,
                published,
                review,
                places,
            } => json!({
                "outcome": "stopped",
                "reason": "review_hit",
                "run": run_id_text(*run),
                "stage": Stage::HumanReview.name(),
                "branch": published.branch,
                "pull_request": published.pull_request,
                "url": published.url,
                "review": review,
                "places": places,
                "text": WITHHELD_HEADLINE,
                "way_on": WITHHELD_WAY_ON,
            }),
            Outcome::Cancelled {
                run,
                stage,
                cause,
                pull_request,
                unreadable,
                removed,
            } => json!({
                "outcome": "cancelled",
                "run": run_id_text(*run),
                "stage": stage.name(),
                "reason": cause.name(),
                "pull_request": pull_request,
                "unreadable": unreadable,
                "removed": removed,
                "text": "the run is cancelled (7.7, ORCH-9)",
            }),
            Outcome::Found { run, stage, found } => {
                let mut value = json!({
                    "outcome": "stopped",
                    "run": run_id_text(*run),
                    "stage": stage.name(),
                    "reason": found.kind(),
                    "text": found.headline(),
                    "way_on": found.way_on(),
                    "items": found.items().into_iter().map(Item::json).collect::<Vec<_>>(),
                });
                match found {
                    Found::Classes { claimed, carried } => {
                        value["claimed"] = json!(claimed);
                        value["carried"] = json!(carried);
                    }
                    Found::PullRequestClosed { number } => value["pull_request"] = json!(number),
                    Found::ForeignCommit { branch, sha } => {
                        value["branch"] = json!(branch);
                        value["sha"] = json!(sha.as_ref().map(|sha| &sha.0));
                    }
                    Found::NeedsHuman | Found::Hold | Found::Restart | Found::TitleOrBody => {}
                }
                value
            }
            Outcome::Interrupted { run, stage, seq } => json!({
                "outcome": "interrupted",
                "run": run.map(run_id_text),
                "stage": stage.map(Stage::name),
                "seq": seq,
                "text": "SIGINT or SIGTERM reached `sf run`; the run keeps its stage, which the \
                         next `sf run` starts over",
            }),
            Outcome::Halted { run, stage, halt } => {
                let mut value = json!({
                    "outcome": "stopped",
                    "run": run_id_text(*run),
                    "stage": stage.name(),
                });
                match halt {
                    Halt::SetupFailed { command, how, log } => {
                        value["reason"] = json!("setup_failed");
                        value["command"] = json!(command);
                        value["error"] = json!(how);
                        value["log"] = json!(log);
                    }
                    Halt::NeedsHuman { questions, session } => {
                        value["reason"] = json!("needs_human");
                        value["questions"] = json!(questions);
                        value["session"] = session_json(session);
                    }
                    Halt::CaptureTimedOut { seconds } => {
                        value["reason"] = json!("capture_timed_out");
                        value["timeout_secs"] = json!(seconds);
                    }
                    Halt::CouldNotRun { error } => {
                        value["reason"] = json!("could_not_run");
                        value["error"] = json!(error);
                    }
                    Halt::Reviewer { cause, session } => {
                        value["reason"] = json!("reviewer");
                        value["cause"] = json!(return_name(*cause));
                        value["session"] = session_json(session);
                    }
                    Halt::Planner {
                        cause,
                        failure,
                        session,
                    } => {
                        value["reason"] = json!("planner");
                        value["cause"] = json!(return_name(*cause));
                        value["failure"] = json!(failure);
                        value["session"] = session_json(session);
                    }
                    Halt::Hit { places } => {
                        value["reason"] = json!("hit");
                        value["places"] = json!(places);
                    }
                    Halt::WorkflowChange {
                        candidate,
                        host_git,
                        paths,
                    } => {
                        value["reason"] = json!("workflow_change");
                        value["candidate"] = json!(candidate.0);
                        value["host_git"] = json!(host_git);
                        value["paths"] = json!(paths);
                    }
                }
                value
            }
        };
        let reaped: Vec<Value> = self.reaped.iter().map(Reaped::json).collect();
        let unknown: Vec<Value> = self
            .unknown
            .iter()
            .map(|unknown| {
                json!({
                    "run": run_id_text(unknown.run),
                    "repository_id": unknown.issue.repo.0,
                    "issue": unknown.issue.number,
                    "state_version": unknown.version,
                })
            })
            .collect();
        let mut report = json!({
            "ok": self.succeeded(),
            "reaped": reaped,
            "others": others,
            "unknown": unknown,
        });
        report["target"] = json!(self.target);
        if let Some(failure) = &self.advisory {
            report["advisory_fetch"] = json!({
                "error": failure.error,
                "last_fetch_age_secs": failure.age.map(|age| age.as_secs()),
            });
        }
        if let (Value::Object(report), Value::Object(outcome)) = (&mut report, outcome) {
            report.extend(outcome);
        }
        report.to_string()
    }
}

/// The lines of what this `sf run` made before it published: the capture,
/// the integrity check and the verify.
/// What the report says of `outcome`, for the issue `target`: the text that
/// the status comment also takes as its last error, for a return and a stop
/// (5.4, ORCH-10, ORCH-11).
pub(crate) fn outcome_text(target: &str, outcome: &Outcome) -> String {
    let mut text = String::new();
    match outcome {
        Outcome::Refused(why) | Outcome::Failed(why) => {
            let _ = writeln!(text, "sf run: {why}");
        }
        Outcome::Ended(ended) => {
            let _ = writeln!(
                text,
                "sf run: {target} is not claimed: {}",
                ended.headline()
            );
            for item in ended.items() {
                let _ = writeln!(text, "  - {}", item.text);
            }
            if let Some(way_on) = ended.way_on() {
                let _ = writeln!(text, "{way_on}");
            }
        }
        Outcome::Claimed { run, stage, branch } => {
            let _ = writeln!(
                text,
                "sf run: {target} is claimed as run {}: the ref `{branch}` is created and \
                 the issue carries `state:in-progress`. The run stands at the stage `{}`, \
                 whose session this build does not start, so it stops here.",
                run_id_text(*run),
                stage.name(),
            );
        }
        Outcome::Stopped {
            run, stage, stop, ..
        } => {
            let _ = writeln!(text, "sf run: {}", stop.headline(target, *run, *stage));
            for item in stop.items() {
                let _ = writeln!(text, "  - {}", item.text);
            }
            let _ = writeln!(text, "{}", stop.way_on());
        }
        Outcome::Exists { run, stage } => {
            let _ = writeln!(
                text,
                "sf run: {target} has the non-terminal run {}, at the stage `{}`, so nothing \
                 is claimed anew. Going on from that stage is not built.",
                run_id_text(*run),
                stage.name(),
            );
        }
        Outcome::Implemented {
            run,
            stage,
            summary,
            session,
        } => {
            let _ = writeln!(
                text,
                "sf run: the session of run {} of {target} ended with the status `success`. \
                 The run stands at the stage `{}`, which this build does not start, so it \
                 stops here.",
                run_id_text(*run),
                stage.name(),
            );
            let _ = writeln!(text, "  summary: {}", summary.escape_debug());
            session_lines(&mut text, session);
        }
        Outcome::Published {
            run,
            stage,
            published,
            verified,
            wait,
        } => {
            let run = run_id_text(*run);
            if let Some(verified) = verified {
                verified_lines(&mut text, target, &run, verified);
            }
            let number = published.pull_request;
            if published.now {
                let made = if published.created {
                    "created"
                } else {
                    "found open, and wrote its body again"
                };
                let _ = writeln!(
                    text,
                    "sf run: run {run} of {target} is published: the candidate is pushed to \
                     `{}`, and the draft pull request #{number} is {made} (9.4).",
                    published.branch,
                );
            } else if published.reviewer.is_some() {
                let _ = writeln!(
                    text,
                    "sf run: run {run} of {target} is ready for review: the pull request \
                     #{number} of `{}`.",
                    published.branch,
                );
            } else {
                let _ = writeln!(
                    text,
                    "sf run: run {run} of {target} is published already: the draft pull \
                     request #{number} of `{}`.",
                    published.branch,
                );
            }
            let _ = writeln!(text, "  pull request: {}", published.url);
            if let Some(head) = &published.head {
                let _ = writeln!(text, "  head: {}", head.0);
            }
            if let Some(wait) = wait {
                let _ = writeln!(
                    text,
                    "sf run: the required checks of {} after {} poll(s) (VAL-8):",
                    wait.head.0, wait.polls,
                );
                if wait.checks.is_empty() {
                    let _ = writeln!(text, "  - none is required");
                }
                for (check, state) in &wait.checks {
                    let _ = writeln!(
                        text,
                        "  - `{}` of the App {}: {}",
                        check.name,
                        check.app_id,
                        ci::state_text(state)
                    );
                }
            }
            let _ = writeln!(
                text,
                "{} The run stands at the stage `{}`.",
                wait_text(wait.as_ref(), published.reviewer.as_deref()),
                stage.name(),
            );
            match wait.as_ref().map(|wait| wait.ended) {
                Some(CiConclusion::Missing) => {
                    let _ = writeln!(text, "Run `sf run` again, which waits again (ORCH-11).");
                }
                None | Some(CiConclusion::Red | CiConclusion::Green) => {}
            }
        }
        Outcome::Returned {
            run,
            cause,
            feedback,
            session,
            wait,
        } => {
            let _ = write!(
                text,
                "sf run: run {} of {target} returned to the stage `implement`: {} (ORCH-10).",
                run_id_text(*run),
                return_text(*cause),
            );
            if matches!(cause, Return::IntegrityFailed | Return::VerifyFailed) {
                let _ = write!(text, " The candidate is not published.");
            } else if *cause == Return::ChecksRed {
                let _ = write!(
                    text,
                    " The pull request stays open, and the next round publishes to it (7.6)."
                );
            } else if session.is_some() {
                let _ = write!(text, " Nothing of the session is captured.");
            }
            let _ = writeln!(text);
            if let Some(wait) = wait {
                let _ = writeln!(text, "  head: {}", wait.head.0);
                let log = feedback
                    .parent()
                    .and_then(Path::parent)
                    .map(|handoff| handoff.with_file_name("logs"))
                    .zip(feedback.file_stem())
                    .map(|(logs, stem)| logs.join(stem).with_extension("log"))
                    .filter(|log| log.exists());
                if let Some(log) = log {
                    let _ = writeln!(text, "  log of the job: {}", log.display());
                }
                for (check, state) in &wait.checks {
                    let _ = writeln!(
                        text,
                        "  - `{}` of the App {}: {}",
                        check.name,
                        check.app_id,
                        ci::state_text(state)
                    );
                }
            }
            let _ = writeln!(text, "  feedback: {}", feedback.display());
            if let Some(session) = session {
                session_lines(&mut text, session);
            }
            let _ = writeln!(
                text,
                "Run `sf run` again to start a fresh session with this feedback in its \
                 handoff (ORCH-10)."
            );
        }
        Outcome::Finished {
            run,
            pull_request,
            head,
            foreign_merge,
            issue_closed,
            branch_deleted,
        } => {
            let _ = writeln!(
                text,
                "sf run: the pull request #{pull_request} of run {} of {target} is merged, and \
                 the run is done (7.7, ORCH-9).",
                run_id_text(*run),
            );
            if let Some(head) = head {
                let _ = writeln!(text, "  merged head: {}", head.0);
            }
            if *foreign_merge {
                let _ = writeln!(
                    text,
                    "  The merged head is not the one that the factory pushed (foreign-merge)."
                );
            }
            if *issue_closed {
                let _ = writeln!(text, "  closed: the issue, as completed (12.3)");
            }
            if let Some(branch) = branch_deleted {
                let _ = writeln!(text, "  deleted: the branch `{branch}` (12.3, 18.2)");
            }
        }
        Outcome::Waiting {
            run,
            published,
            onto,
            edited,
            ..
        } => {
            let _ = writeln!(
                text,
                "sf run: run {} of {target} waits in `human_review`: the pull request #{} is \
                 ready for review and not merged, and its test-merge into {} is clean (12.3). \
                 The human merges it; run `sf run` again once it is merged, which finishes \
                 the run (ORCH-12).",
                run_id_text(*run),
                published.pull_request,
                onto.0,
            );
            let _ = writeln!(text, "  pull request: {}", published.url);
            if let Some(head) = &published.head {
                let _ = writeln!(text, "  head: {}", head.0);
            }
            if *edited {
                let _ = writeln!(
                    text,
                    "  The title or the body of the issue changed after the pull request was \
                     ready; the status comment notes it, and the run goes on (ORCH-9)."
                );
            }
        }
        Outcome::Conflicted {
            run,
            published,
            conflict,
        } => {
            let _ = writeln!(
                text,
                "sf run: run {} of {target} stops at the stage `human_review`: {} The run \
                 keeps its stage (ORCH-11).",
                run_id_text(*run),
                CONFLICT_HEADLINE,
            );
            let _ = writeln!(text, "  pull request: {}", published.url);
            let _ = writeln!(text, "  head: {}", conflict.head.0);
            let _ = writeln!(text, "  default-branch head: {}", conflict.onto.0);
            for path in &conflict.paths {
                let _ = writeln!(text, "  - conflicts: {}", path.escape_debug());
            }
            for rejection in &conflict.rejections {
                let _ = writeln!(text, "  - {}", rejection.escape_debug());
            }
            let _ = writeln!(text, "{CONFLICT_WAY_ON}");
        }
        Outcome::Withheld {
            run,
            published,
            review,
            places,
        } => {
            let _ = writeln!(
                text,
                "sf run: run {} of {target} stops at the stage `human_review`: {} The run \
                 keeps its stage, and no round starts (ORCH-11).",
                run_id_text(*run),
                WITHHELD_HEADLINE,
            );
            let _ = writeln!(text, "  pull request: {}", published.url);
            let _ = writeln!(text, "  review: {review}");
            for place in places {
                let _ = writeln!(text, "  - {}", place.escape_debug());
            }
            let _ = writeln!(text, "{WITHHELD_WAY_ON}");
        }
        Outcome::Cancelled {
            run,
            stage,
            cause,
            pull_request,
            unreadable,
            removed,
        } => {
            let why = match cause {
                CancelCause::IssueClosed => "the issue is closed",
                CancelCause::TriageApplied => "the issue carries `state:triage`",
            };
            let _ = writeln!(
                text,
                "sf run: run {} of {target} is cancelled at the stage `{}`: {why} (7.7, \
                 ORCH-9).",
                run_id_text(*run),
                stage.name(),
            );
            if let Some(number) = pull_request {
                let _ = writeln!(text, "  closed: pull request #{number}");
            }
            if let Some(number) = unreadable {
                let _ = writeln!(
                    text,
                    "  left: pull request #{number}, which GitHub does not give the App"
                );
            }
            for label in removed {
                let _ = writeln!(text, "  removed: `{label}`");
            }
            let _ = writeln!(
                text,
                "To have the issue worked on again, apply `state:ready` and run `sf run` once \
                 more: the claim takes the branch that this run left (ORCH-9, 8.2)."
            );
        }
        Outcome::Found { run, stage, found } => {
            let _ = writeln!(
                text,
                "sf run: run {} of {target} stops at the stage `{}`: {} The run keeps its \
                 stage (ORCH-9, ORCH-11).",
                run_id_text(*run),
                stage.name(),
                found.headline(),
            );
            for item in found.items() {
                let _ = writeln!(text, "  - {}", item.text);
            }
            let _ = writeln!(text, "{}", found.way_on());
        }
        Outcome::Interrupted { run, stage, seq } => {
            let _ = write!(text, "sf run: interrupted by SIGINT or SIGTERM (19.3)");
            if let Some(seq) = seq {
                let _ = write!(
                    text,
                    ": stage execution {seq} was stopped by the stop sequence (AG-12) and is \
                     recorded as ended"
                );
            }
            let _ = writeln!(text, ".");
            if let (Some(run), Some(stage)) = (run, stage) {
                let _ = writeln!(
                    text,
                    "Run {} of {target} keeps the stage `{}`. Run `sf run` again to start it \
                     over (ORCH-8).",
                    run_id_text(*run),
                    stage.name(),
                );
            }
        }
        Outcome::Halted { run, stage, halt } => {
            let run = run_id_text(*run);
            match halt {
                Halt::SetupFailed { command, how, log } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the setup \
                         command {:?} failed: {how} (WS-4). The run keeps its stage \
                         (ORCH-11).",
                        stage.name(),
                        command,
                    );
                    let _ = writeln!(text, "  setup log: {}", log.display());
                    let _ = writeln!(
                        text,
                        "Remove the cause where there is one, and run `sf run` again \
                         (ORCH-11)."
                    );
                }
                Halt::NeedsHuman { questions, session } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the session \
                         returned the status `needs_human` (7.5). The run keeps its stage \
                         (ORCH-11). Its questions:",
                        stage.name(),
                    );
                    for question in questions {
                        let _ = writeln!(text, "  - {}", question.escape_debug());
                    }
                    session_lines(&mut text, session);
                    let _ = writeln!(
                        text,
                        "Answer by editing the issue, then cancel the run and approve the \
                         issue again (ORCH-11)."
                    );
                }
                Halt::CaptureTimedOut { seconds } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the staging \
                         step of the capture ran into its timeout of {seconds} s, and the \
                         activity is abandoned (9.4). The run keeps its stage (ORCH-11).",
                        stage.name(),
                    );
                    let _ = writeln!(text, "Run `sf run` again: `capture` starts over (ORCH-11).");
                }
                Halt::CouldNotRun { error } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: it could not \
                         run: {error} (8.6). The run keeps its stage (ORCH-11).",
                        stage.name(),
                    );
                    let _ = writeln!(text, "Remove the cause, and run `sf run` again (ORCH-11).");
                }
                Halt::Reviewer { cause, session } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the reviewer \
                         gave no verdict: {} The run keeps its stage, and no counter moves \
                         (ORCH-11).",
                        stage.name(),
                        return_text(*cause),
                    );
                    session_lines(&mut text, session);
                    let _ = writeln!(
                        text,
                        "Run `sf run` again: `review` starts over on a new export (ORCH-11)."
                    );
                }
                Halt::Planner {
                    cause,
                    failure,
                    session,
                } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the planner \
                         gave no plan: {} The run keeps its stage, and no counter moves \
                         (ORCH-11).",
                        stage.name(),
                        return_text(*cause),
                    );
                    if let Some(failure) = failure {
                        let _ = writeln!(text, "{failure}");
                    }
                    session_lines(&mut text, session);
                    let _ = writeln!(
                        text,
                        "Run `sf run` again: `plan` starts over with a fresh session (ORCH-11)."
                    );
                }
                Halt::Hit { places } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the \
                         literal-token scan found the value of the subscription token (SEC-13). \
                         {} No stage of this run starts again. Where it was found:",
                        stage.name(),
                        if *stage == Stage::Publish {
                            "The candidate is pushed and holds no hit; the write that holds \
                             the value is not made."
                        } else {
                            "Nothing is pushed."
                        },
                    );
                    for place in places {
                        let _ = writeln!(text, "  - {place}");
                    }
                    let _ = writeln!(
                        text,
                        "Cancel the run and approve the issue again, and keep the token in \
                         its file (SEC-13, D-56)."
                    );
                }
                Halt::WorkflowChange {
                    candidate,
                    host_git,
                    paths,
                } => {
                    let _ = writeln!(
                        text,
                        "sf run: run {run} of {target} stops at the stage `{}`: the candidate \
                         changes a workflow, which the App cannot push, in a `type:ci` issue \
                         (11.3). The run keeps its stage (ORCH-11). The workflow paths:",
                        stage.name(),
                    );
                    for path in paths {
                        let _ = writeln!(text, "  - {path}");
                    }
                    let _ = writeln!(
                        text,
                        "  candidate: {} in {}",
                        candidate.0,
                        host_git.display()
                    );
                    let _ = writeln!(
                        text,
                        "Commit the workflow by hand, then cancel the run and approve the \
                         issue again (ORCH-11)."
                    );
                }
            }
        }
    }
    text
}

/// What the report says of a test-merge that counts as a conflict.
const CONFLICT_HEADLINE: &str = "the test-merge of the head into the head of the default \
     branch conflicts, or its tree fails a test of WS-12 or WS-13 (12.3).";

/// What stopped a run whose review holds the value of the scan (SEC-13).
const WITHHELD_HEADLINE: &str = "the review that requests changes holds the value of the \
     literal-token scan, so it is given to no session and written nowhere (SEC-13).";

/// The way on after a review that holds the value of the scan (ORCH-11).
const WITHHELD_WAY_ON: &str = "Edit the value out of the review on GitHub, then run `sf run` \
     again, which starts the round. Keep the token: GitHub holds the value already (SEC-13).";

/// The way on after a test-merge that conflicts (ORCH-11).
const CONFLICT_WAY_ON: &str = "Cancel the run and approve the issue again: the new run \
     starts from the default branch (ORCH-11). A base update arrives with M2 (12.4).";

/// What the report of a run that entered `human_review` says of the wait
/// for its review, which `sf daemon` says in its own words (ORCH-12).
pub(crate) const NO_REVIEW_WAIT: &str = "`sf run` waits for no review: run it again once the \
     pull request is reviewed or merged (ORCH-12).";

/// What the report says of how the `ci` wait ended, or of a run found
/// after it, with `reviewer`, the approver from whom review is requested
/// once the pull request is ready (4.2).
fn wait_text(wait: Option<&Wait>, reviewer: Option<&str>) -> String {
    let ready = |checks: &str| match reviewer {
        Some(reviewer) => format!(
            "{checks}, the pull request is ready for review, its issue carries \
             `state:in-review`, and review is requested from {reviewer} (VAL-14, 7.2, 4.2). \
             {NO_REVIEW_WAIT}"
        ),
        None => format!(
            "{checks}, and the writes of `ready` have not all had their results: run `sf run` \
             again, which makes them (ORCH-7)."
        ),
    };
    match wait {
        None => ready("The required checks were satisfied (VAL-8)"),
        Some(wait) => match wait.ended {
            CiConclusion::Green => ready("Every required check is satisfied (VAL-8)"),
            CiConclusion::Red => "A required check is red (VAL-8), and the run returns to \
                                  `implement` (ORCH-10)."
                .to_owned(),
            CiConclusion::Missing => format!(
                "A required check is still missing at the end of the wait of {} s from the \
                 push of the head or the start of this `sf run` (VAL-8, ORCH-12). The run \
                 keeps its stage (ORCH-11).",
                wait.timeout_secs
            ),
        },
    }
}

fn verified_lines(text: &mut String, target: &str, run: &str, verified: &Verified) {
    let candidate = &verified.candidate.0;
    if let Some(captured) = &verified.captured {
        let _ = writeln!(
            text,
            "sf run: capture of run {run} of {target} built the candidate {candidate} (stage \
             execution {}), journalled before any push (8.5).",
            captured.seq,
        );
    }
    if let Some(flags) = &verified.flags {
        let verdict = if flags.is_empty() {
            "passed"
        } else {
            "flagged it, which the pull request shows (VAL-3)"
        };
        let _ = writeln!(
            text,
            "sf run: the integrity check of the candidate {candidate} of run {run} {verdict}."
        );
        for flag in flags {
            flag_lines(text, flag);
        }
    }
    let _ = writeln!(
        text,
        "sf run: verify of the candidate {candidate} of run {run} passed: {} commands on its \
         export (stage execution {}).",
        verified.commands.len(),
        verified.seq,
    );
    let _ = writeln!(text, "  tree: {}", verified.tree.0);
    let _ = writeln!(text, "  export: {}", verified.export.display());
    for command in &verified.commands {
        let _ = writeln!(text, "  passed: {}", command.escape_debug());
    }
    if let Some((summary, session)) = verified
        .captured
        .as_ref()
        .and_then(|captured| captured.session.as_ref())
    {
        let _ = writeln!(text, "  summary: {}", summary.escape_debug());
        session_lines(text, session);
    }
}

fn verified_json(verified: &Verified) -> Value {
    let session = verified
        .captured
        .as_ref()
        .and_then(|captured| captured.session.as_ref());
    json!({
        "candidate": verified.candidate.0,
        "tree": verified.tree.0,
        "capture_seq": verified.captured.as_ref().map(|captured| captured.seq),
        "flags": verified.flags.as_ref().map(|flags| flags.iter().map(|flag| json!({
            "rule": flag.rule,
            "summary": flag.listing.summary,
            "paths": flag.listing.paths,
            "reasons": integrity::reasons_json(&flag.listing.reasons),
            "left_out": flag.listing.left_out,
        })).collect::<Vec<_>>()),
        "verify_seq": verified.seq,
        "export": verified.export,
        "commands": verified.commands,
        "summary": session.map(|(summary, _)| summary),
        "session": session.map(|(_, session)| session_json(session)),
    })
}

/// The lines of a flagged rule: its name, and its listing in the order of
/// VAL-3b, or by reason for the dependency rule (VAL-5g).
fn flag_lines(text: &mut String, flag: &Flag) {
    let _ = writeln!(text, "  flagged by the rule `{}`:", flag.rule);
    for line in flag.listing.summary.iter().chain(&flag.listing.paths) {
        let _ = writeln!(text, "    {line}");
    }
    for (reason, lines) in &flag.listing.reasons {
        let _ = writeln!(text, "    {reason}:");
        for line in lines {
            let _ = writeln!(text, "      {line}");
        }
    }
    if flag.listing.left_out > 0 {
        let _ = writeln!(
            text,
            "    and {} more, which the journal holds",
            flag.listing.left_out
        );
    }
}

/// The lines that say where a session left its records.
fn session_lines(text: &mut String, session: &SessionReport) {
    let _ = writeln!(
        text,
        "  session: {} (stage execution {})",
        session.uuid, session.seq
    );
    let _ = writeln!(text, "  events: {}", session.events.display());
    let _ = writeln!(text, "  stderr: {}", session.stderr.display());
    let _ = writeln!(
        text,
        "  denied requests: {} (the log is {})",
        session.denied,
        session.denied_log.display()
    );
}

fn session_json(session: &SessionReport) -> Value {
    json!({
        "seq": session.seq,
        "session_id": session.uuid,
        "events": session.events,
        "stderr": session.stderr,
        "denied_requests": session.denied,
        "denied_log": session.denied_log,
    })
}

/// The row of ORCH-10 that a session's return is, as data.
fn return_name(cause: Return) -> &'static str {
    match cause {
        Return::AgentFailed => "agent_failure",
        Return::Stalled => "stall",
        Return::Looped => "loop",
        Return::LimitReached => "limit",
        Return::CaptureRejected => "capture_rejected",
        Return::Unchanged => "unchanged",
        Return::IntegrityFailed => "integrity_failed",
        Return::VerifyFailed => "verify_failed",
        Return::ChecksRed => "checks_red",
        Return::ChangesRequested => "changes_requested",
        Return::ReviewFailed => "review_failed",
    }
}

/// What failed, for the terminal.
fn return_text(cause: Return) -> &'static str {
    match cause {
        Return::AgentFailed => {
            "the session failed: it returned the status `failed`, no result, or a result that \
             the schema rejects (8.6)"
        }
        Return::Stalled => "the session stalled: its idle or its tool-call deadline passed (8.2)",
        Return::Looped => "a loop of tool calls was detected in the session (8.7)",
        Return::LimitReached => {
            "the session reached a limit: a session limit, usage credits in use, or the plan's \
             limit (BUD-7 to BUD-9)"
        }
        Return::CaptureRejected => "capture rejected a path or the subject (9.4)",
        Return::Unchanged => "the session changed nothing (ORCH-6)",
        Return::IntegrityFailed => "the integrity check failed (11.3)",
        Return::VerifyFailed => "verify failed (11.2)",
        Return::ChecksRed => "a required check is red (VAL-8)",
        Return::ChangesRequested => "a review by an authorised actor requests changes (PR-1)",
        Return::ReviewFailed => {
            "the reviewer's result failed the gate that the host computes from it (VAL-11)"
        }
    }
}

/// One entry of a report of a claim that ended: a failed rule, a missing
/// label or thing, or an entry of the rules on the work branch.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    /// What it is, as data.
    data: Value,
    /// What the terminal says of it.
    text: String,
}

impl Item {
    fn new(kind: &str, text: String) -> Self {
        Self {
            data: json!({ "kind": kind }),
            text,
        }
    }

    fn json(self) -> Value {
        let mut data = self.data;
        data["text"] = json!(self.text);
        data
    }
}

impl Ended {
    fn kind(&self) -> &'static str {
        match self {
            Self::Labels(_) => "labels",
            Self::BranchRules { .. } => "branch_rules",
            Self::Issue(_) => "issue",
            Self::BaseTree { .. } => "base_tree",
            Self::Policy { .. } => "policy",
            Self::Host { .. } => "host",
            Self::Rules(_) => "rules",
        }
    }

    fn headline(&self) -> String {
        match self {
            Self::Labels(_) => "the repository lacks labels of 5.2, and the factory adds none \
                                (GH-3a)"
                .to_owned(),
            Self::BranchRules { branch, .. } => {
                format!("GitHub lists rules for the name of the work branch `{branch}` (GH-22)")
            }
            Self::Issue(_) => "the issue fails rules of 5.3".to_owned(),
            Self::BaseTree { commit, .. } => format!(
                "the base tree at {} is one that the claim refuses (WS-13)",
                commit.0
            ),
            Self::Policy { commit, fault } => format!("at {}: {fault}", commit.0),
            Self::Host { commit, .. } => format!(
                "this host lacks what the policy at {} names (WS-7, WS-7a, BUD-3)",
                commit.0
            ),
            Self::Rules(_) => "the issue fails rules of WI-4".to_owned(),
        }
    }

    /// What the operator does about it, where this report says it.
    fn way_on(&self) -> Option<&'static str> {
        match self {
            Self::BranchRules { .. } => Some(
                "Exclude `refs/heads/factory/**` from the target of each ruleset, and run `sf \
                 run` again.",
            ),
            Self::Rules(_) => Some(
                "Edit the issue, remove `state:ready` and apply it again, and run `sf run` \
                 again (WI-4).",
            ),
            _ => None,
        }
    }

    fn items(&self) -> Vec<Item> {
        match self {
            Self::Labels(missing) => missing.iter().map(label_item).collect(),
            Self::BranchRules { rules, .. } => rules.iter().map(rule_item).collect(),
            Self::Issue(refusals) => refusals.iter().map(refusal_item).collect(),
            Self::BaseTree { faults, .. } => faults
                .iter()
                .map(|fault| Item::new("base_tree", fault.to_string()))
                .collect(),
            Self::Policy { .. } => Vec::new(),
            Self::Host { missing, .. } => missing
                .iter()
                .map(|missing| Item::new("missing", missing.clone()))
                .collect(),
            Self::Rules(rules) => rules.iter().map(claim_rule_item).collect(),
        }
    }
}

impl WriteStop {
    fn kind(&self) -> &'static str {
        match self {
            Self::Failed { .. } => "write_failed",
            Self::CreateRefused { .. } => "create_refused",
            Self::ForeignRef { .. } => "foreign_ref",
            Self::PushRefused { .. } => "push_refused",
            Self::ForeignCommit { .. } => "foreign_commit",
        }
    }

    fn headline(&self, target: &str, run: RunId, stage: Stage) -> String {
        let run = run_id_text(run);
        let stage = stage.name();
        match self {
            Self::Failed { error } => format!(
                "run {run} of {target} stops at the stage `{stage}`: {error}. It is a \
                 Deterministic failure (8.6), and the run keeps its stage (ORCH-11)"
            ),
            Self::CreateRefused {
                branch, message, ..
            } => format!(
                "the claim of {target}, run {run}, stops at the stage `{stage}`: GitHub refused \
                 to create the ref `{branch}`, which does not exist, with `{message}` (8.2). It is \
                 a Deterministic failure (8.6), and the run keeps its stage (ORCH-11)"
            ),
            Self::ForeignRef { branch, sha } => format!(
                "run {run} of {target} is cancelled: the ref `{branch}` exists, at {}, and this \
                 run did not make it (8.2). The issue keeps `state:ready` (ORCH-11)",
                sha.0
            ),
            Self::PushRefused { branch, .. } => format!(
                "run {run} of {target} stops at the stage `{stage}`: GitHub refused the push of \
                 the candidate to `{branch}` (GH-22). It is a Deterministic failure (8.6), and \
                 the run keeps its stage (ORCH-11). What GitHub said"
            ),
            Self::ForeignCommit {
                branch,
                sha: Some(sha),
            } => format!(
                "run {run} of {target} stops at the stage `{stage}`: the head of `{branch}` is \
                 {}, a commit that the factory did not push, and nothing is pushed over it \
                 (8.5, ORCH-9). The run keeps its stage (ORCH-11)",
                sha.0
            ),
            Self::ForeignCommit { branch, sha: None } => format!(
                "run {run} of {target} stops at the stage `{stage}`: the branch `{branch}` is not \
                 on GitHub, or its head moved during the push, and nothing is pushed (8.5, \
                 ORCH-9). The run keeps its stage (ORCH-11)"
            ),
        }
    }

    fn way_on(&self) -> String {
        match self {
            Self::Failed { .. } => "Remove the cause, and run `sf run` again (ORCH-11).".to_owned(),
            Self::CreateRefused { branch, .. } => {
                let parent = branch.split('/').next().unwrap_or(branch);
                format!(
                    "GitHub says the same of a rule on the name of the work branch, and of a \
                     branch `{parent}` or a branch under `{branch}/` (8.2, GH-22). Remove the \
                     cause, and run `sf run` again (ORCH-11)."
                )
            }
            Self::ForeignRef { branch, .. } => format!(
                "Take from the branch `{branch}` what is to be kept, delete it, and run `sf run` \
                 again: until then every claim of the issue meets it (ORCH-11)."
            ),
            Self::PushRefused { .. } => "Remove what refused the push, such as a rule on the \
                 name of the work branch, and run `sf run` again (GH-22, ORCH-11)."
                .to_owned(),
            Self::ForeignCommit { branch, .. } => format!(
                "Take from the branch `{branch}` what is to be kept, then cancel the run and \
                 approve the issue again. The next claim force-updates the ref (8.2), and the \
                 commit is on no branch after it (ORCH-11)."
            ),
        }
    }

    fn items(&self) -> Vec<Item> {
        match self {
            Self::CreateRefused {
                rules: Ok(rules), ..
            } if rules.is_empty() => vec![Item::new(
                "no_branch_rule",
                "a second read of the rules lists none for the name of the work branch (GH-22)"
                    .to_owned(),
            )],
            Self::CreateRefused {
                rules: Ok(rules), ..
            } => rules.iter().map(rule_item).collect(),
            Self::CreateRefused {
                rules: Err(error), ..
            } => vec![Item::new(
                "branch_rules_unread",
                format!(
                    "a second read of the rules on the name of the work branch failed: {error}"
                ),
            )],
            Self::PushRefused { lines, .. } => lines
                .iter()
                .map(|line| Item::new("remote", line.clone()))
                .collect(),
            Self::Failed { .. } | Self::ForeignRef { .. } | Self::ForeignCommit { .. } => {
                Vec::new()
            }
        }
    }
}

impl Found {
    fn kind(&self) -> &'static str {
        match self {
            Self::NeedsHuman => "needs_human_applied",
            Self::Hold => "hold",
            Self::Restart => "restart",
            Self::Classes { .. } => "classes_changed",
            Self::TitleOrBody => "title_or_body_changed",
            Self::PullRequestClosed { .. } => "pull_request_closed",
            Self::ForeignCommit { .. } => "foreign_commit",
        }
    }

    fn headline(&self) -> String {
        match self {
            Self::NeedsHuman => "the issue carries `state:needs-human`.".to_owned(),
            Self::Hold => "the issue carries `factory:hold`.".to_owned(),
            Self::Restart => "the issue carries `factory:restart`, and the reset of 7.6 is not \
                              built; the label is left as it is."
                .to_owned(),
            Self::Classes { .. } => "the `tier:*`, `risk:*` or `type:*` labels of the issue \
                                     changed since the claim."
                .to_owned(),
            Self::TitleOrBody => {
                "the title or the body of the issue changed since the claim (SEC-4).".to_owned()
            }
            Self::PullRequestClosed { number } => {
                format!("the pull request #{number} was closed without a merge.")
            }
            Self::ForeignCommit {
                branch,
                sha: Some(sha),
            } => format!(
                "the head of `{branch}` is {}, a commit that the factory did not push, and \
                 nothing is pushed over it (8.5).",
                sha.0
            ),
            Self::ForeignCommit { branch, sha: None } => {
                format!("the branch `{branch}` is not on GitHub, and nothing is pushed (8.5).")
            }
        }
    }

    fn way_on(&self) -> &'static str {
        match self {
            Self::NeedsHuman | Self::Hold | Self::Restart => {
                "Remove the label and run `sf run` again, or cancel the run (ORCH-9, ORCH-11)."
            }
            Self::Classes { .. } | Self::TitleOrBody => {
                "Cancel the run and approve the issue again, which takes a new snapshot \
                 (ORCH-11)."
            }
            Self::PullRequestClosed { .. } => {
                "Open the pull request again and run `sf run` again, or cancel the run (ORCH-11)."
            }
            Self::ForeignCommit { .. } => {
                "Take from the branch what is to be kept, then cancel the run and approve the \
                 issue again. The next claim force-updates the ref (8.2, ORCH-11)."
            }
        }
    }

    fn items(&self) -> Vec<Item> {
        match self {
            Self::Classes { claimed, carried } => {
                let list = |labels: &[String]| {
                    if labels.is_empty() {
                        "none".to_owned()
                    } else {
                        labels
                            .iter()
                            .map(|label| format!("`{label}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                };
                vec![
                    Item::new("claimed", format!("at the claim: {}", list(claimed))),
                    Item::new("carried", format!("now: {}", list(carried))),
                ]
            }
            _ => Vec::new(),
        }
    }
}

/// What `sf run` and `sf doctor` say of a label of 5.2 that a repository
/// lacks, with the spelling that differs only in letter case (GH-3a).
pub(crate) fn missing_label(missing: &MissingLabel) -> String {
    match &missing.spelled {
        Some(spelled) => format!(
            "`{}` is missing: the repository has `{spelled}`, which differs only in letter case",
            missing.name
        ),
        None => format!("`{}` is missing", missing.name),
    }
}

fn label_item(missing: &MissingLabel) -> Item {
    let mut item = Item::new("label", missing_label(missing));
    item.data["name"] = json!(missing.name);
    item.data["spelled"] = json!(missing.spelled);
    item
}

fn rule_item(rule: &BranchRule) -> Item {
    let ruleset = rule.ruleset_id.map_or_else(
        || "a ruleset that it does not name".to_owned(),
        |id| format!("ruleset {id}"),
    );
    let from = match (&rule.ruleset_source_type, &rule.ruleset_source) {
        (Some(kind), Some(source)) => format!(" of the {kind} `{source}`"),
        (None, Some(source)) => format!(" of `{source}`"),
        (Some(kind), None) => format!(" at the level {kind}"),
        (None, None) => String::new(),
    };
    let mut item = Item::new(
        "branch_rule",
        format!("a rule of type `{}`, of {ruleset}{from}", rule.kind),
    );
    item.data["type"] = json!(rule.kind);
    item.data["ruleset_id"] = json!(rule.ruleset_id);
    item.data["ruleset_source_type"] = json!(rule.ruleset_source_type);
    item.data["ruleset_source"] = json!(rule.ruleset_source);
    item
}

fn account(account: Option<&Account>) -> String {
    account.map_or_else(
        || "an account that GitHub does not name".to_owned(),
        |account| format!("`{}`", account.login),
    )
}

fn refusal_item(refusal: &Refusal) -> Item {
    let (kind, text) = match refusal {
        Refusal::Closed => ("closed", "the issue is closed (rule 1 of 5.3)".to_owned()),
        Refusal::NotReady => (
            "not_ready",
            "the issue does not carry `state:ready` (rule 1 of 5.3)".to_owned(),
        ),
        Refusal::Held => (
            "held",
            "the issue carries `factory:hold` (rule 2 of 5.3)".to_owned(),
        ),
        Refusal::NoApprovalEvent => (
            "no_approval_event",
            "no `labeled` event of `state:ready` is in force (SEC-1)".to_owned(),
        ),
        Refusal::ApprovedBy { actor } => (
            "approved_by",
            format!(
                "`state:ready` was applied by {}, who is no authorised actor (SEC-1)",
                account(actor.as_ref())
            ),
        ),
        Refusal::BodyEdited { edited, approved } => (
            "body_edited",
            format!(
                "the body was edited at {edited}, not before the approval at {approved} (rule 6 \
                 of 5.3)"
            ),
        ),
        Refusal::TitleEdited { edited, approved } => (
            "title_edited",
            format!(
                "the title was changed at {edited}, not before the approval at {approved} (rule \
                 6 of 5.3)"
            ),
        ),
        Refusal::NotAdmitted {
            account: who,
            place,
        } => {
            let place = match place {
                Place::Author => "the author of the issue".to_owned(),
                Place::BodyEdit(at) => format!("the editor of the body at {at}"),
                Place::Rename(at) => format!("the actor of the rename at {at}"),
            };
            (
                "not_admitted",
                format!(
                    "{}, {place}, is not admitted (rule 7 of 5.3, SEC-2)",
                    account(who.as_ref())
                ),
            )
        }
        Refusal::EditHistoryNotWhole => (
            "edit_history_not_whole",
            "the edit history of the body is not known to be whole (rule 7 of 5.3, GH-21)"
                .to_owned(),
        ),
    };
    Item::new(kind, text)
}

fn reason(reason: Reason) -> String {
    match reason {
        Reason::Indented => "it starts with a space or a tab".to_owned(),
        Reason::NumberedItem => "it is an item of a numbered list".to_owned(),
        Reason::TaskBox => "it holds a task box".to_owned(),
        Reason::Fence => "it is the fence of a code block".to_owned(),
        Reason::IdNotAtItsPlace => {
            "an id stands on it, but not where a criterion has it, or not as `AC-`".to_owned()
        }
        Reason::Id(IdFault::NoNumber) => "the id has no number".to_owned(),
        Reason::Id(IdFault::LeadingZero) => "the number of the id starts with a zero".to_owned(),
        Reason::Id(IdFault::OutOfRange) => "the number of the id is not from 1 to 9999".to_owned(),
        Reason::NoMethod => "no method in parentheses follows the id".to_owned(),
        Reason::UnknownMethod => "the method is none of the four".to_owned(),
        Reason::NoColon => "no colon follows the method".to_owned(),
        Reason::NoStatement => "nothing follows the colon".to_owned(),
        Reason::RepeatedId { first } => format!("its id stood on line {first} already"),
        Reason::NotACriterion => "it is no criterion".to_owned(),
    }
}

fn claim_rule_item(rule: &ClaimRule) -> Item {
    let (kind, text) = match rule {
        ClaimRule::TitleNotFit { title, skip_token } => (
            "title_not_fit",
            match skip_token {
                Some(token) => format!(
                    "the title of the pull request, `{title}`, holds the skip token `{token}` \
                     (9.4)"
                ),
                None => "the title of the pull request is nothing but white space (9.4)".to_owned(),
            },
        ),
        ClaimRule::BodyTooLarge { bytes } => (
            "body_too_large",
            format!(
                "the body is {bytes} bytes after sanitisation, over the cap of {} (SEC-4)",
                factory_core::snapshot::BODY_CAP
            ),
        ),
        ClaimRule::RepeatedNames(repeated) => (
            "repeated_names",
            format!(
                "a name starts more than one section (WI-1a): {}",
                repeated
                    .names
                    .iter()
                    .map(|(name, count)| format!("`{}` {count} times", name.heading()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
        ClaimRule::NoOutcome => (
            "no_outcome",
            "the body has no Outcome section (WI-1)".to_owned(),
        ),
        ClaimRule::EmptyOutcome => (
            "empty_outcome",
            "the Outcome section is empty (WI-1)".to_owned(),
        ),
        ClaimRule::NoAcceptanceCriteria => (
            "no_acceptance_criteria",
            "the body has no Acceptance criteria section (WI-4)".to_owned(),
        ),
        ClaimRule::Criteria(failed) => {
            let mut parts = Vec::new();
            if failed.no_criterion {
                parts.push("it holds no criterion".to_owned());
            }
            for line in &failed.lines {
                parts.push(format!("line {}: {}", line.number, reason(line.reason)));
            }
            (
                "criteria",
                format!(
                    "the Acceptance criteria section fails WI-3: {}",
                    parts.join("; ")
                ),
            )
        }
    };
    Item::new(kind, text)
}

/// A run id as a UUID is written.
#[must_use]
pub fn run_id_text(run: RunId) -> String {
    let hex = format!("{:032x}", run.0);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// `time`, by the timer's wall clock, as a time that a row or an event
/// holds: a deadline of 8.2 or of a backoff (ORCH-3).
#[must_use]
pub fn timestamp_of(time: SystemTime) -> Timestamp {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    Timestamp(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

/// The time `at` that a row holds, by the timer's wall clock.
#[must_use]
pub fn system_time_of(at: Timestamp) -> SystemTime {
    UNIX_EPOCH + std::time::Duration::from_millis(at.0)
}

/// The clock of the system (ORCH-1).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        timestamp_of(SystemTime::now())
    }
}

/// Run ids as UUIDv7 (`GLOSSARY.md`): the time in milliseconds, then random
/// bits, which the hasher of the standard library draws from the system's
/// randomness. Two ids of one millisecond differ by their random bits.
#[derive(Debug, Default)]
pub struct Uuid7<C> {
    clock: C,
}

impl<C> Uuid7<C> {
    /// Ids whose time `clock` gives.
    pub const fn new(clock: C) -> Self {
        Self { clock }
    }
}

/// 64 random bits.
fn random() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(0);
    hasher.finish()
}

impl<C: Clock> IdGen for Uuid7<C> {
    fn run_id(&mut self) -> RunId {
        // The fields hold disjoint bits, so they are added.
        let millis = u128::from(self.clock.now().0 & ((1 << 48) - 1));
        let rand_a = u128::from(random() & 0xfff);
        // The variant `0b10` above 62 random bits.
        let rand_b = u128::from((random() >> 2) + (1 << 63));
        RunId((millis << 80) + (0x7 << 76) + (rand_a << 64) + rand_b)
    }
}

/// What `sf run` is given besides the configuration and the target, so that
/// a test gives `fake-github`, a fake timer, a host triple and its own clock
/// and ids.
pub struct Inputs<'a> {
    /// The REST API.
    pub api: &'a str,
    pub timer: Arc<dyn Timer>,
    /// The triple of this host (4.4).
    pub triple: Option<HostTriple>,
    pub clock: &'a dyn Clock,
    pub ids: &'a mut dyn IdGen,
    /// What a session of `implement` runs with. Without it a run stops at
    /// `implement` and starts no session: a test of the claim alone. Its
    /// sandbox is also the backend that reaps a live activity (ORCH-8).
    pub sessions: Option<Sessions<'a>>,
    /// Cancelled when SIGINT or SIGTERM reaches `sf run` (19.3, ORCH-8).
    pub shutdown: CancellationToken,
}

/// What step 1 of the claim read, which step 2 inserts.
struct Claim {
    snapshot: Snapshot,
    classes: Classes,
    approver: Account,
    approved_at: String,
    head: Sha,
    /// The enforcement mode of the repository (4.1, DEP-1).
    enforcement: Detection,
    /// Whether `plan` runs for the issue (7.3, CFG-1).
    plans: bool,
}

/// `sf run` on `target` with `config` (CLI-3): the report of what it did.
pub async fn run(config: &OperatorConfig, target: &Target, inputs: Inputs<'_>) -> Report {
    let Inputs {
        api,
        timer,
        triple,
        clock,
        ids,
        sessions,
        shutdown,
    } = inputs;
    // ORCH-12: the `ci` wait ends no earlier than its length after this.
    let started = timer.wall();
    let waits = Arc::clone(&timer);
    // SEC-13: before anything else, the first step of ORCH-8 among it.
    let token = match &config.credentials.subscription_token_file {
        None => None,
        Some(file) => match Token::read(file.as_path()) {
            Ok(token) => Some(token),
            Err(error) => return Report::refused(target, error.to_string()),
        },
    };
    // SEC-7: the sandbox fails closed. Where the level cannot be provided,
    // no run starts, and no issue is claimed for a session that cannot run.
    if let Some(sessions) = &sessions
        && let Some(refused) = implement::level_refused(sessions.sandbox, config)
    {
        return Report::refused(target, format!("{refused}, so no run starts (SEC-7)"));
    }
    let Some(github) = &config.github else {
        return Report::refused(
            target,
            "the operator configuration names no `[github]`, and `sf run` needs GitHub (16.4)"
                .to_owned(),
        );
    };
    let name = target.repository.to_string();
    if !config
        .repositories
        .iter()
        .any(|repository| repository.name == name)
    {
        return Report::refused(
            target,
            format!("{name} is not in the repository allowlist, `[[repository]]` (16.4)"),
        );
    }
    let data_dir = config.data_dir.as_path();
    if let Err(error) = std::fs::create_dir_all(data_dir) {
        return Report::refused(
            target,
            format!(
                "cannot create the data directory {}: {error}",
                data_dir.display()
            ),
        );
    }
    // 15.1: the lines so far, and every later one, in the log on disk.
    if let Err(error) = crate::logging::open(data_dir) {
        return Report::refused(target, error);
    }
    // ORCH-8, step 1.
    let store = match SqliteStore::open(data_dir) {
        Ok(store) => store,
        Err(error) => return Report::refused(target, error.to_string()),
    };
    // ORCH-8, step 2: before anything is read of GitHub, and whatever a
    // shutdown says, since a live row is the one record of a worker.
    let sandbox = sessions
        .as_ref()
        .map_or(Err("this `sf run` was given no sandbox"), |sessions| {
            sessions.sandbox
        });
    let reaped = match reap::reap(&store, sandbox, data_dir, clock).await {
        Ok(reaped) => reaped,
        Err(not) => {
            return Report {
                target: target.to_string(),
                reaped: not.reaped,
                others: Vec::new(),
                unknown: Vec::new(),
                advisory: None,
                outcome: Outcome::Failed(not.error),
            };
        }
    };
    // 18.1: a run whose row is of a version this build does not know is
    // named, and not driven.
    let unknown = match store.unknown_runs() {
        Ok(unknown) => unknown,
        Err(error) => {
            return Report {
                target: target.to_string(),
                reaped,
                others: Vec::new(),
                unknown: Vec::new(),
                advisory: None,
                outcome: Outcome::Failed(error.to_string()),
            };
        }
    };
    let report = |others, advisory, outcome| Report {
        target: target.to_string(),
        reaped: reaped.clone(),
        others,
        unknown: unknown.clone(),
        advisory,
        outcome,
    };
    let interrupted = Outcome::Interrupted {
        run: None,
        stage: None,
        seq: None,
    };
    if shutdown.is_cancelled() {
        return report(Vec::new(), None, interrupted);
    }
    let scan = match &token {
        None => Ok(Scan::default()),
        Some(token) => Scan::new([token.value()]),
    };
    let app = scan.map_err(|error| error.to_string()).and_then(|scan| {
        app(
            github.app_id,
            github.private_key_file.as_path(),
            api,
            timer,
            scan,
            Budget::DEFAULT,
            &store,
        )
    });
    let app = match app {
        Ok(app) => app,
        Err(text) => return report(Vec::new(), None, Outcome::Refused(text)),
    };
    let mut others = Vec::new();
    let mut existed = false;
    let driver = Driver::new(Parts {
        app: &app,
        store: &store,
        config,
        clock,
        triple,
        token: token.as_ref(),
        sessions: sessions.as_ref(),
        shutdown: &shutdown,
        plan: None,
        timer: waits.as_ref(),
        stops: None,
    });
    // What the read of ORCH-9 found, which every advance is given.
    let mut going = Going::new(started);
    // No activity is live during the claim or the read of ORCH-9, so a
    // shutdown drops either as a kill would: the next `sf run` completes the
    // claim, or reads again (ORCH-7, ORCH-8).
    let outcome = tokio::select! {
        biased;
        () = shutdown.cancelled() => Ok(interrupted.clone()),
        outcome = async {
            let outcome = claim(
                &driver,
                &app,
                &store,
                config,
                target,
                (triple, clock, ids, Probing::Always),
                (&mut others, &mut existed, &mut None),
            )
            .await;
            // ORCH-8, step 3: the claim of a run at `claim` is completed
            // first.
            let outcome = match outcome {
                Ok(Outcome::Exists { run, stage: Stage::Claim }) => {
                    match driver.advance(run, &mut going).await {
                        Ok(Advanced::Rests(outcome)) => Ok(*outcome),
                        Ok(_) => Err(format!(
                            "the driver left the claim of run {} incomplete",
                            run_id_text(run)
                        )),
                        Err(error) => Err(error),
                    }
                }
                outcome => outcome,
            };
            // ORCH-8, step 3: a run that exists, whose claim is complete, is
            // read before any stage starts (ORCH-9).
            match outcome {
                Ok(Outcome::Claimed { run, .. } | Outcome::Exists { run, .. }) if existed => {
                    match driver.settle(run, None).await {
                        Ok(observe::Settled::Ended(ended)) => Ok(*ended),
                        Ok(observe::Settled::GoesOn { edited, reviews }) => {
                            going.edited = edited;
                            going.reviews = reviews;
                            outcome
                        }
                        Err(error) => Err(error),
                    }
                }
                outcome => outcome,
            }
        } => outcome,
    };
    // ORCH-8, step 3: a run at `plan`, `implement`, `capture`,
    // `integrity`, `verify` or `publish` goes on at the start of its stage,
    // the one that a complete claim leaves among them; one at `ci` waits again (ORCH-12);
    // one at `ready` is reported as published; one whose row records a hit
    // reports it and starts nothing.
    let mut advisory_failure = None;
    let outcome = match (outcome, &sessions) {
        (
            Ok(
                Outcome::Claimed { run, .. }
                | Outcome::Exists {
                    run,
                    stage:
                        Stage::Plan
                        | Stage::Implement
                        | Stage::Capture
                        | Stage::Integrity
                        | Stage::Verify
                        | Stage::Publish
                        | Stage::Ci
                        | Stage::Review
                        | Stage::Ready
                        | Stage::HumanReview,
                },
            ),
            Some(sessions),
        ) => {
            // VAL-1a: before a stage starts an instance that shows it.
            match fetch_advisory(sessions, data_dir, started, &shutdown).await {
                advisory::Fetched::Interrupted => return report(others, None, interrupted),
                advisory::Fetched::Failed(failure) => advisory_failure = Some(failure),
                advisory::Fetched::Recent | advisory::Fetched::Updated => {}
            }
            go_on(&driver, run, &mut going).await
        }
        (outcome, _) => outcome,
    }
    .unwrap_or_else(Outcome::Failed);
    report(others, advisory_failure, outcome)
}

/// Has `driver` advance the run `run` until it rests, a stage that leaves
/// the run at the next followed by it in the same `sf run`, started from the
/// row as the next `sf run` would start it (ORCH-8, step 3): where the run
/// came to, with what this `sf run` made on the way named in it.
pub(crate) async fn go_on(
    driver: &Driver<'_>,
    run: RunId,
    going: &mut Going,
) -> Result<Outcome, String> {
    let mut made = Made::default();
    loop {
        let advanced = driver.advance(run, going).await?;
        if let Some(outcome) = made.take(advanced, going) {
            return Ok(outcome);
        }
    }
}

/// What the advances of one `sf run` came to before the last, which its
/// report names (CLI-3), kept apart from the driver: the session, the capture, the integrity check and the
/// verify that it made, each until the next takes it in.
#[derive(Debug, Default)]
pub struct Made {
    implemented: Option<(String, SessionReport)>,
    captured: Option<Capture>,
    checked: Option<Vec<Flag>>,
    verified: Option<Box<Verified>>,
    /// Whether this caller's last advance was the `ci` wait that followed its
    /// own publish.
    waited: bool,
    /// The publish and the wait whose satisfied checks led to `review`,
    /// which the report of `ready` takes in.
    concluded: Option<Box<Outcome>>,
}

impl Made {
    /// Takes in what `advanced` came to, and says where the run then
    /// rests, with what this caller made named in it: `None` where it goes
    /// on, with `going` ready for the next advance.
    pub fn take(&mut self, advanced: Advanced, going: &mut Going) -> Option<Outcome> {
        match advanced {
            Advanced::Implemented { summary, session } => {
                self.implemented = Some((summary, session));
            }
            Advanced::Captured { seq } => {
                self.captured = Some(Capture {
                    seq,
                    session: self.implemented.take(),
                });
            }
            Advanced::Checked(flags) => self.checked = Some(flags),
            Advanced::Verified(mut passed) => {
                passed.flags = self.checked.take();
                passed.captured = self.captured.take();
                self.verified = Some(passed);
            }
            Advanced::Published {
                mut outcome,
                pushed,
            } => {
                if let Outcome::Published { verified, .. } = outcome.as_mut() {
                    *verified = self.verified.take();
                }
                going.published = Some(outcome);
                going.since = going.since.max(pushed);
                self.waited = true;
            }
            Advanced::Concluded(outcome) => self.concluded = Some(outcome),
            Advanced::Planned(_) | Advanced::Reviewed(_) | Advanced::Round => {}
            Advanced::Rests(outcome) => {
                let outcome = match self.concluded.take() {
                    Some(concluded) => ci::after_review(*concluded, *outcome),
                    None => *outcome,
                };
                return Some(self.named(outcome));
            }
        }
        None
    }

    /// `outcome` with the session whose work a gate returned, where this
    /// caller ran it: a return of the `ci` wait names none.
    fn named(&mut self, mut outcome: Outcome) -> Outcome {
        if let Outcome::Returned { session, .. } = &mut outcome
            && session.is_none()
            && !self.waited
        {
            *session = self
                .implemented
                .take()
                .or_else(|| self.captured.take().and_then(|captured| captured.session))
                .or_else(|| {
                    self.verified
                        .take()
                        .and_then(|verified| verified.captured)
                        .and_then(|captured| captured.session)
                })
                .map(|(_, session)| session);
        }
        outcome
    }
}

/// Fetches the advisory database of the one ecosystem of v1 (9.5) into the
/// data directory, where its last good fetch is a day old or there is none
/// (VAL-1a). A test whose `sessions` name no remote fetches nothing.
pub(crate) async fn fetch_advisory(
    sessions: &Sessions<'_>,
    data_dir: &Path,
    now: SystemTime,
    shutdown: &CancellationToken,
) -> advisory::Fetched {
    let Some(source) = sessions.advisory else {
        return advisory::Fetched::Recent;
    };
    let database = EcosystemName::Rust.ecosystem().advisory_database();
    let clone = advisory::clone_dir(data_dir, &database);
    match source(&database) {
        Ok(remote) => advisory::fetch(sessions.git, &clone, &remote, now, shutdown).await,
        Err(error) => advisory::Fetched::Failed(advisory::Failure::of(error, &clone, now)),
    }
}

/// The App `id` with the private key in the file `key`, as `[github]` names
/// them (16.4), through a gateway to `api` with the retries of GH-14, its
/// reads cached in the table `etags` of `store` (GH-14, 18.1), `budget` the
/// content budget of GH-16, and with `scan` the literal-token scan of what
/// it writes (SEC-13).
///
/// # Errors
///
/// A key file that cannot be read or holds no key of an App, or an `api`
/// that is no address.
pub fn app(
    id: u64,
    key: &Path,
    api: &str,
    timer: Arc<dyn Timer>,
    scan: Scan,
    budget: Budget,
    store: &SqliteStore,
) -> Result<App, String> {
    let bytes =
        std::fs::read(key).map_err(|error| format!("cannot read {}: {error}", key.display()))?;
    let key = AppKey::from_pem(&bytes)
        .map_err(|error| format!("{} holds no key of an App: {error}", key.display()))?;
    let gateway = Gateway::new(api, timer, Backoff::DEFAULT)
        .map_err(|error| error.to_string())?
        .cached(Arc::new(StoreCache(store.etags())))
        .budgeted(budget);
    Ok(App::new(id, key, Arc::new(gateway), scan))
}

/// The gateway's cache in the table `etags` of the store (GH-14, 18.1). A
/// store that fails holds nothing for the gateway: the read is sent whole,
/// and the answer is not kept, so that a read answers as it would without
/// the cache.
struct StoreCache(factory_store::Etags);

impl Cache for StoreCache {
    fn get(&self, key: &str) -> Option<Cached> {
        let row = self.0.get(key).ok().flatten()?;
        Some(Cached {
            etag: row.etag,
            link: row.link,
            body: row.body,
        })
    }

    fn put(&self, key: &str, cached: Cached, now: SystemTime) {
        let row = factory_store::EtagRow {
            etag: cached.etag,
            link: cached.link,
            body: cached.body,
        };
        let _ = self.0.put(key, &row, timestamp_of(now));
    }

    fn remove(&self, key: &str) {
        let _ = self.0.remove(key);
    }
}

/// The run of the issue as the store holds it, or the claim. The other
/// non-terminal runs go into `others` as soon as they are known, so that a
/// later failure is reported with them, `existed` says whether the store
/// held a run of the issue, and `limits` takes the `[limits]` of the
/// repository's policy, where the claim read a valid one, for the limits of
/// 8.3 that it lowers (CFG-1).
pub(crate) async fn claim(
    driver: &Driver<'_>,
    app: &App,
    store: &SqliteStore,
    config: &OperatorConfig,
    target: &Target,
    (triple, clock, ids, probing): (Option<HostTriple>, &dyn Clock, &mut dyn IdGen, Probing),
    (others, existed, limits): (&mut Vec<OtherRun>, &mut bool, &mut Option<policy::Limits>),
) -> Result<Outcome, String> {
    // ORCH-12: from the store alone, so that they are named whatever GitHub
    // answers. The run of the issue is taken out once its key is known.
    let stored = |error: factory_store::StoreError| error.to_string();
    *others = store
        .active_runs()
        .map_err(stored)?
        .into_iter()
        .map(|row| OtherRun {
            run: row.id,
            issue: row.issue,
            stage: row.stage,
        })
        .collect();
    let repository = &target.repository;
    let repo = driver
        .repository_id(repository)
        .await
        .map_err(|error| format!("{repository} cannot be read: {error}"))?;
    let issue = IssueKey {
        repo,
        number: target.number,
    };
    others.retain(|other| other.issue != issue);
    let executor = Executor {
        app,
        store,
        repository,
        clock,
        host: None,
    };
    // 4.3, GH-3a: the labels are read through the capability probe, which
    // `sf run` makes at its start, whether it claims or goes on with a run.
    let (probe, due) = probe(app, store, repo, repository, clock, probing).await?;
    // 4.1: a detection of the mode is due with the probe. The claim makes
    // it at step 1, and where it ends before, it is made here.
    let due_detection = || async {
        if due {
            detect_due(app, store, config, (repo, repository), clock).await;
        }
    };
    if !probe.missing.is_empty() {
        due_detection().await;
        return Ok(Outcome::Ended(Ended::Labels(probe.missing)));
    }
    if let Some(row) = store.active_run(issue).map_err(stored)? {
        *existed = true;
        due_detection().await;
        // ORCH-8, step 3: a run at `claim` has its claim completed first,
        // by the driver.
        return Ok(Outcome::Exists {
            run: row.id,
            stage: row.stage,
        });
    }
    // 8.3: `limits` takes the limits that the repository's policy gives,
    // where this claim reads it.
    let mut detected = false;
    let read = read(
        app,
        (store, repo, clock, &mut detected),
        config,
        target,
        triple,
        limits,
    )
    .await;
    if !detected {
        due_detection().await;
    }
    let read = match read? {
        Ok(read) => read,
        Err(ended) => return Ok(Outcome::Ended(ended)),
    };
    // Step 2: the engine makes the run, and the row holds it.
    let run = ids.run_id();
    let at = clock.now();
    let (state, writes) = engine::step(
        State::new(engine_config()),
        Event::Claim {
            run,
            issue,
            base_sha: read.head.clone(),
            at,
            plans: read.plans,
        },
    );
    let claimed = state
        .runs
        .get(&run)
        .ok_or_else(|| "the engine made no run of the claim".to_owned())?;
    let row = RunRow {
        id: claimed.id,
        issue: claimed.issue,
        claimed_at: claimed.claimed_at,
        stage: claimed.stage,
        status: claimed.status,
        attempt: claimed.attempt,
        rounds: claimed.rounds,
        deadline: None,
        branch: None,
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: encode(&read).to_string().into_bytes(),
            snapshot_sha256: read.snapshot.snapshot_sha256.clone(),
            title_body_sha256: read.snapshot.title_body_sha256.clone(),
        },
        base_sha: claimed.base_sha.clone(),
        policy_sha: claimed.base_sha.clone(),
        ref_attempted: false,
        candidate: None,
        captured_tree: None,
        pushed_head: None,
        feedback: None,
        hit: None,
        enforcement_mode: Some(read.enforcement.mode),
        size_strikes: 0,
        review: None,
        engine: EngineRun::of(claimed),
        spend: Usage::default(),
    };
    let event = NewEvent {
        run,
        at,
        kind: "claim".to_owned(),
        detail: json!({
            "approver": read.approver.login,
            "approved_at": read.approved_at,
            "base_sha": read.head.0,
            "policy_sha": read.head.0,
            "classes": classes_json(&read.classes),
            "plans": read.plans,
            "enforcement_mode": read.enforcement.mode.name(),
            "snapshot_sha256": read.snapshot.snapshot_sha256,
            "title_body_sha256": read.snapshot.title_body_sha256,
        })
        .to_string(),
    };
    // ORCH-3: the writes that the claim asks for are recorded with it.
    store
        .commit(
            Transition::event(event)
                .with_run(RunWrite::Insert(row.clone()))
                .with_writes(execute::outbox_writes(&writes)),
        )
        .map_err(stored)?;
    // Steps 3 to 5.
    let outcome = complete(&executor, false, row, state, writes).await;
    driver::boundary(store, run, Stage::Claim);
    outcome
}

/// The row of the run `run`, and the sequence number that its next stage
/// execution takes: one above the last that the store records (ORCH-8).
///
/// # Errors
///
/// What failed in the store, or a run that it does not hold.
fn stored_run(store: &SqliteStore, run: RunId) -> Result<(RunRow, u64), String> {
    let stored = |error: factory_store::StoreError| error.to_string();
    let row = store
        .run(run)
        .map_err(stored)?
        .ok_or_else(|| format!("the store has no run {}", run_id_text(run)))?;
    let next_seq = store
        .activities(run)
        .map_err(stored)?
        .last()
        .map_or(0, |activity| activity.id.seq + 1);
    Ok((row, next_seq))
}

/// The engine of `sf run` (8.8).
pub(crate) fn engine_config() -> EngineConfig {
    EngineConfig {
        caps: engine::RoundCaps::default(),
        merge_strategy: engine::MergeStrategy::Human,
        mode: Mode::Foreground,
    }
}

/// The engine's run of a row whose recorded stage is `claim`: what the
/// claim holds, and nothing of a later stage, which such a row has none of.
/// The sequence numbers start again at 0: an effect id lives within one
/// advance (ORCH-3), and a run in `claim` has no activity whose id a number
/// could repeat.
fn claiming(row: &RunRow) -> engine::Run {
    engine_run(row, 0)
}

/// The engine's run of a row at `claim`, `implement`, `capture`,
/// `integrity`, `verify`, `publish` or `ci`, whose sequence numbers start
/// at `next_seq`: what the row holds of those stages. A row at
/// `integrity`, `verify` or `publish` holds its candidate (ORCH-6), one that
/// pushed holds the head that the factory last pushed, one that wrote its
/// pull request holds its number, one that wrote its status comment holds
/// its id, and one that a hit stopped records it (SEC-13). The feedback of a return is named on the row and read from its
/// file (ORCH-10).
fn engine_run(row: &RunRow, next_seq: u64) -> engine::Run {
    engine::Run {
        id: row.id,
        issue: row.issue,
        claimed_at: row.claimed_at,
        base_sha: row.base_sha.clone(),
        plans: row.engine.plans,
        attempt: row.attempt,
        stage: row.stage,
        status: row.status,
        escalation: None,
        rest: None,
        rounds: row.rounds,
        restarts: 0,
        abandoned: 0,
        activity: None,
        starting: None,
        awaiting: None,
        awaited: None,
        queued: std::collections::VecDeque::new(),
        cancelling: false,
        candidate: row
            .candidate
            .as_ref()
            .map(|candidate| candidate.sha.clone()),
        feedback: None,
        hit: row.hit.is_some(),
        flagged: false,
        head: row.pushed_head.clone(),
        pushed: row.pushed_head.iter().cloned().collect(),
        pull_request: row.pull_request.is_some(),
        status_comment: row.status_comment.is_some(),
        returned_from: None,
        approval: None,
        reviewed: row.engine.reviewed,
        reviews: row.review.into_iter().collect(),
        edited: false,
        next_seq,
        // 8.6: the backoff counts on until a step moves the run to another
        // stage, whichever transaction of the stage commits in between.
        backoff: row.engine.backoff,
    }
}

/// When a claim makes the capability probe of its repository (4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probing {
    /// Each time: `sf run` at its start, and the daemon on the first claim
    /// of a repository after it started.
    Always,
    /// Where the store says that it is due, and where the last found a label
    /// missing, which the operator adds before the next claim: the daemon's
    /// later claims.
    WhenDue,
}

/// The capability probe of `repository`, made and recorded in the store
/// where `probing` asks for one, and otherwise the last that the store
/// records (4.3).
///
/// The second value says whether the probe was made, and with it a
/// detection of the enforcement mode is due (4.1).
async fn probe(
    app: &App,
    store: &SqliteStore,
    repo: RepoId,
    repository: &Repository,
    clock: &dyn Clock,
    probing: Probing,
) -> Result<(Probe, bool), String> {
    let stored = |error: factory_store::StoreError| error.to_string();
    if probing == Probing::WhenDue
        && let Some(last) = store.probe(repo).map_err(stored)?
        && last.missing.is_empty()
        && !last.due(clock.now())
    {
        return Ok((last, false));
    }
    let probe = app
        .probe(repository, clock.now())
        .await
        .map_err(|error| format!("the capability probe of {repository} failed: {error}"))?;
    store.record_probe(repo, &probe).map_err(stored)?;
    Ok((probe, true))
}

/// A detection of the enforcement mode of `repository` (4.1), with the CI
/// checks `ci` of VAL-8, recorded in the store as the last of `repo`
/// (18.1). A contributing ruleset whose `updated_at` moved since the last
/// detection, or that did not contribute to it, is logged: its bypass list
/// is unverified until `sf repo check` passes (DEP-4), which no build has
/// yet, so the mode that the rules give holds.
pub(crate) async fn detect(
    app: &App,
    store: &SqliteStore,
    (repo, repository): (RepoId, &Repository),
    ci: &[factory_core::config::RequiredCheck],
    clock: &dyn Clock,
) -> Result<Detection, String> {
    let stored = |error: factory_store::StoreError| error.to_string();
    let detection = app
        .enforcement(repository, ci)
        .await
        .map_err(|error| format!("the rules of the default branch cannot be read: {error}"))?;
    if let Some(last) = store.mode(repo).map_err(stored)? {
        for id in last.changed(&detection.rulesets) {
            tracing::info!(
                repository = %repository,
                ruleset = id,
                mode = %detection.mode,
                "a contributing ruleset changed since the last detection, and its bypass list \
                 is unverified until `sf repo check` (DEP-4)"
            );
        }
    }
    store
        .record_mode(repo, &detection.record(clock.now()))
        .map_err(stored)?;
    Ok(detection)
}

/// The detection that is due with the probe of `repository` (4.1), made
/// where the claim ended before its own: with the required checks of the
/// policy at the head of the default branch (VAL-8), as the claim reads
/// them. Where that policy is invalid nothing names the checks, and no
/// detection is made. A detection that fails records nothing, and the
/// claim's outcome stands.
async fn detect_due(
    app: &App,
    store: &SqliteStore,
    config: &OperatorConfig,
    (repo, repository): (RepoId, &Repository),
    clock: &dyn Clock,
) {
    let detected = async {
        let head = app
            .default_head(repository)
            .await
            .map_err(|error| format!("the head of the default branch cannot be read: {error}"))?;
        let at = app
            .policy_at(repository, &head)
            .await
            .map_err(|error| format!("the policy at {} cannot be read: {error}", head.0))?;
        let governing = at
            .read
            .map_err(|fault| format!("the policy at {} is invalid: {fault}", head.0))?;
        let ci = factory_core::ci::of_repository(
            config,
            &repository.to_string(),
            &governing.policy.ci.extra_required_checks,
        );
        detect(app, store, (repo, repository), &ci, clock).await
    };
    if let Err(error) = detected.await {
        tracing::warn!(
            repository = %repository,
            "the enforcement mode was not detected: {error}"
        );
    }
}

/// The labels that step 4 of 8.2 removes from an issue that carries
/// `labels`: every `state:*` label but `state:in-progress`, and
/// `needs:clarification`, in the order the issue carries them.
fn removed_at_claim(labels: &[String]) -> Vec<&str> {
    labels
        .iter()
        .map(String::as_str)
        .filter(|label| {
            (label.starts_with("state:") && *label != IN_PROGRESS)
                || *label == "needs:clarification"
        })
        .collect()
}

/// What a write came to: its outcome for the engine, the detail of its
/// result event, and what stopped the run, where it did.
struct Written {
    outcome: WriteOutcome,
    detail: Value,
    stop: Option<WriteStop>,
}

impl Written {
    fn succeeded(detail: Value) -> Self {
        Self {
            outcome: WriteOutcome::Succeeded,
            detail,
            stop: None,
        }
    }

    fn failed(error: &factory_github::gateway::Error) -> Self {
        let error = error.to_string();
        Self {
            outcome: WriteOutcome::Failed,
            detail: json!({ "error": error }),
            stop: Some(WriteStop::Failed { error }),
        }
    }
}

/// A failure of a call to GitHub during a write of `stage`: a Transient
/// one, which reaches no engine and ends the command (8.6), or the result
/// of the write.
fn deterministic(
    what: &str,
    stage: Stage,
    error: &factory_github::gateway::Error,
) -> Result<Written, String> {
    match error.failure() {
        Failure::Permanent => Ok(Written::failed(error)),
        Failure::Transient | Failure::RateLimited { .. } => Err(format!(
            "{what} met a failure that the retries of GH-14 did not end: {error}. The run keeps \
             the stage `{}`, and the next `sf run` {} (ORCH-7)",
            stage.name(),
            if stage == Stage::Claim {
                "completes the claim"
            } else {
                "starts it over"
            },
        )),
    }
}

/// [`deterministic`] during the claim.
fn deterministic_claim(
    what: &str,
    error: &factory_github::gateway::Error,
) -> Result<Written, String> {
    deterministic(what, Stage::Claim, error)
}

/// Has the executor make the writes of the claim that `step` returned in
/// `writes`, for the run of `row` whose engine is `state`, and reports where
/// the run then is (ORCH-7). `replay` says whether the attempt of the create
/// was on the row when this `sf run` started (8.2).
async fn complete(
    executor: &Executor<'_>,
    replay: bool,
    mut row: RunRow,
    state: State,
    writes: Vec<Effect>,
) -> Result<Outcome, String> {
    let made = executor
        .execute(
            &mut row,
            state,
            writes,
            Pass {
                replay,
                ..Pass::default()
            },
        )
        .await?;
    let run = made
        .state
        .runs
        .get(&row.id)
        .ok_or_else(|| "the engine lost the run of the claim".to_owned())?;
    match (run.rest, made.stop) {
        (Some(Rest::Claimed), _) => Ok(Outcome::Claimed {
            run: run.id,
            stage: run.stage,
            branch: work_branch(row.issue.number),
        }),
        (Some(Rest::Stopped(_)), Some(stop)) => Ok(Outcome::Stopped {
            run: run.id,
            stage: run.stage,
            status: run.status,
            stop,
        }),
        // SEC-13: a hit in the text of the status comment.
        (Some(Rest::Stopped(engine::Stop::Hit)), None) => Ok(Outcome::Halted {
            run: run.id,
            stage: run.stage,
            halt: Halt::Hit {
                places: row
                    .hit
                    .as_deref()
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect(),
            },
        }),
        (rest, _) => Err(format!(
            "the engine left the run of the claim at the stage `{}`, at rest as {rest:?}",
            run.stage.name()
        )),
    }
}

/// The writes of the claim, each under its key of 8.5, as the executor
/// makes them (ORCH-7).
impl Executor<'_> {
    /// Step 3 of 8.2. The create is a replay where `replay` says that the
    /// attempt was on the row when this `sf run` started (ORCH-7).
    async fn create_branch(
        &self,
        row: &mut RunRow,
        base_sha: &Sha,
        replay: bool,
        scope: Scope,
    ) -> Result<Written, String> {
        let branch = work_branch(row.issue.number);
        if !row.ref_attempted {
            // 8.5: the attempt is journalled before the create is sent.
            row.ref_attempted = true;
            let event = NewEvent {
                run: row.id,
                at: self.clock.now(),
                kind: "write_attempted".to_owned(),
                detail:
                    json!({ "write": "create_branch", "branch": branch, "base_sha": base_sha.0 })
                        .to_string(),
            };
            self.store
                .commit(Transition::event(event).with_run(RunWrite::Update(row.clone())))
                .map_err(|error| error.to_string())?;
        }
        let created = self
            .app
            .create_ref(scope, self.repository, &branch, base_sha)
            .await;
        failpoint::hit("create-ref");
        let created = match created {
            Ok(created) => created,
            Err(error) => return deterministic_claim("the create of the ref", &error),
        };
        let Some(message) = created.refused else {
            return Ok(Written::succeeded(json!({ "branch": branch })));
        };
        // A 422: the read of the ref by its exact name decides (8.2).
        let replay = replay || created.after_transient;
        let head = match self.app.branch_head(self.repository, &branch).await {
            Ok(head) => head,
            Err(error) => return deterministic_claim("the read of the ref", &error),
        };
        let Some(sha) = head else {
            // GH-22: a second read of the rules, whatever it lists.
            let rules = self
                .app
                .branch_rules(self.repository, &branch)
                .await
                .map_err(|error| error.to_string());
            let listed = rules.as_ref().map_or_else(
                |error| json!({ "error": error }),
                |rules| json!(rules.iter().map(|rule| &rule.kind).collect::<Vec<_>>()),
            );
            return Ok(Written {
                outcome: WriteOutcome::Failed,
                detail: json!({ "branch": branch, "message": message, "rules": listed }),
                stop: Some(WriteStop::CreateRefused {
                    branch,
                    message,
                    rules,
                }),
            });
        };
        if replay && sha == *base_sha {
            return Ok(Written::succeeded(
                json!({ "branch": branch, "message": message, "replay": true }),
            ));
        }
        if self.left_by_a_cancelled_run(row.issue)? {
            if let Err(error) = self
                .app
                .force_ref(scope, self.repository, &branch, base_sha)
                .await
            {
                return deterministic_claim("the force-update of the ref", &error);
            }
            failpoint::hit("force-ref");
            return Ok(Written::succeeded(
                json!({ "branch": branch, "message": message, "forced_from": sha.0 }),
            ));
        }
        Ok(Written {
            outcome: WriteOutcome::ForeignRef,
            detail: json!({ "branch": branch, "message": message, "sha": sha.0 }),
            stop: Some(WriteStop::ForeignRef { branch, sha }),
        })
    }

    /// Whether a `cancelled` run of this store left the work branch of the
    /// issue (8.2): one whose row records the branch, which it does once the
    /// run holds its ref. A run that was closed at its claim for a ref it
    /// did not make left none (ORCH-11).
    fn left_by_a_cancelled_run(&self, issue: IssueKey) -> Result<bool, String> {
        let runs = self
            .store
            .issue_runs(issue)
            .map_err(|error| error.to_string())?;
        Ok(runs
            .iter()
            .any(|run| run.status == RunStatus::Cancelled && run.branch.is_some()))
    }

    /// Step 4 of 8.2, with the endpoints of GH-1: the issue's labels are
    /// read, `state:in-progress` is added where the issue lacks it, and each
    /// label that the step removes is removed where the issue carries it, so
    /// that a replay changes no label twice (INV-7).
    async fn set_in_progress(&self, row: &RunRow, scope: Scope) -> Result<Written, String> {
        let number = row.issue.number;
        let labels = match self.app.issue_labels(self.repository, number).await {
            Ok(labels) => labels,
            Err(error) => return deterministic_claim("the read of the issue's labels", &error),
        };
        let mut added = Vec::new();
        if !labels.iter().any(|label| label == IN_PROGRESS) {
            if let Err(error) = self
                .app
                .add_labels(scope, self.repository, number, &[IN_PROGRESS])
                .await
            {
                return deterministic_claim("the add of `state:in-progress`", &error);
            }
            failpoint::hit("add-label");
            added.push(IN_PROGRESS);
        }
        let removed = removed_at_claim(&labels);
        for label in &removed {
            if let Err(error) = self
                .app
                .remove_label(scope, self.repository, number, label)
                .await
            {
                return deterministic_claim(&format!("the removal of `{label}`"), &error);
            }
            failpoint::hit("remove-label");
        }
        Ok(Written::succeeded(
            json!({ "added": added, "removed": removed }),
        ))
    }
}

/// Step 1 of 8.2, in its order, after the read of the labels of GH-3a:
/// what the claim read, or why it ended. `detected` says whether it came to
/// its detection of the enforcement mode, which it records in `store` as
/// the last of `repo` (4.1).
async fn read(
    app: &App,
    (store, repo, clock, detected): (&SqliteStore, RepoId, &dyn Clock, &mut bool),
    config: &OperatorConfig,
    target: &Target,
    triple: Option<HostTriple>,
    limits: &mut Option<policy::Limits>,
) -> Result<Result<Claim, Ended>, String> {
    let repository = &target.repository;
    let number = target.number;
    let failed = |what: &str| {
        let what = what.to_owned();
        move |error: factory_github::gateway::Error| format!("{what} cannot be read: {error}")
    };

    let branch = work_branch(number);
    let rules = app
        .branch_rules(repository, &branch)
        .await
        .map_err(failed("the rules on the name of the work branch"))?;
    if !rules.is_empty() {
        return Ok(Err(Ended::BranchRules { branch, rules }));
    }

    let mut issue = app
        .read_issue(repository, number)
        .await
        .map_err(failed(&format!("issue #{number}")))?;
    let mut authority = Authority::default();
    app.read_authority(repository, accounts(&issue.issue), &mut authority)
        .await
        .map_err(failed("the permissions of the accounts of the issue"))?;
    let bot = app
        .bot_id(repository)
        .await
        .map_err(failed("the bot account of the App"))?;
    let (approver, approved_at) = match approval(&issue.issue, &authority, bot) {
        Ok(approval) => (approval.approver.clone(), approval.at.to_string()),
        Err(refusals) => return Ok(Err(Ended::Issue(refusals))),
    };

    app.read_comments(&mut issue, &mut authority)
        .await
        .map_err(failed(&format!("the comments of issue #{number}")))?;
    let classes = classes(&issue.issue, &authority, bot);

    let head = app
        .default_head(repository)
        .await
        .map_err(failed("the head of the default branch"))?;
    let tree = app
        .base_tree(repository, &head)
        .await
        .map_err(failed(&format!("the base tree at {}", head.0)))?;
    let faults = base_tree::faults(&tree);
    if !faults.is_empty() {
        return Ok(Err(Ended::BaseTree {
            commit: head,
            faults,
        }));
    }

    let at = app
        .policy_at(repository, &head)
        .await
        .map_err(failed(&format!("the policy at {}", head.0)))?;
    let governing = match at.read {
        Ok(governing) => governing,
        Err(fault) => {
            return Ok(Err(Ended::Policy {
                commit: head,
                fault,
            }));
        }
    };
    *limits = Some(governing.policy.limits.clone());
    // VAL-13: whether `review` runs for this issue, whose model and price
    // the claim then looks up (BUD-3).
    let operator = config
        .repositories
        .iter()
        .find(|entry| entry.name == repository.to_string())
        .is_none_or(|entry| entry.review);
    let review =
        factory_core::reviewer::Skip::of(classes.tier, governing.policy.stages.review, operator)
            .is_none();
    // 7.3, CFG-1: whether `plan` runs for this issue, by its tier, the plan
    // gate (7.4) and the policy, whose model and price the claim then looks
    // up (BUD-3).
    let gated = classes.risk == Risk::High || classes.plan_gate;
    let plans = factory_core::planner::Skip::of(classes.tier, gated, governing.policy.stages.plan)
        .is_none();
    let missing = held_to_the_host(config, &governing, triple, (plans, review));
    if !missing.is_empty() {
        return Ok(Err(Ended::Host {
            commit: head,
            missing,
        }));
    }
    // 4.1: the mode, with the required checks of this policy (VAL-8).
    let ci = factory_core::ci::of_repository(
        config,
        &repository.to_string(),
        &governing.policy.ci.extra_required_checks,
    );
    // It is a detection of the repository's mode too, recorded as its last
    // (4.1, DEP-4). One that fails is not made again by the claim.
    *detected = true;
    let enforcement = detect(app, store, (repo, repository), &ci, clock).await?;

    // The snapshot is sanitised (SEC-4), and the rules of WI-4 read what the
    // sanitisation left.
    let admitted = issue.comments.admitted(&authority);
    let captured = snapshot(&issue.comments.texts(&issue.issue, &admitted));
    let (title, body) = match &captured {
        Ok(snapshot) => (&snapshot.title.text, &snapshot.body.text),
        Err(large) => (&large.title.text, &large.body.text),
    };
    if let Err(rules) = claim_rules(title, body) {
        return Ok(Err(Ended::Rules(rules)));
    }
    let Ok(snapshot) = captured else {
        return Err("the body is over its cap, and WI-4 found no rule that it fails".to_owned());
    };
    Ok(Ok(Claim {
        snapshot,
        classes,
        approver,
        approved_at,
        head,
        enforcement,
        plans,
    }))
}

/// Everything that the host lacks of what `governing` names: the toolchain
/// and the check tools (WS-7, WS-7a), then the row of the price table for
/// the model of each stage that this build runs a session of (BUD-3). Where
/// `plan` runs for the issue (7.3), and where `review` does (VAL-13), the
/// policy names a model for it.
fn held_to_the_host(
    config: &OperatorConfig,
    governing: &factory_github::commit::Governing,
    triple: Option<HostTriple>,
    (plans, review): (bool, bool),
) -> Vec<String> {
    let policy = &governing.policy;
    let mut missing: Vec<String> = match (triple, &governing.toolchain_file) {
        (None, _) => {
            vec!["this build has no host triple of 4.4, so no toolchain is found".to_owned()]
        }
        (Some(_), Err(error)) => vec![host::Missing::ToolchainFile(error.clone()).to_string()],
        (Some(triple), Ok(file)) => host::resolve(
            policy.ecosystem.ecosystem(),
            triple,
            Directories::of(config, policy.ecosystem),
            file.as_deref(),
            &policy.tools,
        )
        .err()
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect(),
    };
    for stage in SessionStage::BUILT {
        if (*stage == SessionStage::Review && !review) || (*stage == SessionStage::Plan && !plans) {
            continue;
        }
        if *stage == SessionStage::Plan && policy.models.plan.is_none() {
            missing.push(
                "the policy names no model for `plan`, which runs for this issue (7.3), so no \
                 session of it would start (16.2, BUD-3)"
                    .to_owned(),
            );
        }
        if *stage == SessionStage::Review && policy.models.review.is_none() {
            missing.push(
                "the policy names no model for `review`, which runs for this issue (VAL-13), \
                 so no session of it would start (16.2, BUD-3)"
                    .to_owned(),
            );
        }
        if let Some(model) = policy.models.get(*stage)
            && !config.prices.contains_key(&model.id)
        {
            missing.push(format!(
                "the price table has no row for `{}`, the model of `{stage}` (BUD-3)",
                model.id
            ));
        }
    }
    missing
}

fn removed(removed: Removed) -> Value {
    json!({
        "html_comments": removed.html_comments,
        "characters": removed.characters,
    })
}

fn sanitised(text: &Sanitised) -> Value {
    json!({
        "text": text.text,
        "removed": removed(text.removed),
        "unclosed": text.unclosed,
    })
}

fn classes_json(classes: &Classes) -> Value {
    let tier = match classes.tier {
        Tier::Zero => 0,
        Tier::One => 1,
        Tier::Two => 2,
    };
    let risk = match classes.risk {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
    };
    json!({
        "tier": tier,
        "risk": risk,
        "ci": classes.ci,
        "spec_delta": classes.spec_delta,
        "plan_gate": classes.plan_gate,
        "labels": classes.labels,
    })
}

/// The bytes of the snapshot on the run row (ORCH-6): the snapshot, with
/// the tier, the risk and the type that the claim recorded (8.2), which
/// ORCH-9 compares with the labels that the issue carries later.
fn encode(claim: &Claim) -> Value {
    encode_snapshot(&claim.snapshot, &claim.classes, &claim.approver)
}

/// The bytes of the snapshot on the run row, as [`encode`] writes them, of
/// `snapshot` with `classes` and `approver`: also those of a run that
/// `sf rebuild` makes (8.4).
pub(crate) fn encode_snapshot(snapshot: &Snapshot, classes: &Classes, approver: &Account) -> Value {
    let comments: Vec<Value> = snapshot
        .comments
        .iter()
        .map(|comment| {
            let content = match &comment.content {
                Content::Text { text, unclosed } => {
                    json!({ "text": text, "unclosed": unclosed })
                }
                Content::OverCap { bytes } => json!({ "over_cap": bytes }),
            };
            json!({
                "author": comment.author,
                "created_at": comment.created_at,
                "removed": removed(comment.removed),
                "content": content,
            })
        })
        .collect();
    json!({
        "title": sanitised(&snapshot.title),
        "body": sanitised(&snapshot.body),
        "comments": comments,
        "left_out": snapshot.left_out,
        "classes": classes_json(classes),
        "approver": {
            "login": approver.login,
            "id": approver.id,
        },
    })
}

/// The approver of the claim, whom the trailer `Co-authored-by` names (5.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Approver {
    pub(crate) login: String,
    /// Its id, which a User that approved has (SEC-1).
    pub(crate) id: u64,
}

/// The approver that [`encode`] wrote into the snapshot of the run row.
///
/// # Errors
///
/// Where the bytes hold no approver with a login and an id.
pub(crate) fn approver(stored: &StoredSnapshot) -> Result<Approver, String> {
    let value: Value = serde_json::from_slice(&stored.bytes)
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
    let approver = &value["approver"];
    match (approver["login"].as_str(), approver["id"].as_u64()) {
        (Some(login), Some(id)) => Ok(Approver {
            login: login.to_owned(),
            id,
        }),
        _ => Err("the snapshot of the run row names no approver with a login and an id".to_owned()),
    }
}

/// The type of the issue that the claim recorded in the snapshot of the run
/// row (8.2): whether it is `type:ci` and whether it is `type:spec-delta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IssueType {
    pub(crate) ci: bool,
    pub(crate) spec_delta: bool,
}

/// The type that [`encode`] wrote into the snapshot of the run row.
///
/// # Errors
///
/// Where the bytes hold no type.
pub(crate) fn issue_type(stored: &StoredSnapshot) -> Result<IssueType, String> {
    let value: Value = serde_json::from_slice(&stored.bytes)
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
    let classes = &value["classes"];
    match (classes["ci"].as_bool(), classes["spec_delta"].as_bool()) {
        (Some(ci), Some(spec_delta)) => Ok(IssueType { ci, spec_delta }),
        _ => Err("the snapshot of the run row records no type of the issue".to_owned()),
    }
}

/// The tier, risk and type labels that the claim recorded in the snapshot
/// of the run row (8.2), which ORCH-9 compares with those that the issue
/// carries.
///
/// # Errors
///
/// Where the bytes hold no such list.
pub(crate) fn claimed_classes(stored: &StoredSnapshot) -> Result<Vec<String>, String> {
    let value: Value = serde_json::from_slice(&stored.bytes)
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
    value["classes"]["labels"]
        .as_array()
        .and_then(|labels| {
            labels
                .iter()
                .map(|label| label.as_str().map(str::to_owned))
                .collect()
        })
        .ok_or_else(|| "the snapshot of the run row records no class labels".to_owned())
}

/// The snapshot of the run row, as [`encode`] wrote it, with its two
/// hashes.
///
/// # Errors
///
/// Where the bytes are not what [`encode`] writes.
pub(crate) fn decode(stored: &StoredSnapshot) -> Result<Snapshot, String> {
    let value: Value = serde_json::from_slice(&stored.bytes)
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
    let unread = |what: &str| format!("the snapshot of the run row has no {what}");
    let number = |value: &Value, what: &str| {
        value
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .ok_or_else(|| unread(what))
    };
    let removed = |value: &Value| -> Result<Removed, String> {
        Ok(Removed {
            html_comments: number(&value["html_comments"], "count of HTML comments")?,
            characters: number(&value["characters"], "count of characters")?,
        })
    };
    let text = |value: &Value, what: &str| {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| unread(what))
    };
    let sanitised = |value: &Value, what: &str| -> Result<Sanitised, String> {
        Ok(Sanitised {
            text: text(&value["text"], what)?,
            removed: removed(&value["removed"])?,
            unclosed: value["unclosed"].as_bool().ok_or_else(|| unread(what))?,
        })
    };
    let comments = value["comments"]
        .as_array()
        .ok_or_else(|| unread("comments"))?
        .iter()
        .map(|comment| {
            let content = &comment["content"];
            let content = match content.get("over_cap") {
                Some(bytes) => Content::OverCap {
                    bytes: number(bytes, "size of a comment")?,
                },
                None => Content::Text {
                    text: text(&content["text"], "comment")?,
                    unclosed: content["unclosed"]
                        .as_bool()
                        .ok_or_else(|| unread("comment"))?,
                },
            };
            Ok(SnapshotComment {
                author: text(&comment["author"], "author of a comment")?,
                created_at: text(&comment["created_at"], "time of a comment")?,
                removed: removed(&comment["removed"])?,
                content,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Snapshot {
        title: sanitised(&value["title"], "title")?,
        body: sanitised(&value["body"], "body")?,
        comments,
        left_out: number(&value["left_out"], "count of comments left out")?,
        snapshot_sha256: stored.snapshot_sha256.clone(),
        title_body_sha256: stored.title_body_sha256.clone(),
    })
}

/// The host's git (WS-8), through which the installation token reaches
/// `git push` by the credential helper of this binary alone (13.5).
///
/// # Errors
///
/// Where the binary of this process cannot be found.
pub(crate) fn host_git() -> Result<factory_git::GitCli, String> {
    let sf =
        std::env::current_exe().map_err(|error| format!("cannot find the sf binary: {error}"))?;
    Ok(factory_git::GitCli::new(
        sandbox_exec::on_the_path("git").unwrap_or_else(|| PathBuf::from("/usr/bin/git")),
    )
    .with_credential_helper(sf))
}

/// [`run`], with the handlers of SIGINT and SIGTERM installed before
/// anything is created: the first of either cancels [`Inputs::shutdown`]
/// (19.3, ORCH-8).
pub async fn signalled(config: &OperatorConfig, target: &Target, inputs: Inputs<'_>) -> Report {
    let interrupts = sandbox_exec::Interrupts::install();
    let shutdown = inputs.shutdown.clone();
    let done = CancellationToken::new();
    let watch = async {
        tokio::select! {
            () = interrupts.received() => shutdown.cancel(),
            () = done.cancelled() => {}
        }
    };
    let command = async {
        tracing::info!(issue = %target, "sf run starts");
        let report = run(config, target, inputs).await;
        tracing::info!(
            issue = %target,
            succeeded = report.succeeded(),
            "sf run ends"
        );
        done.cancel();
        report
    };
    tokio::join!(command, watch).0
}

/// `sf run <target>`: runs the command, writes the report to stdout, as
/// JSON where `json` holds, and exits as CLI-3 says.
pub fn main(target: &str, json: bool) -> ExitCode {
    // 15.1: the log, on the standard error and on disk, never on stdout.
    let installed = crate::logging::install();
    let fail = |error: String| {
        if json {
            println!(
                "{}",
                json!({ "ok": false, "outcome": "refused", "error": error })
            );
        } else {
            eprintln!("sf run: {error}");
        }
        ExitCode::FAILURE
    };
    if let Err(error) = installed {
        return fail(error);
    }
    let Some(target) = Target::parse(target) else {
        return fail(format!("`{target}` is no issue of the form `owner/repo#n`"));
    };
    let config = match sandbox_exec::operator_config() {
        Ok(config) => config,
        Err(error) => return fail(error.to_string()),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(format!("cannot start the runtime: {error}")),
    };
    let mut ids = Uuid7::new(SystemClock);
    // A level that this host cannot provide fails the session and nothing
    // before it, so that the token is still read first (SEC-7, SEC-13).
    let backend =
        sandbox_exec::backend(sandbox_exec::level(&config)).map_err(|error| error.to_string());
    let git = match host_git() {
        Ok(git) => git,
        Err(error) => return fail(error),
    };
    let shutdown = CancellationToken::new();
    let inputs = Inputs {
        api: factory_github::gateway::API,
        timer: Arc::new(SystemTimer::default()),
        triple: HostTriple::THIS,
        clock: &SystemClock,
        ids: &mut ids,
        sessions: Some(Sessions {
            sandbox: backend.as_ref().map(AsRef::as_ref).map_err(String::as_str),
            connect: implement::resolve,
            git: &git,
            remote: &implement::github_remote,
            agent: implement::Agent::Claude {
                tested: factory_agent::claude::TESTED_RANGE,
            },
            idle: crate::session::IDLE,
            batch_interval: crate::session::BATCH_INTERVAL,
            advisory: Some(&implement::advisory_remote),
        }),
        shutdown: shutdown.clone(),
    };
    let report = runtime.block_on(signalled(&config, &target, inputs));
    if json {
        println!("{}", report.json());
    } else {
        print!("{}", report.text());
    }
    report.exit_code()
}

#[cfg(test)]
mod tests {
    use super::{Cache, Cached, SqliteStore, StoreCache};

    /// GH-14: the gateway's cache keeps, replaces and removes a row of the
    /// table `etags` of the store, and reads it back as it was kept.
    #[test]
    fn the_cache_in_the_store_keeps_and_removes_an_answer() {
        let dir = std::env::temp_dir().join(format!("sf-run-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error}"));
        let store = SqliteStore::open(&dir).unwrap_or_else(|error| panic!("{error}"));
        let cache = StoreCache(store.etags());
        let cached = Cached {
            etag: "\"e\"".to_owned(),
            link: Some("</x?page=2>; rel=\"next\"".to_owned()),
            body: b"[1]".to_vec(),
        };
        assert_eq!(cache.get("/x"), None);
        cache.put("/x", cached.clone(), std::time::SystemTime::now());
        assert_eq!(cache.get("/x"), Some(cached));
        cache.remove("/x");
        assert_eq!(cache.get("/x"), None);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
