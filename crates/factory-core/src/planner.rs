//! What a planner session is given and what it returns (SPEC 10.2, 10.4,
//! 10.5), and what the host makes of it, as pure functions: the role
//! prompt, the result with its schema and the rule of 10.5 on `issues`, and
//! whether the stage runs at all (7.3, CFG-1).
//!
//! The planner's input is laid out by [`crate::input`] for
//! [`crate::role::Role::Planner`]: the role prompt and the instruction set
//! in the system prompt file, the task block, no handoff block, and the
//! close-out protocol of a read-only role (AG-23). The schema is generated
//! from [`PlannerResult`], and a result is read into that same type, as the
//! implementer's is (10.5). The host writes `handoff/plan.md` from
//! `plan_markdown`; the planner writes no file.

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};

use crate::policy::PlanStage;
use crate::readiness::Tier;

/// The path of the planner's role prompt at the policy commit, which takes
/// the place of the built-in one where the policy has it (10.4).
pub const PROMPT_PATH: &str = ".factory/prompts/plan.md";

/// The built-in role prompt of the planner, which says what AG-21 asks of
/// a role that is given the repository instructions.
pub const BUILT_IN_ROLE_PROMPT: &str = include_str!("../prompts/plan.md");

/// The bytes of `plan_markdown` at most (10.5).
pub const PLAN_BYTES: usize = 32_768; // 32 KiB

/// The role prompt: the prompt file of the policy commit, where the policy
/// has one, and the built-in one otherwise (10.4).
#[must_use]
pub fn role_prompt(policy_file: Option<&str>) -> &str {
    policy_file.unwrap_or(BUILT_IN_ROLE_PROMPT)
}

/// How the session ended its work: `success` with a plan; `needs_human`
/// where the issue cannot be planned without an answer from a human, given
/// in `questions`; `failed` where it cannot be planned.
//
// The variants carry no doc comment of their own, which would make the
// schema a `oneOf` of constants in place of one `enum`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Success,
    NeedsHuman,
    Failed,
}

/// The risk that a proposed issue is to carry (PLAN-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

/// An issue that the plan of a tier 2 parent proposes (7.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposedIssue {
    /// The key that `blocked_by` names it by, `S1` for one.
    pub key: String,
    pub title: String,
    pub body: String,
    pub risk: Risk,
    /// The keys of the proposed issues that block it.
    pub blocked_by: Vec<String>,
    /// Whether it is the spec-delta issue (6.3).
    pub spec_delta: bool,
}

/// The result of a planner session (10.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Planner result (SPEC 10.5)")]
pub struct PlannerResult {
    pub status: Status,
    /// One paragraph on the plan.
    pub summary: String,
    /// The plan, at most 32 KiB, which the host writes to
    /// `handoff/plan.md`: the approach, the files, the test strategy, the
    /// risks and the questions that remain.
    pub plan_markdown: String,
    pub questions: Vec<String>,
    /// The proposed issues: required for tier 2, and empty otherwise.
    pub issues: Vec<ProposedIssue>,
}

/// The JSON Schema of the result, as the invocation of AG-1 is given it,
/// with every subschema inline, of draft-07 (10.5).
#[must_use]
pub fn result_schema() -> serde_json::Value {
    let schema = SchemaSettings::draft07()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<PlannerResult>();
    schema.to_value()
}

/// Why a result is refused. Each is a result that the schema rejects, an
/// agent failure (8.6).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResultError {
    /// The result does not have the shape of the schema.
    #[error("the result does not match its schema: {0}")]
    Schema(String),
    /// The issue is not of tier 2, and the result proposes issues.
    #[error("the result proposes issues, and the issue is not of tier 2 (10.5)")]
    IssuesOutsideTierTwo,
    /// The issue is of tier 2, and the plan proposes no issue.
    #[error("the status is `success`, and the result proposes no issue for tier 2 (10.5)")]
    NoIssuesInTierTwo,
    /// `plan_markdown` is over [`PLAN_BYTES`].
    #[error("the plan has {bytes} bytes, over the {PLAN_BYTES} of 10.5")]
    PlanTooLong { bytes: usize },
}

/// The result of a session, read from the `structured_output` of its final
/// message (AG-6), checked against the schema and against the rule of 10.5
/// on `issues` for an issue of `tier`, as the claim recorded it (6.1):
/// required for tier 2 and forbidden otherwise. A result that does not
/// succeed proposes nothing that the host reads, so for tier 2 it may hold
/// none.
///
/// # Errors
///
/// The first rule that the result breaks.
pub fn check_result(value: &serde_json::Value, tier: Tier) -> Result<PlannerResult, ResultError> {
    let result = PlannerResult::deserialize(value)
        .map_err(|error| ResultError::Schema(error.to_string()))?;
    if tier == Tier::Two {
        if result.status == Status::Success && result.issues.is_empty() {
            return Err(ResultError::NoIssuesInTierTwo);
        }
    } else if !result.issues.is_empty() {
        return Err(ResultError::IssuesOutsideTierTwo);
    }
    let bytes = result.plan_markdown.len();
    if bytes > PLAN_BYTES {
        return Err(ResultError::PlanTooLong { bytes });
    }
    Ok(result)
}

/// Why `plan` does not run for a run (7.3, CFG-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The issue is of tier 0, for which the stage is skipped (7.3).
    TierZero,
    /// The policy turns the stage off, `[stages] plan = false`, and the
    /// issue is of tier 1 with no plan gate, where a policy may (CFG-1).
    Policy,
}

impl Skip {
    /// Whether `plan` is skipped for an issue of `tier`, where `gated` says
    /// whether the plan gate of 7.4 applies to it and the policy at the
    /// run's policy commit holds `policy` as `[stages] plan`. A policy that
    /// leaves the key out plans as `"auto"` does (16.2): by the tier, and
    /// for every issue of tier 1 or 2. A policy's `false` skips the stage
    /// for tier 1 where the plan gate does not apply, and never for tier 2,
    /// whose parent pipeline is its plan (CFG-1, 7.4).
    #[must_use]
    pub fn of(tier: Tier, gated: bool, policy: Option<PlanStage>) -> Option<Self> {
        match tier {
            Tier::Zero => Some(Self::TierZero),
            Tier::One if policy == Some(PlanStage::Off) && !gated => Some(Self::Policy),
            Tier::One | Tier::Two => None,
        }
    }
}
