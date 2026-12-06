//! The required CI checks of a run and when they are satisfied (VAL-8): what
//! the `ci` wait of `sf run` reads on each poll (ORCH-12).
//!
//! - **The list.** The operator configuration's `required_checks` of the
//!   repository, which the policy's `[ci] extra_required_checks` extends but
//!   does not shorten: the operator's in its order, then each of the
//!   policy's that it lacks.
//! - **A check.** Each is a name and an App. Of the check runs on the head,
//!   the newest one of that name from that App is the one that counts: a
//!   re-run of a job makes a newer one. A run of that name from another App
//!   counts for nothing.
//! - **Satisfied.** A check is satisfied when that run has concluded with
//!   `success`, `neutral` or `skipped`, red when it concluded with any other
//!   conclusion, pending while it has not concluded, and missing where
//!   there is no such run.
//! - **The wait.** A red check ends it as red, every check satisfied as
//!   green, and at the end of the wait a check that is pending or missing
//!   ends it as missing: it has no conclusion that satisfies it.

use crate::config::{OperatorConfig, RequiredCheck};
use crate::engine::CiConclusion;

/// The conclusions that satisfy a required check (VAL-8, GH-8).
const SATISFYING: [&str; 3] = ["success", "neutral", "skipped"];

/// A check run on the head, as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Its id, which a newer run has higher.
    pub id: u64,
    /// Its name, the job name for GitHub Actions.
    pub name: String,
    /// The App that created it, where GitHub names one.
    pub app_id: Option<u64>,
    /// `queued`, `in_progress`, `completed` or another status of GitHub's.
    pub status: String,
    /// Its conclusion, once it has completed.
    pub conclusion: Option<String>,
}

/// Where a required check stands on the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckState {
    /// Concluded with a conclusion that satisfies it.
    Satisfied(String),
    /// Concluded with any other conclusion.
    Red(String),
    /// There, with this status, and not concluded.
    Pending(String),
    /// Not there.
    Missing,
}

/// The required checks: `operator`'s, then each of `policy`'s that it lacks
/// (VAL-8).
#[must_use]
pub fn required(operator: &[RequiredCheck], policy: &[RequiredCheck]) -> Vec<RequiredCheck> {
    let mut list = operator.to_vec();
    for check in policy {
        if !list.contains(check) {
            list.push(check.clone());
        }
    }
    list
}

/// The required checks of the repository `name`: those of its entry in
/// `config`, then each of `policy`'s that they lack (VAL-8). A repository
/// that `config` does not name has `policy`'s alone.
#[must_use]
pub fn of_repository(
    config: &OperatorConfig,
    name: &str,
    policy: &[RequiredCheck],
) -> Vec<RequiredCheck> {
    let operator = config
        .repositories
        .iter()
        .find(|repository| repository.name == name)
        .map(|repository| repository.required_checks.as_slice())
        .unwrap_or_default();
    required(operator, policy)
}

/// Where each check of `required` stands among the check runs `seen`.
#[must_use]
pub fn states(required: &[RequiredCheck], seen: &[Seen]) -> Vec<(RequiredCheck, CheckState)> {
    required
        .iter()
        .map(|check| {
            let newest = seen
                .iter()
                .filter(|run| run.name == check.name && run.app_id == Some(check.app_id))
                .max_by_key(|run| run.id);
            let state = match newest {
                None => CheckState::Missing,
                // GitHub gives a conclusion to a run that completed alone.
                Some(run) => match &run.conclusion {
                    Some(conclusion) if SATISFYING.contains(&conclusion.as_str()) => {
                        CheckState::Satisfied(conclusion.clone())
                    }
                    Some(conclusion) => CheckState::Red(conclusion.clone()),
                    None => CheckState::Pending(run.status.clone()),
                },
            };
            (check.clone(), state)
        })
        .collect()
}

/// How the wait ends on `states`, or `None` where it goes on; `ended` says
/// that the wait is at its end.
#[must_use]
pub fn conclusion(states: &[(RequiredCheck, CheckState)], ended: bool) -> Option<CiConclusion> {
    if states
        .iter()
        .any(|(_, state)| matches!(state, CheckState::Red(_)))
    {
        return Some(CiConclusion::Red);
    }
    if states
        .iter()
        .all(|(_, state)| matches!(state, CheckState::Satisfied(_)))
    {
        return Some(CiConclusion::Green);
    }
    ended.then_some(CiConclusion::Missing)
}
