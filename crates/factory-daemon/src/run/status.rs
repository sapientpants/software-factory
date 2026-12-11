//! The status comment of a run, as the executor of `sf run` writes it (5.4,
//! ORCH-7): its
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

use factory_core::engine::{self, Effect, Rest, RunStatus, State, Stop, Write, WriteOutcome};
use factory_core::status::{self, CANCELLED, DONE, Marker, Rounds};
use factory_github::gateway::{Error as GitHubError, Scope};
use factory_github::text::Text;
use factory_store::RunRow;
use serde_json::{Map, Value, json};

use super::execute::{Entry, Executor, Made, Pass, Says};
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
/// engine is `run`, with `last_error` in it where there is one, as the
/// executor asks (ORCH-7). A create looks the comment up first where
/// `replay` says that an earlier `sf run` may have made it, and records its
/// id on the row. `foreign_merge` records the merge of a head that the
/// factory did not push in the final comment of `done`.
///
/// # Errors
///
/// What failed on the host, or a failure of GitHub that is no Deterministic
/// one (8.6). The run then keeps its stage, which the next `sf run` starts
/// over.
pub(super) async fn write_comment(
    app: &factory_github::app::App,
    repository: &factory_github::app::Repository,
    row: &mut RunRow,
    run: &engine::Run,
    write: &Write,
    scope: Scope,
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
            match app
                .create_status_comment(scope, repository, number, &text)
                .await
            {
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
        .update_status_comment(scope, repository, number, id, &text)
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
/// asked for, which [`show`] and [`report`] have the executor make.
pub(super) struct Shown {
    pub(super) state: State,
    /// What each write came to, for the journal.
    pub(super) detail: Vec<Value>,
    /// What stopped the run, where a write failed.
    pub(super) stop: Option<WriteStop>,
    /// Every other effect, in order: the start of a stage execution.
    pub(super) others: Vec<Effect>,
}

impl Shown {
    fn of(made: Made) -> Self {
        Self {
            state: made.state,
            detail: made.written.iter().map(Entry::json).collect(),
            stop: made.stop,
            others: made.others,
        }
    }
}

/// Has the executor make the write of the status comment that shows where
/// the run of `row` stands (GH-4), where the engine asked for it in
/// `effects`: the stage that it starts, or its rest at `ci` or in
/// `human_review`. The start of the stage execution follows the result,
/// among [`Shown::others`].
///
/// # Errors
///
/// What failed on the host or the store, or a failure of GitHub that is no
/// Deterministic one (8.6). The run then keeps its stage, which the next
/// `sf run` starts over.
pub(super) async fn show(
    context: &Context<'_>,
    row: &mut RunRow,
    state: State,
    effects: Vec<Effect>,
) -> Result<Shown, String> {
    Executor::of(context)
        .execute(row, state, effects, Pass::default())
        .await
        .map(Shown::of)
}

/// Has the executor write the report of `outcome`, a stop of the run of
/// `row`, into the status comment as its last error, where the engine asked
/// for that write in `effects` (ORCH-11), and gives where the run then
/// stands. A write that fails changes the outcome: a hit in the text stops
/// the run for it (SEC-13), and another failure stops it for the write.
///
/// # Errors
///
/// As [`show`].
pub(super) async fn report(
    context: &Context<'_>,
    row: &mut RunRow,
    state: State,
    effects: Vec<Effect>,
    outcome: Outcome,
) -> Result<(Shown, Outcome), String> {
    let target = format!("{}#{}", context.repository, row.issue.number);
    let last_error = outcome_text(&target, &outcome);
    let says = |_: &RunRow, _: &engine::Run, _: Option<&WriteStop>, _: &[Entry]| {
        Ok(Says {
            last_error: Some(last_error.clone()),
            foreign_merge: false,
        })
    };
    let pass = Pass {
        report: Some(&says),
        ..Pass::default()
    };
    let made = Executor::of(context)
        .execute(row, state, effects, pass)
        .await?;
    let shown = Shown::of(made);
    let outcome = after(row, &shown, outcome)?;
    Ok((shown, outcome))
}

/// `outcome`, a return or a stop of the run of `row`, after the writes that
/// came to `shown`: a hit in the text of the status comment, or a return
/// that a failed write undid, makes the stop of that write the outcome.
fn after(row: &RunRow, shown: &Shown, outcome: Outcome) -> Result<Outcome, String> {
    let run = shown
        .state
        .runs
        .get(&row.id)
        .ok_or("the engine lost the run of the status comment")?;
    Ok(match (run.rest, &shown.stop) {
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
    })
}

/// What the row held before a return changed it: what a return that a
/// failed write undoes puts back (ORCH-10).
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

/// What the writes that end a stage execution came to.
pub(super) struct Reported {
    /// The outcome, after the writes.
    pub(super) outcome: Outcome,
    /// What each write came to, the label's among them, where one was
    /// made.
    pub(super) written: Option<Value>,
    /// What the label of a return after a publish came to, where it was
    /// changed (7.2).
    pub(super) label: Option<Value>,
}

/// The end of a stage execution, or of a wait, of the run of `row`, whose
/// engine `state` has at rest after a return or a stop, before the
/// transaction that commits it: the executor makes the writes that the
/// engine asked for in `effects`, the label of a return after a publish
/// (7.2) and the report of `outcome` in the status comment as its last
/// error (ORCH-10, step 2, ORCH-11), each result committed with the row as
/// the store holds it, which keeps its stage until that transaction. The
/// row then takes what the engine holds, and a return that a failed write
/// undid puts back what `kept` holds; the report is then that of the stop.
///
/// # Errors
///
/// As [`show`]: the run then keeps the stage of the stage execution, whose
/// activity stays live for the next `sf run` to reap, which starts the
/// stage over and comes to the return again (ORCH-10).
pub(super) async fn reported(
    context: &Context<'_>,
    row: &mut RunRow,
    kept: Kept,
    state: State,
    effects: Vec<Effect>,
    outcome: Outcome,
) -> Result<Reported, String> {
    let asks = effects
        .iter()
        .any(|effect| matches!(effect, Effect::Write { .. }));
    if !asks {
        return Ok(Reported {
            outcome,
            written: None,
            label: None,
        });
    }
    let returned = matches!(outcome, Outcome::Returned { .. });
    let target = format!("{}#{}", context.repository, row.issue.number);
    let text = outcome_text(&target, &outcome);
    // A label that failed undid the return, and the run stops in the stage
    // of the failed gate (ORCH-10, ORCH-11).
    let says = |row: &RunRow, run: &engine::Run, stop: Option<&WriteStop>, _: &[Entry]| {
        let last_error = match stop {
            Some(stop) => outcome_text(
                &target,
                &Outcome::Stopped {
                    run: row.id,
                    stage: run.stage,
                    status: run.status,
                    stop: stop.clone(),
                },
            ),
            None => text.clone(),
        };
        Ok(Says {
            last_error: Some(last_error),
            foreign_merge: false,
        })
    };
    let pass = Pass {
        report: Some(&says),
        held: true,
        ..Pass::default()
    };
    let made = Executor::of(context)
        .execute(row, state, effects, pass)
        .await?;
    let label = made
        .written
        .iter()
        .find(|entry| entry.write == Write::LeaveReview)
        .map(|entry| entry.detail.clone());
    let written: Vec<Value> = made.written.iter().map(Entry::json).collect();
    let shown = Shown::of(made);
    let outcome = after(row, &shown, outcome)?;
    let run = shown
        .state
        .runs
        .get(&row.id)
        .ok_or("the engine lost the run of the status comment")?;
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    if returned && run.rest != Some(Rest::Returned) {
        row.feedback = kept.feedback;
        row.candidate = kept.candidate;
    }
    Ok(Reported {
        outcome,
        written: (!written.is_empty()).then(|| Value::from(written)),
        label,
    })
}
