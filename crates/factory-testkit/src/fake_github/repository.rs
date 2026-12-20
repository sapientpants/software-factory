//! What `fake-github` holds of a repository: its labels, the rules on its
//! branches, the roles of its accounts, and its issues with the trace that
//! each change leaves (P-8).

use std::collections::BTreeMap;
use std::time::SystemTime;

use serde_json::{Value, json};

use super::git::Git;
use super::graphql::{Item, Node};
use super::iso;

/// The newest edits that GitHub's list of an edit history holds, beside the
/// entry for the text as created (P-8).
const NEWEST_EDITS: usize = 99;

/// An account, with its login as GraphQL gives it: REST appends `[bot]` to
/// that of a bot (P-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    bot: bool,
    login: String,
    id: u64,
}

impl Actor {
    /// The User `login`.
    #[must_use]
    pub fn user(login: &str, id: u64) -> Self {
        Self {
            bot: false,
            login: login.to_owned(),
            id,
        }
    }

    /// The bot account of the App whose slug is `slug`.
    #[must_use]
    pub fn bot(slug: &str, id: u64) -> Self {
        Self {
            bot: true,
            login: slug.to_owned(),
            id,
        }
    }

    /// Its `id` in REST and `databaseId` in GraphQL.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    fn kind(&self) -> &'static str {
        if self.bot { "Bot" } else { "User" }
    }

    /// The login as REST gives it.
    pub(super) fn rest_login(&self) -> String {
        let suffix = if self.bot { "[bot]" } else { "" };
        format!("{}{suffix}", self.login)
    }

    pub(super) fn rest(&self) -> Value {
        json!({ "login": self.rest_login(), "id": self.id, "type": self.kind() })
    }

    fn node(actor: Option<&Self>) -> Node {
        actor.map_or(Node::Leaf(Value::Null), |actor| {
            Node::Object(
                actor.kind(),
                BTreeMap::from([
                    ("login", Node::Leaf(json!(actor.login))),
                    ("databaseId", Node::Leaf(json!(actor.id))),
                ]),
            )
        })
    }
}

/// A change of a label of an issue, as its event records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelChange {
    /// Whether the label was added, and not removed.
    pub added: bool,
    pub label: String,
    /// The login of the actor, as GraphQL gives it.
    pub actor: Option<String>,
}

/// A change of an issue. One that changes nothing leaves no trace (P-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change<'a> {
    /// The body becomes this text.
    Body(&'a str),
    /// The title becomes this text.
    Title(&'a str),
    /// The label is added.
    Label(&'a str),
    /// The label is removed.
    Unlabel(&'a str),
    /// A comment with this text is added.
    Comment(&'a str),
    /// A comment with this text is added, and minimised.
    MinimisedComment(&'a str),
    /// The oldest comment is deleted.
    DeleteOldestComment,
    /// The issue is closed.
    Close,
    /// The issue is closed with this `state_reason`, as the REST API closes
    /// one.
    CloseAs(&'a str),
    /// The issue is closed by a closer of this type, as a closing keyword
    /// closes one (P-15).
    CloseThrough(Closer),
    /// The issue is reopened.
    Reopen,
}

/// What closed an issue through a closing keyword (P-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closer {
    PullRequest,
    Commit,
}

impl Closer {
    /// Its type in GraphQL.
    fn kind(self) -> &'static str {
        match self {
            Self::PullRequest => "PullRequest",
            Self::Commit => "Commit",
        }
    }
}

/// The type of a `closed` event, and that of GraphQL's filter.
const CLOSED: (&str, &str) = ("ClosedEvent", "CLOSED_EVENT");

struct Edit {
    id: u64,
    at: SystemTime,
    editor: Option<Actor>,
}

struct Event {
    id: u64,
    at: SystemTime,
    actor: Option<Actor>,
    /// The type of the event, and that of GraphQL's filter.
    kind: (&'static str, &'static str),
    label: Option<String>,
    /// The closer of a `closed` event that names one.
    closer: Option<Closer>,
}

/// A comment on an issue.
pub(super) struct Comment {
    pub id: u64,
    pub at: SystemTime,
    /// When it was last edited, where it was.
    pub edited: Option<SystemTime>,
    pub author: Option<Actor>,
    pub body: String,
    minimised: bool,
}

/// An issue.
pub(super) struct Issue {
    open: bool,
    /// The `state_reason` of a close that named one.
    state_reason: Option<String>,
    created: SystemTime,
    /// When it last changed: its creation, or the latest change that
    /// changed something, as GitHub's `updated_at` moves.
    updated: SystemTime,
    author: Option<Actor>,
    title: String,
    body: String,
    labels: Vec<String>,
    /// The entry for the text as created and each edit, the oldest first.
    /// Empty until the first edit.
    edits: Vec<Edit>,
    events: Vec<Event>,
    comments: Vec<Comment>,
    /// The issues that block it, each as its repository and its number, in
    /// the order they were added (P-52).
    blocked_by: Vec<(String, u64)>,
}

impl Issue {
    pub(super) fn new(created: SystemTime, author: Option<Actor>, title: &str, body: &str) -> Self {
        Self {
            open: true,
            state_reason: None,
            created,
            updated: created,
            author,
            title: title.to_owned(),
            body: body.to_owned(),
            labels: Vec::new(),
            edits: Vec::new(),
            events: Vec::new(),
            comments: Vec::new(),
            blocked_by: Vec::new(),
        }
    }

    /// The issues that block it, in the order they were added.
    pub(super) fn blocked_by(&self) -> &[(String, u64)] {
        &self.blocked_by
    }

    /// Adds the issue `number` of `repository` to its blockers, where it is
    /// none of them. Its `updated_at` does not move (P-52).
    pub(super) fn add_blocker(&mut self, repository: &str, number: u64) {
        let blocker = (repository.to_owned(), number);
        if !self.blocked_by.contains(&blocker) {
            self.blocked_by.push(blocker);
        }
    }

    /// Its author, where GitHub names one.
    pub(super) fn author(&self) -> Option<&Actor> {
        self.author.as_ref()
    }

    /// Its body.
    pub(super) fn body(&self) -> &str {
        &self.body
    }

    /// Makes `change` as `actor` at `at`. `id` gives new ids, which rise.
    pub(super) fn change(
        &mut self,
        actor: Option<&Actor>,
        at: SystemTime,
        mut id: impl FnMut() -> u64,
        change: Change<'_>,
    ) {
        let carries = |label: &str| self.labels.iter().any(|name| name == label);
        let was_open = self.open;
        let mut closer = None;
        // Whether the change changes something, which moves `updated_at`.
        let mut changes = true;
        let event = match change {
            Change::Body(body) if body != self.body => {
                body.clone_into(&mut self.body);
                if self.edits.is_empty() {
                    self.edits.push(Edit {
                        id: id(),
                        at: self.created,
                        editor: self.author.clone(),
                    });
                }
                self.edits.push(Edit {
                    id: id(),
                    at,
                    editor: actor.cloned(),
                });
                None
            }
            Change::Title(title) if title != self.title => {
                title.clone_into(&mut self.title);
                Some((("RenamedTitleEvent", "RENAMED_TITLE_EVENT"), None))
            }
            Change::Label(label) if !carries(label) => {
                self.labels.push(label.to_owned());
                Some((("LabeledEvent", "LABELED_EVENT"), Some(label)))
            }
            Change::Unlabel(label) if carries(label) => {
                self.labels.retain(|name| name != label);
                Some((("UnlabeledEvent", "UNLABELED_EVENT"), Some(label)))
            }
            Change::Comment(body) | Change::MinimisedComment(body) => {
                self.comments.push(Comment {
                    id: id(),
                    at,
                    edited: None,
                    author: actor.cloned(),
                    body: body.to_owned(),
                    minimised: matches!(change, Change::MinimisedComment(_)),
                });
                None
            }
            Change::DeleteOldestComment => {
                changes = !self.comments.is_empty();
                self.comments.drain(..self.comments.len().min(1));
                None
            }
            Change::Close => {
                self.open = false;
                was_open.then_some((CLOSED, None))
            }
            Change::CloseAs(reason) => {
                self.open = false;
                self.state_reason = Some(reason.to_owned());
                was_open.then_some((CLOSED, None))
            }
            Change::CloseThrough(kind) => {
                self.open = false;
                closer = Some(kind);
                was_open.then_some((CLOSED, None))
            }
            Change::Reopen => {
                changes = !was_open;
                self.open = true;
                self.state_reason = None;
                changes.then_some((("ReopenedEvent", "REOPENED_EVENT"), None))
            }
            Change::Body(_) | Change::Title(_) | Change::Label(_) | Change::Unlabel(_) => {
                changes = false;
                None
            }
        };
        if changes {
            self.updated = self.updated.max(at);
        }
        if let Some((kind, label)) = event {
            self.events.push(Event {
                id: id(),
                at,
                actor: actor.cloned(),
                kind,
                label: label.map(str::to_owned),
                closer,
            });
        }
    }

    /// Adds a comment of `author` at `at` with the id `id`, as the REST API
    /// writes one.
    pub(super) fn add_comment(
        &mut self,
        id: u64,
        at: SystemTime,
        author: Actor,
        body: &str,
    ) -> &Comment {
        self.updated = self.updated.max(at);
        self.comments.push(Comment {
            id,
            at,
            edited: None,
            author: Some(author),
            body: body.to_owned(),
            minimised: false,
        });
        &self.comments[self.comments.len() - 1]
    }

    /// When it was opened.
    pub(super) fn created(&self) -> SystemTime {
        self.created
    }

    /// When it last changed.
    pub(super) fn updated(&self) -> SystemTime {
        self.updated
    }

    /// Whether it is open.
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// The `state_reason` of the close that named one.
    pub(super) fn state_reason(&self) -> Option<&str> {
        self.state_reason.as_deref()
    }

    /// The title.
    pub(super) fn title(&self) -> &str {
        &self.title
    }

    /// The labels that the issue carries, in the order they were added.
    pub(super) fn labels(&self) -> &[String] {
        &self.labels
    }

    /// Each change of a label, the oldest first.
    pub(super) fn label_changes(&self) -> Vec<LabelChange> {
        self.events
            .iter()
            .filter_map(|event| {
                let added = match event.kind.0 {
                    "LabeledEvent" => true,
                    "UnlabeledEvent" => false,
                    _ => return None,
                };
                let actor = event.actor.as_ref().map(|actor| actor.login.clone());
                Some(LabelChange {
                    added,
                    label: event.label.clone()?,
                    actor,
                })
            })
            .collect()
    }

    /// The comment whose id is `id`.
    pub(super) fn comment(&self, id: u64) -> Option<&Comment> {
        self.comments.iter().find(|comment| comment.id == id)
    }

    /// The comment whose id is `id`, to change.
    pub(super) fn comment_mut(&mut self, id: u64) -> Option<&mut Comment> {
        self.comments.iter_mut().find(|comment| comment.id == id)
    }

    /// The comments, the oldest first.
    pub(super) fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// The issue as a query reads it, with the events of the types
    /// `item_types`.
    pub(super) fn node(&self, item_types: &[&str]) -> Node {
        let last_edited = self.edits.last().map(|edit| iso(edit.at));
        let newest = self.edits.len().saturating_sub(NEWEST_EDITS).max(1);
        let edits = self
            .edits
            .iter()
            .enumerate()
            .filter(|(at, _)| *at == 0 || *at >= newest)
            .rev()
            .map(|(_, edit)| Item {
                id: edit.id,
                node: Node::Object(
                    "UserContentEdit",
                    BTreeMap::from([
                        ("editedAt", Node::Leaf(json!(iso(edit.at)))),
                        ("editor", Actor::node(edit.editor.as_ref())),
                    ]),
                ),
            });
        let events = self
            .events
            .iter()
            .filter(|event| item_types.contains(&event.kind.1))
            .map(|event| {
                let mut fields = BTreeMap::from([
                    ("createdAt", Node::Leaf(json!(iso(event.at)))),
                    ("actor", Actor::node(event.actor.as_ref())),
                ]);
                if let Some(label) = &event.label {
                    fields.insert("label", label_node(label));
                }
                if event.kind == CLOSED {
                    let closer = event.closer.map_or(Node::Leaf(Value::Null), |closer| {
                        Node::Object(closer.kind(), BTreeMap::new())
                    });
                    fields.insert("closer", closer);
                }
                Item {
                    id: event.id,
                    node: Node::Object(event.kind.0, fields),
                }
            });
        let comments = self.comments.iter().map(|comment| Item {
            id: comment.id,
            node: Node::Object(
                "IssueComment",
                BTreeMap::from([
                    ("createdAt", Node::Leaf(json!(iso(comment.at)))),
                    ("author", Actor::node(comment.author.as_ref())),
                    ("body", Node::Leaf(json!(comment.body))),
                    ("isMinimized", Node::Leaf(json!(comment.minimised))),
                ]),
            ),
        });
        let labels = self.labels.iter().zip(0..).map(|(label, id)| Item {
            id,
            node: label_node(label),
        });
        let state = if self.open { "OPEN" } else { "CLOSED" };
        Node::Object(
            "Issue",
            BTreeMap::from([
                ("state", Node::Leaf(json!(state))),
                ("createdAt", Node::Leaf(json!(iso(self.created)))),
                ("title", Node::Leaf(json!(self.title))),
                ("body", Node::Leaf(json!(self.body))),
                ("lastEditedAt", Node::Leaf(json!(last_edited))),
                ("author", Actor::node(self.author.as_ref())),
                ("labels", Node::List(labels.collect())),
                ("userContentEdits", Node::List(edits.collect())),
                ("timelineItems", Node::List(events.collect())),
                ("comments", Node::List(comments.collect())),
            ]),
        )
    }
}

fn label_node(label: &str) -> Node {
    Node::Object(
        "Label",
        BTreeMap::from([("name", Node::Leaf(json!(label)))]),
    )
}

/// A repository.
#[derive(Default)]
pub(super) struct Repository {
    pub labels: Vec<String>,
    /// The entries of the rules read, by the name of the branch.
    pub rules: BTreeMap<String, Vec<Value>>,
    /// Whether the plan of the repository has no rulesets, which makes
    /// GitHub refuse the rules read with a 403 (4.1).
    pub without_rulesets: bool,
    /// The `updated_at` of each ruleset that a test changed, by its id. One
    /// that no test changed was last updated at [`super::RULESET_UPDATED`].
    pub rulesets_updated: BTreeMap<u64, String>,
    /// The `current_user_can_bypass` of each ruleset that a test put the
    /// App on the bypass list of, by its id. One that no test did reads
    /// `never` (P-14).
    pub rulesets_bypass: BTreeMap<u64, String>,
    /// Whether its default branch has a native merge queue.
    pub merge_queue: bool,
    /// Whether it has no issue types. One that has them has the three that
    /// P-54 saw on the scratch repository.
    pub without_issue_types: bool,
    /// Whether it has an issue field, which P-54 saw on no repository.
    pub issue_fields: bool,
    /// Whether its issues are switched off.
    pub without_issues: bool,
    /// Whether it is private: a token of an installation that does not hold
    /// it may not read its issues, as P-52 saw. A public one's it may.
    pub private: bool,
    /// The role of an account, by its login in REST.
    pub roles: BTreeMap<String, String>,
    /// The issues, by their numbers.
    pub issues: BTreeMap<u64, Issue>,
    /// The Git objects and the branches.
    pub git: Git,
    /// The pull requests, by their numbers, which are those of their issues.
    pub pulls: BTreeMap<u64, super::pulls::Pull>,
    /// The check runs, the oldest first.
    pub checks: Vec<super::checks::StoredCheckRun>,
    /// The jobs of GitHub Actions, by the ids of their check runs.
    pub jobs: BTreeMap<u64, super::checks::StoredJob>,
    /// The numbers of the issues that an App pinned (P-56).
    pub pinned: std::collections::BTreeSet<u64>,
}

impl Repository {
    /// The answer of the permission endpoint for `actor`. A role that no
    /// test gave is that of a User without one, and for a bot none (P-8).
    /// The legacy permission of `maintain` and of `triage` is as GitHub
    /// documents it, and was not observed.
    pub(super) fn permission(&self, actor: &Actor) -> Value {
        let (permission, role) = match self.roles.get(&actor.rest_login()).map(String::as_str) {
            None if actor.bot => ("none", ""),
            None => ("read", "read"),
            Some("maintain") => ("write", "maintain"),
            Some("triage") => ("read", "triage"),
            Some(role) => (role, role),
        };
        json!({ "permission": permission, "role_name": role, "user": actor.rest() })
    }
}
