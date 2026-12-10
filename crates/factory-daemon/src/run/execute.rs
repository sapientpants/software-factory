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
//! - **The status comment.** What it says is the caller's: a [`Pass`] names
//!   the report that the comment takes as its last error where a write
//!   before it stopped the run (5.4, ORCH-11).
//!
//! A Transient failure that the retries of GH-14 did not end reaches no
//! engine (8.6): it ends the command with no result, and the next `sf run`
//! starts the stage over.

use std::collections::VecDeque;

use factory_core::engine::{
    self, Clock, Effect, EffectId, Event, PublicState, Stage, State, Write, WriteOutcome,
};
use factory_github::app::{App, Repository};
use factory_github::reads::work_branch;
use factory_store::{NewEvent, RunRow, RunWrite, SqliteStore, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::Context;
use super::{WriteStop, Written, checks, publish, ready, status};
use crate::failpoint;

/// What makes the external writes of one `sf run`, and commits their
/// results (ORCH-7).
pub(super) struct Executor<'a> {
    pub(super) app: &'a App,
    pub(super) store: &'a SqliteStore,
    pub(super) repository: &'a Repository,
    pub(super) clock: &'a dyn Clock,
    /// What the writes of a stage after the claim read of the host: the run
    /// directory, git and the policy. The claim has none.
    pub(super) host: Option<&'a Context<'a>>,
}

/// What a write of the status comment says of the run (5.4).
pub(super) enum Says {
    /// Where the run stands, and no last error.
    Stands,
    /// Where the run stands, with this report as its last error (ORCH-10,
    /// ORCH-11).
    LastError(String),
}

/// What a write of the status comment says, for the run of the row whose
/// engine is the run, after the writes of the pass that were made before it:
/// what stopped the run, where one of them failed, and what each came to.
pub(super) type Report<'p> =
    &'p dyn Fn(&RunRow, &engine::Run, Option<&WriteStop>, &[Entry]) -> Result<Says, String>;

/// What the executor is told of the writes that one step of the engine
/// asked for.
#[derive(Default)]
pub(super) struct Pass<'p> {
    /// Whether an earlier `sf run` may have made the first writes of the
    /// run: the attempt of the create was on the row when this one started
    /// (8.2, ORCH-7).
    pub(super) replay: bool,
    /// What a write of the status comment says. Without it the comment
    /// shows where the run stands.
    pub(super) report: Option<Report<'p>>,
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
    fn json(&self) -> Value {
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
        let mut pending: VecDeque<Effect> = effects.into();
        let mut stop = None;
        let mut entries = Vec::new();
        while let Some(effect) = pending.pop_front() {
            let Effect::Write { id, write } = effect else {
                continue;
            };
            let run = state.runs.get(&row.id).cloned().ok_or_else(lost)?;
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
            row.attempt = run.attempt;
            row.rounds = run.rounds;
            let entry = Entry {
                effect: id,
                write,
                outcome: written.outcome,
                detail: written.detail,
            };
            self.commit(row, "write_completed", &entry.json())?;
            // Each result is committed before the next write is made: after
            // the last of `ready` the row is at `human_review`, and its
            // status comment follows (GH-4).
            failpoint::hit(&format!("committed-{}", entry.write.name()));
            if stop.is_none() {
                stop = written.stop;
            }
            entries.push(entry);
        }
        Ok(Made {
            state,
            stop,
            written: entries,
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
        match write {
            Write::CreateBranch { base_sha } => {
                self.create_branch(row, base_sha, pass.replay).await
            }
            Write::SetState(PublicState::InProgress) => self.set_in_progress(row).await,
            Write::Push { candidate } => publish::push(self.host()?, row, candidate).await,
            // At `ready` the body is the manifest of the head (7.3).
            Write::UpsertPullRequest if row.stage == Stage::Ready => {
                ready::write_manifest(self.host()?, row).await
            }
            Write::UpsertPullRequest => publish::pull_request(self.host()?, row).await,
            Write::ReportCheck { check, head } => {
                checks::report(self.host()?, row, *check, head).await
            }
            Write::MarkReady => ready::mark_ready(self.host()?, row).await,
            Write::SetState(PublicState::InReview) => ready::in_review(self.host()?, row).await,
            Write::RequestReview => ready::request_review(self.host()?, row).await,
            // Step 5 of 8.2, and the marker of a stage or the report of a
            // stop as the last error (5.4, ORCH-11).
            Write::CreateStatusComment | Write::UpdateStatusComment => {
                let says = match pass.report {
                    Some(report) => report(row, run, stop, written)?,
                    None => Says::Stands,
                };
                let last_error = match &says {
                    Says::Stands => None,
                    Says::LastError(report) => Some(report.as_str()),
                };
                status::write_comment(
                    self.app,
                    self.repository,
                    row,
                    run,
                    write,
                    (last_error, pass.replay, false),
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
