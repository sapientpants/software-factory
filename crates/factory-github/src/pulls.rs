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
//! The stage `ready` marks the pull request ready for review (VAL-14) and
//! requests a review from the approver (4.2), each after a read, so that a
//! replay makes neither a second time (8.5): a pull request that is no
//! draft is not marked again, and no review is requested from an approver
//! whom it lists as requested already or who has reviewed its head. REST
//! has no call that ends a draft, so the mark is the GraphQL mutation
//! `markPullRequestReadyForReview`, by the node id of the pull request.
//!
//! A review is read with its body and the kind and the id of its author,
//! and its line comments by the review's id, so that the review of an
//! authorised actor that requests changes becomes gate feedback (PR-1).
//!
//! The calls are `GET /repos/{o}/{r}/pulls` with `head` and `state`, `POST
//! /repos/{o}/{r}/pulls`, `GET` and `PATCH /repos/{o}/{r}/pulls/{n}`, `GET
//! /repos/{o}/{r}/pulls/{n}/reviews`, `GET
//! /repos/{o}/{r}/pulls/{n}/reviews/{id}/comments`, `GET` and `POST
//! /repos/{o}/{r}/pulls/{n}/requested_reviewers` and the mutation, as
//! GitHub documents them. No probe wrote or read a pull request.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::json;

use factory_core::engine::Sha;
use factory_core::readiness::{Account, AccountKind};

use crate::app::{App, Repository, timestamp};
use crate::gateway::{Content, Error, Request, Scope};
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
    /// Its body, where it has one.
    #[serde(default)]
    pub body: Option<String>,
}

/// A pull request as the read of ORCH-9 takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRead {
    pub number: u64,
    /// Whether it is open.
    pub open: bool,
    /// Whether it is merged.
    pub merged: bool,
    /// Whether it is a draft.
    pub draft: bool,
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
    /// The kind of its author, where GitHub names one.
    pub author_kind: Option<AccountKind>,
    /// The id of its author in REST, where GitHub names one.
    pub author_id: Option<u64>,
    /// Its body, empty where it has none.
    pub body: String,
    /// When it was submitted, where GitHub gives a time that reads as one.
    pub submitted_at: Option<std::time::SystemTime>,
}

impl Review {
    /// Its author as an [`Account`], whose permission SEC-1 asks for where
    /// it is a User.
    #[must_use]
    pub fn author(&self) -> Option<Account> {
        Some(Account {
            kind: self.author_kind?,
            login: self.login.clone()?,
            id: self.author_id,
        })
    }
}

/// A line comment of a review (PR-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    /// Its id in REST.
    pub id: u64,
    /// Its author, where GitHub names one.
    pub author: Option<Account>,
    /// The path that it is on.
    pub path: String,
    /// Its line in the current diff, `None` where it is on no line of it.
    pub line: Option<u64>,
    /// Its text.
    pub body: String,
}

/// The answer of `GET /repos/{o}/{r}/pulls/{n}`.
#[derive(Deserialize)]
struct Pull {
    number: u64,
    node_id: String,
    state: String,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    draft: bool,
    head: Head,
}

/// The answer of `GET /repos/{o}/{r}/pulls/{n}/requested_reviewers`.
#[derive(Deserialize)]
struct Requested {
    users: Vec<User>,
}

/// The mark of ready (VAL-14).
const MARK_READY: &str = "mutation($input: MarkPullRequestReadyForReviewInput!) {
  markPullRequestReadyForReview(input: $input) { pullRequest { isDraft } }
}
";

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
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    submitted_at: Option<String>,
}

/// A line comment of a review as REST gives it.
#[derive(Deserialize)]
struct RestComment {
    id: u64,
    user: Option<User>,
    path: String,
    line: Option<u64>,
    #[serde(default)]
    body: String,
}

#[derive(Deserialize)]
struct User {
    login: String,
    #[serde(default)]
    id: Option<u64>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

impl User {
    fn kind(&self) -> AccountKind {
        match self.kind.as_deref() {
            Some("User") => AccountKind::User,
            Some("Bot") => AccountKind::Bot,
            _ => AccountKind::Other,
        }
    }

    fn account(self) -> Account {
        Account {
            kind: self.kind(),
            id: self.id,
            login: self.login,
        }
    }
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
        let pull = self.pull(repository, number).await?;
        Ok(PullRequestRead {
            number: pull.number,
            open: pull.state == "open",
            merged: pull.merged,
            draft: pull.draft,
            head: pull.head.sha.map(Sha),
        })
    }

    /// The pull request `number` as REST gives it.
    async fn pull(&self, repository: &Repository, number: u64) -> Result<Pull, Error> {
        let path = format!("{}/pulls/{number}", repository.path());
        self.get(repository, path).await?.json()
    }

    /// Marks the pull request `number` ready for review under its key of
    /// 8.5, and says whether it did: it is read first, and one that is no
    /// draft is not marked again.
    ///
    /// # Errors
    ///
    /// As [`App::pull_request`], and [`Error::Query`] where GitHub refuses
    /// the mutation.
    pub async fn mark_ready(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
    ) -> Result<bool, Error> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "markPullRequestReadyForReview")]
            marked: Option<serde_json::Value>,
        }
        let pull = self.pull(repository, number).await?;
        if !pull.draft {
            return Ok(false);
        }
        let auth = self.token(repository).await?.auth();
        let variables = json!({ "input": { "pullRequestId": pull.node_id } });
        let request = Request::mutation(MARK_READY, variables, auth, scope.class(Content::None));
        let data: Data = self.gateway().send(&request).await?.data()?;
        data.marked.map(|_| true).ok_or_else(|| {
            Error::Query(format!(
                "pull request {number} of {repository} was not marked ready"
            ))
        })
    }

    /// Requests a review of the pull request `number` from `login` under
    /// its key of 8.5 (4.2), and says whether it did: the requested
    /// reviewers and the reviews are read first, and no review is requested
    /// from an account that is requested already, or that has reviewed the
    /// head of the pull request, which GitHub takes off the list.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] where GitHub refuses the
    /// request: a `422` for an account that is no collaborator.
    pub async fn request_review(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        login: &str,
    ) -> Result<bool, Error> {
        let path = format!("{}/pulls/{number}/requested_reviewers", repository.path());
        let requested: Requested = self.get(repository, path.clone()).await?.json()?;
        if requested.users.iter().any(|user| user.login == login) {
            return Ok(false);
        }
        let head = self.pull(repository, number).await?.head.sha.map(Sha);
        let reviews = self.reviews(repository, number).await?;
        let reviewed = reviews
            .iter()
            .any(|review| review.login.as_deref() == Some(login) && review.commit == head);
        if reviewed {
            return Ok(false);
        }
        let auth = self.token(repository).await?.auth();
        let request = Request::post(
            path,
            auth,
            json!({ "reviewers": [login] }),
            scope.class(Content::None),
        );
        self.gateway()
            .send(&request)
            .await?
            .json::<serde_json::Value>()?;
        Ok(true)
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
                author_kind: review.user.as_ref().map(User::kind),
                author_id: review.user.as_ref().and_then(|user| user.id),
                login: review.user.map(|user| user.login),
                state: review.state,
                commit: review.commit_id.map(Sha),
                body: review.body.unwrap_or_default(),
                submitted_at: review.submitted_at.as_deref().and_then(timestamp),
            })
            .collect())
    }

    /// The line comments of the review `review` of the pull request
    /// `number`, in the order that GitHub gives them.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn review_comments(
        &self,
        repository: &Repository,
        number: u64,
        review: u64,
    ) -> Result<Vec<ReviewComment>, Error> {
        let comments: Vec<RestComment> = self
            .list(
                repository,
                &format!("pulls/{number}/reviews/{review}/comments"),
            )
            .await?;
        Ok(comments
            .into_iter()
            .map(|comment| ReviewComment {
                id: comment.id,
                author: comment.user.map(User::account),
                path: comment.path,
                line: comment.line,
                body: comment.body,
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
        scope: Scope,
        repository: &Repository,
        number: u64,
    ) -> Result<(), Error> {
        if !self.pull_request(repository, number).await?.open {
            return Ok(());
        }
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/pulls/{number}", repository.path());
        let request = Request::patch(
            path,
            auth,
            json!({ "state": "closed" }),
            scope.class(Content::None),
        );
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
        scope: Scope,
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
            scope.class(Content::Creates),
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
        scope: Scope,
        repository: &Repository,
        number: u64,
        body: &Text,
    ) -> Result<PullRequest, Error> {
        let body = body.written(self.scan(), Surface::PullRequestBody)?;
        self.patch_body(scope, repository, number, &body).await
    }

    /// Writes `body` as the body of the pull request `open`, which its
    /// lookup by the head branch found, where `open` holds another body
    /// (8.5): a replay that finds the body written sends nothing. Whether
    /// the body was sent.
    ///
    /// # Errors
    ///
    /// As [`App::update_pull_request_body`]: the text is searched first,
    /// also where it is not sent (SEC-13).
    pub async fn write_pull_request_body(
        &self,
        scope: Scope,
        repository: &Repository,
        open: &PullRequest,
        body: &Text,
    ) -> Result<bool, Error> {
        let body = body.written(self.scan(), Surface::PullRequestBody)?;
        if open.body.as_deref() == Some(body.as_str()) {
            return Ok(false);
        }
        self.patch_body(scope, repository, open.number, &body)
            .await
            .map(|_| true)
    }

    /// Sends `body`, as written, as the body of the pull request `number`.
    async fn patch_body(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        body: &str,
    ) -> Result<PullRequest, Error> {
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/pulls/{number}", repository.path());
        let request = Request::patch(
            path,
            auth,
            json!({ "body": body }),
            scope.class(Content::Creates),
        );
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
