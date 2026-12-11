//! The executor of `sf run` (ORCH-7): the one place where an external write
//! that [`engine::step`] returned is made, and where its result is committed
//! with the `runs` row (ORCH-3).
//!
//! - **The order.** The writes are made in the order in which `step`
//!   returned them, one after another. The result of each goes to the
//!   engine as an [`Event::WriteCompleted`] before the next is made, and the
//!   writes that the engine then asks for join the end of the line.
//! - **The key.** Each write is made under its key of 8.5, as the module of
//!   its stage says, so that a write which an earlier `sf run` made is found
//!   and not made again (INV-7). Every call of a write goes through the
//!   gateway of the App, whose one serial queue takes each mutation
//!   (GH-13); the push goes through git, and its key reads the remote ref
//!   first.
//! - **The result.** The result of each write is one event
//!   `write_completed`, which holds its effect id, committed with the row in
//!   one transaction before the next write is made. The row takes from the
//!   engine where the run stands after the result, so it leaves a stage that
//!   writes only when every write of that stage has its result (ORCH-7).
//! - **The end of a stage execution.** The writes of a return and of a stop
//!   come before the transaction that ends the stage execution (ORCH-10,
//!   ORCH-11). Their results are committed with the row as the store holds
//!   it, so that the row keeps the stage of the failed gate, its candidate
//!   and its counters until that transaction moves them, with what the
//!   writes changed of it, a hit in the text of the status comment among
//!   them ([`Pass::held`]).
//! - **The status comment.** What it says is the caller's: a [`Pass`] names
//!   the report that the comment takes as its last error (5.4, ORCH-10,
//!   ORCH-11).
//!
//! - **The class.** Each write names its run and its priority to the
//!   gateway ([`scope`], GH-15), and the adapter says whether it creates
//!   content (GH-16). Nothing in M1 reads either: the writes are made in the
//!   order above.
//!
//! A Transient failure that the retries of GH-14 did not end reaches no
//! engine (8.6): it ends the command with no result, and the next `sf run`
//! starts the stage over.

use std::collections::VecDeque;

use factory_core::engine::{
    self, Clock, Effect, EffectId, Event, PublicState, RunId, Stage, State, Write, WriteOutcome,
};
use factory_github::app::{App, Repository};
use factory_github::gateway::{Priority, Scope};
use factory_github::reads::work_branch;
use factory_store::{NewEvent, RunRow, RunWrite, SqliteStore, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::Context;
use super::{WriteStop, Written, checks, ci, observe, publish, ready, run_id_text, status};
use crate::failpoint;

/// What makes the external writes of one `sf run`, and commits their
/// results (ORCH-7).
pub(super) struct Executor<'a> {
    pub(super) app: &'a App,
    pub(super) store: &'a SqliteStore,
    pub(super) repository: &'a Repository,
    pub(super) clock: &'a dyn Clock,
    /// What the writes of a stage after the claim read of the host: the run
    /// directory, git and the policy. The claim and the read of ORCH-9 have
    /// none.
    pub(super) host: Option<&'a Context<'a>>,
}

/// What a write of the status comment says of the run (5.4).
#[derive(Default)]
pub(super) struct Says {
    /// The report of a return or a stop, as the last error (ORCH-10,
    /// ORCH-11).
    pub(super) last_error: Option<String>,
    /// That the final comment of `done` records a merged head that the
    /// factory did not push (7.7).
    pub(super) foreign_merge: bool,
}

/// What a write of the status comment says, for the run of the row whose
/// engine is the run, after the writes of the pass that were made before it:
/// what stopped the run, where one of them failed, and what each came to.
pub(super) type Report<'p> =
    &'p dyn Fn(&RunRow, &engine::Run, Option<&WriteStop>, &[Entry]) -> Result<Says, String>;

/// Whether the pass makes a write, for the run whose engine is the run.
pub(super) type Makes<'p> = &'p dyn Fn(&engine::Run, &Write) -> bool;

/// What the executor is told of the writes that one step of the engine
/// asked for.
#[derive(Default)]
pub(super) struct Pass<'p> {
    /// Whether an earlier `sf run` may have made the first writes of the
    /// run: the attempt of the create was on the row when this one started
    /// (8.2, ORCH-7).
    pub(super) replay: bool,
    /// What a write of the status comment says. Without it the comment
    /// shows where the run stands, with no last error.
    pub(super) report: Option<Report<'p>>,
    /// Which writes the pass makes. Where it says no, the pass ends there,
    /// and that write and every one after it are left to the stage that
    /// goes on (ORCH-8). Without it the pass makes every write.
    pub(super) makes: Option<Makes<'p>>,
    /// That the writes end a stage execution, whose transaction moves the
    /// row (ORCH-10, ORCH-11): each result is committed with the row as the
    /// store holds it, and the caller commits what the writes and the stage
    /// execution changed of it in that transaction. A `sf run` that is cut
    /// off between the two starts the stage over (ORCH-8).
    pub(super) held: bool,
    /// That GitHub does not give the App the run's pull request (D-63): the
    /// close of it is left, and taken as made.
    pub(super) unreadable: bool,
}

/// What a write came to, as its result event holds it.
pub(super) struct Entry {
    pub(super) effect: EffectId,
    pub(super) write: Write,
    pub(super) outcome: WriteOutcome,
    /// What the write says of itself.
    pub(super) detail: Value,
}

impl Entry {
    /// The detail of the result event (ORCH-3): the effect id, the write
    /// and its outcome, with what the write says of itself.
    pub(super) fn json(&self) -> Value {
        let mut detail = json!({
            "effect": self.effect.seq,
            "write": self.write.name(),
            "outcome": self.outcome.name(),
        });
        if let (Value::Object(detail), Value::Object(more)) = (&mut detail, &self.detail) {
            detail.extend(more.clone());
        }
        detail
    }
}

/// Where a run stands once the executor has made the writes that it was
/// given, and those that the engine asked for on their results.
pub(super) struct Made {
    pub(super) state: State,
    /// What stopped the run, where a write failed: the first that did, since
    /// a write of the status comment that fails after it keeps it (ORCH-11).
    pub(super) stop: Option<WriteStop>,
    /// What each write came to, in the order in which they were made.
    pub(super) written: Vec<Entry>,
    /// Every effect that is no write made by the pass, in order: the start
    /// of a stage execution, and the writes that the pass left.
    pub(super) others: Vec<Effect>,
}

impl<'a> Executor<'a> {
    /// The executor of a `sf run` that runs stages with `context`.
    pub(super) fn of(context: &'a Context<'a>) -> Self {
        Self {
            app: context.app,
            store: context.store,
            repository: context.repository,
            clock: context.clock,
            host: Some(context),
        }
    }

    /// Makes each write of `effects` for the run of `row`, whose engine is
    /// `state`, in its order, and commits the result of each with the row
    /// (ORCH-3, ORCH-7), until the engine asks for none.
    ///
    /// # Errors
    ///
    /// What failed on the host or in the store, or a failure of GitHub or
    /// of the push that is no Deterministic one (8.6). The row then keeps
    /// its stage, which the next `sf run` starts over.
    pub(super) async fn execute(
        &self,
        row: &mut RunRow,
        mut state: State,
        effects: Vec<Effect>,
        pass: Pass<'_>,
    ) -> Result<Made, String> {
        let lost = || "the engine lost the run of a write".to_owned();
        // ORCH-10: the row as the store holds it, which the writes that end
        // a stage execution leave at its stage.
        let held = if pass.held {
            Some(
                self.store
                    .run(row.id)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("the store has no run {}", run_id_text(row.id)))?,
            )
        } else {
            None
        };
        let mut pending: VecDeque<Effect> = effects.into();
        let mut stop = None;
        let mut entries = Vec::new();
        let mut others = Vec::new();
        while let Some(effect) = pending.pop_front() {
            let Effect::Write { id, write } = effect else {
                others.push(effect);
                continue;
            };
            let run = state.runs.get(&row.id).cloned().ok_or_else(lost)?;
            if let Some(makes) = pass.makes
                && !makes(&run, &write)
            {
                others.push(Effect::Write { id, write });
                others.extend(pending);
                break;
            }
            let written = self
                .make(row, &run, &write, &pass, (stop.as_ref(), &entries))
                .await?;
            let (next, more) = engine::step(
                state,
                Event::WriteCompleted {
                    effect: id,
                    outcome: written.outcome,
                },
            );
            state = next;
            pending.extend(more);
            if matches!(write, Write::CreateBranch { .. })
                && written.outcome == WriteOutcome::Succeeded
            {
                // The row records the work branch once the run holds its
                // ref, so that a cancel of the run is known to leave it
                // (8.2).
                row.branch = Some(work_branch(row.issue.number));
            }
            let run = state.runs.get(&row.id).ok_or_else(lost)?;
            row.stage = run.stage;
            row.status = run.status;
            row.engine = factory_store::EngineRun::of(run);
            row.attempt = run.attempt;
            row.rounds = run.rounds;
            let entry = Entry {
                effect: id,
                write,
                outcome: written.outcome,
                detail: written.detail,
            };
            self.commit(
                held.as_ref().unwrap_or(row),
                "write_completed",
                &entry.json(),
            )?;
            // Each result is committed before the next write is made: after
            // the last of `ready` the row is at `human_review`, and its
            // status comment follows (GH-4).
            // The result of a write that ends a stage execution has a
            // failpoint of its own (19.4).
            let end = if held.is_some() { "at-end-" } else { "" };
            failpoint::hit(&format!("committed-{end}{}", entry.write.name()));
            if stop.is_none() {
                stop = written.stop;
            }
            entries.push(entry);
        }
        Ok(Made {
            state,
            stop,
            written: entries,
            others,
        })
    }

    /// Makes `write` under its key of 8.5, for the run of `row` whose engine
    /// is `run`, after the writes of the pass that came to `written`, the
    /// first failure among which is `stop`.
    async fn make(
        &self,
        row: &mut RunRow,
        run: &engine::Run,
        write: &Write,
        pass: &Pass<'_>,
        (stop, written): (Option<&WriteStop>, &[Entry]),
    ) -> Result<Written, String> {
        let scope = scope(row.id, run.stage, write);
        let observed = || observe::Writing {
            app: self.app,
            repository: self.repository,
            scope,
        };
        match write {
            Write::CreateBranch { base_sha } => {
                self.create_branch(row, base_sha, pass.replay, scope).await
            }
            Write::SetState(PublicState::InProgress) => self.set_in_progress(row, scope).await,
            Write::Push { candidate } => publish::push(self.host()?, row, candidate).await,
            // At `ready` the body is the manifest of the head (7.3).
            Write::UpsertPullRequest if row.stage == Stage::Ready => {
                ready::write_manifest(self.host()?, row, scope).await
            }
            Write::UpsertPullRequest => publish::pull_request(self.host()?, row, scope).await,
            Write::ReportCheck { check, head } => {
                checks::report(self.host()?, row, *check, head, scope).await
            }
            Write::MarkReady => ready::mark_ready(self.host()?, row, scope).await,
            Write::SetState(PublicState::InReview) => {
                ready::in_review(self.host()?, row, scope).await
            }
            Write::RequestReview => ready::request_review(self.host()?, row, scope).await,
            // ORCH-10, step 2: the label of a return after a publish (7.2).
            Write::LeaveReview => ci::leave_review(self.host()?, row, scope).await,
            Write::RemoveReady => observed().remove_ready(row).await,
            Write::RemoveState => observed().remove_state(row).await,
            Write::ClosePullRequest if pass.unreadable => {
                // D-63: GitHub gives the App no pull request to close.
                Ok(Written::succeeded(json!({
                    "pull_request": row.pull_request,
                    "unreadable": true,
                })))
            }
            Write::ClosePullRequest => observed().close(row).await,
            Write::CloseIssue => observed().close_issue(row).await,
            Write::DeleteBranch => observed().delete_branch(row).await,
            // Step 5 of 8.2, and the marker of a stage or the report of a
            // return or a stop as the last error (5.4, ORCH-10, ORCH-11).
            Write::CreateStatusComment | Write::UpdateStatusComment => {
                let says = match pass.report {
                    Some(report) => report(row, run, stop, written)?,
                    None => Says::default(),
                };
                status::write_comment(
                    self.app,
                    self.repository,
                    row,
                    run,
                    write,
                    scope,
                    (says.last_error.as_deref(), pass.replay, says.foreign_merge),
                )
                .await
            }
            other => Err(format!(
                "the engine asked for {other:?} at the stage `{}`, which this build does not \
                 make",
                row.stage.name()
            )),
        }
    }

    /// What the writes of a stage after the claim read of the host.
    fn host(&self) -> Result<&'a Context<'a>, String> {
        self.host.ok_or_else(|| {
            "the engine asked for a write of a stage, and this `sf run` runs none".to_owned()
        })
    }

    /// Commits an event of `kind` with `detail`, and the row, in one
    /// transaction (ORCH-3).
    fn commit(&self, row: &RunRow, kind: &str, detail: &Value) -> Result<(), String> {
        self.store
            .commit(
                Transition::event(NewEvent {
                    run: row.id,
                    at: self.clock.now(),
                    kind: kind.to_owned(),
                    detail: detail.to_string(),
                })
                .with_run(RunWrite::Update(row.clone())),
            )
            .map_err(|error| error.to_string())
    }
}

/// The run of `write` and its priority (GH-15), for the run `run` at
/// `stage`: the writes of the claim and the merge first, then those of a
/// state transition, which are every other write of a run, the marker of
/// the status comment, its other edits, the labels, the pull request and
/// its review, its close and the writes of `done` among them, then the
/// check runs.
pub(super) fn scope(run: RunId, stage: Stage, write: &Write) -> Scope {
    let priority = match write {
        Write::ReportCheck { .. } => Priority::CheckRun,
        Write::Merge { .. } => Priority::ClaimMerge,
        Write::CreateBranch { .. }
        | Write::SetState(PublicState::InProgress)
        | Write::CreateStatusComment
            if stage == Stage::Claim =>
        {
            Priority::ClaimMerge
        }
        _ => Priority::Transition,
    };
    Scope::of(run, priority)
}

#[cfg(test)]
mod tests {
    use factory_core::engine::{PublicState, RunId, Sha, Stage, Write};
    use factory_github::gateway::Priority;

    use super::scope;

    const RUN: RunId = RunId(7);

    fn priority(stage: Stage, write: &Write) -> Priority {
        let scope = scope(RUN, stage, write);
        assert_eq!(scope.run, Some(RUN));
        scope.priority
    }

    /// GH-15: the writes of the claim and the merge first, the check runs
    /// last, and every other write of a run between.
    #[test]
    fn each_write_has_the_priority_of_gh_15() {
        let sha = Sha("0".repeat(40));
        let claim = [
            Write::CreateBranch {
                base_sha: sha.clone(),
            },
            Write::SetState(PublicState::InProgress),
            Write::CreateStatusComment,
        ];
        for write in &claim {
            assert_eq!(priority(Stage::Claim, write), Priority::ClaimMerge);
        }
        assert_eq!(
            priority(Stage::Merge, &Write::Merge { head: sha.clone() }),
            Priority::ClaimMerge
        );
        let check = Write::ReportCheck {
            check: factory_core::engine::FactoryCheck::Verify,
            head: sha.clone(),
        };
        assert_eq!(priority(Stage::Publish, &check), Priority::CheckRun);
        let transitions = [
            (Stage::Implement, Write::SetState(PublicState::InProgress)),
            (Stage::Implement, Write::UpdateStatusComment),
            (Stage::Publish, Write::Push { candidate: sha }),
            (Stage::Publish, Write::UpsertPullRequest),
            (Stage::Ready, Write::MarkReady),
            (Stage::Ready, Write::SetState(PublicState::InReview)),
            (Stage::Ready, Write::RequestReview),
            (Stage::Ci, Write::LeaveReview),
            (Stage::Review, Write::RemoveReady),
            (Stage::Review, Write::RemoveState),
            (Stage::Review, Write::ClosePullRequest),
            (Stage::Done, Write::CloseIssue),
            (Stage::Done, Write::DeleteBranch),
        ];
        for (stage, write) in &transitions {
            assert_eq!(priority(*stage, write), Priority::Transition, "{write:?}");
        }
    }
}
