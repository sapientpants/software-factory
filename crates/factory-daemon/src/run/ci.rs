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
//!   head (8.2): a deadline on the `runs` row, which the first poll arms
//!   and commits (ORCH-3). A head that the caller pushed was pushed at the
//!   end of its `publish`, which follows the push by the write of the pull
//!   request; where the caller did not push it, the deadline is armed from
//!   the caller's start. A daemon that starts during the wait ends it at the
//!   deadline on the row, and one that passed while no daemon ran ends it at
//!   the first poll. `sf run` waits to the later of that deadline and
//!   `[ci] timeout_secs` after its own start: a `sf run` that starts on a
//!   run at `ci` waits once more (ORCH-12). A poll is made at the end too.
//!   The wait's deadline ends with it, at `ready` and at a return.
//! - **The answer.** Every required check satisfied: [`engine::step`] moves
//!   the run to `ready`, and one transaction commits the event with the row
//!   at `ready` before any write of the stage is made. `sf run` then makes
//!   the writes of `ready`, as its module `ready` says, and the run enters
//!   `human_review`, where `sf run` ends (ORCH-12). A check still missing
//!   at the end: the run stops at `ci`, with the report in the status
//!   comment as its last error (ORCH-11), and the next `sf run` waits
//!   again. A red check returns the run to `implement` (ORCH-10), below.
//! - **The return on a red check** (VAL-9, ORCH-10). Of the red checks the
//!   first in the order of the list is read: the job of GitHub Actions whose
//!   check run it is, and the job's log, before anything is written. The
//!   engine names the return by the next sequence number of the run, `<seq>`,
//!   since the wait is no stage execution. Step 1: the full log goes into
//!   `logs/<seq>-ci.log` and the feedback, the tail of the failing step,
//!   into `handoff/feedback/<seq>-ci.md`. Step 2: where the issue carries
//!   `state:in-review` it gets `state:in-progress` in its place (7.2), and
//!   the status comment takes the report as its last error. Step 3: one
//!   transaction commits the event and the row at `implement`, with no
//!   candidate, with the feedback and with the CI counter one higher. A
//!   check of another App has no job, and its feedback says so. A read of
//!   the job or the log that fails leaves the run at `ci`, as a failed poll
//!   does. The pull request stays open, and the next candidate, whose
//!   parent is the head that was pushed (9.4), goes to the same branch and
//!   the same pull request (7.6).
//! - **A shutdown.** SIGINT or SIGTERM ends the wait as a kill would, since
//!   no activity is live: the run keeps `ci`, and the next `sf run` waits
//!   again (ORCH-8). In the daemon `sf pause` and `sf drain` end it so too,
//!   since the wait is a checkpoint, and the drive after `sf resume` waits
//!   on to the deadline on the row (13.7).

use std::time::Duration;

use std::path::Path;

use factory_core::ci::{self, CheckState, Seen};
use factory_core::config::RequiredCheck;
use factory_core::engine::{
    self, CiConclusion, Event, FactoryCheck, Rest, Return, RunId, Stage, State, Stop,
};
use factory_core::implementer::{CheckFeedback, Feedback};
use factory_core::labels::{IN_PROGRESS, IN_REVIEW};
use factory_git::Oid;
use factory_github::gateway::Scope;
use factory_store::{NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::{Value, json};

use super::driver::boundary;
use super::implement::{Context, LOGS, RunDir};
use super::{
    Outcome, Wait, Written, at_commit, deterministic, engine_config, engine_run, publish, status,
    stored_run,
};
use crate::failpoint;

/// The interval of the polls *(tunable)*, the one of GH-18.
pub(super) const POLL: Duration = Duration::from_secs(30);

/// Waits at `ci` for the run `run`, whose pull request `published`
/// reports, from [`Context::started`] (ORCH-12).
///
/// # Errors
///
/// What failed on the host or the store, or a read of GitHub that met a
/// failure that the retries of GH-14 did not end (8.6): the run keeps `ci`,
/// and the next `sf run` waits again.
pub(super) async fn wait(
    context: &Context<'_>,
    run: RunId,
    published: Outcome,
) -> Result<Outcome, String> {
    let drained = async {
        match context.drain {
            Some(drain) => drain.cancelled().await,
            None => std::future::pending().await,
        }
    };
    let interrupted = Outcome::Interrupted {
        run: Some(run),
        stage: Some(Stage::Ci),
        seq: None,
    };
    tokio::select! {
        biased;
        () = context.shutdown.cancelled() => Ok(interrupted),
        () = drained => Ok(interrupted),
        outcome = polls(context, run, published) => outcome,
    }
}

/// The polls of the wait, to its end.
async fn polls(context: &Context<'_>, run: RunId, published: Outcome) -> Result<Outcome, String> {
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
    let deadline = armed(context, row, timeout_secs)?;
    let settling = context.settling();
    let mut polls = 0;
    loop {
        // ORCH-9 on each poll.
        if let super::observe::Settled::Ended(ended) = settling.settle(run).await? {
            return Ok(*ended);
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
            if let Some((check, red)) = ci::red(&required, &seen) {
                return returned(context, run, wait, (check, red.clone())).await;
            }
            return concluded(context, run, wait, published).await;
        }
        // 19.4: the wait, between two polls.
        failpoint::hit("ci-wait");
        let left = deadline.duration_since(now).unwrap_or_default();
        context.timer.sleep(POLL.min(left)).await;
    }
}

/// The end of the wait of the run of `row`, of `timeout_secs` (8.2): the
/// deadline on the row, which is armed from [`Context::started`] where the
/// row holds none and committed before the first poll (ORCH-3), so that a
/// daemon that starts during the wait ends it where it would have ended.
/// [`Context::started`] is the push of the head where the caller made it,
/// and the start of the caller otherwise: a row whose deadline was not yet
/// armed when its daemon was killed, between the push and the first poll,
/// is armed from the start of the next. `sf run` counts the wait from its
/// own start too, and waits to the later of the two (ORCH-12).
///
/// # Errors
///
/// Where the store fails.
fn armed(
    context: &Context<'_>,
    mut row: RunRow,
    timeout_secs: u64,
) -> Result<std::time::SystemTime, String> {
    let from_start = context.started + Duration::from_secs(timeout_secs);
    let deadline = match row.deadline {
        Some(at) => super::system_time_of(at),
        None => {
            let at = super::timestamp_of(from_start);
            row.deadline = Some(at);
            context
                .store
                .commit(
                    Transition::event(NewEvent {
                        run: row.id,
                        at: context.clock.now(),
                        kind: "deadline_armed".to_owned(),
                        detail: json!({
                            "stage": Stage::Ci.name(),
                            "deadline": at.0,
                            "timeout_secs": timeout_secs,
                        })
                        .to_string(),
                    })
                    .with_run(RunWrite::Update(row)),
                )
                .map_err(|error| error.to_string())?;
            super::system_time_of(at)
        }
    };
    Ok(if context.once_more {
        deadline.max(from_start)
    } else {
        deadline
    })
}

/// The required checks of the run of `row`, and the seconds of its wait: the
/// operator's list of the repository with the policy's, and the policy's
/// `[ci] timeout_secs`, of the policy at `policy_sha` (VAL-8, 8.2).
pub(super) async fn required(
    context: &Context<'_>,
    row: &RunRow,
) -> Result<(Vec<RequiredCheck>, u64), String> {
    let host_git = RunDir::new(context.config.data_dir.as_path(), row.id).host_git();
    let commit = Oid::parse(&row.policy_sha.0).map_err(|error| error.to_string())?;
    let governing = at_commit::read(
        context.sessions.git,
        &host_git,
        &commit,
        factory_core::implementer::PROMPT_PATH,
    )
    .await?;
    let policy = &governing.policy.ci;
    Ok((
        ci::required(
            &context.entry.required_checks,
            &policy.extra_required_checks,
        ),
        policy.timeout_secs.get(),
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
    // VAL-13, D-68: satisfied checks lead to `review` where `publish` left
    // `factory/review` queued on the head, and to `ready` otherwise. GitHub
    // holds what `publish` decided, so a change of the configuration since,
    // a rebuild, or a head that an earlier build published, whose check is
    // `skipped`, is read as it was reported.
    let review = context
        .app
        .awaits_check_of(
            context.repository,
            &wait.head,
            FactoryCheck::Review,
            &super::run_id_text(run),
        )
        .await
        .map_err(|error| {
            format!(
                "the check `factory/review` of {} cannot be read: {error}. The run keeps the \
                 stage `ci`, and the next `sf run` waits again (ORCH-12)",
                wait.head.0
            )
        })?;
    let mut state = State::new(engine_config());
    state.runs.insert(row.id, engine_run(&row, next_seq));
    let (state, effects) = engine::step(
        state,
        Event::ChecksConcluded {
            run,
            head: wait.head.clone(),
            conclusion: wait.ended,
            review,
        },
    );
    let stage = state
        .runs
        .get(&run)
        .map(|run| run.stage)
        .ok_or("the engine lost the run of the wait")?;
    row.stage = stage;
    if stage != Stage::Ci {
        // 8.2: the deadline of the wait ends with it.
        row.deadline = None;
    }
    row.engine = factory_store::EngineRun::of(
        state
            .runs
            .get(&run)
            .ok_or("the engine lost the run of the wait")?,
    );
    let detail = json!({
        "conclusion": conclusion_name(wait.ended),
        "head": wait.head.0,
        "checks": checks_json(&wait.checks),
        "timeout_secs": wait.timeout_secs,
        "polls": wait.polls,
    });
    // 7.3: the row is at `review` before its stage execution starts, which
    // the next advance starts once the status comment shows the stage
    // (GH-4).
    if row.stage == Stage::Review {
        let mut detail = detail;
        detail["next"] = json!("review");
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
        failpoint::hit("checks-concluded");
        boundary(context.store, run, Stage::Ci);
        return Ok(at_stage(with_wait(published, wait), Stage::Review));
    }
    // 7.3: the row is at `ready` before any write of the stage is made,
    // and `sf run` goes on to make them (ORCH-7).
    if row.stage == Stage::Ready {
        let mut detail = detail;
        detail["rest"] = json!("ready");
        context
            .store
            .commit(
                Transition::event(NewEvent {
                    run,
                    at: context.clock.now(),
                    kind: "checks_concluded".to_owned(),
                    detail: detail.to_string(),
                })
                .with_run(RunWrite::Update(row.clone()))
                .with_writes(super::execute::outbox_writes(&effects)),
            )
            .map_err(|error| error.to_string())?;
        failpoint::hit("checks-concluded");
        boundary(context.store, run, Stage::Ci);
        let outcome = publish::run(context, row, state, effects).await?;
        boundary(context.store, run, Stage::Ready);
        return Ok(with_wait(after_publish(published, outcome), wait));
    }
    let outcome = with_wait(published, wait);
    // ORCH-11: a check missing at the end, with the report of the stop as
    // the last error.
    let (shown, outcome) = status::report(context, &mut row, state, effects, outcome).await?;
    let (written, state) = (Value::from(shown.detail), shown.state);
    let now = state
        .runs
        .get(&run)
        .ok_or("the engine lost the run of the wait")?;
    row.stage = now.stage;
    row.status = now.status;
    row.engine = factory_store::EngineRun::of(now);
    let mut detail = detail;
    detail["writes"] = written;
    detail["rest"] = json!(match now.rest {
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

/// The return of ORCH-10 on the red check `red` that `wait` found, for the
/// run `run`.
///
/// # Errors
///
/// What failed on the host or the store, or a read of the job or its log
/// that met a failure: the run keeps `ci`, and the next `sf run` waits
/// again and comes to the return again (ORCH-10).
async fn returned(
    context: &Context<'_>,
    run: RunId,
    wait: Wait,
    (check, red): (RequiredCheck, Seen),
) -> Result<Outcome, String> {
    let unread = |what: &str, error: &dyn std::fmt::Display| {
        format!(
            "{what} of the red check `{}` cannot be read: {error}. The run keeps the stage \
             `ci`, and the next `sf run` waits again (VAL-9, ORCH-12)",
            check.name
        )
    };
    // VAL-9: the job and its log, before anything is written.
    let steps = context
        .app
        .job_steps(context.repository, red.id)
        .await
        .map_err(|error| unread("The job", &error))?;
    let log = match &steps {
        Some(_) => context
            .app
            .job_log(context.repository, red.id)
            .await
            .map_err(|error| unread("The log of the job", &error))?,
        None => None,
    };
    let (mut row, next_seq) = stored_run(context.store, run)?;
    let kept = status::Kept::of(&row);
    let mut state = State::new(engine_config());
    state.runs.insert(row.id, engine_run(&row, next_seq));
    let (state, effects) = engine::step(
        state,
        Event::ChecksConcluded {
            run,
            head: wait.head.clone(),
            conclusion: CiConclusion::Red,
            // A red check leads to neither stage.
            review: true,
        },
    );
    let now = state
        .runs
        .get(&run)
        .cloned()
        .ok_or("the engine lost the run of the wait")?;
    let seq = match (now.rest, now.feedback) {
        (Some(Rest::Returned), Some(feedback)) => feedback.activity.seq,
        (rest, _) => {
            return Err(format!(
                "the engine did not return the run on a red check: it is at the stage `{}`, \
                 at rest as {rest:?}",
                now.stage.name()
            ));
        }
    };
    // ORCH-10, step 1: the log and the feedback, before the transaction
    // that names them.
    let dirs = RunDir::new(context.config.data_dir.as_path(), run);
    let conclusion = red.conclusion.clone().unwrap_or_default();
    let named = (
        check.name.as_str(),
        conclusion.as_str(),
        wait.head.0.as_str(),
    );
    let mut detail = json!({
        "conclusion": conclusion_name(CiConclusion::Red),
        "head": wait.head.0,
        "checks": checks_json(&wait.checks),
        "timeout_secs": wait.timeout_secs,
        "polls": wait.polls,
        "red": { "name": check.name, "app_id": check.app_id, "check_run": red.id },
    });
    let feedback = match (steps, log) {
        (Some(steps), Some(bytes)) => {
            let log_name = format!("{seq}-ci.log");
            let path = dirs.logs().join(&log_name);
            std::fs::write(&path, &bytes)
                .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
            let text = String::from_utf8_lossy(&bytes);
            let failing = ci::failing_step(&steps, &text);
            detail["log"] = json!(log_name);
            detail["step"] = json!(failing.step);
            CheckFeedback::new(
                named,
                failing.step.as_deref(),
                failing.exit_code,
                &failing.output,
                &Path::new(LOGS).join(log_name).to_string_lossy(),
            )
        }
        (None, _) => CheckFeedback::without_log(
            named,
            "its check run is no job of GitHub Actions, so GitHub keeps no log of it",
        ),
        (Some(_), None) => CheckFeedback::without_log(
            named,
            "GitHub has no log of its job, whose retention may have passed",
        ),
    };
    let name = format!("{seq}-ci.md");
    let feedback_file = dirs.feedback().join(&name);
    std::fs::write(&feedback_file, Feedback::Check(feedback).render())
        .map_err(|error| format!("cannot write {}: {error}", feedback_file.display()))?;
    failpoint::hit("ci-return-feedback");
    detail["feedback"] = json!(name);
    // ORCH-6: the row holds no candidate after a return. It keeps the
    // stage of the wait until the return is committed, and takes the
    // engine's after its writes.
    row.feedback = Some(name);
    row.candidate = None;
    // 8.2: the deadline of the wait ends with it, and the next push arms
    // its own.
    row.deadline = None;
    let outcome = Outcome::Returned {
        run,
        cause: Return::ChecksRed,
        feedback: feedback_file,
        session: None,
        wait: Some(Box::new(wait)),
    };
    // ORCH-10, step 2: the label of 7.2, and then the status comment. A
    // label that fails undoes the return: the run stops at `ci` (ORCH-11).
    let reported = status::reported(context, &mut row, kept, state, effects, outcome).await?;
    let outcome = reported.outcome;
    if let Some(label) = reported.label {
        detail["label"] = label;
    }
    if let Some(written) = reported.written {
        detail["writes"] = written;
    }
    detail["rest"] = json!(match outcome {
        Outcome::Returned { .. } => "returned",
        _ => "stopped",
    });
    // ORCH-10, step 3.
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run,
                at: context.clock.now(),
                kind: "checks_concluded".to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(row)),
        )
        .map_err(|error| error.to_string())?;
    failpoint::hit("ci-returned");
    Ok(outcome)
}

/// The label of a return after a publish (7.2): where the issue carries
/// `state:in-review`, `state:in-progress` is added where it lacks it and
/// `state:in-review` removed, each after a read of its labels, so that a
/// replay changes no label twice (8.5).
///
/// The failpoint after it is named by the wait that returned the run, `ci`
/// or the review (19.4).
pub(super) async fn leave_review(
    context: &Context<'_>,
    row: &RunRow,
    scope: Scope,
) -> Result<Written, String> {
    let written = leave(context, row, scope).await;
    failpoint::hit(if row.stage == Stage::Ci {
        "ci-return-label"
    } else {
        "review-return-label"
    });
    written
}

/// [`leave_review`], without its failpoint.
async fn leave(context: &Context<'_>, row: &RunRow, scope: Scope) -> Result<Written, String> {
    let number = row.issue.number;
    let app = context.app;
    let carried = match app.issue_labels(context.repository, number).await {
        Ok(carried) => carried,
        Err(error) => return deterministic("the read of the issue's labels", row.stage, &error),
    };
    let carries = |label: &str| carried.iter().any(|carried| carried == label);
    if !carries(IN_REVIEW) {
        return Ok(Written::succeeded(json!({ "added": [], "removed": [] })));
    }
    let mut added = Vec::new();
    if !carries(IN_PROGRESS) {
        if let Err(error) = app
            .add_labels(scope, context.repository, number, &[IN_PROGRESS])
            .await
        {
            return deterministic("the add of `state:in-progress`", row.stage, &error);
        }
        added.push(IN_PROGRESS);
    }
    if let Err(error) = app
        .remove_label(scope, context.repository, number, IN_REVIEW)
        .await
    {
        return deterministic("the removal of `state:in-review`", row.stage, &error);
    }
    Ok(Written::succeeded(
        json!({ "added": added, "removed": [IN_REVIEW] }),
    ))
}

/// `outcome` with the wait that ended, where it is published.
fn with_wait(outcome: Outcome, wait: Wait) -> Outcome {
    match outcome {
        Outcome::Published {
            run,
            stage,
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

/// `outcome` at `stage`, where it is a publish.
fn at_stage(outcome: Outcome, stage: Stage) -> Outcome {
    match outcome {
        Outcome::Published {
            run,
            published,
            verified,
            wait,
            ..
        } => Outcome::Published {
            run,
            stage,
            published,
            verified,
            wait,
        },
        other => other,
    }
}

/// `outcome`, of the writes of `ready` after `review`, with what
/// `concluded`, the publish and the wait that came before the review, says
/// of them, where both are published.
pub(super) fn after_review(concluded: Outcome, outcome: Outcome) -> Outcome {
    let wait = match &concluded {
        Outcome::Published { wait, .. } => wait.clone(),
        _ => None,
    };
    match (after_publish(concluded, outcome), wait) {
        (outcome, Some(wait)) => with_wait(outcome, wait),
        (outcome, None) => outcome,
    }
}

/// `outcome`, of the writes of `ready`, with what `earlier` says of the
/// publish that this `sf run` made before its wait, where both are
/// published.
fn after_publish(earlier: Outcome, outcome: Outcome) -> Outcome {
    match (earlier, outcome) {
        (
            Outcome::Published {
                published: before,
                verified,
                ..
            },
            Outcome::Published {
                run,
                stage,
                published,
                wait,
                ..
            },
        ) => Outcome::Published {
            run,
            stage,
            published: super::Published {
                reviewer: published.reviewer,
                ..before
            },
            verified,
            wait,
        },
        (_, outcome) => outcome,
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
