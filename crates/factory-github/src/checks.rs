//! The read of the check runs of a head, which the `ci` wait of `sf run`
//! makes on each poll (VAL-8, ORCH-12): `GET
//! /repos/{o}/{r}/commits/{sha}/check-runs` with `filter=all`, read to its
//! last page, as GitHub documents it. Its answer is an object whose
//! `check_runs` is the page. No probe read a check run. Every run is read,
//! and [`factory_core::ci`] takes the newest of a name from an App: what
//! `filter=latest` keeps of runs of one name from two Apps was not
//! observed.

use http::header::LINK;
use serde::Deserialize;

use factory_core::ci::Seen;
use factory_core::engine::Sha;

use crate::app::{App, Repository};
use crate::gateway::Error;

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
    app: Option<RestApp>,
}

#[derive(Deserialize)]
struct RestApp {
    id: u64,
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
        let mut seen = Vec::new();
        for page in 1_u32.. {
            let path = format!(
                "{}/commits/{}/check-runs?filter=all&per_page={PER_PAGE}&page={page}",
                repository.path(),
                head.0,
            );
            let response = self.get(repository, path).await?;
            let runs = response.json::<Page>()?.check_runs;
            seen.extend(runs.into_iter().map(|run| Seen {
                id: run.id,
                name: run.name,
                app_id: run.app.map(|app| app.id),
                status: run.status,
                conclusion: run.conclusion,
            }));
            let last = response
                .headers
                .get_all(LINK)
                .iter()
                .all(|link| !String::from_utf8_lossy(link.as_bytes()).contains("rel=\"next\""));
            if last {
                break;
            }
        }
        Ok(seen)
    }
}
