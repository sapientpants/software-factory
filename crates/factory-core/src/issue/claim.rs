//! The title that the host generates for a pull request (SPEC 9.4), and the
//! rules that the claim holds an issue to before the readiness lint is
//! enforced (WI-4).

use super::criterion::{Criterion, Failed, criteria};
use super::section::{Repeated, SectionName, Sections, parse};
use crate::outbound::{skip_token, without_references};

/// The cap of the body, in bytes of UTF-8 after the sanitisation of SEC-4:
/// 32 KiB *(tunable)*. A body is within it when it is no larger.
pub const BODY_CAP: usize = 32 * 1024;

/// The title of a pull request, which the host generates from the issue
/// title after the sanitisation of SEC-4: the title with every reference of
/// GH-5a removed (9.4). No skip token is removed (D-45).
#[must_use]
pub fn pull_request_title(sanitised_title: &str) -> String {
    without_references(sanitised_title)
}

/// A rule of WI-4 that an issue fails, with what broke it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimRule {
    /// The generated title is not fit for a pull request (9.4): it holds a
    /// skip token, or nothing but white space, where `skip_token` is none.
    TitleNotFit {
        title: String,
        skip_token: Option<&'static str>,
    },
    /// The body is larger than [`BODY_CAP`] (SEC-4).
    BodyTooLarge { bytes: usize },
    /// A name starts more than one section (WI-1a). The rules of the
    /// sections are not read for such a body.
    RepeatedNames(Repeated),
    /// The body has no Outcome section (WI-1).
    NoOutcome,
    /// The Outcome section is empty (WI-1).
    EmptyOutcome,
    /// The body has no Acceptance criteria section.
    NoAcceptanceCriteria,
    /// The Acceptance criteria section fails WI-3. An empty section holds
    /// no criterion and names no line.
    Criteria(Failed),
}

/// An issue that holds to every rule of WI-4, with what the stages of M1
/// read of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimable<'a> {
    /// The title of the pull request (9.4).
    pub title: String,
    /// The text of the Outcome section.
    pub outcome: &'a str,
    /// The criteria of the Acceptance criteria section, in the order
    /// written (WI-3).
    pub criteria: Vec<Criterion<'a>>,
    /// Every section of the body.
    pub sections: Sections<'a>,
}

/// The rules of WI-4 over the title and the body after the sanitisation of
/// SEC-4.
///
/// # Errors
///
/// Every rule that the issue fails, in the order of the table of WI-4, and
/// not the first alone.
pub fn claim_rules<'a>(
    sanitised_title: &str,
    sanitised_body: &'a str,
) -> Result<Claimable<'a>, Vec<ClaimRule>> {
    let mut failed = Vec::new();

    let title = pull_request_title(sanitised_title);
    let token = skip_token(&title);
    if token.is_some() || title.trim().is_empty() {
        failed.push(ClaimRule::TitleNotFit {
            title: title.clone(),
            skip_token: token,
        });
    }

    if sanitised_body.len() > BODY_CAP {
        failed.push(ClaimRule::BodyTooLarge {
            bytes: sanitised_body.len(),
        });
    }

    let sections = match parse(sanitised_body) {
        Ok(sections) => sections,
        Err(repeated) => {
            failed.push(ClaimRule::RepeatedNames(repeated));
            return Err(failed);
        }
    };

    let outcome = match sections.get(SectionName::Outcome) {
        None => {
            failed.push(ClaimRule::NoOutcome);
            None
        }
        Some(section) if section.is_empty() => {
            failed.push(ClaimRule::EmptyOutcome);
            None
        }
        Some(section) => Some(section.text),
    };

    let read = match sections.get(SectionName::AcceptanceCriteria) {
        None => {
            failed.push(ClaimRule::NoAcceptanceCriteria);
            None
        }
        Some(section) if section.is_empty() => {
            failed.push(ClaimRule::Criteria(Failed {
                lines: Vec::new(),
                no_criterion: true,
            }));
            None
        }
        Some(section) => criteria(section.text)
            .map_err(|criteria| failed.push(ClaimRule::Criteria(criteria)))
            .ok(),
    };

    match (outcome, read) {
        (Some(outcome), Some(criteria)) if failed.is_empty() => Ok(Claimable {
            title,
            outcome,
            criteria,
            sections,
        }),
        _ => Err(failed),
    }
}
