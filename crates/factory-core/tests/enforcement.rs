//! The detection of the enforcement mode of SPEC 4.1 from the rules that
//! GitHub lists for the default branch: each rule of 20.3, its parameters,
//! the factory checks bound to the factory App, the CI checks of VAL-8, and
//! the rules of more than one ruleset read as DEP-5 says.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use factory_core::config::RequiredCheck;
use factory_core::enforcement::{Detection, Mode, Record, Rule, Ruleset, Unmet, detect};
use factory_core::engine::Timestamp;
use serde_json::{Value, json};

/// The factory App of these tests.
const FACTORY: u64 = 2_396_183;

/// GitHub Actions, the App of the CI checks of DEV-8.
const ACTIONS: u64 = 15_368;

fn rule(kind: &str, ruleset: u64, parameters: Value) -> Rule {
    Rule {
        kind: kind.to_owned(),
        ruleset_id: Some(ruleset),
        parameters,
    }
}

fn ci() -> Vec<RequiredCheck> {
    vec![
        RequiredCheck {
            name: "check (x86_64)".to_owned(),
            app_id: ACTIONS,
        },
        RequiredCheck {
            name: "check (aarch64)".to_owned(),
            app_id: ACTIONS,
        },
    ]
}

fn checks(entries: &[(&str, Option<u64>)]) -> Value {
    Value::from(
        entries
            .iter()
            .map(|(context, app)| match app {
                Some(app) => json!({ "context": context, "integration_id": app }),
                None => json!({ "context": context }),
            })
            .collect::<Vec<_>>(),
    )
}

/// The ruleset of 20.3 for the default branch, with the CI checks of
/// [`ci`], as GitHub lists its rules.
fn recommended(ruleset: u64) -> Vec<Rule> {
    vec![
        rule(
            "pull_request",
            ruleset,
            json!({
                "required_approving_review_count": 1,
                "dismiss_stale_reviews_on_push": true,
                "require_code_owner_review": true,
                "require_last_push_approval": true,
                "required_review_thread_resolution": false,
                "automatic_copilot_code_review_enabled": false,
                "allowed_merge_methods": ["merge", "squash", "rebase"],
            }),
        ),
        rule(
            "required_status_checks",
            ruleset,
            json!({
                "strict_required_status_checks_policy": false,
                "do_not_enforce_on_create": false,
                "required_status_checks": checks(&[
                    ("factory/integrity", Some(FACTORY)),
                    ("factory/verify", Some(FACTORY)),
                    ("factory/review", Some(FACTORY)),
                    ("check (x86_64)", Some(ACTIONS)),
                    ("check (aarch64)", Some(ACTIONS)),
                ]),
            }),
        ),
        rule("non_fast_forward", ruleset, Value::Null),
        rule("deletion", ruleset, Value::Null),
    ]
}

/// The ruleset of DEV-8: a pull request with zero approvals, the two CI
/// checks from GitHub Actions, no force push, no deletion.
fn dev_8(ruleset: u64) -> Vec<Rule> {
    vec![
        rule("deletion", ruleset, Value::Null),
        rule("non_fast_forward", ruleset, Value::Null),
        rule(
            "pull_request",
            ruleset,
            json!({
                "required_approving_review_count": 0,
                "dismiss_stale_reviews_on_push": false,
                "require_code_owner_review": false,
                "require_last_push_approval": false,
                "required_review_thread_resolution": false,
            }),
        ),
        rule(
            "required_status_checks",
            ruleset,
            json!({
                "strict_required_status_checks_policy": false,
                "do_not_enforce_on_create": false,
                "required_status_checks": checks(&[
                    ("check (x86_64)", Some(ACTIONS)),
                    ("check (aarch64)", Some(ACTIONS)),
                ]),
            }),
        ),
    ]
}

fn detected(rules: &[Rule]) -> Detection {
    detect(rules, FACTORY, &ci())
}

#[test]
fn the_ruleset_of_20_3_is_enforced_with_its_bypass_list_unverified() {
    let detection = detected(&recommended(1));
    assert_eq!(detection.mode, Mode::EnforcedUnverified);
    assert!(detection.unmet.is_empty(), "{:?}", detection.unmet);
    assert_eq!(
        detection.mode.to_string(),
        "enforced (bypass list unverified)"
    );
}

#[test]
fn the_pair_of_dev_8_and_20_3_is_enforced_in_either_order() {
    let mut pair = dev_8(27_671_324);
    pair.extend(recommended(28_133_233));
    assert_eq!(detected(&pair).mode, Mode::EnforcedUnverified);
    let mut pair = recommended(28_133_233);
    pair.extend(dev_8(27_671_324));
    assert_eq!(detected(&pair).mode, Mode::EnforcedUnverified);
}

#[test]
fn the_ruleset_of_dev_8_alone_is_factory_enforced() {
    let detection = detected(&dev_8(27_671_324));
    assert_eq!(detection.mode, Mode::FactoryEnforced);
    assert_eq!(detection.mode.to_string(), "factory-enforced");
    assert_eq!(
        detection.unmet,
        vec![Unmet::PullRequest, Unmet::StatusChecks]
    );
}

#[test]
fn no_rule_is_factory_enforced_with_every_rule_unmet() {
    let detection = detected(&[]);
    assert_eq!(detection.mode, Mode::FactoryEnforced);
    assert_eq!(
        detection.unmet,
        vec![
            Unmet::PullRequest,
            Unmet::StatusChecks,
            Unmet::NonFastForward,
            Unmet::Deletion,
        ]
    );
}

#[test]
fn a_missing_rule_is_factory_enforced() {
    for (kind, unmet) in [
        ("pull_request", Unmet::PullRequest),
        ("required_status_checks", Unmet::StatusChecks),
        ("non_fast_forward", Unmet::NonFastForward),
        ("deletion", Unmet::Deletion),
    ] {
        let rules: Vec<Rule> = recommended(1)
            .into_iter()
            .filter(|rule| rule.kind != kind)
            .collect();
        let detection = detected(&rules);
        assert_eq!(detection.mode, Mode::FactoryEnforced, "{kind}");
        assert_eq!(detection.unmet, vec![unmet], "{kind}");
    }
}

/// The ruleset of 20.3 with one parameter of the rule `kind` replaced.
fn weakened(kind: &str, pointer: &str, value: Value) -> Vec<Rule> {
    let mut rules = recommended(1);
    for rule in &mut rules {
        if rule.kind == kind {
            *rule.parameters.pointer_mut(pointer).unwrap() = value.clone();
        }
    }
    rules
}

#[test]
fn a_weaker_pull_request_rule_is_factory_enforced() {
    for (pointer, value) in [
        ("/required_approving_review_count", json!(0)),
        ("/dismiss_stale_reviews_on_push", json!(false)),
        ("/require_code_owner_review", json!(false)),
        ("/require_last_push_approval", json!(false)),
    ] {
        let detection = detected(&weakened("pull_request", pointer, value));
        assert_eq!(detection.mode, Mode::FactoryEnforced, "{pointer}");
        assert_eq!(detection.unmet, vec![Unmet::PullRequest], "{pointer}");
    }
}

#[test]
fn more_approvals_are_no_weaker_rule() {
    let rules = weakened("pull_request", "/required_approving_review_count", json!(2));
    assert_eq!(detected(&rules).mode, Mode::EnforcedUnverified);
}

#[test]
fn a_pull_request_rule_without_its_parameters_is_unmet() {
    let mut rules = recommended(1);
    rules[0].parameters = Value::Null;
    assert_eq!(detected(&rules).unmet, vec![Unmet::PullRequest]);
}

#[test]
fn a_required_check_that_is_missing_or_unbound_is_factory_enforced() {
    let all = [
        ("factory/integrity", Some(FACTORY)),
        ("factory/verify", Some(FACTORY)),
        ("factory/review", Some(FACTORY)),
        ("check (x86_64)", Some(ACTIONS)),
        ("check (aarch64)", Some(ACTIONS)),
    ];
    for index in 0..all.len() {
        // Left out.
        let mut fewer = all.to_vec();
        fewer.remove(index);
        // From any source, where a source is named.
        let mut unbound = all.to_vec();
        unbound[index].1 = None;
        // From another App.
        let mut other = all.to_vec();
        other[index].1 = Some(1);
        for entries in [fewer, unbound, other] {
            let rules = weakened(
                "required_status_checks",
                "/required_status_checks",
                checks(&entries),
            );
            let detection = detected(&rules);
            assert_eq!(detection.mode, Mode::FactoryEnforced, "{entries:?}");
            assert_eq!(detection.unmet, vec![Unmet::StatusChecks], "{entries:?}");
        }
    }
}

#[test]
fn a_further_required_check_is_no_weaker_rule() {
    let rules = weakened(
        "required_status_checks",
        "/required_status_checks",
        checks(&[
            ("lint", None),
            ("factory/integrity", Some(FACTORY)),
            ("factory/verify", Some(FACTORY)),
            ("factory/review", Some(FACTORY)),
            ("check (x86_64)", Some(ACTIONS)),
            ("check (aarch64)", Some(ACTIONS)),
        ]),
    );
    assert_eq!(detected(&rules).mode, Mode::EnforcedUnverified);
}

#[test]
fn the_checks_are_matched_in_one_entry() {
    // The factory checks in one ruleset and the CI checks in another: no
    // entry holds what 20.3 asks of one rule.
    let mut rules = weakened(
        "required_status_checks",
        "/required_status_checks",
        checks(&[
            ("factory/integrity", Some(FACTORY)),
            ("factory/verify", Some(FACTORY)),
            ("factory/review", Some(FACTORY)),
        ]),
    );
    rules.extend(dev_8(2));
    assert_eq!(detected(&rules).unmet, vec![Unmet::StatusChecks]);
}

#[test]
fn a_rule_that_20_3_does_not_name_changes_nothing() {
    let mut rules = recommended(1);
    rules.push(rule("required_signatures", 2, Value::Null));
    rules.push(rule("a_type_of_later", 3, json!({ "anything": true })));
    assert_eq!(detected(&rules).mode, Mode::EnforcedUnverified);
}

#[test]
fn a_refused_read_is_factory_enforced() {
    let detection = Detection::refused();
    assert_eq!(detection.mode, Mode::FactoryEnforced);
    assert_eq!(detection.unmet, vec![Unmet::Unreadable]);
}

#[test]
fn a_mode_reads_back_from_its_key() {
    for (mode, key) in [
        (Mode::EnforcedUnverified, "enforced_unverified"),
        (Mode::FactoryEnforced, "factory_enforced"),
    ] {
        assert_eq!(mode.key(), key);
        assert_eq!(Mode::from_key(key), Some(mode));
    }
    assert_eq!(Mode::from_key("factory-enforced"), None);
}

#[test]
fn each_unmet_rule_says_what_20_3_asks() {
    let text = |unmet: Unmet| unmet.describe(FACTORY, &ci());
    assert_eq!(
        text(Unmet::PullRequest),
        "no `pull_request` rule asks for one approval or more, dismisses stale approvals, \
         asks for the approval of the last push and for code-owner review"
    );
    assert_eq!(
        text(Unmet::StatusChecks),
        "no `required_status_checks` rule requires `factory/integrity`, `factory/verify` \
         and `factory/review` from App 2396183, `check (x86_64)` from App 15368 and \
         `check (aarch64)` from App 15368"
    );
    assert_eq!(text(Unmet::NonFastForward), "no `non_fast_forward` rule");
    assert_eq!(text(Unmet::Deletion), "no `deletion` rule");
    assert_eq!(
        text(Unmet::Unreadable),
        "GitHub refused the read of the rules with a 403"
    );
    assert_eq!(
        text(Unmet::Bypass(29_919_711)),
        "the factory App may bypass ruleset 29919711: its `current_user_can_bypass` is not \
         `never`"
    );
}

#[test]
fn the_contributing_rulesets_are_those_whose_entries_meet_a_rule_of_20_3() {
    // DEP-5: the ruleset of DEV-8 meets the rules against a force push and
    // a deletion, so it contributes beside that of 20.3.
    let mut pair = dev_8(27_671_324);
    pair.extend(recommended(28_133_233));
    pair.push(rule("required_signatures", 3, Value::Null));
    assert_eq!(detected(&pair).contributing, vec![27_671_324, 28_133_233]);
    // A ruleset whose entries meet no rule of 20.3 contributes nothing.
    let mut rules = recommended(1);
    rules.push(rule(
        "pull_request",
        2,
        json!({ "required_approving_review_count": 0 }),
    ));
    assert_eq!(detected(&rules).contributing, vec![1]);
    // Nor does an entry that names no ruleset.
    let mut unnamed = recommended(1);
    for entry in &mut unnamed {
        entry.ruleset_id = None;
    }
    assert!(detected(&unnamed).contributing.is_empty());
    assert!(Detection::refused().contributing.is_empty());
}

fn ruleset(id: u64, updated_at: &str) -> Ruleset {
    Ruleset {
        id,
        updated_at: updated_at.to_owned(),
        current_user_can_bypass: Some("never".to_owned()),
    }
}

fn record(rulesets: Vec<Ruleset>) -> Record {
    Record {
        mode: Mode::EnforcedUnverified,
        at: Timestamp(1),
        rulesets,
    }
}

#[test]
fn a_ruleset_whose_updated_at_moved_has_changed() {
    let last = record(vec![
        ruleset(1, "2026-12-01T10:00:00Z"),
        ruleset(2, "2026-12-01T10:00:00Z"),
    ]);
    let now = [
        ruleset(1, "2026-12-01T10:00:00Z"),
        ruleset(2, "2026-12-18T09:30:00Z"),
    ];
    assert_eq!(last.changed(&now), vec![2]);
    assert!(last.changed(&now[..1]).is_empty());
}

#[test]
fn a_ruleset_that_contributes_anew_has_changed() {
    // Its bypass list was not read where the last detection was made.
    let last = record(vec![ruleset(1, "2026-12-01T10:00:00Z")]);
    let now = [
        ruleset(1, "2026-12-01T10:00:00Z"),
        ruleset(3, "2026-11-01T10:00:00Z"),
    ];
    assert_eq!(last.changed(&now), vec![3]);
}

/// The ruleset of 20.3 and a second whose `deletion` rule contributes,
/// with `bypass` as the second's `current_user_can_bypass`.
fn two_contributing(bypass: Option<&str>) -> Detection {
    let mut rulesets = vec![
        ruleset(1, "2026-12-01T10:00:00Z"),
        ruleset(2, "2026-12-01T10:00:00Z"),
    ];
    rulesets[1].current_user_can_bypass = bypass.map(str::to_owned);
    let mut rules = recommended(1);
    rules.push(rule("deletion", 2, Value::Null));
    detected(&rules).with(rulesets)
}

#[test]
fn a_ruleset_that_the_app_may_bypass_makes_the_mode_factory_enforced() {
    // DEP-4, P-14: the App's token reads `current_user_can_bypass` as the
    // mode of its own entry on the bypass list, and `never` without one.
    for value in ["always", "pull_requests_only", "exempt", "a value of later"] {
        let detection = two_contributing(Some(value));
        assert_eq!(detection.mode, Mode::FactoryEnforced, "{value}");
        assert_eq!(detection.unmet, vec![Unmet::Bypass(2)], "{value}");
        assert_eq!(
            detection.rulesets[1].current_user_can_bypass.as_deref(),
            Some(value)
        );
    }
}

#[test]
fn never_or_no_current_user_can_bypass_changes_no_mode() {
    let detection = two_contributing(None);
    assert_eq!(detection.mode, Mode::EnforcedUnverified);
    assert!(detection.unmet.is_empty());
}

#[test]
fn a_bypass_follows_the_rules_that_are_unmet() {
    let mut rules = recommended(1);
    rules.retain(|rule| rule.kind != "deletion");
    let mut rulesets = vec![ruleset(1, "2026-12-01T10:00:00Z")];
    rulesets[0].current_user_can_bypass = Some("always".to_owned());
    let detection = detected(&rules).with(rulesets);
    assert_eq!(detection.mode, Mode::FactoryEnforced);
    assert_eq!(detection.unmet, vec![Unmet::Deletion, Unmet::Bypass(1)]);
}
