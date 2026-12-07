//! The status comment of a run, as `sf run` writes it (5.4, ORCH-7): its
//! create at the claim (8.2, step 5), and its edit in place at each start of
//! a stage, at a return to `implement` (ORCH-10) and at a stop (ORCH-11),
//! where the report goes into it as its last error, and when the run ends
//! (GH-4).
//!
//! - **The key.** The id of the comment is on the `runs` row once the create
//!   has its result (8.5, ORCH-6). Before the create is sent, the comments
//!   of the issue are read as GH-5 says, and the most recently created one of
//!   the App's that starts with the marker block is this run's where its
//!   marker holds this run id (ORCH-7): a `sf run` that was cut off after the
//!   create so makes no second.
//! - **The marker.** It holds each field of `v1` that the run has, from the
//!   row and from the engine's run (5.4); a field of a later milestone is
//!   `null`, or 0 for a counter. Its stage is `done` or `cancelled` once the
//!   run ends there (GH-4).
//! - **The human-readable part.** The host's own text, with a note where
//!   the title or the body changed after the pull request was ready
//!   (ORCH-9) and, in the final comment of `done`, `foreign-merge` where
//!   the merged head is none that the factory pushed (7.7). The last error
//!   is not the host's: it is the report that `sf run` prints, and holds
//!   paths and text from GitHub, an agent or a log: it passes through the encoder in a
//!   fence (GH-5a). The whole text is searched by the literal-token scan on
//!   its way (SEC-13), and a hit stops the run as a hit in any text for
//!   GitHub does.

use factory_core::engine::{
    self, Effect, Event, Rest, RunStatus, State, Stop, Write, WriteOutcome,
};
use factory_core::status::{self, CANCELLED, DONE, Marker, Rounds};
use factory_github::gateway::Error as GitHubError;
use factory_github::text::Text;
use factory_store::RunRow;
use serde_json::{Map, Value, json};

use super::implement::Context;
use super::{Halt, Outcome, WriteStop, Written, deterministic, outcome_text, run_id_text};
use crate::failpoint;

/// The cap of the block of the last error, with its fence *(tunable)*.
/// GitHub takes a comment of 65,536 characters.
const LAST_ERROR_CAP: usize = 16 * 1024;

/// The marker of the run of `row`, whose engine is `run` (5.4).
///
/// # Errors
///
/// Where the snapshot of the row cannot be read.
pub(super) fn marker(row: &RunRow, run: &engine::Run) -> Result<Marker, String> {
    let classes: Value = serde_json::from_slice(&row.snapshot.bytes)
        .map(|value: Value| value["classes"].clone())
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
    let stage = if run.status == RunStatus::Cancelled || (run.cancelling && run.rest.is_none()) {
        CANCELLED
    } else if run.stage == engine::Stage::Done {
        DONE
    } else {
        run.stage.name()
    };
    Ok(Marker {
        run_id: run_id_text(row.id),
        attempt: run.attempt,
        stage: stage.to_owned(),
        branch: row.branch.clone(),
        pr: row.pull_request,
        base_sha: Some(row.base_sha.0.clone()),
        head_sha: row.pushed_head.as_ref().map(|head| head.0.clone()),
        policy_sha: Some(row.policy_sha.0.clone()),
        snapshot_sha256: Some(row.snapshot.snapshot_sha256.clone()),
        title_body_sha256: Some(row.snapshot.title_body_sha256.clone()),
        tier: classes["tier"].as_u64(),
        risk: classes["risk"].as_str().map(str::to_owned),
        plan_sha256: None,
        plan_approved_by: None,
        locked_paths_sha256: None,
        escalation: None,
        spend_usd: status::dollars(row.spend.micro_usd),
        budget_grants: 0,
        rounds: Rounds {
            plan: run.rounds.plan,
            verify: run.rounds.verify,
            ci: run.rounds.ci,
            review: run.rounds.review,
            human: run.rounds.human,
            merge_conflict: run.rounds.merge_conflict,
            unknown: Map::new(),
        },
        size_strikes: row.size_strikes,
        last_failure: None,
        children: Vec::new(),
        factory_version: env!("CARGO_PKG_VERSION").to_owned(),
        unknown: Map::new(),
    })
}

/// The text of the status comment of the run of `row`, whose engine is
/// `run`, with `last_error` where a return or a stop reports one (5.4), and
/// `foreign-merge` where the final comment of `done` records a merged head
/// that the factory did not push (7.7).
fn text(
    repository: &str,
    row: &RunRow,
    run: &engine::Run,
    (last_error, foreign_merge): (Option<&str>, bool),
) -> Result<Text, String> {
    let marker = marker(row, run)?;
    // SEC-4: the comments that the snapshot left out.
    let left_out = serde_json::from_slice::<Value>(&row.snapshot.bytes)
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?
        ["left_out"]
        .as_u64()
        .unwrap_or_default();
    let rounds = &marker.rounds;
    let pull_request = row.pull_request.map_or_else(
        || "none yet".to_owned(),
        |number| {
            format!(
                "[pull request {number}](https://github.com/{repository}/pull/{number}), \
                 [its checks](https://github.com/{repository}/pull/{number}/checks)"
            )
        },
    );
    let human = format!(
        "\n### Software Factory\n\n\
         | | |\n|---|---|\n\
         | Stage | `{}` |\n\
         | Attempt | {} |\n\
         | Rounds | plan {}, verify {}, CI {}, review {}, human {}, merge conflict {} |\n\
         | Spend | ${:.2} |\n\
         | Pull request | {pull_request} |\n\
         | Enforcement mode | {} |\n\
         | Comments left out of the snapshot | {left_out} |\n\
         | Run | `{}` |\n",
        marker.stage,
        marker.attempt,
        rounds.plan,
        rounds.verify,
        rounds.ci,
        rounds.review,
        rounds.human,
        rounds.merge_conflict,
        marker.spend_usd,
        row.enforcement_mode
            .map_or("not detected", factory_core::enforcement::Mode::name),
        marker.run_id,
    );
    let mut text = Text::new(marker.block()).host(human);
    // ORCH-9: an edit after the pull request was ready is noted, and the
    // run goes on with the text of its claim.
    if run.edited {
        text = text.host(
            "\n**Note.** The title or the body of the issue changed after the pull request \
             was ready. The run goes on with the text that it was claimed with (ORCH-9).\n",
        );
    }
    if foreign_merge {
        text = text.host(
            "\n**foreign-merge.** The merged head is not one that the factory pushed (7.7).\n",
        );
    }
    Ok(match last_error {
        None => text,
        Some(error) => text
            .host("\n**Last error**\n\n")
            .fenced(error.trim_end(), LAST_ERROR_CAP),
    })
}

/// Makes `write`, a write of the status comment, for the run of `row` whose
/// engine is `run`, with `last_error` in it where there is one. The create
/// looks up the comment first (ORCH-7), and records its id on the row.
///
/// # Errors
///
/// What failed on the host, or a failure of GitHub that is no Deterministic
/// one (8.6). The run then keeps its stage, which the next `sf run` starts
/// over.
pub(super) async fn make(
    context: &Context<'_>,
    row: &mut RunRow,
    run: &engine::Run,
    write: &Write,
    last_error: Option<&str>,
) -> Result<Written, String> {
    write_comment(
        context.app,
        context.repository,
        row,
        run,
        write,
        (last_error, true, false),
    )
    .await
}

/// [`make`], with the App and the repository alone, as the claim has them.
/// A create looks the comment up first where `replay` says that an earlier
/// `sf run` may have made it (ORCH-7). `foreign_merge` records the merge of
/// a head that the factory did not push in the final comment of `done`.
pub(super) async fn write_comment(
    app: &factory_github::app::App,
    repository: &factory_github::app::Repository,
    row: &mut RunRow,
    run: &engine::Run,
    write: &Write,
    (last_error, replay, foreign_merge): (Option<&str>, bool, bool),
) -> Result<Written, String> {
    let number = row.issue.number;
    let text = text(
        &repository.to_string(),
        row,
        run,
        (last_error, foreign_merge),
    )?;
    let id = match (write, row.status_comment) {
        (Write::CreateStatusComment, Some(id)) => {
            return Ok(Written::succeeded(json!({ "comment": id, "replay": true })));
        }
        (Write::CreateStatusComment, None) => {
            // ORCH-7: looked up only where an earlier `sf run` may have made
            // it, and GH-5 says which it is.
            let found = if replay {
                match app.find_status_comment(repository, number).await {
                    Ok(found) => found,
                    Err(error) => {
                        return deterministic("the read of the status comment", row.stage, &error);
                    }
                }
            } else {
                None
            };
            let ours = |found: &factory_github::status::Found| {
                found
                    .marker
                    .as_ref()
                    .is_some_and(|marker| marker.run_id == run_id_text(row.id))
            };
            if let Some(found) = found.filter(ours) {
                row.status_comment = Some(found.id);
                return Ok(Written::succeeded(
                    json!({ "comment": found.id, "found": true }),
                ));
            }
            match app.create_status_comment(repository, number, &text).await {
                Ok(id) => {
                    failpoint::hit("create-status-comment");
                    row.status_comment = Some(id);
                    return Ok(Written::succeeded(json!({ "comment": id })));
                }
                Err(error) => return failed(row, &error, "the create of the status comment"),
            }
        }
        (Write::UpdateStatusComment, Some(id)) => id,
        (other, _) => {
            return Err(format!(
                "the engine asked for {other:?} of a run whose row holds no status comment"
            ));
        }
    };
    match app
        .update_status_comment(repository, number, id, &text)
        .await
    {
        Ok(()) => {
            failpoint::hit("update-status-comment");
            Ok(Written::succeeded(json!({
                "comment": id,
                "last_error": last_error.is_some(),
            })))
        }
        Err(error) => failed(row, &error, "the edit of the status comment"),
    }
}

/// What a write of the status comment that GitHub or the scan refused
/// comes to: a hit records its place on the row (SEC-13).
fn failed(row: &mut RunRow, error: &GitHubError, what: &str) -> Result<Written, String> {
    if let GitHubError::Credential { surface } = error {
        let place = surface.to_string();
        row.hit = Some(place.clone());
        return Ok(Written {
            outcome: WriteOutcome::Hit,
            detail: json!({ "hits": [place] }),
            stop: None,
        });
    }
    deterministic(what, row.stage, error)
}

/// Where a run stands after the writes of the status comment that the engine
/// asked for, which [`show`] and [`report`] make.
pub(super) struct Shown {
    pub(super) state: State,
    /// What each write came to, for the journal.
    pub(super) detail: Vec<Value>,
    /// What stopped the run, where a write failed.
    pub(super) stop: Option<WriteStop>,
    /// Every other effect, in order: the start of a stage execution, and
    /// the writes that are the stage's own.
    pub(super) others: Vec<Effect>,
}

/// Makes each write of the status comment that the engine awaits for the
/// run of `row`, from `effects` on, with `last_error` in each, and steps
/// the engine on each result.
async fn walk(
    context: &Context<'_>,
    row: &mut RunRow,
    mut state: State,
    effects: Vec<Effect>,
    last_error: Option<&str>,
) -> Result<Shown, String> {
    let mut pending: std::collections::VecDeque<Effect> = effects.into();
    let mut detail = Vec::new();
    let mut stop = None;
    let mut others = Vec::new();
    while let Some(effect) = pending.pop_front() {
        let (id, write) = match effect {
            Effect::Write { id, write }
                if matches!(
                    write,
                    Write::CreateStatusComment | Write::UpdateStatusComment
                ) =>
            {
                (id, write)
            }
            other => {
                others.push(other);
                continue;
            }
        };
        let run = state
            .runs
            .get(&row.id)
            .cloned()
            .ok_or("the engine lost the run of the status comment")?;
        let written = make(context, row, &run, &write, last_error).await?;
        let (next, more) = engine::step(
            state,
            Event::WriteCompleted {
                effect: id,
                outcome: written.outcome,
            },
        );
        state = next;
        pending.extend(more);
        let mut entry = json!({
            "effect": id.seq,
            "write": write.name(),
            "outcome": written.outcome.name(),
        });
        if let (Value::Object(entry), Value::Object(more)) = (&mut entry, written.detail) {
            entry.extend(more);
        }
        detail.push(entry);
        if written.stop.is_some() {
            stop = written.stop;
        }
    }
    Ok(Shown {
        state,
        detail,
        stop,
        others,
    })
}

/// Makes the write of the status comment that shows where the run of `row`
/// stands (GH-4), where the engine asked for it in `effects`: the stage
/// that it starts, or its rest at `ci`. The start of the stage execution
/// follows the result, among [`Shown::others`].
///
/// # Errors
///
/// As [`make`].
pub(super) async fn show(
    context: &Context<'_>,
    row: &mut RunRow,
    state: State,
    effects: Vec<Effect>,
) -> Result<Shown, String> {
    walk(context, row, state, effects, None).await
}

/// Writes the report of `outcome`, a return or a stop of the run of `row`,
/// into the status comment as its last error, where the engine asked for
/// that write in `effects` (ORCH-10, step 2, ORCH-11), and gives where the
/// run then stands. A write that fails changes the outcome: a return is
/// undone, so that the run keeps the stage of the failed gate, and a hit in
/// the text stops the run for it (SEC-13).
///
/// # Errors
///
/// As [`make`].
pub(super) async fn report(
    context: &Context<'_>,
    row: &mut RunRow,
    state: State,
    effects: Vec<Effect>,
    outcome: Outcome,
) -> Result<(Shown, Outcome), String> {
    let target = format!("{}#{}", context.repository, row.issue.number);
    let last_error = outcome_text(&target, &outcome);
    let shown = walk(context, row, state, effects, Some(&last_error)).await?;
    let run = shown
        .state
        .runs
        .get(&row.id)
        .ok_or("the engine lost the run of the status comment")?;
    // A hit in the text of the comment, or a return that a failed write of
    // it undid: the write's stop is the outcome.
    let outcome = match (run.rest, &shown.stop) {
        (Some(Rest::Stopped(Stop::Hit)), _) => Outcome::Halted {
            run: row.id,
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
        },
        (Some(Rest::Stopped(Stop::WriteFailed)), Some(stop)) => Outcome::Stopped {
            run: row.id,
            stage: run.stage,
            status: run.status,
            stop: stop.clone(),
        },
        _ => outcome,
    };
    Ok((shown, outcome))
}

/// What the row held before a return changed it: what a return that a
/// failed write of the status comment undoes puts back (ORCH-10).
pub(super) struct Kept {
    feedback: Option<String>,
    candidate: Option<factory_store::Candidate>,
}

impl Kept {
    /// What `row` holds now.
    pub(super) fn of(row: &RunRow) -> Self {
        Self {
            feedback: row.feedback.clone(),
            candidate: row.candidate.clone(),
        }
    }
}

/// The end of a stage execution of the run of `row`, whose engine `state`
/// has at rest after a return or a stop, before the transaction that
/// commits it: the report of `outcome` goes into the status comment as its
/// last error, where the engine asked for it in `effects` (ORCH-10, step 2,
/// ORCH-11). The row then takes what the engine holds, and a return that
/// the write undid puts back what `kept` holds. Gives the outcome and what
/// the writes came to, for the event of the transaction.
///
/// # Errors
///
/// As [`make`]: the run then keeps the stage of the stage execution, whose
/// activity stays live for the next `sf run` to reap, which starts the
/// stage over and comes to the return again (ORCH-10).
pub(super) async fn reported(
    context: &Context<'_>,
    row: &mut RunRow,
    kept: Kept,
    state: State,
    effects: Vec<Effect>,
    outcome: Outcome,
) -> Result<(Outcome, Option<Value>), String> {
    let asks = effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::Write {
                write: Write::UpdateStatusComment,
                ..
            }
        )
    });
    if !asks {
        return Ok((outcome, None));
    }
    let returned = matches!(outcome, Outcome::Returned { .. });
    let (shown, outcome) = report(context, row, state, effects, outcome).await?;
    let run = shown
        .state
        .runs
        .get(&row.id)
        .ok_or("the engine lost the run of the status comment")?;
    row.stage = run.stage;
    row.status = run.status;
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    if returned && run.rest != Some(Rest::Returned) {
        row.feedback = kept.feedback;
        row.candidate = kept.candidate;
    }
    Ok((outcome, Some(Value::from(shown.detail))))
}
