//! The `CODEOWNERS` entries of SPEC VAL-3a: the rule of translation, with the
//! forms that probe P-28 observed, and the comparison of a file's last lines
//! with the entries of the three lists.

use factory_core::codeowners::{Mismatch, compare, entry};
use factory_core::policy::Policy;

const OWNER: &str = "@operator";

#[test]
fn an_unanchored_pattern_is_written_with_a_leading_double_star() {
    // Copied as it stands, `crates/**` owned nothing under `vendor/crates/`.
    assert_eq!(
        entry("crates/**", OWNER).as_deref(),
        Some("**/crates/** @operator")
    );
    assert_eq!(
        entry("AGENTS.md", OWNER).as_deref(),
        Some("**/AGENTS.md @operator")
    );
}

#[test]
fn an_anchored_pattern_is_written_as_it_is() {
    assert_eq!(
        entry("/GLOSSARY.md", OWNER).as_deref(),
        Some("/GLOSSARY.md @operator")
    );
    assert_eq!(entry("/.*/**", OWNER).as_deref(), Some("/.*/** @operator"));
}

#[test]
fn a_space_a_tab_and_a_hash_are_escaped() {
    // Unescaped, `**/#hash.md` was read as `**/` with no owner.
    assert_eq!(
        entry("#hash.md", OWNER).as_deref(),
        Some("**/\\#hash.md @operator")
    );
    assert_eq!(
        entry("/a b\tc.md", OWNER).as_deref(),
        Some("/a\\ b\\\tc.md @operator")
    );
}

#[test]
fn the_question_mark_and_the_letter_case_are_kept() {
    assert_eq!(
        entry("a?B.md", OWNER).as_deref(),
        Some("**/a?B.md @operator")
    );
}

#[test]
fn a_pattern_with_a_line_break_has_no_entry() {
    assert_eq!(entry("a\nb", OWNER), None);
    assert_eq!(entry("a\rb", OWNER), None);
}

fn policy(paths: &str) -> Policy {
    let text = format!(
        "schema_version = 1\necosystem = \"rust\"\n\
         [verify]\ncommands = [\"cargo test\"]\n{paths}"
    );
    Policy::parse(text.as_bytes()).unwrap_or_else(|error| panic!("{error}"))
}

/// The entries of the built-in list of the `rust` implementation, in no order
/// that the comparison reads.
const BUILT_IN: &[&str] = &[
    "**/.factory/** @operator",
    "**/AGENTS.md @operator",
    "**/CLAUDE.md @operator",
    "**/CLAUDE.local.md @operator",
    "**/.claude/** @operator",
    "**/.mcp.json @operator",
    "**/.github/** @operator",
    "**/CODEOWNERS @operator",
    "**/.gitattributes @operator",
    "**/.gitignore @operator",
    "**/docs/specs/** @operator",
    "**/deny.toml @operator",
    "**/clippy.toml @operator",
    "**/rust-toolchain.toml @operator",
    "**/.cargo/** @operator",
    "**/.clippy.toml @operator",
    "**/rust-toolchain @operator",
    "**/.deny.toml @operator",
    "**/deny.exceptions.toml @operator",
    "**/.deny.exceptions.toml @operator",
    "**/rustfmt.toml @operator",
    "**/.rustfmt.toml @operator",
    "**/nextest.toml @operator",
];

fn file(head: &str, entries: &[&str]) -> String {
    let mut text = head.to_owned();
    for line in entries {
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn with_lists() -> (Policy, Vec<&'static str>) {
    let policy = policy(
        "[instructions]\ndirectories = [\"/GLOSSARY.md\"]\n\
         [paths]\nprotected_extra = [\"crates/**\", \"/.*\"]\n",
    );
    let mut entries = BUILT_IN.to_vec();
    entries.extend([
        "/GLOSSARY.md @operator",
        "**/crates/** @operator",
        "/.* @operator",
    ]);
    (policy, entries)
}

#[test]
fn a_file_that_ends_in_the_entries_of_the_three_lists_passes_in_any_order() {
    let (policy, mut entries) = with_lists();
    entries.reverse();
    let text = file("# The repository's own.\n/docs/ @someone\n\n", &entries);
    assert_eq!(compare(&text, &policy, OWNER), Ok(()));
}

#[test]
fn a_missing_entry_is_reported_by_its_pattern() {
    let (policy, entries) = with_lists();
    let without: Vec<&str> = entries
        .iter()
        .copied()
        .filter(|line| *line != "**/crates/** @operator")
        .collect();
    let text = file("", &without);
    let mismatch = compare(&text, &policy, OWNER).expect_err("an entry is missing");
    assert_eq!(mismatch.missing, ["crates/**"]);
}

#[test]
fn a_line_among_the_entries_that_is_none_of_them_is_reported() {
    // A later line decides the owner, so a line of the repository's own
    // among the entries could take a protected path from the operator.
    let (policy, entries) = with_lists();
    let mut lines = entries.clone();
    lines.insert(3, "**/crates/** @someone");
    let text = file("", &lines);
    let mismatch = compare(&text, &policy, OWNER).expect_err("a stray line");
    assert_eq!(
        mismatch,
        Mismatch {
            missing: vec![".factory/**".to_owned()],
            unexpected: vec!["**/crates/** @someone".to_owned()],
        }
    );
}

#[test]
fn an_entry_for_another_owner_is_no_entry() {
    let (policy, entries) = with_lists();
    let text = file("", &entries);
    let mismatch = compare(&text, &policy, "@someone").expect_err("another owner");
    assert_eq!(mismatch.missing.len(), entries.len());
}

#[test]
fn a_pattern_that_two_lists_name_has_one_entry() {
    let policy = policy("[paths]\nprotected_extra = [\"AGENTS.md\"]\n");
    let text = file("", BUILT_IN);
    let mut instructions = BUILT_IN.to_vec();
    instructions.push("/docs/** @operator");
    // The default instruction directory is `/docs/**` (AG-2a).
    let text_with_default = file("", &instructions);
    assert!(compare(&text, &policy, OWNER).is_err());
    assert_eq!(compare(&text_with_default, &policy, OWNER), Ok(()));
}
