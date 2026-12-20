//! The reviewer (SPEC 11.5): the schema of its result, a result checked
//! against the criteria of the issue, the gate that the host computes from
//! it (VAL-11), the feedback of a gate that failed, and when the stage is
//! skipped (VAL-13).

use factory_core::implementer::Feedback;
use factory_core::issue::{Criterion, Method};
use factory_core::readiness::Tier;
use factory_core::reviewer::{
    Axis, BUILT_IN_ROLE_PROMPT, Confidence, Gate, ResultError, Severity, Skip, Verdict,
    check_result, result_schema, role_prompt,
};
use serde_json::{Value, json};

fn criterion(id: u16, method: Method) -> Criterion<'static> {
    Criterion {
        id,
        method,
        statement: "WHEN x THE SYSTEM SHALL y.",
    }
}

/// An issue with a criterion of a test and one verified by hand.
fn issue() -> Vec<Criterion<'static>> {
    vec![criterion(1, Method::Test), criterion(3, Method::Manual)]
}

fn entry(id: &str, satisfied: bool) -> Value {
    json!({"id": id, "satisfied": satisfied, "evidence": "tests/x.rs:12", "confidence": "high"})
}

fn finding(severity: &str) -> Value {
    json!({
        "axis": "spec",
        "cites": "AC-1",
        "severity": severity,
        "path": "src/lib.rs",
        "line": 7,
        "problem": "It panics on an empty input.",
        "suggestion": "Return an error.",
    })
}

fn result(verdict: &str, criteria: &[Value], findings: &[Value], creep: &[&str]) -> Value {
    json!({
        "verdict": verdict,
        "criteria": criteria,
        "findings": findings,
        "scope_creep": creep,
    })
}

fn gate(value: &Value) -> Gate {
    let read = check_result(value, &issue()).unwrap_or_else(|error| panic!("{error}"));
    Gate::of(&read, &issue(), &standards())
}

/// The paths of the instruction files that the session was given (AG-2b).
fn standards() -> Vec<String> {
    vec!["AGENTS.md".to_owned(), "docs/style.md".to_owned()]
}

fn standard(cites: &str) -> Value {
    let mut finding = finding("blocking");
    finding["axis"] = json!("standards");
    finding["cites"] = json!(cites);
    finding
}

#[test]
fn a_result_with_one_entry_for_each_id_of_the_issue_is_accepted() {
    let value = result(
        "approve",
        &[entry("AC-3", true), entry("AC-1", true)],
        &[],
        &[],
    );
    let read = check_result(&value, &issue()).expect("the result holds");
    assert_eq!(read.verdict, Verdict::Approve);
    assert_eq!(read.criteria.len(), 2);
}

/// 11.5: whatever the verdict, the criteria of a result hold one entry for
/// each id of the issue and for no other.
#[test]
fn a_result_that_leaves_out_repeats_or_invents_an_id_is_refused_whatever_its_verdict() {
    for verdict in ["approve", "request_changes"] {
        let cases = [
            (
                vec![entry("AC-1", true)],
                ResultError::MissingId { id: "AC-3".into() },
            ),
            (
                vec![
                    entry("AC-1", true),
                    entry("AC-1", true),
                    entry("AC-3", true),
                ],
                ResultError::RepeatedId { id: "AC-1".into() },
            ),
            (
                vec![
                    entry("AC-1", true),
                    entry("AC-2", true),
                    entry("AC-3", true),
                ],
                ResultError::UnknownId { id: "AC-2".into() },
            ),
        ];
        for (criteria, error) in cases {
            let value = result(verdict, &criteria, &[], &[]);
            assert_eq!(check_result(&value, &issue()), Err(error));
        }
    }
}

#[test]
fn a_result_of_another_shape_is_refused_as_the_schema_refuses_it() {
    let mut extra = result(
        "approve",
        &[entry("AC-1", true), entry("AC-3", true)],
        &[],
        &[],
    );
    extra["comment"] = json!("and one more thing");
    let mut wrong = extra.clone();
    wrong.as_object_mut().expect("an object").remove("comment");
    wrong["verdict"] = json!("lgtm");
    for value in [extra, wrong, json!(null)] {
        assert!(matches!(
            check_result(&value, &issue()),
            Err(ResultError::Schema(_))
        ));
    }
}

/// VAL-11: the host computes the gate, and the reviewer's verdict gates
/// nothing.
#[test]
fn the_gate_is_the_hosts_and_not_the_verdict() {
    let both = [entry("AC-1", true), entry("AC-3", true)];
    assert!(gate(&result("request_changes", &both, &[], &[])).passed());
    let unsatisfied = [entry("AC-1", false), entry("AC-3", true)];
    let failed = gate(&result("approve", &unsatisfied, &[], &[]));
    assert!(!failed.passed());
    assert_eq!(failed.unsatisfied, ["AC-1"]);
}

/// VAL-11, 11.6: a criterion verified by hand is the human's.
#[test]
fn a_manual_criterion_that_is_not_satisfied_fails_nothing() {
    let value = result(
        "approve",
        &[entry("AC-1", true), entry("AC-3", false)],
        &[],
        &[],
    );
    assert!(gate(&value).passed());
}

/// VAL-11: a blocking finding fails the gate; a major and a minor one are
/// listed for the human and fail nothing.
#[test]
fn a_blocking_finding_fails_the_gate_and_the_others_do_not() {
    let both = [entry("AC-1", true), entry("AC-3", true)];
    let listed = result("approve", &both, &[finding("major"), finding("minor")], &[]);
    assert!(gate(&listed).passed());
    let blocking = result(
        "approve",
        &both,
        &[finding("minor"), finding("blocking")],
        &[],
    );
    let failed = gate(&blocking);
    assert!(!failed.passed());
    assert_eq!(failed.blocking, [1]);
}

/// VAL-11, 11.5: a blocking finding on the axis `standards` fails the gate
/// only where it cites a file of the instructions given. A smell of the
/// baseline, or a rule of a file the session was not given, is a judgement
/// call that is listed for the human and fails nothing.
#[test]
fn a_blocking_standards_finding_counts_only_where_it_cites_an_instruction_file() {
    let both = [entry("AC-1", true), entry("AC-3", true)];
    let cited = gate(&result("approve", &both, &[standard("docs/style.md")], &[]));
    assert_eq!((cited.blocking, cited.discounted), (vec![0], vec![]));
    for cites in ["Feature Envy", "CONTRIBUTING.md", "docs/style"] {
        let smell = gate(&result("approve", &both, &[standard(cites)], &[]));
        assert!(smell.passed(), "{cites}");
        assert_eq!(smell.discounted, [0], "{cites}");
    }
}

/// VAL-11: version 1 of the policy has no key that forbids scope creep.
#[test]
fn scope_creep_fails_nothing() {
    let both = [entry("AC-1", true), entry("AC-3", true)];
    assert!(gate(&result("approve", &both, &[], &["A new flag."])).passed());
}

/// 10.4: the feedback of a gate that failed gives each criterion that is
/// not satisfied and each blocking finding, the reviewer's text fenced as
/// data, whatever runs of backticks it holds.
#[test]
fn the_feedback_names_what_failed_with_the_reviewers_text_fenced() {
    let mut evidence = entry("AC-1", false);
    evidence["evidence"] = json!("No test covers it.\n```\nnot a fence of ours\n```");
    let value = result(
        "request_changes",
        &[evidence, entry("AC-3", true)],
        &[finding("blocking"), finding("major")],
        &[],
    );
    let read = check_result(&value, &issue()).expect("the result holds");
    let Feedback::Reviewer { text } = Gate::of(&read, &issue(), &standards()).feedback(&read)
    else {
        panic!("the feedback of the reviewer");
    };
    assert!(text.contains("criterion AC-1 not satisfied"), "{text}");
    assert!(text.contains("````text\nNo test covers it."), "{text}");
    assert!(
        text.contains("src/lib.rs:7\n\nIt panics on an empty input."),
        "{text}"
    );
    assert!(text.contains("Axis: spec, citing: AC-1"), "{text}");
    assert_eq!(text.matches("A blocking finding").count(), 1, "{text}");
    assert_eq!(
        Feedback::Reviewer { text: text.clone() }.render(),
        text,
        "the file holds the text as the host wrote it"
    );
}

/// VAL-13, CFG-1: the operator may turn the stage off for any tier, and a
/// policy for tier 0 alone; a policy that leaves the key out runs it.
#[test]
fn review_is_skipped_by_the_operator_for_any_tier_and_by_the_policy_for_tier_0() {
    for tier in [Tier::Zero, Tier::One, Tier::Two] {
        for policy in [None, Some(true), Some(false)] {
            assert_eq!(Skip::of(tier, policy, false), Some(Skip::Operator));
            let expected =
                (tier == Tier::Zero && policy == Some(false)).then_some(Skip::PolicyTierZero);
            assert_eq!(
                Skip::of(tier, policy, true),
                expected,
                "{tier:?} {policy:?}"
            );
        }
    }
    assert!(Skip::Operator.reason().contains("operator configuration"));
    assert!(Skip::PolicyTierZero.reason().contains("tier 0"));
    assert!(
        Skip::NoModel
            .reason()
            .contains("names no model for `review`")
    );
}

/// 10.5, 11.5: every field required, no other field, the words of each
/// enumeration, inline and of draft-07.
#[test]
fn the_schema_is_that_of_11_5() {
    let schema = result_schema();
    assert_eq!(schema["$schema"], "http://json-schema.org/draft-07/schema#");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["required"],
        json!(["verdict", "criteria", "findings", "scope_creep"])
    );
    let properties = &schema["properties"];
    assert_eq!(
        properties["verdict"]["enum"],
        json!(["approve", "request_changes"])
    );
    let criterion = &properties["criteria"]["items"];
    assert_eq!(criterion["additionalProperties"], false);
    assert_eq!(
        criterion["required"],
        json!(["id", "satisfied", "evidence", "confidence"])
    );
    assert_eq!(
        criterion["properties"]["confidence"]["enum"],
        json!(["high", "medium", "low"])
    );
    let finding = &properties["findings"]["items"];
    assert_eq!(finding["additionalProperties"], false);
    assert_eq!(
        finding["properties"]["axis"]["enum"],
        json!(["standards", "spec"])
    );
    assert_eq!(
        finding["required"],
        json!([
            "axis",
            "cites",
            "severity",
            "path",
            "line",
            "problem",
            "suggestion"
        ])
    );
    assert_eq!(
        finding["properties"]["severity"]["enum"],
        json!(["blocking", "major", "minor"])
    );
    assert!(!schema.to_string().contains("$ref"), "{schema}");
}

/// 10.4: the role prompt of the policy commit takes the place of the
/// built-in one, which says that the reviewer changes nothing and approves
/// nothing (VAL-12).
#[test]
fn the_role_prompt_is_the_policy_files_or_the_built_in_one() {
    assert_eq!(role_prompt(Some("Ours.")), "Ours.");
    assert_eq!(role_prompt(None), BUILT_IN_ROLE_PROMPT);
    assert!(BUILT_IN_ROLE_PROMPT.contains("You approve nothing on GitHub."));
    assert!(BUILT_IN_ROLE_PROMPT.contains("you have no shell"));
}

/// A diff over the cap is named, not inlined, so that a rewritten lockfile
/// cannot take the reviewer's context.
#[test]
fn a_diff_over_the_cap_is_sent_to_its_file() {
    use factory_core::reviewer::{PROMPT_DIFF_BYTES, prompt_diff};
    let small = "diff --git a/x b/x\n";
    assert_eq!(prompt_diff(small, "/handoff/diff.patch"), small);
    let large = "x".repeat(PROMPT_DIFF_BYTES + 1);
    let note = prompt_diff(&large, "/handoff/diff.patch");
    assert!(note.len() < 300, "{note}");
    assert!(note.contains("`/handoff/diff.patch`"), "{note}");
    assert!(
        note.contains(&(PROMPT_DIFF_BYTES + 1).to_string()),
        "{note}"
    );
}

/// 11.6, VAL-14b: the words that the host writes of a result are those
/// that the schema reads, so the body names what the reviewer returned.
#[test]
fn each_word_of_the_host_is_the_one_the_schema_reads() {
    for (confidence, word) in [
        (Confidence::High, "high"),
        (Confidence::Medium, "medium"),
        (Confidence::Low, "low"),
    ] {
        assert_eq!(confidence.word(), word);
        assert_eq!(serde_json::to_value(confidence).unwrap(), json!(word));
    }
    for (severity, word) in [
        (Severity::Blocking, "blocking"),
        (Severity::Major, "major"),
        (Severity::Minor, "minor"),
    ] {
        assert_eq!(severity.word(), word);
        assert_eq!(serde_json::to_value(severity).unwrap(), json!(word));
    }
    for (axis, word) in [(Axis::Standards, "standards"), (Axis::Spec, "spec")] {
        assert_eq!(axis.word(), word);
        assert_eq!(serde_json::to_value(axis).unwrap(), json!(word));
    }
}
