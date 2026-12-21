//! What a reviewer session is given and what it returns (SPEC 10.2, 10.4,
//! 11.5), and what the host makes of it, as pure functions: the role
//! prompt, the result with its schema, the gate of VAL-11, the feedback of
//! a gate that failed, and whether the stage runs at all (VAL-13).
//!
//! The schema is generated from [`ReviewerResult`], and a result is read
//! into that same type, as the implementer's is (10.5). What a schema of the
//! type cannot say, that its `criteria` hold one entry for each id of the
//! issue and for no other, [`check_result`] adds (11.5).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};

use crate::implementer::Feedback;
use crate::input::end_line;
use crate::issue::{Criterion, Method};
use crate::outbound::longest_backtick_run;
use crate::readiness::Tier;

/// The path of the reviewer's role prompt at the policy commit, which takes
/// the place of the built-in one where the policy has it (10.4).
pub const PROMPT_PATH: &str = ".factory/prompts/review.md";

/// The built-in role prompt of the reviewer. Its system prompt file holds
/// it and nothing else (AG-2a).
pub const BUILT_IN_ROLE_PROMPT: &str = include_str!("../prompts/review.md");

/// The bytes of the diff that the reviewer's prompt holds inline *(tunable)*.
/// A diff over it, a lockfile rewritten whole for example, which the size
/// budget exempts (VAL-5b), is named in the prompt and read from its file,
/// so that it cannot take the model's context.
pub const PROMPT_DIFF_BYTES: usize = 262_144; // 256 KiB

/// The diff as the reviewer's prompt holds it: whole where it is at most
/// [`PROMPT_DIFF_BYTES`], and otherwise a note that sends the reviewer to
/// `path`, where the sandbox shows it whole.
#[must_use]
pub fn prompt_diff<'a>(diff: &'a str, path: &str) -> std::borrow::Cow<'a, str> {
    if diff.len() <= PROMPT_DIFF_BYTES {
        return diff.into();
    }
    format!(
        "The diff is {} bytes, over the {PROMPT_DIFF_BYTES} that this prompt holds. Read it at \
         `{path}`, in parts, and the files that it changes in the working directory.\n",
        diff.len()
    )
    .into()
}

/// The role prompt: the prompt file of the policy commit, where the policy
/// has one, and the built-in one otherwise (10.4).
#[must_use]
pub fn role_prompt(policy_file: Option<&str>) -> &str {
    policy_file.unwrap_or(BUILT_IN_ROLE_PROMPT)
}

/// The reviewer's own verdict. The host computes the gate from the rest of
/// the result and not from this (VAL-11): it is recorded, and gates nothing.
//
// The variants carry no doc comment of their own, which would make the
// schema a `oneOf` of constants in place of one `enum`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approve,
    RequestChanges,
}

/// How sure the reviewer is of what it says of a criterion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    /// The word of the result, which the host writes beside a caption of
    /// the pull request body (VAL-14b).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// What the reviewer says of one acceptance criterion of the issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CriterionVerdict {
    /// The id of the criterion as the issue writes it, `AC-1` for one.
    pub id: String,
    /// Whether the change satisfies it.
    pub satisfied: bool,
    /// A test name, a `file:line`, or an explanation.
    pub evidence: String,
    pub confidence: Confidence,
}

/// How grave a finding is: `blocking` where the change must not be merged
/// with it, `major` where a human should look before the merge, `minor`
/// otherwise. The order of the variants is that of gravity, the gravest
/// first, which the listing of 11.6 sorts by (VAL-14d).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocking,
    Major,
    Minor,
}

impl Severity {
    /// The word of the result, which the host writes in the pull request
    /// body (11.6).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Blocking => "blocking",
            Self::Major => "major",
            Self::Minor => "minor",
        }
    }
}

/// The axis of a finding (11.5). The two are kept apart, so that a change
/// that follows every standard and does the wrong thing, or the right thing
/// against the repository's conventions, shows on each axis alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Standards,
    Spec,
}

impl Axis {
    /// The word of the result, which the host writes in the pull request
    /// body (11.6).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Standards => "standards",
            Self::Spec => "spec",
        }
    }
}

/// A defect of the change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    /// `standards` where the change departs from how the repository is to
    /// be worked on, `spec` where it departs from what the issue asks.
    pub axis: Axis,
    /// What the finding holds the change to. On the axis `standards`, the
    /// path of the file of the repository instructions that states the
    /// rule, or the name of a smell of the baseline; on the axis `spec`, the
    /// id of the criterion, or the words of the issue.
    pub cites: String,
    pub severity: Severity,
    /// The path of the file, from the root of the repository.
    pub path: String,
    /// The line of the file, or 0 where the finding is of no one line.
    pub line: u64,
    pub problem: String,
    pub suggestion: String,
}

/// The result of a reviewer session (11.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Reviewer result (SPEC 11.5)")]
pub struct ReviewerResult {
    pub verdict: Verdict,
    /// One entry for each acceptance criterion of the issue and for no
    /// other.
    pub criteria: Vec<CriterionVerdict>,
    pub findings: Vec<Finding>,
    /// Each change that the issue does not require.
    pub scope_creep: Vec<String>,
}

/// The JSON Schema of the result, as the invocation of AG-1 is given it,
/// with every subschema inline, of draft-07 (10.5).
#[must_use]
pub fn result_schema() -> serde_json::Value {
    let schema = SchemaSettings::draft07()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<ReviewerResult>();
    schema.to_value()
}

/// Why a result is refused. Each is an agent failure (8.6).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResultError {
    /// The result does not have the shape of the schema.
    #[error("the result does not match its schema: {0}")]
    Schema(String),
    /// The criteria leave out a criterion of the issue.
    #[error("the criteria leave out {id}")]
    MissingId { id: String },
    /// The criteria name a criterion twice.
    #[error("the criteria name {id} twice")]
    RepeatedId { id: String },
    /// The criteria name a criterion that the issue does not have.
    #[error("the issue has no criterion {id}")]
    UnknownId { id: String },
}

/// The result of a session, read from the `structured_output` of its final
/// message (AG-6), checked against the schema and against the criteria that
/// the host read from the snapshot (11.5, WI-3). Whatever its verdict, its
/// `criteria` hold one entry for each id of the issue and for no other: the
/// gate reads every criterion that is not `manual`, and a criterion that a
/// result leaves out could not be told from one that it satisfied.
///
/// # Errors
///
/// The first rule that the result breaks.
pub fn check_result(
    value: &serde_json::Value,
    criteria: &[Criterion<'_>],
) -> Result<ReviewerResult, ResultError> {
    let result = ReviewerResult::deserialize(value)
        .map_err(|error| ResultError::Schema(error.to_string()))?;
    let mut seen = BTreeSet::new();
    for entry in &result.criteria {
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
    }
    match criteria
        .iter()
        .find(|criterion| !seen.contains(&criterion.id))
    {
        Some(criterion) => Err(ResultError::MissingId {
            id: criterion.written_id(),
        }),
        None => Ok(result),
    }
}

/// The gate that the host computes from a result (VAL-11): what fails it.
/// It passes where nothing does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gate {
    /// The ids of the criteria that are not `manual` and that the result
    /// does not satisfy, in the order of the issue.
    pub unsatisfied: Vec<String>,
    /// The places of the `blocking` findings that count among the result's
    /// findings.
    pub blocking: Vec<usize>,
    /// The places of the `blocking` findings on the axis `standards` that
    /// cite no file of the instructions given, a smell of the baseline among
    /// them: each is a judgement call, listed for the human, and fails
    /// nothing (VAL-11).
    pub discounted: Vec<usize>,
}

impl Gate {
    /// The gate of `result`, whose criteria [`check_result`] held to
    /// `criteria`, where the session was given the instruction files whose
    /// paths are `standards` (AG-2b). A criterion verified by hand is the
    /// human's and fails nothing (11.6). A blocking finding on the axis
    /// `standards` fails the gate only where it cites one of `standards`:
    /// the host does not take the reviewer's word that a rule is the
    /// repository's, and a smell is never more than a judgement call.
    /// Version 1 of the policy has no key that forbids scope creep, so
    /// scope creep fails nothing: it is listed for the human.
    #[must_use]
    pub fn of(result: &ReviewerResult, criteria: &[Criterion<'_>], standards: &[String]) -> Self {
        let unsatisfied = criteria
            .iter()
            .filter(|criterion| criterion.method != Method::Manual)
            .map(Criterion::written_id)
            .filter(|id| {
                result
                    .criteria
                    .iter()
                    .any(|entry| entry.id == *id && !entry.satisfied)
            })
            .collect();
        let (mut blocking, mut discounted) = (Vec::new(), Vec::new());
        for (at, finding) in result.findings.iter().enumerate() {
            if finding.severity != Severity::Blocking {
                continue;
            }
            let documented = finding.axis == Axis::Spec || standards.contains(&finding.cites);
            if documented {
                blocking.push(at);
            } else {
                discounted.push(at);
            }
        }
        Self {
            unsatisfied,
            blocking,
            discounted,
        }
    }

    /// Whether the gate passes.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.unsatisfied.is_empty() && self.blocking.is_empty()
    }

    /// The feedback of a gate that failed, which the next implementer
    /// session is given (10.4): each criterion that is not satisfied with
    /// the reviewer's evidence, and each blocking finding. The reviewer's
    /// text stands in fenced blocks, as data.
    #[must_use]
    pub fn feedback(&self, result: &ReviewerResult) -> Feedback {
        let mut text = String::from(
            "The reviewer's result failed the gate that the host computes from it (VAL-11).\n",
        );
        for id in &self.unsatisfied {
            if let Some(entry) = result.criteria.iter().find(|entry| entry.id == *id) {
                let _ = write!(
                    text,
                    "\nThe reviewer found criterion {id} not satisfied, with this evidence:\n\n"
                );
                text.push_str(&fenced(&entry.evidence));
            }
        }
        for &at in &self.blocking {
            if let Some(finding) = result.findings.get(at) {
                text.push_str(
                    "\nA blocking finding, with its place, its problem and its suggestion:\n\n",
                );
                let axis = match finding.axis {
                    Axis::Standards => "standards",
                    Axis::Spec => "spec",
                };
                text.push_str(&fenced(&format!(
                    "{}:{}\n\n{}\n\nSuggestion: {}\n\nAxis: {axis}, citing: {}",
                    finding.path, finding.line, finding.problem, finding.suggestion, finding.cites
                )));
            }
        }
        Feedback::Reviewer { text }
    }
}

/// `text` in a fenced block whose fence no run of backticks in it closes.
fn fenced(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text).max(2) + 1);
    let mut block = format!("{fence}text\n{text}");
    end_line(&mut block);
    block.push_str(&fence);
    block.push('\n');
    block
}

/// Why `review` does not run for a run (VAL-13, CFG-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The operator configuration turns the stage off for the repository,
    /// for every tier: `[[repository]] review = false` (16.4).
    Operator,
    /// The policy turns it off, `[stages] review = false`, and the issue is
    /// of tier 0, the one tier for which a policy may (16.2).
    PolicyTierZero,
    /// The policy at the run's policy commit names no model for `review`.
    /// The claim refuses such an issue where the stage runs (BUD-3), so only
    /// a run claimed before that check comes here; no session can start.
    NoModel,
}

impl Skip {
    /// Whether `review` is skipped for an issue of `tier`, where the policy
    /// at the run's policy commit holds `policy` as `[stages] review` and the
    /// repository's entry of the operator configuration holds `operator` as
    /// its `review`. A policy that leaves the key out runs the stage, and a
    /// policy's `false` skips it for tier 0 alone (VAL-13, CFG-1).
    /// That a policy names no model is [`Skip::NoModel`], which the host
    /// adds where the stage would otherwise run.
    #[must_use]
    pub fn of(tier: Tier, policy: Option<bool>, operator: bool) -> Option<Self> {
        if !operator {
            Some(Self::Operator)
        } else if policy == Some(false) && tier == Tier::Zero {
            Some(Self::PolicyTierZero)
        } else {
            None
        }
    }

    /// The reason, in the host's words, which the check `factory/review`
    /// gives with `skipped` (GH-8).
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Operator => {
                "The operator configuration turns the stage `review` off for this repository \
                 (VAL-13), so no reviewer runs on this head."
            }
            Self::PolicyTierZero => {
                "The policy turns the stage `review` off, and the issue is of tier 0, the one \
                 tier for which a policy may (VAL-13, CFG-1), so no reviewer runs on this head."
            }
            Self::NoModel => {
                "The policy at the run's policy commit names no model for `review` (16.2), so \
                 no reviewer runs on this head. The run was claimed before the claim required \
                 one (BUD-3)."
            }
        }
    }
}
