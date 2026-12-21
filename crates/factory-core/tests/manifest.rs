//! The criterion evaluation of the evidence manifest (11.6) as a table.

use factory_core::implementer::{CriterionResult, CriterionState};
use factory_core::issue::criteria;
use factory_core::manifest::{Evaluation, evaluate, passes};
use factory_core::reviewer::{Confidence, CriterionVerdict};

fn result(id: &str, state: CriterionState, evidence: &str) -> CriterionResult {
    CriterionResult {
        id: id.to_owned(),
        state,
        evidence: evidence.to_owned(),
    }
}

/// Each criterion is evaluated on the implementer's state, by its id; a
/// `manual` one is left to the human reviewer whatever the state; the
/// criteria keep the order of the issue.
#[test]
fn each_criterion_is_evaluated_on_the_implementers_state() {
    let section = "- AC-3 (test): a\n- AC-1 (property): b\n- AC-2 (manual): c\n\
                   - AC-7 (review): d\n- AC-9 (manual): e\n";
    let criteria = criteria(section).unwrap();
    let results = [
        result("AC-1", CriterionState::NotMet, "not yet"),
        result("AC-3", CriterionState::Met, "tests/a.rs:3"),
        result("AC-2", CriterionState::NotMet, "a person looks"),
        result("AC-4", CriterionState::Met, "an id that the issue lacks"),
    ];

    let evaluated = evaluate(&criteria, &results, None);

    let table: Vec<(String, Evaluation, Option<&str>)> = evaluated
        .iter()
        .map(|one| (one.criterion.written_id(), one.evaluation, one.evidence))
        .collect();
    assert_eq!(
        table,
        [
            ("AC-3".to_owned(), Evaluation::Passed, Some("tests/a.rs:3")),
            ("AC-1".to_owned(), Evaluation::NotMet, Some("not yet")),
            (
                "AC-2".to_owned(),
                Evaluation::Manual,
                Some("a person looks")
            ),
            ("AC-7".to_owned(), Evaluation::NoResult, None),
            ("AC-9".to_owned(), Evaluation::Manual, None),
        ]
    );
}

#[test]
fn each_result_has_words_of_the_hosts() {
    assert_eq!(Evaluation::Passed.words(), "passed");
    assert_eq!(Evaluation::NotMet.words(), "not met");
    assert_eq!(Evaluation::NoResult.words(), "no result");
    assert_eq!(Evaluation::Manual.words(), "manual, for the human reviewer");
}

/// VAL-14: the criteria let a pull request be marked ready only where every
/// criterion that is not `manual` passed; a `manual` one, whatever its
/// state, does not hold it back.
#[test]
fn the_criteria_pass_only_where_every_one_that_is_not_manual_passed() {
    let section = "- AC-1 (test): a\n- AC-2 (manual): b\n";
    let criteria = criteria(section).unwrap();
    let met = result("AC-1", CriterionState::Met, "tests/a.rs:3");
    let manual = result("AC-2", CriterionState::NotMet, "a person looks");

    assert!(passes(&evaluate(
        &criteria,
        &[met.clone(), manual.clone()],
        None
    )));
    assert!(passes(&evaluate(
        &criteria,
        std::slice::from_ref(&met),
        None
    )));
    assert!(!passes(&evaluate(
        &criteria,
        std::slice::from_ref(&manual),
        None
    )));
    assert!(!passes(&evaluate(
        &criteria,
        &[result("AC-1", CriterionState::NotMet, "no"), manual],
        None
    )));
}

fn verdict(id: &str, satisfied: bool, confidence: Confidence) -> CriterionVerdict {
    CriterionVerdict {
        id: id.to_owned(),
        satisfied,
        evidence: format!("the reviewer on {id}"),
        confidence,
    }
}

/// 11.6, VAL-14b: where `review` ran for the head, a criterion passes only
/// where the implementer stated it `met` and the reviewer `satisfied`; the
/// reviewer's entry stands beside the implementer's, found by the id, and
/// a `manual` criterion stays the human's whatever the two say.
#[test]
fn where_review_ran_a_criterion_passes_only_where_both_say_so() {
    let section = "- AC-1 (test): a\n- AC-2 (test): b\n- AC-3 (manual): c\n\
                   - AC-4 (review): d\n- AC-5 (test): e\n";
    let criteria = criteria(section).unwrap();
    let results = [
        result("AC-1", CriterionState::Met, "tests/a.rs:3"),
        result("AC-2", CriterionState::Met, "tests/b.rs:4"),
        result("AC-3", CriterionState::NotMet, "a person looks"),
        result("AC-4", CriterionState::NotMet, "not yet"),
        result("AC-5", CriterionState::Met, "tests/e.rs:5"),
    ];
    let review = [
        verdict("AC-4", true, Confidence::Low),
        verdict("AC-3", false, Confidence::Medium),
        verdict("AC-2", false, Confidence::High),
        verdict("AC-1", true, Confidence::High),
        verdict("AC-9", true, Confidence::High),
    ];

    let evaluated = evaluate(&criteria, &results, Some(&review));

    let table: Vec<(String, Evaluation, Option<&str>)> = evaluated
        .iter()
        .map(|one| {
            (
                one.criterion.written_id(),
                one.evaluation,
                one.reviewer.map(|reviewer| reviewer.evidence.as_str()),
            )
        })
        .collect();
    assert_eq!(
        table,
        [
            (
                "AC-1".to_owned(),
                Evaluation::Passed,
                Some("the reviewer on AC-1")
            ),
            (
                "AC-2".to_owned(),
                Evaluation::NotSatisfied,
                Some("the reviewer on AC-2")
            ),
            (
                "AC-3".to_owned(),
                Evaluation::Manual,
                Some("the reviewer on AC-3")
            ),
            (
                "AC-4".to_owned(),
                Evaluation::NotMet,
                Some("the reviewer on AC-4")
            ),
            // A result of the reviewer that left the id out, which the
            // checks refuse (VAL-11a), passes nothing.
            ("AC-5".to_owned(), Evaluation::NoResult, None),
        ]
    );
    assert!(!passes(&evaluated));
    assert_eq!(
        Evaluation::NotSatisfied.words(),
        "not satisfied, said the reviewer"
    );
}

/// 11.6, VAL-14: with the reviewer's part, the criteria let a pull request
/// be marked ready where every criterion that is not `manual` both passed
/// the implementer and satisfied the reviewer; a head for which `review`
/// did not run is evaluated from the implementer's state alone.
#[test]
fn the_reviewers_part_holds_the_mark_of_ready_back() {
    let section = "- AC-1 (test): a\n- AC-2 (manual): b\n";
    let criteria = criteria(section).unwrap();
    let results = [
        result("AC-1", CriterionState::Met, "tests/a.rs:3"),
        result("AC-2", CriterionState::NotMet, "a person looks"),
    ];
    let satisfied = [
        verdict("AC-1", true, Confidence::High),
        verdict("AC-2", false, Confidence::Low),
    ];
    let unsatisfied = [
        verdict("AC-1", false, Confidence::High),
        verdict("AC-2", true, Confidence::Low),
    ];

    assert!(passes(&evaluate(&criteria, &results, None)));
    assert!(passes(&evaluate(&criteria, &results, Some(&satisfied))));
    assert!(!passes(&evaluate(&criteria, &results, Some(&unsatisfied))));
    assert!(
        evaluate(&criteria, &results, None)
            .iter()
            .all(|one| one.reviewer.is_none())
    );
}
