//! The stage `ready` of `sf run` (7.3): the writes that [`engine::step`]
//! asks for once every required check is satisfied on the head (ORCH-12),
//! each made by the executor of `sf run` in that order and under its key of
//! 8.5, with the result of each committed with the row in one transaction,
//! as its module `execute` says (ORCH-7). The row leaves `ready`
//! only when all have their results, so a `sf run` that is cut off before
//! that leaves the run at `ready`, and the next one starts the stage over:
//! the key of each write finds what is there already, and GitHub receives
//! no second request and no second change of a label.
//!
//! - **The manifest.** The body of the pull request is written again, the
//!   evidence manifest of 11.6 for the head that the factory last pushed,
//!   with CI among its gates. Its text takes the way of `factory-github`, so
//!   a value of the literal-token scan stops the run with nothing written
//!   (SEC-13). The open pull request of the work branch is read first, and
//!   a body that it holds already is not sent again (8.5). A run that
//!   `sf rebuild` made has no stage execution in the store, whose results
//!   the manifest is written from: its pull request keeps the body that it
//!   holds, the manifest of `publish` (8.4).
//! - **The mark of ready, as VAL-14 says.** Before the mark the host holds
//!   the head to VAL-14 again: every criterion that is not `manual` passed
//!   in the evaluation of 11.6, with the reviewer's `satisfied` where a
//!   reviewer read the head, which for a run that `sf rebuild` made is the
//!   one at the end of `implement` that brought it here (8.4), and the three
//!   factory checks of this App and
//!   the required CI checks are satisfied on it, as a read of its check runs
//!   finds them. 7.3 has the stage unable to fail, since its preconditions
//!   are checked before it; one that does not hold all the same ends `sf
//!   run` with the reason, and the run keeps `ready`. The pull request is
//!   read first, and one that is no draft is not marked again.
//! - **The label of 7.2.** The issue's labels are read first: it takes
//!   `state:in-review` where it lacks it, and gives up `state:in-progress`
//!   where it carries it (GH-1).
//! - **The review request (4.2).** The approver of the issue, whom the
//!   snapshot names, is the reviewer. The requested reviewers and the
//!   reviews are read first, and no review is requested from an approver who
//!   is requested already or has reviewed the head.
//!
//! The run then enters `human_review`, whose status comment is written, and
//! `sf run` reports that the pull request is ready for review and exits with
//! 0: it waits for no review (ORCH-12).

use factory_core::ci::{CheckState, states};
use factory_core::config::RequiredCheck;
use factory_core::engine::{FactoryCheck, Sha, Stage};
use factory_core::labels::{IN_PROGRESS, IN_REVIEW};
use factory_github::gateway::{Error as GitHubError, Scope};
use factory_github::reads::work_branch;
use factory_store::{RunRow, Store as _};
use serde_json::json;

use super::implement::{Context, RunDir};
use super::manifest::{Manifest, Sources};
use super::{Written, approver, ci, deterministic, publish};
use crate::failpoint;

/// The head that `ready` writes for, and the number of its pull request.
fn head(row: &RunRow) -> Result<(Sha, u64), String> {
    let head = row
        .pushed_head
        .clone()
        .ok_or("the run stands at `ready` with no pushed head on its row (ORCH-6)")?;
    let number = row
        .pull_request
        .ok_or("the run stands at `ready` with no pull request on its row (ORCH-6)")?;
    Ok((head, number))
}

/// The evidence manifest of the head of `row` (11.6), with the reviewer's
/// result where a reviewer read the head.
async fn manifest(context: &Context<'_>, row: &RunRow, head: &Sha) -> Result<Manifest, String> {
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    let activities = context
        .store
        .activities(row.id)
        .map_err(|error| error.to_string())?;
    Manifest::read(&Sources {
        run_dir: &dirs.root,
        stages: &dirs.stages(),
        candidate: head,
        activities: &activities,
        review_skip: super::reviewer::skip(context, row).await?,
    })
}

/// Whether `sf rebuild` made the run of `row`: the store records no stage
/// execution of it, which every other run at `ready` has (8.4).
fn rebuilt(context: &Context<'_>, row: &RunRow) -> Result<bool, String> {
    Ok(context
        .store
        .activities(row.id)
        .map_err(|error| error.to_string())?
        .is_empty())
}

/// The body of the pull request written again: the manifest of the head.
pub(super) async fn write_manifest(
    context: &Context<'_>,
    row: &mut RunRow,
    scope: Scope,
) -> Result<Written, String> {
    let (head, number) = head(row)?;
    // 8.4: what the manifest reads is gone with the store.
    if rebuilt(context, row)? {
        return Ok(Written::succeeded(
            json!({ "pull_request": number, "head": head.0, "kept": "rebuilt" }),
        ));
    }
    let text = manifest(context, row, &head).await?.text(row)?;
    // 8.5: the body is read first, and a body that the pull request holds
    // already is not sent again, as after a kill that followed the write.
    let open = match context
        .app
        .open_pull_request(context.repository, &work_branch(row.issue.number))
        .await
    {
        Ok(open) => open.filter(|open| open.number == number),
        Err(error) => return deterministic("the read of the pull request", Stage::Ready, &error),
    };
    let written = match &open {
        Some(open) => {
            context
                .app
                .write_pull_request_body(scope, context.repository, open, &text)
                .await
        }
        // No open pull request of the work branch has the row's number:
        // the write goes to it by its number, and GitHub answers for it.
        None => context
            .app
            .update_pull_request_body(scope, context.repository, number, &text)
            .await
            .map(|_| true),
    };
    match written {
        Ok(_) => {
            failpoint::hit("ready-manifest");
            Ok(Written::succeeded(
                json!({ "pull_request": number, "head": head.0 }),
            ))
        }
        Err(GitHubError::Credential { surface }) => Ok(publish::hit(row, surface)),
        Err(error) => deterministic("the write of the manifest", Stage::Ready, &error),
    }
}

/// The mark of ready, after the head is held to VAL-14.
///
/// # Errors
///
/// A head that VAL-14 does not let be marked ready, a read of its check
/// runs that fails, or what failed on the host: the run keeps `ready`.
pub(super) async fn mark_ready(
    context: &Context<'_>,
    row: &RunRow,
    scope: Scope,
) -> Result<Written, String> {
    let (head, number) = head(row)?;
    let refused = |why: String| {
        format!(
            "the pull request #{number} is not marked ready: {why} (VAL-14). The run keeps the \
             stage `ready`"
        )
    };
    if !rebuilt(context, row)? && !manifest(context, row, &head).await?.criteria_pass(row)? {
        return Err(refused(
            "a criterion that is not `manual` did not pass".to_owned(),
        ));
    }
    let mut required: Vec<RequiredCheck> = FactoryCheck::ALL
        .iter()
        .map(|check| RequiredCheck {
            name: check.name().to_owned(),
            app_id: context.app.id(),
        })
        .collect();
    required.extend(ci::required(context, row).await?.0);
    let seen = context
        .app
        .check_runs(context.repository, &head)
        .await
        .map_err(|error| {
            refused(format!(
                "the check runs of {} cannot be read: {error}",
                head.0
            ))
        })?;
    let unsatisfied: Vec<String> = states(&required, &seen)
        .into_iter()
        .filter(|(_, state)| !matches!(state, CheckState::Satisfied(_)))
        .map(|(check, state)| format!("`{}` is {}", check.name, ci::state_text(&state)))
        .collect();
    if !unsatisfied.is_empty() {
        return Err(refused(format!(
            "on the head {}, {}",
            head.0,
            unsatisfied.join(", ")
        )));
    }
    match context
        .app
        .mark_ready(scope, context.repository, number)
        .await
    {
        Ok(marked) => {
            failpoint::hit("ready-mark");
            Ok(Written::succeeded(
                json!({ "pull_request": number, "marked": marked }),
            ))
        }
        Err(error) => deterministic("the mark of ready", Stage::Ready, &error),
    }
}

/// The label of 7.2: `state:in-review` added where the issue lacks it, and
/// `state:in-progress` removed where it carries it, after a read of its
/// labels (8.5).
pub(super) async fn in_review(
    context: &Context<'_>,
    row: &RunRow,
    scope: Scope,
) -> Result<Written, String> {
    let number = row.issue.number;
    let app = context.app;
    let carried = match app.issue_labels(context.repository, number).await {
        Ok(carried) => carried,
        Err(error) => return deterministic("the read of the issue's labels", Stage::Ready, &error),
    };
    let carries = |label: &str| carried.iter().any(|carried| carried == label);
    let mut added = Vec::new();
    if !carries(IN_REVIEW) {
        if let Err(error) = app
            .add_labels(scope, context.repository, number, &[IN_REVIEW])
            .await
        {
            return deterministic("the add of `state:in-review`", Stage::Ready, &error);
        }
        failpoint::hit("ready-add-label");
        added.push(IN_REVIEW);
    }
    let mut removed = Vec::new();
    if carries(IN_PROGRESS) {
        if let Err(error) = app
            .remove_label(scope, context.repository, number, IN_PROGRESS)
            .await
        {
            return deterministic("the removal of `state:in-progress`", Stage::Ready, &error);
        }
        failpoint::hit("ready-remove-label");
        removed.push(IN_PROGRESS);
    }
    Ok(Written::succeeded(
        json!({ "added": added, "removed": removed }),
    ))
}

/// The review request of 4.2, from the approver of the issue.
pub(super) async fn request_review(
    context: &Context<'_>,
    row: &RunRow,
    scope: Scope,
) -> Result<Written, String> {
    let number = row
        .pull_request
        .ok_or("the run stands at `ready` with no pull request on its row (ORCH-6)")?;
    let login = approver(&row.snapshot)?.login;
    match context
        .app
        .request_review(scope, context.repository, number, &login)
        .await
    {
        Ok(requested) => {
            failpoint::hit("ready-request-review");
            Ok(Written::succeeded(
                json!({ "pull_request": number, "reviewer": login, "requested": requested }),
            ))
        }
        Err(error) => deterministic("the review request", Stage::Ready, &error),
    }
}
