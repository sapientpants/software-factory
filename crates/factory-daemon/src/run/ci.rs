//! The `ci` wait of `sf run` (ORCH-12, VAL-8): `sf run` stays in the
//! foreground while the run waits for its required checks on the head that
//! the factory last pushed.
//!
//! - **The checks.** Those of VAL-8, of the operator configuration and of
//!   the policy at `policy_sha`, as [`factory_core::ci`] reads them. Where
//!   the list is empty, no check would gate the pull request: `sf run` waits
//!   for none, reports it and ends, and the run keeps `ci`.
//! - **A poll.** Every 30 s *(tunable)*, the interval of GH-18, `sf run`
//!   makes the read of ORCH-9, as its module `observe` does at the start, and
//!   then reads the check runs of the head. A row of 7.7 that ends the run or
//!   stops it ends the wait with it.
//! - **The end.** The wait ends `[ci] timeout_secs` after the push of the
//!   head or after the start of this `sf run`, whichever is later: a `sf
//!   run` that starts on a run at `ci` waits once more. A head that this `sf
//!   run` pushed was pushed at the end of its `publish`, which follows the
//!   push by the write of the pull request; one that an earlier `sf run`
//!   pushed was pushed before this one started, and no time of a push is
//!   kept on the row. A poll is made at the end too.
//! - **The answer.** Every required check satisfied: [`engine::step`] moves
//!   the run to `ready`, whose status comment is written before the
//!   transaction that commits the row, and the run rests there, since the
//!   writes of `ready` are not built yet. A check still missing at the end:
//!   the run stops at `ci`, with the report in the status comment as its last
//!   error (ORCH-11), and the next `sf run` waits again. A red check: the
//!   return of ORCH-10 is not built yet, so `sf run` reports the check and
//!   ends, with nothing written to GitHub, and the run keeps `ci`.
//! - **A shutdown.** SIGINT or SIGTERM ends the wait as a kill would, since
//!   no activity is live: the run keeps `ci`, and the next `sf run` waits
//!   again (ORCH-8).

use std::time::{Duration, SystemTime};

use factory_core::ci::{self, CheckState};
use factory_core::config::RequiredCheck;
use factory_core::engine::{self, CiConclusion, Event, Rest, RunId, Stage, State, Stop};
use factory_git::Oid;
use factory_store::{NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::{Context, RunDir};
use super::{Outcome, Wait, at_commit, engine_config, engine_run, status, stored_run};

/// The interval of the polls *(tunable)*, the one of GH-18.
pub(super) const POLL: Duration = Duration::from_secs(30);

/// Waits at `ci` for the run `run`, whose pull request `published`
/// reports, with `pushed` the time at which this `sf run` pushed its head,
/// where it did.
///
/// # Errors
///
/// What failed on the host or the store, or a read of GitHub that met a
/// failure that the retries of GH-14 did not end (8.6): the run keeps `ci`,
/// and the next `sf run` waits again.
pub(super) async fn wait(
    context: &Context<'_>,
    run: RunId,
    pushed: Option<SystemTime>,
    published: Outcome,
) -> Result<Outcome, String> {
    tokio::select! {
        biased;
        () = context.shutdown.cancelled() => Ok(Outcome::Interrupted {
            run: Some(run),
            stage: Some(Stage::Ci),
            seq: None,
        }),
        outcome = polls(context, run, pushed, published) => outcome,
    }
}

/// The polls of the wait, to its end.
async fn polls(
    context: &Context<'_>,
    run: RunId,
    pushed: Option<SystemTime>,
    published: Outcome,
) -> Result<Outcome, String> {
    let (row, _) = stored_run(context.store, run)?;
    let (required, timeout_secs) = required(context, &row).await?;
    // VAL-8: a list that is empty gates nothing.
    if required.is_empty() {
        return Err(format!(
            "the operator configuration lists no `required_checks` of {}, and the policy \
             adds none, so no check would gate its pull request (VAL-8). The run keeps the \
             stage `ci`: name the checks, and run `sf run` again, which waits again",
            context.repository
        ));
    }
    let head = row
        .pushed_head
        .clone()
        .ok_or("the run stands at `ci` with no pushed head on its row (ORCH-6)")?;
    let from = pushed.map_or(context.started, |pushed| pushed.max(context.started));
    let deadline = from + Duration::from_secs(timeout_secs);
    let settling = context.settling();
    let mut polls = 0;
    loop {
        // ORCH-9 on each poll.
        if let Some(ended) = settling.settle(run).await? {
            return Ok(ended);
        }
        polls += 1;
        let seen = context
            .app
            .check_runs(context.repository, &head)
            .await
            .map_err(|error| {
                format!(
                    "the check runs of {} cannot be read: {error}. The run keeps the stage \
                     `ci`, and the next `sf run` waits again (ORCH-12)",
                    head.0
                )
            })?;
        let states = ci::states(&required, &seen);
        let now = context.timer.wall();
        if let Some(conclusion) = ci::conclusion(&states, now >= deadline) {
            let wait = Wait {
                head,
                checks: states,
                ended: conclusion,
                timeout_secs,
                polls,
            };
            return concluded(context, run, wait, published).await;
        }
        let left = deadline.duration_since(now).unwrap_or_default();
        context.timer.sleep(POLL.min(left)).await;
    }
}

/// The required checks of the run of `row`, and the seconds of its wait: the
/// operator's list of the repository with the policy's, and the policy's
/// `[ci] timeout_secs`, of the policy at `policy_sha` (VAL-8, 8.2).
async fn required(
    context: &Context<'_>,
    row: &RunRow,
) -> Result<(Vec<RequiredCheck>, u64), String> {
    let host_git = RunDir::new(context.config.data_dir.as_path(), row.id).host_git();
    let commit = Oid::parse(&row.policy_sha.0).map_err(|error| error.to_string())?;
    let governing = at_commit::read(context.sessions.git, &host_git, &commit).await?;
    let name = context.repository.to_string();
    let operator = context
        .config
        .repositories
        .iter()
        .find(|repository| repository.name == name)
        .map(|repository| repository.required_checks.as_slice())
        .unwrap_or_default();
    let ci = &governing.policy.ci;
    Ok((
        ci::required(operator, &ci.extra_required_checks),
        ci.timeout_secs.get(),
    ))
}

/// The end of the wait on `wait`, for the run `run` whose pull request
/// `published` reports.
async fn concluded(
    context: &Context<'_>,
    run: RunId,
    wait: Wait,
    published: Outcome,
) -> Result<Outcome, String> {
    let (mut row, next_seq) = stored_run(context.store, run)?;
    let mut state = State::new(engine_config());
    state.runs.insert(row.id, engine_run(&row, next_seq));
    let (state, effects) = engine::step(
        state,
        Event::ChecksConcluded {
            run,
            head: wait.head.clone(),
            conclusion: wait.ended,
        },
    );
    let stage = state
        .runs
        .get(&run)
        .map(|run| run.stage)
        .ok_or("the engine lost the run of the wait")?;
    row.stage = stage;
    let detail = json!({
        "conclusion": conclusion_name(wait.ended),
        "head": wait.head.0,
        "checks": checks_json(&wait.checks),
        "timeout_secs": wait.timeout_secs,
        "polls": wait.polls,
    });
    let outcome = with_wait(published, row.stage, wait);
    let (outcome, written, state) = match outcome {
        // GH-4: the status comment shows `ready`.
        Outcome::Published { .. } if row.stage == Stage::Ready => {
            let shown = status::show(context, &mut row, state, effects).await?;
            let stopped = shown.stop.clone();
            let outcome = match stopped {
                Some(stop) => Outcome::Stopped {
                    run,
                    stage: row.stage,
                    status: row.status,
                    stop,
                },
                None => outcome,
            };
            (outcome, Value::from(shown.detail), shown.state)
        }
        // ORCH-11: a check missing at the end, with the report of the stop
        // as the last error. A red check asks for no write.
        outcome => {
            let (shown, outcome) =
                status::report(context, &mut row, state, effects, outcome).await?;
            (outcome, Value::from(shown.detail), shown.state)
        }
    };
    let now = state
        .runs
        .get(&run)
        .ok_or("the engine lost the run of the wait")?;
    row.stage = now.stage;
    row.status = now.status;
    let mut detail = detail;
    detail["writes"] = written;
    detail["rest"] = json!(match now.rest {
        Some(Rest::Ready) => "ready",
        Some(Rest::Stopped(Stop::ChecksMissing)) => "checks_missing",
        Some(Rest::Stopped(_)) => "stopped",
        _ => "waiting",
    });
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run,
                at: context.clock.now(),
                kind: "checks_concluded".to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    Ok(outcome)
}

/// `published` with the wait that ended at `stage`.
fn with_wait(published: Outcome, stage: Stage, wait: Wait) -> Outcome {
    match published {
        Outcome::Published {
            run,
            published,
            verified,
            ..
        } => Outcome::Published {
            run,
            stage,
            published,
            verified,
            wait: Some(wait),
        },
        other => other,
    }
}

/// The name of a conclusion, as the journal and the report give it.
pub(super) const fn conclusion_name(conclusion: CiConclusion) -> &'static str {
    match conclusion {
        CiConclusion::Green => "satisfied",
        CiConclusion::Red => "red",
        CiConclusion::Missing => "missing",
    }
}

/// Where a required check stands, as the report gives it.
pub(super) fn state_text(state: &CheckState) -> String {
    match state {
        CheckState::Satisfied(conclusion) => format!("satisfied, `{conclusion}`"),
        CheckState::Red(conclusion) => format!("red, `{conclusion}`"),
        CheckState::Pending(status) => format!("not concluded, `{status}`"),
        CheckState::Missing => "missing".to_owned(),
    }
}

/// The checks as data.
pub(super) fn checks_json(checks: &[(RequiredCheck, CheckState)]) -> Value {
    checks
        .iter()
        .map(|(check, state)| {
            let (state, value) = match state {
                CheckState::Satisfied(conclusion) => ("satisfied", Some(conclusion)),
                CheckState::Red(conclusion) => ("red", Some(conclusion)),
                CheckState::Pending(status) => ("pending", Some(status)),
                CheckState::Missing => ("missing", None),
            };
            json!({ "name": check.name, "app_id": check.app_id, "state": state, "detail": value })
        })
        .collect()
}
