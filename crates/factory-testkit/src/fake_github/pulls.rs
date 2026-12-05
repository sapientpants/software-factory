//! The pull requests of `fake-github`, as GitHub documents the calls of
//! publish (9.4): `GET /repos/{o}/{r}/pulls` with `head` and `state`, `POST
//! /repos/{o}/{r}/pulls` and `PATCH /repos/{o}/{r}/pulls/{n}`. No probe
//! wrote a pull request, so none of the answers was observed.
//!
//! A pull request is an issue too, with the number of that issue: its
//! labels are read and changed with the calls of an issue's labels. No call
//! of the fake closes one, so every pull request is open.

use serde_json::{Value, json};

use super::repository::{Actor, Issue, Repository};
use super::{State, error, percent_decoded};
use hyper::StatusCode;

/// A pull request that the fake holds.
pub(super) struct Pull {
    head: String,
    base: String,
    title: String,
    body: String,
    draft: bool,
    author: Actor,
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
        })
        .collect()
}

/// The JSON of the pull request `number` of the repository `name`.
fn json(name: &str, number: u64, pull: &Pull, head_sha: Option<&str>) -> Value {
    let (owner, _) = name.split_once('/').unwrap_or((name, ""));
    json!({
        "number": number,
        "html_url": format!("https://github.com/{name}/pull/{number}"),
        "state": "open",
        "draft": pull.draft,
        "title": pull.title,
        "body": pull.body,
        "user": pull.author.rest(),
        "head": { "ref": pull.head, "sha": head_sha, "label": format!("{owner}:{}", pull.head) },
        "base": { "ref": pull.base, "label": format!("{owner}:{}", pull.base) },
    })
}

/// `GET /repos/{o}/{r}/pulls`: the pull requests of the head
/// `owner:branch` where the query names one, the newest first, as GitHub
/// documents it. Every one is open, so a `state` of `closed` lists none.
pub(super) fn list(repository: &Repository, name: &str, query: &str) -> Value {
    let parameter = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(found, _)| *found == key)
            .map(|(_, value)| percent_decoded(value))
    };
    if parameter("state").as_deref() == Some("closed") {
        return Value::Array(Vec::new());
    }
    let (owner, _) = name.split_once('/').unwrap_or((name, ""));
    let head = parameter("head");
    repository
        .pulls
        .iter()
        .rev()
        .filter(|(_, pull)| {
            head.as_ref()
                .is_none_or(|head| *head == format!("{owner}:{}", pull.head))
        })
        .map(|(number, pull)| {
            json(
                name,
                *number,
                pull,
                repository.git.head(&pull.head).as_deref(),
            )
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
    if repository.pulls.values().any(|pull| pull.head == head) {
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
    };
    let answer = json(name, number, &pull, repository.git.head(head).as_deref());
    repository.pulls.insert(number, pull);
    (StatusCode::CREATED, answer)
}

/// `PATCH /repos/{o}/{r}/pulls/{n}`: the title and the body that the
/// request names.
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
    let head = {
        let Some(pull) = repository.pulls.get_mut(&number) else {
            return error(StatusCode::NOT_FOUND, "Not Found");
        };
        let field = |key: &str| body.and_then(|body| body.get(key)).and_then(Value::as_str);
        if let Some(title) = field("title") {
            title.clone_into(&mut pull.title);
        }
        if let Some(text) = field("body") {
            text.clone_into(&mut pull.body);
        }
        pull.head.clone()
    };
    let sha = repository.git.head(&head);
    let pull = repository.pulls.get(&number);
    pull.map_or_else(
        || error(StatusCode::NOT_FOUND, "Not Found"),
        |pull| (StatusCode::OK, json(name, number, pull, sha.as_deref())),
    )
}
