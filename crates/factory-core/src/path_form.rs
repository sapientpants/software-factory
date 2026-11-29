//! The form of a path of SPEC GH-5c: how the host writes to GitHub a path
//! of a diff, the target of a symbolic link and a pattern (D-33).
//!
//! A path is text that an agent chose, and git allows any byte in one but
//! NUL. The form writes each in one line that shows what it is: the text as
//! it is where nothing in it could forge a second entry or show one path as
//! another, and otherwise between double quotes with the escapes of GH-5c.
//! The form comes first and the encoder of GH-5a after it
//! ([`crate::outbound`]).

use std::fmt::Write as _;

use icu_properties::props::{DefaultIgnorableCodePoint, GeneralCategory};
use icu_properties::{CodePointMapData, CodePointSetData};

/// What follows a path in parentheses on its line of a listing (GH-5c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note<'a> {
    /// The pattern that the path matched (VAL-3), written in the same form
    /// as the path, or the host's name for what stands in its place, such as
    /// `[instruction-set]`.
    Pattern(&'a [u8]),
    /// What the line counts: what a file was flagged for (VAL-5g), or the
    /// paths that a pattern matched in the summary of VAL-3b.
    Count(usize),
}

/// The line of a listing that names a path (GH-5c): the path, then for a
/// symbolic link an arrow and its target, then the note in parentheses, with
/// one space between the parts. The summary of VAL-3b passes a pattern as
/// the path and the number of paths it matched as the note.
///
/// ```
/// use factory_core::path_form::{Note, listing_line};
///
/// let line = listing_line(b"clippy.toml", Some(b""), Some(Note::Pattern(b"clippy.toml")));
/// assert_eq!(line, r#"clippy.toml -> "" (clippy.toml)"#);
/// ```
#[must_use]
pub fn listing_line(path: &[u8], target: Option<&[u8]>, note: Option<Note<'_>>) -> String {
    let mut line = written(path);
    if let Some(target) = target {
        line.push_str(" -> ");
        line.push_str(&written(target));
    }
    match note {
        Some(Note::Pattern(pattern)) => {
            let _ = write!(line, " ({})", written(pattern));
        }
        Some(Note::Count(count)) => {
            let _ = write!(line, " ({count})");
        }
        None => {}
    }
    line
}

/// The written form of a path, a target or a pattern (GH-5c).
///
/// It is the text as it is, unless the text is empty, is not well-formed
/// UTF-8, or holds a space, a backslash, a double quote or a character of
/// the escaped set. Then it is written between double quotes with the
/// escapes of GH-5c, and a space between them stands for itself.
///
/// ```
/// use factory_core::path_form::written;
///
/// assert_eq!(written("docs/\u{E9}lan.md".as_bytes()), "docs/\u{E9}lan.md");
/// assert_eq!(written(b"a\nb.rs"), r#""a\nb.rs""#);
/// assert_eq!(written(b"bad\xFFname"), r#""bad\xFFname""#);
/// ```
#[must_use]
pub fn written(text: &[u8]) -> String {
    match std::str::from_utf8(text) {
        Ok(text) if !text.is_empty() && !text.chars().any(needs_quotes) => text.to_owned(),
        _ => quoted(text),
    }
}

/// Whether a character puts its text between quotes.
fn needs_quotes(c: char) -> bool {
    matches!(c, ' ' | '\\' | '"') || escaped(c)
}

/// The text between double quotes, with the escapes of GH-5c.
fn quoted(text: &[u8]) -> String {
    let mut form = String::with_capacity(text.len() + 2);
    form.push('"');
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => form.push_str("\\\\"),
                '"' => form.push_str("\\\""),
                '\n' => form.push_str("\\n"),
                '\t' => form.push_str("\\t"),
                '\r' => form.push_str("\\r"),
                c if escaped(c) => {
                    let _ = write!(form, "\\u{{{:X}}}", u32::from(c));
                }
                c => form.push(c),
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(form, "\\x{byte:02X}");
        }
    }
    form.push('"');
    form
}

/// Whether a character is of the escaped set of GH-5c: the general
/// categories Cc, Cf, Zl and Zp, Zs other than the space, and every code
/// point with the property Default_Ignorable_Code_Point, by the tables of
/// `icu_properties` at the pin of 19.2.
fn escaped(c: char) -> bool {
    let category = CodePointMapData::<GeneralCategory>::new().get(c);
    let escaped_category = match category {
        GeneralCategory::Control
        | GeneralCategory::Format
        | GeneralCategory::LineSeparator
        | GeneralCategory::ParagraphSeparator => true,
        GeneralCategory::SpaceSeparator => c != ' ',
        _ => false,
    };
    escaped_category || CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}
