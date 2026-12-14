//! The dispatch's read of the blockers of an issue (GH-23, rule 3 of 5.3),
//! as P-52 saw GitHub give them.
//!
//! - **The native blockers** come in one GraphQL query of the issue, a
//!   composite read (GH-17), with its body and the counts of
//!   `issueDependenciesSummary`, under Issues read (5.7). Its connection
//!   `blockedBy` lists each blocker that the App may read, with its state
//!   and its repository, the blocker added last first, and is read to its
//!   end by `after`. A blocker that the App may not read is in no list: the
//!   count `blockedBy` of the summary holds it among the open ones, and what
//!   it counts beyond the open blockers listed is such a blocker.
//! - **The line of the fallback** is read from the same body
//!   ([`factory_core::blockers::fallback`]), and each issue that it names
//!   and no list holds is read by `GET /repos/{o}/{r}/issues/{n}`, a simple
//!   read in REST with the token of the issue's repository. A 404 is an
//!   issue that the App may not read, as P-52 saw for one of a private
//!   repository, or one that is not there. The issue itself is passed
//!   over.

use factory_core::blockers::{Blockers, IssueRef, State, fallback};
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Repository};
use crate::gateway::{Error, Request};

/// The blockers of the issue, a page of them after a cursor.
const BLOCKERS: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    body
    issueDependenciesSummary { blockedBy }
    blockedBy(first: 100, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes { number state repository { nameWithOwner } }
    }
  } }
}
";

#[derive(Deserialize)]
struct Data {
    repository: RepositoryData,
}

#[derive(Deserialize)]
struct RepositoryData {
    issue: IssueData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueData {
    body: String,
    issue_dependencies_summary: Summary,
    blocked_by: Connection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    blocked_by: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    page_info: PageInfo,
    nodes: Vec<Option<Node>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    number: u64,
    state: String,
    repository: NodeRepository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeRepository {
    name_with_owner: String,
}

/// The state of an issue in REST.
#[derive(Deserialize)]
struct RestIssue {
    state: String,
}

impl App {
    /// The blockers of the issue `number` of `repository` (rule 3 of 5.3):
    /// those that GitHub lists, the count of the open ones that it lists
    /// not, and those that the line of the fallback in its body names.
    ///
    /// # Errors
    ///
    /// As [`App::token`]; [`Error::Query`] where there is no such issue,
    /// and [`Error::Invalid`] where a list holds a null in place of a
    /// blocker, or says that a page follows and names no cursor.
    pub async fn blockers(&self, repository: &Repository, number: u64) -> Result<Blockers, Error> {
        let mut read: Vec<(IssueRef, State)> = Vec::new();
        let mut open = 0_u64;
        let mut after: Option<String> = None;
        let (body, counted) = loop {
            let variables = json!({
                "owner": repository.owner(),
                "name": repository.name(),
                "number": number,
                "after": after,
            });
            let auth = self.token(repository).await?.auth();
            let request = Request::query(BLOCKERS, variables, auth);
            let data: Data = self.gateway().send(&request).await?.data()?;
            let issue = data.repository.issue;
            for node in issue.blocked_by.nodes {
                let node = node.ok_or_else(|| {
                    Error::Invalid(format!(
                        "a list of the blockers of issue {number} of {repository} holds a null"
                    ))
                })?;
                let state = if node.state == "OPEN" {
                    open += 1;
                    State::Open
                } else {
                    State::Closed
                };
                let reference = IssueRef::new(&node.repository.name_with_owner, node.number);
                if !read.iter().any(|(known, _)| *known == reference) {
                    read.push((reference, state));
                }
            }
            let info = issue.blocked_by.page_info;
            if !info.has_next_page {
                break (issue.body, issue.issue_dependencies_summary.blocked_by);
            }
            after = Some(info.end_cursor.ok_or_else(|| {
                Error::Invalid(format!(
                    "a page of the blockers of issue {number} of {repository} names no cursor"
                ))
            })?);
        };
        let itself = IssueRef::new(&repository.to_string(), number);
        for reference in fallback(&body, &repository.to_string()) {
            // GitHub refuses an issue as its own blocker (P-52).
            if reference == itself || read.iter().any(|(known, _)| *known == reference) {
                continue;
            }
            let path = format!(
                "/repos/{}/issues/{}",
                reference.repository, reference.number
            );
            let response = self.get(repository, path).await?;
            let state = if response.status == http::StatusCode::NOT_FOUND {
                State::Unreadable
            } else if response.json::<RestIssue>()?.state == "open" {
                State::Open
            } else {
                State::Closed
            };
            read.push((reference, state));
        }
        Ok(Blockers {
            read,
            unlisted_open: counted.saturating_sub(open),
        })
    }
}
