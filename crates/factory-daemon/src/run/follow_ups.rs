//! The write of `publish` that files the follow-ups of a run (WI-5, WI-6,
//! 8.5):
//! what the implementer reported in the `follow_ups` of the result that the
//! candidate was captured from, each filed as a new issue in `state:triage`
//! with `factory:origin`, up to the cap of a run, before the pull request is
//! written, so that its body names them (11.6).
//!
//! - **The key.** Before it files anything the write lists the issues that
//!   the App created since an hour *(tunable)* before the claim (P-55),
//!   which takes in a host
//!   clock ahead of GitHub's, and reads the marker on the first line of each
//!   body (8.5). Those of this run are filed already. A follow-up whose
//!   title, as it is written, is that of one of them is not filed again
//!   (`factory_core::follow_up`), so a delivery that is cut off after GitHub
//!   took a create, and is made again, files no issue twice; nor does a
//!   later round whose result names the same follow-up.
//! - **The issue.** Its body starts with the marker, then the host's line
//!   that names the source issue by its number, which GitHub links both
//!   ways, and then the implementer's text in a fenced block (GH-5a). The
//!   title is the implementer's, neutralised. Every follow-up to be filed
//!   takes the search of the literal-token scan before the first is
//!   created, and a hit stops the run with none of them written (SEC-13). The labels are added at the creation, by the App: two of
//!   the labels that the label read of GH-3a found at the start of
//!   `sf run`, which claims nothing where one is missing. The factory never
//!   applies `state:ready` (6.5).
//! - **The record.** What the write found and filed goes to
//!   `follow-ups.json` of the run directory, which the body of the pull
//!   request reads (11.6), and to the result of the write in the journal.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use factory_core::engine::Stage;
use factory_core::follow_up::{self, Filed as Found, plan, read_marker};
use factory_core::implementer::FollowUp;
use factory_core::labels::{ORIGIN, TRIAGE};
use factory_github::gateway::{Error as GitHubError, Scope};
use factory_github::text::Text;
use factory_store::{RunRow, Store as _};
use serde_json::json;

use super::implement::{Context, RunDir};
use super::manifest::{Filed, FiledIssue, implementer_result};
use super::publish::hit;
use super::{Written, deterministic, run_id_text};
use crate::failpoint;

/// How far before the claim the lookup lists from, for a host clock ahead
/// of GitHub's (WI-5) *(tunable)*.
const SKEW: Duration = Duration::from_secs(3600);

/// Files the follow-ups of the result for the candidate of `row` under the
/// key of 8.5, and gives the result of the write.
///
/// # Errors
///
/// What failed on the host, or a failure of GitHub that is no
/// Deterministic one (8.6): the run then keeps the stage `publish`, which
/// the next `sf run` starts over.
pub(super) async fn file(
    context: &Context<'_>,
    row: &mut RunRow,
    scope: Scope,
) -> Result<Written, String> {
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    let activities = context
        .store
        .activities(row.id)
        .map_err(|error| error.to_string())?;
    let (path, result) = implementer_result(&dirs.stages(), &activities)?;
    let follow_ups: Vec<FollowUp> = serde_json::from_value(result["follow_ups"].clone())
        .map_err(|error| format!("{} holds no follow-ups: {error}", path.display()))?;

    // 8.5: what the run filed already, by the markers of the App's issues.
    let run = run_id_text(row.id);
    let since = UNIX_EPOCH + Duration::from_millis(row.claimed_at.0);
    let since = since.checked_sub(SKEW).unwrap_or(SystemTime::UNIX_EPOCH);
    let created = match context.app.created_issues(context.repository, since).await {
        Ok(created) => created,
        Err(error) => {
            return deterministic("the lookup of the follow-up issues", Stage::Publish, &error);
        }
    };
    let mut found: Vec<Found> = created
        .into_iter()
        .filter_map(|issue| {
            let (marked, index) = read_marker(&issue.body)?;
            (marked == run).then_some(Found {
                index,
                number: issue.number,
                title: issue.title,
            })
        })
        .collect();
    found.sort_by_key(|filed| filed.index);
    let found_numbers: Vec<u64> = found.iter().map(|filed| filed.number).collect();

    let plan = plan(&follow_ups, &found);
    let bodies: Vec<Text> = plan
        .to_file
        .iter()
        .map(|one| {
            Text::new(format!(
                "{}\nThe factory filed this issue from run `{run}` of #{}: its implementer \
                 reported it as work outside that issue (6.5). It is in `state:triage`, and \
                 the factory works on it only once an authorised actor applies \
                 `state:ready`.\n\nWhat the implementer wrote:\n\n",
                follow_up::marker(&run, one.index),
                row.issue.number,
            ))
            .fenced(one.follow_up.body.as_str(), follow_up::BODY_CAP)
        })
        .collect();
    // WI-5: every follow-up is searched before the first is filed.
    for (one, body) in plan.to_file.iter().zip(&bodies) {
        match context
            .app
            .search_follow_up(one.index, &one.follow_up.title, body)
        {
            Ok(()) => {}
            Err(GitHubError::Credential { surface }) => return Ok(hit(row, surface)),
            Err(error) => {
                return deterministic("the text of a follow-up issue", Stage::Publish, &error);
            }
        }
    }
    let mut made = Vec::new();
    for (one, body) in plan.to_file.iter().zip(&bodies) {
        let filed = context
            .app
            .create_follow_up(
                scope,
                context.repository,
                one.index,
                &one.follow_up.title,
                body,
                &[TRIAGE, ORIGIN],
            )
            .await;
        let number = match filed {
            Ok(number) => number,
            Err(GitHubError::Credential { surface }) => return Ok(hit(row, surface)),
            Err(error) => {
                return deterministic("the create of a follow-up issue", Stage::Publish, &error);
            }
        };
        failpoint::hit("create-follow-up");
        made.push((one.index, number));
    }

    let mut issues: Vec<FiledIssue> = found
        .iter()
        .map(|filed| (filed.index, filed.number))
        .chain(made.iter().copied())
        .map(|(index, number)| FiledIssue { index, number })
        .collect();
    issues.sort_by_key(|issue| issue.index);
    Filed {
        issues,
        left_out: plan.left_out,
    }
    .write(&dirs.root)?;
    Ok(Written::succeeded(json!({
        "found": found_numbers,
        "filed": made.iter().map(|(_, number)| number).collect::<Vec<_>>(),
        "repeated": plan.repeated,
        "left_out": plan.left_out,
    })))
}
