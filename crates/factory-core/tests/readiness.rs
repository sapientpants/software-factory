//! What the claim decides from its read of an issue: SEC-1 on `state:ready`,
//! rules 1, 2, 6 and 7 of 5.3, the classes, and the comments of SEC-3.

#![expect(
    clippy::expect_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use factory_core::readiness::{
    Account, AccountKind, Authority, Change, Comments, DispatchKey, Edit, Event, Issue,
    IssueComment, Place, Refusal, Risk, Tier, Timestamp, accounts, approval, classes,
    rebuilt_approval,
};

const BOT: u64 = 361_295_021;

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

fn bot(id: u64) -> Account {
    Account {
        kind: AccountKind::Bot,
        login: "sf-scratch-app".to_owned(),
        id: Some(id),
    }
}

/// The time `second` seconds into one minute.
fn at(second: u32) -> Timestamp {
    Timestamp::parse(&format!("2026-11-20T20:10:{second:02}Z")).expect("a time")
}

fn event(second: u32, actor: &Account, change: Change) -> Event {
    Event {
        at: at(second),
        actor: Some(actor.clone()),
        change,
    }
}

fn labeled(second: u32, actor: &Account, label: &str) -> Event {
    event(second, actor, Change::Labeled(label.to_owned()))
}

fn unlabeled(second: u32, actor: &Account, label: &str) -> Event {
    event(second, actor, Change::Unlabeled(label.to_owned()))
}

/// The operator is an authorised actor, and the stranger is none.
fn authority() -> Authority {
    let mut authority = Authority::default();
    authority.record(1, true);
    authority.record(2, false);
    authority
}

/// An issue of the operator's that they approved at second 30.
fn issue() -> Issue {
    Issue {
        open: true,
        created_at: None,
        title: "A title".to_owned(),
        body: "A body".to_owned(),
        last_edited_at: None,
        author: Some(operator()),
        labels: vec!["state:ready".to_owned()],
        edits: Vec::new(),
        more_edits: false,
        events: vec![labeled(30, &operator(), "state:ready")],
    }
}

fn refusals(issue: &Issue) -> Vec<Refusal> {
    approval(issue, &authority(), BOT).expect_err("a refusal")
}

#[test]
fn an_issue_that_the_operator_wrote_and_approved_names_its_approver() {
    let issue = issue();
    let approved = approval(&issue, &authority(), BOT).expect("an approval");
    assert_eq!(approved.approver, &operator());
    assert_eq!(approved.at, &at(30));
}

// SEC-1, and rules 1 and 2.

#[test]
fn a_closed_issue_one_without_the_label_and_a_held_one_are_refused_each_by_name() {
    let mut issue = issue();
    issue.open = false;
    issue.labels = vec!["factory:hold".to_owned()];
    assert_eq!(
        refusals(&issue),
        [Refusal::Closed, Refusal::NotReady, Refusal::Held]
    );
}

#[test]
fn a_hold_is_honoured_whoever_applied_it() {
    let mut issue = issue();
    issue.labels.push("factory:hold".to_owned());
    issue.events.push(labeled(40, &stranger(), "factory:hold"));
    assert_eq!(refusals(&issue), [Refusal::Held]);
}

#[test]
fn the_label_name_is_compared_exactly() {
    let mut issue = issue();
    issue.labels = vec!["State:Ready".to_owned()];
    assert_eq!(refusals(&issue), [Refusal::NotReady]);
}

#[test]
fn the_most_recent_labeled_event_is_the_one_that_counts() {
    let mut issue = issue();
    issue.events = vec![
        labeled(10, &operator(), "state:ready"),
        unlabeled(11, &operator(), "state:ready"),
        labeled(12, &stranger(), "state:ready"),
        labeled(13, &operator(), "tier:1"),
    ];
    assert_eq!(
        refusals(&issue),
        [Refusal::ApprovedBy {
            actor: Some(stranger())
        }]
    );
    issue.events.push(labeled(14, &operator(), "state:ready"));
    let authority = authority();
    let approved = approval(&issue, &authority, BOT).expect("an approval");
    assert_eq!(approved.at, &at(14));
}

#[test]
fn a_label_with_no_event_or_a_later_unlabeled_one_is_no_approval() {
    let mut issue = issue();
    issue.events.push(unlabeled(31, &stranger(), "state:ready"));
    assert_eq!(refusals(&issue), [Refusal::NoApprovalEvent]);
    issue.events.clear();
    assert_eq!(refusals(&issue), [Refusal::NoApprovalEvent]);
}

/// 8.4, step 4: on a rebuild the approver is the actor of the latest
/// `labeled` event of `state:ready`, also where the claim removed the label
/// after it, where SEC-1 authorises it.
#[test]
fn a_rebuild_reads_the_approver_from_the_latest_labeled_event_whatever_follows() {
    let mut issue = issue();
    issue.labels = vec!["state:in-review".to_owned()];
    issue.events = vec![
        labeled(10, &stranger(), "state:ready"),
        unlabeled(11, &operator(), "state:ready"),
        labeled(12, &operator(), "state:ready"),
        labeled(13, &operator(), "tier:1"),
        unlabeled(14, &bot(BOT), "state:ready"),
    ];
    let authority = authority();
    let approved = rebuilt_approval(&issue, &authority).expect("an approval");
    assert_eq!(approved.approver, &operator());
    assert_eq!(approved.at, &at(12));

    issue.events.push(labeled(15, &stranger(), "state:ready"));
    assert_eq!(rebuilt_approval(&issue, &authority), None);
    issue
        .events
        .retain(|event| event.change == Change::Labeled("tier:1".to_owned()));
    assert_eq!(rebuilt_approval(&issue, &authority), None);
}

#[test]
fn a_bot_and_an_account_that_github_does_not_name_approve_nothing() {
    let mut issue = issue();
    issue.events = vec![labeled(30, &bot(1), "state:ready")];
    assert_eq!(
        refusals(&issue),
        [Refusal::ApprovedBy {
            actor: Some(bot(1))
        }]
    );
    issue.events[0].actor = None;
    assert_eq!(refusals(&issue), [Refusal::ApprovedBy { actor: None }]);
}

// Rule 6.

#[test]
fn an_edit_in_the_second_of_the_label_or_later_fails_rule_6_and_one_before_passes() {
    for (second, passes) in [(29, true), (30, false), (31, false)] {
        let mut edited = issue();
        edited.last_edited_at = Some(at(second));
        let mut renamed = issue();
        renamed
            .events
            .push(event(second, &operator(), Change::Renamed));
        if passes {
            assert!(approval(&edited, &authority(), BOT).is_ok());
            assert!(approval(&renamed, &authority(), BOT).is_ok());
        } else {
            let approved = at(30);
            let edited_at = at(second);
            assert_eq!(
                refusals(&edited),
                [Refusal::BodyEdited {
                    edited: edited_at.clone(),
                    approved: approved.clone()
                }]
            );
            assert_eq!(
                refusals(&renamed),
                [Refusal::TitleEdited {
                    edited: edited_at,
                    approved
                }]
            );
        }
    }
}

#[test]
fn rule_6_takes_the_last_rename() {
    let mut issue = issue();
    issue.events = vec![
        event(10, &operator(), Change::Renamed),
        labeled(30, &operator(), "state:ready"),
        event(40, &operator(), Change::Renamed),
        event(41, &operator(), Change::Renamed),
    ];
    assert_eq!(
        refusals(&issue),
        [Refusal::TitleEdited {
            edited: at(41),
            approved: at(30)
        }]
    );
}

// Rule 7.

#[test]
fn rule_7_names_each_account_and_where_it_stands() {
    let mut issue = issue();
    issue.author = Some(stranger());
    issue.edits = vec![
        Edit {
            at: at(9),
            editor: Some(operator()),
        },
        Edit {
            at: at(8),
            editor: Some(stranger()),
        },
    ];
    issue
        .events
        .insert(0, event(7, &stranger(), Change::Renamed));
    let refused = |place| Refusal::NotAdmitted {
        account: Some(stranger()),
        place,
    };
    assert_eq!(
        refusals(&issue),
        [
            refused(Place::Author),
            refused(Place::BodyEdit(at(8))),
            refused(Place::Rename(at(7))),
        ]
    );
}

#[test]
fn an_author_an_editor_and_an_actor_that_github_does_not_name_each_fail_rule_7() {
    let mut issue = issue();
    issue.author = None;
    issue.edits = vec![Edit {
        at: at(8),
        editor: None,
    }];
    issue.events.insert(
        0,
        Event {
            at: at(7),
            actor: None,
            change: Change::Renamed,
        },
    );
    let refused = |place| Refusal::NotAdmitted {
        account: None,
        place,
    };
    assert_eq!(
        refusals(&issue),
        [
            refused(Place::Author),
            refused(Place::BodyEdit(at(8))),
            refused(Place::Rename(at(7))),
        ]
    );
}

#[test]
fn an_account_whose_permission_was_not_read_or_that_has_no_id_is_not_admitted() {
    let mut issue = issue();
    for account in [
        user("someone", 3),
        Account {
            id: None,
            ..operator()
        },
    ] {
        issue.author = Some(account.clone());
        assert_eq!(
            refusals(&issue),
            [Refusal::NotAdmitted {
                account: Some(account),
                place: Place::Author
            }]
        );
    }
}

#[test]
fn the_app_is_admitted_on_an_issue_that_it_filed_and_on_no_other() {
    let mut issue = issue();
    let edit = Edit {
        at: at(8),
        editor: Some(bot(BOT)),
    };
    issue.edits = vec![edit];
    issue.events.insert(0, event(7, &bot(BOT), Change::Renamed));
    let refused = |place| Refusal::NotAdmitted {
        account: Some(bot(BOT)),
        place,
    };
    assert_eq!(
        refusals(&issue),
        [
            refused(Place::BodyEdit(at(8))),
            refused(Place::Rename(at(7)))
        ]
    );
    issue.author = Some(bot(BOT));
    assert!(approval(&issue, &authority(), BOT).is_ok());
}

#[test]
fn another_app_and_a_user_with_the_id_of_the_app_are_not_the_app() {
    let mut issue = issue();
    for account in [bot(41_898_282), user("sf-scratch-app", BOT)] {
        issue.author = Some(account.clone());
        assert_eq!(
            refusals(&issue),
            [Refusal::NotAdmitted {
                account: Some(account),
                place: Place::Author
            }]
        );
    }
}

#[test]
fn on_an_issue_of_the_app_another_app_is_still_refused() {
    let mut issue = issue();
    issue.author = Some(bot(BOT));
    issue.edits = vec![Edit {
        at: at(8),
        editor: Some(bot(41_898_282)),
    }];
    assert_eq!(refusals(&issue).len(), 1);
}

#[test]
fn an_edit_history_of_100_entries_or_with_a_further_page_is_not_known_to_be_whole() {
    let edits = |count| {
        vec![
            Edit {
                at: at(8),
                editor: Some(operator()),
            };
            count
        ]
    };
    let mut issue = issue();
    issue.edits = edits(99);
    assert!(approval(&issue, &authority(), BOT).is_ok());
    issue.more_edits = true;
    assert_eq!(refusals(&issue), [Refusal::EditHistoryNotWhole]);
    issue.more_edits = false;
    issue.edits = edits(100);
    assert_eq!(refusals(&issue), [Refusal::EditHistoryNotWhole]);
}

#[test]
fn an_authority_holds_those_that_were_recorded_whatever_they_may_do() {
    let authority = authority();
    assert!(authority.holds(1) && authority.holds(2) && !authority.holds(3));
}

// The accounts to ask for.

#[test]
fn each_user_that_a_rule_asks_about_is_listed_once_and_no_bot() {
    let mut issue = issue();
    let (editor, renamer, tierer, remover, other) = (
        user("editor", 3),
        user("renamer", 4),
        user("tierer", 5),
        user("remover", 6),
        user("other", 7),
    );
    issue.edits = vec![
        Edit {
            at: at(9),
            editor: Some(editor.clone()),
        },
        Edit {
            at: at(8),
            editor: Some(operator()),
        },
        Edit {
            at: at(7),
            editor: None,
        },
        Edit {
            at: at(6),
            editor: Some(bot(BOT)),
        },
    ];
    issue.events = vec![
        event(1, &renamer, Change::Renamed),
        labeled(2, &tierer, "tier:0"),
        unlabeled(3, &remover, "tier:0"),
        // Nothing asks about these three.
        labeled(4, &other, "bug"),
        labeled(5, &other, "state:ready"),
        unlabeled(6, &other, "state:ready"),
        labeled(30, &operator(), "state:ready"),
    ];
    assert_eq!(
        accounts(&issue),
        [&operator(), &editor, &renamer, &tierer, &remover]
    );
}

// The classes.

fn classed(labels: &[&str], events: Vec<Event>) -> factory_core::readiness::Classes {
    let mut issue = issue();
    issue.labels = labels.iter().map(|label| (*label).to_owned()).collect();
    issue.events = events;
    classes(&issue, &authority(), BOT)
}

#[test]
fn no_label_is_tier_1_and_medium_risk() {
    let classes = classed(&["state:ready", "bug"], Vec::new());
    assert_eq!((classes.tier, classes.risk), (Tier::One, Risk::Medium));
    assert!(!classes.plan_gate && !classes.ci && !classes.spec_delta);
    assert!(classes.labels.is_empty());
}

#[test]
fn each_label_that_the_operator_applied_has_its_value_and_is_recorded() {
    for (label, tier, risk, ci, spec_delta) in [
        ("tier:0", Tier::Zero, Risk::Medium, false, false),
        ("tier:1", Tier::One, Risk::Medium, false, false),
        ("tier:2", Tier::Two, Risk::Medium, false, false),
        ("risk:low", Tier::One, Risk::Low, false, false),
        ("risk:medium", Tier::One, Risk::Medium, false, false),
        ("risk:high", Tier::One, Risk::High, false, false),
        ("type:ci", Tier::One, Risk::Medium, true, false),
        ("type:spec-delta", Tier::One, Risk::Medium, false, true),
    ] {
        let classes = classed(&[label], vec![labeled(1, &operator(), label)]);
        assert_eq!(
            (
                classes.tier,
                classes.risk,
                classes.ci,
                classes.spec_delta,
                classes.plan_gate
            ),
            (tier, risk, ci, spec_delta, false),
            "{label}"
        );
        assert_eq!(classes.labels, [label]);
    }
}

#[test]
fn a_label_that_fails_the_check_is_read_as_the_most_restrictive_value() {
    let all = ["tier:0", "risk:low", "type:ci", "type:spec-delta"];
    let by_a_stranger = all
        .iter()
        .map(|label| labeled(1, &stranger(), label))
        .collect();
    for events in [by_a_stranger, Vec::new()] {
        let classes = classed(&all, events);
        assert_eq!((classes.tier, classes.risk), (Tier::One, Risk::High));
        assert!(classes.plan_gate && !classes.ci && !classes.spec_delta);
        assert_eq!(classes.labels, all);
    }
}

#[test]
fn a_tier_that_fails_the_check_lowers_no_tier_that_stands() {
    let classes = classed(
        &["tier:0", "tier:2"],
        vec![
            labeled(1, &operator(), "tier:2"),
            labeled(2, &stranger(), "tier:0"),
        ],
    );
    assert_eq!((classes.tier, classes.plan_gate), (Tier::Two, true));
    let classes = classed(
        &["tier:0", "tier:1"],
        vec![
            labeled(1, &operator(), "tier:0"),
            labeled(2, &stranger(), "tier:1"),
        ],
    );
    assert_eq!((classes.tier, classes.plan_gate), (Tier::One, true));
}

#[test]
fn a_tier_that_anyone_else_removes_and_adds_again_stays_in_force() {
    let classes = classed(
        &["tier:2"],
        vec![
            labeled(1, &operator(), "tier:2"),
            unlabeled(2, &stranger(), "tier:2"),
            labeled(3, &stranger(), "tier:2"),
        ],
    );
    assert_eq!((classes.tier, classes.plan_gate), (Tier::Two, true));
}

#[test]
fn a_type_that_anyone_else_removes_and_adds_again_fails_the_check() {
    for label in ["type:ci", "type:spec-delta"] {
        let classes = classed(
            &[label],
            vec![
                labeled(1, &operator(), label),
                unlabeled(2, &stranger(), label),
                labeled(3, &stranger(), label),
            ],
        );
        assert!(!classes.ci && !classes.spec_delta, "{label}");
    }
}

#[test]
fn of_several_labels_in_force_the_most_restrictive_counts() {
    let labels = ["risk:high", "risk:low", "tier:2", "tier:0"];
    let classes = classed(
        &labels,
        labels
            .iter()
            .map(|label| labeled(1, &operator(), label))
            .collect(),
    );
    assert_eq!(
        (classes.tier, classes.risk, classes.plan_gate),
        (Tier::Two, Risk::High, false)
    );
}

#[test]
fn a_removal_by_anyone_but_an_authorised_actor_is_ignored() {
    let on = || labeled(1, &operator(), "risk:high");
    let risk = |events| classed(&[], events).risk;
    assert_eq!(
        risk(vec![on(), unlabeled(2, &stranger(), "risk:high")]),
        Risk::High
    );
    assert_eq!(
        risk(vec![on(), unlabeled(2, &operator(), "risk:high")]),
        Risk::Medium
    );
    // The operator's removal holds through a stranger's label and removal.
    assert_eq!(
        risk(vec![
            on(),
            unlabeled(2, &operator(), "risk:high"),
            labeled(3, &stranger(), "risk:high"),
            unlabeled(4, &stranger(), "risk:high"),
        ]),
        Risk::Medium
    );
    // The label that a stranger swapped out stays in force beside the one
    // that they put in its place, which fails the check.
    let classes = classed(
        &["risk:low"],
        vec![
            on(),
            unlabeled(2, &stranger(), "risk:high"),
            labeled(3, &stranger(), "risk:low"),
        ],
    );
    assert_eq!(classes.risk, Risk::High);
    assert_eq!(classes.labels, ["risk:low"]);
}

// The comments of SEC-3.

#[test]
fn a_comment_is_admitted_from_an_authorised_actor_where_it_is_not_minimised() {
    let comment = |author: Option<Account>, minimised| IssueComment {
        author,
        created_at: at(1),
        body: "Text.".to_owned(),
        minimised,
    };
    let comments = Comments {
        read: vec![
            comment(Some(operator()), false),
            comment(Some(operator()), true),
            comment(Some(stranger()), false),
            comment(Some(bot(BOT)), false),
            comment(None, false),
        ],
        total_count: 7,
        oldest_read: false,
    };
    let issue = issue();
    let borrowed = comments.admitted(&authority());
    let admitted: Vec<bool> = borrowed.iter().map(|comment| comment.admitted).collect();
    assert_eq!(admitted, [true, false, false, false, false]);

    let texts = comments.texts(&issue, &borrowed);
    let snapshot = factory_core::snapshot::snapshot(&texts).expect("a snapshot");
    assert_eq!(snapshot.title.text, "A title");
    assert_eq!(snapshot.body.text, "A body");
    assert_eq!(snapshot.comments.len(), 1);
    assert_eq!(snapshot.comments[0].author, "operator");
    assert_eq!(snapshot.comments[0].created_at, "2026-11-20T20:10:01Z");
    assert_eq!(snapshot.left_out, 2);
}

#[test]
fn a_time_is_read_as_github_writes_it_and_in_no_other_form() {
    let text = "2026-11-20T20:10:25Z";
    assert_eq!(
        Timestamp::parse(text).map(|time| time.to_string()),
        Some(text.to_owned())
    );
    assert!(at(9) < at(10));
    for bad in [
        "",
        "2026-11-20T20:10:25",
        "2026-11-20T20:10:25.5Z",
        "2026-11-20 20:10:25Z",
        "2026-11-20T20:10:2xZ",
        "2026-11-20T20:10:25+",
        "x026-11-20T20:10:25Z",
        "2026x11-20T20:10:25Z",
    ] {
        assert_eq!(Timestamp::parse(bad), None, "{bad:?}");
    }
}

/// The key of an issue that carries `labels` and was opened at `created`.
fn key(labels: &[&str], created: &str) -> DispatchKey {
    let labels: Vec<String> = labels.iter().map(|label| (*label).to_owned()).collect();
    DispatchKey::of(&labels, Timestamp::parse(created).expect("a time"))
}

/// 5.3: dispatch order is priority, `priority:p0` first, then creation
/// date, the oldest first. An issue without a priority label comes after
/// `priority:p3`, and one with several takes the highest.
#[test]
fn dispatch_order_is_priority_then_the_oldest_first() {
    let early = "2026-12-01T10:00:00Z";
    let late = "2026-12-02T10:00:00Z";
    let mut keys = vec![
        ("none, early", key(&["state:ready"], early)),
        ("p3, late", key(&["priority:p3"], late)),
        ("p1, late", key(&["state:ready", "priority:p1"], late)),
        ("p1, early", key(&["priority:p1"], early)),
        (
            "p2 and p0, late",
            key(&["priority:p2", "priority:p0"], late),
        ),
        (
            "unknown, early",
            key(&["priority:p9", "priority:high"], early),
        ),
    ];
    keys.sort_by(|(_, a), (_, b)| a.cmp(b));
    let order: Vec<_> = keys.into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        order,
        [
            "p2 and p0, late",
            "p1, early",
            "p1, late",
            "p3, late",
            "none, early",
            "unknown, early",
        ]
    );
}
