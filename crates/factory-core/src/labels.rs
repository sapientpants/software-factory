//! The labels of 5.2, and their comparison with those of a repository
//! (SPEC GH-3a).

/// `state:ready`, the approval (5.2).
pub const READY: &str = "state:ready";

/// `state:triage` (5.2).
pub const TRIAGE: &str = "state:triage";

/// `state:in-progress` (5.2).
pub const IN_PROGRESS: &str = "state:in-progress";

/// `state:in-review` (5.2).
pub const IN_REVIEW: &str = "state:in-review";

/// `state:needs-human` (5.2).
pub const NEEDS_HUMAN: &str = "state:needs-human";

/// `factory:restart` (5.2).
pub const RESTART: &str = "factory:restart";

/// `factory:hold` (5.2).
pub const HOLD: &str = "factory:hold";

/// `factory:plan-approved` (5.2).
pub const PLAN_APPROVED: &str = "factory:plan-approved";

/// `factory:stop` (5.2).
pub const STOP: &str = "factory:stop";

/// `factory:origin`, on factory pull requests and factory-filed issues
/// (5.2).
pub const ORIGIN: &str = "factory:origin";

/// `type:ci` (5.2).
pub const CI: &str = "type:ci";

/// `type:spec-delta` (5.2).
pub const SPEC_DELTA: &str = "type:spec-delta";

/// Every label of 5.2, in its order: the state labels, the human inputs and
/// the factory-set labels.
pub const LABELS: [&str; 25] = [
    "state:triage",
    READY,
    "state:in-progress",
    "state:in-review",
    "state:needs-human",
    HOLD,
    RESTART,
    PLAN_APPROVED,
    STOP,
    "tier:0",
    "tier:1",
    "tier:2",
    "risk:low",
    "risk:medium",
    "risk:high",
    "priority:p0",
    "priority:p1",
    "priority:p2",
    "priority:p3",
    CI,
    SPEC_DELTA,
    "needs:clarification",
    "needs:decision",
    ORIGIN,
    "factory:protected-change",
];

/// A label of 5.2 that a repository lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// The label, as 5.2 spells it.
    pub name: &'static str,
    /// The repository's label that differs from it only in letter case,
    /// where there is one. It counts as missing.
    pub spelled: Option<String>,
}

/// The labels of 5.2 that are not among `names`, the names of a
/// repository's label list, compared exactly (GH-3a).
#[must_use]
pub fn missing(names: &[String]) -> Vec<Missing> {
    LABELS
        .into_iter()
        .filter(|label| !names.iter().any(|name| name == label))
        .map(|label| Missing {
            name: label,
            spelled: names
                .iter()
                .find(|name| name.eq_ignore_ascii_case(label))
                .cloned(),
        })
        .collect()
}
