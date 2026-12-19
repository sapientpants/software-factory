//! The check runs of a head.
//!
//! - **The read of the `ci` wait** (VAL-8, ORCH-12): `GET
//!   /repos/{o}/{r}/commits/{sha}/check-runs` with `filter=all`, read to its
//!   last page, as GitHub documents it. Its answer is an object whose
//!   `check_runs` is the page. Every run is read, and
//!   [`factory_core::ci`] takes the newest of a name from an App: what
//!   `filter=latest` keeps of runs of one name from two Apps was not
//!   observed.
//! - **The factory's checks** (5.5), under the key of 8.5: the runs of the
//!   head are listed with `check_name` and `app_id`, the App's own, and the
//!   newest whose `external_id` is the run id is updated with `PATCH
//!   /repos/{o}/{r}/check-runs/{id}`; where none has it, `POST
//!   /repos/{o}/{r}/check-runs` creates one. The title and the summary of
//!   its output take the way of [`crate::text`], so that each passes
//!   through the search of the literal-token scan and the encoder before
//!   anything is sent (SEC-13, GH-5a).
//!
//! - **The log of a red check** (VAL-9): the job of GitHub Actions whose
//!   check run it is, `GET /repos/{o}/{r}/actions/jobs/{id}`, with its
//!   steps, and its log, `GET /repos/{o}/{r}/actions/jobs/{id}/logs`. GitHub
//!   documents that a check run of Actions and its job share the id, and
//!   that the log is a `302` whose `Location` is a download URL that needs
//!   no credential. The gateway follows no redirect, so the log is read with
//!   a second `GET` of that URL, sent with no credential, and only where it
//!   is `https`, or of the host of the API itself, which is the fake's in a
//!   test. A check of another App has no job: its `404` is no failure, and
//!   neither is a `404` or a `410` of the log, whose retention may have
//!   passed.
//!
//! No probe read or wrote a check run. Whether a job and its log are read
//! as GitHub documents them is probe P-51, which is not answered.

use http::header::LINK;
use serde::Deserialize;
use serde_json::json;

use factory_core::ci::{JobStep, Seen};
use factory_core::engine::{FactoryCheck, Sha};

use crate::app::{App, Repository};
use crate::gateway::{Auth, Content, Error, Request, Scope};
use crate::pulls::query_value;
use crate::queue::Object;
use crate::text::{Surface, Text};

/// The entries that a page is asked for.
const PER_PAGE: usize = 100;

/// A page of the answer.
#[derive(Deserialize)]
struct Page {
    check_runs: Vec<RestCheckRun>,
}

/// A check run as REST gives it.
#[derive(Deserialize)]
struct RestCheckRun {
    id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    #[serde(default)]
    external_id: Option<String>,
    app: Option<RestApp>,
}

#[derive(Deserialize)]
struct RestApp {
    id: u64,
}

/// A job of GitHub Actions as REST gives it.
#[derive(Deserialize)]
struct RestJob {
    #[serde(default)]
    steps: Vec<RestStep>,
}

/// A step of a job as REST gives it.
#[derive(Deserialize)]
struct RestStep {
    name: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
}

/// A factory check as `publish` reports it (5.5).
pub struct CheckReport<'a> {
    /// The check.
    pub check: FactoryCheck,
    /// The head that it is reported on, the one that was pushed (GH-9).
    pub head: &'a Sha,
    /// The run id, its `external_id` (5.5).
    pub external_id: &'a str,
    /// Its conclusion (GH-8): `success`, `neutral`, `skipped` or `failure`.
    /// `None` reports it `queued`, with no conclusion: `factory/review` from
    /// the push of a head to the end of `review` (5.5).
    pub conclusion: Option<&'a str>,
    /// The title of its output, the host's.
    pub title: &'a Text,
    /// The summary of its output.
    pub summary: &'a Text,
}

/// What [`App::report_check`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reported {
    /// The id of the check run.
    pub id: u64,
    /// Whether it was created, and not found by its key and updated.
    pub created: bool,
}

impl App {
    /// Every check run on `head` (`filter=all`).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success.
    pub async fn check_runs(
        &self,
        repository: &Repository,
        head: &Sha,
    ) -> Result<Vec<Seen>, Error> {
        let runs = self.list_check_runs(repository, head, "").await?;
        Ok(runs
            .into_iter()
            .map(|run| Seen {
                id: run.id,
                name: run.name,
                app_id: run.app.map(|app| app.id),
                status: run.status,
                conclusion: run.conclusion,
            })
            .collect())
    }

    /// Whether `head` carries the check `check` from this App whose
    /// `external_id` is `run`, the run id (GH-9): what 8.4 accepts a head
    /// by on a rebuild, read as [`App::report_check`] reads its key (8.5).
    ///
    /// # Errors
    ///
    /// As [`App::check_runs`].
    pub async fn carries_check_of(
        &self,
        repository: &Repository,
        head: &Sha,
        check: FactoryCheck,
        run: &str,
    ) -> Result<bool, Error> {
        let name = check.name();
        let filter = format!("&check_name={}&app_id={}", query_value(name), self.id());
        Ok(self
            .list_check_runs(repository, head, &filter)
            .await?
            .iter()
            .any(|seen| {
                seen.name == name
                    && seen.app.as_ref().is_some_and(|app| app.id == self.id())
                    && seen.external_id.as_deref() == Some(run)
            }))
    }

    /// Whether `head` carries a check of `check` from this App, of the run
    /// `run` by its `external_id`, that is not completed: the newest such
    /// run, under the key of 8.5. `factory/review` is so from the publish of
    /// a head where `review` runs, to the verdict (5.5, GH-8).
    ///
    /// # Errors
    ///
    /// As [`App::check_runs`].
    pub async fn awaits_check_of(
        &self,
        repository: &Repository,
        head: &Sha,
        check: FactoryCheck,
        run: &str,
    ) -> Result<bool, Error> {
        let name = check.name();
        let filter = format!("&check_name={}&app_id={}", query_value(name), self.id());
        Ok(self
            .list_check_runs(repository, head, &filter)
            .await?
            .into_iter()
            .filter(|seen| {
                seen.name == name
                    && seen.app.as_ref().is_some_and(|app| app.id == self.id())
                    && seen.external_id.as_deref() == Some(run)
            })
            .max_by_key(|seen| seen.id)
            .is_some_and(|seen| seen.status != "completed"))
    }

    /// Reports `report` on its head under the key of 8.5: the newest check
    /// run of its name from this App whose `external_id` is the run id is
    /// updated, and where there is none a run is created.
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where the title or the summary holds a value of
    /// the scan, and [`Error::Invalid`] where either starts with no text of
    /// the host's: nothing is sent then. As [`App::token`] otherwise, and
    /// [`Error::Status`] for a status that is no success.
    pub async fn report_check(
        &self,
        scope: Scope,
        repository: &Repository,
        report: &CheckReport<'_>,
    ) -> Result<Reported, Error> {
        #[derive(Deserialize)]
        struct Written {
            id: u64,
        }
        let surface = Surface::CheckRun(report.check);
        let title = report.title.written(self.scan(), surface)?;
        let summary = report.summary.written(self.scan(), surface)?;
        let name = report.check.name();
        let filter = format!("&check_name={}&app_id={}", query_value(name), self.id());
        let found = self
            .list_check_runs(repository, report.head, &filter)
            .await?
            .into_iter()
            // The query asks for these already; the key is held here too,
            // so that an answer that ignored a parameter updates no other
            // run (8.5).
            .filter(|run| run.name == name)
            .filter(|run| run.app.as_ref().is_some_and(|app| app.id == self.id()))
            .filter(|run| run.external_id.as_deref() == Some(report.external_id))
            .map(|run| run.id)
            .max();
        let auth = self.token(repository).await?.auth();
        let output = json!({ "title": title, "summary": summary });
        // GH-8: a check with a conclusion is completed; one without is
        // queued, and its later report completes it under the same key.
        let state = |mut body: serde_json::Value| {
            match report.conclusion {
                Some(conclusion) => {
                    body["status"] = json!("completed");
                    body["conclusion"] = json!(conclusion);
                }
                None => body["status"] = json!("queued"),
            }
            body
        };
        let (request, created) = match found {
            Some(id) => (
                Request::patch(
                    format!("{}/check-runs/{id}", repository.path()),
                    auth,
                    state(json!({ "output": output })),
                    scope.class(Content::None),
                )
                .writes(Object::CheckRun),
                false,
            ),
            None => (
                Request::post(
                    format!("{}/check-runs", repository.path()),
                    auth,
                    state(json!({
                        "name": name,
                        "head_sha": report.head.0,
                        "external_id": report.external_id,
                        "output": output,
                    })),
                    scope.class(Content::None),
                ),
                true,
            ),
        };
        let written: Written = self.gateway().send(&request).await?.json()?;
        Ok(Reported {
            id: written.id,
            created,
        })
    }

    /// The steps of the job of GitHub Actions whose check run is `id`, or
    /// `None` where there is no such job: the check is of another App.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success and no `404`.
    pub async fn job_steps(
        &self,
        repository: &Repository,
        id: u64,
    ) -> Result<Option<Vec<JobStep>>, Error> {
        let path = format!("{}/actions/jobs/{id}", repository.path());
        let response = self.get(repository, path).await?;
        if response.status == http::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let job: RestJob = response.json()?;
        Ok(Some(
            job.steps
                .into_iter()
                .map(|step| JobStep {
                    name: step.name,
                    conclusion: step.conclusion,
                    started_at: step.started_at,
                    completed_at: step.completed_at,
                })
                .collect(),
        ))
    }

    /// The log of the job of GitHub Actions whose check run is `id`, or
    /// `None` where GitHub has none: no such job, or a log whose retention
    /// passed.
    ///
    /// # Errors
    ///
    /// As [`App::token`]; [`Error::Status`] for a status that is no success,
    /// no redirect, no `404` and no `410`; and [`Error::Invalid`] for a
    /// redirect without a `Location`, or to a URL that is neither `https`
    /// nor of the host of the API, which is not sent.
    pub async fn job_log(
        &self,
        repository: &Repository,
        id: u64,
    ) -> Result<Option<Vec<u8>>, Error> {
        let path = format!("{}/actions/jobs/{id}/logs", repository.path());
        let response = self.get(repository, path).await?;
        let gone = |status: http::StatusCode| {
            status == http::StatusCode::NOT_FOUND || status == http::StatusCode::GONE
        };
        if gone(response.status) {
            return Ok(None);
        }
        if !response.status.is_redirection() {
            if response.status.is_success() {
                return Ok(Some(response.body));
            }
            return Err(Error::Status {
                method: response.method,
                path: response.path,
                status: response.status,
                message: String::from_utf8_lossy(&response.body).into_owned(),
            });
        }
        let location = response
            .headers
            .get(http::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "{} answered {} with no Location",
                    response.path, response.status
                ))
            })?;
        let base = self.gateway().base();
        let own = location
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('/'));
        if !location.starts_with("https://") && !own {
            return Err(Error::Invalid(format!(
                "{} redirected to a URL that is neither `https` nor of the API",
                response.path
            )));
        }
        // The download URL is signed: it is sent no credential, and no
        // error names it.
        let named = "the download URL of the job log".to_owned();
        let log = self
            .gateway()
            .send(&Request::get(location, Auth::None))
            .await
            .map_err(|error| match error {
                Error::Exhausted {
                    method,
                    attempts,
                    last,
                    failure,
                    ..
                } => Error::Exhausted {
                    method,
                    path: named.clone(),
                    attempts,
                    last: last.replace(location, &named),
                    failure,
                },
                Error::Invalid(_) => Error::Invalid(format!("{named} cannot be sent")),
                other => other,
            })?;
        if gone(log.status) {
            return Ok(None);
        }
        if !log.status.is_success() {
            return Err(Error::Status {
                method: log.method,
                path: named,
                status: log.status,
                message: String::from_utf8_lossy(&log.body).into_owned(),
            });
        }
        Ok(Some(log.body))
    }

    /// The check runs on `head` with `filter=all` and the parameters
    /// `more`, each starting with `&`, read to the last page.
    async fn list_check_runs(
        &self,
        repository: &Repository,
        head: &Sha,
        more: &str,
    ) -> Result<Vec<RestCheckRun>, Error> {
        let mut runs = Vec::new();
        for page in 1_u32.. {
            let path = format!(
                "{}/commits/{}/check-runs?filter=all{more}&per_page={PER_PAGE}&page={page}",
                repository.path(),
                head.0,
            );
            let response = self.get(repository, path).await?;
            runs.extend(response.json::<Page>()?.check_runs);
            let last = response
                .headers
                .get_all(LINK)
                .iter()
                .all(|link| !String::from_utf8_lossy(link.as_bytes()).contains("rel=\"next\""));
            if last {
                break;
            }
        }
        Ok(runs)
    }
}
