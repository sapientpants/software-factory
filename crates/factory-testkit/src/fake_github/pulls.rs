//! The pull requests of `fake-github`, as GitHub documents the calls of
//! publish (9.4), of the read and the cancel of ORCH-9 and of `ready`
//! (7.3): `GET /repos/{o}/{r}/pulls` with `head` and `state`, `POST
//! /repos/{o}/{r}/pulls`, `GET` and `PATCH /repos/{o}/{r}/pulls/{n}`, `GET
//! /repos/{o}/{r}/pulls/{n}/reviews`, `GET
//! /repos/{o}/{r}/pulls/{n}/reviews/{id}/comments`, `GET` and `POST
//! /repos/{o}/{r}/pulls/{n}/requested_reviewers`, and the GraphQL mutation
//! `markPullRequestReadyForReview` by the node id of a pull request. No
//! probe wrote or read a pull request, so none of the answers was observed.
//!
//! A review is requested from an account with a role on the repository
//! alone, the collaborators that GitHub documents; any other gets a `422`.
//! A review that an account submits takes it off the requested reviewers,
//! as GitHub documents.
//!
//! A pull request is an issue too, with the number of that issue: its
//! labels are read and changed with the calls of an issue's labels. A
//! `PATCH` with a `state` closes it or opens it again; a test merges one,
//! closes one, or reviews one as a human would.

use std::time::SystemTime;

use serde_json::{Value, json};

use super::repository::{Actor, Issue, Repository};
use super::{State, error, percent_decoded};
use hyper::StatusCode;

/// Where a pull request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullState {
    Open,
    /// Closed without a merge.
    Closed,
    Merged,
}

/// A review of a pull request, as a human submits one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: u64,
    pub user: Actor,
    /// `APPROVED`, `CHANGES_REQUESTED` or `COMMENTED`, as GitHub spells it.
    pub state: String,
    /// The head that it was submitted on.
    pub commit: String,
    pub body: String,
    /// Its line comments, each with its id.
    pub comments: Vec<(u64, StoredComment)>,
    /// When it was submitted, by the fake's clock.
    pub submitted: SystemTime,
}

/// A line comment of a review, as the fake keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredComment {
    pub user: Actor,
    pub path: String,
    pub line: Option<u64>,
    pub body: String,
}

/// A review that a test submits with a body and line comments (PR-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Submitted<'a> {
    pub user: &'a Actor,
    /// `APPROVED`, `CHANGES_REQUESTED` or `COMMENTED`.
    pub state: &'a str,
    pub body: &'a str,
    pub comments: &'a [LineComment<'a>],
}

/// A line comment of a [`Submitted`] review. Its author can be another
/// account than the review's, as a reply in its thread is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineComment<'a> {
    pub user: &'a Actor,
    pub path: &'a str,
    /// Its line in the current diff; `None` for one on no line of it.
    pub line: Option<u64>,
    pub body: &'a str,
}

/// A pull request that the fake holds.
pub(super) struct Pull {
    head: String,
    base: String,
    title: String,
    body: String,
    draft: bool,
    author: Actor,
    state: PullState,
    /// The head when it was closed or merged, which GitHub keeps after the
    /// branch is gone.
    last_head: Option<String>,
    reviews: Vec<Review>,
    /// The logins that a review is requested from.
    requested: Vec<String>,
    /// When it was marked ready for review, each time, by the fake's clock.
    ready: Vec<SystemTime>,
}

/// The prefix of the node id of a pull request; the number follows it.
pub(super) const PULL_NODE: &str = "PR_kwDOfake";

impl Pull {
    /// The head that GitHub gives: the branch's while it is open.
    fn head_sha(&self, repository: &Repository) -> Option<String> {
        match self.state {
            PullState::Open => repository.git.head(&self.head),
            PullState::Closed | PullState::Merged => self.last_head.clone(),
        }
    }

    /// Closes it, or merges it, at the head of its branch.
    fn end(&mut self, head: Option<String>, state: PullState) {
        if self.state == PullState::Open {
            self.last_head = head;
            self.state = state;
        }
    }
}

/// A pull request as a test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    /// The head branch.
    pub head: String,
    /// The base branch.
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
    /// The labels of its issue.
    pub labels: Vec<String>,
    pub state: PullState,
    /// The logins that a review is requested from.
    pub requested: Vec<String>,
}

/// Every pull request of `repository`, by its number.
pub(super) fn listed(repository: &Repository) -> Vec<PullRequest> {
    repository
        .pulls
        .iter()
        .map(|(number, pull)| PullRequest {
            number: *number,
            head: pull.head.clone(),
            base: pull.base.clone(),
            title: pull.title.clone(),
            body: pull.body.clone(),
            draft: pull.draft,
            labels: repository
                .issues
                .get(number)
                .map(|issue| issue.labels().to_vec())
                .unwrap_or_default(),
            state: pull.state,
            requested: pull.requested.clone(),
        })
        .collect()
}

/// The JSON of the pull request `number` of the repository `name`.
fn json(name: &str, number: u64, pull: &Pull, head_sha: Option<&str>) -> Value {
    let (owner, _) = name.split_once('/').unwrap_or((name, ""));
    let state = if pull.state == PullState::Open {
        "open"
    } else {
        "closed"
    };
    json!({
        "number": number,
        "node_id": format!("{PULL_NODE}{number}"),
        "html_url": format!("https://github.com/{name}/pull/{number}"),
        "state": state,
        "merged": pull.state == PullState::Merged,
        "draft": pull.draft,
        "title": pull.title,
        "body": pull.body,
        "user": pull.author.rest(),
        "head": { "ref": pull.head, "sha": head_sha, "label": format!("{owner}:{}", pull.head) },
        "base": { "ref": pull.base, "label": format!("{owner}:{}", pull.base) },
    })
}

/// `GET /repos/{o}/{r}/pulls`: the pull requests of the head
/// `owner:branch` where the query names one, in the `state` that it names,
/// `open` where it names none, the newest first, as GitHub documents it.
pub(super) fn list(repository: &Repository, name: &str, query: &str) -> Value {
    let parameter = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(found, _)| *found == key)
            .map(|(_, value)| percent_decoded(value))
    };
    let state = parameter("state").unwrap_or_else(|| "open".to_owned());
    let (owner, _) = name.split_once('/').unwrap_or((name, ""));
    let head = parameter("head");
    repository
        .pulls
        .iter()
        .rev()
        .filter(|(_, pull)| match state.as_str() {
            "all" => true,
            "closed" => pull.state != PullState::Open,
            _ => pull.state == PullState::Open,
        })
        .filter(|(_, pull)| {
            head.as_ref()
                .is_none_or(|head| *head == format!("{owner}:{}", pull.head))
        })
        .map(|(number, pull)| json(name, *number, pull, pull.head_sha(repository).as_deref()))
        .collect()
}

/// `GET /repos/{o}/{r}/pulls/{n}`: the pull request, with `merged`, as
/// GitHub documents it; `404 Not Found` for a number that is none.
pub(super) fn get(repository: &Repository, name: &str, number: &str) -> (StatusCode, Value) {
    let found = number
        .parse::<u64>()
        .ok()
        .and_then(|number| Some((number, repository.pulls.get(&number)?)));
    match found {
        Some((number, pull)) => (
            StatusCode::OK,
            json(name, number, pull, pull.head_sha(repository).as_deref()),
        ),
        None => error(StatusCode::NOT_FOUND, "Not Found"),
    }
}

/// `GET /repos/{o}/{r}/pulls/{n}/reviews`: its reviews, the oldest first,
/// as GitHub documents it; `404 Not Found` for a number that is none.
pub(super) fn reviews(repository: &Repository, number: &str) -> (StatusCode, Value) {
    let Some(pull) = number
        .parse::<u64>()
        .ok()
        .and_then(|number| repository.pulls.get(&number))
    else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    let reviews = pull
        .reviews
        .iter()
        .map(|review| {
            json!({
                "id": review.id,
                "user": review.user.rest(),
                "state": review.state,
                "commit_id": review.commit,
                "body": review.body,
                "submitted_at": super::iso(review.submitted),
            })
        })
        .collect();
    (StatusCode::OK, reviews)
}

/// `GET /repos/{o}/{r}/pulls/{n}/reviews/{id}/comments`: the line comments
/// of the review, in the order submitted, as GitHub documents it; `404 Not
/// Found` for a pull request or a review that is none.
pub(super) fn review_comments(
    repository: &Repository,
    number: &str,
    review: &str,
) -> (StatusCode, Value) {
    let found = number
        .parse::<u64>()
        .ok()
        .and_then(|number| repository.pulls.get(&number))
        .zip(review.parse::<u64>().ok())
        .and_then(|(pull, id)| pull.reviews.iter().find(|review| review.id == id));
    let Some(review) = found else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    let comments = review
        .comments
        .iter()
        .map(|(id, comment)| {
            json!({
                "id": id,
                "pull_request_review_id": review.id,
                "user": comment.user.rest(),
                "path": comment.path,
                "line": comment.line,
                "commit_id": review.commit,
                "body": comment.body,
            })
        })
        .collect();
    (StatusCode::OK, comments)
}

/// What a test does to a pull request as a human.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullChange<'a> {
    /// Merges it at the head of its branch. Where its base is the default
    /// branch, it closes each issue that its body closes with `Closes #n`,
    /// as GitHub's closing keywords do.
    Merge,
    /// Merges it as [`PullChange::Merge`] does, and closes no issue, as in
    /// a repository whose auto-close setting is off (12.3).
    MergeWithoutClosing,
    /// Closes it without a merge.
    Close,
    /// Submits a review of this actor, in this state as GitHub spells it,
    /// on the head of its branch, with no body and no line comment.
    Review(&'a Actor, &'a str),
    /// Submits a review with its body and its line comments, on the head of
    /// its branch.
    Submit(Submitted<'a>),
}

/// Makes `change` to the pull request `number` of `repository` at `now`; a
/// review takes the id `id`, and its line comments the ids `comment_ids`,
/// in order. The issues that a merge closes are given back.
pub(super) fn change(
    repository: &mut Repository,
    number: u64,
    change: PullChange<'_>,
    (id, comment_ids, now): (u64, &[u64], SystemTime),
) -> Vec<u64> {
    let default = repository.git.default_branch().to_owned();
    let Some(head) = repository
        .pulls
        .get(&number)
        .map(|pull| repository.git.head(&pull.head))
    else {
        return Vec::new();
    };
    let Some(pull) = repository.pulls.get_mut(&number) else {
        return Vec::new();
    };
    match change {
        PullChange::Merge => {
            let open = pull.state == PullState::Open;
            pull.end(head, PullState::Merged);
            if !open || pull.base != default {
                return Vec::new();
            }
            closed_by(&pull.body)
        }
        PullChange::MergeWithoutClosing => {
            pull.end(head, PullState::Merged);
            Vec::new()
        }
        PullChange::Close => {
            pull.end(head, PullState::Closed);
            Vec::new()
        }
        PullChange::Review(user, state) => {
            pull.requested.retain(|login| *login != user.rest_login());
            pull.reviews.push(Review {
                id,
                user: user.clone(),
                state: state.to_owned(),
                commit: head.unwrap_or_default(),
                body: String::new(),
                comments: Vec::new(),
                submitted: now,
            });
            Vec::new()
        }
        PullChange::Submit(submitted) => {
            pull.requested
                .retain(|login| *login != submitted.user.rest_login());
            let comments = comment_ids
                .iter()
                .zip(submitted.comments)
                .map(|(id, comment)| {
                    (
                        *id,
                        StoredComment {
                            user: comment.user.clone(),
                            path: comment.path.to_owned(),
                            line: comment.line,
                            body: comment.body.to_owned(),
                        },
                    )
                })
                .collect();
            pull.reviews.push(Review {
                id,
                user: submitted.user.clone(),
                state: submitted.state.to_owned(),
                commit: head.unwrap_or_default(),
                body: submitted.body.to_owned(),
                comments,
                submitted: now,
            });
            Vec::new()
        }
    }
}

/// Edits the review `review` of the pull request `number`, as its author
/// does on GitHub: its body where `body` names one, and the text of each
/// line comment that `comments` names by its index.
pub(super) fn edit_review(
    repository: &mut Repository,
    number: u64,
    review: u64,
    body: Option<&str>,
    comments: &[(usize, &str)],
) {
    let Some(found) = repository
        .pulls
        .get_mut(&number)
        .and_then(|pull| pull.reviews.iter_mut().find(|found| found.id == review))
    else {
        return;
    };
    if let Some(body) = body {
        body.clone_into(&mut found.body);
    }
    for (index, text) in comments {
        if let Some((_, comment)) = found.comments.get_mut(*index) {
            (*text).clone_into(&mut comment.body);
        }
    }
}

/// The issues that `body` closes with `Closes #n`.
fn closed_by(body: &str) -> Vec<u64> {
    body.match_indices("Closes #")
        .filter_map(|(at, keyword)| {
            let digits: String = body[at + keyword.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .collect()
}

/// `POST /repos/{o}/{r}/pulls` as `bot`: a `422` where the head or the base
/// is no branch, or an open pull request has the head already, with
/// GitHub's documented message for the last.
pub(super) fn create(
    state: &mut State,
    name: &str,
    bot: &Actor,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let field = |key: &str| body.and_then(|body| body.get(key)).and_then(Value::as_str);
    let (Some(title), Some(head), Some(base)) = (field("title"), field("head"), field("base"))
    else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Validation Failed");
    };
    let text = field("body").unwrap_or_default().to_owned();
    let draft = body
        .and_then(|body| body.get("draft"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = state.now;
    let repository = state.repository(name);
    if repository.git.head(head).is_none() || repository.git.head(base).is_none() {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Validation Failed");
    }
    if repository
        .pulls
        .values()
        .any(|pull| pull.head == head && pull.state == PullState::Open)
    {
        let (owner, _) = name.split_once('/').unwrap_or((name, ""));
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("Validation Failed: A pull request already exists for {owner}:{head}."),
        );
    }
    let number = repository
        .issues
        .last_key_value()
        .map_or(1, |(last, _)| last + 1);
    repository
        .issues
        .insert(number, Issue::new(now, Some(bot.clone()), title, &text));
    let pull = Pull {
        head: head.to_owned(),
        base: base.to_owned(),
        title: title.to_owned(),
        body: text,
        draft,
        author: bot.clone(),
        state: PullState::Open,
        last_head: None,
        reviews: Vec::new(),
        requested: Vec::new(),
        ready: Vec::new(),
    };
    let answer = json(name, number, &pull, repository.git.head(head).as_deref());
    repository.pulls.insert(number, pull);
    (StatusCode::CREATED, answer)
}

/// `PATCH /repos/{o}/{r}/pulls/{n}`: the title, the body and the `state`
/// that the request names. A `state` of `closed` closes an open pull
/// request, and `open` opens again one that is closed and not merged.
pub(super) fn update(
    state: &mut State,
    name: &str,
    number: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Ok(number) = number.parse::<u64>() else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    let repository = state.repository(name);
    let Some(head) = repository
        .pulls
        .get(&number)
        .map(|pull| repository.git.head(&pull.head))
    else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    if let Some(pull) = repository.pulls.get_mut(&number) {
        let field = |key: &str| body.and_then(|body| body.get(key)).and_then(Value::as_str);
        if let Some(title) = field("title") {
            title.clone_into(&mut pull.title);
        }
        if let Some(text) = field("body") {
            text.clone_into(&mut pull.body);
        }
        match field("state") {
            Some("closed") => pull.end(head, PullState::Closed),
            Some("open") if pull.state == PullState::Closed => {
                pull.state = PullState::Open;
                pull.last_head = None;
            }
            _ => {}
        }
    }
    let pull = repository.pulls.get(&number);
    pull.map_or_else(
        || error(StatusCode::NOT_FOUND, "Not Found"),
        |pull| {
            let sha = pull.head_sha(repository);
            (StatusCode::OK, json(name, number, pull, sha.as_deref()))
        },
    )
}

/// `GET /repos/{o}/{r}/pulls/{n}/requested_reviewers`: the accounts that a
/// review is requested from, and no team, as GitHub documents it.
pub(super) fn requested(
    repository: &Repository,
    accounts: &std::collections::BTreeMap<String, Actor>,
    number: &str,
) -> (StatusCode, Value) {
    let Some(pull) = number
        .parse::<u64>()
        .ok()
        .and_then(|number| repository.pulls.get(&number))
    else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    let users: Vec<Value> = pull
        .requested
        .iter()
        .map(|login| {
            accounts
                .get(login)
                .map_or_else(|| json!({ "login": login }), Actor::rest)
        })
        .collect();
    (StatusCode::OK, json!({ "users": users, "teams": [] }))
}

/// `POST /repos/{o}/{r}/pulls/{n}/requested_reviewers`: each login of
/// `reviewers` is requested where it is not already, and the pull request
/// is the answer, with `201`. A login with no role on the repository gets
/// the `422` that GitHub documents, and nothing is requested.
pub(super) fn request(
    state: &mut State,
    name: &str,
    number: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Ok(number) = number.parse::<u64>() else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    let logins: Vec<String> = body
        .and_then(|body| body.get("reviewers"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let repository = state.repository(name);
    if !repository.pulls.contains_key(&number) {
        return error(StatusCode::NOT_FOUND, "Not Found");
    }
    if logins.is_empty()
        || logins
            .iter()
            .any(|login| !repository.roles.contains_key(login))
    {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Reviews may only be requested from collaborators. One or more of the users or \
             teams you specified is not a collaborator of the repository.",
        );
    }
    let sha = repository
        .pulls
        .get(&number)
        .and_then(|pull| pull.head_sha(repository));
    let Some(pull) = repository.pulls.get_mut(&number) else {
        return error(StatusCode::NOT_FOUND, "Not Found");
    };
    for login in logins {
        if !pull.requested.contains(&login) {
            pull.requested.push(login);
        }
    }
    (
        StatusCode::CREATED,
        json(name, number, pull, sha.as_deref()),
    )
}

/// The mutation `markPullRequestReadyForReview` on the pull request whose
/// node id is `id` in a repository of `names`: it is a draft no longer. The
/// number of the pull request and whether it is still a draft, where there
/// is one; the repository must be one that `writes` lets the caller write
/// pull requests to.
pub(super) fn mark_ready(
    state: &mut State,
    names: &[String],
    id: &str,
    writes: impl Fn(&State, &str) -> bool,
) -> Option<Result<(u64, bool), ()>> {
    let number = id.strip_prefix(PULL_NODE)?.parse::<u64>().ok()?;
    let name = names.iter().find(|name| {
        state
            .repositories
            .get(*name)
            .is_some_and(|repository| repository.pulls.contains_key(&number))
    })?;
    if !writes(state, name) {
        return Some(Err(()));
    }
    let now = state.now;
    let pull = state.repository(name).pulls.get_mut(&number)?;
    if pull.draft {
        pull.ready.push(now);
    }
    pull.draft = false;
    Some(Ok((number, pull.draft)))
}

/// `GET /repos/{o}/{r}/issues/{n}/events` of a pull request: a
/// `ready_for_review` event for each time that it was marked ready, the
/// oldest first, each with its `id`, `event` and `created_at`, as GitHub
/// documents the event, which was not observed. `None` for a number that is
/// no pull request.
pub(super) fn events(repository: &Repository, number: u64) -> Option<Value> {
    let pull = repository.pulls.get(&number)?;
    Some(
        pull.ready
            .iter()
            .enumerate()
            .map(|(index, at)| {
                json!({
                    "id": index + 1,
                    "event": "ready_for_review",
                    "created_at": super::iso(*at),
                })
            })
            .collect(),
    )
}
