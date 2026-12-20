//! The planner (SPEC 10.5, 7.3): the schema of its result, a result checked
//! against the rule of 10.5 on `issues`, the plan that the host writes, and
//! when the stage is skipped (7.3, CFG-1).

use factory_core::planner::{
    BUILT_IN_ROLE_PROMPT, PLAN_BYTES, ResultError, Skip, Status, check_result, result_schema,
    role_prompt,
};
use factory_core::policy::PlanStage;
use factory_core::readiness::Tier;
use serde_json::{Value, json};

fn proposed(key: &str) -> Value {
    json!({
        "key": key,
        "title": "Parse the header",
        "body": "## What to build\n\nThe header.",
        "risk": "low",
        "blocked_by": [],
        "spec_delta": false,
    })
}

fn result(status: &str, plan: &str, issues: &[Value]) -> Value {
    json!({
        "status": status,
        "summary": "Change the parser.",
        "plan_markdown": plan,
        "questions": [],
        "issues": issues,
    })
}

/// 10.5: a plan of tier 1 with no proposed issue is read, with its plan.
#[test]
fn a_plan_of_tier_one_is_read() {
    let read = check_result(
        &result("success", "# Plan\n\nEdit `src/lib.rs`.\n", &[]),
        Tier::One,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(read.status, Status::Success);
    assert_eq!(read.plan_markdown, "# Plan\n\nEdit `src/lib.rs`.\n");
    assert!(read.issues.is_empty());
}

/// 10.5: `issues` is forbidden outside tier 2, whatever the status.
#[test]
fn issues_outside_tier_two_are_refused() {
    for tier in [Tier::Zero, Tier::One] {
        for status in ["success", "needs_human", "failed"] {
            assert_eq!(
                check_result(&result(status, "plan", &[proposed("S1")]), tier),
                Err(ResultError::IssuesOutsideTierTwo),
                "{tier:?} {status}"
            );
        }
    }
}

/// 10.5: `issues` is required for tier 2: a plan that succeeds proposes at
/// least one, and one that does not succeed may propose none.
#[test]
fn a_plan_of_tier_two_proposes_issues() {
    assert_eq!(
        check_result(&result("success", "plan", &[]), Tier::Two),
        Err(ResultError::NoIssuesInTierTwo)
    );
    let read = check_result(
        &result("success", "plan", &[proposed("S1"), proposed("S2")]),
        Tier::Two,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(read.issues.len(), 2);
    for status in ["needs_human", "failed"] {
        assert!(check_result(&result(status, "plan", &[]), Tier::Two).is_ok());
    }
}

/// 10.5: `plan_markdown` is at most 32 KiB, which the host holds it to.
#[test]
fn a_plan_over_its_cap_is_refused() {
    let at_cap = "x".repeat(PLAN_BYTES);
    assert!(check_result(&result("success", &at_cap, &[]), Tier::One).is_ok());
    let over = "x".repeat(PLAN_BYTES + 1);
    assert_eq!(
        check_result(&result("success", &over, &[]), Tier::One),
        Err(ResultError::PlanTooLong {
            bytes: PLAN_BYTES + 1
        })
    );
}

/// 10.5: a field left out, an unknown field and an unknown value are each
/// refused as the schema refuses them.
#[test]
fn a_result_of_another_shape_is_refused() {
    let mut missing = result("success", "plan", &[]);
    missing
        .as_object_mut()
        .map(|object| object.remove("issues"));
    let mut extra = result("success", "plan", &[]);
    extra["files"] = json!([]);
    for value in [missing, extra, result("done", "plan", &[])] {
        assert!(
            matches!(check_result(&value, Tier::One), Err(ResultError::Schema(_))),
            "{value}"
        );
    }
}

/// 10.5: the schema is of draft-07, every field required and no other
/// allowed, inline.
#[test]
fn the_schema_is_of_draft_07_and_closed() {
    let schema = result_schema();
    assert_eq!(
        schema["$schema"],
        json!("http://json-schema.org/draft-07/schema#")
    );
    assert_eq!(schema["additionalProperties"], json!(false));
    let mut required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap_or_else(|| panic!("no required"))
        .iter()
        .filter_map(Value::as_str)
        .collect();
    required.sort_unstable();
    assert_eq!(
        required,
        ["issues", "plan_markdown", "questions", "status", "summary"]
    );
    assert!(!schema.to_string().contains("$ref"));
}

/// 7.3, CFG-1: tier 0 never plans; a policy's `false` skips the stage for
/// tier 1 where the plan gate does not apply; a policy that leaves the key
/// out, or holds `"auto"`, plans for tiers 1 and 2.
#[test]
fn the_stage_is_skipped_for_tier_zero_and_where_the_policy_may() {
    for policy in [None, Some(PlanStage::Auto), Some(PlanStage::Off)] {
        for gated in [false, true] {
            assert_eq!(
                Skip::of(Tier::Zero, gated, policy),
                Some(Skip::TierZero),
                "{policy:?} {gated}"
            );
            assert_eq!(Skip::of(Tier::Two, gated, policy), None, "{policy:?}");
        }
    }
    for policy in [None, Some(PlanStage::Auto)] {
        assert_eq!(Skip::of(Tier::One, false, policy), None);
        assert_eq!(Skip::of(Tier::One, true, policy), None);
    }
    assert_eq!(
        Skip::of(Tier::One, false, Some(PlanStage::Off)),
        Some(Skip::Policy)
    );
    // `false` never removes the plan gate (7.4).
    assert_eq!(Skip::of(Tier::One, true, Some(PlanStage::Off)), None);
}

/// 10.4, AG-21: the built-in role prompt is the one where the policy has
/// none, and says what AG-21 asks of every role given the instructions.
#[test]
fn the_built_in_role_prompt_says_what_ag_21_asks() {
    assert_eq!(role_prompt(None), BUILT_IN_ROLE_PROMPT);
    assert_eq!(role_prompt(Some("mine")), "mine");
    for said in [
        "branches, pull requests, the issue tracker and git hooks",
        "You hold no GitHub credential",
        "You write no file",
        "you have no shell",
    ] {
        assert!(BUILT_IN_ROLE_PROMPT.contains(said), "{said}");
    }
}
