//! The dashboard issue (15.5, 8.5, PR-3): its marker, the body that a view
//! makes, with the text of an issue on the way of the encoder (GH-5a), and
//! when a pull request is due its one nudge.

use factory_core::dashboard::{
    Active, MARKER, NUDGE_AFTER, Part, Sandbox, View, Wait, Waiting, age, body, day, is_dashboard,
    is_nudge, minute, nudge, nudge_due, nudge_marker, spend_of, wait_of, waited, yesterday,
};
use factory_core::engine::{RepoId, Rest, Stage, Stop, Timestamp};
use proptest::prelude::*;

/// 2026-12-19 10:30:00 UTC.
const NOW: Timestamp = Timestamp(1_797_676_200_000);
const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

fn view() -> View {
    View {
        repository: "sapientpants/sf-scratch".to_owned(),
        mode: Some("factory-enforced".to_owned()),
        sandbox: Sandbox {
            level: "hardened".to_owned(),
            refused: None,
        },
        paused: Vec::new(),
        active: vec![Active {
            issue: 42,
            title: "Fix @someone's bug in #7\nand more".to_owned(),
            stage: "human_review".to_owned(),
            pull_request: Some(57),
            claimed_at: Timestamp(NOW.0 - 3 * DAY),
        }],
        queue: vec![44, 45],
        waiting: vec![Waiting {
            issue: 42,
            pull_request: Some(57),
            wait: Wait::Review,
            since: Some(Timestamp(NOW.0 - 26 * HOUR)),
        }],
        spend_yesterday: Some(3_414_999),
    }
}

fn host(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Host(text) => Some(text.as_str()),
            Part::Fenced(_) => None,
        })
        .collect()
}

#[test]
fn the_body_starts_with_the_marker_and_is_found_by_it() {
    let parts = body(&view(), NOW);
    let Some(Part::Host(first)) = parts.first() else {
        panic!("the body starts with no text of the host's: {parts:?}");
    };
    assert!(first.starts_with(&format!("{MARKER}\n")), "{first}");
    assert!(is_dashboard(first));
    assert!(!is_dashboard(&format!("Hello\n{MARKER}")));
    assert!(!is_dashboard(""));
}

#[test]
fn the_body_holds_each_item_of_the_view() {
    let text = host(&body(&view(), NOW));
    for expected in [
        "Enforcement mode: `factory-enforced`",
        "Sandbox level: `hardened`, at which the daemon dispatches",
        "Dispatch: not paused",
        "Spend on 2026-12-18 (UTC): $3.41",
        "| #42 | `human_review` | #57 | 2026-12-16 10:30 UTC |",
        "| #42 | #57 | a review (12.2) | 26 hours |",
        "#44, #45",
    ] {
        assert!(text.contains(expected), "{expected:?} in {text}");
    }
}

#[test]
fn the_title_of_an_issue_is_the_one_fenced_part() {
    let parts = body(&view(), NOW);
    let fenced: Vec<&String> = parts
        .iter()
        .filter_map(|part| match part {
            Part::Fenced(text) => Some(text),
            Part::Host(_) => None,
        })
        .collect();
    assert_eq!(fenced, ["42: Fix @someone's bug in #7 and more\n"]);
    assert!(!host(&parts).contains("@someone"));
}

#[test]
fn an_empty_view_says_none_and_has_no_titles() {
    let empty = View {
        active: Vec::new(),
        queue: Vec::new(),
        waiting: Vec::new(),
        mode: None,
        spend_yesterday: None,
        paused: vec!["the policy at abc is invalid".to_owned()],
        sandbox: Sandbox {
            level: "process".to_owned(),
            refused: Some("the level is below `hardened`".to_owned()),
        },
        ..view()
    };
    let parts = body(&empty, NOW);
    assert_eq!(
        parts.last(),
        Some(&Part::Fenced("the policy at abc is invalid\n".to_owned()))
    );
    let text = host(&parts);
    assert_eq!(text.matches("None.").count(), 3, "{text}");
    for expected in [
        "Enforcement mode: not detected yet",
        "dispatches nothing: the level is below `hardened`",
        "Dispatch: paused, for the reasons under \"Why dispatch pauses\"",
        "## Why dispatch pauses",
        "Spend yesterday: the store could not be read",
    ] {
        assert!(text.contains(expected), "{expected:?} in {text}");
    }
    assert!(!text.contains("the policy at abc"), "{text}");
}

#[test]
fn a_waiting_item_without_a_record_of_its_time_says_so() {
    let mut view = view();
    view.waiting = vec![
        Waiting {
            issue: 43,
            pull_request: None,
            wait: Wait::Returned,
            since: None,
        },
        Waiting {
            issue: 46,
            pull_request: Some(60),
            wait: Wait::Stopped,
            since: None,
        },
    ];
    let text = host(&body(&view, NOW));
    assert!(
        text.contains("| #43 | none | `sf retry` (ORCH-10) | not recorded |"),
        "{text}"
    );
    assert!(
        text.contains("| #46 | #60 | the cause to be removed (ORCH-11) | not recorded |"),
        "{text}"
    );
}

#[test]
fn an_age_is_in_hours_below_two_days_and_in_days_from_there() {
    assert_eq!(age(NOW, NOW), "0 hours");
    assert_eq!(age(Timestamp(NOW.0 - HOUR), NOW), "1 hour");
    assert_eq!(age(Timestamp(NOW.0 - 47 * HOUR - 59_000), NOW), "47 hours");
    assert_eq!(age(Timestamp(NOW.0 - 2 * DAY), NOW), "2 days");
    assert_eq!(age(Timestamp(NOW.0 - 9 * DAY - 1), NOW), "9 days");
    // A time after `now` is no age.
    assert_eq!(age(Timestamp(NOW.0 + HOUR), NOW), "0 hours");
}

#[test]
fn a_time_is_written_to_the_minute_in_utc() {
    assert_eq!(minute(NOW), "2026-12-19 10:30 UTC");
    assert_eq!(minute(Timestamp(0)), "1970-01-01 00:00 UTC");
    assert_eq!(day(Timestamp(951_782_400_000)), "2000-02-29");
    assert_eq!(day(Timestamp(1_709_164_800_000)), "2024-02-29");
    assert_eq!(day(Timestamp(1_735_603_200_000)), "2024-12-31");
}

#[test]
fn a_nudge_is_due_once_the_time_of_pr_3_passed_with_no_review_since_ready() {
    let ready = Timestamp(NOW.0 - NUDGE_AFTER);
    assert!(nudge_due(ready, &[], NOW));
    assert!(!nudge_due(ready, &[], Timestamp(NOW.0 - 1)));
    // A review before the pull request was last marked ready is no review
    // of it; one at that time or after is.
    assert!(nudge_due(ready, &[Timestamp(ready.0 - 1)], NOW));
    assert!(!nudge_due(ready, &[ready], NOW));
    assert!(!nudge_due(ready, &[Timestamp(NOW.0)], NOW));
}

#[test]
fn a_nudge_names_its_pull_request_and_mentions_the_approver() {
    let ready = Timestamp(NOW.0 - NUDGE_AFTER);
    let text = nudge(57, 42, "sapientpants", ready);
    assert!(is_nudge(&text, 57));
    assert!(!is_nudge(&text, 5));
    assert!(text.starts_with(&nudge_marker(57)));
    assert!(text.contains("@sapientpants"), "{text}");
    assert!(text.contains("#57 of issue #42"), "{text}");
    assert!(text.contains("since 2026-12-16 10:30 UTC"), "{text}");
}

proptest! {
    #[test]
    fn a_marker_is_read_back_for_its_own_pull_request_alone(number in 0_u64..1_000_000, other in 0_u64..1_000_000) {
        let marker = nudge_marker(number);
        prop_assert!(is_nudge(&marker, number));
        prop_assert_eq!(is_nudge(&marker, other), number == other);
    }

    #[test]
    fn the_body_is_the_same_while_the_age_and_the_day_are(
        since in 0_u64..DAY * 10,
        first in 0_u64..DAY,
        second in 0_u64..DAY,
    ) {
        let mut view = view();
        let waits_from = NOW.0 - since;
        view.waiting[0].since = Some(Timestamp(waits_from));
        let (first, second) = (NOW.0 + first, NOW.0 + second);
        let same_age = age(Timestamp(waits_from), Timestamp(first))
            == age(Timestamp(waits_from), Timestamp(second));
        let same_day = first / DAY == second / DAY;
        let same = body(&view, Timestamp(first)) == body(&view, Timestamp(second));
        prop_assert_eq!(same, same_age && same_day);
    }
}

/// PR-3: the time of a nudge is waited from the moment it has passed, and
/// not a millisecond before.
#[test]
fn a_pull_request_has_waited_from_the_time_of_pr_3_on() {
    let ready = Timestamp(1_000);
    assert!(!waited(ready, Timestamp(1_000 + NUDGE_AFTER - 1)));
    assert!(waited(ready, Timestamp(1_000 + NUDGE_AFTER)));
    assert!(waited(ready, Timestamp(1_000 + NUDGE_AFTER + 1)));
}

/// 15.5: the spend shown is that of the UTC day before, from its first
/// millisecond to the first of the day of `now`.
#[test]
fn a_day_is_named_by_its_civil_date_across_centuries() {
    // The epoch lies in the fourth 400-year era before 2000-03-01, where
    // the century terms of the date count; 2000-02-29 is the last day of an era.
    assert_eq!(day(Timestamp(0)), "1970-01-01");
    assert_eq!(day(Timestamp(951_782_400_000)), "2000-02-29");
    assert_eq!(day(Timestamp(951_868_800_000)), "2000-03-01");
    assert_eq!(day(Timestamp(4_107_542_400_000)), "2100-03-01");
}

#[test]
fn yesterday_is_the_utc_day_before() {
    let day = 86_400_000;
    assert_eq!(
        yesterday(Timestamp(3 * day + 5)),
        (Timestamp(2 * day), Timestamp(3 * day))
    );
    assert_eq!(
        yesterday(Timestamp(3 * day)),
        (Timestamp(2 * day), Timestamp(3 * day))
    );
    assert_eq!(yesterday(Timestamp(5)), (Timestamp(0), Timestamp(0)));
}

/// 15.5: the spend of a repository is the sum of its own sums alone.
#[test]
fn the_spend_of_a_repository_is_its_own() {
    let sums = [(RepoId(1), 2), (RepoId(2), 30), (RepoId(1), 5)];
    assert_eq!(spend_of(&sums, RepoId(1)), 7);
    assert_eq!(spend_of(&sums, RepoId(2)), 30);
    assert_eq!(spend_of(&sums, RepoId(3)), 0);
}

/// 15.5: what a run waits on a human for, by its rest and its stage.
#[test]
fn a_run_waits_on_a_human_after_a_return_a_stop_or_in_human_review() {
    assert_eq!(
        wait_of(Stage::Implement, Some(&Rest::Returned)),
        Some(Wait::Returned)
    );
    assert_eq!(
        wait_of(Stage::Verify, Some(&Rest::Stopped(Stop::WriteFailed))),
        Some(Wait::Stopped)
    );
    assert_eq!(wait_of(Stage::HumanReview, None), Some(Wait::Review));
    assert_eq!(wait_of(Stage::Implement, None), None);
    assert_eq!(wait_of(Stage::Implement, Some(&Rest::Claimed)), None);
}
