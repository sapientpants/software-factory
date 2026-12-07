//! A run at rest in `human_review` (ORCH-12, 12.3): the `sf run` that
//! starts on it has made the read of ORCH-9, which a merged pull request,
//! a cancel and every row that stops answered before this, and has written
//! the status comment of the stage (GH-4). It then makes the test-merge of
//! step 2 of 12.3 once, and waits for nothing.
//!
//! - **The test-merge.** The host fetches the repository into its mirror
//!   and the default branch from the mirror into `host.git` (WS-10), and
//!   merges the head that the factory last pushed into the head of the
//!   default branch there, as [`factory_git::Git::test_merge`] says: with
//!   no in-tree attribute, and with the tests of WS-12 and WS-13 on the
//!   tree of a clean merge, with the tree of the default-branch head as the
//!   base tree. Nothing is committed, pushed or written to the branch, so an
//!   approval stays on the head that the human saw (12.3).
//! - **A conflict**, or a tree that fails a test of WS-12 or WS-13: the run
//!   stops in `human_review`, with the report in the status comment as its
//!   last error (ORCH-11). The way on is to cancel and approve the issue
//!   again: the base update of 12.4 is M2's.
//! - **Anything else**, an approval included: under the strategy `human`
//!   the human merges (12.3), so `sf run` reports that the run waits, and
//!   exits with 0. The next `sf run` on the issue finds the merge and
//!   finishes the run (ORCH-9).
//!
//! The result is committed with the row in one transaction, with an event
//! that holds the two heads and what the merge found.

use factory_core::engine::{self, Event, Rest, Sha, State, Stop};
use factory_git::{Branch, Git as _, Oid, TestMerge};
use factory_store::{NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::{Context, RunDir, mirror};
use super::{Conflict, Outcome, publish, status};

/// The test-merge of the run of `row`, which rests in `human_review` with
/// the engine `state`, and what follows from it. `edited` says whether the
/// read of ORCH-9 found the title or the body changed after the pull
/// request was ready.
///
/// # Errors
///
/// What failed on the host, in git or in the store, or a read or a write of
/// GitHub that met a failure that the retries of GH-14 did not end: the run
/// keeps `human_review`, and the next `sf run` makes the test-merge again.
pub(super) async fn rest(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    edited: bool,
) -> Result<Outcome, String> {
    let run = row.id;
    let head = row
        .pushed_head
        .clone()
        .ok_or("the run rests in `human_review` with no pushed head on its row (ORCH-6)")?;
    let (onto, merged) = test_merge(context, &row, &head).await?;
    let Outcome::Published { published, .. } = publish::published(context, &row, false, false)?
    else {
        return Err("the run in `human_review` has no pull request to report".to_owned());
    };
    let mut detail = json!({
        "head": head.0,
        "onto": onto.0,
    });
    let outcome = match merged {
        TestMerge::Clean(tree) => {
            detail["outcome"] = json!("clean");
            detail["tree"] = json!(tree.as_str());
            commit(context, &row, detail)?;
            return Ok(Outcome::Waiting {
                run,
                published,
                onto,
                tree: Sha(tree.as_str().to_owned()),
                edited,
            });
        }
        TestMerge::Conflicted(paths) => {
            detail["outcome"] = json!("conflicted");
            let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
            detail["paths"] = json!(paths);
            Conflict {
                head,
                onto,
                paths,
                rejections: Vec::new(),
            }
        }
        TestMerge::Rejected { tree, rejections } => {
            detail["outcome"] = json!("rejected");
            detail["tree"] = json!(tree.as_str());
            let rejections: Vec<String> = rejections.iter().map(ToString::to_string).collect();
            detail["rejections"] = json!(rejections);
            Conflict {
                head,
                onto,
                paths: Vec::new(),
                rejections,
            }
        }
    };
    // ORCH-11: the stop, with its report in the status comment.
    let (state, effects) = engine::step(state, Event::MergeConflicted { run });
    let outcome = Outcome::Conflicted {
        run,
        published,
        conflict: outcome,
    };
    let (shown, outcome) = status::report(context, &mut row, state, effects, outcome).await?;
    let now = shown
        .state
        .runs
        .get(&run)
        .ok_or("the engine lost the run of the test-merge")?;
    row.stage = now.stage;
    row.status = now.status;
    detail["rest"] = json!(match now.rest {
        Some(Rest::Stopped(Stop::MergeConflict)) => "merge_conflict",
        Some(Rest::Stopped(_)) => "stopped",
        _ => "waiting",
    });
    detail["writes"] = Value::from(shown.detail);
    commit(context, &row, detail)?;
    Ok(outcome)
}

/// Step 2 of 12.3 in `host.git` of the run of `row`, on `head`: the head
/// of the default branch that it merged into, and what it found.
async fn test_merge(
    context: &Context<'_>,
    row: &RunRow,
    head: &Sha,
) -> Result<(Sha, TestMerge), String> {
    let git = context.sessions.git;
    let host_git = RunDir::new(context.config.data_dir.as_path(), row.id).host_git();
    if !host_git.exists() {
        return Err(format!(
            "`host.git` of the run is not at {}, so no test-merge can be made (12.3, WS-10)",
            host_git.display()
        ));
    }
    let repository = context.repository;
    let default = context
        .app
        .default_branch(repository)
        .await
        .map_err(|error| format!("the default branch of {repository} cannot be read: {error}"))?;
    let default = Branch::new(&default).map_err(|error| error.to_string())?;
    let mirror = mirror(context);
    let remote = (context.sessions.remote)(repository)?;
    git.fetch_mirror(&mirror, &remote)
        .await
        .map_err(|error| format!("the mirror of {repository} cannot be fetched: {error}"))?;
    // WS-10: the default branch, before every test-merge.
    git.fetch_into_host(&host_git, &mirror, std::slice::from_ref(&default))
        .await
        .map_err(|error| {
            format!("the default branch cannot be fetched into `host.git`: {error}")
        })?;
    let onto = git
        .branch_head(&host_git, &default)
        .await
        .map_err(|error| format!("the head of `{}` cannot be read: {error}", default.as_str()))?;
    let head = Oid::parse(&head.0).map_err(|error| error.to_string())?;
    let merged = git
        .test_merge(&host_git, &head, &onto)
        .await
        .map_err(|error| format!("the test-merge cannot be made (12.3): {error}"))?;
    Ok((Sha(onto.as_str().to_owned()), merged))
}

/// Commits the event of the test-merge with `detail`, and the row.
fn commit(context: &Context<'_>, row: &RunRow, detail: Value) -> Result<(), String> {
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: row.id,
                at: context.clock.now(),
                kind: "test_merge".to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())
}
