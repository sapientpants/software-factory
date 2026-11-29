//! The form of a path of SPEC GH-5c: the examples of the item as a table,
//! and the three properties that the row "Outbound text" of 19.4 gives it,
//! before the encoder.

use factory_core::path_form::{Note, listing_line, written};
use icu_properties::props::{DefaultIgnorableCodePoint, GeneralCategory};
use icu_properties::{CodePointMapData, CodePointSetData};
use proptest::prelude::*;

/// One example of GH-5c: what the listing names, and the line it writes.
struct Example {
    what: &'static str,
    path: &'static [u8],
    target: Option<&'static [u8]>,
    note: Option<Note<'static>>,
    line: &'static str,
}

/// The table of examples of GH-5c, row by row. The first row has two paths,
/// so it is two rows here.
const GH_5C: &[Example] = &[
    Example {
        what: "an ASCII path",
        path: b"src/lib.rs",
        target: None,
        note: None,
        line: "src/lib.rs",
    },
    Example {
        what: "a letter outside ASCII",
        path: "docs/\u{E9}lan.md".as_bytes(),
        target: None,
        note: None,
        line: "docs/\u{E9}lan.md",
    },
    Example {
        what: "a line feed",
        path: b"a\nb.rs",
        target: None,
        note: None,
        line: r#""a\nb.rs""#,
    },
    Example {
        what: "a right-to-left override",
        path: "x\u{202E}gpj.exe".as_bytes(),
        target: None,
        note: None,
        line: r#""x\u{202E}gpj.exe""#,
    },
    Example {
        what: "the bell character",
        path: b"a\x07",
        target: None,
        note: None,
        line: r#""a\u{7}""#,
    },
    Example {
        what: "a byte that is not UTF-8",
        path: b"bad\xFFname",
        target: None,
        note: None,
        line: r#""bad\xFFname""#,
    },
    Example {
        what: "a space",
        path: b"my notes.md",
        target: None,
        note: None,
        line: r#""my notes.md""#,
    },
    Example {
        what: "a symbolic link",
        path: b".cargo",
        target: Some(b"tools/cfg"),
        note: None,
        line: ".cargo -> tools/cfg",
    },
    Example {
        what: "a link with an empty target, matched by a pattern",
        path: b"clippy.toml",
        target: Some(b""),
        note: Some(Note::Pattern(b"clippy.toml")),
        line: r#"clippy.toml -> "" (clippy.toml)"#,
    },
    Example {
        what: "a pattern of the summary of VAL-3b, which matched three paths",
        path: b"my notes/**",
        target: None,
        note: Some(Note::Count(3)),
        line: r#""my notes/**" (3)"#,
    },
    Example {
        what: "a file of the computed instruction set",
        path: b"AGENTS.md",
        target: None,
        note: Some(Note::Pattern(b"[instruction-set]")),
        line: "AGENTS.md ([instruction-set])",
    },
];

#[test]
fn the_examples_of_gh_5c_are_written_as_the_item_writes_them() {
    let wrong: Vec<(&str, String)> = GH_5C
        .iter()
        .filter_map(|example| {
            let line = listing_line(example.path, example.target, example.note);
            (line != example.line).then_some((example.what, line))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "lines that GH-5c writes otherwise: {wrong:?}"
    );
}

/// The escapes of the table of GH-5c that its examples do not show.
const ESCAPES: &[(&[u8], &str)] = &[
    (b"", r#""""#),
    (b"a\\b", r#""a\\b""#),
    (b"say \"hi\"", r#""say \"hi\"""#),
    (b"a\tb\rc", r#""a\tb\rc""#),
    ("a\u{200B}b".as_bytes(), r#""a\u{200B}b""#),
    ("a\u{A0}b".as_bytes(), r#""a\u{A0}b""#),
    ("a\u{2028}b".as_bytes(), r#""a\u{2028}b""#),
    ("a\u{2029}b".as_bytes(), r#""a\u{2029}b""#),
    ("a\u{FE0F}b".as_bytes(), r#""a\u{FE0F}b""#),
    ("a\u{E0041}b".as_bytes(), r#""a\u{E0041}b""#),
    ("a\u{AD}b".as_bytes(), r#""a\u{AD}b""#),
    (b"a\x7Fb", r#""a\u{7F}b""#),
    (b"\xC3", r#""\xC3""#),
    (b"\xE2\x82x", r#""\xE2\x82x""#),
    (b"a`b@c#1", "a`b@c#1"),
    (b"a(b) -> c", r#""a(b) -> c""#),
];

#[test]
fn every_escape_of_the_table_is_written_as_it_says() {
    let wrong: Vec<(&[u8], String)> = ESCAPES
        .iter()
        .filter(|(path, form)| written(path) != *form)
        .map(|(path, _)| (*path, written(path)))
        .collect();
    assert!(wrong.is_empty(), "escapes written otherwise: {wrong:?}");
}

/// Whether a character is of the escaped set of GH-5c, read from the
/// tables directly.
fn escaped(c: char) -> bool {
    let category = CodePointMapData::<GeneralCategory>::new().get(c);
    matches!(
        category,
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) || (category == GeneralCategory::SpaceSeparator && c != ' ')
        || CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}

/// Reads a written form back into the bytes of the path. It is the inverse
/// that the table of GH-5c allows, written apart from the code.
fn read_back(form: &str) -> Option<Vec<u8>> {
    let Some(inner) = form.strip_prefix('"') else {
        return Some(form.as_bytes().to_vec());
    };
    let inner = inner.strip_suffix('"')?;
    let mut bytes = Vec::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buffer = [0; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
            continue;
        }
        match chars.next()? {
            '\\' => bytes.push(b'\\'),
            '"' => bytes.push(b'"'),
            'n' => bytes.push(b'\n'),
            't' => bytes.push(b'\t'),
            'r' => bytes.push(b'\r'),
            'x' => {
                let digits: String = chars.by_ref().take(2).collect();
                bytes.push(u8::from_str_radix(&digits, 16).ok()?);
            }
            'u' => {
                if chars.next()? != '{' {
                    return None;
                }
                let digits: String = chars.by_ref().take_while(|&d| d != '}').collect();
                let c = char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?;
                let mut buffer = [0; 4];
                bytes.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
            }
            _ => return None,
        }
    }
    Some(bytes)
}

/// Whether every space of a form stands between its double quotes.
fn spaces_only_quoted(form: &str) -> bool {
    !form.contains(' ') || (form.starts_with('"') && form.ends_with('"') && form.len() >= 2)
}

/// Paths of any bytes, with the characters of the escaped set, the space,
/// the backslash, the quote and bytes that are not UTF-8 made likely.
fn any_path() -> impl Strategy<Value = Vec<u8>> {
    let piece = prop_oneof![
        any::<u8>().prop_map(|b| vec![b]),
        any::<char>().prop_map(|c| c.to_string().into_bytes()),
        prop::sample::select(vec![
            " ",
            "\\",
            "\"",
            "\n",
            "\r",
            "\t",
            "\u{200B}",
            "\u{202E}",
            "\u{A0}",
            "\u{2028}",
            "\u{E0041}",
            "\u{FE0F}",
            "a",
            "/",
            "\u{E9}",
        ])
        .prop_map(|s| s.as_bytes().to_vec()),
    ];
    prop::collection::vec(piece, 0..16).prop_map(|pieces| pieces.concat())
}

proptest! {
    #[test]
    fn a_written_path_holds_no_line_break_and_no_escaped_character(path in any_path()) {
        let form = written(&path);
        prop_assert!(!form.contains('\n') && !form.contains('\r'), "{form:?}");
        prop_assert!(!form.chars().any(escaped), "{form:?}");
    }

    #[test]
    fn a_written_path_holds_a_space_only_between_double_quotes(path in any_path()) {
        let form = written(&path);
        prop_assert!(spaces_only_quoted(&form), "{form:?}");
    }

    #[test]
    fn a_path_is_recovered_from_its_written_form_byte_for_byte(path in any_path()) {
        let form = written(&path);
        prop_assert_eq!(read_back(&form), Some(path), "{:?}", form);
    }
}
