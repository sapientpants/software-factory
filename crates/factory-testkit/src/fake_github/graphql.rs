//! The part of GraphQL that `fake-github` reads: one query or one mutation
//! with its variables, fields with arguments, inline fragments and named
//! ones. It has
//! no alias and no directive, and refuses a document that holds one.
//!
//! An answer holds the fields that the query selects and no other, so that a
//! field which the adapter reads and does not ask for is missing, and a
//! field that the fake does not know is an error. A list is paged by the
//! arguments that the query gives it, as P-8 saw GitHub page it.

use std::collections::{BTreeMap, VecDeque};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

/// The largest page of an edit history (P-8).
const EDITS_LIMIT: usize = 100;

/// An error of a query: its type, its message and the data beside it.
pub(super) struct Failed {
    pub kind: &'static str,
    pub message: String,
    pub data: Value,
}

impl Failed {
    fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            data: Value::Null,
        }
    }

    fn syntax(found: Option<&String>) -> Self {
        let message = found.map_or_else(
            || "Unexpected end of document".to_owned(),
            |token| format!("Unexpected {token:?}"),
        );
        Self::new("SYNTAX", message)
    }
}

/// What a query is answered from.
pub(super) enum Node {
    /// A value without fields.
    Leaf(Value),
    /// An object of a type, with its fields.
    Object(&'static str, BTreeMap<&'static str, Node>),
    /// A list that is paged.
    List(Vec<Item>),
}

/// An item of a list.
pub(super) struct Item {
    /// Where it stands: the cursor names it, and not its position (P-8).
    pub id: u64,
    pub node: Node,
}

enum Selection {
    Field {
        name: String,
        arguments: BTreeMap<String, Value>,
        selections: Vec<Selection>,
    },
    On {
        kind: String,
        selections: Vec<Selection>,
    },
    Spread(String),
}

/// A query that was read, with its variables put in.
pub(super) struct Query {
    /// Whether the document is a mutation.
    pub mutation: bool,
    selections: Vec<Selection>,
    fragments: BTreeMap<String, Selection>,
}

impl Query {
    /// The query that `document` holds, with `variables`.
    pub(super) fn read(document: &str, variables: &Value) -> Result<Self, Failed> {
        let mut reader = Reader {
            tokens: tokens(document).into(),
            variables,
        };
        let mut query = Self {
            mutation: false,
            selections: Vec::new(),
            fragments: BTreeMap::new(),
        };
        while let Some(token) = reader.next() {
            match token.as_str() {
                "query" | "mutation" => {
                    query.mutation = token == "mutation";
                    // The declarations of the variables are passed over.
                    while reader.peek() != Some("{") {
                        reader.next().ok_or_else(|| Failed::syntax(None))?;
                    }
                    query.selections = reader.selections()?;
                }
                "fragment" => {
                    let name = reader.name()?;
                    let fragment = reader.on()?;
                    query.fragments.insert(name, fragment);
                }
                _ => return Err(Failed::syntax(Some(&token))),
            }
        }
        Ok(query)
    }

    /// The arguments of the fields at `path`, from the top of the query.
    pub(super) fn arguments(&self, path: &[&str]) -> Option<&BTreeMap<String, Value>> {
        let mut selections = &self.selections;
        let mut found = None;
        for step in path {
            let field = selections.iter().find_map(|selection| match selection {
                Selection::Field {
                    name,
                    arguments,
                    selections,
                } if name == step => Some((arguments, selections)),
                _ => None,
            })?;
            found = Some(field.0);
            selections = field.1;
        }
        found
    }

    /// What the query selects of `root`.
    pub(super) fn answer(&self, root: &Node) -> Result<Value, Failed> {
        self.select(root, &self.selections)
    }

    fn select(&self, node: &Node, selections: &[Selection]) -> Result<Value, Failed> {
        match node {
            Node::Leaf(value) => Ok(value.clone()),
            Node::List(_) => Err(Failed::new("NOT_BUILT", "a list outside a field")),
            Node::Object(kind, fields) => {
                let mut answer = Map::new();
                self.fill(kind, fields, selections, &mut answer)?;
                Ok(Value::Object(answer))
            }
        }
    }

    fn fill(
        &self,
        kind: &str,
        fields: &BTreeMap<&'static str, Node>,
        selections: &[Selection],
        answer: &mut Map<String, Value>,
    ) -> Result<(), Failed> {
        for selection in selections {
            match selection {
                Selection::Field {
                    name,
                    arguments,
                    selections,
                } => {
                    let value = match fields.get(name.as_str()) {
                        _ if name == "__typename" => json!(kind),
                        Some(Node::List(items)) => self.page(name, items, arguments, selections)?,
                        Some(node) => self.select(node, selections)?,
                        None => {
                            return Err(Failed::new(
                                "undefinedField",
                                format!("Field '{name}' doesn't exist on type '{kind}'"),
                            ));
                        }
                    };
                    answer.insert(name.clone(), value);
                }
                Selection::On {
                    kind: on,
                    selections,
                } => {
                    // `Actor` is the interface of every account.
                    if on == kind || on == "Actor" {
                        self.fill(kind, fields, selections, answer)?;
                    }
                }
                Selection::Spread(name) => {
                    let fragment = self.fragments.get(name).ok_or_else(|| {
                        Failed::new("undefinedFragment", format!("Fragment {name} is not there"))
                    })?;
                    self.fill(kind, fields, std::slice::from_ref(fragment), answer)?;
                }
            }
        }
        Ok(())
    }

    /// A page of the list `name`, by its `arguments` (P-8).
    fn page(
        &self,
        name: &str,
        items: &[Item],
        arguments: &BTreeMap<String, Value>,
        selections: &[Selection],
    ) -> Result<Value, Failed> {
        let mut items: Vec<&Item> = items.iter().collect();
        let total = items.len();
        let (mut first, mut last) = (None, None);
        for (argument, value) in arguments {
            match (argument.as_str(), value) {
                ("first", value) => first = size(value),
                ("last", value) => last = size(value),
                ("before", Value::String(cursor)) if name != "userContentEdits" => {
                    let before = read_cursor(cursor).ok_or_else(|| {
                        Failed::new(
                            "INVALID_CURSOR_ARGUMENTS",
                            format!("`{cursor}` does not appear to be a valid cursor."),
                        )
                    })?;
                    items.retain(|item| item.id < before);
                }
                // A cursor of null asks from the start of the direction asked.
                ("after" | "before", Value::Null) => {}
                ("after", Value::String(cursor)) if name != "userContentEdits" => {
                    let after = read_cursor(cursor).ok_or_else(|| {
                        Failed::new(
                            "INVALID_CURSOR_ARGUMENTS",
                            format!("`{cursor}` does not appear to be a valid cursor."),
                        )
                    })?;
                    items.retain(|item| item.id > after);
                }
                // The items of the timeline were taken by their types.
                ("itemTypes", _) if name == "timelineItems" => {}
                _ => {
                    return Err(Failed::new(
                        "NOT_BUILT",
                        format!("the argument {argument} of {name}"),
                    ));
                }
            }
        }
        let (asked, size) = match (first, last) {
            (Some(size), None) => ("first", size),
            (None, Some(size)) => ("last", size),
            _ => {
                return Err(Failed::new(
                    "MISSING_PAGINATION_BOUNDARIES",
                    format!(
                        "You must provide a `first` or `last` value to properly paginate the `{name}` connection."
                    ),
                ));
            }
        };
        if name == "userContentEdits" && size > EDITS_LIMIT {
            return Err(Failed::new(
                "EXCESSIVE_PAGINATION",
                format!(
                    "Requesting {size} records on the `{name}` connection exceeds the `{asked}` limit of {EDITS_LIMIT} records."
                ),
            ));
        }
        let more = items.len() > size;
        if asked == "first" {
            items.truncate(size);
        } else {
            items.drain(..items.len().saturating_sub(size));
        }
        // It says only what lies in the direction that was asked.
        let info = [
            ("hasNextPage", json!(more && asked == "first")),
            ("hasPreviousPage", json!(more && asked == "last")),
            (
                "startCursor",
                json!(items.first().map(|item| cursor(item.id))),
            ),
            ("endCursor", json!(items.last().map(|item| cursor(item.id)))),
        ];
        let mut page = Map::new();
        for selection in selections {
            let Selection::Field {
                name, selections, ..
            } = selection
            else {
                return Err(Failed::new("NOT_BUILT", "a fragment on a connection"));
            };
            let value = match name.as_str() {
                "totalCount" => json!(total),
                "pageInfo" => {
                    let info = info
                        .iter()
                        .map(|(name, value)| (*name, Node::Leaf(value.clone())))
                        .collect();
                    self.select(&Node::Object("PageInfo", info), selections)?
                }
                "nodes" => items
                    .iter()
                    .map(|item| self.select(&item.node, selections))
                    .collect::<Result<Vec<_>, _>>()?
                    .into(),
                _ => {
                    return Err(Failed::new(
                        "undefinedField",
                        format!("Field '{name}' doesn't exist on a connection"),
                    ));
                }
            };
            page.insert(name.clone(), value);
        }
        Ok(page.into())
    }
}

fn size(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|size| usize::try_from(size).ok())
}

/// The cursor of the item `id`, opaque as GitHub's is.
fn cursor(id: u64) -> String {
    STANDARD.encode(format!("cursor:v2:{id}"))
}

fn read_cursor(cursor: &str) -> Option<u64> {
    let text = String::from_utf8(STANDARD.decode(cursor).ok()?).ok()?;
    text.strip_prefix("cursor:v2:")?.parse().ok()
}

/// The tokens of a document: names and numbers, with the `$` of a variable,
/// `...`, and each other character by itself. A comma is white space.
fn tokens(document: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut word = false;
    for part in document.replace("...", " \u{2026} ").chars() {
        let in_word = part.is_ascii_alphanumeric() || part == '_';
        match tokens.last_mut() {
            Some(last) if in_word && word => last.push(part),
            _ if part.is_whitespace() || part == ',' => {}
            _ => tokens.push(part.to_string()),
        }
        word = in_word || part == '$';
    }
    tokens
}

/// `token`, where it is a name.
fn a_name(token: Option<String>) -> Result<String, Failed> {
    match token {
        Some(name)
            if name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_') =>
        {
            Ok(name)
        }
        token => Err(Failed::syntax(token.as_ref())),
    }
}

struct Reader<'a> {
    /// The tokens that are left.
    tokens: VecDeque<String>,
    variables: &'a Value,
}

impl Reader<'_> {
    fn peek(&self) -> Option<&str> {
        self.tokens.front().map(String::as_str)
    }

    fn next(&mut self) -> Option<String> {
        self.tokens.pop_front()
    }

    /// Whether `token` is next, which is then passed.
    fn takes(&mut self, token: &str) -> bool {
        self.tokens.pop_front_if(|next| next == token).is_some()
    }

    fn expect(&mut self, token: &str) -> Result<(), Failed> {
        if self.takes(token) {
            return Ok(());
        }
        Err(Failed::syntax(self.next().as_ref()))
    }

    fn name(&mut self) -> Result<String, Failed> {
        let token = self.next();
        a_name(token)
    }

    /// `on`, a type and its selections.
    fn on(&mut self) -> Result<Selection, Failed> {
        self.expect("on")?;
        Ok(Selection::On {
            kind: self.name()?,
            selections: self.selections()?,
        })
    }

    fn selections(&mut self) -> Result<Vec<Selection>, Failed> {
        self.expect("{")?;
        let mut selections = Vec::new();
        // Each turn takes a token, so that the loop ends.
        loop {
            let token = self.next().ok_or_else(|| Failed::syntax(None))?;
            if token == "}" {
                return Ok(selections);
            }
            selections.push(self.selection(token)?);
        }
    }

    /// The selection that begins with `token`.
    fn selection(&mut self, token: String) -> Result<Selection, Failed> {
        if token == "\u{2026}" {
            return if self.peek() == Some("on") {
                self.on()
            } else {
                self.name().map(Selection::Spread)
            };
        }
        let name = a_name(Some(token))?;
        let mut arguments = BTreeMap::new();
        if self.takes("(") {
            while !self.takes(")") {
                let argument = self.name()?;
                self.expect(":")?;
                arguments.insert(argument, self.value()?);
            }
        }
        let selections = if self.peek() == Some("{") {
            self.selections()?
        } else {
            Vec::new()
        };
        Ok(Selection::Field {
            name,
            arguments,
            selections,
        })
    }

    /// A variable, a list, a number, or the name of an enum's value.
    fn value(&mut self) -> Result<Value, Failed> {
        if self.takes("[") {
            let mut values = Vec::new();
            while !self.takes("]") {
                values.push(self.value()?);
            }
            return Ok(values.into());
        }
        if let Some(variable) = self.peek().and_then(|token| token.strip_prefix('$')) {
            let value = self.variables.get(variable).cloned();
            self.next();
            return Ok(value.unwrap_or_default());
        }
        if let Some(number) = self.peek().and_then(|token| token.parse::<u64>().ok()) {
            self.next();
            return Ok(number.into());
        }
        self.name().map(Value::String)
    }
}
