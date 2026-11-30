//! The criterion parser of SPEC WI-3: the text of the Acceptance criteria
//! section, as the section parser returns it (WI-1), in; the criteria, or
//! every line that fails, out.

use super::BLANK;

/// The verification method of a criterion (WI-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    Test,
    Property,
    Review,
    Manual,
}

impl Method {
    /// The word of the method, as a line writes it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Property => "property",
            Self::Review => "review",
            Self::Manual => "manual",
        }
    }

    fn of_word(word: &str) -> Option<Self> {
        [Self::Test, Self::Property, Self::Review, Self::Manual]
            .into_iter()
            .find(|method| method.word() == word)
    }
}

/// One acceptance criterion (WI-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Criterion<'a> {
    /// The number of the id: `AC-<id>`, from 1 to 9999.
    pub id: u16,
    pub method: Method,
    /// The rest of the line after the colon, without the spaces and tabs
    /// around it.
    pub statement: &'a str,
}

impl Criterion<'_> {
    /// The id as a line writes it: `AC-` and the number.
    #[must_use]
    pub fn written_id(&self) -> String {
        format!("AC-{}", self.id)
    }
}

/// What is wrong with the number of an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdFault {
    /// No digit follows `AC-`, or a character other than a space, a tab or
    /// `(` follows the digits.
    NoNumber,
    /// The number starts with a zero and is not zero.
    LeadingZero,
    /// The number is zero or is larger than 9999.
    OutOfRange,
}

/// Why a line of the section is no criterion (WI-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The line starts with a space or a tab.
    Indented,
    /// The line is an item of a numbered list.
    NumberedItem,
    /// The line holds a task box.
    TaskBox,
    /// The line is the fence of a fenced code block.
    Fence,
    /// An id stands on the line, but not where a criterion has it, or not
    /// as `AC-` in capitals.
    IdNotAtItsPlace,
    /// The id is at its place, and its number is wrong.
    Id(IdFault),
    /// No method in parentheses follows the id, a colon among what does.
    NoMethod,
    /// The word in the parentheses is none of the four methods.
    UnknownMethod,
    /// No colon follows the method.
    NoColon,
    /// Nothing but white space follows the colon.
    NoStatement,
    /// The id stood on an earlier line of the section, whose number this is.
    RepeatedId { first: usize },
    /// The line is of no form above: prose, for one.
    NotACriterion,
}

/// A line of the section that is no criterion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailedLine {
    /// The number of the line in the section, from 1.
    pub number: usize,
    pub reason: Reason,
}

/// A section that fails WI-3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    /// Every line that is no criterion, in the order written.
    pub lines: Vec<FailedLine>,
    /// Whether the section holds no criterion.
    pub no_criterion: bool,
}

/// The criteria of the section in the order written, or every line that
/// fails WI-3.
///
/// A line ends at a line feed, and a carriage return before it is part of
/// the line ending. A line of nothing but white space is passed over.
///
/// # Errors
///
/// [`Failed`] where a line that holds a character other than white space is
/// no criterion, where an id stands twice, or where the section holds no
/// criterion.
pub fn criteria(section: &str) -> Result<Vec<Criterion<'_>>, Failed> {
    let mut read: Vec<(usize, Criterion<'_>)> = Vec::new();
    let mut lines = Vec::new();
    for (index, line) in section.split('\n').enumerate() {
        let number = index + 1;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            continue;
        }
        match criterion(line) {
            Ok(criterion) => match read.iter().find(|(_, other)| other.id == criterion.id) {
                Some(&(first, _)) => lines.push(FailedLine {
                    number,
                    reason: Reason::RepeatedId { first },
                }),
                None => read.push((number, criterion)),
            },
            Err(reason) => lines.push(FailedLine { number, reason }),
        }
    }
    if lines.is_empty() && !read.is_empty() {
        Ok(read.into_iter().map(|(_, criterion)| criterion).collect())
    } else {
        Err(Failed {
            lines,
            no_criterion: read.is_empty(),
        })
    }
}

/// The criterion of one line that holds a character other than white space.
fn criterion(line: &str) -> Result<Criterion<'_>, Reason> {
    if line.starts_with(BLANK) {
        return Err(Reason::Indented);
    }
    if is_numbered_item(line) {
        return Err(Reason::NumberedItem);
    }
    let rest = without_bullet(line);
    if ["[ ]", "[x]", "[X]"]
        .iter()
        .any(|box_| rest.starts_with(box_))
    {
        return Err(Reason::TaskBox);
    }
    let Some(rest) = rest.strip_prefix("AC-") else {
        return Err(if is_fence(line) {
            Reason::Fence
        } else if line.to_ascii_uppercase().contains("AC-") {
            Reason::IdNotAtItsPlace
        } else {
            Reason::NotACriterion
        });
    };
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, rest) = rest.split_at(digits);
    if !number.is_empty() && rest.starts_with(':') {
        return Err(Reason::NoMethod);
    }
    if number.is_empty() || !(rest.is_empty() || rest.starts_with([' ', '\t', '('])) {
        return Err(Reason::Id(IdFault::NoNumber));
    }
    if number.len() > 1 && number.starts_with('0') {
        return Err(Reason::Id(IdFault::LeadingZero));
    }
    let id = number
        .parse::<u16>()
        .ok()
        .filter(|id| (1..=9999).contains(id))
        .ok_or(Reason::Id(IdFault::OutOfRange))?;
    let rest = rest.trim_start_matches(BLANK);
    let (word, rest) = rest
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .ok_or(Reason::NoMethod)?;
    let method = Method::of_word(word).ok_or(Reason::UnknownMethod)?;
    let statement = rest
        .trim_start_matches(BLANK)
        .strip_prefix(':')
        .ok_or(Reason::NoColon)?
        .trim_matches(BLANK);
    if statement.trim().is_empty() {
        return Err(Reason::NoStatement);
    }
    Ok(Criterion {
        id,
        method,
        statement,
    })
}

/// The line without its bullet, where it starts with one: `-`, `*` or `+`
/// and at least one space or tab.
fn without_bullet(line: &str) -> &str {
    line.strip_prefix(['-', '*', '+'])
        .filter(|rest| rest.starts_with(BLANK))
        .map_or(line, |rest| rest.trim_start_matches(BLANK))
}

/// Whether the line starts as an item of a numbered list: digits, `.` or
/// `)`, then a space, a tab or the end of the line.
fn is_numbered_item(line: &str) -> bool {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < line.len()
        && rest
            .strip_prefix(['.', ')'])
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(BLANK))
}

/// Whether the line, which is not indented, is the fence of a fenced code
/// block: three backticks or three tildes at least.
fn is_fence(line: &str) -> bool {
    ["```", "~~~"].iter().any(|fence| line.starts_with(fence))
}
