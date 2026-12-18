//! The enforcement mode of a repository (SPEC 4.1), from the rules that
//! GitHub lists for its default branch.
//!
//! - **The rules of 20.3.** A `pull_request` rule with one approval or
//!   more, stale approvals dismissed, the approval of the last push and
//!   code-owner review; a `required_status_checks` rule that requires
//!   `factory/integrity`, `factory/verify` and `factory/review` from the
//!   factory App and each CI check of VAL-8 from its App; a
//!   `non_fast_forward` rule and a `deletion` rule. Each is matched by one
//!   entry of the list.
//! - **More than one ruleset.** The list holds each rule once for each
//!   ruleset that holds it (DEP-5). A rule of 20.3 is met where some entry
//!   matches it, whatever other entries of its type say: a second
//!   `pull_request` entry with zero approvals, as that of DEV-8, is no
//!   weaker rule. A rule that 20.3 does not name changes nothing.
//! - **The bypass list.** The App cannot read it (DEP-4), and nothing of
//!   this build verifies it, so rules that match give
//!   [`Mode::EnforcedUnverified`]. `enforced` arrives with `sf repo check`.
//!   What the App's token reads of itself, `current_user_can_bypass`, it
//!   reads on each contributing ruleset: the mode of its own entry on the
//!   list, and `never` without one (P-14). Any value but `never` gives
//!   [`Mode::FactoryEnforced`], since the App is on no bypass list (GH-11).
//! - **What does not match.** A rule that is missing or weaker, or a read
//!   that GitHub refuses with a 403, gives [`Mode::FactoryEnforced`].
//! - **The contributing rulesets.** Those whose entries meet a rule of 20.3
//!   (DEP-5). Each detection reads their `updated_at` (DEP-4), and the store
//!   keeps them with the mode ([`Record`], 18.1), so that the next
//!   detection sees a ruleset that changed. A change sets the mode to
//!   `enforced (bypass list unverified)` until `sf repo check` passes, which
//!   no build has yet: the mode that the rules give holds.

use std::fmt;

use serde_json::Value;

use crate::config::RequiredCheck;
use crate::engine::{FactoryCheck, Timestamp};

/// The three checks that the factory reports (5.5), which 20.3 requires
/// from the factory App.
pub const FACTORY_CHECKS: [&str; 3] = [
    FactoryCheck::Integrity.name(),
    FactoryCheck::Verify.name(),
    FactoryCheck::Review.name(),
];

/// A rule that GitHub lists for the default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Its type, GitHub's, whether or not this build knows it.
    pub kind: String,
    /// The id of its ruleset.
    pub ruleset_id: Option<u64>,
    /// Its parameters, `null` where it has none.
    pub parameters: Value,
}

/// The mode of 4.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The rules of 20.3 are there, and the bypass list has not been
    /// verified (DEP-4).
    EnforcedUnverified,
    /// The read was refused, or a rule is missing or weaker.
    FactoryEnforced,
}

impl Mode {
    /// Every mode.
    const ALL: [Self; 2] = [Self::EnforcedUnverified, Self::FactoryEnforced];

    /// The mode of `key`, as [`Mode::key`] gives it.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }

    /// The key that the store holds, which does not change with the text
    /// that shows the mode.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::EnforcedUnverified => "enforced_unverified",
            Self::FactoryEnforced => "factory_enforced",
        }
    }

    /// How the mode is shown (DEP-1, DEP-4).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::EnforcedUnverified => "enforced (bypass list unverified)",
            Self::FactoryEnforced => "factory-enforced",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// What of 20.3 no entry of the list meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmet {
    /// The `pull_request` rule.
    PullRequest,
    /// The `required_status_checks` rule.
    StatusChecks,
    /// The `non_fast_forward` rule.
    NonFastForward,
    /// The `deletion` rule.
    Deletion,
    /// The read of the rules, which GitHub refused with a 403.
    Unreadable,
    /// The contributing ruleset of this id, whose `current_user_can_bypass`
    /// is a value other than `never`: the factory App is on its bypass list
    /// (DEP-4, P-14).
    Bypass(u64),
}

impl Unmet {
    /// What 20.3 asks that is not met, with the factory App `factory` and
    /// the CI checks `ci`.
    #[must_use]
    pub fn describe(self, factory: u64, ci: &[RequiredCheck]) -> String {
        match self {
            Self::PullRequest => "no `pull_request` rule asks for one approval or more, \
                                  dismisses stale approvals, asks for the approval of the \
                                  last push and for code-owner review"
                .to_owned(),
            Self::StatusChecks => {
                let factory = format!(
                    "{} from App {factory}",
                    list(&FACTORY_CHECKS.map(|name| format!("`{name}`")))
                );
                let all: Vec<String> = std::iter::once(factory)
                    .chain(
                        ci.iter()
                            .map(|check| format!("`{}` from App {}", check.name, check.app_id)),
                    )
                    .collect();
                format!("no `required_status_checks` rule requires {}", list(&all))
            }
            Self::NonFastForward => "no `non_fast_forward` rule".to_owned(),
            Self::Deletion => "no `deletion` rule".to_owned(),
            Self::Unreadable => "GitHub refused the read of the rules with a 403".to_owned(),
            Self::Bypass(id) => format!(
                "the factory App may bypass ruleset {id}: its `current_user_can_bypass` is not \
                 `never`"
            ),
        }
    }
}

/// `items` joined with commas and a last `and`.
fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// A contributing ruleset as its own read gives it (DEP-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ruleset {
    /// Its id.
    pub id: u64,
    /// When it last changed, as GitHub gives it.
    pub updated_at: String,
    /// `current_user_can_bypass`, where the read gave it: any value but
    /// `never` puts the factory App on the bypass list (DEP-4, P-14).
    pub current_user_can_bypass: Option<String>,
}

/// The mode, with what of 20.3 is not met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    /// The mode.
    pub mode: Mode,
    /// What is not met, in the order of 20.3 and then each contributing
    /// ruleset that the App may bypass; empty for an enforced mode.
    pub unmet: Vec<Unmet>,
    /// The ids of the contributing rulesets, ascending (DEP-5).
    pub contributing: Vec<u64>,
    /// The read of each contributing ruleset, where it was made.
    pub rulesets: Vec<Ruleset>,
}

impl Detection {
    /// The detection where GitHub refused the read with a 403 (4.1).
    #[must_use]
    pub fn refused() -> Self {
        Self {
            mode: Mode::FactoryEnforced,
            unmet: vec![Unmet::Unreadable],
            contributing: Vec::new(),
            rulesets: Vec::new(),
        }
    }

    /// This detection with the read of its contributing rulesets. One
    /// whose `current_user_can_bypass` is a value other than `never` makes
    /// the mode `factory-enforced` (DEP-4, P-14); one without the field
    /// changes nothing.
    #[must_use]
    pub fn with(mut self, rulesets: Vec<Ruleset>) -> Self {
        let bypass = rulesets.iter().filter(|ruleset| {
            ruleset
                .current_user_can_bypass
                .as_deref()
                .is_some_and(|value| value != "never")
        });
        self.unmet
            .extend(bypass.map(|ruleset| Unmet::Bypass(ruleset.id)));
        if !self.unmet.is_empty() {
            self.mode = Mode::FactoryEnforced;
        }
        Self { rulesets, ..self }
    }

    /// What the store keeps of this detection, made at `at` (18.1).
    #[must_use]
    pub fn record(&self, at: Timestamp) -> Record {
        Record {
            mode: self.mode,
            at,
            rulesets: self.rulesets.clone(),
        }
    }
}

/// The last detection of a repository's mode, as the store keeps it
/// (18.1): the mode, when it was detected, and each contributing ruleset
/// with its `updated_at` (DEP-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The mode.
    pub mode: Mode,
    /// When it was detected.
    pub at: Timestamp,
    /// The contributing rulesets that the detection read.
    pub rulesets: Vec<Ruleset>,
}

impl Record {
    /// The ids of `rulesets` that changed since this detection: each whose
    /// `updated_at` moved, and each that did not contribute then, whose
    /// bypass list nothing has seen either (DEP-4).
    #[must_use]
    pub fn changed(&self, rulesets: &[Ruleset]) -> Vec<u64> {
        rulesets
            .iter()
            .filter(|now| {
                !self
                    .rulesets
                    .iter()
                    .any(|then| then.id == now.id && then.updated_at == now.updated_at)
            })
            .map(|now| now.id)
            .collect()
    }
}

/// The mode of a repository whose default branch has `rules`, with the
/// factory App `factory` and the CI checks `ci` of VAL-8.
#[must_use]
pub fn detect(rules: &[Rule], factory: u64, ci: &[RequiredCheck]) -> Detection {
    let mut contributing = std::collections::BTreeSet::new();
    let mut any = |kind: &str, matches: &dyn Fn(&Value) -> bool| {
        let mut met = false;
        for rule in rules {
            if rule.kind == kind && matches(&rule.parameters) {
                met = true;
                contributing.extend(rule.ruleset_id);
            }
        }
        met
    };
    let unmet: Vec<Unmet> = [
        (Unmet::PullRequest, any("pull_request", &pull_request)),
        (
            Unmet::StatusChecks,
            any("required_status_checks", &|parameters| {
                status_checks(parameters, factory, ci)
            }),
        ),
        (Unmet::NonFastForward, any("non_fast_forward", &|_| true)),
        (Unmet::Deletion, any("deletion", &|_| true)),
    ]
    .into_iter()
    .filter_map(|(unmet, met)| (!met).then_some(unmet))
    .collect();
    Detection {
        mode: if unmet.is_empty() {
            Mode::EnforcedUnverified
        } else {
            Mode::FactoryEnforced
        },
        unmet,
        contributing: contributing.into_iter().collect(),
        rulesets: Vec::new(),
    }
}

/// The `pull_request` rule of 20.3.
fn pull_request(parameters: &Value) -> bool {
    let flag = |name: &str| parameters[name].as_bool() == Some(true);
    parameters["required_approving_review_count"]
        .as_u64()
        .is_some_and(|count| count >= 1)
        && flag("dismiss_stale_reviews_on_push")
        && flag("require_last_push_approval")
        && flag("require_code_owner_review")
}

/// The `required_status_checks` rule of 20.3: every factory check from
/// `factory`, and every CI check from its App.
fn status_checks(parameters: &Value, factory: u64, ci: &[RequiredCheck]) -> bool {
    let entries = parameters["required_status_checks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let required = |context: &str, app: u64| {
        entries.iter().any(|entry| {
            entry["context"].as_str() == Some(context)
                && entry["integration_id"].as_u64() == Some(app)
        })
    };
    FACTORY_CHECKS
        .iter()
        .all(|context| required(context, factory))
        && ci.iter().all(|check| required(&check.name, check.app_id))
}
