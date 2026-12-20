//! The criterion evaluation of the evidence manifest (SPEC 11.6), a pure
//! function: the criteria that the host read from the snapshot (WI-3), the
//! implementer's result and, where `review` ran for the head, the
//! reviewer's criteria in, the result of each criterion out. A criterion
//! that is not `manual` passes where the implementer stated it `met` and,
//! where `review` ran, the reviewer found it `satisfied`; a head for which
//! `review` did not run is evaluated on the implementer's state alone.

use crate::implementer::{CriterionResult, CriterionState};
use crate::issue::{Criterion, Method};
use crate::reviewer::CriterionVerdict;

/// What the evaluation gives a criterion (11.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evaluation {
    /// A criterion whose method is not `manual`, which the implementer
    /// stated `met`.
    Passed,
    /// One that the implementer stated `not_met`.
    NotMet,
    /// One that the implementer stated `met` and the reviewer did not find
    /// `satisfied` (11.5).
    NotSatisfied,
    /// One for which the implementer's result, or the reviewer's where
    /// `review` ran, holds no entry.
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
            Self::NotSatisfied => "not satisfied, said the reviewer",
            Self::NoResult => "no result",
            Self::Manual => "manual, for the human reviewer",
        }
    }
}

/// One criterion with its evaluation, the implementer's evidence and the
/// reviewer's entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evaluated<'a> {
    pub criterion: Criterion<'a>,
    pub evaluation: Evaluation,
    /// The implementer's evidence, where its result holds an entry for the
    /// criterion.
    pub evidence: Option<&'a str>,
    /// What the reviewer said of the criterion, where `review` ran for the
    /// head and its result holds an entry for it (11.5).
    pub reviewer: Option<&'a CriterionVerdict>,
}

/// Each of `criteria`, in the order written, with its evaluation against
/// `results`, the criteria of the implementer's result (10.5), and
/// `review`, the criteria of the reviewer's result where `review` ran for
/// the head (11.5). An entry is found by the id as a line writes it; one
/// whose id the issue does not have is not read, since the ids are the
/// issue's (10.5, VAL-11a).
#[must_use]
pub fn evaluate<'a>(
    criteria: &[Criterion<'a>],
    results: &'a [CriterionResult],
    review: Option<&'a [CriterionVerdict]>,
) -> Vec<Evaluated<'a>> {
    criteria
        .iter()
        .map(|criterion| {
            let id = criterion.written_id();
            let result = results.iter().find(|result| result.id == id);
            let reviewer = review.and_then(|review| review.iter().find(|entry| entry.id == id));
            let evaluation = match (criterion.method, result.map(|result| result.state)) {
                (Method::Manual, _) => Evaluation::Manual,
                (_, Some(CriterionState::NotMet)) => Evaluation::NotMet,
                (_, None) => Evaluation::NoResult,
                (_, Some(CriterionState::Met)) => match (review, reviewer) {
                    (None, _) => Evaluation::Passed,
                    (Some(_), Some(entry)) if entry.satisfied => Evaluation::Passed,
                    (Some(_), Some(_)) => Evaluation::NotSatisfied,
                    (Some(_), None) => Evaluation::NoResult,
                },
            };
            Evaluated {
                criterion: *criterion,
                evaluation,
                evidence: result.map(|result| result.evidence.as_str()),
                reviewer,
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
