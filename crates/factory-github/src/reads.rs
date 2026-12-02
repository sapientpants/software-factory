//! The reads of a repository that the claim makes with an installation
//! token: its labels (GH-3a), the rules on the name of a branch (GH-22), the
//! permission of an account (SEC-1), and the bot account of the App (SEC-2).

use factory_core::readiness::{Account, Authority};
use http::StatusCode;
use http::header::LINK;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::app::{App, Repository};
use crate::gateway::{Error, Request, Response};

/// The entries that a page of a list is asked for.
const PER_PAGE: usize = 100;

/// A rule that GitHub lists for the name of a branch, with what GH-22
/// reports of it. Its type is GitHub's, whether or not this build knows it.
/// An entry counts also where it does not name its ruleset.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BranchRule {
    /// The type of the rule.
    #[serde(rename = "type")]
    pub kind: String,
    /// The id of its ruleset.
    pub ruleset_id: Option<u64>,
    /// At which level the ruleset is, such as `Repository`.
    pub ruleset_source_type: Option<String>,
    /// Where it comes from, such as the name of the repository.
    pub ruleset_source: Option<String>,
}

/// An account as REST gives it.
#[derive(Deserialize)]
struct RestAccount {
    id: u64,
}

/// The answer of the permission endpoint.
#[derive(Deserialize)]
struct Permission {
    permission: String,
    user: Option<RestAccount>,
}

/// The name of the work branch of the issue `number` (5.6).
#[must_use]
pub fn work_branch(number: u64) -> String {
    format!("factory/issue-{number}")
}

impl App {
    /// The names of every label of `repository` (GH-3a).
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn labels(&self, repository: &Repository) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct Label {
            name: String,
        }
        let labels: Vec<Label> = self.list(repository, "labels").await?;
        Ok(labels.into_iter().map(|label| label.name).collect())
    }

    /// Every rule that GitHub lists for the name `branch`, which need not be
    /// the name of a ref (GH-22).
    ///
    /// # Errors
    ///
    /// As [`App::token`]. A 403 is one too.
    pub async fn branch_rules(
        &self,
        repository: &Repository,
        branch: &str,
    ) -> Result<Vec<BranchRule>, Error> {
        self.list(repository, &format!("rules/branches/{branch}"))
            .await
    }

    /// The id of the bot account of this App, by which SEC-2 knows it. It
    /// is not the App's id (P-8).
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn bot_id(&self, repository: &Repository) -> Result<u64, Error> {
        let slug = self.info().await?.slug;
        let path = format!("/users/{slug}%5Bbot%5D");
        let account: RestAccount = self.get(repository, path).await?.json()?;
        Ok(account.id)
    }

    /// Reads into `authority` whether each User of `accounts` is an
    /// authorised actor (SEC-1), with one request for each that it does not
    /// hold yet. No other account is asked for
    /// ([`Account::user_id`]).
    ///
    /// The endpoint takes a login. Where it answers with another account
    /// than the one that was read, the login has changed hands since, and
    /// the account is no authorised actor. Neither is one that the endpoint
    /// does not find, with a 404: an account that is gone stops no claim by
    /// a comment that it left.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn read_authority<'a>(
        &self,
        repository: &Repository,
        accounts: impl IntoIterator<Item = &'a Account>,
        authority: &mut Authority,
    ) -> Result<(), Error> {
        for account in accounts {
            let Some(id) = account.user_id().filter(|id| !authority.holds(*id)) else {
                continue;
            };
            let path = format!(
                "{}/collaborators/{}/permission",
                repository.path(),
                account.login
            );
            let response = self.get(repository, path).await?;
            if response.status == StatusCode::NOT_FOUND {
                authority.record(id, false);
                continue;
            }
            let read: Permission = response.json()?;
            let same = read.user.is_some_and(|user| user.id == id);
            let writes = matches!(read.permission.as_str(), "write" | "maintain" | "admin");
            authority.record(id, same && writes);
        }
        Ok(())
    }

    /// Sends a `GET` of `path` with a token of `repository`.
    pub(crate) async fn get(
        &self,
        repository: &Repository,
        path: String,
    ) -> Result<Response, Error> {
        let auth = self.token(repository).await?.auth();
        self.gateway().send(&Request::get(path, auth)).await
    }

    /// The list at `path` of `repository`, read to its last page: the one
    /// whose `Link` header names no next page.
    async fn list<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        path: &str,
    ) -> Result<Vec<T>, Error> {
        let mut list = Vec::new();
        for page in 1_u32.. {
            let path = format!(
                "{}/{path}?per_page={PER_PAGE}&page={page}",
                repository.path()
            );
            let response = self.get(repository, path).await?;
            list.extend(response.json::<Vec<T>>()?);
            let last = response
                .headers
                .get_all(LINK)
                .iter()
                .all(|link| !String::from_utf8_lossy(link.as_bytes()).contains("rel=\"next\""));
            if last {
                break;
            }
        }
        Ok(list)
    }
}
