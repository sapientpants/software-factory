//! The section parser of SPEC WI-1 and WI-1a.
//!
//! The parser is a rule over lines and not a Markdown parser, as the sketch
//! of probe P-4 was: it knows a level-3 ATX heading and a fenced code block,
//! and nothing else of Markdown. It reads the body after the sanitisation of
//! SEC-4, and each text it returns is a slice of that body.

use super::BLANK;

/// The six sections of the issue form, in the form's order (6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SectionName {
    Outcome,
    SpecRefs,
    Context,
    AcceptanceCriteria,
    OutOfScope,
    StopConditions,
}

impl SectionName {
    /// Every name, in the form's order.
    pub const ALL: [Self; 6] = [
        Self::Outcome,
        Self::SpecRefs,
        Self::Context,
        Self::AcceptanceCriteria,
        Self::OutOfScope,
        Self::StopConditions,
    ];

    /// The heading text, as the form writes it.
    #[must_use]
    pub const fn heading(self) -> &'static str {
        match self {
            Self::Outcome => "Outcome",
            Self::SpecRefs => "Spec refs",
            Self::Context => "Context",
            Self::AcceptanceCriteria => "Acceptance criteria",
            Self::OutOfScope => "Out of scope",
            Self::StopConditions => "Stop conditions",
        }
    }

    /// The name whose heading text this is, compared without regard to case.
    fn of_heading(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|name| name.heading().eq_ignore_ascii_case(text))
    }
}

/// The text that the form writes for a field left empty (6.2).
pub const NO_RESPONSE: &str = "_No response_";

/// One section of a body (WI-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section<'a> {
    pub name: SectionName,
    /// What lies between the heading and the next section's heading, or the
    /// end of the body, without the lines at either end that hold nothing
    /// but white space. Its line endings are those of the body.
    pub text: &'a str,
}

impl Section<'_> {
    /// Whether the section is empty: its text is empty, or is
    /// `_No response_` and white space only (WI-1).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let text = self.text.trim();
        text.is_empty() || text == NO_RESPONSE
    }
}

/// A body in which a name starts more than one section (WI-1a). No section
/// of such a body is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeated {
    /// Each name that repeats, in the order of its first section, with the
    /// number of sections that it starts.
    pub names: Vec<(SectionName, usize)>,
}

/// The sections of a body in which no name repeats: at most one of each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sections<'a>(Vec<Section<'a>>);

impl<'a> Sections<'a> {
    /// The section of that name, where the body has one.
    #[must_use]
    pub fn get(&self, name: SectionName) -> Option<&Section<'a>> {
        self.0.iter().find(|section| section.name == name)
    }
}

/// Every section of the body, in the body's order, a repeated name as often
/// as it starts a section. [`parse`] is what the factory uses; this is for
/// what reports a body of WI-1a.
#[must_use]
pub fn sections(body: &str) -> Vec<Section<'_>> {
    let lines = lines(body);
    let mut starts: Vec<(usize, SectionName)> = Vec::new();
    let mut open: Option<Fence> = None;
    for (index, line) in lines.iter().enumerate() {
        let line = &body[line.start..line.end];
        if let Some(fence) = open {
            if fence.is_closed_by(line) {
                open = None;
            }
            continue;
        }
        open = Fence::opened_by(line);
        if open.is_some() {
            continue;
        }
        if let Some(name) = heading_text(line).and_then(SectionName::of_heading) {
            starts.push((index, name));
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &(index, name))| {
            let end = starts.get(k + 1).map_or(lines.len(), |&(next, _)| next);
            Section {
                name,
                text: trimmed(body, &lines[index + 1..end]),
            }
        })
        .collect()
}

/// The sections of the body, or the names that start more than one section
/// (WI-1a).
///
/// # Errors
///
/// [`Repeated`] where a name starts more than one section.
pub fn parse(body: &str) -> Result<Sections<'_>, Repeated> {
    let all = sections(body);
    let mut names: Vec<(SectionName, usize)> = Vec::new();
    for section in &all {
        match names.iter_mut().find(|(name, _)| *name == section.name) {
            Some((_, count)) => *count += 1,
            None => names.push((section.name, 1)),
        }
    }
    names.retain(|&(_, count)| count > 1);
    if names.is_empty() {
        Ok(Sections(all))
    } else {
        Err(Repeated { names })
    }
}

/// One line of a body: its bytes are `start..end`, without its line ending,
/// which is a line feed with or without a carriage return before it.
#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
}

fn lines(body: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    for piece in body.split_inclusive('\n') {
        let content = piece
            .strip_suffix('\n')
            .map_or(piece, |line| line.strip_suffix('\r').unwrap_or(line));
        lines.push(Line {
            start,
            end: start + content.len(),
        });
        start += piece.len();
    }
    lines
}

/// The text of the slice of lines, without the lines at either end that
/// hold nothing but white space, from the start of the first line that is
/// left to the end of the last, without its line ending.
fn trimmed<'a>(body: &'a str, lines: &[Line]) -> &'a str {
    let blank = |line: &&Line| body[line.start..line.end].trim().is_empty();
    match (
        lines.iter().find(|line| !blank(line)),
        lines.iter().rfind(|line| !blank(line)),
    ) {
        (Some(first), Some(last)) => &body[first.start..last.end],
        _ => "",
    }
}

/// The fence of a fenced code block, as CommonMark has it: a run of at least
/// three backticks or three tildes after up to three spaces. A block that
/// nothing closes runs to the end of the body.
#[derive(Debug, Clone, Copy)]
struct Fence {
    mark: char,
    length: usize,
}

impl Fence {
    /// The fence that the line opens, where it opens one. The text after a
    /// run of backticks holds no backtick.
    fn opened_by(line: &str) -> Option<Self> {
        let (fence, rest) = Self::run(line)?;
        (fence.mark == '~' || !rest.contains('`')).then_some(fence)
    }

    /// Whether the line closes the block: a run of the same mark, at least
    /// as long, with nothing but spaces and tabs after it.
    fn is_closed_by(self, line: &str) -> bool {
        Self::run(line).is_some_and(|(closing, rest)| {
            closing.mark == self.mark
                && closing.length >= self.length
                && rest.trim_matches(BLANK).is_empty()
        })
    }

    /// The run of backticks or tildes that starts the line after up to
    /// three spaces, where it is three long at least, and what follows it.
    fn run(line: &str) -> Option<(Self, &str)> {
        let text = line.trim_start_matches(' ');
        if line.len() - text.len() > 3 {
            return None;
        }
        let mark = text
            .chars()
            .next()
            .filter(|&mark| mark == '`' || mark == '~')?;
        let rest = text.trim_start_matches(mark);
        let length = text.len() - rest.len();
        (length >= 3).then_some((Self { mark, length }, rest))
    }
}

/// The text of a level-3 ATX heading: up to three spaces, `###`, then the
/// end of the line or a space or a tab and the text, with a closing run of
/// `#` after a space or a tab left out, and the spaces and tabs around it.
fn heading_text(line: &str) -> Option<&str> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = line.get(indent..)?.strip_prefix("###")?;
    if indent > 3 {
        return None;
    }
    if !(rest.is_empty() || rest.starts_with(BLANK)) {
        return None;
    }
    let text = rest.trim_matches(BLANK);
    let without_closing = text.trim_end_matches('#');
    if without_closing.is_empty() {
        return Some("");
    }
    if without_closing.ends_with(BLANK) {
        return Some(without_closing.trim_end_matches(BLANK));
    }
    Some(text)
}
