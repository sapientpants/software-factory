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
//! No probe read or wrote a check run.

use http::header::LINK;
use serde::Deserialize;
use serde_json::json;

use factory_core::ci::Seen;
use factory_core::engine::{FactoryCheck, Sha};

use crate::app::{App, Repository};
use crate::gateway::{Error, Request};
use crate::pulls::query_value;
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

/// A factory check as `publish` reports it (5.5).
pub struct CheckReport<'a> {
    /// The check.
    pub check: FactoryCheck,
    /// The head that it is reported on, the one that was pushed (GH-9).
    pub head: &'a Sha,
    /// The run id, its `external_id` (5.5).
    pub external_id: &'a str,
    /// Its conclusion (GH-8): `success`, `neutral`, `skipped` or `failure`.
    pub conclusion: &'a str,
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
        let (request, created) = match found {
            Some(id) => (
                Request::patch(
                    format!("{}/check-runs/{id}", repository.path()),
                    auth,
                    json!({
                        "status": "completed",
                        "conclusion": report.conclusion,
                        "output": output,
                    }),
                ),
                false,
            ),
            None => (
                Request::post(
                    format!("{}/check-runs", repository.path()),
                    auth,
                    json!({
                        "name": name,
                        "head_sha": report.head.0,
                        "external_id": report.external_id,
                        "status": "completed",
                        "conclusion": report.conclusion,
                        "output": output,
                    }),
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
