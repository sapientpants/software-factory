//! The criterion evaluation of the evidence manifest (11.6) as a table.

use factory_core::implementer::{CriterionResult, CriterionState};
use factory_core::issue::criteria;
use factory_core::manifest::{Evaluation, evaluate, passes};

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

    let evaluated = evaluate(&criteria, &results);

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

    assert!(passes(&evaluate(&criteria, &[met.clone(), manual.clone()])));
    assert!(passes(&evaluate(&criteria, std::slice::from_ref(&met))));
    assert!(!passes(&evaluate(&criteria, std::slice::from_ref(&manual))));
    assert!(!passes(&evaluate(
        &criteria,
        &[result("AC-1", CriterionState::NotMet, "no"), manual]
    )));
}
