//! Rule 3 of 5.3, as GH-23 has the dispatch read it: the line of the
//! fallback read from a body, and which of the blockers read hold an issue
//! back. A part of `owner/name` that is `.` or `..` is no name of GitHub's,
//! and a reference with one is of another form.

use std::fmt;

/// The words that begin the line of the fallback.
const WORDS: &str = "blocked by:";

/// An issue by its repository, `owner/name`, and its number.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IssueRef {
    pub repository: String,
    pub number: u64,
}

impl IssueRef {
    #[must_use]
    pub fn new(repository: &str, number: u64) -> Self {
        Self {
            repository: repository.to_owned(),
            number,
        }
    }
}

impl fmt::Display for IssueRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}#{}", self.repository, self.number)
    }
}

/// The blockers that the line of the fallback names in `body`, an issue of
/// `repository`, in the order written and once each.
#[must_use]
pub fn fallback(body: &str, repository: &str) -> Vec<IssueRef> {
    let mut named = Vec::new();
    for line in body.lines() {
        let line = line.trim_start();
        let Some(rest) = line
            .get(..WORDS.len())
            .filter(|start| start.eq_ignore_ascii_case(WORDS))
            .and_then(|_| line.get(WORDS.len()..))
        else {
            continue;
        };
        let pieces = rest.split(|part: char| {
            !(part.is_ascii_alphanumeric() || matches!(part, '#' | '/' | '.' | '-' | '_'))
        });
        for piece in pieces {
            // A full stop that ends a sentence is no part of a reference.
            let piece = piece.trim_end_matches('.');
            if let Some(reference) = reference(piece, repository)
                && !named.contains(&reference)
            {
                named.push(reference);
            }
        }
    }
    named
}

/// The issue that `piece` names, where it is `#n` or `owner/name#n`.
fn reference(piece: &str, repository: &str) -> Option<IssueRef> {
    let (prefix, number) = piece.split_once('#')?;
    // A `+`, which the parse would take, splits the line before it.
    let number: u64 = number.parse().ok().filter(|number| *number > 0)?;
    if prefix.is_empty() {
        return Some(IssueRef::new(repository, number));
    }
    let (owner, name) = prefix.split_once('/')?;
    let part = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|part| part.is_ascii_alphanumeric() || matches!(part, '.' | '-' | '_'))
    };
    let dots = |text: &str| text.chars().all(|part| part == '.');
    (part(owner) && part(name) && !dots(owner) && !dots(name))
        .then(|| IssueRef::new(prefix, number))
}

/// What the dispatch read of a blocker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Open,
    /// Closed, as completed or as not planned.
    Closed,
    /// The App may not read it: GitHub answers that there is no such issue.
    Unreadable,
}

/// The blockers of an issue, as the dispatch read them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blockers {
    /// Each blocker that a list or the line of the fallback names, once.
    pub read: Vec<(IssueRef, State)>,
    /// The open blockers that GitHub counts and no list holds: those that
    /// the App may not read (P-52).
    pub unlisted_open: u64,
}

impl Blockers {
    /// What holds the issue back, each as the log names it: an open
    /// blocker, one that the App may not read, and the count of the open
    /// blockers that no list holds. Empty where rule 3 holds.
    #[must_use]
    pub fn holding(&self) -> Vec<String> {
        let mut holding: Vec<String> = self
            .read
            .iter()
            .filter_map(|(reference, state)| match state {
                State::Open => Some(format!("{reference}, which is open")),
                State::Unreadable => Some(format!("{reference}, which the App may not read")),
                State::Closed => None,
            })
            .collect();
        match self.unlisted_open {
            0 => {}
            1 => holding.push("1 open blocker that the App may not read".to_owned()),
            count => holding.push(format!("{count} open blockers that the App may not read")),
        }
        holding
    }
}
