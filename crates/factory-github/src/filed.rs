//! The issues that the factory files (WI-5, WI-6, 8.5): the create of an issue, with
//! its title, its body and its labels in one request, and the lookup of the
//! issues that the App created since a time, by which a delivery that was
//! cut off finds what it filed. The lookup lists the repository's issues
//! with `creator`, and never uses the search API (8.5).
//!
//! The create is `POST /repos/{o}/{r}/issues`, as GitHub documents it. The
//! labels are added as the App, at the creation of the issue, so their
//! `labeled` events have the App for their actor (PLAN-6). Which labels it
//! names is the caller's: those that the label read of GH-3a found.

use std::time::SystemTime;

use factory_core::follow_up;
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Repository, iso};
use crate::gateway::{Content, Error, Request, Scope};
use crate::text::{Surface, Text};

/// An issue that the App created, as the list of a repository's issues
/// gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub number: u64,
    pub title: String,
    /// Its body; empty where it has none.
    pub body: String,
}

impl App {
    /// Searches the title `title` and the body `body` of the follow-up
    /// `index` with the literal-token scan, as [`App::create_follow_up`]
    /// would, and sends nothing, so that a caller searches every follow-up
    /// before it files the first (WI-5).
    ///
    /// # Errors
    ///
    /// As [`App::create_follow_up`] before it sends anything.
    pub fn search_follow_up(&self, index: usize, title: &str, body: &Text) -> Result<(), Error> {
        self.follow_up_texts(index, title, body).map(|_| ())
    }

    /// The title and the body of the follow-up `index` as they are written:
    /// the title searched as it stands and then made as
    /// [`follow_up::title`] makes it, and the body by the way of every
    /// text (SEC-13, GH-5a, `crate::text`).
    fn follow_up_texts(
        &self,
        index: usize,
        title: &str,
        body: &Text,
    ) -> Result<(String, String), Error> {
        if !self.scan().search(title.as_bytes()).is_empty() {
            return Err(Error::Credential {
                surface: Surface::FollowUpTitle { index },
            });
        }
        let body = body.written(self.scan(), Surface::FollowUpBody { index })?;
        Ok((follow_up::title(title), body))
    }

    /// Files the follow-up `index` as an issue of `repository` with the
    /// title `title`, the body `body` and the labels `labels`, and gives its
    /// number (WI-6). The title is text that an agent chose, and is
    /// searched and written as [`App::search_follow_up`] says.
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where the title or a part of the body holds a
    /// value of the scan, and [`Error::Invalid`] where the body starts with
    /// no text of the host's: nothing is sent then. As [`App::token`]
    /// otherwise, and [`Error::Status`] for a status that is no success.
    pub async fn create_follow_up(
        &self,
        scope: Scope,
        repository: &Repository,
        index: usize,
        title: &str,
        body: &Text,
        labels: &[&str],
    ) -> Result<u64, Error> {
        #[derive(Deserialize)]
        struct Made {
            number: u64,
        }
        let (title, body) = self.follow_up_texts(index, title, body)?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues", repository.path());
        let request = Request::post(
            path,
            auth,
            json!({ "title": title, "body": body, "labels": labels }),
            scope.class(Content::Creates),
        );
        let made: Made = self.gateway().send(&request).await?.json()?;
        Ok(made.number)
    }

    /// The issues of `repository` that the App's bot account created and
    /// that changed at or after `since`, of every state, read to the last
    /// page: `GET /repos/{o}/{r}/issues` with `creator`, `state=all` and
    /// `since`. An issue that was created at or after `since` changed then
    /// too, so each of those is among them. A pull request, which GitHub
    /// lists among the issues, is left out.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn created_issues(
        &self,
        repository: &Repository,
        since: SystemTime,
    ) -> Result<Vec<Created>, Error> {
        #[derive(Deserialize)]
        struct Listed {
            number: u64,
            title: String,
            body: Option<String>,
            pull_request: Option<serde_json::Value>,
        }
        let slug = self.slug().await?;
        let path = format!(
            "issues?state=all&creator={slug}%5Bbot%5D&since={}",
            iso(since)
        );
        let listed: Vec<Listed> = self.list(repository, &path).await?;
        Ok(listed
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .map(|issue| Created {
                number: issue.number,
                title: issue.title,
                body: issue.body.unwrap_or_default(),
            })
            .collect())
    }
}
