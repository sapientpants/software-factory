//! Whether each human input of 5.2 is in force under SEC-1, from the events
//! of an issue and the permissions of their actors (SPEC SEC-1, 5.2, 13.7).
//!
//! The claim of M1 makes the check for `state:ready` and for the tier, the
//! risk and the type alone ([`crate::readiness`]), and what it decides stays
//! as it was (D-60). This decision is for the readers of M2: the stop of a
//! repository, the resume of 7.5.1, the plan gate and the rows of 7.7. It
//! writes nothing: a label that it names to apply again is its caller's to
//! write.

use crate::labels::{CI, HOLD, PLAN_APPROVED, READY, RESTART, SPEC_DELTA, STOP};
use crate::readiness::{
    Account, Authority, Change, Classes, Event, Issue, RISKS, TIERS, classes_of, distinct_users,
    honoured, kept_by,
};

/// A priority of 5.2, the highest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    P0,
    P1,
    P2,
    P3,
}

const PRIORITIES: [(&str, Priority); 4] = [
    ("priority:p0", Priority::P0),
    ("priority:p1", Priority::P1),
    ("priority:p2", Priority::P2),
    ("priority:p3", Priority::P3),
];

/// Where one input stands under SEC-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing<'a> {
    /// It is not in force, and the issue does not carry it, or for a stop,
    /// an authorised actor lifted it by closing the issue.
    Absent,
    /// It is in force by this `labeled` event of an authorised actor.
    InForce(&'a Event),
    /// The issue carries it and it fails the check. The actor is that of its
    /// most recent `labeled` event, and none where no such event is in force
    /// or GitHub does not name its actor.
    Fails { actor: Option<&'a Account> },
}

/// What SEC-1 makes of every human input of an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanInputs<'a> {
    /// `state:ready`.
    pub ready: Standing<'a>,
    /// `factory:hold`, which only an authorised actor lifts.
    pub hold: Standing<'a>,
    /// `factory:restart`.
    pub restart: Standing<'a>,
    /// `factory:plan-approved`, by its approver. What else makes an approval
    /// valid is PLAN-2's.
    pub plan_approved: Standing<'a>,
    /// `factory:stop`, which only an authorised actor lifts, by removing the
    /// label or closing the issue (13.7).
    pub stop: Standing<'a>,
    /// The tier, the risk and the type.
    pub classes: Classes,
    /// The highest priority in force. A priority label that fails the check
    /// counts as none.
    pub priority: Option<Priority>,
    /// The tier, risk and type labels that are in force and that the issue
    /// does not carry, because someone who is no authorised actor removed
    /// them: each is to be applied again, once for each such removal, since
    /// once applied the issue carries it (SEC-1).
    pub reapply: Vec<&'static str>,
}

/// The labels of the tier, the risk and the type.
fn class_labels() -> impl Iterator<Item = &'static str> {
    TIERS
        .iter()
        .map(|(label, _)| *label)
        .chain(RISKS.iter().map(|(label, _)| *label))
        .chain([CI, SPEC_DELTA])
}

/// Whether `label` is a human input of 5.2.
fn is_input(label: &str) -> bool {
    [READY, HOLD, RESTART, PLAN_APPROVED, STOP].contains(&label)
        || PRIORITIES.iter().any(|(name, _)| *name == label)
        || class_labels().any(|name| name == label)
}

/// The Users whose permission the decision asks for, each once: the actor of
/// every `labeled` and `unlabeled` event of a human input, and of every
/// `closed` and `reopened` event.
#[must_use]
pub fn accounts(issue: &Issue) -> Vec<&Account> {
    let asked = issue.events.iter().filter(|event| match &event.change {
        Change::Labeled(label) | Change::Unlabeled(label) => is_input(label),
        Change::Closed { .. } | Change::Reopened => true,
        Change::Renamed => false,
    });
    distinct_users(asked.filter_map(|event| event.actor.as_ref()))
}

/// SEC-1 for every human input of `issue`. `app` is the id of the bot
/// account of the App that the build authenticates as, whose application of
/// a label again passes the check where the label is in force.
#[must_use]
pub fn human_inputs<'a>(issue: &'a Issue, authority: &Authority, app: u64) -> HumanInputs<'a> {
    let app = Some(app);
    let reapply = class_labels()
        .filter(|label| !issue.carries(label) && kept_by(issue, label, authority, app).is_some())
        .collect();
    let priority = PRIORITIES
        .into_iter()
        .filter(|(label, _)| kept_by(issue, label, authority, app).is_some())
        .map(|(_, priority)| priority)
        .min();
    HumanInputs {
        ready: start(issue, READY, authority, app),
        hold: kept(issue, HOLD, authority, app),
        restart: start(issue, RESTART, authority, app),
        plan_approved: start(issue, PLAN_APPROVED, authority, app),
        stop: stop(issue, authority, app),
        classes: classes_of(issue, authority, app),
        priority,
        reapply,
    }
}

/// A label that starts work: in force where the issue carries it and its
/// most recent `labeled` event, with no later `unlabeled` one, has an
/// authorised actor. Its removal by anyone counts, since it can only stop
/// work.
fn start<'a>(
    issue: &'a Issue,
    label: &str,
    authority: &Authority,
    app: Option<u64>,
) -> Standing<'a> {
    let labeled = issue.labeled(label);
    match labeled {
        _ if !issue.carries(label) => Standing::Absent,
        Some(event) if honoured(issue, event, authority, app) => Standing::InForce(event),
        _ => Standing::Fails {
            actor: labeled.and_then(|event| event.actor.as_ref()),
        },
    }
}

/// A label that only an authorised actor lifts: in force by the last change
/// of it by an authorised actor, where that added it, whatever anyone else
/// did since.
fn kept<'a>(
    issue: &'a Issue,
    label: &str,
    authority: &Authority,
    app: Option<u64>,
) -> Standing<'a> {
    match kept_by(issue, label, authority, app) {
        Some(event) => Standing::InForce(event),
        None if issue.carries(label) => Standing::Fails {
            actor: issue.labeled(label).and_then(|event| event.actor.as_ref()),
        },
        None => Standing::Absent,
    }
}

/// The stop of 13.7: the label as [`kept`] has it, lifted where the last
/// act of an authorised actor on it is a close of the issue. A close that
/// names a closer, a pull request or a commit, is no such act, whoever its
/// actor: the text that closed it need not be theirs.
fn stop<'a>(issue: &'a Issue, authority: &Authority, app: Option<u64>) -> Standing<'a> {
    let standing = kept(issue, STOP, authority, app);
    let Standing::InForce(applied) = standing else {
        return standing;
    };
    let lifted = issue
        .events
        .iter()
        .rev()
        .take_while(|event| !std::ptr::eq(*event, applied))
        .filter(|event| authority.authorises(event.actor.as_ref()))
        .find_map(|event| match event.change {
            Change::Closed { closer: false } => Some(true),
            Change::Reopened => Some(false),
            _ => None,
        })
        .unwrap_or(false);
    if lifted { Standing::Absent } else { standing }
}
