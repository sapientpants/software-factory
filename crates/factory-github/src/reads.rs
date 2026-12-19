//! The reads of a repository that the claim makes with an installation
//! token: its labels (GH-3a), the rules on the name of a branch (GH-22) and
//! on the default branch and its contributing rulesets, for the
//! enforcement mode (4.1, DEP-4), the
//! permission of an account (SEC-1), the bot account of the App (SEC-2), and
//! for the writes of the claim the head of a branch by its exact name and the
//! labels of an issue (8.2); and the issues that the daemon reads its work
//! from: those changed since a watermark (GH-18) and every open one (GH-19).

use std::time::SystemTime;

use factory_core::config::RequiredCheck;
use factory_core::enforcement::{self, Detection, Rule, Ruleset};
use factory_core::engine::Sha;
use factory_core::readiness::{Account, Authority, Timestamp};
use http::StatusCode;
use http::header::{DATE, LINK};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::app::{App, Repository, http_date, iso};
use crate::commit::escape;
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
    /// Its parameters, `null` where GitHub gives none.
    #[serde(default)]
    pub parameters: serde_json::Value,
}

/// An issue as the list of a repository's issues gives it (GH-18, GH-19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedIssue {
    pub number: u64,
    /// Whether it is open.
    pub open: bool,
    /// When it was opened.
    pub created_at: Timestamp,
    /// When it last changed, as GitHub's list compares it with `since`.
    pub updated_at: Timestamp,
    /// The names of the labels that it carries.
    pub labels: Vec<String>,
}

/// A list of a repository's issues, and the time at which GitHub answered
/// its first page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The issues, in GitHub's order. A pull request, which GitHub lists
    /// among them, is left out.
    pub issues: Vec<ListedIssue>,
    /// The `Date` of the answer to the first page, GitHub's clock to the
    /// second; `None` where it gave none that reads as a date.
    pub date: Option<SystemTime>,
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

/// The answer of `GET /repos/{o}/{r}/git/ref/heads/{branch}`.
#[derive(Deserialize)]
struct Reference {
    object: Target,
}

#[derive(Deserialize)]
struct Target {
    sha: String,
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

    /// The enforcement mode of `repository` (4.1): the rules that GitHub
    /// lists for the name of its default branch, read against those of
    /// 20.3 with this App as the factory App and `ci` as the CI checks of
    /// VAL-8, and then each contributing ruleset by its id, for its
    /// `updated_at` (DEP-4, DEP-5). A 403 of the rules read is
    /// `factory-enforced`, and reads no ruleset.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for any other status that
    /// is no success.
    pub async fn enforcement(
        &self,
        repository: &Repository,
        ci: &[RequiredCheck],
    ) -> Result<Detection, Error> {
        let branch = self.default_branch(repository).await?;
        let rules = match self
            .list::<BranchRule>(repository, &format!("rules/branches/{}", escape(&branch)))
            .await
        {
            Ok(rules) => rules,
            Err(Error::Status {
                status: StatusCode::FORBIDDEN,
                ..
            }) => return Ok(Detection::refused()),
            Err(error) => return Err(error),
        };
        let rules: Vec<Rule> = rules
            .into_iter()
            .map(|rule| Rule {
                kind: rule.kind,
                ruleset_id: rule.ruleset_id,
                parameters: rule.parameters,
            })
            .collect();
        let detection = enforcement::detect(&rules, self.id(), ci);
        let mut rulesets = Vec::new();
        for id in &detection.contributing {
            rulesets.push(self.ruleset(repository, *id).await?);
        }
        Ok(detection.with(rulesets))
    }

    /// The ruleset `id` of `repository`, as DEP-4 reads it: its
    /// `updated_at` and its `current_user_can_bypass`.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for any status that is no
    /// success.
    async fn ruleset(&self, repository: &Repository, id: u64) -> Result<Ruleset, Error> {
        #[derive(Deserialize)]
        struct Read {
            updated_at: String,
            current_user_can_bypass: Option<String>,
        }
        let path = format!("/repos/{repository}/rulesets/{id}");
        let read: Read = self.get(repository, path).await?.json()?;
        Ok(Ruleset {
            id,
            updated_at: read.updated_at,
            current_user_can_bypass: read.current_user_can_bypass,
        })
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

    /// The commit at the head of the branch `branch`, read by its exact
    /// name, or `None` where GitHub answers 404: there is no such branch
    /// (P-1).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for any other status that
    /// is no success.
    pub async fn branch_head(
        &self,
        repository: &Repository,
        branch: &str,
    ) -> Result<Option<Sha>, Error> {
        let path = format!("{}/git/ref/heads/{}", repository.path(), escape(branch));
        let response = self.get(repository, path).await?;
        if response.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let reference: Reference = response.json()?;
        Ok(Some(Sha(reference.object.sha)))
    }

    /// The names of the labels that the issue `number` carries.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn issue_labels(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct Label {
            name: String,
        }
        let labels: Vec<Label> = self
            .list(repository, &format!("issues/{number}/labels"))
            .await?;
        Ok(labels.into_iter().map(|label| label.name).collect())
    }

    /// The issues of `repository` that changed since `since`, of every
    /// state, read to the last page: the poll of GH-18, `GET
    /// /repos/{o}/{r}/issues` with `state=all`, `sort=updated` and `since`,
    /// with the ETag of GH-14 where the gateway's cache holds one. GitHub's
    /// order is the newest change first, so that an issue that changes
    /// during the read moves onto a page that was read already and pushes
    /// none off one that is not.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn issues_changed_since(
        &self,
        repository: &Repository,
        since: SystemTime,
    ) -> Result<Listing, Error> {
        self.issues(
            repository,
            &format!("issues?state=all&sort=updated&since={}", iso(since)),
        )
        .await
    }

    /// Every open issue of `repository`, read to the last page: the read of
    /// the resync of GH-19, `GET /repos/{o}/{r}/issues` with `state=open`.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn open_issues(&self, repository: &Repository) -> Result<Listing, Error> {
        self.issues(repository, "issues?state=open").await
    }

    /// The issues of `repository` that carry the label `label`, read to the
    /// last page: the open ones, or those of every state where `every_state`
    /// holds. `GET /repos/{o}/{r}/issues` with `labels`, which the stop of
    /// 13.7 reads on every tick.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn labelled_issues(
        &self,
        repository: &Repository,
        label: &str,
        every_state: bool,
    ) -> Result<Listing, Error> {
        let state = if every_state { "all" } else { "open" };
        let label = escape(label).replace('/', "%2F");
        self.issues(repository, &format!("issues?state={state}&labels={label}"))
            .await
    }

    /// The list of issues at `path` of `repository`, with the pull requests
    /// left out.
    async fn issues(&self, repository: &Repository, path: &str) -> Result<Listing, Error> {
        #[derive(Deserialize)]
        struct Label {
            name: String,
        }
        #[derive(Deserialize)]
        struct Listed {
            number: u64,
            state: String,
            created_at: Timestamp,
            updated_at: Timestamp,
            labels: Vec<Label>,
            pull_request: Option<serde_json::Value>,
        }
        let (listed, date) = self.list_dated::<Listed>(repository, path).await?;
        let issues = listed
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .map(|issue| ListedIssue {
                number: issue.number,
                open: issue.state == "open",
                created_at: issue.created_at,
                updated_at: issue.updated_at,
                labels: issue.labels.into_iter().map(|label| label.name).collect(),
            })
            .collect();
        Ok(Listing { issues, date })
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
    pub(crate) async fn list<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        path: &str,
    ) -> Result<Vec<T>, Error> {
        Ok(self.list_dated(repository, path).await?.0)
    }

    /// As [`App::list`], with the `Date` of the answer to the first page.
    async fn list_dated<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        path: &str,
    ) -> Result<(Vec<T>, Option<SystemTime>), Error> {
        let mut list = Vec::new();
        let mut date = None;
        for page in 1_u32.. {
            let joint = if path.contains('?') { '&' } else { '?' };
            let path = format!(
                "{}/{path}{joint}per_page={PER_PAGE}&page={page}",
                repository.path()
            );
            let response = self.get(repository, path).await?;
            if page == 1 {
                date = response
                    .headers
                    .get(DATE)
                    .and_then(|value| value.to_str().ok())
                    .and_then(http_date);
            }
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
        Ok((list, date))
    }
}
