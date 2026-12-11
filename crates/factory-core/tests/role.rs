//! What the table of 10.2 gives a session of each role: whether it writes
//! in what it works in, which view of the handoff it is given (9.1) and
//! where the repository instructions reach it (AG-2a).

use factory_core::role::{Instructions, Role, View};

#[test]
fn the_planner_and_the_reviewer_are_read_only_and_the_others_write() {
    assert!(!Role::Planner.writes());
    assert!(!Role::Reviewer.writes());
    assert!(Role::Implementer.writes());
    assert!(Role::TestAuthor.writes());
}

#[test]
fn the_reviewer_is_given_the_plan_and_the_diff_and_never_the_implementers_handoff() {
    assert_eq!(
        Role::Reviewer.view(),
        View {
            plan: true,
            progress: false,
            feedback: false,
            diff: true,
            logs: false,
        }
    );
}

#[test]
fn the_implementer_is_given_the_handoff_and_the_logs_that_gate_feedback_names() {
    assert_eq!(
        Role::Implementer.view(),
        View {
            plan: true,
            progress: true,
            feedback: true,
            diff: false,
            logs: true,
        }
    );
}

#[test]
fn the_planner_is_given_no_handoff_and_the_test_author_the_plan_alone() {
    assert_eq!(Role::Planner.view(), View::default());
    assert_eq!(
        Role::TestAuthor.view(),
        View {
            plan: true,
            ..View::default()
        }
    );
}

#[test]
fn the_reviewer_is_given_the_instructions_as_data_and_the_test_author_none() {
    assert_eq!(Role::Planner.instructions(), Instructions::SystemPrompt);
    assert_eq!(Role::Implementer.instructions(), Instructions::SystemPrompt);
    assert_eq!(Role::Reviewer.instructions(), Instructions::Data);
    assert_eq!(Role::TestAuthor.instructions(), Instructions::NotGiven);
}

#[test]
fn a_view_holds_the_handoff_where_it_holds_any_part_of_it_and_not_for_the_logs() {
    assert!(!View::default().holds_handoff());
    assert!(
        !View {
            logs: true,
            ..View::default()
        }
        .holds_handoff()
    );
    for part in [
        View {
            plan: true,
            ..View::default()
        },
        View {
            progress: true,
            ..View::default()
        },
        View {
            feedback: true,
            ..View::default()
        },
        View {
            diff: true,
            ..View::default()
        },
    ] {
        assert!(part.holds_handoff(), "{part:?}");
    }
}
