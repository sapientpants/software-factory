//! A text on its way to GitHub: the one way that every written text takes
//! (SEC-13, GH-5a).
//!
//! A [`Text`] is made of parts. The host's own parts are sent as they are;
//! the others hold text that an agent, an issue, a review or a log chose,
//! and pass through the encoder of `factory_core::outbound`. Before anything
//! is encoded, each part is searched for the values of the literal-token
//! scan as it stands: a part of the host's as it is sent, and a part that
//! the encoder changes as it was before the encoder changed it and before a
//! cap cut it. A text of which any part has a hit is not written, and the
//! error names the surface that it was for and never the value.
//!
//! The write calls of [`crate::app::App`] take a [`Text`] and no string, so
//! that no write goes around the search or the encoder.

use std::fmt;

use factory_core::engine::FactoryCheck;
use factory_core::literal_scan::Scan;
use factory_core::outbound::{fence, neutralise};

use crate::gateway::Error;

/// What a text is written to: the place that the report of a hit names
/// (SEC-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The body of a comment on the issue `number`.
    IssueComment {
        /// The number of the issue.
        number: u64,
    },
    /// The body of the status comment on the issue `number` (5.4).
    StatusComment {
        /// The number of the issue.
        number: u64,
    },
    /// The title of the pull request of the work branch.
    PullRequestTitle,
    /// The body of the pull request of the work branch.
    PullRequestBody,
    /// The output of a factory check run, its title and its summary (5.5).
    CheckRun(FactoryCheck),
    /// The title of the follow-up issue `index` of the run (6.5).
    FollowUpTitle {
        /// The index of its marker (8.5).
        index: usize,
    },
    /// The body of the follow-up issue `index` of the run (6.5).
    FollowUpBody {
        /// The index of its marker (8.5).
        index: usize,
    },
    /// The body of the dashboard issue of a repository (15.5).
    Dashboard,
}

impl fmt::Display for Surface {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IssueComment { number } => write!(formatter, "a comment on issue {number}"),
            Self::StatusComment { number } => {
                write!(formatter, "the status comment on issue {number}")
            }
            Self::PullRequestTitle => formatter.write_str("the title of the pull request"),
            Self::PullRequestBody => formatter.write_str("the body of the pull request"),
            Self::CheckRun(check) => {
                write!(formatter, "the output of the check run `{}`", check.name())
            }
            Self::FollowUpTitle { index } => {
                write!(formatter, "the title of follow-up issue {index}")
            }
            Self::FollowUpBody { index } => {
                write!(formatter, "the body of follow-up issue {index}")
            }
            Self::Dashboard => formatter.write_str("the body of the dashboard issue"),
        }
    }
}

/// One part of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// The host's own text, sent as it is.
    Host(String),
    /// Text that the encoder fences and neutralises, capped at `cap` bytes
    /// with its fence (GH-5a).
    Fenced { text: String, cap: usize },
    /// Text that the encoder neutralises and does not fence, as in a
    /// sub-issue body (PLAN-5).
    Neutralised(String),
}

/// A text for GitHub, of parts in the order that they are written.
#[derive(Clone, PartialEq, Eq)]
pub struct Text {
    parts: Vec<Part>,
}

impl fmt::Debug for Text {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A text may hold a value of the scan until it was searched.
        formatter
            .debug_struct("Text")
            .field("parts", &self.parts.len())
            .finish()
    }
}

impl Text {
    /// A text that starts with `host`, the host's own text: agent text never
    /// starts a body (GH-5a). A `host` that is empty is refused when the
    /// text is written.
    #[must_use]
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            parts: vec![Part::Host(host.into())],
        }
    }

    /// The text with `host`, the host's own text, after it.
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.parts.push(Part::Host(host.into()));
        self
    }

    /// The text with `text` after it, fenced, neutralised and capped at
    /// `cap` bytes with its fence (GH-5a).
    #[must_use]
    pub fn fenced(mut self, text: impl Into<String>, cap: usize) -> Self {
        self.parts.push(Part::Fenced {
            text: text.into(),
            cap,
        });
        self
    }

    /// The text with `text` after it, neutralised and not fenced (PLAN-5).
    #[must_use]
    pub fn neutralised(mut self, text: impl Into<String>) -> Self {
        self.parts.push(Part::Neutralised(text.into()));
        self
    }

    /// The text as it is sent to `surface`: each part searched with `scan`
    /// first, and then encoded.
    ///
    /// # Errors
    ///
    /// [`Error::Credential`] where a part holds a value of `scan`, and
    /// [`Error::Invalid`] where the text starts with no text of the host's.
    pub fn written(&self, scan: &Scan, surface: Surface) -> Result<String, Error> {
        let starts = matches!(self.parts.first(), Some(Part::Host(host)) if !host.is_empty());
        if !starts {
            return Err(Error::Invalid(format!(
                "the text for {surface} starts with no text of the host's, and agent text \
                 never starts a body (GH-5a)"
            )));
        }
        let hit = self.parts.iter().any(|part| {
            let searched = match part {
                Part::Host(text) | Part::Fenced { text, .. } | Part::Neutralised(text) => text,
            };
            !scan.search(searched.as_bytes()).is_empty()
        });
        if hit {
            return Err(Error::Credential { surface });
        }
        Ok(self
            .parts
            .iter()
            .map(|part| match part {
                Part::Host(text) => text.clone(),
                Part::Fenced { text, cap } => fence(text, *cap).text,
                Part::Neutralised(text) => neutralise(text),
            })
            .collect())
    }
}
