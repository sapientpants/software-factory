//! The check runs of `fake-github`, as GitHub documents the calls: the read
//! of the `ci` wait (VAL-8, ORCH-12), `GET
//! /repos/{o}/{r}/commits/{ref}/check-runs`, which lists the check runs of a
//! commit in pages, as an object with `total_count` and `check_runs`; and
//! the writes of the factory's checks at `publish` (5.5, 8.5), `POST
//! /repos/{o}/{r}/check-runs` and `PATCH /repos/{o}/{r}/check-runs/{id}`.
//! No probe read or wrote a check run, so none of the answers was observed.
//!
//! A test makes a check run on a commit as an App would, by its SHA, and a
//! newer run of the same name as a re-run of its job would; or one that
//! stands on every commit, as a workflow that runs on each push would. The
//! `ref` of the read is a SHA: the fake lists no check run of a branch or a
//! tag. Of the parameters it reads `filter`, whose `latest`, the default,
//! keeps the newest run of each name from each App, and whose `all` keeps
//! every run; `check_name`, which keeps the runs of that name; and
//! `app_id`, which keeps those of that App, as GitHub documents them.
//!
//! A create needs `name` and `head_sha`, and a `422` answers a request
//! without either; a `conclusion` completes the run, as GitHub documents
//! it. An update changes what the request names, and only the App that
//! created the run may make it: another gets `403 Resource not accessible
//! by integration`, a guess at GitHub's answer.
//!
//! A test gives a check run of GitHub Actions its job, with the job's steps
//! and its log ([`super::FakeGitHub::add_job`]), under the id of the check
//! run, which GitHub documents a job to share. `GET
//! /repos/{o}/{r}/actions/jobs/{id}` gives the job with its steps, and `GET
//! /repos/{o}/{r}/actions/jobs/{id}/logs` a `302` whose `Location` is a URL
//! of the fake that serves the log as plain text to a request without a
//! credential, as GitHub documents a download URL. Neither was observed.

use serde_json::{Value, json};

use super::{StatusCode, error, not_found};

/// A check run as a test makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckRun<'a> {
    /// The name, the job name for GitHub Actions.
    pub name: &'a str,
    /// The App that creates it.
    pub app_id: u64,
    /// `queued`, `in_progress` or `completed`.
    pub status: &'a str,
    /// The conclusion, of a run that completed.
    pub conclusion: Option<&'a str>,
}

/// A step of a job of GitHub Actions, as a test makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobStep<'a> {
    /// Its name.
    pub name: &'a str,
    /// Its conclusion, of a step that completed.
    pub conclusion: Option<&'a str>,
    /// When it started, `YYYY-MM-DDTHH:MM:SSZ`.
    pub started_at: &'a str,
    /// When it completed.
    pub completed_at: &'a str,
}

/// A job that the fake holds: its steps as GitHub documents their JSON, and
/// its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StoredJob {
    pub steps: Vec<Value>,
    pub log: String,
}

impl StoredJob {
    pub(super) fn new(steps: &[JobStep<'_>], log: &str) -> Self {
        let steps = steps
            .iter()
            .enumerate()
            .map(|(at, step)| {
                json!({
                    "name": step.name,
                    "status": "completed",
                    "conclusion": step.conclusion,
                    "number": at + 1,
                    "started_at": step.started_at,
                    "completed_at": step.completed_at,
                })
            })
            .collect();
        Self {
            steps,
            log: log.to_owned(),
        }
    }

    /// The job `id` as GitHub documents its JSON.
    pub(super) fn json(&self, name: &str, id: u64) -> Value {
        json!({
            "id": id,
            "run_id": id,
            "status": "completed",
            "html_url": format!("https://github.com/{name}/actions/runs/{id}/job/{id}"),
            "check_run_url": format!("https://api.github.com/repos/{name}/check-runs/{id}"),
            "steps": self.steps,
        })
    }
}

/// A check run that the fake holds, as a test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckRun {
    /// Its id.
    pub id: u64,
    /// The commit, or none for a run that stands on every commit.
    pub head_sha: Option<String>,
    /// Its name.
    pub name: String,
    /// The App that created it.
    pub app_id: u64,
    /// Its `external_id`, empty where none was given.
    pub external_id: String,
    /// Its status.
    pub status: String,
    /// Its conclusion, of a run that completed.
    pub conclusion: Option<String>,
    /// The `title` of its output.
    pub title: Option<String>,
    /// The `summary` of its output.
    pub summary: Option<String>,
}

impl StoredCheckRun {
    pub(super) fn new(id: u64, head_sha: Option<&str>, run: CheckRun<'_>) -> Self {
        Self {
            id,
            head_sha: head_sha.map(str::to_owned),
            name: run.name.to_owned(),
            app_id: run.app_id,
            external_id: String::new(),
            status: run.status.to_owned(),
            conclusion: run.conclusion.map(str::to_owned),
            title: None,
            summary: None,
        }
    }

    /// The run as GitHub documents its JSON, on the commit `sha`, in the
    /// repository `name`, its App with the slug `slug`.
    fn json(&self, name: &str, sha: &str, slug: &str) -> Value {
        json!({
            "id": self.id,
            "head_sha": sha,
            "external_id": self.external_id,
            "name": self.name,
            "status": self.status,
            "conclusion": self.conclusion,
            "html_url": format!("https://github.com/{name}/runs/{}", self.id),
            "output": { "title": self.title, "summary": self.summary },
            "app": { "id": self.app_id, "slug": slug },
        })
    }

    /// Takes each field of `body` that a create or an update names.
    fn apply(&mut self, body: &Value) {
        let text = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_owned);
        if let Some(name) = text("name") {
            self.name = name;
        }
        if let Some(external_id) = text("external_id") {
            self.external_id = external_id;
        }
        if let Some(status) = text("status") {
            self.status = status;
        }
        if let Some(conclusion) = text("conclusion") {
            self.conclusion = Some(conclusion);
            self.status = "completed".to_owned();
        }
        if let Some(output) = body.get("output") {
            let text = |key: &str| output.get(key).and_then(Value::as_str).map(str::to_owned);
            self.title = text("title");
            self.summary = text("summary");
        }
    }
}

/// The create of a check run with the id `id` by the App `app_id` from the
/// request `body`, which `stored` then holds; `slug` is the App's.
pub(super) fn create(
    stored: &mut Vec<StoredCheckRun>,
    name: &str,
    id: u64,
    app_id: u64,
    slug: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let body = body.cloned().unwrap_or(Value::Null);
    let text = |key: &str| body.get(key).and_then(Value::as_str);
    let (Some(check), Some(sha)) = (text("name"), text("head_sha")) else {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid request.");
    };
    let mut run = StoredCheckRun::new(
        id,
        Some(sha),
        CheckRun {
            name: check,
            app_id,
            status: "queued",
            conclusion: None,
        },
    );
    run.apply(&body);
    let value = run.json(name, sha, slug);
    stored.push(run);
    (StatusCode::CREATED, value)
}

/// The update of the check run `id` by the App `app_id` from the request
/// `body`; `slug` is the App's.
pub(super) fn update(
    stored: &mut [StoredCheckRun],
    name: &str,
    id: &str,
    app_id: u64,
    slug: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let Some(run) = id
        .parse::<u64>()
        .ok()
        .and_then(|id| stored.iter_mut().find(|run| run.id == id))
    else {
        return not_found();
    };
    if run.app_id != app_id {
        return error(
            StatusCode::FORBIDDEN,
            "Resource not accessible by integration",
        );
    }
    run.apply(body.unwrap_or(&Value::Null));
    let sha = run.head_sha.clone().unwrap_or_default();
    (StatusCode::OK, run.json(name, &sha, slug))
}

/// The check runs of `sha` among `stored` that the query `query` asks for,
/// the newest first, each as GitHub documents its JSON; `slug` gives the
/// slug of an App by its id. The caller wraps the page that it answers
/// with in the object of the call.
pub(super) fn list(
    name: &str,
    stored: &[StoredCheckRun],
    sha: &str,
    query: &str,
    slug: impl Fn(u64) -> String,
) -> Vec<Value> {
    let parameter = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(found, _)| *found == key)
            .map(|(_, value)| super::percent_decoded(value))
    };
    let all = parameter("filter").as_deref() == Some("all");
    let check_name = parameter("check_name");
    let app_id = parameter("app_id").and_then(|id| id.parse::<u64>().ok());
    let mut runs: Vec<&StoredCheckRun> = stored
        .iter()
        .filter(|run| run.head_sha.as_deref().is_none_or(|head| head == sha))
        .filter(|run| check_name.as_ref().is_none_or(|wanted| run.name == *wanted))
        .filter(|run| app_id.is_none_or(|wanted| run.app_id == wanted))
        .collect();
    runs.sort_by_key(|run| std::cmp::Reverse(run.id));
    let mut kept: Vec<&StoredCheckRun> = Vec::new();
    for run in runs {
        let newer = kept
            .iter()
            .any(|other| other.name == run.name && other.app_id == run.app_id);
        if all || !newer {
            kept.push(run);
        }
    }
    kept.into_iter()
        .map(|run| run.json(name, sha, &slug(run.app_id)))
        .collect()
}
