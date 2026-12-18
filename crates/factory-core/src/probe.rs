//! The capability probe of a repository (SPEC 4.3): what GitHub offers there
//! of the features that 4.3 names, and the comparison of its labels with
//! those of 5.2 (GH-3a), with the time it was made.
//!
//! Each feature has a fallback (section 5), so a feature that the probe does
//! not find stops nothing. A missing label does: the factory claims no issue
//! on that repository (GH-3a).

use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

use crate::engine::Timestamp;
use crate::labels::Missing;

/// How old a probe is when the next is due (4.3): a day.
pub const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// A feature of GitHub that the probe looks for (4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Feature {
    /// Rulesets (4.1).
    Rulesets,
    /// The native merge queue of the default branch.
    MergeQueue,
    /// Issue types; the fallback is a `type:*` label (5.1).
    IssueTypes,
    /// Issue fields; the fallback is a `priority:*` label (5.1).
    IssueFields,
    /// Sub-issues (5.1).
    SubIssues,
    /// Issue dependencies; the fallback is a `Blocked by:` line (5.3).
    IssueDependencies,
}

impl Feature {
    /// Every feature, in the order of 4.3.
    pub const ALL: [Self; 6] = [
        Self::Rulesets,
        Self::MergeQueue,
        Self::IssueTypes,
        Self::IssueFields,
        Self::SubIssues,
        Self::IssueDependencies,
    ];

    /// The key by which the store and `--json` name it.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Rulesets => "rulesets",
            Self::MergeQueue => "merge_queue",
            Self::IssueTypes => "issue_types",
            Self::IssueFields => "issue_fields",
            Self::SubIssues => "sub_issues",
            Self::IssueDependencies => "issue_dependencies",
        }
    }

    /// The feature of `key`, where it is one.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|feature| feature.key() == key)
    }
}

impl fmt::Display for Feature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Rulesets => "rulesets",
            Self::MergeQueue => "native merge queue",
            Self::IssueTypes => "issue types",
            Self::IssueFields => "issue fields",
            Self::SubIssues => "sub-issues",
            Self::IssueDependencies => "issue dependencies",
        })
    }
}

/// What the probe found of a repository (4.3, GH-3a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// When it was made.
    pub at: Timestamp,
    /// The labels of 5.2 that the repository lacks (GH-3a).
    pub missing: Vec<Missing>,
    /// The features that it found. Each of [`Feature::ALL`] that is not
    /// here was not found.
    pub found: BTreeSet<Feature>,
}

impl Probe {
    /// Whether a probe made at this one's time is due again at `now`: it is
    /// a day old (4.3).
    #[must_use]
    pub fn due(&self, now: Timestamp) -> bool {
        due(Some(self.at), now)
    }

    /// The features that it found, and then those that it did not, as
    /// `sf doctor` reports them.
    #[must_use]
    pub fn features(&self) -> String {
        let list = |found: bool| {
            let names: Vec<String> = Feature::ALL
                .into_iter()
                .filter(|feature| self.found.contains(feature) == found)
                .map(|feature| feature.to_string())
                .collect();
            if names.is_empty() {
                "none".to_owned()
            } else {
                names.join(", ")
            }
        };
        format!("found: {}; not found: {}", list(true), list(false))
    }
}

/// Whether the probe of a repository whose last probe was made at `last`
/// is due at `now`: where it has none, and where the last is a day old
/// (4.3). A time of the last that lies after `now` is no day old.
#[must_use]
pub fn due(last: Option<Timestamp>, now: Timestamp) -> bool {
    let day = u64::try_from(INTERVAL.as_millis()).unwrap_or(u64::MAX);
    last.is_none_or(|last| now.0.saturating_sub(last.0) >= day)
}
