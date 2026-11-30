//! The outbound encoder of SPEC GH-5a: what the host makes of text that an
//! agent, an issue, a review or a log chose before it writes the text to
//! GitHub (D-33).
//!
//! The encoder is a pure function: text in, text out, with nothing read from
//! GitHub. It neutralises mentions, references and the ends of an HTML
//! comment by inserting a zero-width space, which probe P-15 saw stop them on
//! every surface it wrote to. A backslash escape and a character reference
//! stop none of them there, so neither is used. Where a surface takes
//! Markdown it also fences the text and caps its length ([`fence`]); a
//! sub-issue body is neutralised alone (PLAN-5, [`neutralise`]).
//!
//! The forms of a reference are written here once, for the insertions and
//! for the commit subjects that capture rejects (9.4, [`has_reference`]) and
//! for the title of a pull request, from which the host removes them (9.4,
//! [`without_references`]). The skip tokens of 9.4 are
//! here beside them, for the same two texts ([`skip_token`]).

/// The character that the encoder inserts (GH-5a).
pub const ZERO_WIDTH_SPACE: char = '\u{200B}';

/// The info string of the fence, which labels its text as agent output.
pub const LABEL: &str = "agent-output";

/// What an insertion of the encoder stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stops {
    /// A reference of one of the three forms of GH-5a, which spans the
    /// bytes `start..end` of the text.
    Reference { start: usize, end: usize },
    /// Anything else: a mention, a character reference, the scheme of a
    /// link to a reference, or the start or end of an HTML comment.
    Other,
}

/// The text with the zero-width space of GH-5a inserted: after every `@`;
/// after a `#` that a digit follows; after the hyphen of `GH-<digits>` in
/// any letter case; before the number of `<owner>/<repo>/issues/<digits>` or
/// `<owner>/<repo>/pull/<digits>`, and after the colon of the scheme before
/// it; after every `&` that a `#` or an ASCII letter follows; and inside
/// every `<!--` and `-->`. A closing keyword is left as it is.
///
/// ```
/// use factory_core::outbound::neutralise;
///
/// assert_eq!(neutralise("Fixes #17"), "Fixes #\u{200B}17");
/// assert_eq!(neutralise("fix: handle empty input"), "fix: handle empty input");
/// ```
#[must_use]
pub fn neutralise(text: &str) -> String {
    let points = insertions(text);
    let mut neutralised = String::with_capacity(text.len() + points.len() * 3);
    let mut from = 0;
    for (at, _) in points {
        neutralised.push_str(&text[from..at]);
        neutralised.push(ZERO_WIDTH_SPACE);
        from = at;
    }
    neutralised.push_str(&text[from..]);
    neutralised
}

/// Whether the text holds a reference of one of the forms of GH-5a: a `#`
/// that a digit follows, `GH-<digits>` in any letter case, or the path of an
/// issue or a pull request. A mention is no reference. Capture rejects a
/// commit subject that holds one (9.4).
///
/// ```
/// use factory_core::outbound::has_reference;
///
/// assert!(has_reference("fix: the crash of #12"));
/// assert!(!has_reference("fix: handle empty input"));
/// ```
#[must_use]
pub fn has_reference(text: &str) -> bool {
    insertions(text)
        .iter()
        .any(|&(_, stops)| matches!(stops, Stops::Reference { .. }))
}

/// The text with every reference of GH-5a removed, as the host generates
/// the title of a pull request from the title of an issue (9.4).
///
/// A reference is removed whole: `#` with its digits, `GH-` with its
/// digits, and the path of an issue or a pull request with what stands
/// before it in the same word, its scheme and its host among it. The owner
/// and the repository of `owner/repo#<digits>` stay. A removal can join two
/// pieces into a new reference, so the removal is repeated until the text
/// holds none. Nothing else is removed: the spaces around a reference stay.
///
/// ```
/// use factory_core::outbound::without_references;
///
/// assert_eq!(without_references("Fix #12: the crash"), "Fix : the crash");
/// ```
#[must_use]
pub fn without_references(text: &str) -> String {
    let mut text = text.to_owned();
    loop {
        let mut spans: Vec<(usize, usize)> = insertions(&text)
            .into_iter()
            .filter_map(|(_, stops)| match stops {
                Stops::Reference { start, end } => Some((start, end)),
                Stops::Other => None,
            })
            .collect();
        if spans.is_empty() {
            return text;
        }
        // A path's span starts before the `#` of a reference in its word.
        spans.sort_unstable();
        let mut kept = String::with_capacity(text.len());
        let mut from = 0;
        for (start, end) in spans {
            kept.push_str(&text[from..start.max(from)]);
            from = from.max(end);
        }
        kept.push_str(&text[from..]);
        // Every span holds a byte, so each pass shortens the text; a pass
        // that does not ends the loop all the same.
        if kept.len() == text.len() {
            return kept;
        }
        text = kept;
    }
}

/// The skip tokens of 9.4, each as it is written in small letters.
pub const SKIP_TOKENS: [&str; 6] = [
    "[skip ci]",
    "[ci skip]",
    "[no ci]",
    "[skip actions]",
    "[actions skip]",
    "skip-checks",
];

/// The first skip token of 9.4 that the text holds, in any letter case.
/// Capture rejects a commit subject that holds one, and the claim an issue
/// whose generated title does (9.4, WI-4). Neither removes one (D-45).
#[must_use]
pub fn skip_token(text: &str) -> Option<&'static str> {
    let text = text.to_ascii_lowercase();
    SKIP_TOKENS.into_iter().find(|token| text.contains(token))
}

/// A text as the encoder writes it to a surface that takes Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fenced {
    /// The fenced block, which ends in a line break.
    pub text: String,
    /// How many lines of the text the cap left out of the block, which a
    /// listing counts among those it does not name (VAL-3).
    pub dropped_lines: usize,
}

/// The text neutralised and rendered inside a fenced block labelled as
/// agent output (GH-5a), whose fence is longer than every run of backticks
/// in the text, and at most `cap` bytes long with the fence lines.
///
/// The cap keeps the first lines that fit whole and cuts between two lines,
/// never inside one (GH-5c). Where even the two lines of the fence exceed
/// the cap, the block holds no line of the text.
///
/// ```
/// use factory_core::outbound::fence;
///
/// let fenced = fence("@octocat", 1024);
/// assert_eq!(fenced.text, "```agent-output\n@\u{200B}octocat\n```\n");
/// ```
#[must_use]
pub fn fence(text: &str, cap: usize) -> Fenced {
    let backticks = "`".repeat(longest_backtick_run(text).max(2) + 1);
    let overhead = 2 * backticks.len() + LABEL.len() + 2;
    let mut budget = cap.saturating_sub(overhead);

    let neutralised = neutralise(text);
    let mut block = format!("{backticks}{LABEL}\n");
    let mut dropped_lines = 0;
    for line in neutralised.split_inclusive('\n') {
        let cost = line.len() + usize::from(!line.ends_with('\n'));
        if dropped_lines > 0 || cost > budget {
            dropped_lines += 1;
            continue;
        }
        budget -= cost;
        block.push_str(line);
        if !line.ends_with('\n') {
            block.push('\n');
        }
    }
    block.push_str(&backticks);
    block.push('\n');
    Fenced {
        text: block,
        dropped_lines,
    }
}

/// The insertion points of GH-5a in the text, in order and each once, with
/// what each stops. Every pattern is ASCII, so every point is a character
/// boundary.
fn insertions(text: &str) -> Vec<(usize, Stops)> {
    let bytes = text.as_bytes();
    let digit_at = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let digits_end = |i: usize| {
        i + bytes[i..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut points = Vec::new();
    for (i, &byte) in bytes.iter().enumerate() {
        let rest = &bytes[i..];
        match byte {
            b'@' => points.push((i + 1, Stops::Other)),
            b'#' if digit_at(i + 1) => points.push((
                i + 1,
                Stops::Reference {
                    start: i,
                    end: digits_end(i + 1),
                },
            )),
            b'&' if bytes
                .get(i + 1)
                .is_some_and(|&next| next == b'#' || next.is_ascii_alphabetic()) =>
            {
                points.push((i + 1, Stops::Other));
            }
            b'<' if rest.starts_with(b"<!--") => points.push((i + 2, Stops::Other)),
            b'-' if rest.starts_with(b"-->") => points.push((i + 2, Stops::Other)),
            b'g' | b'G' if starts_with_ignore_case(rest, b"gh-") && digit_at(i + 3) => {
                points.push((
                    i + 3,
                    Stops::Reference {
                        start: i,
                        end: digits_end(i + 3),
                    },
                ));
            }
            b'/' => {
                let after = &rest[1..];
                let number = [b"issues/".as_slice(), b"pull/"]
                    .into_iter()
                    .find(|segment| starts_with_ignore_case(after, segment))
                    .map(|segment| i + 1 + segment.len())
                    .filter(|&number| digit_at(number));
                if let Some(number) = number {
                    if let Some(colon) = scheme_colon(bytes, i) {
                        points.push((colon + 1, Stops::Other));
                    }
                    points.push((
                        number,
                        Stops::Reference {
                            start: word_start(bytes, i),
                            end: digits_end(number),
                        },
                    ));
                }
            }
            _ => {}
        }
    }
    // A link that holds two paths gives its scheme twice. Two points of
    // different kinds never meet: each kind follows a character of its own.
    points.sort_by_key(|&(at, _)| at);
    points.dedup_by_key(|&mut (at, _)| at);
    points
}

/// The colon of the scheme of a link whose path holds an issue or a pull
/// request at `slash`: the last `://` before it in the same word.
fn scheme_colon(bytes: &[u8], slash: usize) -> Option<usize> {
    let word = bytes[..slash]
        .rsplit(u8::is_ascii_whitespace)
        .next()
        .unwrap_or_default();
    word.windows(3)
        .rposition(|window| window == b"://")
        .map(|at| slash - word.len() + at)
}

/// The start of the word that holds the byte at `slash`: the byte after the
/// last ASCII white space before it, or the start of the text.
fn word_start(bytes: &[u8], slash: usize) -> usize {
    bytes[..slash]
        .iter()
        .rposition(u8::is_ascii_whitespace)
        .map_or(0, |space| space + 1)
}

fn starts_with_ignore_case(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// The length of the longest run of backticks in the text.
pub(crate) fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}
