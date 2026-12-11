//! A comment on an issue, written through the way of [`crate::text`] and read
//! back as `bodyHTML`: the calls of the test of the encoder against GitHub
//! (19.4), which the status comment of M1b builds on (5.4).
//!
//! The write is `POST /repos/{o}/{r}/issues/{n}/comments`, as GitHub
//! documents it; the read is a GraphQL query of the comment's node. Probe
//! P-15 read `bodyHTML` of a comment through its issue, and saw a
//! `user-mention` go with a notification and an `issue-link` with a
//! cross-reference in every case.

use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Repository};
use crate::gateway::{Content, Error, Request, Scope};
use crate::text::{Surface, Text};

/// A comment that the App wrote: its id in REST and its node id in GraphQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// The id in REST.
    pub id: u64,
    /// The node id in GraphQL.
    pub node_id: String,
}

/// The read of a comment's HTML.
const BODY_HTML: &str = "query($id: ID!) {
  node(id: $id) { __typename ... on IssueComment { bodyHTML } }
}
";

impl App {
    /// Writes `text` as a comment on the issue `number` of `repository`,
    /// after the search of the literal-token scan and the encoder (SEC-13,
    /// GH-5a).
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where a part of `text` holds a value of the
    /// scan, and [`Error::Invalid`] where it starts with no text of the
    /// host's: nothing is sent then. As [`App::token`] otherwise, and
    /// [`Error::Status`] for a status that is no success.
    pub async fn comment(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        text: &Text,
    ) -> Result<Comment, Error> {
        #[derive(Deserialize)]
        struct Written {
            id: u64,
            node_id: String,
        }
        let body = text.written(self.scan(), Surface::IssueComment { number })?;
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues/{number}/comments", repository.path());
        let request = Request::post(
            path,
            auth,
            json!({ "body": body }),
            scope.class(Content::Creates),
        );
        let written: Written = self.gateway().send(&request).await?.json()?;
        Ok(Comment {
            id: written.id,
            node_id: written.node_id,
        })
    }

    /// The comment `comment` of `repository` as GitHub renders it, its
    /// `bodyHTML`.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Query`] where there is no such
    /// comment.
    pub async fn comment_html(
        &self,
        repository: &Repository,
        comment: &Comment,
    ) -> Result<String, Error> {
        #[derive(Deserialize)]
        struct Data {
            node: Option<Node>,
        }
        #[derive(Deserialize)]
        struct Node {
            #[serde(rename = "bodyHTML")]
            body_html: String,
        }
        let auth = self.token(repository).await?.auth();
        let request = Request::query(BODY_HTML, json!({ "id": comment.node_id }), auth);
        let data: Data = self.gateway().send(&request).await?.data()?;
        data.node.map(|node| node.body_html).ok_or_else(|| {
            Error::Query(format!(
                "comment {} of {repository} is not there",
                comment.id
            ))
        })
    }
}
