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
//! - **The feedback of a red check** (VAL-9). Of the check runs that count,
//!   the first red one in the order of the list is the one whose job log is
//!   read. Its failing step is the first step of the job that concluded
//!   with `failure`, or else with any conclusion that is not satisfying.
//!   The step's lines are those of the log whose time lies within the
//!   step's start and end, to the second, since GitHub gives a step's times
//!   to the second and a line's to a fraction of it, and they end at the
//!   last line of them that holds `##[error]`. Where no step failed, or no
//!   line lies within the failing one, the lines are those of the whole
//!   log, up to its last line that holds `##[error]`. Each line is given
//!   without its time. The exit code is the one that the last line of the
//!   form `##[error]Process completed with exit code <n>.` names. GitHub
//!   documents neither the form of a line nor that of the error line: both
//!   rest on logs as GitHub shows them, and are probe P-51.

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

/// The check run of the first red check of `required` among `seen`, in the
/// order of the list: the newest run of its name from its App, which counts
/// (VAL-8).
#[must_use]
pub fn red<'a>(required: &[RequiredCheck], seen: &'a [Seen]) -> Option<(RequiredCheck, &'a Seen)> {
    required.iter().find_map(|check| {
        let newest = seen
            .iter()
            .filter(|run| run.name == check.name && run.app_id == Some(check.app_id))
            .max_by_key(|run| run.id)?;
        let red = newest
            .conclusion
            .as_deref()
            .is_some_and(|conclusion| !SATISFYING.contains(&conclusion));
        red.then(|| (check.clone(), newest))
    })
}

/// A step of a job of GitHub Actions, as the API gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStep {
    /// Its name.
    pub name: String,
    /// Its conclusion, once it has completed.
    pub conclusion: Option<String>,
    /// When it started, as GitHub gives it: `YYYY-MM-DDTHH:MM:SSZ`.
    pub started_at: Option<String>,
    /// When it completed, in the same form.
    pub completed_at: Option<String>,
}

/// What the log of a failed job gives of its failing step (VAL-9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailingStep {
    /// The name of the step, where a step failed.
    pub step: Option<String>,
    /// The step's lines, each without its time and with its line feed.
    pub output: String,
    /// The exit code that the log names, where it names one.
    pub exit_code: Option<i32>,
}

/// The marker that GitHub Actions writes before an error in a job log.
const ERROR_MARKER: &str = "##[error]";

/// The error line of a step whose process failed.
const EXIT_PREFIX: &str = "##[error]Process completed with exit code ";

/// The failing step of a job with `steps`, and its lines in `log` (VAL-9).
#[must_use]
pub fn failing_step(steps: &[JobStep], log: &str) -> FailingStep {
    let failed = steps
        .iter()
        .find(|step| step.conclusion.as_deref() == Some("failure"))
        .or_else(|| {
            steps.iter().find(|step| {
                step.conclusion
                    .as_deref()
                    .is_some_and(|conclusion| !SATISFYING.contains(&conclusion))
            })
        });
    let lines: Vec<(Option<&str>, &str)> = log.lines().map(stamped).collect();
    let window = failed.and_then(|step| {
        let from = second(step.started_at.as_deref()?)?;
        let to = second(step.completed_at.as_deref()?)?;
        let within: Vec<&str> = lines
            .iter()
            .filter(|(stamp, _)| {
                stamp
                    .and_then(second)
                    .is_some_and(|at| from <= at && at <= to)
            })
            .map(|(_, line)| *line)
            .collect();
        (!within.is_empty()).then_some(within)
    });
    let chosen = window.unwrap_or_else(|| lines.iter().map(|(_, line)| *line).collect());
    let end = chosen
        .iter()
        .rposition(|line| line.contains(ERROR_MARKER))
        .map_or(chosen.len(), |at| at + 1);
    let chosen = &chosen[..end];
    let exit_code = chosen.iter().rev().find_map(|line| {
        line.strip_prefix(EXIT_PREFIX)?
            .trim_end()
            .strip_suffix('.')?
            .parse()
            .ok()
    });
    let mut output = String::new();
    for line in chosen {
        output.push_str(line);
        output.push('\n');
    }
    FailingStep {
        step: failed.map(|step| step.name.clone()),
        output,
        exit_code,
    }
}

/// A line of a job log split into its time, where it starts with one, and
/// the rest: `2026-12-07T10:00:00.1234567Z text` is the time and `text`.
fn stamped(line: &str) -> (Option<&str>, &str) {
    let line = line.strip_suffix('\r').unwrap_or(line);
    match line.split_once(' ') {
        Some((stamp, rest)) if second(stamp).is_some() => (Some(stamp), rest),
        _ if second(line).is_some() => (Some(line), ""),
        _ => (None, line),
    }
}

/// The time `stamp` to the second, `YYYY-MM-DDTHH:MM:SS`, where it is one of
/// UTC: these compare as their order in time.
fn second(stamp: &str) -> Option<&str> {
    let bytes = stamp.as_bytes();
    let form = bytes.len() >= 20
        && stamp.ends_with('Z')
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && [0..4, 5..7, 8..10, 11..13, 14..16, 17..19]
            .into_iter()
            .all(|range| bytes[range].iter().all(u8::is_ascii_digit));
    form.then(|| &stamp[..19])
}
