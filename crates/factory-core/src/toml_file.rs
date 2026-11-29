//! How a file of the factory is read from its bytes (CFG-2): as TOML, with its
//! `schema_version` checked before anything else and every error named by the
//! key it lies at. The operator configuration (16.4) and a policy (16.2) are
//! both read here, each into its own types and its own error.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema as schema};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer, IgnoredAny, SeqAccess, Visitor};
use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use toml::de::{DeTable, DeValue};

/// The one `schema_version` that this build knows, for each file (CFG-2).
pub const SCHEMA_VERSION: i64 = 1;

/// `schema_version`, which [`parse`] checks before it reads the rest of the
/// file, so that a file of a later version is refused for its version and not
/// for a key it holds (CFG-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SchemaVersion;

impl<'de> Deserialize<'de> for SchemaVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        IgnoredAny::deserialize(deserializer).map(|_| Self)
    }
}

impl JsonSchema for SchemaVersion {
    fn schema_name() -> Cow<'static, str> {
        "SchemaVersion".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schema!({ "type": "integer", "const": SCHEMA_VERSION })
    }
}

/// Starts the message of an error in the entry of a list that [`entries`]
/// read, with the entry's index after it. The TOML reader gives such an error
/// the span of the whole list, so the index is carried in the message and
/// [`key_error`] takes it out again. No message of the reader starts with a
/// control character.
const ENTRY: char = '\u{1}';

/// Reads a list of scalars, where an error in an entry is to name the entry:
/// `paths.generated[1]` and not `paths.generated`. A list of tables needs it
/// not, since the reader gives the error in a table that table's span.
pub(crate) fn entries<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Entries<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Entries<T> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            loop {
                let index = out.len();
                match seq.next_element::<T>() {
                    Ok(Some(entry)) => out.push(entry),
                    Ok(None) => return Ok(out),
                    Err(error) => {
                        // The reader's error ends its message with a line end.
                        let message = error.to_string();
                        return Err(de::Error::custom(format_args!(
                            "{ENTRY}{index}:{}",
                            message.trim_end()
                        )));
                    }
                }
            }
        }
    }

    deserializer.deserialize_seq(Entries(std::marker::PhantomData))
}

/// Where in the file an error lies, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The line.
    pub line: usize,
    /// The column, in characters.
    pub column: usize,
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, column {}", self.line, self.column)
    }
}

pub(crate) fn at_position(at: Option<Position>) -> String {
    at.map(|at| format!(" at {at}")).unwrap_or_default()
}

/// What is wrong with a file, before each file gives it its own error type.
pub(crate) enum Failure {
    NotUtf8 {
        offset: usize,
    },
    Syntax {
        message: String,
        at: Option<Position>,
    },
    Key {
        key: String,
        problem: String,
        at: Option<Position>,
    },
}

pub(crate) const MISSING: &str = "is missing, and the file may not leave it out";

/// Reads a file of version [`SCHEMA_VERSION`] from its bytes into `T`, whose
/// types reject unknown fields. `file` names the file in the error for a key
/// that version 1 does not have: "the operator configuration", "the policy".
pub(crate) fn parse<T: DeserializeOwned>(bytes: &[u8], file: &str) -> Result<T, Failure> {
    let source = std::str::from_utf8(bytes).map_err(|error| Failure::NotUtf8 {
        offset: error.valid_up_to(),
    })?;
    let root = DeTable::parse(source).map_err(|error| Failure::Syntax {
        message: error.message().to_owned(),
        at: error.span().map(|span| position(source, span.start)),
    })?;
    check_version(source, root.get_ref())?;
    T::deserialize(toml::de::Deserializer::from(root.clone()))
        .map_err(|error| key_error(source, root.get_ref(), &error, file))
}

fn check_version(source: &str, root: &DeTable<'_>) -> Result<(), Failure> {
    let key = |problem: String, at| Failure::Key {
        key: "schema_version".to_owned(),
        problem,
        at,
    };
    let Some(version) = root.get("schema_version") else {
        return Err(key(MISSING.to_owned(), None));
    };
    let span = version.span();
    let problem = match version.get_ref() {
        DeValue::Integer(integer) => {
            if i64::from_str_radix(integer.as_str(), integer.radix()) == Ok(SCHEMA_VERSION) {
                return Ok(());
            }
            format!(
                "is {}, a version that this build does not know; it knows {SCHEMA_VERSION}",
                source.get(span.clone()).unwrap_or_default()
            )
        }
        _ => format!("is not a whole number; this build knows version {SCHEMA_VERSION}"),
    };
    Err(key(problem, Some(position(source, span.start))))
}

/// Turns an error of the typed read into one that names its key, found by
/// the span of the error in the parsed file.
fn key_error(source: &str, root: &DeTable<'_>, error: &toml::de::Error, file: &str) -> Failure {
    let mut message = error.message();
    // A key missing from the top of the file comes with an empty span.
    let mut span = error.span().filter(|span| !span.is_empty());
    let mut path = Vec::new();
    if let Some(span) = &span {
        locate_in_table(root, span, &mut path);
    }
    if let Some((index, rest)) = message
        .strip_prefix(ENTRY)
        .and_then(|rest| rest.split_once(':'))
        .and_then(|(index, rest)| Some((index.parse::<usize>().ok()?, rest)))
    {
        message = rest;
        if let Some(DeValue::Array(array)) = value_at(root, &path) {
            span = array.get(index).map(|item| item.span()).or(span);
        }
        path.push(Segment::Index(index));
    }
    let problem = if let Some(field) = message
        .strip_prefix("missing field `")
        .and_then(|rest| rest.strip_suffix('`'))
    {
        path.push(Segment::Key(field.to_owned()));
        MISSING.to_owned()
    } else if message.starts_with("unknown field `") {
        format!("is no key of version {SCHEMA_VERSION} of {file}")
    } else {
        message.to_owned()
    };
    Failure::Key {
        key: dotted(&path),
        problem,
        at: span.map(|span| position(source, span.start)),
    }
}

/// One step of a key's path: a key of a table or the entry of an array.
enum Segment {
    Key(String),
    Index(usize),
}

/// Pushes onto `path` the deepest key under `table` whose key or value holds
/// `span`, and says whether it found one.
fn locate_in_table(table: &DeTable<'_>, span: &Range<usize>, path: &mut Vec<Segment>) -> bool {
    for (key, value) in table {
        path.push(Segment::Key(key.get_ref().to_string()));
        if locate_in_value(value.get_ref(), span, path)
            || holds(&key.span(), span)
            || holds(&value.span(), span)
        {
            return true;
        }
        path.pop();
    }
    false
}

fn locate_in_value(value: &DeValue<'_>, span: &Range<usize>, path: &mut Vec<Segment>) -> bool {
    match value {
        DeValue::Table(table) => locate_in_table(table, span, path),
        DeValue::Array(array) => {
            for (index, item) in array.iter().enumerate() {
                path.push(Segment::Index(index));
                if locate_in_value(item.get_ref(), span, path) || holds(&item.span(), span) {
                    return true;
                }
                path.pop();
            }
            false
        }
        _ => false,
    }
}

/// The value at `path` below `root`, where there is one.
fn value_at<'a>(root: &'a DeTable<'a>, path: &[Segment]) -> Option<&'a DeValue<'a>> {
    let (Segment::Key(first), rest) = path.split_first()? else {
        return None;
    };
    let mut value = root.get(first.as_str())?.get_ref();
    for segment in rest {
        // No list that `entries` reads lies inside the entry of an array, so
        // the path to one holds keys alone.
        value = match (segment, value) {
            (Segment::Key(key), DeValue::Table(table)) => table.get(key.as_str())?.get_ref(),
            _ => return None,
        };
    }
    Some(value)
}

fn holds(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Writes a path as TOML writes a dotted key, a key quoted where it is not
/// bare, with `[i]` for the entry of an array.
fn dotted(path: &[Segment]) -> String {
    let mut out = String::new();
    for segment in path {
        match segment {
            Segment::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                let bare = !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if bare {
                    out.push_str(key);
                } else {
                    out.push('"');
                    for c in key.chars() {
                        if matches!(c, '"' | '\\') {
                            out.push('\\');
                        }
                        out.push(c);
                    }
                    out.push('"');
                }
            }
            Segment::Index(index) => out.push_str(&format!("[{index}]")),
        }
    }
    out
}

/// The line and column, from 1, of the byte at `offset`.
fn position(source: &str, offset: usize) -> Position {
    let before = source.get(..offset).unwrap_or(source);
    Position {
        line: before.matches('\n').count() + 1,
        column: before
            .rsplit('\n')
            .next()
            .map_or(0, |line| line.chars().count())
            + 1,
    }
}
