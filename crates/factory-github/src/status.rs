//! The status comment of a run (5.4): its create at the claim (8.2, step 5),
//! its edit in place, and the lookup of GH-5 that stands in for the journal
//! where the run's row does not hold its id (8.5, ORCH-7).
//!
//! The create is `POST /repos/{o}/{r}/issues/{n}/comments` and the edit
//! `PATCH /repos/{o}/{r}/issues/comments/{id}`, as GitHub documents them;
//! the lookup lists the comments of the issue with
//! `GET /repos/{o}/{r}/issues/{n}/comments`, in pages, the oldest first, as
//! GitHub documents it. None of the three was observed by a probe. Each
//! text takes the way of [`crate::text`], so that the human-readable part
//! passes through the search of the literal-token scan and the encoder
//! (SEC-13, GH-5a).

use factory_core::status::{Marker, OPENING};
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Repository};
use crate::gateway::{Content, Error, Request, Scope};
use crate::queue::Object;
use crate::text::{Surface, Text};

/// A status comment that the lookup of GH-5 found: its id and its marker.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The id of the comment in REST.
    pub id: u64,
    /// The marker that starts its body, where it reads as one.
    pub marker: Option<Marker>,
    /// When it was created, as REST gives it, which the claim did (8.2).
    pub created_at: Option<String>,
}

/// A comment of the REST list.
#[derive(Deserialize)]
struct Listed {
    id: u64,
    body: Option<String>,
    user: Option<Author>,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Author {
    id: u64,
}

impl App {
    /// Creates the status comment on the issue `number` with `text`, and
    /// gives its id.
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where a part of `text` holds a value of the
    /// scan, and [`Error::Invalid`] where it starts with no text of the
    /// host's: nothing is sent then. As [`App::token`] otherwise, and
    /// [`Error::Status`] for a status that is no success.
    pub async fn create_status_comment(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        text: &Text,
    ) -> Result<u64, Error> {
        #[derive(Deserialize)]
        struct Written {
            id: u64,
        }
        let body = text.written(self.scan(), Surface::StatusComment { number })?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues/{number}/comments", repository.path());
        let request = Request::post(
            path,
            auth,
            json!({ "body": body }),
            scope.class(Content::Creates),
        );
        let written: Written = self.gateway().send(&request).await?.json()?;
        Ok(written.id)
    }

    /// Edits the status comment `id` on the issue `number` in place, to
    /// `text`.
    ///
    /// # Errors
    ///
    /// As [`App::create_status_comment`].
    pub async fn update_status_comment(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        id: u64,
        text: &Text,
    ) -> Result<(), Error> {
        let body = text.written(self.scan(), Surface::StatusComment { number })?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues/comments/{id}", repository.path());
        let request = Request::patch(
            path,
            auth,
            json!({ "body": body }),
            scope.class(Content::Creates),
        )
        .writes(Object::Comment);
        self.gateway()
            .send(&request)
            .await?
            .json::<serde::de::IgnoredAny>()?;
        Ok(())
    }

    /// The status comment of the issue `number` as GH-5 finds it on a
    /// rebuild: the most recently created comment of the App's bot account
    /// whose body starts with the marker block, where there is one, and its
    /// marker where that reads as one of `v1`. Whose run it is, is the
    /// caller's to read from its marker (ORCH-7).
    ///
    /// # Errors
    ///
    /// As [`App::token`] and [`App::bot_id`].
    pub async fn find_status_comment(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Option<Found>, Error> {
        let bot = self.bot_id(repository).await?;
        let listed: Vec<Listed> = self
            .list(repository, &format!("issues/{number}/comments"))
            .await?;
        // The list is the oldest first, so the last that matches is the
        // most recently created.
        Ok(listed
            .into_iter()
            .filter(|comment| comment.user.as_ref().is_some_and(|user| user.id == bot))
            .filter(|comment| {
                comment
                    .body
                    .as_deref()
                    .is_some_and(|body| body.starts_with(OPENING))
            })
            .map(|comment| Found {
                id: comment.id,
                marker: comment.body.as_deref().and_then(Marker::read),
                created_at: comment.created_at,
            })
            .next_back())
    }
}
