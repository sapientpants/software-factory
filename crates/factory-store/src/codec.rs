//! The forms in which the store writes the values of `factory-core`.

use factory_core::engine::{ActivityOutcome, RunId, RunStatus, Sha, Stage};

use crate::{SpendKind, StoreError};

/// A run id as its 16 bytes, big-endian, so that the order of the bytes is
/// that of the ids.
pub(crate) fn run_id(id: RunId) -> [u8; 16] {
    id.0.to_be_bytes()
}

pub(crate) fn read_run_id(bytes: &[u8]) -> Result<RunId, StoreError> {
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| StoreError::Corrupt(format!("a run id of {} bytes", bytes.len())))?;
    Ok(RunId(u128::from_be_bytes(bytes)))
}

/// Every stage, in the order of [`Stage`].
const STAGES: [Stage; 17] = [
    Stage::Claim,
    Stage::Plan,
    Stage::PlanGate,
    Stage::AuthorTests,
    Stage::Implement,
    Stage::Capture,
    Stage::Integrity,
    Stage::Verify,
    Stage::Publish,
    Stage::Ci,
    Stage::Review,
    Stage::Ready,
    Stage::HumanReview,
    Stage::Merge,
    Stage::Done,
    Stage::Decompose,
    Stage::AwaitChildren,
];

pub(crate) const fn stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Claim => "claim",
        Stage::Plan => "plan",
        Stage::PlanGate => "plan_gate",
        Stage::AuthorTests => "author_tests",
        Stage::Implement => "implement",
        Stage::Capture => "capture",
        Stage::Integrity => "integrity",
        Stage::Verify => "verify",
        Stage::Publish => "publish",
        Stage::Ci => "ci",
        Stage::Review => "review",
        Stage::Ready => "ready",
        Stage::HumanReview => "human_review",
        Stage::Merge => "merge",
        Stage::Done => "done",
        Stage::Decompose => "decompose",
        Stage::AwaitChildren => "await_children",
    }
}

pub(crate) fn read_stage(name: &str) -> Result<Stage, StoreError> {
    STAGES
        .into_iter()
        .find(|known| stage(*known) == name)
        .ok_or_else(|| StoreError::Corrupt(format!("the stage `{name}`")))
}

pub(crate) const fn status(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Active => "active",
        RunStatus::Done => "done",
        RunStatus::Cancelled => "cancelled",
    }
}

pub(crate) fn read_status(name: &str) -> Result<RunStatus, StoreError> {
    match name {
        "active" => Ok(RunStatus::Active),
        "done" => Ok(RunStatus::Done),
        "cancelled" => Ok(RunStatus::Cancelled),
        other => Err(StoreError::Corrupt(format!("the status `{other}`"))),
    }
}

pub(crate) const fn spend_kind(kind: SpendKind) -> &'static str {
    match kind {
        SpendKind::Call => "call",
        SpendKind::SubagentRemainder => "subagent_remainder",
    }
}

pub(crate) fn read_spend_kind(name: &str) -> Result<SpendKind, StoreError> {
    match name {
        "call" => Ok(SpendKind::Call),
        "subagent_remainder" => Ok(SpendKind::SubagentRemainder),
        other => Err(StoreError::Corrupt(format!("the spend kind `{other}`"))),
    }
}

/// The prefix of the outcome of a capture that built a candidate, before its
/// SHA.
const CAPTURED: &str = "captured:";

pub(crate) fn outcome(outcome: &ActivityOutcome) -> String {
    match outcome {
        ActivityOutcome::Succeeded => "succeeded".to_owned(),
        ActivityOutcome::Captured(sha) => format!("{CAPTURED}{}", sha.0),
        ActivityOutcome::Unchanged => "unchanged".to_owned(),
        ActivityOutcome::Flagged => "flagged".to_owned(),
        ActivityOutcome::GateFailed => "gate_failed".to_owned(),
        ActivityOutcome::Hit => "hit".to_owned(),
        ActivityOutcome::WorkflowChange => "workflow_change".to_owned(),
        ActivityOutcome::NeedsHuman => "needs_human".to_owned(),
        ActivityOutcome::Failed => "failed".to_owned(),
        ActivityOutcome::Stalled => "stalled".to_owned(),
        ActivityOutcome::Looped => "looped".to_owned(),
        ActivityOutcome::LimitReached => "limit_reached".to_owned(),
        ActivityOutcome::SetupFailed => "setup_failed".to_owned(),
    }
}

pub(crate) fn read_outcome(text: &str) -> Result<ActivityOutcome, StoreError> {
    if let Some(sha) = text.strip_prefix(CAPTURED) {
        return Ok(ActivityOutcome::Captured(Sha(sha.to_owned())));
    }
    Ok(match text {
        "succeeded" => ActivityOutcome::Succeeded,
        "unchanged" => ActivityOutcome::Unchanged,
        "flagged" => ActivityOutcome::Flagged,
        "gate_failed" => ActivityOutcome::GateFailed,
        "hit" => ActivityOutcome::Hit,
        "workflow_change" => ActivityOutcome::WorkflowChange,
        "needs_human" => ActivityOutcome::NeedsHuman,
        "failed" => ActivityOutcome::Failed,
        "stalled" => ActivityOutcome::Stalled,
        "looped" => ActivityOutcome::Looped,
        "limit_reached" => ActivityOutcome::LimitReached,
        "setup_failed" => ActivityOutcome::SetupFailed,
        other => return Err(StoreError::Corrupt(format!("the outcome `{other}`"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stage_has_a_name_of_its_own_that_reads_back() {
        let names: std::collections::BTreeSet<_> = STAGES.iter().map(|s| stage(*s)).collect();
        assert_eq!(names.len(), STAGES.len());
        assert_eq!(stage(Stage::HumanReview), "human_review");
        for known in STAGES {
            assert_eq!(read_stage(stage(known)).unwrap(), known);
        }
        assert!(read_stage("nowhere").is_err());
    }

    #[test]
    fn every_outcome_reads_back() {
        let outcomes = [
            ActivityOutcome::Succeeded,
            ActivityOutcome::Captured(Sha("c0ffee".to_owned())),
            ActivityOutcome::Unchanged,
            ActivityOutcome::Flagged,
            ActivityOutcome::GateFailed,
            ActivityOutcome::Hit,
            ActivityOutcome::WorkflowChange,
            ActivityOutcome::NeedsHuman,
            ActivityOutcome::Failed,
            ActivityOutcome::Stalled,
            ActivityOutcome::Looped,
            ActivityOutcome::LimitReached,
            ActivityOutcome::SetupFailed,
        ];
        for outcome in outcomes {
            assert_eq!(read_outcome(&super::outcome(&outcome)).unwrap(), outcome);
        }
        assert!(read_outcome("nothing").is_err());
    }

    #[test]
    fn statuses_and_spend_kinds_read_back() {
        for status in [RunStatus::Active, RunStatus::Done, RunStatus::Cancelled] {
            assert_eq!(read_status(super::status(status)).unwrap(), status);
        }
        for kind in [SpendKind::Call, SpendKind::SubagentRemainder] {
            assert_eq!(read_spend_kind(spend_kind(kind)).unwrap(), kind);
        }
        assert!(read_status("paused").is_err());
        assert!(read_spend_kind("tip").is_err());
    }

    #[test]
    fn a_run_id_reads_back_and_a_short_one_does_not() {
        let id = RunId(0x0193_0000_0000_7000_8000_0000_0000_0001);
        assert_eq!(read_run_id(&run_id(id)).unwrap(), id);
        assert!(read_run_id(&[1, 2, 3]).is_err());
    }
}
