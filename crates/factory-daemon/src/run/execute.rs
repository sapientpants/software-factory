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
//!   (GH-13).
//! - **The result.** The result of each write is one event
//!   `write_completed`, which holds its effect id, committed with the row in
//!   one transaction before the next write is made. The row takes from the
//!   engine where the run stands after the result, so it leaves a stage that
//!   writes only when every write of that stage has its result (ORCH-7).
//!
//! A Transient failure that the retries of GH-14 did not end reaches no
//! engine (8.6): it ends the command with no result, and the next `sf run`
//! starts the stage over.

use std::collections::VecDeque;

use factory_core::engine::{self, Clock, Effect, Event, PublicState, State, Write, WriteOutcome};
use factory_github::app::{App, Repository};
use factory_github::reads::work_branch;
use factory_store::{NewEvent, RunRow, RunWrite, SqliteStore, Store as _, Transition};
use serde_json::{Value, json};

use super::{WriteStop, Written, status};
use crate::failpoint;

/// What makes the external writes of one `sf run`, and commits their
/// results (ORCH-7).
pub(super) struct Executor<'a> {
    pub(super) app: &'a App,
    pub(super) store: &'a SqliteStore,
    pub(super) repository: &'a Repository,
    pub(super) clock: &'a dyn Clock,
}

/// What the executor is told of the writes that one step of the engine
/// asked for.
pub(super) struct Pass {
    /// Whether an earlier `sf run` may have made the first writes of the
    /// run: the attempt of the create was on the row when this one started
    /// (8.2, ORCH-7).
    pub(super) replay: bool,
}

/// Where a run stands once the executor has made the writes that it was
/// given, and those that the engine asked for on their results.
pub(super) struct Made {
    pub(super) state: State,
    /// What stopped the run, where a write failed: the first that did, since
    /// a write of the status comment that fails after it keeps it (ORCH-11).
    pub(super) stop: Option<WriteStop>,
}

impl Executor<'_> {
    /// Makes each write of `effects` for the run of `row`, whose engine is
    /// `state`, in its order, and commits the result of each with the row
    /// (ORCH-3, ORCH-7), until the engine asks for none.
    ///
    /// # Errors
    ///
    /// What failed on the host or in the store, or a failure of GitHub that
    /// is no Deterministic one (8.6). The row then keeps its stage, which
    /// the next `sf run` starts over.
    pub(super) async fn execute(
        &self,
        row: &mut RunRow,
        mut state: State,
        effects: Vec<Effect>,
        pass: Pass,
    ) -> Result<Made, String> {
        let lost = || "the engine lost the run of a write".to_owned();
        let mut pending: VecDeque<Effect> = effects.into();
        let mut stop = None;
        while let Some(effect) = pending.pop_front() {
            let Effect::Write { id, write } = effect else {
                continue;
            };
            let run = state.runs.get(&row.id).cloned().ok_or_else(lost)?;
            let written = self.make(row, &run, &write, &pass).await?;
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
            let mut detail = json!({
                "effect": id.seq,
                "write": write.name(),
                "outcome": written.outcome.name(),
            });
            if let (Value::Object(detail), Value::Object(more)) = (&mut detail, written.detail) {
                detail.extend(more);
            }
            self.commit(row, "write_completed", &detail)?;
            // Each result is committed before the next write is made.
            failpoint::hit(&format!("committed-{}", write.name()));
            if stop.is_none() {
                stop = written.stop;
            }
        }
        Ok(Made { state, stop })
    }

    /// Makes `write` under its key of 8.5, for the run of `row` whose engine
    /// is `run`.
    async fn make(
        &self,
        row: &mut RunRow,
        run: &engine::Run,
        write: &Write,
        pass: &Pass,
    ) -> Result<Written, String> {
        match write {
            Write::CreateBranch { base_sha } => {
                self.create_branch(row, base_sha, pass.replay).await
            }
            Write::SetState(PublicState::InProgress) => self.set_in_progress(row).await,
            // Step 5 of 8.2.
            Write::CreateStatusComment => {
                status::write_comment(
                    self.app,
                    self.repository,
                    row,
                    run,
                    write,
                    (None, pass.replay, false),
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
