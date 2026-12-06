//! The check runs of `fake-github`, as GitHub documents the read of the `ci`
//! wait (VAL-8, ORCH-12): `GET /repos/{o}/{r}/commits/{ref}/check-runs`,
//! which lists the check runs of a commit in pages, as an object with
//! `total_count` and `check_runs`. No probe read a check run, so none of
//! the answers was observed.
//!
//! A test makes a check run on a commit as an App would, by its SHA, and a
//! newer run of the same name as a re-run of its job would; or one that
//! stands on every commit, as a workflow that runs on each push would. The
//! `ref` of the call is a SHA: the fake lists no check run of a branch or a
//! tag. Of the parameters it reads `filter`, whose `latest`, the default,
//! keeps the newest run of each name from each App, and whose `all` keeps
//! every run, as GitHub documents it.

use serde_json::{Value, json};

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

/// A check run that the fake holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stored {
    id: u64,
    /// The commit, or none for a run that stands on every commit.
    head_sha: Option<String>,
    name: String,
    app_id: u64,
    status: String,
    conclusion: Option<String>,
}

impl Stored {
    pub(super) fn new(id: u64, head_sha: Option<&str>, run: CheckRun<'_>) -> Self {
        Self {
            id,
            head_sha: head_sha.map(str::to_owned),
            name: run.name.to_owned(),
            app_id: run.app_id,
            status: run.status.to_owned(),
            conclusion: run.conclusion.map(str::to_owned),
        }
    }
}

/// The check runs of `sha` among `stored` that the query `query` asks for,
/// the newest first, each as GitHub documents its JSON; `slug` gives the
/// slug of an App by its id. The caller wraps the page that it answers
/// with in the object of the call.
pub(super) fn list(
    name: &str,
    stored: &[Stored],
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
    let mut runs: Vec<&Stored> = stored
        .iter()
        .filter(|run| run.head_sha.as_deref().is_none_or(|head| head == sha))
        .collect();
    runs.sort_by_key(|run| std::cmp::Reverse(run.id));
    let mut kept: Vec<&Stored> = Vec::new();
    for run in runs {
        let newer = kept
            .iter()
            .any(|other| other.name == run.name && other.app_id == run.app_id);
        if all || !newer {
            kept.push(run);
        }
    }
    kept.into_iter()
        .map(|run| {
            json!({
                "id": run.id,
                "head_sha": sha,
                "external_id": "",
                "name": run.name,
                "status": run.status,
                "conclusion": run.conclusion,
                "html_url": format!("https://github.com/{name}/runs/{}", run.id),
                "app": { "id": run.app_id, "slug": slug(run.app_id) },
            })
        })
        .collect()
}
