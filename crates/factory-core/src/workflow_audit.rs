//! The workflow audit of SPEC VAL-6a, as a pure function: the workflow files
//! of a commit and the blobs that the operator acknowledged in, and the
//! findings out, each with its file and the condition that it fails. No
//! finding is a pass. It reads nothing from GitHub and pauses nothing: which
//! commit is audited, and what a finding does to dispatch, are the caller's
//! (VAL-6a, 16.3).
//!
//! A workflow is parsed as YAML 1.2 with `saphyr-parser` (19.2, D-69), into a
//! tree of its own that holds mappings, sequences, strings and null. What
//! that tree cannot hold as GitHub would read it fails closed: a tag, a merge
//! key, a key written twice, a key that is no string, a second document and
//! a file that aliases make too large.
//!
//! The audit sorts a workflow by its events into the classes of VAL-6a,
//! with the events that VAL-6a does not name sorted as it records: `create`
//! runs in the context of a factory ref, a `push` of tags alone in no class,
//! `workflow_call` cannot be resolved, and every other event is a base-context
//! event. A workflow in two classes is held to the conditions of both.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::num::NonZeroUsize;

use saphyr_parser::{Event, Parser, ScalarStyle};

/// The mode of a symbolic link, as Git writes it.
const LINK: &str = "120000";

/// The most nodes that the tree of a workflow may hold: each scalar, key
/// included, and each collection counts one, and an alias counts the nodes
/// of what it stands for. A workflow of the factory repository holds a few
/// hundred; a file over the bound fails closed.
pub const MAX_NODES: usize = 100_000;

/// The prefix of a work branch (5.6).
const FACTORY: &str = "factory/";

/// A file of the commit's `.github/workflows/`, as the caller read it from
/// the tree: its path from the root, its mode as Git writes it, its blob SHA
/// and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFile {
    pub path: String,
    pub mode: String,
    pub blob: String,
    pub content: Vec<u8>,
}

/// A condition of VAL-6a that a workflow fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Condition {
    /// The file is no YAML: its bytes are no UTF-8 or the parser refused
    /// them, with the parser's reason.
    NotYaml(String),
    /// Something that the audit cannot resolve, which fails closed.
    Unresolved(String),
    /// A workflow that runs in the context of a factory ref declares no
    /// top-level `permissions`.
    NoTopLevelPermissions,
    /// A write scope, at this place: `permissions` or
    /// `jobs.<job>.permissions`, with the scope.
    WriteScope(String),
    /// A reference to `secrets`, at this place of the file.
    Secrets(String),
    /// `secrets: inherit`, in this job.
    SecretsInherit(String),
    /// A job whose runner the audit does not take for a GitHub-hosted one,
    /// with what it names.
    Runner { job: String, runner: String },
    /// An action that is not pinned to a full commit SHA.
    UnpinnedAction { job: String, uses: String },
    /// A `pull_request_target` or `workflow_run` workflow that does not
    /// exclude factory branches, with the event.
    FactoryBranches(String),
    /// A base-context workflow whose blob the operator has not acknowledged.
    NotAcknowledged,
    /// A base-context workflow whose job checks out a pull request head,
    /// with how.
    PullRequestHead { job: String, how: String },
    /// A base-context workflow whose job interpolates event text into
    /// `run:`.
    EventText(String),
}

impl fmt::Display for Condition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotYaml(reason) => write!(formatter, "the file is no YAML: {reason}"),
            Self::Unresolved(what) => {
                write!(
                    formatter,
                    "the audit cannot resolve {what}, which fails closed (VAL-6a)"
                )
            }
            Self::NoTopLevelPermissions => formatter.write_str(
                "it runs in the context of a factory ref and declares no top-level \
                 `permissions` (VAL-6a)",
            ),
            Self::WriteScope(place) => write!(
                formatter,
                "it runs in the context of a factory ref with a write scope: {place} (VAL-6a)"
            ),
            Self::Secrets(place) => write!(
                formatter,
                "it runs in the context of a factory ref and references `secrets` at `{place}` \
                 (VAL-6a)"
            ),
            Self::SecretsInherit(job) => write!(
                formatter,
                "it runs in the context of a factory ref and job `{job}` uses \
                 `secrets: inherit` (VAL-6a)"
            ),
            Self::Runner { job, runner } => write!(
                formatter,
                "it runs in the context of a factory ref and job `{job}` runs on {runner}, \
                 which is no GitHub-hosted runner (VAL-6a)"
            ),
            Self::UnpinnedAction { job, uses } => write!(
                formatter,
                "it runs in the context of a factory ref and job `{job}` uses `{uses}`, which \
                 is not pinned to a full commit SHA (VAL-6a)"
            ),
            Self::FactoryBranches(event) => write!(
                formatter,
                "it runs on `{event}` and does not exclude factory branches (VAL-6a)"
            ),
            Self::NotAcknowledged => formatter.write_str(
                "it is a base-context workflow, and the operator configuration does not \
                 acknowledge its blob (VAL-6a)",
            ),
            Self::PullRequestHead { job, how } => write!(
                formatter,
                "it is a base-context workflow, and job `{job}` checks out a pull request \
                 head: {how} (VAL-6a)"
            ),
            Self::EventText(job) => write!(
                formatter,
                "it is a base-context workflow, and job `{job}` interpolates event text \
                 into `run:` (VAL-6a)"
            ),
        }
    }
}

/// A condition that one workflow file fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub condition: Condition,
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "`{}`: {}", self.path, self.condition)
    }
}

/// Whether GitHub takes the file at `path` for a workflow: a name that ends
/// in `.yml` or `.yaml`, directly in `.github/workflows` at the root, in that
/// letter case (P-5).
#[must_use]
pub fn is_workflow_path(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/')
            && [".yml", ".yaml"]
                .iter()
                .any(|end| name.len() > end.len() && name.ends_with(end))
    })
}

/// The workflow audit of VAL-6a over `files`, with the blob SHAs that the
/// operator acknowledged: every finding, in the order of the files. No
/// finding is a pass.
#[must_use]
pub fn audit(files: &[WorkflowFile], acknowledged: &BTreeSet<String>) -> Vec<Finding> {
    files
        .iter()
        .flat_map(|file| {
            audit_file(file, acknowledged)
                .into_iter()
                .map(|condition| Finding {
                    path: file.path.clone(),
                    condition,
                })
        })
        .collect()
}

fn audit_file(file: &WorkflowFile, acknowledged: &BTreeSet<String>) -> Vec<Condition> {
    if file.mode == LINK {
        // GitHub registered such a link and ran no job of it (P-5).
        return vec![Condition::Unresolved(
            "a symbolic link in the workflow directory".to_owned(),
        )];
    }
    let Ok(text) = std::str::from_utf8(&file.content) else {
        return vec![Condition::NotYaml("its bytes are no UTF-8".to_owned())];
    };
    let root = match parse(text) {
        Ok(root) => root,
        Err(condition) => return vec![condition],
    };
    match Workflow::read(&root) {
        Ok(workflow) => workflow.conditions(&file.blob, acknowledged),
        Err(what) => vec![Condition::Unresolved(what)],
    }
}

// ---------------------------------------------------------------------------
// The tree

/// A node of a parsed workflow. A plain scalar that YAML 1.2 reads as null
/// is [`Node::Null`]; every other scalar is a string as written.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Null,
    Scalar(String),
    Sequence(Vec<Node>),
    Mapping(Vec<(String, Node)>),
}

impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Self::Mapping(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, node)| node),
            _ => None,
        }
    }

    fn size(&self) -> usize {
        match self {
            Self::Null | Self::Scalar(_) => 1,
            Self::Sequence(items) => 1 + items.iter().map(Node::size).sum::<usize>(),
            Self::Mapping(entries) => {
                1 + entries
                    .iter()
                    .map(|(_, node)| 1 + node.size())
                    .sum::<usize>()
            }
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
        }
    }
}

enum Frame {
    Sequence {
        anchor: usize,
        items: Vec<Node>,
    },
    Mapping {
        anchor: usize,
        entries: Vec<(String, Node)>,
        key: Option<String>,
    },
}

/// The tree of `text`, or the condition that the file fails.
fn parse(text: &str) -> Result<Node, Condition> {
    let unresolved = |what: &str| Condition::Unresolved(what.to_owned());
    let mut stack: Vec<Frame> = Vec::new();
    let mut anchors: HashMap<NonZeroUsize, Node> = HashMap::new();
    let mut root: Option<Node> = None;
    let mut documents = 0_usize;
    let mut nodes = 0_usize;
    for event in Parser::new_from_str(text) {
        let (event, _) = event.map_err(|error| Condition::NotYaml(error.to_string()))?;
        let (anchor, node, weight) = match event {
            Event::DocumentStart(_) => {
                documents += 1;
                if documents > 1 {
                    return Err(unresolved("a file of more than one YAML document"));
                }
                continue;
            }
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => continue,
            Event::Scalar(_, _, _, Some(_))
            | Event::SequenceStart(_, Some(_))
            | Event::MappingStart(_, Some(_)) => return Err(unresolved("a YAML tag")),
            Event::Scalar(value, style, anchor, None) => {
                let null = style == ScalarStyle::Plain
                    && matches!(&*value, "" | "~" | "null" | "Null" | "NULL");
                let node = if null {
                    Node::Null
                } else {
                    Node::Scalar(value.into_owned())
                };
                (anchor, node, 1)
            }
            Event::Alias(id) => {
                let node = NonZeroUsize::new(id)
                    .and_then(|id| anchors.get(&id))
                    .ok_or_else(|| unresolved("an alias of no anchor"))?;
                (0, node.clone(), node.size())
            }
            Event::SequenceStart(anchor, None) => {
                stack.push(Frame::Sequence {
                    anchor,
                    items: Vec::new(),
                });
                continue;
            }
            Event::MappingStart(anchor, None) => {
                stack.push(Frame::Mapping {
                    anchor,
                    entries: Vec::new(),
                    key: None,
                });
                continue;
            }
            Event::SequenceEnd | Event::MappingEnd => match stack.pop() {
                Some(Frame::Sequence { anchor, items }) => (anchor, Node::Sequence(items), 1),
                Some(Frame::Mapping {
                    anchor, entries, ..
                }) => (anchor, Node::Mapping(entries), 1),
                None => return Err(unresolved("a collection that ends twice")),
            },
        };
        nodes += weight;
        if nodes > MAX_NODES {
            return Err(unresolved("a file of more nodes than the bound"));
        }
        // Anchor 0 is no anchor.
        if let Some(anchor) = NonZeroUsize::new(anchor) {
            anchors.insert(anchor, node.clone());
        }
        match stack.last_mut() {
            None => root = Some(node),
            Some(Frame::Sequence { items, .. }) => items.push(node),
            Some(Frame::Mapping { entries, key, .. }) => match key.take() {
                Some(name) => entries.push((name, node)),
                None => {
                    let Node::Scalar(name) = node else {
                        return Err(unresolved("a key that is no string"));
                    };
                    if name == "<<" {
                        return Err(unresolved("a YAML merge key"));
                    }
                    if entries.iter().any(|(other, _)| *other == name) {
                        return Err(Condition::Unresolved(format!(
                            "the key `{name}` written twice"
                        )));
                    }
                    *key = Some(name);
                }
            },
        }
    }
    root.ok_or_else(|| unresolved("a file with no content"))
}

// ---------------------------------------------------------------------------
// Expressions

/// A token of an expression, as far as the audit reads one.
#[derive(Debug, PartialEq, Eq)]
enum Token {
    /// An identifier, lowercased: names are not case-sensitive.
    Name(String),
    Dot,
    Open,
    Other,
}

fn tokens(expression: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = expression.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\'' {
            // A string literal, in which `''` is a quote.
            while let Some(inner) = chars.next() {
                if inner == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
            tokens.push(Token::Other);
        } else if character.is_ascii_alphabetic() || character == '_' {
            let mut name = character.to_ascii_lowercase().to_string();
            while let Some(&next) = chars.peek() {
                if next.is_ascii_alphanumeric() || next == '_' || next == '-' {
                    name.push(next.to_ascii_lowercase());
                    chars.next();
                } else {
                    break;
                }
            }
            tokens.push(Token::Name(name));
        } else if character == '.' {
            tokens.push(Token::Dot);
        } else if character == '[' {
            tokens.push(Token::Open);
        } else if !character.is_whitespace() {
            tokens.push(Token::Other);
        }
    }
    tokens
}

/// The bodies of the `${{ … }}` of `text`. One that is not closed runs to the
/// end of the text.
fn expressions(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once("${{") {
        match after.split_once("}}") {
            Some((body, next)) => {
                found.push(body);
                rest = next;
            }
            None => {
                found.push(after);
                break;
            }
        }
    }
    found
}

/// Whether `expression` names the context `context`: as a name that does not
/// follow a dot.
fn names_context(expression: &str, context: &str) -> bool {
    let tokens = tokens(expression);
    tokens.iter().enumerate().any(|(index, token)| {
        matches!(token, Token::Name(name) if name == context)
            && (index == 0 || tokens[index - 1] != Token::Dot)
    })
}

/// Whether `expression` reads event text: `github.event`, `github.head_ref`,
/// the `github` context in any form other than `github.<name>`, or the
/// `inputs` of a dispatch.
fn reads_event_text(expression: &str) -> bool {
    if names_context(expression, "inputs") {
        return true;
    }
    let tokens = tokens(expression);
    tokens.iter().enumerate().any(|(index, token)| {
        if !matches!(token, Token::Name(name) if name == "github")
            || (index > 0 && tokens[index - 1] == Token::Dot)
        {
            return false;
        }
        match (tokens.get(index + 1), tokens.get(index + 2)) {
            (Some(Token::Dot), Some(Token::Name(name))) => name == "event" || name == "head_ref",
            _ => true,
        }
    })
}

/// The expression of an `if:`, which GitHub reads as one with or without
/// `${{ }}`.
fn condition_expressions(text: &str) -> Vec<&str> {
    if text.contains("${{") {
        expressions(text)
    } else {
        vec![text]
    }
}

// ---------------------------------------------------------------------------
// Classes

/// The classes of VAL-6a that a workflow is in, and what it must exclude.
#[derive(Debug, Default)]
struct Classes {
    /// It runs in the context of a factory ref.
    factory: bool,
    /// It is a base-context workflow.
    base: bool,
    /// It runs on `pull_request_review` or `pull_request_review_comment`,
    /// whose default checkout is the pull request's merge ref.
    review: bool,
    /// The events of `pull_request_target` and `workflow_run` whose filters
    /// do not exclude factory branches: each job must then do so.
    guarded: Vec<String>,
}

/// Whether a pattern of a `branches` filter may match a work branch. The
/// literal part of the pattern, up to its first special character, is
/// compared with `factory/`; a pattern that starts with `!` adds no branch.
fn may_match_factory(pattern: &str) -> bool {
    if pattern.starts_with('!') {
        return false;
    }
    let special = pattern.find(['*', '?', '+', '[', ']', '\\']);
    let Some(at) = special else {
        return pattern.starts_with(FACTORY);
    };
    // `?` and `+` quantify the character before them.
    let mut prefix = &pattern[..at];
    if matches!(pattern[at..].chars().next(), Some('?' | '+')) {
        let mut chars = prefix.chars();
        chars.next_back();
        prefix = chars.as_str();
    }
    FACTORY.starts_with(prefix) || prefix.starts_with(FACTORY)
}

/// Whether a pattern of a `branches-ignore` filter leaves out every work
/// branch.
fn ignores_factory(pattern: &str) -> bool {
    matches!(pattern, "**" | "factory/**" | "factory/*")
}

/// The patterns of a filter: a sequence of strings, or one string.
fn patterns<'a>(node: &'a Node, key: &str) -> Result<Vec<&'a str>, String> {
    match node {
        Node::Scalar(value) => Ok(vec![value]),
        Node::Sequence(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .ok_or_else(|| format!("a pattern of `{key}` that is no string"))
            })
            .collect(),
        _ => Err(format!("a `{key}` filter that is no list")),
    }
}

/// Whether a `push` with the filters of `config` runs on a work branch. With
/// no filter it runs on every branch and tag; with tag filters alone on tags
/// alone.
fn push_reaches_factory(config: &Node) -> Result<bool, String> {
    match config {
        Node::Null => Ok(true),
        Node::Mapping(_) => {
            if let Some(branches) = config.get("branches") {
                return Ok(patterns(branches, "branches")?
                    .into_iter()
                    .any(may_match_factory));
            }
            if let Some(ignored) = config.get("branches-ignore") {
                return Ok(!patterns(ignored, "branches-ignore")?
                    .into_iter()
                    .any(ignores_factory));
            }
            Ok(config.get("tags").is_none() && config.get("tags-ignore").is_none())
        }
        _ => Err("a `push` whose filters are no mapping".to_owned()),
    }
}

/// Whether the filters of a `workflow_run` leave out every work branch.
fn workflow_run_excludes_factory(config: &Node) -> Result<bool, String> {
    match config {
        Node::Null => Ok(false),
        Node::Mapping(_) => {
            if let Some(branches) = config.get("branches") {
                return Ok(!patterns(branches, "branches")?
                    .into_iter()
                    .any(may_match_factory));
            }
            if let Some(ignored) = config.get("branches-ignore") {
                return Ok(patterns(ignored, "branches-ignore")?
                    .into_iter()
                    .any(ignores_factory));
            }
            Ok(false)
        }
        _ => Err("a `workflow_run` whose filters are no mapping".to_owned()),
    }
}

/// Whether a scalar anywhere under `node` holds an expression.
fn holds_expression(node: &Node) -> bool {
    match node {
        Node::Null => false,
        Node::Scalar(value) => value.contains("${{"),
        Node::Sequence(items) => items.iter().any(holds_expression),
        Node::Mapping(entries) => entries
            .iter()
            .any(|(key, value)| key.contains("${{") || holds_expression(value)),
    }
}

fn classify(on: &Node) -> Result<Classes, String> {
    if holds_expression(on) {
        return Err("an expression in `on:`".to_owned());
    }
    let events: Vec<(&str, &Node)> = match on {
        Node::Scalar(event) => vec![(event, &Node::Null)],
        Node::Sequence(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|event| (event, &Node::Null))
                    .ok_or_else(|| "an event of `on:` that is no string".to_owned())
            })
            .collect::<Result<_, _>>()?,
        Node::Mapping(entries) => entries
            .iter()
            .map(|(event, config)| (event.as_str(), config))
            .collect(),
        Node::Null => return Err("an `on:` with no event".to_owned()),
    };
    let mut classes = Classes::default();
    for (event, config) in events {
        match event {
            "pull_request" | "merge_group" | "create" => classes.factory = true,
            "push" => classes.factory |= push_reaches_factory(config)?,
            "pull_request_target" => classes.guarded.push(event.to_owned()),
            "workflow_run" => {
                if !workflow_run_excludes_factory(config)? {
                    classes.guarded.push(event.to_owned());
                }
            }
            "workflow_call" => return Err("a reusable workflow (`workflow_call`)".to_owned()),
            "pull_request_review" | "pull_request_review_comment" => {
                classes.base = true;
                classes.review = true;
            }
            _ => classes.base = true,
        }
    }
    Ok(classes)
}

/// The head refs of `event` that a guard may read: GitHub leaves the others
/// empty under it, and a guard on an empty ref holds for every branch.
fn head_refs(event: &str) -> &'static [&'static str] {
    match event {
        "pull_request_target" => &["github.head_ref", "github.event.pull_request.head.ref"],
        "workflow_run" => &["github.event.workflow_run.head_branch"],
        _ => &[],
    }
}

/// Whether the `if:` of a job leaves out every work branch of `event`: the
/// guard on one of its head refs alone, or the guard and a parenthesised
/// rest.
fn guards_factory(condition: &str, event: &str) -> bool {
    let trimmed = condition.trim();
    let expression = if trimmed.contains("${{") {
        match trimmed
            .strip_prefix("${{")
            .and_then(|rest| rest.strip_suffix("}}"))
        {
            Some(body) => body,
            None => return false,
        }
    } else {
        trimmed
    };
    let compact: String = expression
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    head_refs(event).iter().any(|reference| {
        let guard = format!("!startswith({reference},'factory/')");
        compact == guard
            || compact
                .strip_prefix(&guard)
                .and_then(|rest| rest.strip_prefix("&&"))
                .is_some_and(parenthesised)
    })
}

/// Whether `text` is one parenthesised group: its first `(` closes at its
/// last character. Parentheses within string literals are not counted.
fn parenthesised(text: &str) -> bool {
    if !text.starts_with('(') {
        return false;
    }
    let mut depth = 0_usize;
    let mut quoted = false;
    for (index, character) in text.char_indices() {
        match character {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1 == text.len();
                }
            }
            _ => {}
        }
    }
    false
}

// ---------------------------------------------------------------------------
// The workflow

struct Job<'a> {
    name: &'a str,
    node: &'a Node,
}

struct Workflow<'a> {
    root: &'a Node,
    classes: Classes,
    jobs: Vec<Job<'a>>,
}

impl<'a> Workflow<'a> {
    fn read(root: &'a Node) -> Result<Self, String> {
        if !matches!(root, Node::Mapping(_)) {
            return Err("a file that is no mapping".to_owned());
        }
        let on = root.get("on").ok_or("a workflow with no `on:`")?;
        let classes = classify(on)?;
        let Some(Node::Mapping(entries)) = root.get("jobs") else {
            return Err("a workflow whose `jobs:` is no mapping".to_owned());
        };
        let mut jobs = Vec::new();
        for (name, node) in entries {
            if !matches!(node, Node::Mapping(_)) {
                return Err(format!("the job `{name}`, which is no mapping"));
            }
            jobs.push(Job { name, node });
        }
        Ok(Self {
            root,
            classes,
            jobs,
        })
    }

    fn conditions(&self, blob: &str, acknowledged: &BTreeSet<String>) -> Vec<Condition> {
        let mut conditions = Vec::new();
        // What the audit cannot resolve, in every class.
        if let Some(permissions) = self.root.get("permissions")
            && holds_expression(permissions)
        {
            conditions.push(Condition::Unresolved(
                "an expression in `permissions:`".to_owned(),
            ));
        }
        for job in &self.jobs {
            if let Some(permissions) = job.node.get("permissions")
                && holds_expression(permissions)
            {
                conditions.push(Condition::Unresolved(format!(
                    "an expression in `jobs.{}.permissions`",
                    job.name
                )));
            }
            if let Some(uses) = job.node.get("uses") {
                let called = uses.as_str().unwrap_or("?");
                conditions.push(Condition::Unresolved(format!(
                    "the reusable workflow `{called}` that job `{}` calls",
                    job.name
                )));
            }
        }
        if !conditions.is_empty() {
            return conditions;
        }
        if self.classes.factory {
            self.factory_conditions(&mut conditions);
        }
        for event in &self.classes.guarded {
            let all_guarded = self.jobs.iter().all(|job| {
                job.node
                    .get("if")
                    .and_then(Node::as_str)
                    .is_some_and(|condition| guards_factory(condition, event))
            });
            if !all_guarded {
                conditions.push(Condition::FactoryBranches(event.clone()));
            }
        }
        if self.classes.base {
            if !acknowledged.contains(blob) {
                conditions.push(Condition::NotAcknowledged);
            }
            self.base_conditions(&mut conditions);
        }
        conditions
    }

    fn factory_conditions(&self, conditions: &mut Vec<Condition>) {
        match self.root.get("permissions") {
            None => conditions.push(Condition::NoTopLevelPermissions),
            Some(permissions) => write_scopes(permissions, "`permissions`", conditions),
        }
        secrets(self.root, "", None, conditions);
        for job in &self.jobs {
            if let Some(permissions) = job.node.get("permissions") {
                let place = format!("`jobs.{}.permissions`", job.name);
                write_scopes(permissions, &place, conditions);
            }
            if job.node.get("secrets").and_then(Node::as_str) == Some("inherit") {
                conditions.push(Condition::SecretsInherit(job.name.to_owned()));
            }
            match runners(job.node) {
                Ok(labels) => {
                    for label in labels {
                        if !github_hosted(&label) {
                            conditions.push(Condition::Runner {
                                job: job.name.to_owned(),
                                runner: label,
                            });
                        }
                    }
                }
                Err(what) => conditions.push(Condition::Unresolved(format!(
                    "the runner of job `{}`: {what}",
                    job.name
                ))),
            }
            for step in steps(job.node) {
                if let Some(uses) = step.get("uses") {
                    let uses = uses.as_str().unwrap_or("");
                    if !pinned(uses) {
                        conditions.push(Condition::UnpinnedAction {
                            job: job.name.to_owned(),
                            uses: uses.to_owned(),
                        });
                    }
                }
            }
        }
    }

    fn base_conditions(&self, conditions: &mut Vec<Condition>) {
        for job in &self.jobs {
            let mut head = None;
            let mut event_text = false;
            for step in steps(job.node) {
                if let Some(uses) = step.get("uses").and_then(Node::as_str)
                    && uses.to_ascii_lowercase().starts_with("actions/checkout@")
                {
                    let with = step.get("with");
                    let input = ["ref", "repository"]
                        .into_iter()
                        .find(|input| with.and_then(|with| with.get(input)).is_some());
                    if let Some(input) = input {
                        head.get_or_insert_with(|| format!("`actions/checkout` with `{input}`"));
                    } else if self.classes.review {
                        // GitHub's documentation gives these events the
                        // pull request's merge ref as `GITHUB_REF`, which a
                        // checkout without `ref` takes.
                        head.get_or_insert_with(|| {
                            "`actions/checkout` on a review event, which checks out the merge \
                             ref"
                            .to_owned()
                        });
                    }
                }
                if let Some(run) = step.get("run").and_then(Node::as_str) {
                    if expressions(run).into_iter().any(reads_event_text) {
                        event_text = true;
                    }
                    if let Some(found) = ["pull/", "gh pr checkout"]
                        .into_iter()
                        .find(|needle| run.contains(needle))
                    {
                        head.get_or_insert_with(|| format!("a `run:` that holds `{found}`"));
                    }
                }
            }
            if let Some(how) = head {
                conditions.push(Condition::PullRequestHead {
                    job: job.name.to_owned(),
                    how,
                });
            }
            if event_text {
                conditions.push(Condition::EventText(job.name.to_owned()));
            }
        }
    }
}

/// The steps of a job that are mappings.
fn steps(job: &Node) -> impl Iterator<Item = &Node> {
    let items: &[Node] = match job.get("steps") {
        Some(Node::Sequence(items)) => items,
        _ => &[],
    };
    items.iter().filter(|step| matches!(step, Node::Mapping(_)))
}

/// The write scopes of a `permissions` value, at `place`. A value that the
/// audit does not know fails closed.
fn write_scopes(permissions: &Node, place: &str, conditions: &mut Vec<Condition>) {
    match permissions {
        Node::Scalar(value) if value == "read-all" => {}
        Node::Scalar(value) if value == "write-all" => {
            conditions.push(Condition::WriteScope(format!("{place} is `write-all`")));
        }
        Node::Mapping(entries) => {
            for (scope, level) in entries {
                match level.as_str() {
                    Some("read" | "none") => {}
                    Some("write") => conditions.push(Condition::WriteScope(format!(
                        "{place} gives `{scope}: write`"
                    ))),
                    _ => conditions.push(Condition::Unresolved(format!(
                        "the level of `{scope}` in {place}"
                    ))),
                }
            }
        }
        _ => conditions.push(Condition::Unresolved(format!("the value of {place}"))),
    }
}

/// Every place under `node` that references `secrets`: in a `${{ }}` of any
/// value, and in the whole of an `if:`.
fn secrets(node: &Node, place: &str, key: Option<&str>, conditions: &mut Vec<Condition>) {
    match node {
        Node::Null => {}
        Node::Scalar(value) => {
            let bodies = if key == Some("if") {
                condition_expressions(value)
            } else {
                expressions(value)
            };
            if bodies
                .into_iter()
                .any(|body| names_context(body, "secrets"))
            {
                conditions.push(Condition::Secrets(place.to_owned()));
            }
        }
        Node::Sequence(items) => {
            for (index, item) in items.iter().enumerate() {
                secrets(item, &format!("{place}[{index}]"), None, conditions);
            }
        }
        Node::Mapping(entries) => {
            for (name, value) in entries {
                let inner = if place.is_empty() {
                    name.clone()
                } else {
                    format!("{place}.{name}")
                };
                secrets(value, &inner, Some(name), conditions);
            }
        }
    }
}

/// The labels that the `runs-on` of a job names, with an expression of the
/// form `${{ matrix.<name> }}` resolved to the values of its matrix. A
/// runner that several labels or a group name is returned as one label that
/// no GitHub-hosted runner has.
fn runners(job: &Node) -> Result<Vec<String>, String> {
    match job.get("runs-on") {
        None => Err("no `runs-on`".to_owned()),
        Some(Node::Scalar(label)) => resolve_label(job, label),
        Some(Node::Sequence(items)) => match items.as_slice() {
            [Node::Scalar(label)] => resolve_label(job, label),
            _ => Ok(vec!["a set of labels".to_owned()]),
        },
        Some(Node::Mapping(_)) => Ok(vec!["a runner group".to_owned()]),
        Some(Node::Null) => Err("an empty `runs-on`".to_owned()),
    }
}

fn resolve_label(job: &Node, label: &str) -> Result<Vec<String>, String> {
    if !label.contains("${{") {
        return Ok(vec![label.to_owned()]);
    }
    let name = matrix_reference(label).ok_or_else(|| format!("the expression `{label}`"))?;
    let Some(matrix) = job
        .get("strategy")
        .and_then(|strategy| strategy.get("matrix"))
    else {
        return Err(format!("`matrix.{name}` with no matrix"));
    };
    let Node::Mapping(entries) = matrix else {
        return Err("a matrix that is no mapping of values".to_owned());
    };
    if holds_expression(matrix) {
        return Err("a matrix that an expression computes".to_owned());
    }
    let scalar = |node: &Node| {
        node.as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("a value of `matrix.{name}` that is no string"))
    };
    let mut labels = Vec::new();
    for (key, value) in entries {
        if key.eq_ignore_ascii_case(&name) {
            match value {
                Node::Sequence(items) => {
                    for item in items {
                        labels.push(scalar(item)?);
                    }
                }
                other => labels.push(scalar(other)?),
            }
        } else if key == "include" {
            let Node::Sequence(items) = value else {
                return Err("an `include` that is no list".to_owned());
            };
            for item in items {
                let found = match item {
                    Node::Mapping(fields) => fields
                        .iter()
                        .find(|(field, _)| field.eq_ignore_ascii_case(&name)),
                    _ => return Err("an entry of `include` that is no mapping".to_owned()),
                };
                if let Some((_, value)) = found {
                    labels.push(scalar(value)?);
                }
            }
        }
    }
    if labels.is_empty() {
        return Err(format!("`matrix.{name}`, which the matrix gives no value"));
    }
    Ok(labels)
}

/// The `<name>` of a text that is `${{ matrix.<name> }}` and nothing else.
fn matrix_reference(text: &str) -> Option<String> {
    let body = text.trim().strip_prefix("${{")?.strip_suffix("}}")?.trim();
    let tokens = tokens(body);
    match tokens.as_slice() {
        [Token::Name(matrix), Token::Dot, Token::Name(name)] if matrix == "matrix" => {
            Some(name.clone())
        }
        _ => None,
    }
}

/// Whether `label` names a GitHub-hosted runner: `ubuntu-`, `windows-` or
/// `macos-`, then `latest` or a version of digits and dots, then at most one
/// of `-arm`, `-intel`, `-large` and `-xlarge`, in any letter case. The
/// label alone is read: a self-hosted runner given such a label is not told
/// apart (D-69).
fn github_hosted(label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    ["ubuntu-", "windows-", "macos-"].iter().any(|image| {
        label.strip_prefix(image).is_some_and(|rest| {
            let version = ["-arm", "-intel", "-large", "-xlarge"]
                .iter()
                .find_map(|suffix| rest.strip_suffix(suffix))
                .unwrap_or(rest);
            version == "latest"
                || (!version.is_empty()
                    && version.split('.').all(|part| {
                        !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
                    }))
        })
    })
}

/// Whether a step's `uses` pins its action: a local action of the
/// repository, an action at a full commit SHA, or a Docker image by its
/// digest.
fn pinned(uses: &str) -> bool {
    let hex = |text: &str, length: usize| {
        text.len() == length
            && text
                .chars()
                .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character))
    };
    if uses.starts_with("./") {
        return true;
    }
    if let Some(image) = uses.strip_prefix("docker://") {
        return image
            .rsplit_once("@sha256:")
            .is_some_and(|(_, digest)| hex(digest, 64));
    }
    uses.rsplit_once('@').is_some_and(|(action, reference)| {
        !action.is_empty() && !action.contains("${{") && hex(reference, 40)
    })
}
