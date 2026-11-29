//! The title that the host generates for a pull request (SPEC 9.4), and the
//! rules that the claim holds an issue to before the readiness lint is
//! enforced (WI-4): each rule alone and with another, with every failed rule
//! in the answer (19.4).

use factory_core::issue::{
    ClaimRule, Failed, FailedLine, Method, Reason, Repeated, SectionName, claim_rules,
    pull_request_title,
};
use factory_core::snapshot::BODY_CAP;

#[test]
fn a_title_without_a_reference_is_its_own_pull_request_title() {
    assert_eq!(
        pull_request_title("Fix the crash on empty input"),
        "Fix the crash on empty input"
    );
}

const OUTCOME_AND_CRITERION: &str = "### Outcome\n\nIt works.\n\n### Acceptance criteria\n\n- AC-1 (test): WHEN x THE SYSTEM SHALL y.";

#[test]
fn an_issue_that_holds_to_every_rule_gives_its_title_outcome_and_criteria() {
    let claimable = claim_rules("Fix #3 the thing", OUTCOME_AND_CRITERION).unwrap();
    assert_eq!(claimable.title, "Fix  the thing");
    assert_eq!(claimable.outcome, "It works.");
    assert_eq!(claimable.criteria.len(), 1);
    assert_eq!(claimable.criteria[0].id, 1);
    assert_eq!(claimable.criteria[0].method, Method::Test);
    assert_eq!(
        claimable.sections.get(SectionName::Outcome).map(|s| s.text),
        Some("It works.")
    );
}

#[test]
fn a_generated_title_with_a_skip_token_fails() {
    assert_eq!(
        claim_rules("[no ci] tidy", OUTCOME_AND_CRITERION).map(|_| ()),
        Err(vec![ClaimRule::TitleNotFit {
            title: "[no ci] tidy".to_owned(),
            skip_token: Some("[no ci]"),
        }])
    );
}

#[test]
fn a_skip_token_that_the_removal_of_a_reference_joins_fails() {
    assert_eq!(
        claim_rules("[skip #4ci]", OUTCOME_AND_CRITERION).map(|_| ()),
        Err(vec![ClaimRule::TitleNotFit {
            title: "[skip ci]".to_owned(),
            skip_token: Some("[skip ci]"),
        }])
    );
}

#[test]
fn a_generated_title_of_white_space_alone_fails() {
    assert_eq!(
        claim_rules("#12 \u{3000}", OUTCOME_AND_CRITERION).map(|_| ()),
        Err(vec![ClaimRule::TitleNotFit {
            title: " \u{3000}".to_owned(),
            skip_token: None,
        }])
    );
}

#[test]
fn the_cap_of_the_body_is_32_kib() {
    assert_eq!(BODY_CAP, 32_768);
}

#[test]
fn a_body_at_the_cap_holds_and_one_byte_over_it_fails() {
    let context = "### Context\n";
    let padding = "x".repeat(BODY_CAP - context.len() - 1 - OUTCOME_AND_CRITERION.len());
    let at = format!("{context}{padding}\n{OUTCOME_AND_CRITERION}");
    assert_eq!(at.len(), BODY_CAP);
    assert!(claim_rules("t", &at).is_ok());
    let over = format!("{context}{padding}x\n{OUTCOME_AND_CRITERION}");
    assert_eq!(
        claim_rules("t", &over).map(|_| ()),
        Err(vec![ClaimRule::BodyTooLarge {
            bytes: BODY_CAP + 1
        }])
    );
}

#[test]
fn a_name_that_repeats_fails_and_no_section_is_read() {
    let body = format!("{OUTCOME_AND_CRITERION}\n### Outcome\n");
    assert_eq!(
        claim_rules("t", &body).map(|_| ()),
        Err(vec![ClaimRule::RepeatedNames(Repeated {
            names: vec![(SectionName::Outcome, 2)],
        })])
    );
}

#[test]
fn an_outcome_that_is_missing_or_empty_fails() {
    let criterion = "### Acceptance criteria\n- AC-1 (test): s";
    assert_eq!(
        claim_rules("t", criterion).map(|_| ()),
        Err(vec![ClaimRule::NoOutcome])
    );
    assert_eq!(
        claim_rules("t", &format!("### Outcome\n_No response_\n{criterion}")).map(|_| ()),
        Err(vec![ClaimRule::EmptyOutcome])
    );
}

#[test]
fn a_criteria_section_that_is_missing_empty_or_fails_wi_3_fails() {
    assert_eq!(
        claim_rules("t", "### Outcome\nx").map(|_| ()),
        Err(vec![ClaimRule::NoAcceptanceCriteria])
    );
    assert_eq!(
        claim_rules(
            "t",
            "### Outcome\nx\n### Acceptance criteria\n_No response_"
        )
        .map(|_| ()),
        Err(vec![ClaimRule::Criteria(Failed {
            lines: vec![],
            no_criterion: true,
        })])
    );
    assert_eq!(
        claim_rules(
            "t",
            "### Outcome\nx\n### Acceptance criteria\n- AC-1 (test): s\nprose"
        )
        .map(|_| ()),
        Err(vec![ClaimRule::Criteria(Failed {
            lines: vec![FailedLine {
                number: 2,
                reason: Reason::NotACriterion,
            }],
            no_criterion: false,
        })])
    );
}

#[test]
fn every_rule_that_fails_is_named_and_not_the_first_alone() {
    let body = format!("### Context\n{}", "x".repeat(BODY_CAP));
    assert_eq!(
        claim_rules("[ci skip] #1", &body).map(|_| ()),
        Err(vec![
            ClaimRule::TitleNotFit {
                title: "[ci skip] ".to_owned(),
                skip_token: Some("[ci skip]"),
            },
            ClaimRule::BodyTooLarge {
                bytes: BODY_CAP + "### Context\n".len(),
            },
            ClaimRule::NoOutcome,
            ClaimRule::NoAcceptanceCriteria,
        ])
    );
}

#[test]
fn a_repeated_name_is_named_beside_the_title_and_the_size() {
    let body = format!("### Outcome\n### Outcome\n{}", "x".repeat(BODY_CAP));
    let failed = claim_rules("   ", &body).map(|_| ()).unwrap_err();
    assert_eq!(failed.len(), 3);
    assert!(matches!(failed[0], ClaimRule::TitleNotFit { .. }));
    assert!(matches!(failed[1], ClaimRule::BodyTooLarge { .. }));
    assert!(matches!(failed[2], ClaimRule::RepeatedNames(_)));
}
