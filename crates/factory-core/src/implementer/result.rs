//! The result of an implementer session (SPEC 10.5): the schema that the
//! invocation of AG-1 is given, and a result checked against it and against
//! the criteria of the issue (WI-3).
//!
//! The schema is generated from [`ImplementerResult`], and a result is read
//! into that same type, so the two cannot say different things about the
//! shape. What a schema of the type cannot say, the rules of 10.5 over the
//! status and the criteria, [`check_result`] adds. The length of
//! `commit_subject` is held to no bound here: the subject is validated by
//! capture (9.4), which returns a rejected one to `implement` (ORCH-10).

use std::collections::BTreeSet;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::Deserialize;

use crate::issue::{Criterion, Method};

/// How the session ended its work: `success` where every criterion that is
/// not verified by hand is met; `needs_human` where the work cannot go on
/// without an answer from a human, given in `questions`, a criterion that
/// does not apply among such cases; `failed` where the work could not be
/// done.
//
// The variants carry no doc comment of their own, which would make the
// schema a `oneOf` of constants in place of one `enum`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Success,
    NeedsHuman,
    Failed,
}

/// Whether a criterion holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CriterionState {
    Met,
    NotMet,
}

/// One acceptance criterion of the issue and what shows that it holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CriterionResult {
    /// The id of the criterion as the issue writes it, `AC-1` for one.
    pub id: String,
    pub state: CriterionState,
    /// A test name, a `file:line`, or an explanation.
    pub evidence: String,
}

/// Work that the session found and left for another issue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FollowUp {
    pub title: String,
    pub body: String,
}

/// The result of an implementer session (10.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Implementer result (SPEC 10.5)")]
pub struct ImplementerResult {
    pub status: Status,
    /// One paragraph on what was done.
    pub summary: String,
    /// The subject of the commit that the host makes of the work: one line
    /// of at most 72 characters.
    pub commit_subject: String,
    /// With `success`, one entry for each acceptance criterion of the issue
    /// and for no other.
    pub criteria: Vec<CriterionResult>,
    /// The questions for a human, only with `needs_human`.
    pub questions: Vec<String>,
    pub follow_ups: Vec<FollowUp>,
    /// The handoff for the next session, which the host writes to
    /// `progress.md`.
    pub notes: String,
}

/// The JSON Schema of the result, as the invocation of AG-1 is given it
/// (`--json-schema`), with every subschema inline. It is of draft-07, the
/// draft that the agent CLI reads the flag as: it refuses a schema that
/// names draft 2020-12 before a session starts (10.5).
#[must_use]
pub fn result_schema() -> serde_json::Value {
    let schema = SchemaSettings::draft07()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<ImplementerResult>();
    schema.to_value()
}

/// Why a result is refused. Each is an agent failure (8.6), and its text is
/// the failure summary of the handoff (ORCH-10).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResultError {
    /// The result does not have the shape of the schema.
    #[error("the result does not match its schema: {0}")]
    Schema(String),
    /// A result with `success` holds a criterion `not_met` that is not
    /// verified by hand.
    #[error("the status is `success`, and criterion {id} is `not_met`")]
    NotMet { id: String },
    /// A result with `success` leaves out a criterion of the issue.
    #[error("the status is `success`, and the criteria leave out {id}")]
    MissingId { id: String },
    /// A result with `success` names a criterion twice.
    #[error("the status is `success`, and the criteria name {id} twice")]
    RepeatedId { id: String },
    /// A result with `success` names a criterion that the issue does not
    /// have.
    #[error("the status is `success`, and the issue has no criterion {id}")]
    UnknownId { id: String },
    /// A result whose status is not `needs_human` holds questions.
    #[error("the result holds questions, and its status is not `needs_human`")]
    QuestionsWithoutNeedsHuman,
}

/// The result of a session, read from the `structured_output` of its final
/// message (AG-6), checked against the schema and against the criteria that
/// the host read from the snapshot (10.5, WI-3). The host takes neither an
/// id nor a method from the result.
///
/// # Errors
///
/// The first rule that the result breaks.
pub fn check_result(
    value: &serde_json::Value,
    criteria: &[Criterion<'_>],
) -> Result<ImplementerResult, ResultError> {
    let result = ImplementerResult::deserialize(value)
        .map_err(|error| ResultError::Schema(error.to_string()))?;
    if result.status != Status::NeedsHuman && !result.questions.is_empty() {
        return Err(ResultError::QuestionsWithoutNeedsHuman);
    }
    if result.status == Status::Success {
        check_criteria(&result.criteria, criteria)?;
    }
    Ok(result)
}

/// The rules of 10.5 for a result with `success`: one entry for each id of
/// the issue and for no other, and no criterion `not_met` but a `manual`
/// one.
fn check_criteria(
    entries: &[CriterionResult],
    criteria: &[Criterion<'_>],
) -> Result<(), ResultError> {
    let mut seen = BTreeSet::new();
    for entry in entries {
        let Some(criterion) = criteria
            .iter()
            .find(|criterion| criterion.written_id() == entry.id)
        else {
            return Err(ResultError::UnknownId {
                id: entry.id.clone(),
            });
        };
        if !seen.insert(criterion.id) {
            return Err(ResultError::RepeatedId {
                id: entry.id.clone(),
            });
        }
        if entry.state == CriterionState::NotMet && criterion.method != Method::Manual {
            return Err(ResultError::NotMet {
                id: entry.id.clone(),
            });
        }
    }
    match criteria
        .iter()
        .find(|criterion| !seen.contains(&criterion.id))
    {
        Some(criterion) => Err(ResultError::MissingId {
            id: criterion.written_id(),
        }),
        None => Ok(()),
    }
}
