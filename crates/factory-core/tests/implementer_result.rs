//! The result of an implementer session (SPEC 10.5, WI-3): its schema, and
//! a result checked against the schema and against the criteria of the
//! issue.

use factory_core::implementer::{ResultError, Status, check_result, result_schema};
use factory_core::issue::{Criterion, Method};
use serde_json::{Value, json};

fn criterion(id: u16, method: Method) -> Criterion<'static> {
    Criterion {
        id,
        method,
        statement: "WHEN x THE SYSTEM SHALL y.",
    }
}

fn issue() -> Vec<Criterion<'static>> {
    vec![criterion(1, Method::Test), criterion(3, Method::Manual)]
}

fn entry(id: &str, state: &str) -> Value {
    json!({"id": id, "state": state, "evidence": "tests/x.rs:12"})
}

fn result(status: &str, criteria: &[Value]) -> Value {
    json!({
        "status": status,
        "summary": "Did the thing.",
        "commit_subject": "Do the thing",
        "criteria": criteria,
        "questions": [],
        "follow_ups": [{"title": "Later", "body": "Something for later."}],
        "notes": "All done.",
    })
}

#[test]
fn a_success_with_one_entry_for_each_id_of_the_issue_is_accepted() {
    let value = result("success", &[entry("AC-3", "met"), entry("AC-1", "met")]);
    let read = check_result(&value, &issue()).expect("the result holds");
    assert_eq!(read.status, Status::Success);
    assert_eq!(read.notes, "All done.");
    assert_eq!(read.commit_subject, "Do the thing");
    assert_eq!(read.follow_ups.len(), 1);
}

#[test]
fn a_manual_criterion_not_met_is_allowed_with_success() {
    let value = result("success", &[entry("AC-1", "met"), entry("AC-3", "not_met")]);
    assert!(check_result(&value, &issue()).is_ok());
}

#[test]
fn a_criterion_not_met_that_is_not_manual_fails_a_success() {
    let value = result("success", &[entry("AC-1", "not_met"), entry("AC-3", "met")]);
    assert_eq!(
        check_result(&value, &issue()),
        Err(ResultError::NotMet { id: "AC-1".into() })
    );
}

#[test]
fn a_success_is_held_to_the_ids_of_the_issue() {
    let cases = [
        (
            vec![entry("AC-1", "met")],
            ResultError::MissingId { id: "AC-3".into() },
        ),
        (
            vec![
                entry("AC-1", "met"),
                entry("AC-1", "met"),
                entry("AC-3", "met"),
            ],
            ResultError::RepeatedId { id: "AC-1".into() },
        ),
        (
            vec![
                entry("AC-1", "met"),
                entry("AC-3", "met"),
                entry("AC-2", "met"),
            ],
            ResultError::UnknownId { id: "AC-2".into() },
        ),
        (
            vec![entry("AC-01", "met"), entry("AC-3", "met")],
            ResultError::UnknownId { id: "AC-01".into() },
        ),
    ];
    for (criteria, error) in cases {
        let value = result("success", &criteria);
        assert_eq!(check_result(&value, &issue()), Err(error), "{criteria:?}");
    }
}

#[test]
fn another_status_is_not_held_to_the_ids_of_the_issue() {
    for status in ["failed", "needs_human"] {
        let mut value = result(status, &[entry("AC-2", "not_met"), entry("AC-2", "met")]);
        if status == "needs_human" {
            value["questions"] = json!(["Which file?"]);
        }
        let read = check_result(&value, &issue()).expect("the result holds");
        assert_ne!(read.status, Status::Success);
    }
}

#[test]
fn questions_stand_only_with_needs_human() {
    let mut value = result("failed", &[]);
    value["questions"] = json!(["Which file?"]);
    assert_eq!(
        check_result(&value, &issue()),
        Err(ResultError::QuestionsWithoutNeedsHuman)
    );
}

#[test]
fn a_result_that_the_schema_rejects_is_refused() {
    let mut missing = result("success", &[]);
    missing.as_object_mut().expect("an object").remove("notes");
    let mut unknown = result("success", &[]);
    unknown["extra"] = json!(1);
    let mut status = result("success", &[]);
    status["status"] = json!("done");
    let mut state = result("failed", &[entry("AC-1", "partly")]);
    state["summary"] = json!("x");
    let mut typed = result("failed", &[]);
    typed["summary"] = json!(3);
    for value in [missing, unknown, status, state, typed, json!("success")] {
        assert!(
            matches!(check_result(&value, &issue()), Err(ResultError::Schema(_))),
            "{value}"
        );
    }
}

#[test]
fn every_error_is_an_agent_failure_with_a_summary() {
    let error = ResultError::MissingId { id: "AC-3".into() };
    assert!(error.to_string().contains("AC-3"), "{error}");
}

/// The schema that the invocation of AG-1 is given, read as 10.5 writes
/// the result: every field required, no other field, and the words of each
/// enumeration.
#[test]
fn the_schema_is_that_of_10_5() {
    let schema = result_schema();
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);
    let mut required: Vec<&str> = schema["required"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|name| name.as_str().expect("a name"))
        .collect();
    required.sort_unstable();
    assert_eq!(
        required,
        [
            "commit_subject",
            "criteria",
            "follow_ups",
            "notes",
            "questions",
            "status",
            "summary"
        ]
    );
    let properties = &schema["properties"];
    assert_eq!(
        properties["status"]["enum"],
        json!(["success", "needs_human", "failed"])
    );
    let item = &properties["criteria"]["items"];
    assert_eq!(item["additionalProperties"], false);
    assert_eq!(
        item["properties"]["state"]["enum"],
        json!(["met", "not_met"])
    );
    let follow_up = &properties["follow_ups"]["items"];
    assert_eq!(follow_up["additionalProperties"], false);
    assert_eq!(follow_up["required"], json!(["title", "body"]));
    assert!(
        !schema.to_string().contains("$ref"),
        "the schema is given inline: {schema}"
    );
}

/// The agent CLI reads `--json-schema` as JSON Schema draft-07 and refuses
/// a schema that names draft 2020-12, before a session starts (10.5).
#[test]
fn the_schema_is_of_the_draft_that_the_cli_reads() {
    let schema = result_schema();
    assert_eq!(schema["$schema"], "http://json-schema.org/draft-07/schema#");
    assert!(
        !schema.to_string().contains("2020-12"),
        "no keyword of a later draft: {schema}"
    );
}
