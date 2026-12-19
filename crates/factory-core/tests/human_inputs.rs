//! Whether each human input of 5.2 is in force under SEC-1: each with an
//! actor who is authorised, one who is not, one that GitHub does not name
//! and a bot, and with a label that another account removed and added again
//! (the row "Issue" of 19.4).

#![expect(
    clippy::expect_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use factory_core::human_inputs::{HumanInputs, Priority, Standing, accounts, human_inputs};
use factory_core::readiness::{
    Account, AccountKind, Authority, Change, Event, Issue, Risk, Tier, Timestamp,
};

const APP: u64 = 361_295_021;

fn user(login: &str, id: u64) -> Account {
    Account {
        kind: AccountKind::User,
        login: login.to_owned(),
        id: Some(id),
    }
}

fn operator() -> Account {
    user("operator", 1)
}

fn stranger() -> Account {
    user("stranger", 2)
}

fn app() -> Account {
    Account {
        kind: AccountKind::Bot,
        login: "sf-scratch-app".to_owned(),
        id: Some(APP),
    }
}

/// A bot of another App, with the id of the operator.
fn other_bot() -> Account {
    Account {
        kind: AccountKind::Bot,
        login: "operator".to_owned(),
        id: Some(1),
    }
}

/// The actors of the table that are not authorised: a User who is not, a
/// bot, and one that GitHub does not name. The operator is the one who is.
fn unauthorised() -> [Option<Account>; 3] {
    [Some(stranger()), Some(other_bot()), None]
}

fn at(second: u32) -> Timestamp {
    Timestamp::parse(&format!("2026-11-20T20:10:{second:02}Z")).expect("a time")
}

fn event(second: u32, actor: Option<&Account>, change: Change) -> Event {
    Event {
        at: at(second),
        actor: actor.cloned(),
        change,
    }
}

fn labeled(second: u32, actor: Option<&Account>, label: &str) -> Event {
    event(second, actor, Change::Labeled(label.to_owned()))
}

fn unlabeled(second: u32, actor: Option<&Account>, label: &str) -> Event {
    event(second, actor, Change::Unlabeled(label.to_owned()))
}

fn closed(second: u32, actor: Option<&Account>, closer: bool) -> Event {
    event(second, actor, Change::Closed { closer })
}

fn reopened(second: u32, actor: Option<&Account>) -> Event {
    event(second, actor, Change::Reopened)
}

/// The operator is an authorised actor, and the stranger is none.
fn authority() -> Authority {
    let mut authority = Authority::default();
    authority.record(1, true);
    authority.record(2, false);
    authority
}

/// An open issue of the operator's that carries `labels`, with `events`.
fn issue(labels: &[&str], events: Vec<Event>) -> Issue {
    Issue {
        open: true,
        created_at: None,
        title: "A title".to_owned(),
        body: "A body".to_owned(),
        last_edited_at: None,
        author: Some(operator()),
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        edits: Vec::new(),
        more_edits: false,
        events,
    }
}

fn decided(issue: &Issue) -> HumanInputs<'_> {
    human_inputs(issue, &authority(), APP)
}

/// The standing of `label` of `inputs`, for the labels that have one.
fn standing<'a>(inputs: &HumanInputs<'a>, label: &str) -> Standing<'a> {
    match label {
        "state:ready" => inputs.ready,
        "factory:hold" => inputs.hold,
        "factory:restart" => inputs.restart,
        "factory:plan-approved" => inputs.plan_approved,
        "factory:stop" => inputs.stop,
        _ => panic!("{label} has no standing"),
    }
}

const ALL: [&str; 5] = [
    "state:ready",
    "factory:hold",
    "factory:restart",
    "factory:plan-approved",
    "factory:stop",
];

// The check of SEC-1, for each input that has a standing.

#[test]
fn each_label_that_an_authorised_actor_applied_is_in_force_by_their_event() {
    for label in ALL {
        let issue = issue(&[label], vec![labeled(10, Some(&operator()), label)]);
        let inputs = decided(&issue);
        assert_eq!(
            standing(&inputs, label),
            Standing::InForce(&issue.events[0]),
            "{label}"
        );
    }
}

#[test]
fn each_label_that_anyone_else_applied_fails_the_check_and_names_them() {
    for label in ALL {
        for actor in unauthorised() {
            let issue = issue(&[label], vec![labeled(10, actor.as_ref(), label)]);
            let inputs = decided(&issue);
            assert_eq!(
                standing(&inputs, label),
                Standing::Fails {
                    actor: issue.events[0].actor.as_ref()
                },
                "{label} by {actor:?}"
            );
        }
    }
}

#[test]
fn the_app_applies_none_of_them() {
    for label in ALL {
        let issue = issue(&[label], vec![labeled(10, Some(&app()), label)]);
        assert_eq!(
            standing(&decided(&issue), label),
            Standing::Fails {
                actor: Some(&app())
            },
            "{label}"
        );
    }
}

#[test]
fn a_label_with_no_event_fails_and_one_not_carried_is_absent() {
    for label in ALL {
        let unrecorded = issue(&[label], Vec::new());
        assert_eq!(
            standing(&decided(&unrecorded), label),
            Standing::Fails { actor: None }
        );
        let gone = issue(&[], vec![labeled(10, Some(&stranger()), label)]);
        assert_eq!(standing(&decided(&gone), label), Standing::Absent);
    }
}

#[test]
fn a_label_that_another_account_removed_and_added_again_fails() {
    for label in ["state:ready", "factory:restart", "factory:plan-approved"] {
        for actor in unauthorised() {
            let issue = issue(
                &[label],
                vec![
                    labeled(10, Some(&operator()), label),
                    unlabeled(11, actor.as_ref(), label),
                    labeled(12, actor.as_ref(), label),
                ],
            );
            assert_eq!(
                standing(&decided(&issue), label),
                Standing::Fails {
                    actor: actor.as_ref()
                },
                "{label} by {actor:?}"
            );
        }
    }
}

#[test]
fn a_start_that_anyone_removed_is_no_longer_in_force() {
    for label in ["state:ready", "factory:restart", "factory:plan-approved"] {
        for actor in unauthorised() {
            let issue = issue(
                &[],
                vec![
                    labeled(10, Some(&operator()), label),
                    unlabeled(11, actor.as_ref(), label),
                ],
            );
            assert_eq!(standing(&decided(&issue), label), Standing::Absent);
        }
    }
}

#[test]
fn the_approver_of_a_plan_is_the_actor_of_its_event() {
    let issue = issue(
        &["factory:plan-approved"],
        vec![
            labeled(10, Some(&stranger()), "factory:plan-approved"),
            unlabeled(11, Some(&operator()), "factory:plan-approved"),
            labeled(12, Some(&operator()), "factory:plan-approved"),
        ],
    );
    let Standing::InForce(event) = decided(&issue).plan_approved else {
        panic!("no approval");
    };
    assert_eq!(event.actor.as_ref(), Some(&operator()));
    assert_eq!(event.at, at(12));
}

// A removal of a hold or a stop.

#[test]
fn a_hold_or_a_stop_that_anyone_else_removed_stays_in_force() {
    for label in ["factory:hold", "factory:stop"] {
        for actor in unauthorised() {
            let issue = issue(
                &[],
                vec![
                    labeled(10, Some(&operator()), label),
                    unlabeled(11, actor.as_ref(), label),
                ],
            );
            assert_eq!(
                standing(&decided(&issue), label),
                Standing::InForce(&issue.events[0]),
                "{label} removed by {actor:?}"
            );
            let again = issue_with(&issue, &[label], labeled(12, actor.as_ref(), label));
            assert_eq!(
                standing(&decided(&again), label),
                Standing::InForce(&again.events[0]),
                "{label} added again by {actor:?}"
            );
        }
    }
}

fn issue_with(issue: &Issue, labels: &[&str], event: Event) -> Issue {
    let mut issue = issue.clone();
    issue.labels = labels.iter().map(|label| (*label).to_owned()).collect();
    issue.events.push(event);
    issue
}

#[test]
fn a_hold_or_a_stop_that_an_authorised_actor_removed_is_lifted() {
    for label in ["factory:hold", "factory:stop"] {
        let issue = issue(
            &[],
            vec![
                labeled(10, Some(&operator()), label),
                unlabeled(11, Some(&operator()), label),
            ],
        );
        assert_eq!(standing(&decided(&issue), label), Standing::Absent);
        let again = issue_with(&issue, &[label], labeled(12, Some(&stranger()), label));
        assert_eq!(
            standing(&decided(&again), label),
            Standing::Fails {
                actor: Some(&stranger())
            }
        );
    }
}

// Who closed the issue of a stop (13.7).

fn stop(events: Vec<Event>) -> Issue {
    let mut issue = issue(
        &["factory:stop"],
        [labeled(10, Some(&operator()), "factory:stop")]
            .into_iter()
            .chain(events)
            .collect(),
    );
    issue.open = !matches!(
        issue
            .events
            .iter()
            .rev()
            .find(|event| matches!(event.change, Change::Closed { .. } | Change::Reopened))
            .map(|event| &event.change),
        Some(Change::Closed { .. })
    );
    issue
}

fn stops(issue: &Issue) -> bool {
    matches!(decided(issue).stop, Standing::InForce(_))
}

#[test]
fn a_stop_closed_by_an_authorised_actor_is_lifted() {
    assert!(stops(&stop(Vec::new())));
    assert!(!stops(&stop(vec![closed(11, Some(&operator()), false)])));
}

#[test]
fn a_stop_closed_by_anyone_else_or_through_a_pull_request_or_a_commit_stays() {
    for actor in unauthorised() {
        assert!(
            stops(&stop(vec![closed(11, actor.as_ref(), false)])),
            "{actor:?}"
        );
    }
    assert!(stops(&stop(vec![closed(11, Some(&operator()), true)])));
}

#[test]
fn the_last_act_of_an_authorised_actor_on_a_stop_decides() {
    // Reopened by the operator: in force again.
    assert!(stops(&stop(vec![
        closed(11, Some(&operator()), false),
        reopened(12, Some(&operator())),
    ])));
    // Reopened by anyone else: still lifted.
    assert!(!stops(&stop(vec![
        closed(11, Some(&operator()), false),
        reopened(12, Some(&stranger())),
    ])));
    // Applied by the operator after they closed it: in force.
    let mut issue = issue(
        &["factory:stop"],
        vec![
            closed(9, Some(&operator()), false),
            reopened(10, Some(&stranger())),
            labeled(11, Some(&operator()), "factory:stop"),
        ],
    );
    issue.open = true;
    assert!(stops(&issue));
}

#[test]
fn a_close_lifts_nothing_but_the_stop() {
    let issue = issue(
        &["factory:hold"],
        vec![
            labeled(10, Some(&operator()), "factory:hold"),
            closed(11, Some(&operator()), false),
        ],
    );
    assert_eq!(decided(&issue).hold, Standing::InForce(&issue.events[0]));
}

// The tier, the risk and the type, and their removal.

#[test]
fn a_class_label_that_anyone_else_removed_keeps_its_value_and_is_named_to_apply_again() {
    for label in ["tier:2", "risk:low", "type:ci", "type:spec-delta"] {
        for actor in unauthorised() {
            let issue = issue(
                &[],
                vec![
                    labeled(10, Some(&operator()), label),
                    unlabeled(11, actor.as_ref(), label),
                ],
            );
            let inputs = decided(&issue);
            assert_eq!(inputs.reapply, [label], "{label} removed by {actor:?}");
            assert!(inputs.classes.labels.is_empty());
            match label {
                "tier:2" => assert_eq!(inputs.classes.tier, Tier::Two),
                "risk:low" => assert_eq!(inputs.classes.risk, Risk::Low),
                "type:ci" => assert!(inputs.classes.ci),
                _ => assert!(inputs.classes.spec_delta),
            }
        }
    }
}

#[test]
fn a_class_label_that_an_authorised_actor_removed_is_not_applied_again() {
    let issue = issue(
        &[],
        vec![
            labeled(10, Some(&operator()), "risk:low"),
            unlabeled(11, Some(&operator()), "risk:low"),
        ],
    );
    let inputs = decided(&issue);
    assert!(inputs.reapply.is_empty());
    assert_eq!(inputs.classes.risk, Risk::Medium);
}

#[test]
fn a_label_that_the_app_applied_again_is_named_no_more_and_passes() {
    let issue = issue(
        &["risk:low"],
        vec![
            labeled(10, Some(&operator()), "risk:low"),
            unlabeled(11, Some(&stranger()), "risk:low"),
            labeled(12, Some(&app()), "risk:low"),
        ],
    );
    let inputs = decided(&issue);
    assert!(inputs.reapply.is_empty());
    assert_eq!(inputs.classes.risk, Risk::Low);
    assert!(!inputs.classes.plan_gate);
}

#[test]
fn a_class_label_that_the_app_applied_alone_fails() {
    let issue = issue(&["risk:low"], vec![labeled(12, Some(&app()), "risk:low")]);
    assert_eq!(decided(&issue).classes.risk, Risk::High);
}

#[test]
fn a_class_label_that_anyone_else_removed_and_added_again_keeps_its_value_beside_the_most_restrictive()
 {
    for actor in unauthorised() {
        let issue = issue(
            &["tier:2"],
            vec![
                labeled(10, Some(&operator()), "tier:2"),
                unlabeled(11, actor.as_ref(), "tier:2"),
                labeled(12, actor.as_ref(), "tier:2"),
            ],
        );
        let inputs = decided(&issue);
        assert_eq!(inputs.classes.tier, Tier::Two);
        assert!(inputs.classes.plan_gate);
        assert!(inputs.reapply.is_empty());
    }
}

// The priority.

#[test]
fn a_priority_that_an_authorised_actor_applied_counts_and_the_highest_of_several() {
    let issue = issue(
        &["priority:p2", "priority:p1"],
        vec![
            labeled(10, Some(&operator()), "priority:p2"),
            labeled(11, Some(&operator()), "priority:p1"),
        ],
    );
    assert_eq!(decided(&issue).priority, Some(Priority::P1));
}

#[test]
fn a_priority_that_fails_the_check_counts_as_none() {
    for actor in unauthorised().into_iter().chain([Some(app())]) {
        let both = issue(
            &["priority:p0", "priority:p3"],
            vec![
                labeled(10, Some(&operator()), "priority:p3"),
                labeled(11, actor.as_ref(), "priority:p0"),
            ],
        );
        assert_eq!(decided(&both).priority, Some(Priority::P3), "{actor:?}");
        let alone = issue_with(
            &issue(&[], Vec::new()),
            &["priority:p0"],
            labeled(11, actor.as_ref(), "priority:p0"),
        );
        assert_eq!(decided(&alone).priority, None);
    }
}

#[test]
fn a_priority_that_anyone_else_removed_stays_and_is_not_applied_again() {
    let issue = issue(
        &[],
        vec![
            labeled(10, Some(&operator()), "priority:p0"),
            unlabeled(11, Some(&stranger()), "priority:p0"),
        ],
    );
    let inputs = decided(&issue);
    assert_eq!(inputs.priority, Some(Priority::P0));
    assert!(inputs.reapply.is_empty());
}

// The permissions that the decision asks for.

#[test]
fn the_actor_of_every_change_of_an_input_and_of_every_close_is_asked_for_once() {
    let issue = issue(
        &["bug"],
        vec![
            labeled(10, Some(&user("a", 10)), "factory:hold"),
            unlabeled(11, Some(&user("b", 11)), "factory:stop"),
            labeled(12, Some(&user("c", 12)), "priority:p1"),
            labeled(13, Some(&user("a", 10)), "risk:low"),
            closed(14, Some(&user("d", 13)), false),
            reopened(15, Some(&user("e", 14))),
            labeled(16, Some(&user("f", 15)), "bug"),
            event(17, Some(&user("g", 16)), Change::Renamed),
            labeled(18, Some(&app()), "factory:restart"),
            labeled(19, None, "factory:plan-approved"),
        ],
    );
    let logins: Vec<&str> = accounts(&issue)
        .into_iter()
        .map(|account| account.login.as_str())
        .collect();
    assert_eq!(logins, ["a", "b", "c", "d", "e"]);
}

// PLAN-6: the labels that the App applied when it created an issue that it
// authored.

/// An issue that the App filed at second 5 with `risk:low` among its labels,
/// approved by the operator at second 20, with `events` after its creation
/// and carrying `labels`.
fn filed_by_app(labels: &[&str], later: Vec<Event>) -> Issue {
    let mut issue = issue(
        labels,
        [
            labeled(5, Some(&app()), "state:triage"),
            labeled(5, Some(&app()), "factory:origin"),
            labeled(5, Some(&app()), "risk:low"),
        ]
        .into_iter()
        .chain(later)
        .collect(),
    );
    issue.author = Some(app());
    issue.created_at = Some(at(5));
    issue
}

#[test]
fn a_label_that_the_app_applied_at_creation_is_honoured_as_long_as_it_is_unchanged() {
    let ready = || labeled(20, Some(&operator()), "state:ready");
    let carrying = ["state:triage", "factory:origin", "risk:low", "state:ready"];
    let without = ["state:triage", "factory:origin", "state:ready"];
    // Each row: what happened to the label after the creation, the labels
    // that the issue then carries, and the risk that SEC-1 reads.
    let rows: [(&str, Vec<Event>, &[&str], Risk); 6] = [
        (
            "unchanged since creation",
            vec![ready()],
            &carrying,
            Risk::Low,
        ),
        (
            "removed and added again by an authorised actor",
            vec![
                unlabeled(10, Some(&operator()), "risk:low"),
                labeled(11, Some(&operator()), "risk:low"),
                ready(),
            ],
            &carrying,
            Risk::Low,
        ),
        (
            "removed by an authorised actor",
            vec![unlabeled(10, Some(&operator()), "risk:low"), ready()],
            &without,
            Risk::Medium,
        ),
        (
            "removed and added again by another account",
            vec![
                unlabeled(10, Some(&stranger()), "risk:low"),
                labeled(11, Some(&stranger()), "risk:low"),
                ready(),
            ],
            &carrying,
            Risk::High,
        ),
        (
            "added again by the App after another account removed it",
            vec![
                unlabeled(10, Some(&stranger()), "risk:low"),
                labeled(11, Some(&app()), "risk:low"),
                ready(),
            ],
            &carrying,
            Risk::High,
        ),
        (
            "not approved: `state:ready` applied by another account",
            vec![labeled(20, Some(&stranger()), "state:ready")],
            &carrying,
            Risk::High,
        ),
    ];
    for (row, later, labels, risk) in rows {
        let issue = filed_by_app(labels, later);
        assert_eq!(decided(&issue).classes.risk, risk, "{row}");
        // The claim reads the class as the decision does.
        assert_eq!(
            factory_core::readiness::classes(&issue, &authority(), APP).risk,
            risk,
            "{row}"
        );
    }
}

#[test]
fn the_exception_is_for_the_app_s_own_issue_at_its_creation_alone() {
    let ready = labeled(20, Some(&operator()), "state:ready");
    let labels = ["risk:low", "state:ready"];
    // The App's label on an issue that the operator wrote.
    let mut operators = filed_by_app(&labels, vec![ready.clone()]);
    operators.author = Some(operator());
    // A label that the App applied after the creation.
    let mut later = filed_by_app(&labels, vec![ready.clone()]);
    later.created_at = Some(at(4));
    // Another App's issue and label.
    let mut other = filed_by_app(&labels, vec![ready]);
    other.author = Some(other_bot());
    for event in &mut other.events {
        event.actor = Some(other_bot());
    }
    other.events.last_mut().expect("an event").actor = Some(operator());
    for (case, issue) in [
        ("operator's", operators),
        ("later", later),
        ("other", other),
    ] {
        assert_eq!(decided(&issue).classes.risk, Risk::High, "{case}");
    }
}

#[test]
fn the_app_s_label_at_creation_never_approves() {
    let issue = filed_by_app(
        &["state:ready", "factory:hold"],
        vec![
            labeled(5, Some(&app()), "state:ready"),
            labeled(5, Some(&app()), "factory:hold"),
        ],
    );
    let inputs = decided(&issue);
    assert_eq!(
        inputs.ready,
        Standing::Fails {
            actor: Some(&app())
        }
    );
    // No authorised actor applied `state:ready`, so nothing is covered.
    assert!(matches!(inputs.hold, Standing::Fails { .. }));
}
