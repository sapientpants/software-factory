//! The marker block of the status comment, version `v1` (SPEC 5.4).
//!
//! The marker is the hidden first part of the status comment: an HTML
//! comment that opens with `<!-- factory:state v1`, holds one JSON object
//! with the fields of 5.4, and closes with `-->`. Its field list is normative
//! for `v1`, and a reader keeps every field that it does not know (GH-6), so
//! that a newer writer's field survives an older reader that writes the
//! marker again.
//!
//! The block is the host's own text, written only by [`Marker::block`]. The
//! JSON in it is written on one line with every `<`, `>` and `&` as a
//! `\u` escape, which JSON allows inside a string and which leaves no
//! character that ends the HTML comment early (`-->` or `--!>`).
//!
//! A body is read as a status comment only where it starts with the block
//! (GH-5): [`Marker::read`] finds the marker at the start of a body and
//! nowhere else. Who wrote the body is the caller's to check.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The line that opens the marker block of `v1`.
pub const OPENING: &str = "<!-- factory:state v1";

/// The line that closes the marker block.
pub const CLOSING: &str = "-->";

/// The stage of a marker whose run is done (GH-4).
pub const DONE: &str = "done";

/// The stage of a marker whose run is cancelled (GH-4).
pub const CANCELLED: &str = "cancelled";

/// The round counters of a marker (5.4).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rounds {
    pub plan: u32,
    pub verify: u32,
    pub ci: u32,
    pub review: u32,
    pub human: u32,
    pub merge_conflict: u32,
    /// Every counter that this reader does not know (GH-6).
    #[serde(flatten)]
    pub unknown: Map<String, Value>,
}

/// The marker of `v1`, with each field of 5.4 and every field that a reader
/// found and does not know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    /// The run id, as `sf run` writes it.
    pub run_id: String,
    #[serde(default)]
    pub attempt: u32,
    /// The stage of 7.3, or `done` or `cancelled` (GH-4).
    pub stage: String,
    #[serde(default)]
    pub branch: Option<String>,
    /// The number of the pull request, once it exists.
    #[serde(default)]
    pub pr: Option<u64>,
    #[serde(default)]
    pub base_sha: Option<String>,
    /// The head that the factory pushed, written from the transition from
    /// `publish` to `ci` on (5.4).
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub policy_sha: Option<String>,
    #[serde(default)]
    pub snapshot_sha256: Option<String>,
    #[serde(default)]
    pub title_body_sha256: Option<String>,
    #[serde(default)]
    pub tier: Option<u64>,
    #[serde(default)]
    pub risk: Option<String>,
    #[serde(default)]
    pub plan_sha256: Option<String>,
    #[serde(default)]
    pub plan_approved_by: Option<String>,
    #[serde(default)]
    pub locked_paths_sha256: Option<String>,
    /// `{"category","seq"}` while the run is in `needs-human`.
    #[serde(default)]
    pub escalation: Option<Value>,
    #[serde(default)]
    pub spend_usd: f64,
    #[serde(default)]
    pub budget_grants: u32,
    #[serde(default)]
    pub rounds: Rounds,
    #[serde(default)]
    pub size_strikes: u32,
    /// The fingerprint of the last failing check (8.7).
    #[serde(default)]
    pub last_failure: Option<String>,
    /// The sub-issues of a tier 2 parent.
    #[serde(default)]
    pub children: Vec<u64>,
    #[serde(default)]
    pub factory_version: String,
    /// Every field that this reader does not know, kept as it was read
    /// (GH-6).
    #[serde(flatten)]
    pub unknown: Map<String, Value>,
}

impl Marker {
    /// Whether the marker is that of a run in a terminal state, which
    /// reconstructs no run (GH-5).
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        self.stage == DONE || self.stage == CANCELLED
    }

    /// The marker block, which starts the status comment: the opening line,
    /// the object on one line, and the closing line, each followed by a line
    /// feed.
    #[must_use]
    pub fn block(&self) -> String {
        // A struct of strings, numbers and maps of JSON values always
        // serialises; an empty object stands in for the impossible.
        let json = serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned());
        let mut escaped = String::with_capacity(json.len());
        for character in json.chars() {
            match character {
                '<' => escaped.push_str("\\u003c"),
                '>' => escaped.push_str("\\u003e"),
                '&' => escaped.push_str("\\u0026"),
                other => escaped.push(other),
            }
        }
        format!("{OPENING}\n{escaped}\n{CLOSING}\n")
    }

    /// The marker that starts `body`, where the body starts with a marker
    /// block of `v1` whose object is one: `None` for any other body, a
    /// marker further in among them (GH-5).
    #[must_use]
    pub fn read(body: &str) -> Option<Self> {
        let rest = body.strip_prefix(OPENING)?;
        let rest = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))?;
        let end = rest.find(CLOSING)?;
        serde_json::from_str(rest[..end].trim_end()).ok()
    }
}

/// Dollars from micro-dollars, to the cent below, for the field `spend_usd`.
#[must_use]
pub fn dollars(micro_usd: u64) -> f64 {
    let cents = u32::try_from(micro_usd / 10_000).unwrap_or(u32::MAX);
    f64::from(cents) / 100.0
}
