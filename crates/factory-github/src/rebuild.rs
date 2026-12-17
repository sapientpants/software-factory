//! The reads of `sf rebuild` (8.4, step 4) that no other part of the build
//! makes: the work branches of a repository, whether one commit is an
//! ancestor of another (GH-5b), and whether a head carries a factory check
//! of a given run (GH-9).
//!
//! - **The work branches** are listed with `GET
//!   /repos/{o}/{r}/git/matching-refs/heads/factory/issue-`, which answers
//!   every branch whose name starts with that prefix, as probe P-1 saw
//!   GitHub answer. A name of a branch whose rest is no issue number is left out.
//! - **The ancestry** is read with `GET
//!   /repos/{o}/{r}/compare/{base}...{head}`, whose `status` is
//!   `identical` or `ahead` where `base` is an ancestor of `head`, and
//!   `behind` or `diverged` otherwise, as GitHub documents it. A `404` is a
//!   commit that GitHub does not hold, which is no ancestor.
//! - **A factory check of a run** is a check run on the head of the name
//!   of the check, from this App, whose `external_id` is the run id (GH-9),
//!   read as [`App::report_check`] reads its key (8.5), in the module
//!   `checks` ([`App::carries_check_of`]).
//!
//! No probe read `compare` or a check run, so each is taken as GitHub
//! documents it.

use factory_core::engine::Sha;
use http::StatusCode;
use serde::Deserialize;

use crate::app::{App, Repository};
use crate::commit::escape;
use crate::gateway::Error;
use crate::reads::work_branch;

/// The prefix of the name of a work branch (5.6).
const PREFIX: &str = "factory/issue-";

/// A work branch that a repository holds: the issue whose branch it is,
/// and its head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkBranch {
    /// The number of the issue (5.6).
    pub number: u64,
    /// The commit at its head.
    pub head: Sha,
}

/// A ref of the list of `matching-refs`.
#[derive(Deserialize)]
struct Matching {
    #[serde(rename = "ref")]
    name: String,
    object: Object,
}

#[derive(Deserialize)]
struct Object {
    sha: String,
}

/// The answer of `compare`, of which `status` alone is read.
#[derive(Deserialize)]
struct Compared {
    status: String,
}

impl App {
    /// Every work branch of `repository` (5.6), in the order of the issue
    /// numbers.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success.
    pub async fn work_branches(&self, repository: &Repository) -> Result<Vec<WorkBranch>, Error> {
        let listed: Vec<Matching> = self
            .list(repository, &format!("git/matching-refs/heads/{PREFIX}"))
            .await?;
        let mut branches: Vec<WorkBranch> = listed
            .into_iter()
            .filter_map(|matching| {
                let name = matching.name.strip_prefix("refs/heads/")?;
                let number: u64 = name.strip_prefix(PREFIX)?.parse().ok()?;
                // `issue-07` is no name that the factory gives a branch.
                (work_branch(number) == name).then_some(WorkBranch {
                    number,
                    head: Sha(matching.object.sha),
                })
            })
            .collect();
        branches.sort_by_key(|branch| branch.number);
        Ok(branches)
    }

    /// Whether `ancestor` is an ancestor of `of`, or the same commit
    /// (GH-5b).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success but a `404`.
    pub async fn is_ancestor(
        &self,
        repository: &Repository,
        ancestor: &Sha,
        of: &Sha,
    ) -> Result<bool, Error> {
        let path = format!(
            "{}/compare/{}...{}",
            repository.path(),
            escape(&ancestor.0),
            escape(&of.0)
        );
        let response = self.get(repository, path).await?;
        if response.status == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        let compared: Compared = response.json()?;
        Ok(matches!(compared.status.as_str(), "identical" | "ahead"))
    }
}
