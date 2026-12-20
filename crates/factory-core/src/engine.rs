//! The pure engine of SPEC 8.1, in the two modes that it is driven in (22).
//!
//! [`step`] is `step(State, Event) -> (State, Vec<Effect>)` (ORCH-1). It reads
//! no clock, makes no id at random and performs no I/O: the time and the run
//! id of a claim arrive in its [`Event`], made by the caller through [`Clock`]
//! and [`IdGen`], and every other id is derived from the state. The effect id
//! and the activity id are the run id and a sequence number of the run, as
//! the `<run>/<seq>` of the comment marker of 8.5 is. The maps of [`State`]
//! are ordered, so the effects of a step come in one order on every run.
//!
//! The awaited writes of a stage are asked for one at a time, in the order in
//! which they are to be made, and the next only once the one before has its
//! result (ORCH-7). The run leaves a writing stage only when every write of it
//! has its result. A result is applied once (ORCH-3): a result whose effect id
//! the run does not await, or an end of an activity that is not the run's live
//! one, leaves the state as it is.
//!
//! **[`Mode::Foreground`]** is the engine that `sf run` drives through M1
//! (8.8). The pipeline is `claim → [plan] → implement → capture → integrity →
//! verify → publish → ci → [review] → ready → human_review`, `plan` where
//! the claim says that the run plans (7.3). The run waits at `ci` for
//! [`Event::ChecksConcluded`], which `sf run` sends from its polls (ORCH-12):
//! every required check satisfied moves it to `ready`, whose writes are the
//! manifest, the mark of ready, `state:in-review` and the review request
//! (7.3); once each has its result the run enters `human_review` and rests
//! there, since `sf run` does not wait for a review (ORCH-12). A check still
//! missing at the end of the wait stops it (ORCH-11); a red check returns it
//! to `implement` (ORCH-10). On a run at rest in `human_review`, a review by
//! an authorised actor that requests changes, and whose id the run does not
//! hold, returns it to `implement` with a human round (ORCH-10, PR-1); the
//! `sf run` that found it then resumes the run. The engine starts no round
//! by itself, restarts no stage and escalates nothing. A failure that the full pipeline answers with a
//! round or a restart of `implement` returns the run to
//! `implement` and leaves it at rest (ORCH-10). One that the full pipeline
//! answers in any other way stops the run in its stage (ORCH-11). The run goes
//! on only at [`Event::Resume`], the start of the next `sf run`, which carries
//! what that `sf run` read of GitHub (ORCH-8, ORCH-9). [`Run::rest`] says why
//! a run is at rest, which `sf run` reports.
//!
//! The status comment (5.4) is the claim's last write. From then on the
//! foreground engine asks for an edit of it, awaited as every write of a
//! stage is, at the start of each stage, before the stage execution starts,
//! at `ci` and at `human_review`, at each return and stop, and as the last
//! write of `done` and of a cancel (GH-4). A return waits for its edit before the stage of the
//! failed gate is left, and an edit that fails undoes the return (ORCH-10).
//! A return from a stage after `publish` first asks for the label of 7.2,
//! `state:in-progress` where the issue carries `state:in-review`, and a
//! failure of that write undoes the return too.
//! A run whose comment does not exist, one that a build of M1a claimed, asks
//! for none.
//!
//! **[`Mode::Daemon`]** is the skeleton of M0, which M2 builds on: the stages
//! of 7.3 through `merge` and `done`, with the round caps of 7.3, the restart
//! of a stage and Poison of 8.6, the escalations of 7.5, the approval of PR-2
//! and the cancel and merge rows of 7.7, each through an event of its own. The
//! writes of `done`, of a cancel, of an escalation and the label of a human
//! round are not awaited: their results are dropped. [`Event::Resume`] is
//! ignored in it: the recovery of 8.4 and the reconcile loop of 7.7 are M2's.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::implementer::Limit;
use crate::usage::UsageBatch;

/// A point in time, in milliseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Timestamp(pub u64);

/// The source of the time that an event carries (ORCH-1, 19.1). The engine
/// never calls it: the caller reads it when it builds the event.
pub trait Clock {
    /// The time now.
    fn now(&self) -> Timestamp;
}

/// A run id: a UUIDv7 (`GLOSSARY.md`), as its 128 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RunId(pub u128);

/// The source of the run id of a claim (ORCH-1, 19.1). The engine never calls
/// it: the caller draws an id when it builds [`Event::Claim`].
pub trait IdGen {
    /// A run id that no run has had.
    fn run_id(&mut self) -> RunId;
}

/// A repository, by its GitHub id (18.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoId(pub u64);

/// An issue of a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IssueKey {
    /// The repository.
    pub repo: RepoId,
    /// The issue number.
    pub number: u64,
}

/// A commit SHA.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Sha(pub String);

/// The id of an effect: its run and the run's sequence number (8.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EffectId {
    /// The run that requested the effect.
    pub run: RunId,
    /// The run's sequence number of the request.
    pub seq: u64,
}

/// The id of an activity, a stage execution (ORCH-3). A restarted activity
/// gets a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ActivityId {
    /// The run of the stage execution.
    pub run: RunId,
    /// The run's sequence number of the start.
    pub seq: u64,
}

/// The id of a submitted pull request review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ReviewId(pub u64);

/// A stage of the internal pipeline (7.3) or of a tier 2 parent (7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// `claim` (8.2).
    Claim,
    /// `plan`, where the run plans (7.3).
    Plan,
    /// The plan gate (7.4). Not entered.
    PlanGate,
    /// `author_tests` (M3). Not entered.
    AuthorTests,
    /// `implement`.
    Implement,
    /// `capture` (9.4).
    Capture,
    /// `integrity` (11.3).
    Integrity,
    /// `verify` (11.2).
    Verify,
    /// `publish`.
    Publish,
    /// `ci` (11.4). In [`Mode::Foreground`] the run waits here for the
    /// conclusion of its checks (ORCH-12).
    Ci,
    /// `review` (11.5). Not entered in [`Mode::Foreground`].
    Review,
    /// `ready`: the manifest, the mark of ready, `state:in-review` and the
    /// review request (7.3, 4.2).
    Ready,
    /// `human_review` (12.2). In [`Mode::Foreground`] the run rests here,
    /// since `sf run` does not wait for a review (ORCH-12).
    HumanReview,
    /// `merge` (12.3). Not entered in [`Mode::Foreground`].
    Merge,
    /// `done`.
    Done,
    /// `decompose` (7.4). Not entered.
    Decompose,
    /// `await_children` (7.4). Not entered.
    AwaitChildren,
}

impl Stage {
    /// The name of the stage, as 7.3 and 7.4 write it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Plan => "plan",
            Self::PlanGate => "plan_gate",
            Self::AuthorTests => "author_tests",
            Self::Implement => "implement",
            Self::Capture => "capture",
            Self::Integrity => "integrity",
            Self::Verify => "verify",
            Self::Publish => "publish",
            Self::Ci => "ci",
            Self::Review => "review",
            Self::Ready => "ready",
            Self::HumanReview => "human_review",
            Self::Merge => "merge",
            Self::Done => "done",
            Self::Decompose => "decompose",
            Self::AwaitChildren => "await_children",
        }
    }

    /// Whether a run at this stage holds a concurrency slot (7.3): from
    /// `claim` through `review`, with `ci` and the `ready` that follows,
    /// and not at the plan gate, in `human_review` or after it, or in
    /// `await_children`. A run in `needs-human` or on hold releases its
    /// slot too, which its stage does not say.
    #[must_use]
    pub const fn holds_slot(self) -> bool {
        !matches!(
            self,
            Self::PlanGate | Self::HumanReview | Self::Merge | Self::Done | Self::AwaitChildren
        )
    }

    /// Whether a stage execution of this stage is an agent session: `plan`,
    /// `author_tests`, `implement` and `review` (7.3). The host runs every
    /// other stage alone, `decompose` among them (7.4). A daily limit holds
    /// back the start of such a stage (BUD-2).
    #[must_use]
    pub const fn runs_session(self) -> bool {
        matches!(
            self,
            Self::Plan | Self::AuthorTests | Self::Implement | Self::Review
        )
    }

    /// Whether a run at this stage, with `rounds`, awaits human review and
    /// so counts toward the review queue of its repository (8.3): from
    /// `ready`, in which its pull request is marked ready, through
    /// `human_review` and `merge`, and at any stage before `done` once a
    /// human round (PR-1) or a base update (12.4) has taken it back through
    /// the pipeline. A run on hold or in `needs-human` keeps its stage, and
    /// so counts as its stage and rounds say. The clean case of a base
    /// update counts no round; the change that builds it records the run
    /// as through `ready` (8.3).
    #[must_use]
    pub const fn awaits_human_review(self, rounds: &Rounds) -> bool {
        match self {
            Self::Ready | Self::HumanReview | Self::Merge => true,
            Self::Done => false,
            _ => rounds.human > 0 || rounds.merge_conflict > 0,
        }
    }
}

/// Where a run is: in the pipeline, or in one of the terminal states of a
/// run (`GLOSSARY.md`). A run in `needs-human` is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Not terminal.
    Active,
    /// Terminal: the pull request was merged.
    Done,
    /// Terminal: the run was cancelled (7.7).
    Cancelled,
}

/// The category of an escalation (7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EscalationCategory {
    /// `clarification`.
    Clarification,
    /// `spec-conflict`.
    SpecConflict,
    /// `plan-approval`.
    PlanApproval,
    /// `budget`.
    Budget,
    /// `verification`.
    Verification,
    /// `review`.
    Review,
    /// `merge-conflict`.
    MergeConflict,
    /// `policy-denial`.
    PolicyDenial,
    /// `spec-changed`.
    SpecChanged,
    /// `infrastructure`.
    Infrastructure,
    /// `human-request`.
    HumanRequest,
}

/// The public state of 7.1, a `state:*` label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicState {
    /// `state:triage`.
    Triage,
    /// `state:ready`.
    Ready,
    /// `state:in-progress`.
    InProgress,
    /// `state:in-review`.
    InReview,
    /// `state:needs-human`.
    NeedsHuman,
}

/// The round counters of a run (7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rounds {
    /// Plan rounds (PLAN-3). Neither mode moves one.
    pub plan: u32,
    /// Verify rounds: capture, integrity and verify.
    pub verify: u32,
    /// CI rounds.
    pub ci: u32,
    /// Review rounds.
    pub review: u32,
    /// Human rounds.
    pub human: u32,
    /// Merge-conflict rounds (12.4). Neither mode moves one.
    pub merge_conflict: u32,
}

/// The round caps of 7.3 *(tunable)*. Exceeding a cap escalates, in
/// [`Mode::Daemon`] alone: through M1 no cap is enforced (ORCH-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundCaps {
    /// Plan rounds.
    pub plan: u32,
    /// Verify rounds.
    pub verify: u32,
    /// CI rounds.
    pub ci: u32,
    /// Review rounds.
    pub review: u32,
    /// Human rounds.
    pub human: u32,
    /// Merge-conflict rounds.
    pub merge_conflict: u32,
}

impl Default for RoundCaps {
    /// The caps of 7.3: plan 2, verify 3, CI 2, review 2, human 3,
    /// merge-conflict 2.
    fn default() -> Self {
        Self {
            plan: 2,
            verify: 3,
            ci: 2,
            review: 2,
            human: 3,
            merge_conflict: 2,
        }
    }
}

/// A gate whose failure returns the run to `implement` (7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Capture, integrity or verify.
    Verify,
    /// A red required check.
    Ci,
    /// The reviewer's blocking findings.
    Review,
    /// A human review that requests changes.
    Human,
}

impl Gate {
    fn counter(self, rounds: &mut Rounds) -> &mut u32 {
        match self {
            Self::Verify => &mut rounds.verify,
            Self::Ci => &mut rounds.ci,
            Self::Review => &mut rounds.review,
            Self::Human => &mut rounds.human,
        }
    }

    fn cap(self, caps: &RoundCaps) -> u32 {
        match self {
            Self::Verify => caps.verify,
            Self::Ci => caps.ci,
            Self::Review => caps.review,
            Self::Human => caps.human,
        }
    }

    fn category(self) -> EscalationCategory {
        match self {
            Self::Verify | Self::Ci => EscalationCategory::Verification,
            Self::Review | Self::Human => EscalationCategory::Review,
        }
    }
}

/// The merge strategy of a repository (12.3). `native_queue` is not
/// scheduled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeStrategy {
    /// The human merges; the factory finishes the run when it sees the merge.
    Human,
    /// The factory's merge coordinator merges.
    FactorySerial,
}

/// Which engine drives the runs (22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One foreground run, `sf run`, through M1 (8.8, ORCH-6 to ORCH-12).
    Foreground,
    /// The daemon of M2, as far as M0's skeleton built it.
    Daemon,
}

/// What the engine is given besides events: values of the policy, and the
/// mode it runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineConfig {
    /// The round caps.
    pub caps: RoundCaps,
    /// The merge strategy.
    pub merge_strategy: MergeStrategy,
    /// The engine that drives the runs.
    pub mode: Mode,
}

/// The kind of a GitHub account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorKind {
    /// An account of type User.
    User,
    /// An App or a bot.
    Bot,
}

/// The account behind a review, with the answer of the permission check that
/// the caller made through the GitHub API (SEC-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// The login.
    pub login: String,
    /// The kind of the account.
    pub kind: ActorKind,
    /// Whether the account's permission was write, maintain or admin.
    pub write_permission: bool,
}

impl Actor {
    /// Whether the account is an authorised actor (`GLOSSARY.md`).
    #[must_use]
    pub fn is_authorised(&self) -> bool {
        self.kind == ActorKind::User && self.write_permission
    }
}

/// The verdict of a submitted review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    /// Approved.
    Approved,
    /// Changes requested.
    ChangesRequested,
    /// Commented.
    Commented,
}

/// An approval that counts under PR-2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    /// The review.
    pub review: ReviewId,
    /// The approver's login.
    pub by: String,
    /// The head SHA the review was submitted on.
    pub commit: Sha,
}

/// The conclusion of the required checks on a head (VAL-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiConclusion {
    /// Every required check satisfied.
    Green,
    /// A required check is red.
    Red,
    /// A required check is still missing at the end of the wait, which is
    /// no CI round (VAL-8).
    Missing,
}

/// How an external write ended. A Transient failure is no result of a
/// write: the write stays pending, and the run's backoff is armed by
/// [`Event::TransientFailed`] (8.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// The write took effect, or its key found it done (8.5).
    Succeeded,
    /// A Deterministic failure (8.6).
    Failed,
    /// The create of the ref found a ref that this run did not make (8.2,
    /// step 3). Of any other write it is read as [`Self::Failed`].
    ForeignRef,
    /// The push found a foreign commit on the work branch (8.5). Of any
    /// other write it is read as [`Self::Failed`].
    ForeignCommit,
    /// The literal-token scan found the value in a text of the write, which
    /// was not made (SEC-13).
    Hit,
}

impl WriteOutcome {
    /// The name of the outcome, as the journal records it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::ForeignRef => "foreign_ref",
            Self::ForeignCommit => "foreign_commit",
            Self::Hit => "hit",
        }
    }
}

/// How a stage execution ended (ORCH-4). What each means depends on the
/// stage; an outcome that the stage cannot have leaves the state as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityOutcome {
    /// `plan` returned a plan, `implement` a result, `integrity` passed,
    /// `verify` passed, or `review` returned no blocking finding.
    Succeeded,
    /// `capture` built the candidate with this SHA.
    Captured(Sha),
    /// `capture` made the tree that the workspace was last created or
    /// captured from: the session changed nothing (ORCH-6).
    Unchanged,
    /// `integrity` flagged the candidate, which goes on (VAL-3).
    Flagged,
    /// `capture` rejected a path or the subject, `integrity` failed,
    /// `verify` failed, or `review` returned a blocking finding.
    GateFailed,
    /// The literal-token scan found the value in the candidate (SEC-13).
    Hit,
    /// `integrity` failed for a workflow change in a `type:ci` issue
    /// (11.3).
    WorkflowChange,
    /// An agent stopped with status `needs_human` (7.5).
    NeedsHuman,
    /// An agent failure (8.6): status `failed`, no result or a result that
    /// the schema rejects; or a capture, integrity or verify that could not
    /// run.
    Failed,
    /// An agent session passed its idle or tool-call deadline (8.2).
    Stalled,
    /// A loop was detected in an agent session (8.7).
    Looped,
    /// An agent session reached a session limit, used usage credits or met
    /// the plan's limit (BUD-7 to BUD-9).
    LimitReached,
    /// A setup command of the activity failed (WS-4).
    SetupFailed,
    /// SIGINT or SIGTERM reached `sf` while the activity ran: it was
    /// stopped by the stop sequence and recorded as ended (19.3, ORCH-8). A
    /// session so stopped returned no result.
    Interrupted,
}

/// Why a run is cancelled (7.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelCause {
    /// The issue was closed and the pull request is not merged.
    IssueClosed,
    /// A human applied `state:triage`.
    TriageApplied,
}

impl CancelCause {
    /// The name of the cause, as the journal records it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::IssueClosed => "issue_closed",
            Self::TriageApplied => "triage_applied",
        }
    }
}

/// A row of 7.7 that a read of GitHub found true, in the order of that
/// table, which is the order in which they are evaluated (ORCH-9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Observation {
    /// The run's pull request is merged.
    Merged,
    /// The issue is closed and the pull request is not merged.
    IssueClosed,
    /// `state:triage` was applied by a human.
    TriageApplied,
    /// `state:needs-human` was applied by a human.
    NeedsHumanApplied,
    /// `state:ready` was applied while the run is `in-progress` or
    /// `in-review`.
    ReadyApplied,
    /// `factory:hold` is applied.
    HoldApplied,
    /// `factory:restart` is applied.
    RestartApplied,
    /// `tier:*`, `risk:*` or `type:*` changed after the claim.
    LabelsChanged,
    /// The title or the body changed since the claim. Before the `ready`
    /// stage it stops the run; from `ready` on it is noted in the status
    /// comment (ORCH-9).
    TitleOrBodyChanged,
    /// The pull request was closed by a human without merging.
    PullRequestClosed,
    /// The branch head differs from every SHA that the factory pushed.
    ForeignCommit,
}

/// An event that the engine steps on (ORCH-1, ORCH-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Claim an issue whose approval the caller checked (INV-4, 8.2). The run
    /// id comes from [`IdGen`] and the time from [`Clock`].
    Claim {
        /// The new run's id.
        run: RunId,
        /// The issue.
        issue: IssueKey,
        /// The default-branch head, both `base_sha` and `policy_sha`.
        base_sha: Sha,
        /// The time of the claim.
        at: Timestamp,
        /// Whether the run plans: `plan` runs for the issue (7.3, CFG-1),
        /// which the caller decided from its tier and its policy.
        plans: bool,
    },
    /// The result of an external write, with its effect id (ORCH-3).
    WriteCompleted {
        /// The effect.
        effect: EffectId,
        /// How it ended.
        outcome: WriteOutcome,
    },
    /// A stage execution started. It is recorded and changes no state.
    ActivityStarted {
        /// The activity.
        activity: ActivityId,
    },
    /// What an agent session used since its last batch (ORCH-4). This event
    /// and the three after it are recorded and change no state: the end of
    /// the session moves the run.
    UsageBatch {
        /// The activity.
        activity: ActivityId,
        /// What it used.
        batch: UsageBatch,
    },
    /// An agent session reached a limit (BUD-7 to BUD-9).
    LimitReached {
        /// The activity.
        activity: ActivityId,
        /// The limit.
        limit: Limit,
    },
    /// A loop was detected in an agent session (8.7).
    LoopDetected {
        /// The activity.
        activity: ActivityId,
    },
    /// An agent session passed its idle or its tool-call deadline (8.2).
    Stalled {
        /// The activity.
        activity: ActivityId,
    },
    /// A stage execution ended.
    ActivityEnded {
        /// The activity.
        activity: ActivityId,
        /// How it ended.
        outcome: ActivityOutcome,
        /// The digest of the chain of `events.jsonl` (AG-6), of an agent
        /// session.
        chain_digest: Option<String>,
    },
    /// A stage execution was killed after a restart and marked abandoned
    /// (ORCH-3), or reaped at the start of `sf run` (ORCH-8). A capture that
    /// ran into its timeout is one too (9.4).
    ActivityAbandoned {
        /// The activity.
        activity: ActivityId,
    },
    /// `sf run` starts on a run that exists: after it reaped what was live,
    /// with what it read of GitHub (ORCH-8, ORCH-9). The run goes on at the
    /// start of its recorded stage, unless a row ends it or stops it.
    /// Ignored in [`Mode::Daemon`].
    Resume {
        /// The run.
        run: RunId,
        /// The rows of 7.7 that the read found true, in any order.
        observed: Vec<Observation>,
    },
    /// The required checks on a head concluded.
    ChecksConcluded {
        /// The run.
        run: RunId,
        /// The head SHA the checks ran on.
        head: Sha,
        /// The conclusion.
        conclusion: CiConclusion,
        /// Whether the stage `review` runs for the run (VAL-13): satisfied
        /// checks lead to it, and where it is skipped to `ready`.
        review: bool,
    },
    /// A review was submitted on the run's pull request (PR-1).
    ReviewSubmitted {
        /// The run.
        run: RunId,
        /// The review.
        review: ReviewId,
        /// Who submitted it.
        reviewer: Actor,
        /// The head SHA it was submitted on.
        commit: Sha,
        /// The verdict.
        verdict: ReviewVerdict,
    },
    /// The run's pull request was merged (7.7).
    PullRequestMerged {
        /// The run.
        run: RunId,
    },
    /// A cancel row of 7.7 was observed.
    CancelObserved {
        /// The run.
        run: RunId,
        /// The row.
        cause: CancelCause,
    },
    /// The test-merge of 12.3 conflicts, or its tree fails a test of WS-12
    /// or WS-13, which counts as a conflict. In [`Mode::Foreground`] it stops
    /// a run that rests at `human_review` (ORCH-11, ORCH-12); the base update
    /// of 12.4 that answers it in [`Mode::Daemon`] is M2's, and there it is
    /// ignored.
    MergeConflicted {
        /// The run.
        run: RunId,
    },
    /// A call of the run met a Transient failure, or a rate limit, after
    /// the gateway's own attempts (GH-14, 8.6). The run keeps its stage, and
    /// no round and no failure is counted: its backoff is armed, a deadline
    /// on its row (ORCH-3), from `at` by [`backoff_ms`], and to `not_before`
    /// at least, where the rate limit named when it ends.
    TransientFailed {
        /// The run.
        run: RunId,
        /// The time of the failure.
        at: Timestamp,
        /// The jitter that the caller drew (ORCH-1).
        jitter: Jitter,
        /// When the rate limit that the call met ends, where it met one.
        not_before: Option<Timestamp>,
        /// How often the same call failed so before, where the caller kept
        /// it: the retry state of the row of a write in the outbox (18.1),
        /// which a step that the write's stage commits does not end.
        failed_before: u32,
    },
    /// The time is `at`, and a deadline of the run may have passed (ORCH-3).
    /// A backoff whose time passed fires: the run goes on at the same step,
    /// and a further failure waits longer.
    TimerFired {
        /// The run.
        run: RunId,
        /// The time now.
        at: Timestamp,
    },
    /// The review that would start a round holds a value of the
    /// literal-token scan in its body or in a line comment (SEC-13). In
    /// [`Mode::Foreground`] it stops a run that rests at `human_review`
    /// (ORCH-11) and starts no round; it is no hit of a candidate, so the
    /// run is not stopped for good. [`Mode::Daemon`] ignores it.
    ReviewWithheld {
        /// The run.
        run: RunId,
    },
}

/// An external write (ORCH-3). The executor finds the repository, the issue,
/// the branch and the pull request on the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Write {
    /// Create `refs/heads/factory/issue-<n>` at `base_sha` (8.2).
    CreateBranch {
        /// The commit of the ref.
        base_sha: Sha,
    },
    /// Set this `state:*` label and remove the others.
    SetState(PublicState),
    /// Remove `state:ready`, which was applied while the run is active, and
    /// ignore it (7.7).
    RemoveReady,
    /// Remove the `state:*` label that the run had set, and leave every
    /// other label (ORCH-9, on a cancel).
    RemoveState,
    /// Create the status comment (5.4).
    CreateStatusComment,
    /// Update the status comment; the final one when the run ends.
    UpdateStatusComment,
    /// Post the comment of an escalation (7.5).
    PostEscalation(EscalationCategory),
    /// Push the candidate to the work branch.
    Push {
        /// The candidate.
        candidate: Sha,
    },
    /// Report a factory check on `head`, the head that the stage pushed
    /// (5.5, GH-9).
    ReportCheck {
        /// The check.
        check: FactoryCheck,
        /// The head SHA it is reported on.
        head: Sha,
    },
    /// File the follow-ups of the implementer's result for the candidate,
    /// as issues in `state:triage`, up to the cap of a run (WI-5, WI-6, 8.5).
    FileFollowUps,
    /// Create the draft pull request, or update it.
    UpsertPullRequest,
    /// Mark the pull request ready for review (VAL-14).
    MarkReady,
    /// Request a review of the pull request from the approver (4.2).
    RequestReview,
    /// Merge the pull request at this head (12.3).
    Merge {
        /// The head SHA the approval was given on.
        head: Sha,
    },
    /// Close the pull request.
    ClosePullRequest,
    /// Close the issue as completed where it is still open: the first write
    /// of `done` (12.3, step 4).
    CloseIssue,
    /// Delete the work branch where it is still there: a write of `done`
    /// (12.3, step 4, 18.2).
    DeleteBranch,
    /// Where the issue carries `state:in-review`, set `state:in-progress`
    /// in its place, and otherwise change no label: the label of a return
    /// to `implement` after a publish (7.2, ORCH-10).
    LeaveReview,
}

impl Write {
    /// The name of the write, as the journal records it.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::CreateBranch { .. } => "create_branch",
            Self::SetState(_) => "set_state",
            Self::RemoveReady => "remove_ready",
            Self::RemoveState => "remove_state",
            Self::CreateStatusComment => "create_status_comment",
            Self::UpdateStatusComment => "update_status_comment",
            Self::PostEscalation(_) => "post_escalation",
            Self::Push { .. } => "push",
            Self::ReportCheck { .. } => "report_check",
            Self::FileFollowUps => "file_follow_ups",
            Self::UpsertPullRequest => "upsert_pull_request",
            Self::MarkReady => "mark_ready",
            Self::RequestReview => "request_review",
            Self::Merge { .. } => "merge",
            Self::ClosePullRequest => "close_pull_request",
            Self::CloseIssue => "close_issue",
            Self::DeleteBranch => "delete_branch",
            Self::LeaveReview => "leave_review",
        }
    }
}

/// One of the three check runs that the factory reports on every head that
/// it publishes (5.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactoryCheck {
    /// `factory/integrity` (11.3).
    Integrity,
    /// `factory/verify` (11.2).
    Verify,
    /// `factory/review` (11.5).
    Review,
}

impl FactoryCheck {
    /// The three, in the order in which `publish` reports them.
    pub const ALL: [Self; 3] = [Self::Integrity, Self::Verify, Self::Review];

    /// The name of the check run on GitHub (5.5).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Integrity => "factory/integrity",
            Self::Verify => "factory/verify",
            Self::Review => "factory/review",
        }
    }
}

/// An effect that [`step`] returns (ORCH-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// An external write.
    Write {
        /// Its id; the result event carries it.
        id: EffectId,
        /// The write.
        write: Write,
    },
    /// Start a stage execution of the stage.
    StartActivity {
        /// Its id; the activity events carry it.
        id: ActivityId,
        /// The stage.
        stage: Stage,
    },
    /// Interrupt a live stage execution through the stop sequence (AG-12).
    InterruptActivity {
        /// The activity.
        id: ActivityId,
    },
}

/// What returned a run to `implement`: a row of the table of ORCH-10 that
/// is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Return {
    /// Capture rejected a path or the subject (9.4). The verify counter
    /// moves.
    CaptureRejected,
    /// Capture made the tree that the workspace was last created or
    /// captured from. No counter moves.
    Unchanged,
    /// Integrity `fail` (11.3). The verify counter moves.
    IntegrityFailed,
    /// Verify failed (11.2). The verify counter moves.
    VerifyFailed,
    /// An agent failure (8.6). No counter moves.
    AgentFailed,
    /// A stall (8.2). No counter moves.
    Stalled,
    /// A loop in the session (8.7). No counter moves.
    Looped,
    /// A session limit, usage credits in use, or the plan's limit (BUD-7 to
    /// BUD-9). No counter moves.
    LimitReached,
    /// A required check is red (VAL-8, VAL-9). The CI counter moves.
    ChecksRed,
    /// A review by an authorised actor requests changes (PR-1). The human
    /// counter moves.
    ChangesRequested,
    /// The reviewer's result failed the gate of VAL-11. The review counter
    /// moves.
    ReviewFailed,
}

impl Return {
    /// The gate whose counter the return moves, if any.
    #[must_use]
    pub const fn gate(self) -> Option<Gate> {
        match self {
            Self::CaptureRejected | Self::IntegrityFailed | Self::VerifyFailed => {
                Some(Gate::Verify)
            }
            Self::ChecksRed => Some(Gate::Ci),
            Self::ChangesRequested => Some(Gate::Human),
            Self::ReviewFailed => Some(Gate::Review),
            Self::Unchanged
            | Self::AgentFailed
            | Self::Stalled
            | Self::Looped
            | Self::LimitReached => None,
        }
    }
}

/// The feedback that a return to `implement` wrote into `handoff/feedback/`
/// (ORCH-10, step 1). The file is named by the stage execution whose outcome
/// it describes, which the `runs` row so names (step 3), and the handoff
/// block of the next session takes it (10.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feedback {
    /// The stage execution whose outcome the feedback describes.
    pub activity: ActivityId,
    /// What returned the run.
    pub cause: Return,
}

/// What stopped a run in its stage: a case of the table of ORCH-11 that M1a
/// has, or a hit (SEC-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    /// A write failed with a Deterministic failure (8.6).
    WriteFailed,
    /// A setup command failed (WS-4).
    SetupFailed,
    /// A capture, integrity or verify could not run (8.6).
    CouldNotRun,
    /// A stage execution was abandoned: a capture ran into its timeout, or
    /// `sf run` reaped what a killed one left (ORCH-8).
    Abandoned,
    /// SIGINT or SIGTERM ended the stage execution, and the next start
    /// starts the stage over (ORCH-8).
    Interrupted,
    /// A result with the status `needs_human` (7.5).
    NeedsHuman,
    /// A human applied `state:needs-human`.
    NeedsHumanApplied,
    /// `factory:hold` is applied.
    Hold,
    /// `factory:restart` is applied.
    Restart,
    /// The title, the body, or a `tier:*`, `risk:*` or `type:*` label changed
    /// since the claim.
    SpecChanged,
    /// The pull request was closed by a human without merging.
    PullRequestClosed,
    /// A foreign commit is on the work branch.
    ForeignCommit,
    /// An integrity `fail` for a workflow change in a `type:ci` issue.
    WorkflowChange,
    /// A hit of the literal-token scan (SEC-13).
    Hit,
    /// A required check is still missing at the end of the `ci` wait
    /// (VAL-8, ORCH-12).
    ChecksMissing,
    /// The create of the ref met a ref that this run did not make. The run
    /// is closed as `cancelled` (ORCH-11).
    ForeignRef,
    /// The test-merge of 12.3 conflicts, or its tree fails a test of WS-12
    /// or WS-13 (ORCH-11).
    MergeConflict,
    /// The review that would start a round holds a value of the
    /// literal-token scan (SEC-13, ORCH-11).
    ReviewHit,
    /// The reviewer's session ended with no result that the gate reads: an
    /// agent failure, a stall, a loop or a limit (8.6). The full pipeline
    /// restarts the stage or escalates, and a restart of a stage other than
    /// `implement` is the operator's (ORCH-11).
    Reviewer(Return),
    /// The planner's session ended with no plan: an agent failure, a stall,
    /// a loop or a limit (8.6). The full pipeline restarts the stage or
    /// escalates, and a restart of a stage other than `implement` is the
    /// operator's (ORCH-11).
    Planner(Return),
}

/// Why a run of [`Mode::Foreground`] is at rest, which `sf run` reports
/// before it exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rest {
    /// The claim is complete, and the run waits at `plan` or at
    /// `implement` for the [`Event::Resume`] of `sf run` (7.3).
    Claimed,
    /// The run returned to `implement` (ORCH-10).
    Returned,
    /// The run stopped in its stage (ORCH-11).
    Stopped(Stop),
    /// The pull request is ready for review, and the run rests at
    /// `human_review`, for which `sf run` does not wait (ORCH-12).
    InReview,
}

/// What a return to `implement` left, in [`Mode::Foreground`], until its
/// write of the status comment has its result: the stage of the failed gate
/// is left only then (ORCH-10, step 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Returned {
    /// The stage that the run returned from.
    pub stage: Stage,
    /// The round counters before the return.
    pub rounds: Rounds,
    /// The candidate before the return.
    pub candidate: Option<Sha>,
    /// The feedback before the return.
    pub feedback: Option<Feedback>,
    /// The reviews that had started a round before the return.
    pub reviews: BTreeSet<ReviewId>,
}

/// The first wait of the backoff of a run, in milliseconds *(tunable)*.
/// The gateway sent the call six times first, after waits of 1 s doubled
/// (GH-14), so the series goes on from there.
pub const BACKOFF_FIRST_MS: u64 = 32_000;

/// The longest wait of the backoff of a run, in milliseconds: 5 minutes
/// (8.6).
pub const BACKOFF_CAP_MS: u64 = 300_000;

/// The jitter of a backoff, in millionths of the half of the wait that it
/// spreads: a number in `[0, 1_000_000)` that the caller draws (ORCH-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Jitter(pub u32);

impl Jitter {
    /// The jitter of `fraction`, a number in `[0, 1)`, as a timer draws it.
    #[must_use]
    pub fn of(fraction: f64) -> Self {
        // The product lies in [0, 1_000_000), which a u32 holds.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the product is clamped to [0, 999_999]"
        )]
        let millionths = (fraction.clamp(0.0, 1.0) * 1_000_000.0).min(999_999.0) as u32;
        Self(millionths)
    }
}

/// The backoff of a run after a Transient failure of one of its calls
/// (8.6): a deadline on its `runs` row (ORCH-3), before which no call of
/// the run is made again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backoff {
    /// How many calls of the run failed so in a row.
    pub failures: u32,
    /// The time before which the run is not driven again, until
    /// [`Event::TimerFired`] finds it passed.
    pub until: Option<Timestamp>,
}

/// The wait of the backoff after the `failures`th Transient failure of a
/// run in a row, from 1, with `jitter`: [`BACKOFF_FIRST_MS`] doubled after
/// each further failure and capped at [`BACKOFF_CAP_MS`], of which the first
/// half is waited for whole and the second as far as the jitter says, as
/// the gateway's own backoff is (GH-14).
#[must_use]
pub fn backoff_ms(failures: u32, jitter: Jitter) -> u64 {
    let factor = 1_u64
        .checked_shl(failures.saturating_sub(1))
        .unwrap_or(u64::MAX);
    let wait = BACKOFF_FIRST_MS.saturating_mul(factor).min(BACKOFF_CAP_MS);
    let half = wait / 2;
    let spread = u64::from(jitter.0.min(999_999));
    half + half * spread / 1_000_000
}

/// The state of one run: what its `runs` row holds (ORCH-2, ORCH-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The run id.
    pub id: RunId,
    /// The issue.
    pub issue: IssueKey,
    /// When it was claimed.
    pub claimed_at: Timestamp,
    /// `base_sha` and `policy_sha` (8.2).
    pub base_sha: Sha,
    /// Whether the run plans: the claim leads to `plan` and not to
    /// `implement` (7.3).
    pub plans: bool,
    /// The attempt (7.6).
    pub attempt: u32,
    /// The recorded stage.
    pub stage: Stage,
    /// Active or terminal.
    pub status: RunStatus,
    /// The category, while the run is in `needs-human`.
    pub escalation: Option<EscalationCategory>,
    /// Why the run is at rest, in [`Mode::Foreground`].
    pub rest: Option<Rest>,
    /// The round counters.
    pub rounds: Rounds,
    /// Restarts of the current stage after an agent failure (8.6).
    pub restarts: u32,
    /// Abandoned activities of the current stage, toward Poison (8.6).
    pub abandoned: u32,
    /// The live stage execution (INV-6).
    pub activity: Option<ActivityId>,
    /// The stage execution that starts once the write of the status comment
    /// that shows its stage has its result (GH-4). Its id is taken before
    /// the write's, so that the stage executions of a run are numbered one
    /// after another.
    pub starting: Option<ActivityId>,
    /// The write of the current stage that has been asked for and has no
    /// result yet.
    pub awaiting: Option<EffectId>,
    /// The write that [`Self::awaiting`] names, which its result is read
    /// against.
    pub awaited: Option<Write>,
    /// The writes of the current stage still to be asked for, in order.
    pub queued: VecDeque<Write>,
    /// Whether a cancel is under way, whose writes have not all had their
    /// results (ORCH-7).
    pub cancelling: bool,
    /// The candidate of the current round (ORCH-6).
    pub candidate: Option<Sha>,
    /// The feedback of the last return to `implement` (ORCH-10).
    pub feedback: Option<Feedback>,
    /// Whether the literal-token scan found the value in a candidate or in
    /// a text for GitHub (SEC-13). Such a run starts no stage again.
    pub hit: bool,
    /// Whether the integrity check flagged the candidate of the current
    /// round, which the pull request then shows (VAL-3).
    pub flagged: bool,
    /// The head that the factory last pushed.
    pub head: Option<Sha>,
    /// Every SHA that the factory pushed.
    pub pushed: BTreeSet<Sha>,
    /// Whether the pull request exists.
    pub pull_request: bool,
    /// Whether the status comment exists (5.4): its create has its result,
    /// or the run's row holds its id.
    pub status_comment: bool,
    /// What a return to `implement` that waits for the result of its write
    /// of the status comment changed, which a failure of that write undoes
    /// (ORCH-10).
    pub returned_from: Option<Box<Returned>>,
    /// The approval that counts under PR-2, on `head`.
    pub approval: Option<Approval>,
    /// Whether the reviewer's result passed the gate on `head` (VAL-11), so
    /// that `ready` completes the check `factory/review` that `publish` left
    /// queued (5.5). A push ends it.
    pub reviewed: bool,
    /// The reviews that were applied; one starts at most one round.
    pub reviews: BTreeSet<ReviewId>,
    /// Whether the title or the body changed after the pull request was
    /// ready, which the status comment notes (ORCH-9). It is set by the read
    /// of the start of `sf run`, which sets it again on every start.
    pub edited: bool,
    /// The next sequence number of the run.
    pub next_seq: u64,
    /// The backoff after a Transient failure of a call of the run (8.6),
    /// which a step that moves the run to another stage ends.
    pub backoff: Option<Backoff>,
}

impl Run {
    /// Whether the run is in a terminal state.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        self.status != RunStatus::Active
    }
}

/// All run state, which one engine task owns (ORCH-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The values of the policy.
    pub config: EngineConfig,
    /// Every run, by its id.
    pub runs: BTreeMap<RunId, Run>,
}

impl State {
    /// A state with no run.
    #[must_use]
    pub fn new(config: EngineConfig) -> Self {
        Self {
            config,
            runs: BTreeMap::new(),
        }
    }

    /// The non-terminal run of an issue, if there is one (INV-6).
    #[must_use]
    pub fn active_run(&self, issue: IssueKey) -> Option<&Run> {
        self.runs
            .values()
            .find(|run| run.issue == issue && !run.is_terminal())
    }
}

/// Steps the engine on one event (ORCH-1).
#[must_use]
pub fn step(mut state: State, event: Event) -> (State, Vec<Effect>) {
    let mut effects = Vec::new();
    let config = state.config;
    let run_of = |event: &Event| match event {
        Event::Claim { .. } => None,
        Event::WriteCompleted { effect, .. } => Some(effect.run),
        Event::ActivityStarted { activity }
        | Event::UsageBatch { activity, .. }
        | Event::LimitReached { activity, .. }
        | Event::LoopDetected { activity }
        | Event::Stalled { activity }
        | Event::ActivityEnded { activity, .. }
        | Event::ActivityAbandoned { activity } => Some(activity.run),
        Event::Resume { run, .. }
        | Event::ChecksConcluded { run, .. }
        | Event::ReviewSubmitted { run, .. }
        | Event::PullRequestMerged { run }
        | Event::CancelObserved { run, .. }
        | Event::MergeConflicted { run }
        | Event::ReviewWithheld { run }
        | Event::TransientFailed { run, .. }
        | Event::TimerFired { run, .. } => Some(*run),
    };
    if let Event::Claim {
        run,
        issue,
        base_sha,
        at,
        plans,
    } = event
    {
        if !state.runs.contains_key(&run) && state.active_run(issue).is_none() {
            let run = claim(run, issue, (base_sha, plans), at, config, &mut effects);
            state.runs.insert(run.id, run);
        }
        return (state, effects);
    }
    let Some(run) = run_of(&event).and_then(|run| state.runs.get_mut(&run)) else {
        return (state, effects);
    };
    let stage = run.stage;
    let mut step = Step {
        run,
        config,
        effects: &mut effects,
    };
    match event {
        Event::Claim { .. }
        | Event::ActivityStarted { .. }
        | Event::UsageBatch { .. }
        | Event::LimitReached { .. }
        | Event::LoopDetected { .. }
        | Event::Stalled { .. } => {}
        Event::WriteCompleted { effect, outcome } => step.write_completed(effect, outcome),
        Event::ActivityEnded {
            activity, outcome, ..
        } => step.activity_ended(activity, outcome),
        Event::ActivityAbandoned { activity } => step.activity_abandoned(activity),
        Event::Resume { observed, .. } => step.resume(observed),
        Event::ChecksConcluded {
            head,
            conclusion,
            review,
            ..
        } => step.checks_concluded(&head, conclusion, review),
        Event::ReviewSubmitted {
            review,
            reviewer,
            commit,
            verdict,
            ..
        } => step.review_submitted(review, &reviewer, commit, verdict),
        Event::PullRequestMerged { .. } => step.pull_request_merged(),
        Event::CancelObserved { .. } => step.cancel(),
        Event::MergeConflicted { .. } => step.stop_in_review(Stop::MergeConflict),
        Event::ReviewWithheld { .. } => step.stop_in_review(Stop::ReviewHit),
        Event::TransientFailed {
            at,
            jitter,
            not_before,
            failed_before,
            ..
        } => step.transient_failed(at, jitter, not_before, failed_before),
        Event::TimerFired { at, .. } => step.timer_fired(at),
    }
    // 8.6: the backoff is of the step that failed, and a run that moved on
    // made it.
    if step.run.stage != stage {
        step.run.backoff = None;
    }
    (state, effects)
}

/// The run of a claim, with the writes of `claim` (8.2) queued: the ref, the
/// label and the status comment (ORCH-7).
fn claim(
    id: RunId,
    issue: IssueKey,
    (base_sha, plans): (Sha, bool),
    at: Timestamp,
    config: EngineConfig,
    effects: &mut Vec<Effect>,
) -> Run {
    let mut run = Run {
        id,
        issue,
        claimed_at: at,
        base_sha,
        plans,
        attempt: 1,
        stage: Stage::Claim,
        status: RunStatus::Active,
        escalation: None,
        rest: None,
        rounds: Rounds::default(),
        restarts: 0,
        abandoned: 0,
        activity: None,
        starting: None,
        awaiting: None,
        awaited: None,
        queued: VecDeque::new(),
        cancelling: false,
        candidate: None,
        feedback: None,
        hit: false,
        flagged: false,
        head: None,
        pushed: BTreeSet::new(),
        pull_request: false,
        status_comment: false,
        returned_from: None,
        approval: None,
        reviewed: false,
        reviews: BTreeSet::new(),
        edited: false,
        next_seq: 0,
        backoff: None,
    };
    Step {
        run: &mut run,
        config,
        effects,
    }
    .enter(Stage::Claim);
    run
}

/// One step of one run.
struct Step<'a> {
    run: &'a mut Run,
    config: EngineConfig,
    effects: &'a mut Vec<Effect>,
}

impl Step<'_> {
    /// Whether the engine is the foreground run of 8.8.
    fn foreground(&self) -> bool {
        self.config.mode == Mode::Foreground
    }

    /// Whether the run takes the events of its pipeline: it is active and
    /// not in `needs-human` (7.5).
    fn in_pipeline(&self) -> bool {
        !self.run.is_terminal() && self.run.escalation.is_none()
    }

    fn next_seq(&mut self) -> u64 {
        let seq = self.run.next_seq;
        self.run.next_seq += 1;
        seq
    }

    /// Requests a write whose result nothing waits for.
    fn write(&mut self, write: Write) -> EffectId {
        let id = EffectId {
            run: self.run.id,
            seq: self.next_seq(),
        };
        self.effects.push(Effect::Write { id, write });
        id
    }

    /// Queues a write that the stage waits for; it is asked for once every
    /// write queued before it has its result.
    fn await_write(&mut self, write: Write) {
        self.run.queued.push_back(write);
        self.next_write();
    }

    /// Asks for the next queued write, where none is awaited.
    fn next_write(&mut self) {
        if self.run.awaiting.is_none()
            && let Some(write) = self.run.queued.pop_front()
        {
            self.run.awaiting = Some(self.write(write.clone()));
            self.run.awaited = Some(write);
        }
    }

    /// Drops every write of the stage that has no result.
    fn clear_writes(&mut self) {
        self.run.awaiting = None;
        self.run.awaited = None;
        self.run.queued.clear();
        self.run.returned_from = None;
        self.run.starting = None;
    }

    fn start_activity(&mut self) {
        let id = match self.run.starting.take() {
            Some(id) => id,
            None => ActivityId {
                run: self.run.id,
                seq: self.next_seq(),
            },
        };
        self.run.activity = Some(id);
        self.effects.push(Effect::StartActivity {
            id,
            stage: self.run.stage,
        });
    }

    fn interrupt_activity(&mut self) {
        if let Some(id) = self.run.activity.take() {
            self.effects.push(Effect::InterruptActivity { id });
        }
    }

    /// Enters a stage at its start.
    fn enter(&mut self, stage: Stage) {
        self.run.stage = stage;
        self.run.restarts = 0;
        self.run.abandoned = 0;
        match stage {
            Stage::Claim => {
                let base_sha = self.run.base_sha.clone();
                self.await_write(Write::CreateBranch { base_sha });
                self.await_write(Write::SetState(PublicState::InProgress));
                self.await_write(Write::CreateStatusComment);
            }
            // In the foreground the stage execution starts once the status
            // comment shows the stage (GH-4).
            Stage::Plan
            | Stage::Implement
            | Stage::Capture
            | Stage::Integrity
            | Stage::Verify
            | Stage::Review => {
                if self.foreground() && self.run.status_comment {
                    let id = ActivityId {
                        run: self.run.id,
                        seq: self.next_seq(),
                    };
                    self.run.starting = Some(id);
                    self.status_update();
                } else {
                    self.start_activity();
                }
            }
            Stage::Publish => {
                self.status_update();
                let candidate = self.run.candidate.clone();
                if let Some(candidate) = &candidate {
                    self.await_write(Write::Push {
                        candidate: candidate.clone(),
                    });
                }
                // WI-5: the follow-ups before the pull request, whose body
                // names them (11.6).
                self.await_write(Write::FileFollowUps);
                self.await_write(Write::UpsertPullRequest);
                // 9.4, 5.5, GH-9: then each check on the head just pushed,
                // whose tree is the one that the gates ran on.
                if let Some(candidate) = candidate {
                    for check in FactoryCheck::ALL {
                        self.await_write(Write::ReportCheck {
                            check,
                            head: candidate.clone(),
                        });
                    }
                }
            }
            // In the foreground the run waits for its checks (ORCH-12).
            Stage::Ci => {
                self.status_update();
            }
            // 7.3: the status comment shows the stage (GH-4), then the
            // manifest of the head, the mark of ready, the label and the
            // review request, each awaited (ORCH-7).
            Stage::Ready => {
                self.status_update();
                // 5.5: the verdict on the head completes the check that
                // `publish` left queued, before the pull request is ready
                // (VAL-14).
                if self.run.reviewed
                    && let Some(head) = self.run.head.clone()
                {
                    self.await_write(Write::ReportCheck {
                        check: FactoryCheck::Review,
                        head,
                    });
                }
                self.await_write(Write::UpsertPullRequest);
                self.await_write(Write::MarkReady);
                self.await_write(Write::SetState(PublicState::InReview));
                self.await_write(Write::RequestReview);
            }
            // ORCH-12: `sf run` waits for no review.
            Stage::HumanReview if self.foreground() => {
                self.run.rest = Some(Rest::InReview);
                self.status_update();
            }
            Stage::Merge => {
                if let Some(head) = self.run.head.clone() {
                    self.await_write(Write::Merge { head });
                }
            }
            // In the foreground `done` is a writing stage from M1b: the
            // issue closed where it is open, the branch deleted, and the
            // final status comment as its last write (12.3, step 4, GH-4,
            // ORCH-7).
            Stage::Done if self.foreground() => {
                self.await_write(Write::CloseIssue);
                self.await_write(Write::DeleteBranch);
                self.status_update();
            }
            Stage::Done => {
                self.run.status = RunStatus::Done;
                if !self.foreground() {
                    self.write(Write::UpdateStatusComment);
                }
            }
            _ => {}
        }
    }

    /// Asks in [`Mode::Foreground`] for the write of the status comment
    /// that shows where the run now is (GH-4), where the comment exists, and
    /// says whether it did. The write is awaited, and a stage execution
    /// starts only once it has its result.
    fn status_update(&mut self) -> bool {
        if !self.foreground() || !self.run.status_comment {
            return false;
        }
        self.await_write(Write::UpdateStatusComment);
        true
    }

    /// Leaves a stage whose writes all have their results.
    fn stage_written(&mut self) {
        // A run at rest wrote what its rest shows: a return, a stop, or the
        // run at `human_review`. A cancel that a failed write stopped stays
        // under way, for the next start.
        if self.run.rest.is_some() {
            self.run.returned_from = None;
            return;
        }
        if self.run.cancelling {
            self.run.cancelling = false;
            self.run.status = RunStatus::Cancelled;
            return;
        }
        match self.run.stage {
            Stage::Claim if self.foreground() => {
                // 7.3: `plan` where the run plans, and the session starts at
                // the next step of `sf run` (ORCH-8).
                self.run.stage = self.first_stage();
                self.run.rest = Some(Rest::Claimed);
            }
            Stage::Claim => {
                let first = self.first_stage();
                self.enter(first);
            }
            Stage::Publish => {
                if let Some(candidate) = self.run.candidate.clone() {
                    self.run.pushed.insert(candidate.clone());
                    self.run.head = Some(candidate);
                    // PR-2: a push invalidates every earlier approval, and
                    // the head has had no reviewer yet.
                    self.run.approval = None;
                    self.run.reviewed = false;
                }
                self.run.pull_request = true;
                self.enter(Stage::Ci);
            }
            Stage::Ready => self.enter(Stage::HumanReview),
            Stage::Merge => self.enter(Stage::Done),
            Stage::Done => self.run.status = RunStatus::Done,
            Stage::Plan
            | Stage::Implement
            | Stage::Capture
            | Stage::Integrity
            | Stage::Verify
            | Stage::Review => self.start_activity(),
            _ => {}
        }
    }

    /// The stage that a complete claim leads to: `plan` where the run plans,
    /// and `implement` where it does not (7.3).
    const fn first_stage(&self) -> Stage {
        if self.run.plans {
            Stage::Plan
        } else {
            Stage::Implement
        }
    }

    /// Escalates (7.5): the run stays active, in its recorded stage. Only
    /// [`Mode::Daemon`] escalates.
    ///
    /// It escalates only where no activity is live: at the end of one, or at
    /// a result that a wait stage or a writing stage receives.
    fn escalate(&mut self, category: EscalationCategory) {
        self.clear_writes();
        self.run.escalation = Some(category);
        self.write(Write::SetState(PublicState::NeedsHuman));
        self.write(Write::PostEscalation(category));
    }

    /// Stops the run in its stage (ORCH-11), with the report in the status
    /// comment as its last error, but for a shutdown, which is no failure
    /// (ORCH-8). Only [`Mode::Foreground`] stops.
    fn stop(&mut self, stop: Stop) {
        self.stop_quietly(stop);
        if stop != Stop::Interrupted {
            self.status_update();
        }
    }

    /// Stops the run in its stage with no write of the status comment: the
    /// stop of a write of the comment itself.
    fn stop_quietly(&mut self, stop: Stop) {
        self.clear_writes();
        self.run.rest = Some(Rest::Stopped(stop));
    }

    /// A failure that [`Mode::Foreground`] answers with a stop and
    /// [`Mode::Daemon`] with an escalation.
    fn stop_or_escalate(&mut self, stop: Stop, category: EscalationCategory) {
        if self.foreground() {
            self.stop(stop);
        } else {
            self.escalate(category);
        }
    }

    /// A return to `implement` of the table of ORCH-10, from the stage
    /// execution `activity`.
    fn return_to_implement(&mut self, activity: ActivityId, cause: Return) {
        if self.foreground() {
            // 7.2: a return after a publish leaves `state:in-review`.
            let published = matches!(
                self.run.stage,
                Stage::Ci | Stage::Review | Stage::Ready | Stage::HumanReview | Stage::Merge
            );
            let returned = Returned {
                stage: self.run.stage,
                rounds: self.run.rounds,
                candidate: self.run.candidate.take(),
                feedback: self.run.feedback.replace(Feedback { activity, cause }),
                reviews: self.run.reviews.clone(),
            };
            if let Some(gate) = cause.gate() {
                *gate.counter(&mut self.run.rounds) += 1;
            }
            self.run.stage = Stage::Implement;
            self.run.restarts = 0;
            self.run.abandoned = 0;
            self.run.rest = Some(Rest::Returned);
            // 5.5: a verdict that failed the gate completes the check that
            // `publish` left queued, as `failure` (GH-8).
            if cause == Return::ReviewFailed
                && let Some(head) = self.run.head.clone()
            {
                self.await_write(Write::ReportCheck {
                    check: FactoryCheck::Review,
                    head,
                });
            }
            // ORCH-10, step 2: the label where the public state changes and
            // the report in the status comment, and the stage of the failed
            // gate is left once both have their results.
            if published {
                self.await_write(Write::LeaveReview);
            }
            if self.status_update() || published {
                self.run.returned_from = Some(Box::new(returned));
            }
            return;
        }
        self.run.feedback = Some(Feedback { activity, cause });
        match cause.gate() {
            Some(gate) => self.fail_gate(gate),
            // A round that ends with the tree of the round before (8.7).
            None => self.escalate(EscalationCategory::Verification),
        }
    }

    /// A failed gate in [`Mode::Daemon`]: a round, or an escalation where the
    /// round would exceed the cap (7.3).
    fn fail_gate(&mut self, gate: Gate) {
        let cap = gate.cap(&self.config.caps);
        let counter = gate.counter(&mut self.run.rounds);
        if *counter >= cap {
            self.escalate(gate.category());
            return;
        }
        *counter += 1;
        if gate == Gate::Human {
            self.write(Write::SetState(PublicState::InProgress));
        }
        self.run.candidate = None;
        self.enter(Stage::Implement);
    }

    /// The restart of an agent stage in [`Mode::Daemon`]: once with a fresh
    /// session, then an escalation (8.6).
    fn restart_or_escalate(&mut self, category: EscalationCategory) {
        if self.run.restarts == 0 {
            self.run.restarts = 1;
            self.start_activity();
        } else {
            self.escalate(category);
        }
    }

    fn write_completed(&mut self, effect: EffectId, outcome: WriteOutcome) {
        if !self.in_pipeline() || self.run.awaiting != Some(effect) {
            return;
        }
        self.run.awaiting = None;
        let write = self.run.awaited.take();
        if matches!(
            write,
            Some(Write::CreateStatusComment | Write::UpdateStatusComment)
        ) && outcome != WriteOutcome::Succeeded
        {
            self.status_failed(outcome);
            return;
        }
        // ORCH-10: the stage of the failed gate is left only once the writes
        // of the return have their results, so a return whose label fails is
        // undone, and the run stops in that stage.
        if outcome != WriteOutcome::Succeeded {
            self.undo_return();
        }
        if write == Some(Write::CreateStatusComment) {
            self.run.status_comment = true;
        }
        match outcome {
            WriteOutcome::ForeignRef if matches!(write, Some(Write::CreateBranch { .. })) => {
                // The run is closed as `cancelled` (8.2, step 3).
                self.stop_or_escalate(Stop::ForeignRef, EscalationCategory::PolicyDenial);
                self.run.status = RunStatus::Cancelled;
            }
            WriteOutcome::ForeignCommit if matches!(write, Some(Write::Push { .. })) => {
                self.stop_or_escalate(Stop::ForeignCommit, EscalationCategory::PolicyDenial);
            }
            WriteOutcome::Hit => {
                self.run.hit = true;
                self.stop_or_escalate(Stop::Hit, EscalationCategory::PolicyDenial);
            }
            WriteOutcome::Failed | WriteOutcome::ForeignRef | WriteOutcome::ForeignCommit => {
                self.stop_or_escalate(Stop::WriteFailed, EscalationCategory::Infrastructure);
            }
            WriteOutcome::Succeeded => {
                self.next_write();
                if self.run.awaiting.is_none() {
                    self.stage_written();
                }
            }
        }
    }

    /// A write of the status comment that failed, or whose text held a value
    /// of the literal-token scan (SEC-13). In [`Mode::Foreground`] a return
    /// that waited for it is undone, so that the run keeps the stage of the
    /// failed gate (ORCH-10), and a run that a stop had already stopped keeps
    /// that stop, but for a hit; otherwise the run stops. No second write of
    /// the comment follows.
    fn status_failed(&mut self, outcome: WriteOutcome) {
        if !self.foreground() {
            self.escalate(EscalationCategory::Infrastructure);
            return;
        }
        let hit = outcome == WriteOutcome::Hit;
        self.run.hit |= hit;
        if !self.undo_return()
            && let Some(Rest::Stopped(stop)) = self.run.rest
            && !hit
        {
            self.stop_quietly(stop);
            return;
        }
        self.stop_quietly(if hit { Stop::Hit } else { Stop::WriteFailed });
    }

    /// Undoes a return to `implement` whose writes have not all had their
    /// results, where there is one, and says whether there was (ORCH-10).
    fn undo_return(&mut self) -> bool {
        let Some(returned) = self.run.returned_from.take() else {
            return false;
        };
        self.run.stage = returned.stage;
        self.run.rounds = returned.rounds;
        self.run.candidate = returned.candidate;
        self.run.feedback = returned.feedback;
        self.run.reviews = returned.reviews;
        true
    }

    fn activity_ended(&mut self, activity: ActivityId, outcome: ActivityOutcome) {
        if !self.in_pipeline() || self.run.activity != Some(activity) {
            return;
        }
        let stage = self.run.stage;
        let agent = matches!(stage, Stage::Plan | Stage::Implement | Stage::Review);
        if stage == Stage::Implement
            && self.foreground()
            && let Some(cause) = session_return(&outcome)
        {
            self.end_and_return(activity, cause);
            return;
        }
        // In the foreground a planner's session that gave no plan stops the
        // run, since the full pipeline restarts the stage (8.6, ORCH-11).
        if stage == Stage::Plan
            && self.foreground()
            && let Some(cause) = session_return(&outcome)
        {
            self.end_and_stop(Stop::Planner(cause), EscalationCategory::Verification);
            return;
        }
        // In the foreground a verdict that passed the gate leads to `ready`,
        // one that failed it returns the run to `implement` (8.6), and a
        // session that gave none stops the run (ORCH-11).
        if stage == Stage::Review && self.foreground() {
            match &outcome {
                ActivityOutcome::Succeeded => {
                    self.run.reviewed = true;
                    self.end_and_enter(Stage::Ready);
                    return;
                }
                ActivityOutcome::GateFailed => {
                    self.end_and_return(activity, Return::ReviewFailed);
                    return;
                }
                outcome => {
                    if let Some(cause) = session_return(outcome) {
                        self.end_and_stop(Stop::Reviewer(cause), EscalationCategory::Verification);
                        return;
                    }
                }
            }
        }
        match (stage, outcome) {
            (Stage::Plan, ActivityOutcome::Succeeded) => self.end_and_enter(Stage::Implement),
            (Stage::Implement, ActivityOutcome::Succeeded) => self.end_and_enter(Stage::Capture),
            (Stage::Capture, ActivityOutcome::Captured(candidate)) => {
                self.run.candidate = Some(candidate);
                self.run.flagged = false;
                self.end_and_enter(Stage::Integrity);
            }
            (Stage::Capture, ActivityOutcome::Unchanged) => {
                self.end_and_return(activity, Return::Unchanged);
            }
            (Stage::Capture, ActivityOutcome::GateFailed) => {
                self.end_and_return(activity, Return::CaptureRejected);
            }
            (Stage::Integrity, ActivityOutcome::Succeeded) => self.end_and_enter(Stage::Verify),
            (Stage::Integrity, ActivityOutcome::Flagged) => {
                self.run.flagged = true;
                self.end_and_enter(Stage::Verify);
            }
            (Stage::Integrity, ActivityOutcome::GateFailed) => {
                self.end_and_return(activity, Return::IntegrityFailed);
            }
            (Stage::Integrity, ActivityOutcome::Hit) => {
                self.run.hit = true;
                self.end_and_stop(Stop::Hit, EscalationCategory::PolicyDenial);
            }
            (Stage::Integrity, ActivityOutcome::WorkflowChange) => {
                self.end_and_stop(Stop::WorkflowChange, EscalationCategory::PolicyDenial);
            }
            (Stage::Verify, ActivityOutcome::Succeeded) => self.end_and_enter(Stage::Publish),
            (Stage::Verify, ActivityOutcome::GateFailed) => {
                self.end_and_return(activity, Return::VerifyFailed);
            }
            // 5.5: `ready` completes the check that `publish` left queued.
            (Stage::Review, ActivityOutcome::Succeeded) => {
                self.run.reviewed = true;
                self.end_and_enter(Stage::Ready);
            }
            // 5.5: the check is completed as `failure` before the round.
            (Stage::Review, ActivityOutcome::GateFailed) => {
                self.run.activity = None;
                if let Some(head) = self.run.head.clone() {
                    self.write(Write::ReportCheck {
                        check: FactoryCheck::Review,
                        head,
                    });
                }
                self.fail_gate(Gate::Review);
            }
            (_, ActivityOutcome::NeedsHuman) if agent => {
                self.end_and_stop(Stop::NeedsHuman, EscalationCategory::Clarification);
            }
            (_, ActivityOutcome::Failed) if agent => {
                self.run.activity = None;
                self.restart_or_escalate(EscalationCategory::Verification);
            }
            (_, ActivityOutcome::Stalled | ActivityOutcome::Looped) if agent => {
                self.run.activity = None;
                self.restart_or_escalate(EscalationCategory::Infrastructure);
            }
            (_, ActivityOutcome::LimitReached) if agent => {
                self.run.activity = None;
                self.escalate(EscalationCategory::Budget);
            }
            // Only a stage that runs an activity gets here: a host stage, for
            // these two, or an agent stage, for the second.
            (_, ActivityOutcome::Failed) => {
                self.end_and_stop(Stop::CouldNotRun, EscalationCategory::Infrastructure);
            }
            (_, ActivityOutcome::SetupFailed) => {
                self.end_and_stop(Stop::SetupFailed, EscalationCategory::Infrastructure);
            }
            // A shutdown is no failure: the run keeps its stage, which the
            // next start begins anew, and nothing counts toward a round, a
            // restart or Poison (19.3, ORCH-8). The daemon's own shutdown,
            // and how its restart recovery resumes such a run, are M2's.
            (_, ActivityOutcome::Interrupted) => {
                self.run.activity = None;
                self.stop(Stop::Interrupted);
            }
            _ => {}
        }
    }

    fn end_and_enter(&mut self, stage: Stage) {
        self.run.activity = None;
        self.enter(stage);
    }

    /// Ends the live activity and returns the run to `implement`.
    fn end_and_return(&mut self, activity: ActivityId, cause: Return) {
        self.run.activity = None;
        self.return_to_implement(activity, cause);
    }

    /// Ends the live activity and stops the run, or escalates it.
    fn end_and_stop(&mut self, stop: Stop, category: EscalationCategory) {
        self.run.activity = None;
        self.stop_or_escalate(stop, category);
    }

    /// An abandoned stage execution. In [`Mode::Foreground`] the run stops,
    /// and the next `sf run` starts the stage over, which counts toward no
    /// Poison (ORCH-8). In [`Mode::Daemon`] the stage restarts, and the third
    /// abandoned activity of a stage escalates (8.6).
    fn activity_abandoned(&mut self, activity: ActivityId) {
        if !self.in_pipeline() || self.run.activity != Some(activity) {
            return;
        }
        self.run.activity = None;
        if self.foreground() {
            self.stop(Stop::Abandoned);
            return;
        }
        self.run.abandoned += 1;
        if self.run.abandoned >= 3 {
            self.escalate(EscalationCategory::Infrastructure);
        } else {
            self.start_activity();
        }
    }

    /// The start of `sf run` on this run (ORCH-8, step 3). A write that the
    /// last `sf run` asked for and has no result is dropped: the stage starts
    /// over, and the replay rule of each key finds what is there already
    /// (ORCH-7). A run in `claim` completes the claim first and reads no row:
    /// its labels are in the middle of step 4 of 8.2, and the next start,
    /// once the claim is complete, carries the read. Otherwise the rows of
    /// 7.7 that the read of ORCH-9 found are evaluated in the order of the
    /// table up to the first that ends the run or stops it; then, unless the
    /// run ended, a cancel under way goes on, a hit stops the run again, the
    /// row that stopped it stops it, or its recorded stage starts.
    fn resume(&mut self, mut observed: Vec<Observation>) {
        if !self.foreground() || self.run.is_terminal() || self.run.activity.is_some() {
            return;
        }
        self.clear_writes();
        if self.run.stage == Stage::Claim {
            observed.clear();
        }
        observed.sort_unstable();
        observed.dedup();
        let mut stopped = None;
        for observation in observed {
            match observation {
                Observation::Merged if self.run.pull_request => {
                    self.pull_request_merged();
                    return;
                }
                Observation::IssueClosed | Observation::TriageApplied => {
                    self.cancel();
                    return;
                }
                Observation::ReadyApplied => {
                    self.write(Write::RemoveReady);
                }
                Observation::PullRequestClosed if self.run.pull_request => {
                    stopped = Some(Stop::PullRequestClosed);
                }
                // Rows about a pull request, where the run has none.
                Observation::Merged | Observation::PullRequestClosed => {}
                Observation::NeedsHumanApplied => stopped = Some(Stop::NeedsHumanApplied),
                Observation::HoldApplied => stopped = Some(Stop::Hold),
                Observation::RestartApplied => stopped = Some(Stop::Restart),
                // After the pull request is ready the edit is noted, by
                // whomever it was made (ORCH-9).
                Observation::TitleOrBodyChanged
                    if matches!(
                        self.run.stage,
                        Stage::Ready | Stage::HumanReview | Stage::Merge
                    ) =>
                {
                    self.run.edited = true;
                }
                Observation::LabelsChanged | Observation::TitleOrBodyChanged => {
                    stopped = Some(Stop::SpecChanged);
                }
                Observation::ForeignCommit => stopped = Some(Stop::ForeignCommit),
            }
            if stopped.is_some() {
                break;
            }
        }
        if self.run.cancelling {
            self.cancel();
        } else if self.run.hit {
            // The status comment holds the report of the hit since the stop
            // that recorded it (SEC-13).
            self.stop_quietly(Stop::Hit);
        } else if let Some(stop) = stopped {
            self.stop(stop);
        } else {
            self.run.rest = None;
            self.enter(self.run.stage);
        }
    }

    /// The conclusion of the required checks on the head (VAL-8). In
    /// [`Mode::Foreground`] it is taken while the run waits at `ci`: once the
    /// status comment of the stage has its result, and with no rest.
    /// Satisfied checks lead to `review`, or to `ready` where the stage is
    /// skipped for the run (VAL-13). A red
    /// check returns the run to `implement` (ORCH-10): the wait is no stage
    /// execution, so the return takes the next sequence number of the run,
    /// which names its feedback as an activity's would.
    fn checks_concluded(&mut self, head: &Sha, conclusion: CiConclusion, review: bool) {
        if !self.in_pipeline()
            || self.run.stage != Stage::Ci
            || self.run.head.as_ref() != Some(head)
        {
            return;
        }
        if self.foreground() {
            if self.run.rest.is_some() || self.run.awaiting.is_some() {
                return;
            }
            match conclusion {
                CiConclusion::Green if review => self.enter(Stage::Review),
                CiConclusion::Green => self.enter(Stage::Ready),
                CiConclusion::Missing => self.stop(Stop::ChecksMissing),
                CiConclusion::Red => {
                    let activity = ActivityId {
                        run: self.run.id,
                        seq: self.next_seq(),
                    };
                    self.return_to_implement(activity, Return::ChecksRed);
                }
            }
            return;
        }
        match conclusion {
            CiConclusion::Green if review => self.enter(Stage::Review),
            CiConclusion::Green => self.enter(Stage::Ready),
            CiConclusion::Red => self.fail_gate(Gate::Ci),
            // VAL-8: no CI round.
            CiConclusion::Missing => self.escalate(EscalationCategory::Infrastructure),
        }
    }

    fn review_submitted(
        &mut self,
        review: ReviewId,
        reviewer: &Actor,
        commit: Sha,
        verdict: ReviewVerdict,
    ) {
        if self.foreground() {
            self.review_found(review, reviewer, verdict);
            return;
        }
        if !self.in_pipeline()
            || self.run.stage != Stage::HumanReview
            || !self.run.reviews.insert(review)
            || !reviewer.is_authorised()
        {
            return;
        }
        match verdict {
            ReviewVerdict::ChangesRequested => self.fail_gate(Gate::Human),
            ReviewVerdict::Approved if self.run.head.as_ref() == Some(&commit) => {
                self.run.approval = Some(Approval {
                    review,
                    by: reviewer.login.clone(),
                    commit,
                });
                if self.config.merge_strategy == MergeStrategy::FactorySerial {
                    self.enter(Stage::Merge);
                }
            }
            ReviewVerdict::Approved | ReviewVerdict::Commented => {}
        }
    }

    /// A review that the `sf run` which starts on a run at rest in
    /// `human_review` found (ORCH-10, ORCH-12): one by an authorised actor
    /// that requests changes, and whose id the run does not hold, returns
    /// the run to `implement` with a human round. The review is no stage
    /// execution, so the return takes the next sequence number of the run,
    /// which names its feedback. Its id is held, and a review whose id the
    /// run holds starts no second round.
    fn review_found(&mut self, review: ReviewId, reviewer: &Actor, verdict: ReviewVerdict) {
        // Only an active run at `human_review` rests as `InReview`.
        if self.run.rest != Some(Rest::InReview)
            || self.run.awaiting.is_some()
            || verdict != ReviewVerdict::ChangesRequested
            || !reviewer.is_authorised()
            || self.run.reviews.contains(&review)
        {
            return;
        }
        let activity = ActivityId {
            run: self.run.id,
            seq: self.next_seq(),
        };
        self.return_to_implement(activity, Return::ChangesRequested);
        self.run.reviews.insert(review);
    }

    /// A test-merge that conflicts (12.3), or a review that holds a value
    /// of the scan (SEC-13). In the foreground either stops a run at rest in
    /// `human_review`, with the report in the status comment (ORCH-11); the
    /// daemon's base update (12.4) is M2's.
    fn stop_in_review(&mut self, stop: Stop) {
        if self.foreground()
            && self.in_pipeline()
            && self.run.stage == Stage::HumanReview
            && self.run.rest == Some(Rest::InReview)
        {
            self.stop(stop);
        }
    }

    /// A Transient failure of a call of the run (8.6): the backoff is armed
    /// from `at`, the next one longer than the last, and nothing else of
    /// the run changes. A terminal run makes no call.
    fn transient_failed(
        &mut self,
        at: Timestamp,
        jitter: Jitter,
        not_before: Option<Timestamp>,
        failed_before: u32,
    ) {
        if self.run.is_terminal() {
            return;
        }
        let failures = self
            .run
            .backoff
            .map_or(0, |backoff| backoff.failures)
            .max(failed_before)
            .saturating_add(1);
        let until = Timestamp(at.0.saturating_add(backoff_ms(failures, jitter)));
        let until = not_before.map_or(until, |limit| until.max(limit));
        self.run.backoff = Some(Backoff {
            failures,
            until: Some(until),
        });
    }

    /// The time is `at`: a backoff whose time passed fires, and keeps the
    /// count of the failures, which the next step that moves the run ends.
    fn timer_fired(&mut self, at: Timestamp) {
        if let Some(backoff) = &mut self.run.backoff
            && backoff.until.is_some_and(|until| until <= at)
        {
            backoff.until = None;
        }
    }

    /// The first row of 7.7, which 7.5 also evaluates in `needs-human`.
    fn pull_request_merged(&mut self) {
        if self.run.is_terminal() || !self.run.pull_request {
            return;
        }
        self.interrupt_activity();
        self.clear_writes();
        self.run.cancelling = false;
        self.run.escalation = None;
        self.run.rest = None;
        self.enter(Stage::Done);
    }

    /// The cancel rows of 7.7, which 7.5 also evaluates in `needs-human`.
    /// Through M1 the cancel closes the pull request and takes the state
    /// label that the run had set, and the run is cancelled once both have
    /// their results (ORCH-7, ORCH-9).
    fn cancel(&mut self) {
        if self.run.is_terminal() {
            return;
        }
        self.interrupt_activity();
        self.clear_writes();
        if !self.foreground() {
            self.run.status = RunStatus::Cancelled;
            if self.run.pull_request {
                self.write(Write::ClosePullRequest);
            }
            return;
        }
        self.run.rest = None;
        self.run.cancelling = true;
        if self.run.pull_request {
            self.await_write(Write::ClosePullRequest);
        }
        self.await_write(Write::RemoveState);
        // The final status comment, whose marker is `cancelled` (GH-4).
        self.status_update();
    }
}

/// The return of ORCH-10 for an outcome of an implementer session that
/// returned no result to capture, if it is one.
#[must_use]
pub fn session_return(outcome: &ActivityOutcome) -> Option<Return> {
    match outcome {
        ActivityOutcome::Failed => Some(Return::AgentFailed),
        ActivityOutcome::Stalled => Some(Return::Stalled),
        ActivityOutcome::Looped => Some(Return::Looped),
        ActivityOutcome::LimitReached => Some(Return::LimitReached),
        _ => None,
    }
}
