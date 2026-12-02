//! The labels of 5.2 against those of a repository (GH-3a).

use factory_core::labels::{LABELS, Missing, missing};

/// The labels of 5.2, written out from its tables.
const OF_5_2: [&str; 25] = [
    "state:triage",
    "state:ready",
    "state:in-progress",
    "state:in-review",
    "state:needs-human",
    "factory:hold",
    "factory:restart",
    "factory:plan-approved",
    "factory:stop",
    "tier:0",
    "tier:1",
    "tier:2",
    "risk:low",
    "risk:medium",
    "risk:high",
    "priority:p0",
    "priority:p1",
    "priority:p2",
    "priority:p3",
    "type:ci",
    "type:spec-delta",
    "needs:clarification",
    "needs:decision",
    "factory:origin",
    "factory:protected-change",
];

fn all() -> Vec<String> {
    OF_5_2.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn the_labels_are_those_of_5_2() {
    assert_eq!(LABELS, OF_5_2);
}

#[test]
fn a_repository_that_holds_them_all_misses_none_whatever_else_it_holds() {
    let mut names = all();
    names.insert(0, "bug".to_owned());
    assert_eq!(missing(&names), []);
}

#[test]
fn every_missing_label_is_named() {
    let mut names = all();
    names.retain(|name| name != "state:ready" && name != "factory:origin");
    assert_eq!(
        missing(&names),
        [
            Missing {
                name: "state:ready",
                spelled: None
            },
            Missing {
                name: "factory:origin",
                spelled: None
            },
        ]
    );
}

#[test]
fn a_label_in_another_letter_case_is_missing_and_both_spellings_are_named() {
    let mut names = all();
    names.retain(|name| name != "state:ready");
    names.push("State:Ready".to_owned());
    assert_eq!(
        missing(&names),
        [Missing {
            name: "state:ready",
            spelled: Some("State:Ready".to_owned())
        }]
    );
}
