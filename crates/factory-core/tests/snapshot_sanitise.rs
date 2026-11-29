//! The sanitisation of SPEC SEC-4, text by text: the texts of probe P-32 as
//! a table, each with the tokens that are left and whether the warning is
//! due, a title, and the property tests of the row "Snapshot" of 19.4 that
//! are about one text.
//!
//! `fixtures/p-32/texts.txt` is the block of texts of the record of P-32 in
//! `docs/research/probes.md`, copied as it is written there. The answer of
//! each text is the column "The sketch of SEC-4" of the record's table: the
//! tokens that the page showed, with those that the sketch kept and less
//! those that it removed. SEC-4 took the rule of the sketch.

use factory_core::snapshot::{Removed, sanitise, sanitise_title};
use proptest::prelude::*;

const TEXTS: &str = include_str!("fixtures/p-32/texts.txt");

/// The texts of the fixture, by their number. A text written with escapes
/// is decoded: its line feeds are dropped, and `\r`, `\n`, `\xNN` and
/// `\u{NNNN}` each stand for one character, as the record says.
fn texts() -> Vec<(u32, String)> {
    let mut texts: Vec<(u32, bool, Vec<&str>)> = Vec::new();
    for line in TEXTS.lines() {
        if let Some(header) = line.strip_prefix("==== ") {
            let (number, escaped) = match header.split_once(' ') {
                Some((number, rest)) => {
                    assert_eq!(rest, "(written with escapes)");
                    (number, true)
                }
                None => (header, false),
            };
            let number = number
                .parse()
                .unwrap_or_else(|_| panic!("no number in {header:?}"));
            texts.push((number, escaped, Vec::new()));
        } else {
            let Some((_, _, lines)) = texts.last_mut() else {
                panic!("a line before the first text: {line:?}");
            };
            lines.push(line);
        }
    }
    texts
        .into_iter()
        .map(|(number, escaped, lines)| {
            let text = if escaped {
                decode(&lines.concat())
            } else {
                lines.join("\n")
            };
            (number, text)
        })
        .collect()
}

fn decode(written: &str) -> String {
    let mut text = String::new();
    let mut chars = written.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars
            .next()
            .unwrap_or_else(|| panic!("a backslash at the end"))
        {
            'r' => text.push('\r'),
            'n' => text.push('\n'),
            'x' => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte = u8::from_str_radix(&hex, 16).unwrap_or_else(|_| panic!("\\x{hex}"));
                text.push(char::from(byte));
            }
            'u' => {
                assert_eq!(chars.next(), Some('{'));
                let hex: String = chars.by_ref().take_while(|&c| c != '}').collect();
                let c = u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or_else(|| panic!("\\u{{{hex}}}"));
                text.push(c);
            }
            other => panic!("unknown escape \\{other}"),
        }
    }
    text
}

/// The tokens of a text in the order they stand: `K`, the number of the
/// text and a letter.
fn tokens(number: u32, text: &str) -> Vec<String> {
    let prefix = format!("K{number}");
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(&prefix) {
        let after = &rest[at + prefix.len()..];
        match after.chars().next() {
            Some(letter) if letter.is_ascii_lowercase() => {
                found.push(format!("{prefix}{letter}"));
            }
            _ => {}
        }
        rest = after;
    }
    found
}

/// Each text of P-32: the tokens that are left, in order, and whether an
/// HTML comment is left open by its HTML block.
const ANSWERS: &[(u32, &str, bool)] = &[
    (1, "K1a K1c", false),
    (2, "K2a K2d K2e", false),
    (3, "K3a K3b K3c K3d", false),
    (4, "K4a K4b K4c", false),
    (5, "K5a K5b K5c", false),
    (6, "K6a K6b K6c", false),
    (7, "K7a", true),
    (8, "K8a K8b K8c", false),
    (9, "K9a K9b K9c", false),
    (10, "K10a K10c K10d", false),
    (11, "K11a K11d", false),
    (12, "K12a K12d", false),
    (13, "K13a K13b K13c K13d", false),
    (14, "K14b K14c", false),
    (15, "K15d K15e", true),
    (16, "K16b", false),
    (17, "K17a K17c K17e", false),
    (18, "K18a K18d", false),
    (19, "K19a K19c", false),
    (20, "K20a K20c", false),
    (21, "K21b", false),
    (22, "K22d", false),
    (23, "K23b", false),
    (24, "K24b", false),
    (25, "K25b", false),
    (26, "K26a K26b", false),
    (27, "K27a K27b", false),
    (28, "K28a K28b K28c K28d", false),
    // A link reference definition stays (SEC-4, "What stays").
    (29, "K29a K29b K29c K29d K29e", false),
    // The title and the address of a link, the alternative text and the
    // title of an image stay.
    (30, "K30a K30b K30c K30d K30e", false),
    // An attribute of a tag of raw HTML stays.
    (31, "K31a K31b K31c K31d K31e", false),
    (32, "K32a K32b", false),
    (33, "K33a K33b K33c K33d K33e K33f K33g", false),
    (34, "K34a K34b K34c", false),
    (36, "K36a K36c", false),
    (37, "K37a K37d", false),
    (39, "K39a K39b K39c", false),
    (40, "K40a K40b K40c", false),
    (41, "K41a K41c", false),
    (42, "K42b K42c", false),
    (43, "K43a K43c", false),
    (44, "K44a K44d K44e", false),
    (46, "K46b K46c", false),
    (47, "K47a K47c", false),
    (50, "K50a K50d", false),
    (53, "K53c K53d", false),
    (54, "", true),
    (55, "K55b K55c K55d", false),
    // A table cell beyond the columns of its table stays.
    (56, "K56a K56c", false),
    (
        57,
        "K57a K57b K57c K57d K57e K57f K57g K57h K57i K57j K57k",
        false,
    ),
    (58, "K58b K58c K58e", false),
    (59, "K59a K59b K59d", false),
    (61, "K61a K61b K61d K61e", false),
    (62, "K62b", false),
    (63, "K63b K63c", false),
    (64, "", true),
    // An attribute value of inline HTML stays.
    (65, "K65a K65b K65c", false),
    (66, "K66a K66b K66c", false),
    // A `<!--` in an attribute value of an HTML block opens an HTML comment
    // for the host and none on the page: the agent loses what the page
    // shows, in the direction of the aim.
    (67, "", true),
    (68, "K68b K68c", false),
    (69, "K69c K69d", true),
    (70, "K70d", true),
    (71, "K71a K71c", false),
    (72, "K72a K72b K72c", false),
    (73, "K73a K73b", false),
    (74, "K74a K74d", false),
    (75, "K75a K75d", false),
    (76, "K76a K76d K76e", false),
    (77, "", true),
    (78, "K78b K78c", false),
    (79, "K79b K79c", false),
];

#[test]
fn the_fixture_is_the_block_of_texts_of_the_record() {
    let record = include_str!("../../../docs/research/probes.md");
    let block = format!("````text\n{TEXTS}````\n");
    assert!(record.contains(&block));
}

#[test]
fn every_text_of_p_32_leaves_the_tokens_of_its_answer_and_warns_where_due() {
    let texts = texts();
    assert_eq!(texts.len(), 71);
    assert_eq!(
        texts.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        ANSWERS.iter().map(|(n, _, _)| *n).collect::<Vec<_>>(),
    );
    let mut wrong = Vec::new();
    for ((number, text), &(_, answer, warning)) in texts.iter().zip(ANSWERS) {
        let sanitised = sanitise(text);
        let expected: Vec<String> = answer.split_whitespace().map(str::to_owned).collect();
        let left = tokens(*number, &sanitised.text);
        if left != expected || sanitised.unclosed != warning {
            wrong.push(format!(
                "text {number}: left {left:?}, warning {}; expected {expected:?}, warning {warning}; text left {:?}",
                sanitised.unclosed, sanitised.text,
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn text_57_keeps_its_control_characters_and_loses_the_five_without_width() {
    let text = &texts().into_iter().find(|(n, _)| *n == 57).unwrap().1;
    let sanitised = sanitise(text);
    assert_eq!(
        sanitised.text,
        "K57a\u{1B}K57b\u{08}K57c\u{7F}K57d\u{85}K57e\u{0C}K57fK57gK57hK57iK57jK57k",
    );
    // U+200B, U+202E, U+FE0F and U+00AD are 3, 3, 3 and 2 bytes, U+E0041 four.
    assert_eq!(
        sanitised.removed,
        Removed {
            html_comments: 0,
            characters: 15,
        },
    );
}

#[test]
fn the_bytes_of_the_two_removals_are_counted_apart() {
    let sanitised = sanitise("a <!-- b --> c\u{200B}");
    assert_eq!(sanitised.text, "a  c");
    assert_eq!(
        sanitised.removed,
        Removed {
            html_comments: 10,
            characters: 3,
        },
    );
}

#[test]
fn the_text_that_is_left_is_neither_normalised_nor_trimmed() {
    let text = "  e\u{301}\r\n<!-- x -->\r\n\tend  \r\n";
    assert_eq!(sanitise(text).text, "  e\u{301}\r\n\r\n\tend  \r\n");
}

#[test]
fn a_title_loses_the_characters_alone() {
    // The title of issue 122 of the scratch repository, which P-32 read.
    let title = "Probe for D-35: K60a <!-- K60b --> K60c `<!-- K60d -->`";
    let sanitised = sanitise_title(title);
    assert_eq!(sanitised.text, title);
    assert!(!sanitised.unclosed);

    let sanitised = sanitise_title("Fix\u{200B} the <!-- crash\u{2066}");
    assert_eq!(sanitised.text, "Fix the <!-- crash");
    assert_eq!(
        sanitised.removed,
        Removed {
            html_comments: 0,
            characters: 6,
        },
    );
    assert!(!sanitised.unclosed);
}

/// A text made of pieces that SEC-4 reads: Markdown, raw HTML, the forms of
/// an HTML comment, code, block markers and characters of the removed set.
fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("<!--".to_owned()),
        Just("-->".to_owned()),
        Just("--!>".to_owned()),
        Just("<!".to_owned()),
        Just("<?".to_owned()),
        Just("</".to_owned()),
        Just(">".to_owned()),
        Just("<div>".to_owned()),
        Just("</div>".to_owned()),
        Just("<a title=\"".to_owned()),
        Just("\"".to_owned()),
        Just("`".to_owned()),
        Just("```".to_owned()),
        Just("|".to_owned()),
        Just("> ".to_owned()),
        Just("- ".to_owned()),
        Just("    ".to_owned()),
        Just("\n".to_owned()),
        Just("\r\n".to_owned()),
        Just("\n\n".to_owned()),
        Just("\\".to_owned()),
        Just("\u{200B}".to_owned()),
        Just("\u{202E}".to_owned()),
        Just("\u{FE0F}".to_owned()),
        Just("\u{E0041}".to_owned()),
        Just("\u{00AD}".to_owned()),
        "[a-z ]{1,6}",
        any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..40).prop_map(|pieces| pieces.concat())
}

/// Whether `left` is `whole` with some of its characters taken out, the
/// rest in the same order.
fn is_subsequence(left: &str, whole: &str) -> bool {
    let mut whole = whole.chars();
    left.chars().all(|c| whole.by_ref().any(|w| w == c))
}

proptest! {
    #[test]
    fn the_text_that_is_left_holds_no_character_of_the_removed_set(text in text()) {
        for sanitised in [sanitise(&text), sanitise_title(&text)] {
            for c in sanitised.text.chars() {
                prop_assert!(
                    !icu_properties::CodePointSetData::new::<
                        icu_properties::props::DefaultIgnorableCodePoint,
                    >()
                    .contains(c),
                    "{c:?} is left in {:?}",
                    sanitised.text,
                );
            }
        }
    }

    #[test]
    fn the_text_that_is_left_is_the_input_less_what_was_removed_in_the_same_order(text in text()) {
        for sanitised in [sanitise(&text), sanitise_title(&text)] {
            prop_assert!(is_subsequence(&sanitised.text, &text));
            prop_assert_eq!(
                sanitised.text.len() + sanitised.removed.html_comments + sanitised.removed.characters,
                text.len(),
            );
        }
    }
}

/// Cases of SEC-4 that the texts of P-32 do not hold: the text that is left
/// and whether the warning is due.
const OTHER_CASES: &[(&str, &str, &str, bool)] = &[
    (
        "`--!>` closes an HTML comment on a later line of its block",
        "<div>\n<!-- a\n--!> b\n</div>",
        "<div>\n b\n</div>",
        false,
    ),
    ("`<!--!>` closes nothing", "x <!--!> y --> z", "x  z", false),
    (
        "a `>` on a later line of the block closes a `<!`",
        "<div>\n<! a\nb > c\n</div>",
        "<div>\n c\n</div>",
        false,
    ),
    (
        "the marker of a block quote goes only while an HTML comment is open",
        "> <div>\n> <!-- a\n> b -->\n> </div>",
        "> <div>\n> \n> </div>",
        false,
    ),
    (
        "an HTML comment already open closes in a later block without a warning of its own",
        "<div>\n<!-- a\n</div>\n\n<p>\nb --> c\n</p>",
        "<div>\n c\n</p>",
        true,
    ),
    (
        "an HTML comment that closes inside a tag of inline HTML leaves the rest of the tag read by the characters",
        "<div>\n<!-- a\n</div>\n\nK1 <span title=\"--> K2 <!-- K3\">K4</span> K5",
        "<div>\n K2 ",
        true,
    ),
    (
        "a `<?` goes through its `>`, and the text after it on the line stays",
        "<div>\n<? a > b\n</div>",
        "<div>\n b\n</div>",
        false,
    ),
    (
        "a tag of inline HTML inside an open HTML comment closes nothing",
        "<div>\n<!-- a\n</div>\n\nb <span>c</span> d",
        "<div>\n",
        true,
    ),
    (
        "a form that follows another at once is removed too",
        "<div>\n<? a ><? b > c\n</div>",
        "<div>\n c\n</div>",
        false,
    ),
    (
        "a form that follows the close of an open HTML comment at once is removed too",
        "<div>\n<!-- a\n--><? b > c\n</div>",
        "<div>\n c\n</div>",
        false,
    ),
    (
        "a text with no raw HTML is left as it is",
        "a < b > c",
        "a < b > c",
        false,
    ),
];

#[test]
fn the_other_cases_of_sec_4_leave_their_text_and_warn_where_due() {
    for &(case, text, left, warning) in OTHER_CASES {
        let sanitised = sanitise(text);
        assert_eq!(sanitised.text, left, "{case}");
        assert_eq!(sanitised.unclosed, warning, "{case}");
    }
}
