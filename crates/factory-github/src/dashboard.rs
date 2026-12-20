//! The dashboard issue of a repository (15.5, 8.5) and the nudge of PR-3:
//! the lookup of the issue among those that the App created, its create
//! with the pin that follows it, the edit of its body in place, the time at
//! which a pull request was last marked ready, and the lookup of a nudge
//! among the comments of the dashboard issue.
//!
//! The create is `POST /repos/{o}/{r}/issues` with a title and a body and
//! no label, so that the issue is no work item (5.2). The pin is the GraphQL
//! mutation `pinIssue` by the issue's node id, which the scratch App made
//! with the permissions of 5.7 (P-56). The edit is `PATCH
//! /repos/{o}/{r}/issues/{n}` with the body alone. The lookup lists the
//! issues that the App created, of every state, with `creator` (8.5): a list
//! first showed a new issue 5.7 to 8.6 s after its create (P-56), which the
//! caller allows for. The time at which a pull request was last marked
//! ready is that of the last `ready_for_review` event of
//! `GET /repos/{o}/{r}/issues/{n}/events`, as GitHub documents the event,
//! which no probe read. A nudge is found by its marker on the first line of
//! a comment of the dashboard issue that the App's bot account wrote, in
//! `GET /repos/{o}/{r}/issues/{n}/comments`.

use std::time::SystemTime;

use factory_core::dashboard::{TITLE, is_dashboard, is_nudge};
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Repository, timestamp};
use crate::gateway::{Content, Error, Request, Scope};
use crate::text::{Surface, Text};

/// An issue that the App created as a dashboard issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub number: u64,
    /// Its node id, by which it is pinned.
    pub node_id: String,
}

/// The pin of an issue.
const PIN: &str = "mutation($input: PinIssueInput!) {
  pinIssue(input: $input) { issue { number isPinned } }
}
";

impl App {
    /// The dashboard issue of `repository`, where the lookup of 8.5 finds
    /// one: of the issues that the App's bot account created, of every
    /// state, those whose body starts with the marker of 15.5, the oldest of
    /// them. A pull request, which GitHub lists among the issues, is left
    /// out.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn find_dashboard(&self, repository: &Repository) -> Result<Option<Made>, Error> {
        #[derive(Deserialize)]
        struct Listed {
            number: u64,
            node_id: String,
            body: Option<String>,
            pull_request: Option<serde_json::Value>,
        }
        let slug = self.slug().await?;
        let path = format!("issues?state=all&creator={slug}%5Bbot%5D");
        let listed: Vec<Listed> = self.list(repository, &path).await?;
        Ok(listed
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .filter(|issue| issue.body.as_deref().is_some_and(is_dashboard))
            .min_by_key(|issue| issue.number)
            .map(|issue| Made {
                number: issue.number,
                node_id: issue.node_id,
            }))
    }

    /// Creates the dashboard issue of `repository` with the body `body`,
    /// and no label (5.2).
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where a part of `body` holds a value of the
    /// scan, and [`Error::Invalid`] where it starts with no text of the
    /// host's: nothing is sent then. As [`App::token`] otherwise, and
    /// [`Error::Status`] for a status that is no success.
    pub async fn create_dashboard(
        &self,
        scope: Scope,
        repository: &Repository,
        body: &Text,
    ) -> Result<Made, Error> {
        #[derive(Deserialize)]
        struct Created {
            number: u64,
            node_id: String,
        }
        let body = body.written(self.scan(), Surface::Dashboard)?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues", repository.path());
        let request = Request::post(
            path,
            auth,
            json!({ "title": TITLE, "body": body }),
            scope.class(Content::Creates),
        );
        let created: Created = self.gateway().send(&request).await?.json()?;
        Ok(Made {
            number: created.number,
            node_id: created.node_id,
        })
    }

    /// Pins the issue whose node id is `node_id` to `repository` (15.5).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Query`] where GitHub refuses the
    /// mutation, as for a repository that has as many pinned issues as
    /// GitHub allows.
    pub async fn pin_issue(
        &self,
        scope: Scope,
        repository: &Repository,
        node_id: &str,
    ) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "pinIssue")]
            pinned: Option<serde_json::Value>,
        }
        let auth = self.token(repository).await?.auth();
        let variables = json!({ "input": { "issueId": node_id } });
        let request = Request::mutation(PIN, variables, auth, scope.class(Content::None));
        let data: Data = self.gateway().send(&request).await?.data()?;
        data.pinned.map(|_| ()).ok_or_else(|| {
            Error::Query(format!(
                "the issue {node_id} of {repository} was not pinned"
            ))
        })
    }

    /// Writes `body` as the body of the dashboard issue `number` of
    /// `repository`, in place (15.5).
    ///
    /// # Errors
    ///
    /// As [`App::create_dashboard`].
    pub async fn edit_dashboard(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        body: &Text,
    ) -> Result<(), Error> {
        let body = body.written(self.scan(), Surface::Dashboard)?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues/{number}", repository.path());
        let request = Request::patch(
            path,
            auth,
            json!({ "body": body }),
            scope.class(Content::Creates),
        );
        self.gateway()
            .send(&request)
            .await?
            .json::<serde_json::Value>()?;
        Ok(())
    }

    /// When the pull request `number` of `repository` was last marked ready
    /// for review: the time of the last `ready_for_review` event of its
    /// events, or `None` where it has none.
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn ready_since(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Option<SystemTime>, Error> {
        #[derive(Deserialize)]
        struct Event {
            event: String,
            created_at: Option<String>,
        }
        let events: Vec<Event> = self
            .list(repository, &format!("issues/{number}/events"))
            .await?;
        Ok(events
            .iter()
            .filter(|event| event.event == "ready_for_review")
            .filter_map(|event| event.created_at.as_deref().and_then(timestamp))
            .max())
    }

    /// Whether the dashboard issue `dashboard` of `repository` holds the
    /// nudge of the pull request `pull_request`: a comment of the App's bot
    /// account whose first line is the nudge's marker (PR-3, 8.5).
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn nudged(
        &self,
        repository: &Repository,
        dashboard: u64,
        pull_request: u64,
    ) -> Result<bool, Error> {
        #[derive(Deserialize)]
        struct Author {
            login: String,
        }
        #[derive(Deserialize)]
        struct Listed {
            body: Option<String>,
            user: Option<Author>,
        }
        let bot = format!("{}[bot]", self.slug().await?);
        let comments: Vec<Listed> = self
            .list(repository, &format!("issues/{dashboard}/comments"))
            .await?;
        Ok(comments.iter().any(|comment| {
            comment.user.as_ref().is_some_and(|user| user.login == bot)
                && comment
                    .body
                    .as_deref()
                    .is_some_and(|body| is_nudge(body, pull_request))
        }))
    }
}
