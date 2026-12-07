//! A run at rest in `human_review` (ORCH-12, 12.3): the `sf run` that
//! starts on it has made the read of ORCH-9, which a merged pull request,
//! a cancel and every row that stops answered before this, and has written
//! the status comment of the stage (GH-4). It then looks for a review that
//! starts a round, and where there is none makes the test-merge of step 2
//! of 12.3 once, and waits for nothing.
//!
//! - **A review that starts a round** (PR-1, ORCH-10). Of the reviews that
//!   the read found, those after the one whose id the row holds (none,
//!   where the read lacks it), the last that requests
//!   changes and whose author is an authorised actor, a User whose
//!   permission the endpoint of SEC-1 answers with write, maintain or
//!   admin. A review of an App or a bot is never asked for (PR-2). Its line
//!   comments are read, and those of authorised actors are kept. A review
//!   whose id the row holds starts no second round.
//! - **The scan** (SEC-13). The body and each line comment kept pass
//!   through the literal-token scan before any of it is written. Where one
//!   holds the value, the run stops in `human_review` (ORCH-11) with a
//!   report that names the place and never the value, and no feedback is
//!   written. The stop is no hit of a candidate: the value came from GitHub
//!   and is in no workspace, so the row records no hit, and once the value
//!   is edited out of the review the next `sf run` starts the round. A `sf
//!   run` that read no token file has nothing to search for, so it starts
//!   no round: the run keeps `human_review`.
//! - **The return** (ORCH-10). It takes the next sequence number of the
//!   run, `<seq>`, since a review is no stage execution. Step 1: the body
//!   and the line comments go into `handoff/feedback/<seq>-human_review.md`.
//!   Step 2: where the issue carries `state:in-review` it gets
//!   `state:in-progress` in its place (7.2), and the status comment takes
//!   the report as its last error. Step 3: one transaction commits the event
//!   and the row at `implement`, with no candidate, with the feedback, with
//!   the human counter one higher and with the id of the review. `sf run`
//!   then starts `implement` itself, without step 4: the review is the
//!   operator's, who ran the command. The next candidate has the published
//!   head as its parent and goes to the same branch and pull request (7.6).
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

use std::collections::VecDeque;

use factory_core::engine::{
    self, Actor, ActorKind, Effect, Event, Rest, Return, ReviewId, ReviewVerdict, Sha, State, Stop,
    Write,
};
use factory_core::implementer::{Feedback, LineComment, ReviewFeedback};
use factory_core::literal_scan::Scan;
use factory_core::readiness::{Account, Authority};
use factory_git::{Branch, Git as _, Oid, TestMerge};
use factory_github::pulls::{Review, ReviewComment};
use factory_store::{NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::{Context, RunDir, mirror};
use super::{Conflict, Outcome, ci, engine_config, engine_run, publish, status, stored_run};
use crate::failpoint;

/// What a run at rest in `human_review` came to.
#[derive(Debug)]
pub(super) enum Rested {
    /// A review started a round: the run is at `implement`, and `sf run`
    /// goes on there (ORCH-10).
    Round,
    /// The run waits, or stopped.
    Ended(Box<Outcome>),
}

/// The state of GitHub of a review that requests changes.
const CHANGES_REQUESTED: &str = "CHANGES_REQUESTED";

/// The run of `row`, which rests in `human_review` with the engine
/// `state`: the round that a review of `reviews` starts, or the test-merge
/// and what follows from it. `edited` says whether the read of ORCH-9 found
/// the title or the body changed after the pull request was ready.
///
/// # Errors
///
/// What failed on the host, in git or in the store, or a read or a write of
/// GitHub that met a failure that the retries of GH-14 did not end: the run
/// keeps `human_review`, and the next `sf run` reads again.
pub(super) async fn rest(
    context: &Context<'_>,
    row: RunRow,
    state: State,
    edited: bool,
    reviews: &[Review],
) -> Result<Rested, String> {
    if let Some(found) = requested(context, &row, reviews).await? {
        return round(context, row, state, found).await;
    }
    merge(context, row, state, edited)
        .await
        .map(|outcome| Rested::Ended(Box::new(outcome)))
}

/// A review by an authorised actor that requests changes and starts a
/// round, with its author and its line comments of authorised actors.
struct Found {
    review: Review,
    author: Account,
    comments: Vec<ReviewComment>,
}

/// The review of `reviews` that starts a round of the run of `row`, where
/// there is one, as the module says.
async fn requested(
    context: &Context<'_>,
    row: &RunRow,
    reviews: &[Review],
) -> Result<Option<Found>, String> {
    let (app, repository) = (context.app, context.repository);
    let Some(pull) = row.pull_request else {
        return Ok(None);
    };
    // A read that lacks the review whose id the row holds starts no round:
    // GitHub deletes no submitted review, and which are later is unknown.
    let later: &[Review] = match row.review {
        None => reviews,
        Some(held) => reviews
            .iter()
            .position(|review| review.id == held.0)
            .map_or(&[], |at| reviews.get(at + 1..).unwrap_or_default()),
    };
    let requests: Vec<(&Review, Account)> = later
        .iter()
        .filter(|review| review.state == CHANGES_REQUESTED)
        .filter_map(|review| Some((review, review.author()?)))
        .collect();
    let unread = |what: &str| {
        let what = what.to_owned();
        move |error: factory_github::gateway::Error| {
            format!(
                "{what} cannot be read: {error}. The run keeps the stage `human_review`, and \
                 the next `sf run` reads again (PR-1)"
            )
        }
    };
    // SEC-1: the permission of each User, and of no other account (PR-2).
    let mut authority = Authority::default();
    app.read_authority(
        repository,
        requests.iter().map(|(_, author)| author),
        &mut authority,
    )
    .await
    .map_err(unread("the permission of a reviewer"))?;
    let Some((review, author)) = requests
        .into_iter()
        .rev()
        .find(|(_, author)| authority.authorises(Some(author)))
    else {
        return Ok(None);
    };
    let comments = app
        .review_comments(repository, pull, review.id)
        .await
        .map_err(unread(&format!(
            "the line comments of the review {}",
            review.id
        )))?;
    app.read_authority(
        repository,
        comments
            .iter()
            .filter_map(|comment| comment.author.as_ref()),
        &mut authority,
    )
    .await
    .map_err(unread("the permission of an author of a line comment"))?;
    let comments = comments
        .into_iter()
        .filter(|comment| authority.authorises(comment.author.as_ref()))
        .collect();
    Ok(Some(Found {
        review: review.clone(),
        author,
        comments,
    }))
}

/// The places where the text of `found` holds a value of `scan` (SEC-13).
fn places(scan: &Scan, found: &Found) -> Vec<String> {
    let mut places = Vec::new();
    if !scan.search(found.review.body.as_bytes()).is_empty() {
        places.push("the body of the review".to_owned());
    }
    for comment in &found.comments {
        if !scan.search(comment.body.as_bytes()).is_empty() {
            let path = String::from_utf8_lossy(&scan.redact(comment.path.as_bytes())).into_owned();
            places.push(format!("a line comment of the review on `{path}`"));
        }
    }
    places
}

/// The round that the review of `found` starts for the run of `row`, or the
/// stop where its text holds the value of the scan, as the module says.
async fn round(
    context: &Context<'_>,
    mut row: RunRow,
    in_review: State,
    found: Found,
) -> Result<Rested, String> {
    let run = row.id;
    let review = found.review.id;
    // SEC-13: no text passes unsearched, and without a token file there is
    // nothing to search for and no session to give it to (16.4).
    let Some(token) = context.token else {
        return Err(format!(
            "the review {review} requests changes, but no token file is named, so its text \
             cannot be searched and no session would take it (SEC-13, 16.4). The run keeps \
             the stage `human_review`"
        ));
    };
    let scan = Scan::new([token.value()]).map_err(|error| error.to_string())?;
    let places = places(&scan, &found);
    let mut detail = json!({
        "review": review,
        "reviewer": found.author.login,
        "commit": found.review.commit.as_ref().map(|commit| &commit.0),
        "comments": found.comments.len(),
    });
    if !places.is_empty() {
        let Outcome::Published { published, .. } = publish::published(context, &row, false, false)?
        else {
            return Err("the run in `human_review` has no pull request to report".to_owned());
        };
        let (state, effects) = engine::step(in_review, Event::ReviewWithheld { run });
        let outcome = Outcome::Withheld {
            run,
            published,
            review,
            places: places.clone(),
        };
        let (shown, outcome) = status::report(context, &mut row, state, effects, outcome).await?;
        let now = shown
            .state
            .runs
            .get(&run)
            .ok_or("the engine lost the run of the review")?;
        row.stage = now.stage;
        row.status = now.status;
        detail["places"] = json!(places);
        detail["rest"] = json!(match now.rest {
            Some(Rest::Stopped(Stop::ReviewHit)) => "withheld",
            _ => "stopped",
        });
        detail["writes"] = Value::from(shown.detail);
        commit(context, &row, "review_round", detail)?;
        return Ok(Rested::Ended(Box::new(outcome)));
    }
    // The return takes the number that the next stage execution takes
    // (ORCH-10): the engine of the stored row, whose writes of this `sf
    // run` took numbers of their own, at rest in `human_review` as
    // `in_review` is.
    let (mut row, next_seq) = stored_run(context.store, run)?;
    let mut state = State::new(engine_config());
    let mut stored = engine_run(&row, next_seq);
    stored.rest = Some(Rest::InReview);
    state.runs.insert(run, stored);
    let kept = status::Kept::of(&row);
    // The published head, which is the next candidate's parent (7.6).
    let head = row
        .pushed_head
        .clone()
        .ok_or("the run in `human_review` has no pushed head on its row (ORCH-6)")?;
    let (state, effects) = engine::step(
        state,
        Event::ReviewSubmitted {
            run,
            review: ReviewId(review),
            reviewer: Actor {
                login: found.author.login.clone(),
                kind: ActorKind::User,
                // Its permission was read above (SEC-1).
                write_permission: true,
            },
            commit: found.review.commit.clone().unwrap_or_else(|| head.clone()),
            verdict: ReviewVerdict::ChangesRequested,
        },
    );
    let now = state
        .runs
        .get(&run)
        .cloned()
        .ok_or("the engine lost the run of the review")?;
    let seq = match (now.rest, now.feedback) {
        (Some(Rest::Returned), Some(feedback)) => feedback.activity.seq,
        (rest, _) => {
            return Err(format!(
                "the engine did not return the run on the review {review}: it is at the stage \
                 `{}`, at rest as {rest:?}",
                now.stage.name()
            ));
        }
    };
    // ORCH-10, step 1: the feedback, before the transaction that names it.
    let feedback = ReviewFeedback::new(
        (review, &found.author.login, &head.0),
        &found.review.body,
        found
            .comments
            .iter()
            .map(|comment| LineComment {
                author: comment
                    .author
                    .as_ref()
                    .map(|author| author.login.clone())
                    .unwrap_or_default(),
                path: comment.path.clone(),
                line: comment.line,
                body: comment.body.clone(),
            })
            .collect(),
    );
    let dirs = RunDir::new(context.config.data_dir.as_path(), run);
    let name = format!("{seq}-human_review.md");
    let feedback_file = dirs.feedback().join(&name);
    std::fs::create_dir_all(dirs.feedback())
        .map_err(|error| format!("cannot create {}: {error}", dirs.feedback().display()))?;
    std::fs::write(&feedback_file, Feedback::Review(feedback).render())
        .map_err(|error| format!("cannot write {}: {error}", feedback_file.display()))?;
    failpoint::hit("review-return-feedback");
    detail["feedback"] = json!(name);
    // ORCH-10, step 2: the label of 7.2, and then the status comment.
    let mut state = state;
    let mut pending: VecDeque<Effect> = effects.into();
    let mut others = Vec::new();
    let mut stop = None;
    while let Some(effect) = pending.pop_front() {
        let Effect::Write {
            id,
            write: Write::LeaveReview,
        } = effect
        else {
            others.push(effect);
            continue;
        };
        let written = ci::leave_review(context, &row).await?;
        failpoint::hit("review-return-label");
        detail["label"] = written.detail.clone();
        let (next, more) = engine::step(
            state,
            Event::WriteCompleted {
                effect: id,
                outcome: written.outcome,
            },
        );
        state = next;
        pending.extend(more);
        stop = written.stop;
    }
    let now = state
        .runs
        .get(&run)
        .ok_or("the engine lost the run of the review")?;
    row.stage = now.stage;
    row.rounds = now.rounds;
    let outcome = match stop {
        // The label write failed, which undid the return: the run stops in
        // `human_review` (ORCH-11).
        Some(stop) => Outcome::Stopped {
            run,
            stage: now.stage,
            status: now.status,
            stop,
        },
        None => {
            // ORCH-6: the row holds no candidate after a return.
            row.feedback = Some(name);
            row.candidate = None;
            Outcome::Returned {
                run,
                cause: Return::ChangesRequested,
                feedback: feedback_file,
                session: None,
                wait: None,
            }
        }
    };
    let (outcome, written) =
        status::reported(context, &mut row, kept, state, others, outcome).await?;
    if let Some(written) = written {
        detail["writes"] = written;
    }
    let returned = matches!(outcome, Outcome::Returned { .. });
    detail["rest"] = json!(if returned { "returned" } else { "stopped" });
    // ORCH-10, step 3: with the id of the review, which starts no second
    // round (ORCH-6).
    if returned {
        row.review = Some(ReviewId(review));
    }
    commit(context, &row, "review_round", detail)?;
    failpoint::hit("review-returned");
    Ok(if returned {
        Rested::Round
    } else {
        Rested::Ended(Box::new(outcome))
    })
}

/// The test-merge of the run of `row`, which rests in `human_review` with
/// the engine `state`, and what follows from it.
async fn merge(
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
            commit(context, &row, "test_merge", detail)?;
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
    commit(context, &row, "test_merge", detail)?;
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

/// Commits the event `kind` with `detail`, and the row.
fn commit(context: &Context<'_>, row: &RunRow, kind: &str, detail: Value) -> Result<(), String> {
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: row.id,
                at: context.clock.now(),
                kind: kind.to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())
}
