//! The permissions of the GitHub App against the table of 5.7 (GH-11,
//! GH-11b), as `sf doctor` compares them (CLI-1).
//!
//! GitHub names a permission by a key and a level, `"pull_requests":
//! "write"`, in `GET /app`, in an installation and in an installation token
//! (`docs/research/17-scratch-app.md`, probe P-5). A permission of the table
//! is missing where the App does not hold it or holds a lower level. A
//! permission is beyond the table where the table does not name it, as
//! Workflows and Administration, which GH-11 forbids, or where the App holds
//! a higher level than the table.

use std::collections::BTreeMap;
use std::fmt;

/// The level of a permission, in GitHub's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// `read`.
    Read,
    /// `write`.
    Write,
    /// `admin`.
    Admin,
}

impl Level {
    /// The level that GitHub names `name`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    /// GitHub's name of the level.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Admin => "admin",
        }
    }
}

/// The table of 5.7: GitHub's key of each permission, and its level.
pub const TABLE: [(&str, Level); 7] = [
    ("metadata", Level::Read),
    ("contents", Level::Write),
    ("issues", Level::Write),
    ("pull_requests", Level::Write),
    ("checks", Level::Write),
    ("actions", Level::Read),
    ("statuses", Level::Read),
];

/// The permissions that GitHub reports, by key.
pub type Permissions = BTreeMap<String, String>;

/// A permission of the table that is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// GitHub's key.
    pub key: &'static str,
    /// The level of the table.
    pub wanted: Level,
    /// What the App holds, where it holds a lower level.
    pub held: Option<String>,
}

/// A permission beyond the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beyond {
    /// GitHub's key.
    pub key: String,
    /// What the App holds.
    pub held: String,
    /// The level of the table, where the table names the key.
    pub allowed: Option<Level>,
}

/// The permissions held against the table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comparison {
    /// The permissions of the table that are missing, in its order.
    pub missing: Vec<Missing>,
    /// The permissions beyond it, by key.
    pub beyond: Vec<Beyond>,
}

impl Comparison {
    /// Whether the permissions held are those of the table and no other.
    #[must_use]
    pub fn is_exact(&self) -> bool {
        self.missing.is_empty() && self.beyond.is_empty()
    }
}

impl fmt::Display for Comparison {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_exact() {
            return formatter.write_str("the permissions of 5.7 and no other");
        }
        let mut parts = Vec::new();
        for missing in &self.missing {
            parts.push(match &missing.held {
                None => format!("`{}: {}` is missing", missing.key, missing.wanted.as_str()),
                Some(held) => format!(
                    "`{}` is `{held}`, and 5.7 asks for `{}`",
                    missing.key,
                    missing.wanted.as_str()
                ),
            });
        }
        for beyond in &self.beyond {
            parts.push(match beyond.allowed {
                None => format!(
                    "`{}: {}` is beyond 5.7{}",
                    beyond.key,
                    beyond.held,
                    if matches!(beyond.key.as_str(), "workflows" | "administration") {
                        ", and GH-11 forbids it"
                    } else {
                        ""
                    }
                ),
                Some(allowed) => format!(
                    "`{}` is `{}`, beyond the `{}` of 5.7",
                    beyond.key,
                    beyond.held,
                    allowed.as_str()
                ),
            });
        }
        formatter.write_str(&parts.join("; "))
    }
}

/// `held` against the table of 5.7.
#[must_use]
pub fn compare(held: &Permissions) -> Comparison {
    let mut comparison = Comparison::default();
    for (key, wanted) in TABLE {
        match held.get(key) {
            None => comparison.missing.push(Missing {
                key,
                wanted,
                held: None,
            }),
            Some(level) => match Level::parse(level) {
                Some(level) if level < wanted => comparison.missing.push(Missing {
                    key,
                    wanted,
                    held: Some(level.as_str().to_owned()),
                }),
                Some(level) if level == wanted => {}
                _ => comparison.beyond.push(Beyond {
                    key: key.to_owned(),
                    held: level.clone(),
                    allowed: Some(wanted),
                }),
            },
        }
    }
    for (key, level) in held {
        if !TABLE.iter().any(|(name, _)| name == key) {
            comparison.beyond.push(Beyond {
                key: key.clone(),
                held: level.clone(),
                allowed: None,
            });
        }
    }
    comparison
}
