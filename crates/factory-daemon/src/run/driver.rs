//! The driver of a run (CLI-3, ORCH-2): the code that advances one run of
//! the store from its `runs` row, which `sf run` calls, and which is bound
//! to no one repository and to no one invocation, so that `sf daemon` can
//! drive the runs of several repositories with it. It is no agent driver
//! (10.1): it starts a stage, whose session the agent driver runs.
//!
//! - **What it is given.** The App, the store, the operator configuration
//!   and what a stage execution runs with: what every run of the store
//!   shares. It holds no repository and no issue. What belongs to one
//!   invocation, the issue that the command names, the start from which the
//!   `ci` wait is counted (ORCH-12), the other runs that it names and the
//!   exit status, is the caller's: the caller brings the first two to each
//!   advance as a [`Going`], and keeps the rest.
//! - **The repository of a run.** It is found from the run: the repository
//!   id of its row is matched against the entries of `[[repository]]`
//!   (16.4), the id of each read of GitHub once and remembered. The run's
//!   installation is the App's on that repository (GH-12), and the entry
//!   gives its required checks (VAL-8). A run whose repository no entry
//!   names is not advanced.
//! - **One advance.** [`Driver::advance`] reads the row (ORCH-2), asks the
//!   engine where the run goes on (8.1), and starts what its stage asks
//!   for: the writes that complete a claim (8.2), one stage execution of
//!   `plan`, `implement`, `capture`, `integrity`, `verify` or `review`, the writes of
//!   `publish`, or one wait, at `ci` or in `human_review` (ORCH-12). It
//!   returns what happened as data, an [`Advanced`], and makes no report for
//!   a terminal: the caller makes its report from what the advances came to.

use std::collections::HashMap;
use std::time::SystemTime;

use factory_agent::session::Token;
use factory_core::config::{self, OperatorConfig};
use factory_core::ecosystem::HostTriple;
use factory_core::engine::{self, Clock, Effect, Event, RepoId, Rest, RunId, Stage, State};
use factory_core::labels::TRIAGE;
use factory_core::policy;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Error, Priority, Scope};
use factory_github::pulls::Review;
use factory_github::timer::Timer;
use factory_store::{RunRow, SqliteStore};
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use crate::session::PlanLimit;
use crate::stop::Stops;
use crate::switch::Tokens;

use super::execute::{Executor, resumed_claim};
use super::implement::{self, Context, Sessions};
use super::{
    Flag, Halt, Outcome, SessionReport, Verified, capture, ci, complete, engine_config, engine_run,
    integrity, observe, planner, publish, review, reviewer, run_id_text, status, stored_run,
    verify,
};

/// What every run that a driver advances shares.
pub struct Parts<'a> {
    pub app: &'a App,
    pub store: &'a SqliteStore,
    pub config: &'a OperatorConfig,
    pub clock: &'a dyn Clock,
    /// The triple of this host (4.4).
    pub triple: Option<HostTriple>,
    /// The subscription token, which a session is given (13.5).
    pub token: Option<&'a Token>,
    /// What a stage execution runs with. Without it the driver completes a
    /// claim and advances nothing else.
    pub sessions: Option<&'a Sessions<'a>>,
    /// Cancelled when SIGINT or SIGTERM arrives (19.3, ORCH-8).
    pub shutdown: &'a CancellationToken,
    /// The plan-limit pause that the sessions of `sf daemon` share (8.3),
    /// or `None` for `sf run` (BUD-9).
    pub plan: Option<&'a PlanLimit>,
    /// The clock and the waits of the `ci` wait (ORCH-12), the gateway's.
    pub timer: &'a dyn Timer,
    /// The stop of each repository of `sf daemon` (13.7), which is checked
    /// once more right before a publish or a `ready`, or `None` for
    /// `sf run`.
    pub stops: Option<&'a Stops<'a>>,
}

/// The driver of the runs of a store, as the module says.
pub struct Driver<'a> {
    parts: Parts<'a>,
    /// The repository of each id read so far, which the control API names
    /// runs by (CLI-2).
    known: crate::control::Names,
}

/// What the caller brings to one advance: what belongs to its invocation
/// and not to the driver.
#[derive(Debug, Clone)]
pub struct Going {
    /// The earliest time from which a `ci` wait is counted (ORCH-12): the
    /// start of `sf run`, or the push of the head where an earlier advance
    /// of this caller made it later.
    pub since: SystemTime,
    /// Whether the read of ORCH-9 found the title or the body changed after
    /// the pull request was ready, which the status comment notes.
    pub edited: bool,
    /// The reviews of the pull request that the read of ORCH-9 found, the
    /// oldest first, for a run in `human_review` (ORCH-12).
    pub reviews: Vec<Review>,
    /// The publish that an earlier advance of this caller came to, which
    /// the `ci` wait that follows it reports where it stops (ORCH-11). The
    /// advance at `ci` takes it.
    pub published: Option<Box<Outcome>>,
    /// Whether the `ci` wait is counted from `since` too, where the
    /// deadline on the row passes earlier: `sf run`, which waits once more
    /// (ORCH-12). The daemon keeps the deadline that the row holds, so that
    /// a restart does not move it (8.2, ORCH-3).
    pub once_more: bool,
    /// The tokens of the daemon's kill switch that the drive took at its
    /// start (13.7), or `None` for `sf run`. The cut stands in for the
    /// shutdown in each stage execution, and once either is cancelled the
    /// next advance starts nothing: the run rests at its stage.
    pub switch: Option<Tokens>,
}

impl Going {
    /// What a caller that started at `since` brings to its first advance,
    /// before its read of ORCH-9 has found anything.
    #[must_use]
    pub fn new(since: SystemTime) -> Self {
        Self {
            since,
            edited: false,
            reviews: Vec::new(),
            published: None,
            once_more: true,
            switch: None,
        }
    }

    /// What the daemon brings to an advance that starts at `since`: as
    /// [`Going::new`], and the `ci` wait ends at the deadline that the row
    /// holds, where it holds one (8.2, ORCH-3).
    #[must_use]
    pub fn on_deadlines(since: SystemTime) -> Self {
        Self {
            once_more: false,
            ..Self::new(since)
        }
    }
}

/// What one advance of a run came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Advanced {
    /// The planner returned a plan, which the host wrote to the handoff,
    /// and the run stands at `implement` (7.3, 10.5).
    Planned(SessionReport),
    /// The session of `implement` returned a result with the status
    /// `success`, and the run stands at `capture`.
    Implemented {
        /// The result's summary.
        summary: String,
        session: SessionReport,
    },
    /// The capture built a candidate, journalled on the row, and the run
    /// stands at `integrity`. The stage execution is `seq`.
    Captured { seq: u64 },
    /// The integrity check passed or flagged, with each rule that flagged,
    /// and the run stands at `verify`.
    Checked(Vec<Flag>),
    /// The verify passed, and the run stands at `publish`. What the
    /// caller's earlier advances made is not in it.
    Verified(Box<Verified>),
    /// The writes of `publish` are made, the head pushed at `pushed`, and
    /// the run waits at `ci` (ORCH-12): the draft pull request, a
    /// [`Outcome::Published`].
    Published {
        outcome: Box<Outcome>,
        pushed: SystemTime,
    },
    /// The required checks on the head were satisfied, and the run stands
    /// at `review` (VAL-8, VAL-13): the outcome of the publish and the wait
    /// that came before it, which the report of `ready` takes in.
    Concluded(Box<Outcome>),
    /// The reviewer's result passed the gate (VAL-11), and the run stands at
    /// `ready`.
    Reviewed(SessionReport),
    /// A review started a round, and the run stands at `implement`
    /// (ORCH-10).
    Round,
    /// The run came to rest: it is claimed, waits where no deadline bounds
    /// the wait, returned, stopped, ended or was interrupted. Where it
    /// returned from a gate, the session whose work returned is the
    /// caller's to name.
    Rests(Box<Outcome>),
}

impl Advanced {
    /// The name of what the advance came to, which the log gives (15.1).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Planned(_) => "planned",
            Self::Implemented { .. } => "implemented",
            Self::Captured { .. } => "captured",
            Self::Checked(_) => "checked",
            Self::Verified(_) => "verified",
            Self::Published { .. } => "published",
            Self::Concluded(_) => "concluded",
            Self::Reviewed(_) => "reviewed",
            Self::Round => "round",
            Self::Rests(_) => "rests",
        }
    }
}

impl<'a> Driver<'a> {
    #[must_use]
    pub fn new(parts: Parts<'a>) -> Self {
        Self {
            parts,
            known: crate::control::Names::default(),
        }
    }

    /// Whether the shutdown has begun (19.3).
    pub(crate) fn shut_down(&self) -> bool {
        self.parts.shutdown.is_cancelled()
    }

    /// The repository of each id read so far, as the driver goes on to
    /// learn them, for the control API (CLI-2).
    pub(crate) fn names(&self) -> crate::control::Names {
        std::sync::Arc::clone(&self.known)
    }

    /// The `[limits]` of the policy at the head of the default branch of
    /// `repository`, for the limits of 8.3 that it lowers (CFG-1): those of
    /// the slots and of the review queue. A policy that is missing or invalid
    /// lowers none: the claim refuses each issue of the repository on it
    /// (8.2).
    ///
    /// # Errors
    ///
    /// Where GitHub cannot be read.
    pub(crate) async fn policy_limits(
        &self,
        repository: &Repository,
    ) -> Result<policy::Limits, Error> {
        let app = self.parts.app;
        let head = app.default_head(repository).await?;
        let at = app.policy_at(repository, &head).await?;
        Ok(at
            .read
            .ok()
            .map(|governing| governing.policy.limits)
            .unwrap_or_default())
    }

    /// The id of `repository` on GitHub, which the driver then knows a run
    /// of it by.
    ///
    /// # Errors
    ///
    /// As [`App::repository_id`].
    pub async fn repository_id(&self, repository: &Repository) -> Result<RepoId, Error> {
        let id = self.parts.app.repository_id(repository).await?;
        self.lock().insert(id, repository.clone());
        Ok(id)
    }

    /// The repository of the id `repo`, where the driver has read it.
    pub(crate) fn known(&self, repo: RepoId) -> Option<Repository> {
        self.lock().get(&repo).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<RepoId, Repository>> {
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The repository of the run of `row`, and its entry of the operator
    /// configuration (16.4): the entry whose repository has the id of the
    /// row, of those that it names in order, each read once.
    async fn repository_of(
        &self,
        row: &RunRow,
    ) -> Result<(Repository, &'a config::Repository), String> {
        let entry = |repository: &Repository| {
            let name = repository.to_string();
            self.parts
                .config
                .repositories
                .iter()
                .find(|entry| entry.name == name)
        };
        let repo = row.issue.repo;
        let known = self.lock().get(&repo).cloned();
        if let Some(repository) = known
            && let Some(entry) = entry(&repository)
        {
            return Ok((repository, entry));
        }
        let mut unread = Vec::new();
        for entry in &self.parts.config.repositories {
            let Some(repository) = Repository::parse(&entry.name) else {
                continue;
            };
            if self.lock().values().any(|known| *known == repository) {
                continue;
            }
            match self.repository_id(&repository).await {
                Ok(id) if id == repo => return Ok((repository, entry)),
                Ok(_) => {}
                Err(error) => unread.push(format!("{repository} cannot be read: {error}")),
            }
        }
        let mut error = format!(
            "the run {} is of the repository with the id {}, which no `[[repository]]` of the \
             operator configuration that could be read names (16.4), so it is not advanced",
            run_id_text(row.id),
            repo.0,
        );
        for unread in unread {
            error.push_str("; ");
            error.push_str(&unread);
        }
        Err(error)
    }

    /// The read of ORCH-9 for the run `run`, in its repository, and the
    /// answer of what it found. Where `reported` is the stop that the
    /// caller's last read of the run came to, the same stop is not written
    /// into the status comment again.
    ///
    /// # Errors
    ///
    /// A run whose repository no `[[repository]]` names, and as
    /// [`observe::Settling::settle`]: the run then keeps its stage, and the
    /// next read is made anew.
    pub(crate) async fn settle(
        &self,
        run: RunId,
        reported: Option<&Outcome>,
    ) -> Result<observe::Settled, String> {
        let (row, _) = stored_run(self.parts.store, run)?;
        let (repository, entry) = self.repository_of(&row).await?;
        // 8.4: the writes that an earlier advance left, before the read.
        let shutdown = self.parts.shutdown;
        let context = self.context(
            &repository,
            entry,
            (self.parts.timer.wall(), false),
            (shutdown, None),
        );
        self.executor(&repository, context.as_ref())
            .recover(run)
            .await?;
        let from = stage_for_boundary(self.parts.store, run);
        let settled = observe::Settling {
            app: self.parts.app,
            store: self.parts.store,
            repository: &repository,
            clock: self.parts.clock,
            reported,
        }
        .settle(run)
        .await?;
        // The read may move the run: a merged pull request to `done` (7.7).
        if let Some(from) = from {
            boundary(self.parts.store, run, from);
        }
        Ok(settled)
    }

    /// Applies `state:triage` to the issue of the run `run`, where it does
    /// not carry it already, after a read of its labels (8.5): the label of
    /// `sf cancel`, which the read of ORCH-9 then answers as a human's
    /// (CLI-4). Whether the label was added.
    ///
    /// # Errors
    ///
    /// A run whose repository no `[[repository]]` names, or a read or a write
    /// of GitHub that failed.
    pub(crate) async fn triage(&self, run: RunId) -> Result<bool, String> {
        let (row, _) = stored_run(self.parts.store, run)?;
        let (repository, _) = self.repository_of(&row).await?;
        let app = self.parts.app;
        let number = row.issue.number;
        let carried = app
            .issue_labels(&repository, number)
            .await
            .map_err(|error| format!("the labels of issue #{number} cannot be read: {error}"))?;
        if carried.iter().any(|label| label == TRIAGE) {
            return Ok(false);
        }
        let scope = Scope::of(run, Priority::Transition);
        app.add_labels(scope, &repository, number, &[TRIAGE])
            .await
            .map_err(|error| format!("`{TRIAGE}` cannot be applied to issue #{number}: {error}"))?;
        Ok(true)
    }

    /// What a stage execution of a run of `repository`, whose entry of
    /// `[[repository]]` is `entry`, runs with, where the driver was given
    /// it, with `started` as the start of the `ci` wait (ORCH-12), and
    /// `shutdown` and `drain` as what interrupts it and ends the wait (19.3,
    /// 13.7).
    fn context<'c>(
        &'c self,
        repository: &'c Repository,
        entry: &'a config::Repository,
        (started, once_more): (SystemTime, bool),
        (shutdown, drain): (&'c CancellationToken, Option<&'c CancellationToken>),
    ) -> Option<Context<'c>> {
        let parts = &self.parts;
        parts.sessions.map(|sessions| Context {
            app: parts.app,
            store: parts.store,
            config: parts.config,
            repository,
            entry,
            clock: parts.clock,
            triple: parts.triple,
            token: parts.token,
            sessions,
            shutdown,
            drain,
            plan: parts.plan,
            timer: parts.timer,
            started,
            once_more,
        })
    }

    /// The executor of the writes of a run of `repository`, whose stages
    /// read `host` where it is given (ORCH-7).
    fn executor<'c>(
        &'c self,
        repository: &'c Repository,
        host: Option<&'c Context<'c>>,
    ) -> Executor<'c> {
        Executor {
            app: self.parts.app,
            store: self.parts.store,
            repository,
            clock: self.parts.clock,
            host,
        }
    }

    /// Advances the run `run` from its row, as the module says, with what
    /// `going` brings.
    ///
    /// # Errors
    ///
    /// What failed on the host, in the store or of GitHub, with no outcome:
    /// the run keeps its stage, which the next advance starts over (ORCH-8).
    pub async fn advance(&self, run: RunId, going: &mut Going) -> Result<Advanced, String> {
        let (row, _) = stored_run(self.parts.store, run)?;
        let (repository, entry) = self.repository_of(&row).await?;
        // 15.1: every line of the advance names the run and its stage.
        let span = tracing::info_span!(
            "stage",
            repository = %repository,
            issue = row.issue.number,
            run = %run_id_text(run),
            attempt = row.attempt,
            stage = row.stage.name(),
        );
        async {
            tracing::info!("the stage starts");
            let advanced = self.advance_row(row, &repository, entry, going).await;
            match &advanced {
                Ok(advanced) => tracing::info!(advanced = advanced.name(), "the stage ends"),
                Err(error) => tracing::warn!(%error, "the stage ends with an error"),
            }
            advanced
        }
        .instrument(span)
        .await
    }

    /// [`Driver::advance`] of the run of `row`, of `repository`, whose
    /// entry of `[[repository]]` is `entry`.
    async fn advance_row(
        &self,
        row: RunRow,
        repository: &Repository,
        entry: &'a config::Repository,
        going: &mut Going,
    ) -> Result<Advanced, String> {
        let parts = &self.parts;
        let run = row.id;
        // 13.7: the kill switch stopped the drive at this checkpoint, and the
        // run rests at its stage, which the next drive starts.
        if going.switch.as_ref().is_some_and(Tokens::halted) {
            return Ok(Advanced::Rests(Box::new(Outcome::Interrupted {
                run: Some(run),
                stage: Some(row.stage),
                seq: None,
            })));
        }
        // 13.7: nothing is published while a stop holds the repository, or
        // while it cannot be checked, which is checked once more right
        // before the writes, as the merge re-checks it (12.3, step 3). The
        // run rests at its stage, which the next drive starts.
        if matches!(row.stage, Stage::Publish | Stage::Ready)
            && let Some(stops) = parts.stops
            && stops.confirm(parts.app, repository, run).await
        {
            return Ok(Advanced::Rests(Box::new(Outcome::Interrupted {
                run: Some(run),
                stage: Some(row.stage),
                seq: None,
            })));
        }
        let switch = going.switch.clone();
        let shutdown = switch.as_ref().map_or(parts.shutdown, |tokens| &tokens.cut);
        let drain = switch.as_ref().map(|tokens| &tokens.drain);
        let context = self.context(
            repository,
            entry,
            (going.since, going.once_more),
            (shutdown, drain),
        );
        let executor = self.executor(repository, context.as_ref());
        // 8.2: a claim whose writes an earlier advance left. The create is
        // a replay where the attempt is on the row (ORCH-7).
        if row.stage == Stage::Claim {
            let (state, writes) = resumed_claim(parts.store, &row)?;
            let executor = self.executor(repository, None);
            let replay = row.ref_attempted;
            let outcome = complete(&executor, replay, row, state, writes).await?;
            boundary(parts.store, run, Stage::Claim);
            return Ok(Advanced::Rests(Box::new(outcome)));
        }
        // 8.4: the writes that an earlier advance recorded and did not
        // complete are delivered before the run goes on (ORCH-3).
        executor.recover(run).await?;
        let (row, next_seq) = stored_run(parts.store, run)?;
        let context = context.ok_or_else(|| {
            format!(
                "the run {} stands at the stage `{}`, and this driver was given nothing to run \
                 a stage with",
                run_id_text(run),
                row.stage.name()
            )
        })?;
        let from = row.stage;
        let advanced = step(&context, row, next_seq, going).await?;
        boundary(parts.store, run, from);
        Ok(advanced)
    }
}

/// The failpoint `stage-<from>-<to>` of the run `run`, where its row has
/// left the stage `from` for `to` (19.2): the boundary between two stages,
/// at which the test of the row "Process crash" of 19.4 kills the daemon.
/// A build without failpoints reads nothing here.
pub(super) fn boundary(store: &SqliteStore, run: RunId, from: Stage) {
    #[cfg(feature = "failpoints")]
    if let Ok(Some(row)) = factory_store::Store::run(store, run)
        && row.stage != from
    {
        crate::failpoint::hit(&format!("stage-{}-{}", from.name(), row.stage.name()));
    }
    #[cfg(not(feature = "failpoints"))]
    let _ = (store, run, from);
}

/// The stage of the run `run` before a step that may move it, which a
/// build with failpoints reads for [`boundary`]. A build without them reads
/// nothing and gives `None`.
fn stage_for_boundary(store: &SqliteStore, run: RunId) -> Option<Stage> {
    #[cfg(feature = "failpoints")]
    {
        factory_store::Store::run(store, run)
            .ok()
            .flatten()
            .map(|row| row.stage)
    }
    #[cfg(not(feature = "failpoints"))]
    {
        let _ = (store, run);
        None
    }
}

/// What a `ci` wait that came to `outcome` is: a run whose checks were
/// satisfied and that stands at `review` goes on, and every other rests.
fn waited(outcome: Outcome) -> Advanced {
    match outcome {
        Outcome::Published {
            stage: Stage::Review,
            ..
        } => Advanced::Concluded(Box::new(outcome)),
        outcome => Advanced::Rests(Box::new(outcome)),
    }
}

/// One advance of the run of `row` with `context`, whose next stage
/// execution takes `next_seq`.
async fn step(
    context: &Context<'_>,
    row: RunRow,
    next_seq: u64,
    going: &mut Going,
) -> Result<Advanced, String> {
    let run = row.id;
    let rests = |outcome: Outcome| Ok(Advanced::Rests(Box::new(outcome)));
    // ORCH-12: the wait that follows the caller's own publish, whose writes
    // showed `ci` in the status comment (GH-4).
    if row.stage == Stage::Ci
        && let Some(published) = going.published.take()
    {
        return Ok(waited(ci::wait(context, run, *published).await?));
    }
    let mut state = State::new(engine_config());
    let mut engine_run = engine_run(&row, next_seq);
    engine_run.edited = going.edited;
    state.runs.insert(row.id, engine_run);
    let (state, effects) = engine::step(
        state,
        Event::Resume {
            run,
            observed: Vec::new(),
        },
    );
    let mut row = row;
    let hit = |row: &RunRow| Outcome::Halted {
        run,
        stage: row.stage,
        halt: Halt::Hit {
            places: row
                .hit
                .as_deref()
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect(),
        },
    };
    // SEC-13: a run that a hit stopped never goes on. Its status comment
    // holds the report since the stop (GH-4), so nothing is written.
    if state.runs.get(&run).and_then(|run| run.rest) == Some(Rest::Stopped(engine::Stop::Hit)) {
        let halted = hit(&row);
        let (_, outcome) = status::report(context, &mut row, state, effects, halted).await?;
        return rests(outcome);
    }
    // `publish` and `ready` start no activity: their writes are the
    // effects, the status comment that shows the stage first (GH-4, 7.3).
    if matches!(row.stage, Stage::Publish | Stage::Ready) {
        let outcome = publish::run(context, row, state, effects).await?;
        return Ok(match outcome {
            // The head is pushed at the end of `publish`, and the run waits
            // at `ci` (ORCH-12).
            Outcome::Published {
                stage: Stage::Ci, ..
            } => Advanced::Published {
                outcome: Box::new(outcome),
                pushed: context.timer.wall(),
            },
            outcome => Advanced::Rests(Box::new(outcome)),
        });
    }
    // GH-4: the status comment shows the stage before its stage execution
    // starts, or the rest at `ci` or in `human_review`.
    let shown = status::show(context, &mut row, state, effects).await?;
    let status::Shown {
        state,
        others: effects,
        stop,
        ..
    } = shown;
    let rest = state.runs.get(&run).and_then(|run| run.rest);
    // A write of the comment that failed stops the run before its stage
    // execution starts; one that the scan refused holds a hit.
    if let Some(Rest::Stopped(_)) = rest {
        return rests(stop.map_or_else(
            || hit(&row),
            |stop| Outcome::Stopped {
                run,
                stage: row.stage,
                status: row.status,
                stop,
            },
        ));
    }
    let started = effects.iter().find_map(|effect| match effect {
        Effect::StartActivity { id, stage } => Some((*id, *stage)),
        _ => None,
    });
    // ORCH-12: the pull request is ready. A review that requests changes
    // and has started no round returns the run to `implement` (ORCH-10);
    // otherwise the test-merge is made once and no review is waited for.
    if rest == Some(Rest::InReview) {
        return Ok(
            match review::rest(context, row, state, going.edited, &going.reviews).await? {
                review::Rested::Round => Advanced::Round,
                review::Rested::Ended(outcome) => Advanced::Rests(outcome),
            },
        );
    }
    // ORCH-12: a run that the caller found at `ci` waits once more.
    if row.stage == Stage::Ci {
        let published = publish::published(context, &row, false, false)?;
        return Ok(waited(ci::wait(context, run, published).await?));
    }
    match started {
        Some((id, Stage::Plan)) => Ok(match planner::run(context, row, state, id).await? {
            planner::Ended::Planned(session) => Advanced::Planned(session),
            planner::Ended::Stopped(outcome) => Advanced::Rests(outcome),
        }),
        Some((id, Stage::Implement)) => Ok(match implement::run(context, row, state, id).await? {
            Outcome::Implemented {
                stage: Stage::Capture,
                summary,
                session,
                ..
            } => Advanced::Implemented { summary, session },
            outcome => Advanced::Rests(Box::new(outcome)),
        }),
        Some((id, Stage::Capture)) => Ok(match capture::run(context, row, state, id).await? {
            capture::Ended::Candidate { seq } => Advanced::Captured { seq },
            capture::Ended::Stopped(outcome) => Advanced::Rests(outcome),
        }),
        Some((id, Stage::Integrity)) => Ok(match integrity::run(context, row, state, id).await? {
            integrity::Ended::ToVerify(flags) => Advanced::Checked(flags),
            integrity::Ended::Stopped(outcome) => Advanced::Rests(outcome),
        }),
        Some((id, Stage::Verify)) => Ok(match verify::run(context, row, state, id).await? {
            verify::Ended::Passed(passed) => Advanced::Verified(passed),
            verify::Ended::Stopped(outcome) => Advanced::Rests(outcome),
        }),
        Some((id, Stage::Review)) => Ok(match reviewer::run(context, row, state, id).await? {
            reviewer::Ended::Passed(session) => Advanced::Reviewed(session),
            reviewer::Ended::Stopped(outcome) => Advanced::Rests(outcome),
        }),
        _ => Err(format!(
            "the engine started no stage execution of run {} at the stage `{}`",
            run_id_text(run),
            row.stage.name()
        )),
    }
}
