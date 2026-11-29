//! The section parser of SPEC WI-1: the four bodies of probe P-4 as fixtures
//! (WI-1b), and the cases of WI-1 and WI-1a that the bodies leave out.
//!
//! The fixtures under `fixtures/p-4/` are the bodies as GitHub returned them,
//! byte for byte, from the branch `prototype/issue-form-probe` at commit
//! `36aa497`. The issue of the scratch repository names each file.

use factory_core::issue::{Repeated, SectionName, parse, sections};

const ISSUE_1: &str = include_str!("fixtures/p-4/issue-1.txt");
const ISSUE_2: &str = include_str!("fixtures/p-4/issue-2.txt");
const ISSUE_3: &str = include_str!("fixtures/p-4/issue-3.txt");
const ISSUE_4: &str = include_str!("fixtures/p-4/issue-4.txt");

/// The text of the section of that name, from a body with no repeated name.
fn text(body: &str, name: SectionName) -> Option<&str> {
    let parsed = parse(body).unwrap_or_else(|repeated| panic!("{repeated:?}"));
    parsed.get(name).map(|section| section.text)
}

#[test]
fn the_body_with_only_the_required_fields_gives_them_and_four_empty_sections() {
    let parsed = parse(ISSUE_2).unwrap_or_else(|repeated| panic!("{repeated:?}"));
    let outcome = parsed.get(SectionName::Outcome).unwrap();
    assert_eq!(outcome.text, "The typo in the README is fixed.");
    assert!(!outcome.is_empty());
    let criteria = parsed.get(SectionName::AcceptanceCriteria).unwrap();
    assert_eq!(
        criteria.text,
        "- AC-1 (review): WHEN the README is read THE SYSTEM SHALL spell `factory` correctly."
    );
    for name in [
        SectionName::SpecRefs,
        SectionName::Context,
        SectionName::OutOfScope,
        SectionName::StopConditions,
    ] {
        let section = parsed.get(name).unwrap();
        assert_eq!(section.text, "_No response_");
        assert!(section.is_empty(), "{name:?}");
    }
}

#[test]
fn the_body_with_every_field_filled_gives_every_field_as_submitted() {
    let fields = [
        (
            SectionName::Outcome,
            "`sf issue lint` reports a missing section by its heading text. The message names the form field the operator has to fill.",
        ),
        (SectionName::SpecRefs, "WI-1, SPEC.md section 6.4"),
        (
            SectionName::Context,
            "Likely involved:\n\n- `crates/factory-core/src/issue.rs`\n- `crates/factory-cli/src/main.rs`\n  - the `lint` subcommand only\n\nBackground: https://example.com/design-note\n\n```text\nerror: section \"Stop conditions\" is empty\n```",
        ),
        (
            SectionName::AcceptanceCriteria,
            "- AC-1 (test): WHEN a required section is missing THE SYSTEM SHALL name its heading in the lint output.\n- AC-2 (review): WHEN every section is present THE SYSTEM SHALL print nothing and exit 0.",
        ),
        (
            SectionName::OutOfScope,
            "1. The dispatcher.\n2. The status comment.",
        ),
        (
            SectionName::StopConditions,
            "* The headings of the form changed on GitHub's side.\n* A section appears twice.",
        ),
    ];
    for (name, submitted) in fields {
        assert_eq!(text(ISSUE_3, name), Some(submitted), "{name:?}");
    }
}

#[test]
fn the_body_with_headings_of_the_forms_names_reports_the_names_that_repeat() {
    // Outcome: the form's, one typed into Context, and `### outcome`,
    // `### Outcome ###` and ` ### Outcome` in Stop conditions. Acceptance
    // criteria: one typed into Context, and the form's (P-4).
    assert_eq!(
        parse(ISSUE_1),
        Err(Repeated {
            names: vec![
                (SectionName::Outcome, 5),
                (SectionName::AcceptanceCriteria, 2),
            ],
        })
    );
}

#[test]
fn the_body_with_headings_of_the_forms_names_has_no_heading_in_a_fence_or_indented_four() {
    let names: Vec<SectionName> = sections(ISSUE_1).iter().map(|s| s.name).collect();
    // `### Stop conditions` inside the fence of Context, `    ### Outcome`
    // and `###Outcome` are no headings.
    assert_eq!(
        names,
        [
            SectionName::Outcome,
            SectionName::SpecRefs,
            SectionName::Context,
            SectionName::AcceptanceCriteria,
            SectionName::Outcome,
            SectionName::AcceptanceCriteria,
            SectionName::OutOfScope,
            SectionName::StopConditions,
            SectionName::Outcome,
            SectionName::Outcome,
            SectionName::Outcome,
        ]
    );
}

#[test]
fn the_first_outcome_keeps_its_carriage_return_and_its_spaces_and_drops_its_blank_lines() {
    let outcome = sections(ISSUE_1)[0];
    assert_eq!(
        outcome.text,
        "  Two blank lines came before this line, which starts with two spaces and ends with two.  \nThis line ends with three spaces.   \nThis line ends with a carriage return and a line feed.\r\nThe field ends with three blank lines."
    );
}

#[test]
fn a_field_of_spaces_and_line_breaks_and_a_typed_no_response_are_empty() {
    let all = sections(ISSUE_1);
    let spec_refs = all[1];
    assert_eq!(spec_refs.name, SectionName::SpecRefs);
    assert!(spec_refs.is_empty());
    let out_of_scope = all[6];
    assert_eq!(out_of_scope.name, SectionName::OutOfScope);
    assert_eq!(out_of_scope.text, "");
    assert!(out_of_scope.is_empty());
}

/// A case, its body, and the sections read from it.
type Case = (
    &'static str,
    &'static str,
    &'static [(SectionName, &'static str)],
);

/// Bodies of one case of WI-1 each, and the sections read from them, as
/// pairs of a name and a text.
#[test]
fn the_cases_of_wi_1_that_the_fixtures_leave_out() {
    use SectionName::{AcceptanceCriteria, Context, Outcome, SpecRefs};
    let cases: &[Case] = &[
        (
            "text before the first section belongs to none",
            "Intro\n### Outcome\nx",
            &[(Outcome, "x")],
        ),
        (
            "a heading line that ends in a carriage return",
            "### Outcome\r\nx\r\n### Context\r\ny\r\n",
            &[(Outcome, "x"), (Context, "y")],
        ),
        (
            "a heading after a tab",
            "###\tOutcome\nx",
            &[(Outcome, "x")],
        ),
        (
            "a heading in capitals",
            "### SPEC REFS\nx",
            &[(SpecRefs, "x")],
        ),
        (
            "three spaces before a heading",
            "   ### Outcome\nx",
            &[(Outcome, "x")],
        ),
        (
            "a closing run after a tab",
            "### Outcome\t##\nx",
            &[(Outcome, "x")],
        ),
        (
            "a closing run without a space before it is text",
            "### Outcome#\nx",
            &[],
        ),
        ("another word after the name", "### Outcome now\nx", &[]),
        (
            "a level-4 heading is part of its section",
            "### Outcome\n#### Context\nx",
            &[(Outcome, "#### Context\nx")],
        ),
        (
            "a level-2 heading is part of its section",
            "### Outcome\n## Context\nx",
            &[(Outcome, "## Context\nx")],
        ),
        (
            "a section with no line runs to the end",
            "### Outcome",
            &[(Outcome, "")],
        ),
        (
            "a fence of tildes closed by backticks stays open",
            "### Outcome\n~~~\n```\n### Context\n",
            &[(Outcome, "~~~\n```\n### Context")],
        ),
        (
            "a shorter run does not close a fence",
            "### Outcome\n````\n```\n### Context\n",
            &[(Outcome, "````\n```\n### Context")],
        ),
        (
            "a longer run closes a fence",
            "### Outcome\n```\n````\n### Context\ny",
            &[(Outcome, "```\n````"), (Context, "y")],
        ),
        (
            "a run with text after it does not close a fence",
            "### Outcome\n```\n``` x\n### Context\n",
            &[(Outcome, "```\n``` x\n### Context")],
        ),
        (
            "a closing run with spaces after it closes a fence",
            "### Outcome\n```\n```  \n### Context\ny",
            &[(Outcome, "```\n```  "), (Context, "y")],
        ),
        (
            "a closing run indented three closes a fence",
            "### Outcome\n```\n   ```\n### Context\ny",
            &[(Outcome, "```\n   ```"), (Context, "y")],
        ),
        (
            "a run indented four does not close a fence",
            "### Outcome\n```\n    ```\n### Context\n",
            &[(Outcome, "```\n    ```\n### Context")],
        ),
        (
            "a run indented four opens no fence",
            "### Outcome\n    ```\n### Context\ny",
            &[(Outcome, "    ```"), (Context, "y")],
        ),
        (
            "two backticks open no fence",
            "### Outcome\n``\n### Context\ny",
            &[(Outcome, "``"), (Context, "y")],
        ),
        (
            "backticks with a backtick after them open no fence",
            "### Outcome\n``` a`b\n### Context\ny",
            &[(Outcome, "``` a`b"), (Context, "y")],
        ),
        (
            "tildes with a backtick after them open a fence",
            "### Outcome\n~~~ a`b\n### Context\n",
            &[(Outcome, "~~~ a`b\n### Context")],
        ),
        (
            "a fence before the first section hides a heading",
            "```\n### Outcome\n```\n### Acceptance criteria\nx",
            &[(AcceptanceCriteria, "x")],
        ),
    ];
    for &(case, body, expected) in cases {
        let read: Vec<(SectionName, &str)> =
            sections(body).iter().map(|s| (s.name, s.text)).collect();
        assert_eq!(read, expected, "{case}");
    }
}

#[test]
fn an_empty_body_has_no_section() {
    assert_eq!(sections(""), []);
}

#[test]
fn a_name_that_repeats_once_is_reported_with_its_count() {
    assert_eq!(
        parse("### Context\na\n### Outcome\nb\n### context\nc"),
        Err(Repeated {
            names: vec![(SectionName::Context, 2)],
        })
    );
}

#[test]
fn no_response_with_white_space_around_it_is_empty_and_more_text_is_not() {
    let empty = sections("### Outcome\n  _No response_ \t");
    assert!(empty[0].is_empty());
    let full = sections("### Outcome\n_No response_ but more");
    assert!(!full[0].is_empty());
}

#[test]
fn the_body_with_a_fence_left_open_has_no_stop_conditions_section() {
    let parsed = parse(ISSUE_4).unwrap_or_else(|repeated| panic!("{repeated:?}"));
    assert_eq!(parsed.get(SectionName::StopConditions), None);
    assert_eq!(
        text(ISSUE_4, SectionName::AcceptanceCriteria),
        Some(
            "- AC-1 (review): WHEN a fence is made of tildes THE SYSTEM SHALL treat it as a fence.\n\n~~~\n### Outcome\n~~~"
        )
    );
    // Out of scope runs on to the end of the body: 111 characters where 31
    // were submitted (P-4).
    let out_of_scope = text(ISSUE_4, SectionName::OutOfScope).unwrap();
    assert_eq!(out_of_scope.len(), 111);
    assert!(out_of_scope.starts_with("```\nThis fence is never closed.\n\n### Stop conditions\n"));
    assert_eq!(text(ISSUE_4, SectionName::Outcome), Some("   sdfsdf"));
    assert_eq!(text(ISSUE_4, SectionName::Context), Some("line 1\nline 2"));
}
