//! How the daemon makes the requests of `sf cancel` and `sf retry`, which
//! the control API handed it (CLI-4), at the start of each tick, before the
//! reconcile reads the runs.
//!
//! - **A run whose drive is under way.** The request cut the drive, and the
//!   daemon makes the request once it has landed: the stage execution under
//!   way ended through the stop sequence as `interrupted`, and the run kept
//!   its stage (ORCH-8). The landing ends the wait between two ticks.
//! - **A cancel.** The daemon applies `state:triage` to the issue, after a
//!   read of its labels (8.5), and journals it as `cancel_requested`.
//!   The read of ORCH-9 then finds the label, in this tick, and cancels the
//!   run as it cancels one that a human labelled (7.7): the pull request
//!   closed, the state label that the run set removed, and the final status
//!   comment, whose marker is `cancelled`, with the `cancel` of the journal.
//!   A daemon killed after the label finds it on its next read, and cancels
//!   the run as well, and so does the next start for a run whose step
//!   panicked, which this daemon reads no more (ORCH-5). A run at `claim`
//!   takes the cancel once its claim is complete, since step 4 of 8.2 would
//!   take the label off again; the wait is logged once. A cancel whose label
//!   cannot be applied is tried again on the next tick, and journalled once
//!   it is made.
//! - **A retry.** One transaction journals `retry`, with what it cleared,
//!   and writes the row: the rest that ORCH-10 or ORCH-11 left is gone, the
//!   counts of restarts and of abandoned stage executions of the stage are 0
//!   (8.6), and at `ci` the end of the wait is gone, so that the wait starts
//!   again (8.2). No other counter changes: the rounds, `size_strikes` and
//!   the failures of a backoff stay. The run is then read as ORCH-9 says, in
//!   this tick, and the dispatch drives it at the start of its stage, as a
//!   new stage execution (ORCH-8), unless the read stops it again.
//! - **What changed meanwhile.** A request for a run that is terminal by the
//!   time the daemon takes it is dropped, as is a retry that the run no
//!   longer takes; each is logged. A cancel follows a retry of the same run
//!   and takes its place.

use std::collections::HashSet;

use factory_core::engine::{RunId, Stage};
use factory_store::{NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::json;

use super::{Dispatch, Ticks};
use crate::asks::{Ask, Turn, retry_refused, turn};
use crate::run::run_id_text;

impl Ticks {
    /// Takes the requests that the control API handed since the last tick,
    /// and makes each that can be made now, of the non-terminal `runs` of the
    /// store; one for a run in `flying` waits for its drive to land.
    pub(super) async fn take_asks(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        runs: &[RunRow],
        flying: &HashSet<RunId>,
    ) {
        for (run, ask) in dispatch.asks.take() {
            // A cancel takes the place of a retry, and stays.
            if self.asked.get(&run) != Some(&Ask::Cancel) {
                self.asked.insert(run, ask);
            }
        }
        let log = dispatch.log;
        let pending: Vec<(RunId, Ask)> = self.asked.drain().collect();
        for (run, ask) in pending {
            let Some(row) = runs.iter().find(|row| row.id == run) else {
                log(&format!(
                    "sf daemon: run {} is terminal, so the {} that `{}` asked of it is dropped \
                     (CLI-4)",
                    run_id_text(run),
                    ask.name(),
                    ask.command(),
                ));
                continue;
            };
            match (turn(row, ask, flying.contains(&run)), ask) {
                // Its drive lands first: cut again, where it started after
                // the request.
                (Turn::Landing, _) => {
                    dispatch.asks.cut(run, ask);
                    self.asked.insert(run, ask);
                }
                (Turn::Claiming, _) => {
                    if self.claim_waits.insert(run) {
                        log(&format!(
                            "sf daemon: run {} of {} stands at the stage `claim`, so the cancel \
                             that `sf cancel` asked for waits until its claim is complete (8.2, \
                             CLI-4)",
                            run_id_text(run),
                            dispatch.target(row),
                        ));
                    }
                    self.asked.insert(run, ask);
                }
                (Turn::Now, Ask::Cancel) => self.cancel(dispatch, row).await,
                (Turn::Now, Ask::Retry) => self.retry(dispatch, row),
            }
        }
    }

    /// The cancel of the run of `row`, as the module says.
    async fn cancel(&mut self, dispatch: &Dispatch<'_, '_>, row: &RunRow) {
        let (run, log) = (row.id, dispatch.log);
        let target = dispatch.target(row);
        let labelled = dispatch.driver.triage(run).await.and_then(|added| {
            dispatch
                .store
                .commit(Transition::event(NewEvent {
                    run,
                    at: dispatch.clock.now(),
                    kind: "cancel_requested".to_owned(),
                    detail: json!({
                        "command": Ask::Cancel.command(),
                        "stage": row.stage.name(),
                        "label_added": added,
                    })
                    .to_string(),
                }))
                .map(|()| added)
                .map_err(|error| error.to_string())
        });
        match labelled {
            Ok(added) => {
                let how = if added {
                    "applies `state:triage` to the issue"
                } else {
                    "finds `state:triage` on the issue"
                };
                let when = if self.panicked.contains(&run) {
                    "the next start of the daemon reads the run and cancels it, since its step \
                     panicked (ORCH-5)"
                } else {
                    "the read of ORCH-9 cancels the run as one that a human labelled"
                };
                log(&format!(
                    "sf daemon: run {} of {target}: `sf cancel` asked for its cancel, so the \
                     daemon {how}, and {when} (CLI-4, 7.7)",
                    run_id_text(run),
                ));
                self.claim_waits.remove(&run);
                self.cancelling.insert(run);
                self.unread.insert(run);
                self.reported.remove(&run);
            }
            Err(error) => {
                log(&format!(
                    "sf daemon: the cancel of run {} of {target} that `sf cancel` asked for is \
                     not made on this tick, and the next tries again: {error} (CLI-4)",
                    run_id_text(run),
                ));
                self.asked.insert(run, Ask::Cancel);
            }
        }
    }

    /// The retry of the run of `row`, as the module says.
    fn retry(&mut self, dispatch: &Dispatch<'_, '_>, row: &RunRow) {
        let (run, log) = (row.id, dispatch.log);
        let target = dispatch.target(row);
        if let Some(why) = retry_refused(row) {
            log(&format!(
                "sf daemon: the retry that `sf retry` asked of run {} of {target} is dropped: \
                 {why} (CLI-4)",
                run_id_text(run),
            ));
            return;
        }
        let (retried, detail) = retried(row);
        let committed = dispatch.store.commit(
            Transition::event(NewEvent {
                run,
                at: dispatch.clock.now(),
                kind: "retry".to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(retried)),
        );
        match committed {
            Ok(()) => {
                log(&format!(
                    "sf daemon: run {} of {target}: `sf retry` starts the stage `{}` again, with \
                     its stall and poison counters cleared, once the read of ORCH-9 has found \
                     nothing that stops it (CLI-4)",
                    run_id_text(run),
                    row.stage.name(),
                ));
                self.reported.remove(&run);
                self.parked.remove(&run);
                self.unread.insert(run);
            }
            Err(error) => {
                log(&format!(
                    "sf daemon: the retry of run {} of {target} that `sf retry` asked for is not \
                     made on this tick, and the next tries again: {error} (CLI-4)",
                    run_id_text(run),
                ));
                self.asked.entry(run).or_insert(Ask::Retry);
            }
        }
    }
}

/// The row that the retry of the run of `row` writes, and the detail of its
/// `retry` in the journal (CLI-4, 8.6): the rest gone, the counts of
/// restarts and of abandoned stage executions 0, and at `ci` the end of the
/// wait gone; every other value as it was. The detail names the stage and
/// what was cleared.
fn retried(row: &RunRow) -> (RunRow, serde_json::Value) {
    let mut retried = row.clone();
    retried.engine.rest = None;
    retried.engine.restarts = 0;
    retried.engine.abandoned = 0;
    let deadline = row.deadline.filter(|_| row.stage == Stage::Ci);
    if deadline.is_some() {
        retried.deadline = None;
    }
    let detail = json!({
        "command": Ask::Retry.command(),
        "stage": row.stage.name(),
        "rest": row.engine.rest,
        "restarts": row.engine.restarts,
        "abandoned": row.engine.abandoned,
        "deadline": deadline.map(|at| at.0),
    });
    (retried, detail)
}

#[cfg(test)]
mod tests {
    use factory_core::engine::{
        Backoff, IssueKey, RepoId, Rest, Rounds, RunId, RunStatus, Sha, Stage, Stop, Timestamp,
    };
    use factory_store::{EngineRun, RunRow, StoredSnapshot, Usage};
    use serde_json::json;

    use super::retried;
    use crate::asks::{Ask, Turn, retry_refused, turn};

    fn row(stage: Stage) -> RunRow {
        RunRow {
            id: RunId(1),
            issue: IssueKey {
                repo: RepoId(1),
                number: 7,
            },
            claimed_at: Timestamp(0),
            stage,
            status: RunStatus::Active,
            attempt: 1,
            rounds: Rounds {
                verify: 2,
                ci: 1,
                ..Rounds::default()
            },
            deadline: Some(Timestamp(9)),
            branch: None,
            pull_request: None,
            status_comment: None,
            snapshot: StoredSnapshot {
                bytes: Vec::new(),
                snapshot_sha256: String::new(),
                title_body_sha256: String::new(),
            },
            base_sha: Sha("base".to_owned()),
            policy_sha: Sha("base".to_owned()),
            ref_attempted: true,
            candidate: None,
            captured_tree: None,
            pushed_head: None,
            feedback: None,
            hit: None,
            enforcement_mode: None,
            size_strikes: 1,
            review: None,
            engine: EngineRun {
                rest: Some(Rest::Stopped(Stop::SetupFailed)),
                restarts: 1,
                abandoned: 2,
                backoff: Some(Backoff {
                    failures: 3,
                    until: None,
                }),
                ..EngineRun::default()
            },
            spend: Usage::default(),
        }
    }

    /// CLI-4, 8.6: the stall and the poison counters and the rest are
    /// cleared, and no other counter moves: the rounds, `size_strikes` and
    /// the failures of the backoff stay.
    #[test]
    fn a_retry_clears_the_stall_and_poison_counters_and_no_other() {
        let before = row(Stage::Verify);
        let (after, detail) = retried(&before);
        assert_eq!(after.engine.rest, None);
        assert_eq!((after.engine.restarts, after.engine.abandoned), (0, 0));
        assert_eq!(after.rounds, before.rounds);
        assert_eq!(after.size_strikes, 1);
        assert_eq!(after.engine.backoff, before.engine.backoff);
        // Not at `ci`: the column is no wait of this stage, and stays.
        assert_eq!(after.deadline, Some(Timestamp(9)));
        let cleared = RunRow {
            engine: EngineRun {
                rest: None,
                restarts: 0,
                abandoned: 0,
                ..before.engine.clone()
            },
            ..before.clone()
        };
        assert_eq!(after, cleared);
        assert_eq!(
            detail,
            json!({
                "command": "sf retry",
                "stage": "verify",
                "rest": { "stopped": "setup_failed" },
                "restarts": 1,
                "abandoned": 2,
                "deadline": null,
            })
        );
    }

    /// CLI-4: the runs that take no retry, each with its reason, and those
    /// whose cancel waits.
    #[test]
    fn a_retry_is_refused_and_a_cancel_waits_as_cli_4_says() {
        let refused = |row: &RunRow| retry_refused(row).unwrap_or_default();
        let mut hit = row(Stage::Verify);
        hit.hit = Some("the blob at leak.txt".to_owned());
        assert!(refused(&hit).contains("SEC-13"), "{}", refused(&hit));
        let mut escalated = row(Stage::Implement);
        escalated.engine.escalation = Some(factory_core::engine::EscalationCategory::Clarification);
        assert!(refused(&escalated).contains("7.5.1"));
        assert!(refused(&row(Stage::Claim)).contains("`claim`"));
        assert!(refused(&row(Stage::HumanReview)).contains("`human_review`"));
        for stage in [Stage::Implement, Stage::Verify, Stage::Ci, Stage::Publish] {
            assert_eq!(retry_refused(&row(stage)), None, "{stage:?}");
            assert_eq!(
                turn(&row(stage), Ask::Cancel, false),
                Turn::Now,
                "{stage:?}"
            );
        }
        assert_eq!(turn(&row(Stage::Claim), Ask::Cancel, false), Turn::Claiming);
        assert_eq!(turn(&row(Stage::Claim), Ask::Retry, false), Turn::Now);
        assert_eq!(turn(&row(Stage::Claim), Ask::Cancel, true), Turn::Landing);
        assert_eq!(turn(&row(Stage::Verify), Ask::Retry, true), Turn::Landing);
    }

    /// 8.2: at `ci` the end of the wait goes, so that the wait starts again
    /// and arms a new one at its first poll.
    #[test]
    fn a_retry_at_ci_starts_the_wait_again() {
        let (after, detail) = retried(&row(Stage::Ci));
        assert_eq!(after.deadline, None);
        assert_eq!(detail["deadline"], 9);
    }
}
