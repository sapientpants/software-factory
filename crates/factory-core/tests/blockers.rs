//! Rule 3 of 5.3: the line of the fallback read from a body, and which
//! blockers hold an issue back.

use factory_core::blockers::{Blockers, IssueRef, State, fallback};
use proptest::prelude::*;

const HERE: &str = "sapientpants/sf-scratch";

fn here(number: u64) -> IssueRef {
    IssueRef::new(HERE, number)
}

#[test]
fn the_line_names_each_issue_of_this_repository() {
    assert_eq!(fallback("Blocked by: #3", HERE), [here(3)]);
    assert_eq!(fallback("text\nBlocked by: #3\nmore", HERE), [here(3)]);
}

#[test]
fn several_numbers_on_a_line_and_several_lines_each_name_a_blocker() {
    assert_eq!(
        fallback("Blocked by: #3, #4 and #5\r\nBlocked by: #6", HERE),
        [here(3), here(4), here(5), here(6)]
    );
}

#[test]
fn an_issue_named_twice_is_one_blocker() {
    assert_eq!(
        fallback(
            "Blocked by: #3 #3\nBlocked by: sapientpants/sf-scratch#3",
            HERE
        ),
        [here(3)]
    );
}

#[test]
fn an_issue_of_another_repository_is_named_with_its_repository() {
    assert_eq!(
        fallback("Blocked by: sapientpants/sf-scratch-public#1", HERE),
        [IssueRef::new("sapientpants/sf-scratch-public", 1)]
    );
}

#[test]
fn the_words_may_be_indented_and_in_any_letter_case() {
    assert_eq!(fallback("  blocked BY: #3", HERE), [here(3)]);
}

#[test]
fn only_a_line_that_begins_with_the_words_counts() {
    for body in [
        "We are blocked by: #3",
        "Blocked by #3",
        "- Blocked by: #3",
        "Blocked by: 3",
        "Blocked by: #",
        "Blocked by: #0",
        "Blocked by: #99999999999999999999999",
        "Blocked by: a#3",
        "Blocked by: owner/#3",
        "Blocked by: /name#3",
        "Blocked by: o/r/x#3",
        "Blocked by: #3a",
        "Blocked by: #+3",
        "Blocked by: ../x#3",
        "Blocked by: o/..#3",
        "Blocked by: ./.#3",
    ] {
        assert_eq!(fallback(body, HERE), [], "{body:?}");
    }
}

#[test]
fn punctuation_around_a_reference_is_passed_over() {
    assert_eq!(fallback("Blocked by: (#3); #4.", HERE), [here(3), here(4)]);
}

#[test]
fn nothing_holds_an_issue_without_blockers() {
    assert!(Blockers::default().holding().is_empty());
}

#[test]
fn an_open_blocker_holds_and_a_closed_one_does_not() {
    let blockers = Blockers {
        read: vec![
            (here(3), State::Open),
            (here(4), State::Closed),
            (IssueRef::new("o/other", 5), State::Unreadable),
        ],
        unlisted_open: 0,
    };
    assert_eq!(
        blockers.holding(),
        [
            "sapientpants/sf-scratch#3, which is open",
            "o/other#5, which the App may not read",
        ]
    );
}

#[test]
fn open_blockers_that_no_list_holds_are_counted() {
    let blockers = Blockers {
        read: Vec::new(),
        unlisted_open: 2,
    };
    assert_eq!(
        blockers.holding(),
        ["2 open blockers that the App may not read"]
    );
    let one = Blockers {
        read: Vec::new(),
        unlisted_open: 1,
    };
    assert_eq!(one.holding(), ["1 open blocker that the App may not read"]);
}

proptest! {
    /// A line of the form names exactly the numbers written on it, in their
    /// order, once each, whatever surrounds it.
    #[test]
    fn a_line_names_the_numbers_written(
        numbers in prop::collection::vec(1_u64..100_000, 1..6),
        before in "[a-z ]{0,20}",
        after in "[a-z ]{0,20}",
    ) {
        let line = numbers
            .iter()
            .map(|number| format!("#{number}"))
            .collect::<Vec<_>>()
            .join(", ");
        let body = format!("{before}\nBlocked by: {line}\n{after}");
        let mut expected: Vec<IssueRef> = Vec::new();
        for number in &numbers {
            if !expected.contains(&here(*number)) {
                expected.push(here(*number));
            }
        }
        prop_assert_eq!(fallback(&body, HERE), expected);
    }

    /// A body without the words names no blocker.
    #[test]
    fn a_body_without_the_words_names_none(body in "[^Bb]*") {
        prop_assert_eq!(fallback(&body, HERE), Vec::<IssueRef>::new());
    }
}
