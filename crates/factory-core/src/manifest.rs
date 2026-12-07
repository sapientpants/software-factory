//! The criterion evaluation of the evidence manifest (SPEC 11.6), a pure
//! function: the criteria that the host read from the snapshot (WI-3) and
//! the implementer's result in, the result of each criterion out.
//!
//! The reviewer's `satisfied` joins the evaluation with the `review` stage
//! (M2, 22). Until then a criterion passes on the implementer's state alone.

use crate::implementer::{CriterionResult, CriterionState};
use crate::issue::{Criterion, Method};

/// What the evaluation gives a criterion (11.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evaluation {
    /// A criterion whose method is not `manual`, which the implementer
    /// stated `met`.
    Passed,
    /// One that the implementer stated `not_met`.
    NotMet,
    /// One for which the result holds no entry.
    NoResult,
    /// A criterion whose method is `manual`, which the gates leave out.
    Manual,
}

impl Evaluation {
    /// The result in the host's words, as a cell of the table of VAL-14b.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::NotMet => "not met",
            Self::NoResult => "no result",
            Self::Manual => "manual, for the human reviewer",
        }
    }
}

/// One criterion with its evaluation and the implementer's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evaluated<'a> {
    pub criterion: Criterion<'a>,
    pub evaluation: Evaluation,
    /// The implementer's evidence, where its result holds an entry for the
    /// criterion.
    pub evidence: Option<&'a str>,
}

/// Each of `criteria`, in the order written, with its evaluation against
/// `results`, the criteria of the implementer's result (10.5). An entry is
/// found by the id as a line writes it; one whose id the issue does not
/// have is not read, since the ids are the issue's (10.5).
#[must_use]
pub fn evaluate<'a>(
    criteria: &[Criterion<'a>],
    results: &'a [CriterionResult],
) -> Vec<Evaluated<'a>> {
    criteria
        .iter()
        .map(|criterion| {
            let id = criterion.written_id();
            let result = results.iter().find(|result| result.id == id);
            let evaluation = match (criterion.method, result.map(|result| result.state)) {
                (Method::Manual, _) => Evaluation::Manual,
                (_, Some(CriterionState::Met)) => Evaluation::Passed,
                (_, Some(CriterionState::NotMet)) => Evaluation::NotMet,
                (_, None) => Evaluation::NoResult,
            };
            Evaluated {
                criterion: *criterion,
                evaluation,
                evidence: result.map(|result| result.evidence.as_str()),
            }
        })
        .collect()
}

/// Whether the criteria let the pull request be marked ready (VAL-14):
/// every criterion that is not `manual` passed.
#[must_use]
pub fn passes(evaluated: &[Evaluated<'_>]) -> bool {
    evaluated
        .iter()
        .all(|one| matches!(one.evaluation, Evaluation::Passed | Evaluation::Manual))
}
