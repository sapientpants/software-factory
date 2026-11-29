//! The outbound encoder of SPEC GH-5a: the cases of probe P-15 as a table
//! (19.4), the fence, and the cap on length.
//!
//! Each case of P-15 that stopped a mention, a reference or a closing is the
//! text that the encoder makes; each that left one live is a text that the
//! encoder changes (`docs/research/probes.md`, P-15).

use factory_core::outbound::{
    Fenced, fence, has_reference, neutralise, skip_token, without_references,
};

/// The zero-width space that GH-5a inserts.
const Z: &str = "\u{200B}";

/// What the encoder makes of a text, with `~` standing for the zero-width
/// space so that a table can show where it goes.
fn shown(text: &str) -> String {
    neutralise(text).replace(Z, "~")
}

/// The cases of P-15: the text written and what the encoder makes of it,
/// `~` for U+200B. Every output is the encoding that the probe saw stop the
/// mention, the reference or the closing.
const P15: &[(&str, &str, &str)] = &[
    // The method: one line for each thing that GitHub might act on.
    (
        "mention",
        "@sapientpants wrote this.",
        "@~sapientpants wrote this.",
    ),
    ("hash", "see #12 for the first.", "see #~12 for the first."),
    (
        "gh",
        "see GH-13 for the second.",
        "see GH-~13 for the second.",
    ),
    (
        "full",
        "see sapientpants/sf-scratch#14 for the third.",
        "see sapientpants/sf-scratch#~14 for the third.",
    ),
    (
        "url",
        "see https://github.com/sapientpants/sf-scratch/issues/15 for the fourth.",
        "see https:~//github.com/sapientpants/sf-scratch/issues/~15 for the fourth.",
    ),
    ("close", "Fixes #17.", "Fixes #~17."),
    // Other spellings.
    (
        "issue path with a host",
        "github.com/sapientpants/sf-scratch/issues/80",
        "github.com/sapientpants/sf-scratch/issues/~80",
    ),
    (
        "issue path alone",
        "sapientpants/sf-scratch/issues/81",
        "sapientpants/sf-scratch/issues/~81",
    ),
    ("gh in lower case", "gh-85", "gh-~85"),
    (
        "pull request URL",
        "https://github.com/sapientpants/sf-scratch/pull/47",
        "https:~//github.com/sapientpants/sf-scratch/pull/~47",
    ),
    // Character references.
    ("hex @", "&#x40;sapientpants", "&~#x40;sapientpants"),
    ("named @", "&commat;sapientpants", "&~commat;sapientpants"),
    ("named #", "&num;100", "&~num;100"),
    ("hex #", "&#x23;101", "&~#x23;101"),
    ("escaped &", "&amp;#105;", "&~amp;#~105;"),
    ("decimal @", "&#64;sapientpants", "&~#~64;sapientpants"),
    ("decimal #", "&#35;12", "&~#~35;12"),
    // A closing keyword is left as it is, and a subject without a
    // reference passes.
    (
        "subject",
        "fix: handle empty input",
        "fix: handle empty input",
    ),
];

#[test]
fn the_cases_of_p15_are_encoded_as_the_probe_saw_them_stopped() {
    let wrong: Vec<(&str, String)> = P15
        .iter()
        .filter(|(_, text, encoded)| shown(text) != *encoded)
        .map(|(case, text, _)| (*case, shown(text)))
        .collect();
    assert!(wrong.is_empty(), "cases encoded otherwise: {wrong:?}");
}

#[test]
fn an_html_comment_is_neither_opened_nor_closed() {
    assert_eq!(shown("a <!-- b --> c"), "a <!~-- b --~> c");
    assert_eq!(shown("<!-->"), "<!~--~>");
    assert_eq!(shown("--->"), "---~>");
}

#[test]
fn the_scheme_of_a_link_is_broken_once_in_its_own_word() {
    assert_eq!(
        shown(" see https://h/o/r/issues/1/pull/2 and ftp://x"),
        " see https:~//h/o/r/issues/~1/pull/~2 and ftp://x"
    );
    assert_eq!(shown("a://b c/d/issues/3"), "a://b c/d/issues/~3");
}

#[test]
fn a_text_without_a_reference_is_left_as_it_is() {
    let text = "Hash # 1, C#, issue/3, gh 4, a & b, <b>, <!- -, \u{E9}l\u{E0}n.";
    assert_eq!(neutralise(text), text);
}

/// The forms of a reference of GH-5a, which capture reads for the subjects
/// that it rejects (9.4). A mention and a character reference to a letter
/// are no reference.
const REFERENCES: &[(&str, bool)] = &[
    ("Fixes #22", true),
    ("see owner/repo#3", true),
    ("&#35;", true),
    ("GH-13", true),
    ("gh-85", true),
    ("see owner/repo/issues/81", true),
    ("https://github.com/owner/repo/pull/47", true),
    ("fix: handle empty input", false),
    ("feat: support @scope/package", false),
    ("docs: C# and F#", false),
    ("refactor: the issues/ module", false),
    ("chore: gh-pages", false),
    ("fix: &amp; in a title", false),
];

#[test]
fn the_forms_of_a_reference_are_those_of_gh_5a() {
    let wrong: Vec<&str> = REFERENCES
        .iter()
        .filter(|(text, reference)| has_reference(text) != *reference)
        .map(|(text, _)| *text)
        .collect();
    assert!(wrong.is_empty(), "texts read otherwise: {wrong:?}");
}

#[test]
fn the_fence_is_labelled_and_longer_than_every_run_of_backticks() {
    let Fenced {
        text,
        dropped_lines,
    } = fence("plain", usize::MAX);
    assert_eq!(text, "```agent-output\nplain\n```\n");
    assert_eq!(dropped_lines, 0);

    // P-15: a fence of three backticks that the text ends leaves what
    // follows live. The fence is longer than the text's line of three.
    let text = fence("```\n@sapientpants #106\n", usize::MAX).text;
    assert_eq!(
        text,
        format!("````agent-output\n```\n@{Z}sapientpants #{Z}106\n````\n")
    );

    let text = fence("a `` b ````` c", usize::MAX).text;
    assert!(text.starts_with("``````agent-output\n"), "{text:?}");
    assert!(text.ends_with("\n``````\n"), "{text:?}");
}

#[test]
fn the_cap_cuts_between_lines_and_counts_those_it_drops() {
    let overhead = "```agent-output\n```\n".len();
    let lines = "one\ntwo\nthree";

    let whole = fence(lines, overhead + lines.len() + 1);
    assert_eq!(whole.text, "```agent-output\none\ntwo\nthree\n```\n");
    assert_eq!(whole.dropped_lines, 0);

    // One byte short of the whole: the last line, which the block ends with
    // a line break of its own, is dropped.
    let cut = fence(lines, overhead + lines.len());
    assert_eq!(cut.text, "```agent-output\none\ntwo\n```\n");
    assert_eq!(cut.dropped_lines, 1);

    let none = fence(lines, overhead + 2);
    assert_eq!(none.text, "```agent-output\n```\n");
    assert_eq!(none.dropped_lines, 3);
}

#[test]
fn the_cap_counts_the_zero_width_spaces_that_the_encoder_inserts() {
    let overhead = "```agent-output\n```\n".len();
    let cut = fence("@a\nb", overhead + "@a\n".len());
    assert_eq!(cut.text, "```agent-output\n```\n");
    assert_eq!(cut.dropped_lines, 2);
}

// The removal of 9.4 and D-57, and the skip tokens of 9.4.

#[test]
fn every_reference_is_removed_whole() {
    let cases = [
        ("Fix #12 now", "Fix  now"),
        ("Fix owner/repo#12", "Fix owner/repo"),
        ("Fix gh-7 and GH-8", "Fix  and "),
        ("See https://github.com/o/r/issues/3 too", "See  too"),
        ("See o/r/pull/3", "See "),
        ("##12", "#"),
        ("#1#2", ""),
        ("x a#1/issues/2 y", "x  y"),
    ];
    for (title, generated) in cases {
        assert_eq!(without_references(title), generated, "{title}");
    }
}

#[test]
fn a_reference_that_the_removal_joins_is_removed_too() {
    // `G#1H-5` loses `#1` and becomes `GH-5`, which is a reference.
    assert_eq!(without_references("G#1H-5 x"), " x");
}

#[test]
fn a_skip_token_is_found_in_any_letter_case_and_is_not_removed() {
    assert_eq!(skip_token("docs: [Skip CI] typo"), Some("[skip ci]"));
    assert_eq!(skip_token("SKIP-CHECKS"), Some("skip-checks"));
    assert_eq!(skip_token("[actions skip]"), Some("[actions skip]"));
    assert_eq!(skip_token("[skip ci"), None);
    assert_eq!(without_references("[skip ci] x"), "[skip ci] x");
}
