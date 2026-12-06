//! The pull request of a work branch at publish (9.4, 8.5): the lookup of
//! the open pull request by its head branch, which comes before a create,
//! the create of a draft, and the update of its body. The title and the body
//! take the way of [`crate::text`], so a text with a value of the
//! literal-token scan is not written (SEC-13). The labels of a pull request
//! are those of its issue, read and changed with the calls of
//! [`crate::reads`] and [`crate::writes`] (GH-1).
//!
//! The read of ORCH-9 reads the pull request of a run by its number, with
//! its reviews, and the cancel of ORCH-9 closes it, after a read: a pull
//! request that is closed already is not closed again (8.5).
//!
//! The calls are `GET /repos/{o}/{r}/pulls` with `head` and `state`, `POST
//! /repos/{o}/{r}/pulls`, `GET` and `PATCH /repos/{o}/{r}/pulls/{n}`, and
//! `GET /repos/{o}/{r}/pulls/{n}/reviews`, as GitHub documents them. No
//! probe wrote or read a pull request.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::json;

use factory_core::engine::Sha;

use crate::app::{App, Repository};
use crate::gateway::{Error, Request};
use crate::text::{Surface, Text};

/// A pull request, as the factory reads it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PullRequest {
    /// Its number, which is that of its issue.
    pub number: u64,
    /// Its page.
    pub html_url: String,
    /// Whether it is a draft.
    #[serde(default)]
    pub draft: bool,
}

/// A pull request as the read of ORCH-9 takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRead {
    pub number: u64,
    /// Whether it is open.
    pub open: bool,
    /// Whether it is merged.
    pub merged: bool,
    /// Its head: the head of its branch while it is open, and the one that
    /// it had when it was closed or merged after.
    pub head: Option<Sha>,
}

/// A review of a pull request (PR-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: u64,
    /// The login of its author, as REST gives it, where GitHub names one.
    pub login: Option<String>,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED` or another state of
    /// GitHub's, as it spells it.
    pub state: String,
    /// The head that it was submitted on.
    pub commit: Option<Sha>,
}

/// The answer of `GET /repos/{o}/{r}/pulls/{n}`.
#[derive(Deserialize)]
struct Pull {
    number: u64,
    state: String,
    #[serde(default)]
    merged: bool,
    head: Head,
}

#[derive(Deserialize)]
struct Head {
    sha: Option<String>,
}

/// A review as REST gives it.
#[derive(Deserialize)]
struct RestReview {
    id: u64,
    user: Option<User>,
    state: String,
    commit_id: Option<String>,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

impl App {
    /// The pull request `number` of `repository`, as the read of ORCH-9
    /// takes it.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success, a 404 among them.
    pub async fn pull_request(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<PullRequestRead, Error> {
        let path = format!("{}/pulls/{number}", repository.path());
        let pull: Pull = self.get(repository, path).await?.json()?;
        Ok(PullRequestRead {
            number: pull.number,
            open: pull.state == "open",
            merged: pull.merged,
            head: pull.head.sha.map(Sha),
        })
    }

    /// Every review of the pull request `number`, the oldest first.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn reviews(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Vec<Review>, Error> {
        let reviews: Vec<RestReview> = self
            .list(repository, &format!("pulls/{number}/reviews"))
            .await?;
        Ok(reviews
            .into_iter()
            .map(|review| Review {
                id: review.id,
                login: review.user.map(|user| user.login),
                state: review.state,
                commit: review.commit_id.map(Sha),
            })
            .collect())
    }

    /// Closes the pull request `number` under its key of 8.5: it is read
    /// first, and one that is closed already, merged or not, is not closed
    /// again.
    ///
    /// # Errors
    ///
    /// As [`App::pull_request`], and [`Error::Status`] where GitHub refuses
    /// the close.
    pub async fn close_pull_request(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<(), Error> {
        if !self.pull_request(repository, number).await?.open {
            return Ok(());
        }
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/pulls/{number}", repository.path());
        let request = Request::patch(path, auth, json!({ "state": "closed" }));
        self.gateway()
            .send(&request)
            .await?
            .json::<serde_json::Value>()?;
        Ok(())
    }

    /// The open pull request whose head is the branch `branch` of
    /// `repository`, where there is one: the key of 8.5, read before a
    /// create. GitHub holds at most one open pull request for a head (5.6);
    /// where it lists more, the first is taken.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn open_pull_request(
        &self,
        repository: &Repository,
        branch: &str,
    ) -> Result<Option<PullRequest>, Error> {
        let head = format!("{}:{branch}", repository.owner());
        let path = format!("pulls?state=open&head={}", query_value(&head));
        let open: Vec<PullRequest> = self.list(repository, &path).await?;
        Ok(open.into_iter().next())
    }

    /// Creates the draft pull request of `branch` into `base`, with `title`
    /// and `body` (5.6). Both texts are searched before either is sent
    /// (SEC-13).
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where a part of either text holds a value of
    /// the scan, and [`Error::Invalid`] where either starts with no text of
    /// the host's: nothing is sent then. As [`App::token`] otherwise, and
    /// [`Error::Status`] for a status that is no success.
    pub async fn create_pull_request(
        &self,
        repository: &Repository,
        branch: &str,
        base: &str,
        title: &Text,
        body: &Text,
    ) -> Result<PullRequest, Error> {
        let title = title.written(self.scan(), Surface::PullRequestTitle)?;
        let body = body.written(self.scan(), Surface::PullRequestBody)?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/pulls", repository.path());
        let request = Request::post(
            path,
            auth,
            json!({
                "title": title,
                "body": body,
                "head": branch,
                "base": base,
                "draft": true,
            }),
        );
        self.gateway().send(&request).await?.json()
    }

    /// Writes `body` as the body of the pull request `number` (9.4).
    ///
    /// # Errors
    ///
    /// As [`App::create_pull_request`].
    pub async fn update_pull_request_body(
        &self,
        repository: &Repository,
        number: u64,
        body: &Text,
    ) -> Result<PullRequest, Error> {
        let body = body.written(self.scan(), Surface::PullRequestBody)?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/pulls/{number}", repository.path());
        let request = Request::patch(path, auth, json!({ "body": body }));
        self.gateway().send(&request).await?.json()
    }
}

/// `text` as the value of a parameter of a query: every byte but a letter,
/// a digit and `-._~` escaped.
pub(crate) fn query_value(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::query_value;

    #[test]
    fn a_head_is_escaped_as_the_value_of_a_parameter() {
        assert_eq!(
            query_value("sapientpants:factory/issue-7"),
            "sapientpants%3Afactory%2Fissue-7"
        );
    }
}
