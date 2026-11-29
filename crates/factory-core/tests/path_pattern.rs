//! The matcher of SPEC VAL-5b and VAL-5c over the fold of VAL-5d: the
//! examples of those items and the pairs of probe P-29 as tables, and the
//! three properties of the row "Path patterns" of 19.4. The examples of
//! VAL-5e are left to the change that builds the path rules.

use factory_core::fold::fold;
use factory_core::path_pattern::{PathPattern, Unreadable};
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use proptest::prelude::*;

fn read(pattern: &str) -> PathPattern {
    PathPattern::new(pattern).unwrap_or_else(|e| panic!("{e}"))
}

/// The examples of VAL-5b, of the table of VAL-5c and of the table of
/// VAL-5d, with the answer each gives.
const EXAMPLES: &[(&str, &str, bool)] = &[
    // VAL-5b
    ("Cargo.toml", "crates/factory-core/Cargo.toml", true),
    ("crates/**", "vendor/crates/a.rs", true),
    ("SPEC.md", "docs/specs/billing/spec.md", true),
    ("/SPEC.md", "SPEC.md", true),
    ("/SPEC.md", "spec.md", true),
    ("/SPEC.md", "docs/SPEC.md", false),
    ("Cargo.lock", "a/b/Cargo.lock", true),
    ("/Cargo.lock", "a/Cargo.lock", false),
    ("/Cargo.lock", "Cargo.lock", true),
    // VAL-5c
    ("*.snap", "x/a.snap", true),
    ("/*.snap", "x/a.snap", false),
    ("**/*.snap", "a.snap", true),
    ("a/**/b", "a/b", true),
    ("a/**/b", "a/x/y/b", true),
    ("crates/**", "crates/a/b.rs", true),
    ("crates/**", "crates", false),
    ("a?b", "a/b", false),
    ("a?b", "ab", false),
    ("*", ".hidden", true),
    ("migrations", "migrations/001.sql", false),
    ("migrations/**", "migrations/001.sql", true),
    ("**/*.snap", "x.snap/a", false),
    ("app/?id?/*.tsx", "app/[id]/page.tsx", true),
    // VAL-5d
    ("AGENTS.md", "agents.MD", true),
    ("AGENTS.md", "AGENT\u{17F}.md", true),
    (".github/**", ".GitHub/workflows/x.yml", true),
    ("stra\u{DF}e", "STRASSE", true),
    ("\u{E9}.md", "E\u{301}.md", true),
    ("fi", "\u{FB01}", true),
    ("stra?e", "stra\u{DF}e", false),
    ("stra??e", "stra\u{DF}e", true),
    ("a", "\u{FF41}", false),
    ("i", "\u{130}", false),
    ("/Cargo.lock", "cargo.lock", true),
    ("AGENTS.md", "AGENTS~1.MD", false),
    ("AGENTS.md", "AGENTS.md\u{200C}", false),
    ("AGENTS.md", "AGENTS.md.", false),
];

/// The 55 pairs of the sketch of probe P-29, with the answer it gave, which
/// is the answer of the specification (`docs/research/probes.md`, P-29).
const P29_PAIRS: &[(&str, &str, bool)] = &[
    ("Cargo.toml", "crates/factory-core/Cargo.toml", true),
    ("crates/**", "vendor/crates/a.rs", true),
    ("SPEC.md", "docs/specs/billing/spec.md", true),
    ("/SPEC.md", "SPEC.md", true),
    ("/SPEC.md", "spec.md", true),
    ("/SPEC.md", "docs/SPEC.md", false),
    ("/crates/**", "vendor/crates/a.rs", false),
    ("*.snap", "x/a.snap", true),
    ("/*.snap", "x/a.snap", false),
    ("/*.snap", "a.snap", true),
    ("**/*.snap", "a.snap", true),
    ("/**/*.snap", "a.snap", true),
    ("/**/*.snap", "x/y/a.snap", true),
    ("crates/**", "crates/a/b.rs", true),
    ("crates/**", "crates", false),
    ("/crates/**", "crates", false),
    ("a/**/b", "a/b", true),
    ("a/**/b", "a/x/y/b", true),
    ("a/**/b", "a/x/y/c", false),
    ("**", "a", true),
    ("/**", "a/b", true),
    ("a?b", "a/b", false),
    ("a?b", "axb", true),
    ("a?b", "ab", false),
    ("a*b", "ab", true),
    ("a*b", "a/b", false),
    ("*", ".hidden", true),
    ("docs/*", "docs/.hidden", true),
    ("docs/*", "docs/a/b.md", false),
    ("app/?id?/*.tsx", "app/[id]/page.tsx", true),
    ("?", "\u{E9}", true),
    ("?", "e\u{301}", true),
    ("?", "x\u{323}\u{307}\u{301}", false),
    ("migrations", "migrations/001.sql", false),
    ("migrations", "db/migrations", true),
    ("migrations/**", "migrations/001.sql", true),
    ("migrations/**", "db/migrations/001.sql", true),
    ("AGENTS.md", "agents.MD", true),
    ("AGENTS.md", "AGENT\u{17F}.md", true),
    (".github/**", ".GitHub/workflows/x.yml", true),
    (".github/**", ".github/wor\u{212A}flows/x.yml", true),
    ("stra\u{DF}e", "STRASSE", true),
    ("STRASSE", "stra\u{DF}e", true),
    ("stra?e", "stra\u{DF}e", false),
    ("stra??e", "stra\u{DF}e", true),
    ("\u{E9}.md", "E\u{301}.md", true),
    ("fi", "\u{FB01}", true),
    ("a", "\u{FF41}", false),
    ("i", "\u{130}", false),
    ("I", "\u{131}", false),
    ("\u{3C3}", "\u{3C2}", true),
    ("\u{1F80}", "\u{1F08}\u{399}", true),
    ("\u{3B1}\u{345}\u{301}", "\u{1FB4}", true),
    (".git", ".g\u{200C}it", false),
    ("AGENTS.md", "AGENTS.md.", false),
];

/// The paths of the sketch of P-29 that are not valid UTF-8 (VAL-5d).
const P29_ILL_FORMED: &[(&str, &[u8], bool)] = &[
    ("*.md", b"a\xFF.md", true),
    ("a?.md", b"a\xFF.md", true),
    ("a.md", b"a\xFF.md", false),
];

/// More cases of the wildcards, for the edges that the tables above do not
/// reach: a `*` that has to give back what it took, a `**` before a last
/// `**`, and paths shorter or longer than the pattern.
const WILDCARDS: &[(&str, &str, bool)] = &[
    ("*a*b", "xaxab", true),
    ("*a*b", "xaxa", false),
    ("a*", "a", true),
    ("*a", "a", true),
    ("a*", "b", false),
    ("?", "", false),
    ("??", "a", false),
    ("**", "a/b/c", true),
    ("a/**", "a", false),
    ("a/**", "x/a/b", true),
    ("/a/**", "x/a/b", false),
    ("/a/**/**", "a/b", true),
    ("/a/**/**", "a", false),
    ("/**/a", "a", true),
    ("/**/a", "x/y/a", true),
    ("/**/a", "x/y/b", false),
    ("/a/b", "a", false),
    ("/a", "a/b", false),
    ("a/b", "x/a/b", true),
    ("a/b", "a/b/c", false),
    ("a/*/c", "a/b/c", true),
    ("a/*/c", "a/c", false),
    ("/a/**/b/**/c", "a/x/b/y/z/c", true),
    ("/a/**/b/**/c", "a/x/c", false),
];

fn answer(pattern: &str, path: &str) -> bool {
    read(pattern).matches(path)
}

fn wrong<'a>(table: &[(&'a str, &'a str, bool)]) -> Vec<(&'a str, &'a str)> {
    table
        .iter()
        .filter(|(pattern, path, expected)| answer(pattern, path) != *expected)
        .map(|(pattern, path, _)| (*pattern, *path))
        .collect()
}

#[test]
fn the_examples_of_val_5b_to_val_5d_match_as_they_say() {
    assert_eq!(wrong(EXAMPLES), Vec::<(&str, &str)>::new());
}

#[test]
fn the_pairs_of_p29_match_as_the_sketch_answered() {
    assert_eq!(P29_PAIRS.len(), 55);
    assert_eq!(wrong(P29_PAIRS), Vec::<(&str, &str)>::new());
}

#[test]
fn the_wildcards_match_at_their_edges() {
    assert_eq!(wrong(WILDCARDS), Vec::<(&str, &str)>::new());
}

#[test]
fn a_path_that_is_not_utf8_is_matched_with_replacement_characters() {
    for (pattern, path, expected) in P29_ILL_FORMED {
        let read = read(pattern);
        assert_eq!(read.matches_bytes(path), *expected, "{pattern:?}");
    }
}

/// A pattern of many `*` against a long path that it does not match: a
/// search that backtracks takes exponential time here, and the matcher of
/// VAL-5c takes at most the product of the lengths.
#[test]
fn the_work_of_a_match_is_bounded() {
    let pattern = read(&format!("{}b", "*a".repeat(40)));
    assert!(!pattern.matches(&"a".repeat(4000)));
    let pattern = read(&format!("{}b", "**/a/".repeat(40)));
    assert!(!pattern.matches(&["a"; 400].join("/")));
}

/// The patterns of P-29 that VAL-5c says cannot be read, each with what is
/// wrong with it.
const UNREADABLE: &[(&str, Unreadable)] = &[
    ("", Unreadable::NamesNothing),
    ("/", Unreadable::NamesNothing),
    ("migrations/", Unreadable::EndsInSlash),
    ("/migrations/", Unreadable::EndsInSlash),
    ("a//b", Unreadable::EmptyComponent),
    ("a//", Unreadable::EmptyComponent),
    ("//", Unreadable::EmptyComponent),
    ("a[/", Unreadable::Reserved('[')),
    ("//a", Unreadable::EmptyComponent),
    ("./a", Unreadable::DotComponent),
    ("a/.", Unreadable::DotComponent),
    ("a/../b", Unreadable::DotComponent),
    ("..", Unreadable::DotComponent),
    ("a**b", Unreadable::DoubleStarInComponent),
    ("**a", Unreadable::DoubleStarInComponent),
    ("a/***", Unreadable::DoubleStarInComponent),
    ("[a-c].rs", Unreadable::Reserved('[')),
    ("a]", Unreadable::Reserved(']')),
    ("{a,b}.rs", Unreadable::Reserved('{')),
    ("a}", Unreadable::Reserved('}')),
    ("a\\b", Unreadable::Reserved('\\')),
    ("\\*.rs", Unreadable::Reserved('\\')),
];

/// The patterns of P-29 that VAL-5c reads.
const READABLE: &[&str] = &[
    "**",
    "/**",
    "a/**/**/b",
    "*",
    "a b",
    "#a",
    "!a",
    ".factory/**",
    "AGENTS.md",
    "docs/specs/**",
    "target/**",
    "/docs/**",
    "**/*.snap",
    "/Cargo.lock",
    "a\u{301}",
    "a\u{7}b",
    "...",
    ".a",
];

#[test]
fn a_pattern_that_cannot_be_read_is_refused_with_what_is_wrong() {
    for (pattern, reason) in UNREADABLE {
        let error = PathPattern::new(pattern).expect_err(pattern);
        assert_eq!(error.pattern(), *pattern);
        assert_eq!(error.reason(), *reason, "{pattern:?}");
    }
}

#[test]
fn a_pattern_of_the_grammar_is_read() {
    for pattern in READABLE {
        let read = read(pattern);
        assert_eq!(read.as_str(), *pattern);
        assert_eq!(read.to_string(), *pattern);
        assert_eq!(pattern.parse::<PathPattern>(), Ok(read));
    }
}

#[test]
fn the_error_names_the_pattern_and_what_is_wrong() {
    let error = PathPattern::new("migrations/").expect_err("ends in /");
    assert_eq!(
        error.to_string(),
        "the path pattern `migrations/` cannot be read: it ends in `/`; everything below a directory is written `migrations/**`"
    );
    let error = PathPattern::new("a[b").expect_err("reserved");
    assert_eq!(
        error.to_string(),
        "the path pattern `a[b` cannot be read: it holds `[`, which is reserved; a path that holds it is named with `?` in its place"
    );
}

/// A name with no wildcard and no reserved character, from letters that
/// differ only in case or in their spelling, so that a path often holds the
/// pattern in another spelling.
fn literal_name() -> impl Strategy<Value = String> {
    let pieces = prop_oneof![
        Just("a"),
        Just("A"),
        Just("s"),
        Just("\u{17F}"),
        Just("ss"),
        Just("\u{DF}"),
        Just("\u{E9}"),
        Just("e\u{301}"),
        Just("E\u{301}"),
        Just("."),
        Just("k"),
        Just("\u{212A}"),
    ];
    prop::collection::vec(pieces, 1..4)
        .prop_map(|pieces| pieces.concat())
        .prop_filter("not `.` or `..`", |name| name != "." && name != "..")
}

fn literal_pattern() -> impl Strategy<Value = String> {
    prop::collection::vec(literal_name(), 1..3).prop_map(|names| names.join("/"))
}

/// A path whose last components are often the components of a pattern.
fn path_around(pattern: Vec<String>) -> impl Strategy<Value = String> {
    (
        prop::collection::vec(literal_name(), 0..3),
        prop::bool::ANY,
        prop::collection::vec(literal_name(), 0..2),
    )
        .prop_map(move |(before, holds, after)| {
            let mut names = before;
            if holds {
                names.extend(pattern.iter().cloned());
            }
            names.extend(after);
            if names.is_empty() {
                names.push("a".to_owned());
            }
            names.join("/")
        })
}

/// A pattern of the grammar over a small alphabet, so that its wildcards
/// often meet a path that they match.
fn pattern() -> impl Strategy<Value = String> {
    let component = prop_oneof![
        Just("a"),
        Just("b"),
        Just("ab"),
        Just("*"),
        Just("?"),
        Just("**"),
        Just("a*"),
        Just("*b"),
        Just("?a"),
        Just("\u{E9}"),
        Just("?*?"),
    ];
    prop::collection::vec(component, 1..5).prop_map(|names| names.join("/"))
}

/// A path over the same alphabet, with spellings that are canonically
/// equivalent to one another.
fn path() -> impl Strategy<Value = String> {
    let component = prop_oneof![
        Just("a"),
        Just("b"),
        Just("ab"),
        Just("bb"),
        Just("A"),
        Just("\u{E9}"),
        Just("e\u{301}"),
        Just("\u{C9}"),
        Just("a\u{323}\u{307}"),
        Just("a\u{307}\u{323}"),
        Just("\u{1FB4}"),
        Just("\u{3B1}\u{345}\u{301}"),
        Just("\u{212B}"),
    ];
    prop::collection::vec(component, 1..6).prop_map(|names| names.join("/"))
}

proptest! {
    /// An unanchored pattern without a wildcard matches a path exactly when
    /// the two fold to the same string or the folded path ends in a `/` and
    /// the folded pattern (19.4).
    #[test]
    fn a_pattern_without_a_wildcard_matches_the_path_that_ends_in_it(
        (pattern, path) in literal_pattern().prop_flat_map(|pattern| {
            let names = pattern.split('/').map(str::to_owned).collect();
            (Just(pattern), path_around(names))
        })
    ) {
        let (folded_pattern, folded_path) = (fold(&pattern), fold(&path));
        let expected = folded_path == folded_pattern
            || folded_path.ends_with(&format!("/{folded_pattern}"));
        prop_assert_eq!(read(&pattern).matches(&path), expected);
    }

    /// An anchored pattern matches nothing that the same pattern without its
    /// `/` does not (19.4).
    #[test]
    fn the_anchor_only_narrows(pattern in pattern(), path in path()) {
        let anchored = read(&format!("/{pattern}"));
        prop_assert!(!anchored.matches(&path) || read(&pattern).matches(&path));
    }

    /// Canonically equivalent spellings of a path get the same answer from
    /// every pattern (19.4).
    #[test]
    fn canonically_equivalent_spellings_get_one_answer(
        pattern in pattern(),
        anchored in prop::bool::ANY,
        path in path(),
    ) {
        let pattern = read(&if anchored { format!("/{pattern}") } else { pattern });
        let answer = pattern.matches(&path);
        let nfd = DecomposingNormalizerBorrowed::new_nfd().normalize(&path);
        let nfc = ComposingNormalizerBorrowed::new_nfc().normalize(&path);
        prop_assert_eq!(pattern.matches(&nfd), answer);
        prop_assert_eq!(pattern.matches(&nfc), answer);
    }
}
