//! The body of an issue (SPEC 6.2) and what the claim holds it to (WI-4):
//! the section parser (WI-1, WI-1a), the criterion parser (WI-3), the title
//! of a pull request (9.4) and the rules of the claim, each a pure function.
//!
//! What 6.4 leaves to M3 is not here: the sections that a tier requires,
//! the spec refs, the clarification marker of WI-2, the label and the
//! comment of a lint failure, and `sf issue lint`.

mod claim;
mod criterion;
mod section;

/// The white space that a line of WI-1 and WI-3 may hold around its parts.
const BLANK: [char; 2] = [' ', '\t'];

pub use claim::{BODY_CAP, ClaimRule, Claimable, claim_rules, pull_request_title};
pub use criterion::{Criterion, Failed, FailedLine, IdFault, Method, Reason, criteria};
pub use section::{NO_RESPONSE, Repeated, Section, SectionName, Sections, parse, sections};
