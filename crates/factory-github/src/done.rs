//! The writes of `done` beside the final status comment (12.3, step 4): the
//! close of the issue as completed where GitHub has not closed it, and the
//! delete of the work branch (18.2). Each is made after a read that finds
//! it still to be made, so a `sf run` that was cut off after either makes
//! it no second time (8.5, ORCH-7).

use http::StatusCode;
use serde_json::json;

use crate::app::{App, Repository};
use crate::commit::escape;
use crate::gateway::{Content, Error, Request, Scope};

impl App {
    /// Closes the issue `number` as completed where it is open, and says
    /// whether it was. The repository's auto-close setting may be off, so a
    /// merge need not have closed it (12.3).
    ///
    /// # Errors
    ///
    /// As [`App::issue_fields`], and [`Error::Status`] where GitHub refuses
    /// the close.
    pub async fn close_issue(
        &self,
        scope: Scope,
        repository: &Repository,
        number: u64,
    ) -> Result<bool, Error> {
        if !self.issue_fields(repository, number).await?.open {
            return Ok(false);
        }
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/issues/{number}", repository.path());
        let body = json!({ "state": "closed", "state_reason": "completed" });
        self.gateway()
            .send(&Request::patch(
                path,
                auth,
                body,
                scope.class(Content::None),
            ))
            .await?
            .json::<serde_json::Value>()?;
        Ok(true)
    }

    /// Deletes the branch `branch` where it is there, and says whether it
    /// was. GitHub may have deleted the head branch of a merged pull request
    /// itself; a 422 that says the ref does not exist is that too.
    ///
    /// # Errors
    ///
    /// As [`App::branch_head`], and [`Error::Status`] for a status of the
    /// delete that is no success, with GitHub's message, which names a rule
    /// that refused it (GH-22).
    pub async fn delete_branch(
        &self,
        scope: Scope,
        repository: &Repository,
        branch: &str,
    ) -> Result<bool, Error> {
        if self.branch_head(repository, branch).await?.is_none() {
            return Ok(false);
        }
        let auth = self.token(repository).await?.auth();
        let path = format!("{}/git/refs/heads/{}", repository.path(), escape(branch));
        let response = self
            .gateway()
            .send(&Request::delete(path, auth, scope.class(Content::None)))
            .await?;
        if response.status.is_success() {
            return Ok(true);
        }
        match response.json::<serde::de::IgnoredAny>() {
            Err(Error::Status {
                status, message, ..
            }) if status == StatusCode::UNPROCESSABLE_ENTITY
                && message.contains("Reference does not exist") =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
            Ok(_) => Ok(true),
        }
    }
}
