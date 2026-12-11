//! The writes of the claim (8.2, steps 3 and 4), each through the serial
//! queue of the gateway (GH-13) with an installation token: the create of
//! the work branch's ref, the force-update of a ref that a cancelled run
//! left, and the changes of the issue's labels with the add-label and
//! remove-label endpoints (GH-1). The reads that decide them, of the ref by
//! its exact name and of the issue's labels, are in [`crate::reads`].
//!
//! What GitHub answers to the create is what probes P-1 and P-45 saw: a 422
//! for an existing ref and for every other fault, told apart by an
//! undocumented message alone. So this module reports the 422 with its
//! message and decides nothing: the claim reads the ref and decides (8.2).

use factory_core::engine::Sha;
use http::StatusCode;
use serde_json::json;

use crate::app::{App, Repository};
use crate::commit::escape;
use crate::gateway::{Content, Error, Request, Response, Scope};

/// What `POST /repos/{o}/{r}/git/refs` answered, where it was a 201 or a
/// 422.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefCreate {
    /// `None` for a 201, and GitHub's `message` for a 422.
    pub refused: Option<String>,
    /// Whether an earlier attempt of the request ended in a Transient
    /// failure, so that it may have taken effect unseen (8.2).
    pub after_transient: bool,
}

impl App {
    /// Creates the branch `branch` at `sha` (8.2, step 3).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is
    /// neither a 201 nor a 422.
    pub async fn create_ref(
        &self,
        scope: Scope,
        repository: &Repository,
        branch: &str,
        sha: &Sha,
    ) -> Result<RefCreate, Error> {
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/git/refs", repository.path());
        let body = json!({ "ref": format!("refs/heads/{branch}"), "sha": sha.0 });
        let response = self
            .gateway()
            .send(&Request::post(path, auth, body, scope.class(Content::None)))
            .await?;
        let refused = match response.status {
            StatusCode::CREATED => None,
            StatusCode::UNPROCESSABLE_ENTITY => Some(message(&response)),
            _ => return Err(status(&response)),
        };
        Ok(RefCreate {
            refused,
            after_transient: response.after_transient,
        })
    }

    /// Moves the branch `branch` to `sha` with `force` (8.2, step 3, for a
    /// ref that a cancelled run left).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success, with GitHub's message, which names a rule that refused it
    /// (GH-22).
    pub async fn force_ref(
        &self,
        scope: Scope,
        repository: &Repository,
        branch: &str,
        sha: &Sha,
    ) -> Result<(), Error> {
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/git/refs/heads/{}", repository.path(), escape(branch));
        let body = json!({ "sha": sha.0, "force": true });
        let response = self
            .gateway()
            .send(&Request::patch(
                path,
                auth,
                body,
                scope.class(Content::None),
            ))
            .await?;
        if !response.status.is_success() {
            return Err(status(&response));
        }
        Ok(())
    }

    /// Adds `labels` to the issue `number` with the add-label endpoint
    /// (GH-1).
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for a status that is no
    /// success.
    pub async fn add_labels(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        labels: &[&str],
    ) -> Result<(), Error> {
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues/{number}/labels", repository.path());
        let body = json!({ "labels": labels });
        let response = self
            .gateway()
            .send(&Request::post(path, auth, body, scope.class(Content::None)))
            .await?;
        if !response.status.is_success() {
            return Err(status(&response));
        }
        Ok(())
    }

    /// Removes `label` from the issue `number` with the remove-label
    /// endpoint (GH-1). A 404 is the answer that GitHub documents for a
    /// label that the issue does not carry, and so the label is removed:
    /// the issue was read before.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Status`] for any other status that
    /// is no success.
    pub async fn remove_label(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
        label: &str,
    ) -> Result<(), Error> {
        let auth = self.token(repository).await?.auth();
        let path = format!(
            "{}/issues/{number}/labels/{}",
            repository.path(),
            escape(label).replace('/', "%2F")
        );
        let response = self
            .gateway()
            .send(&Request::delete(path, auth, scope.class(Content::None)))
            .await?;
        if !response.status.is_success() && response.status != StatusCode::NOT_FOUND {
            return Err(status(&response));
        }
        Ok(())
    }
}

/// GitHub's `message` in the body of `response`.
fn message(response: &Response) -> String {
    match status(response) {
        Error::Status { message, .. } => message,
        other => other.to_string(),
    }
}

/// The error of a status that the caller has no use for.
fn status(response: &Response) -> Error {
    response
        .json::<serde::de::IgnoredAny>()
        .err()
        .unwrap_or_else(|| Error::Status {
            method: response.method.clone(),
            path: response.path.clone(),
            status: response.status,
            message: String::new(),
        })
}
