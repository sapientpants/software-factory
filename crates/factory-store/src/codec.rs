//! The forms in which the store writes the values of `factory-core`.

use std::collections::BTreeSet;

use factory_core::enforcement::Ruleset;
use factory_core::engine::{ActivityOutcome, EffectId, RunId, RunStatus, Sha, Stage, Write};
use factory_core::labels::{LABELS, Missing};
use factory_core::probe::Feature;
use serde_json::json;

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

/// The key of an effect in the outbox: its run and its sequence number.
pub(crate) fn effect(id: EffectId) -> ([u8; 16], u64) {
    (run_id(id.run), id.seq)
}

/// A write of the outbox as the JSON of the engine's [`Write`].
pub(crate) fn write(write: &Write) -> Result<String, StoreError> {
    serde_json::to_string(write)
        .map_err(|error| StoreError::Corrupt(format!("a write of the outbox: {error}")))
}

pub(crate) fn read_write(json: &str) -> Result<Write, StoreError> {
    serde_json::from_str(json)
        .map_err(|error| StoreError::Corrupt(format!("a write of the outbox: {error}")))
}

/// Whether the state of a row of the outbox is `done`, where it is not
/// `pending`.
pub(crate) fn read_write_done(state: &str) -> Result<bool, StoreError> {
    match state {
        "pending" => Ok(false),
        "done" => Ok(true),
        other => Err(StoreError::Corrupt(format!("the outbox state `{other}`"))),
    }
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

pub(crate) fn read_stage(name: &str) -> Result<Stage, StoreError> {
    STAGES
        .into_iter()
        .find(|known| known.name() == name)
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
        ActivityOutcome::Interrupted => "interrupted".to_owned(),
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
        "interrupted" => ActivityOutcome::Interrupted,
        other => return Err(StoreError::Corrupt(format!("the outcome `{other}`"))),
    })
}

/// The labels that a probe found missing, as the JSON list of `probes`:
/// each an object with its `name` and its `spelled` (4.3, GH-3a).
pub(crate) fn missing_labels(missing: &[Missing]) -> String {
    let list: Vec<serde_json::Value> = missing
        .iter()
        .map(|missing| json!({ "name": missing.name, "spelled": missing.spelled }))
        .collect();
    serde_json::Value::from(list).to_string()
}

pub(crate) fn read_missing_labels(text: &str) -> Result<Vec<Missing>, StoreError> {
    #[derive(serde::Deserialize)]
    struct Stored {
        name: String,
        spelled: Option<String>,
    }
    let corrupt = |what: String| StoreError::Corrupt(format!("the labels of a probe: {what}"));
    let stored: Vec<Stored> =
        serde_json::from_str(text).map_err(|error| corrupt(error.to_string()))?;
    stored
        .into_iter()
        .map(|stored| {
            let name = LABELS
                .into_iter()
                .find(|label| *label == stored.name)
                .ok_or_else(|| corrupt(format!("`{}` is no label of 5.2", stored.name)))?;
            Ok(Missing {
                name,
                spelled: stored.spelled,
            })
        })
        .collect()
}

/// The contributing rulesets of a mode, as the JSON list of `modes`: each
/// an object with its `id`, `updated_at` and `current_user_can_bypass`
/// (DEP-4).
pub(crate) fn rulesets(rulesets: &[Ruleset]) -> String {
    let list: Vec<serde_json::Value> = rulesets
        .iter()
        .map(|ruleset| {
            json!({
                "id": ruleset.id,
                "updated_at": ruleset.updated_at,
                "current_user_can_bypass": ruleset.current_user_can_bypass,
            })
        })
        .collect();
    serde_json::Value::from(list).to_string()
}

pub(crate) fn read_rulesets(text: &str) -> Result<Vec<Ruleset>, StoreError> {
    #[derive(serde::Deserialize)]
    struct Stored {
        id: u64,
        updated_at: String,
        current_user_can_bypass: Option<String>,
    }
    let stored: Vec<Stored> = serde_json::from_str(text)
        .map_err(|error| StoreError::Corrupt(format!("the rulesets of a mode: {error}")))?;
    Ok(stored
        .into_iter()
        .map(|stored| Ruleset {
            id: stored.id,
            updated_at: stored.updated_at,
            current_user_can_bypass: stored.current_user_can_bypass,
        })
        .collect())
}

/// The features that a probe found, as the JSON list of their keys.
pub(crate) fn features(found: &BTreeSet<Feature>) -> String {
    let keys: Vec<&str> = found.iter().map(|feature| feature.key()).collect();
    serde_json::Value::from(keys).to_string()
}

pub(crate) fn read_features(text: &str) -> Result<BTreeSet<Feature>, StoreError> {
    let corrupt = |what: String| StoreError::Corrupt(format!("the features of a probe: {what}"));
    let keys: Vec<String> =
        serde_json::from_str(text).map_err(|error| corrupt(error.to_string()))?;
    keys.iter()
        .map(|key| Feature::from_key(key).ok_or_else(|| corrupt(format!("`{key}`"))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stage_has_a_name_of_its_own_that_reads_back() {
        let names: std::collections::BTreeSet<_> = STAGES.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), STAGES.len());
        assert_eq!(Stage::HumanReview.name(), "human_review");
        for known in STAGES {
            assert_eq!(read_stage(known.name()).unwrap(), known);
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
            ActivityOutcome::Interrupted,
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
