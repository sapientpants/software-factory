//! The claim's read of an issue (GH-21): the first read as one GraphQL
//! query, the older pages of its events to their end, and those of its
//! comments for as far as the walk of SEC-4 goes and for at most
//! [`COMMENT_PAGES`].
//!
//! An answer that holds a null where an item of a list stands is not read: a
//! rename that is passed over would be an editor whom SEC-2 never sees. Nor
//! is one that lacks a field, but for an account, which then counts as one
//! that GitHub does not name.

use factory_core::readiness::{
    Account, AccountKind, Authority, Change, Comments, Edit, Event, Issue, IssueComment, Timestamp,
};
use factory_core::snapshot::walk_goes_on;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::app::{App, Repository};
use crate::gateway::{Error, Request};

/// The pages of comments that a claim reads at most, the first read among
/// them (GH-21) *(tunable)*.
pub const COMMENT_PAGES: usize = 10;

/// What both the first read and the read of an older page select.
macro_rules! account {
    () => {
        "fragment account on Actor {
  __typename login ... on User { databaseId } ... on Bot { databaseId }
}"
    };
}

macro_rules! events {
    ($arguments:literal) => {
        concat!(
            "timelineItems(last: 100, ",
            $arguments,
            "itemTypes: [RENAMED_TITLE_EVENT, LABELED_EVENT, UNLABELED_EVENT]) {
      pageInfo { hasPreviousPage startCursor }
      nodes {
        __typename
        ... on RenamedTitleEvent { createdAt actor { ...account } }
        ... on LabeledEvent { createdAt actor { ...account } label { name } }
        ... on UnlabeledEvent { createdAt actor { ...account } label { name } }
      }
    }"
        )
    };
}

/// The events that the decision of SEC-1 reads (D-65): those of the claim
/// with the closes, each with the type of its closer, and the reopens,
/// which 13.7 reads for a stop. The claim's read leaves them out, so that a
/// closer that GitHub answers with an error fails no claim.
macro_rules! input_events {
    ($arguments:literal) => {
        concat!(
            "timelineItems(last: 100, ",
            $arguments,
            "itemTypes: [RENAMED_TITLE_EVENT, LABELED_EVENT, UNLABELED_EVENT, CLOSED_EVENT,
        REOPENED_EVENT]) {
      pageInfo { hasPreviousPage startCursor }
      nodes {
        __typename
        ... on RenamedTitleEvent { createdAt actor { ...account } }
        ... on LabeledEvent { createdAt actor { ...account } label { name } }
        ... on UnlabeledEvent { createdAt actor { ...account } label { name } }
        ... on ClosedEvent { createdAt actor { ...account } closer { __typename } }
        ... on ReopenedEvent { createdAt actor { ...account } }
      }
    }"
        )
    };
}

macro_rules! comments {
    ($arguments:literal) => {
        concat!(
            "comments(last: 100",
            $arguments,
            ") {
      totalCount pageInfo { hasPreviousPage startCursor }
      nodes { createdAt author { ...account } isMinimized body }
    }"
        )
    };
}

/// The first read.
const FIRST: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    state createdAt title body lastEditedAt author { ...account }
    labels(first: 100) { pageInfo { hasNextPage } nodes { name } }
    userContentEdits(first: 100) {
      pageInfo { hasNextPage } nodes { editedAt editor { ...account } }
    }
    ",
    events!(""),
    "
    ",
    comments!(""),
    "
  } }
}
",
    account!()
);

/// The read of ORCH-9: the state, the title, the body and the labels of the
/// issue, and none of the lists of GH-21. The title and the body come from
/// the fields that the claim hashed (SEC-4).
const FIELDS: &str = "query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    state title body
    labels(first: 100) { pageInfo { hasNextPage } nodes { name } }
  } }
}
";

/// The read of the human inputs: the state, the time of creation, the
/// author and the labels of the issue, and the newest page of the events
/// that [`input_events`] names. The time and the author are for PLAN-6.
const INPUTS: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    state createdAt author { ...account }
    labels(first: 100) { pageInfo { hasNextPage } nodes { name } }
    ",
    input_events!(""),
    "
  } }
}
",
    account!()
);

/// The page of those events before a cursor.
const OLDER_INPUT_EVENTS: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $before: String!) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    ",
    input_events!("before: $before, "),
    "
  } }
}
",
    account!()
);

/// The page of the events before a cursor.
const OLDER_EVENTS: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $before: String!) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    ",
    events!("before: $before, "),
    "
  } }
}
",
    account!()
);

/// The page of the comments before a cursor.
const OLDER_COMMENTS: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $before: String!) {
  repository(owner: $owner, name: $name) { issue(number: $number) {
    ",
    comments!(", before: $before"),
    "
  } }
}
",
    account!()
);

#[derive(Deserialize)]
struct Data<T> {
    repository: RepositoryData<T>,
}

#[derive(Deserialize)]
struct RepositoryData<T> {
    issue: T,
}

#[derive(Deserialize)]
struct FieldsData {
    state: String,
    title: String,
    body: String,
    labels: Forward<Name>,
}

/// What the read of ORCH-9 takes of an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueFields {
    /// Whether it is open.
    pub open: bool,
    pub title: String,
    pub body: String,
    /// The names of the labels that it carries.
    pub labels: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FirstData {
    state: String,
    created_at: Timestamp,
    title: String,
    body: String,
    /// Null for a body that was never edited. With a function named, serde
    /// takes a missing field for an error and not for a null.
    #[serde(deserialize_with = "Option::deserialize")]
    last_edited_at: Option<Timestamp>,
    author: Option<AccountData>,
    labels: Forward<Name>,
    user_content_edits: Forward<EditData>,
    #[serde(flatten)]
    events: EventsData,
    #[serde(flatten)]
    comments: CommentsData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InputsData {
    state: String,
    created_at: Timestamp,
    author: Option<AccountData>,
    labels: Forward<Name>,
    #[serde(flatten)]
    events: EventsData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventsData {
    timeline_items: Backward<EventData>,
}

#[derive(Deserialize)]
struct CommentsData {
    comments: Backward<CommentData>,
}

/// A page that was asked for with `first`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Forward<T> {
    page_info: ForwardInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForwardInfo {
    has_next_page: bool,
}

/// A page that was asked for with `last`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backward<T> {
    /// Asked for of the comments alone.
    total_count: Option<usize>,
    page_info: BackwardInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackwardInfo {
    has_previous_page: bool,
    start_cursor: Option<String>,
}

impl<T> Backward<T> {
    /// The cursor of the page before this one, where there is one.
    fn before(&self) -> Result<Option<String>, Error> {
        match (
            &self.page_info.start_cursor,
            self.page_info.has_previous_page,
        ) {
            (_, false) => Ok(None),
            (Some(cursor), true) => Ok(Some(cursor.clone())),
            (None, true) => Err(Error::Invalid(
                "a page reports a page before it and has no cursor".to_owned(),
            )),
        }
    }
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountData {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
    database_id: Option<u64>,
}

impl From<AccountData> for Account {
    fn from(data: AccountData) -> Self {
        let kind = match data.kind.as_str() {
            "User" => AccountKind::User,
            "Bot" => AccountKind::Bot,
            _ => AccountKind::Other,
        };
        Self {
            kind,
            login: data.login,
            id: data.database_id,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditData {
    edited_at: Timestamp,
    editor: Option<AccountData>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename", rename_all_fields = "camelCase")]
enum EventData {
    #[serde(rename = "RenamedTitleEvent")]
    Renamed {
        created_at: Timestamp,
        actor: Option<AccountData>,
    },
    #[serde(rename = "LabeledEvent")]
    Labeled {
        created_at: Timestamp,
        actor: Option<AccountData>,
        label: Name,
    },
    #[serde(rename = "UnlabeledEvent")]
    Unlabeled {
        created_at: Timestamp,
        actor: Option<AccountData>,
        label: Name,
    },
    #[serde(rename = "ClosedEvent")]
    Closed {
        created_at: Timestamp,
        actor: Option<AccountData>,
        /// The pull request or the commit that closed it, of which the type
        /// alone is read. With a function named, serde takes a missing field
        /// for an error and not for a null.
        #[serde(deserialize_with = "Option::deserialize")]
        closer: Option<Closer>,
    },
    #[serde(rename = "ReopenedEvent")]
    Reopened {
        created_at: Timestamp,
        actor: Option<AccountData>,
    },
}

/// The pull request or the commit that closed an issue, of which nothing
/// is read but that there is one.
#[derive(Deserialize)]
struct Closer {}

impl From<EventData> for Event {
    fn from(data: EventData) -> Self {
        let (at, actor, change) = match data {
            EventData::Renamed { created_at, actor } => (created_at, actor, Change::Renamed),
            EventData::Labeled {
                created_at,
                actor,
                label,
            } => (created_at, actor, Change::Labeled(label.name)),
            EventData::Unlabeled {
                created_at,
                actor,
                label,
            } => (created_at, actor, Change::Unlabeled(label.name)),
            EventData::Closed {
                created_at,
                actor,
                closer,
            } => (
                created_at,
                actor,
                Change::Closed {
                    closer: closer.is_some(),
                },
            ),
            EventData::Reopened { created_at, actor } => (created_at, actor, Change::Reopened),
        };
        Self {
            at,
            actor: actor.map(Account::from),
            change,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentData {
    created_at: Timestamp,
    author: Option<AccountData>,
    is_minimized: bool,
    body: String,
}

impl From<CommentData> for IssueComment {
    fn from(data: CommentData) -> Self {
        Self {
            author: data.author.map(Account::from),
            created_at: data.created_at,
            body: data.body,
            minimised: data.is_minimized,
        }
    }
}

/// `older` and then `newer`, each the oldest first.
fn joined<T, U: From<T>>(older: Vec<T>, newer: Vec<U>) -> Vec<U> {
    older.into_iter().map(U::from).chain(newer).collect()
}

/// An issue as the claim reads it, with the newest page of its comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRead {
    repository: Repository,
    number: u64,
    /// The issue, with its events to their end.
    pub issue: Issue,
    /// The comments of the pages that were read.
    pub comments: Comments,
    /// The cursor of the page of comments before them.
    older_comments: Option<String>,
}

impl App {
    /// Reads the issue `number` of `repository` (GH-21): the first read, and
    /// the older pages of its events to their end. What else is older than
    /// the newest page of its comments is for [`App::read_comments`], once
    /// nothing refuses the issue.
    ///
    /// # Errors
    ///
    /// As [`App::token`], and [`Error::Query`] where there is no such issue.
    /// [`Error::Invalid`] where the issue has more labels than one page.
    pub async fn read_issue(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<IssueRead, Error> {
        let first: FirstData = self.query(repository, number, FIRST, None).await?;
        if first.labels.page_info.has_next_page {
            return Err(Error::Invalid(format!(
                "issue {number} of {repository} has more labels than one page holds"
            )));
        }
        let events = self
            .older_events(repository, number, first.events, OLDER_EVENTS)
            .await?;
        let comments = first.comments.comments;
        let older_comments = comments.before()?;
        Ok(IssueRead {
            repository: repository.clone(),
            number,
            issue: Issue {
                open: first.state == "OPEN",
                created_at: Some(first.created_at),
                title: first.title,
                body: first.body,
                last_edited_at: first.last_edited_at,
                author: first.author.map(Account::from),
                labels: first
                    .labels
                    .nodes
                    .into_iter()
                    .map(|label| label.name)
                    .collect(),
                edits: first
                    .user_content_edits
                    .nodes
                    .into_iter()
                    .map(|edit| Edit {
                        at: edit.edited_at,
                        editor: edit.editor.map(Account::from),
                    })
                    .collect(),
                more_edits: first.user_content_edits.page_info.has_next_page,
                events,
            },
            comments: Comments {
                total_count: comments.total_count.ok_or_else(|| {
                    Error::Invalid("the comments come without their `totalCount`".to_owned())
                })?,
                oldest_read: older_comments.is_none(),
                read: joined(comments.nodes, Vec::new()),
            },
            older_comments,
        })
    }

    /// What the decision of SEC-1 on every human input reads of the issue
    /// `number` (D-65): its state, its labels, and its events to their end,
    /// the closes and the reopens among them. The title, the body, the edit
    /// history and the comments are left empty.
    ///
    /// # Errors
    ///
    /// As [`App::read_issue`].
    pub async fn read_inputs(&self, repository: &Repository, number: u64) -> Result<Issue, Error> {
        let read: InputsData = self.query(repository, number, INPUTS, None).await?;
        if read.labels.page_info.has_next_page {
            return Err(Error::Invalid(format!(
                "issue {number} of {repository} has more labels than one page holds"
            )));
        }
        let events = self
            .older_events(repository, number, read.events, OLDER_INPUT_EVENTS)
            .await?;
        Ok(Issue {
            open: read.state == "OPEN",
            created_at: Some(read.created_at),
            title: String::new(),
            body: String::new(),
            last_edited_at: None,
            author: read.author.map(Account::from),
            labels: read
                .labels
                .nodes
                .into_iter()
                .map(|label| label.name)
                .collect(),
            edits: Vec::new(),
            more_edits: false,
            events,
        })
    }

    /// The events of `newest`, the newest page, and of every page before
    /// it, read with `document`, the oldest first.
    async fn older_events(
        &self,
        repository: &Repository,
        number: u64,
        newest: EventsData,
        document: &str,
    ) -> Result<Vec<Event>, Error> {
        let mut cursor = newest.timeline_items.before()?;
        let mut events = joined(newest.timeline_items.nodes, Vec::new());
        while let Some(at) = cursor {
            let older: EventsData = self.query(repository, number, document, Some(&at)).await?;
            cursor = older.timeline_items.before()?;
            events = joined(older.timeline_items.nodes, events);
        }
        Ok(events)
    }

    /// The state, the title, the body and the labels of the issue `number`,
    /// in one query and none of the lists of GH-21 (ORCH-9).
    ///
    /// # Errors
    ///
    /// As [`App::read_issue`].
    pub async fn issue_fields(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<IssueFields, Error> {
        let read: FieldsData = self.query(repository, number, FIELDS, None).await?;
        if read.labels.page_info.has_next_page {
            return Err(Error::Invalid(format!(
                "issue {number} of {repository} has more labels than one page holds"
            )));
        }
        Ok(IssueFields {
            open: read.state == "OPEN",
            title: read.title,
            body: read.body,
            labels: read
                .labels
                .nodes
                .into_iter()
                .map(|label| label.name)
                .collect(),
        })
    }

    /// Reads the older pages of the comments into `read`, for as far as the
    /// walk of SEC-4 goes and for at most [`COMMENT_PAGES`], and into
    /// `authority` the permission of each author whose comment is not
    /// minimised (SEC-3).
    ///
    /// # Errors
    ///
    /// As [`App::token`].
    pub async fn read_comments(
        &self,
        read: &mut IssueRead,
        authority: &mut Authority,
    ) -> Result<(), Error> {
        for page in 1.. {
            let authors = read
                .comments
                .read
                .iter()
                .filter(|comment| !comment.minimised)
                .filter_map(|comment| comment.author.as_ref());
            self.read_authority(&read.repository, authors, authority)
                .await?;
            let admitted = read.comments.admitted(authority);
            let goes_on = walk_goes_on(&read.comments.texts(&read.issue, &admitted));
            let Some(cursor) = read
                .older_comments
                .as_deref()
                .filter(|_| goes_on && page < COMMENT_PAGES)
            else {
                break;
            };
            let older: CommentsData = self
                .query(&read.repository, read.number, OLDER_COMMENTS, Some(cursor))
                .await?;
            read.older_comments = older.comments.before()?;
            read.comments.oldest_read = read.older_comments.is_none();
            read.comments.read = joined(
                older.comments.nodes,
                std::mem::take(&mut read.comments.read),
            );
        }
        Ok(())
    }

    /// The issue `number` of `repository` as `document` selects it.
    async fn query<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        number: u64,
        document: &str,
        before: Option<&str>,
    ) -> Result<T, Error> {
        let mut variables = json!({
            "owner": repository.owner(),
            "name": repository.name(),
            "number": number,
        });
        if let Some(before) = before {
            variables["before"] = Value::from(before);
        }
        let auth = self.token(repository).await?.auth();
        let request = Request::query(document, variables, auth);
        let data: Data<T> = self.gateway().send(&request).await?.data()?;
        Ok(data.repository.issue)
    }
}
