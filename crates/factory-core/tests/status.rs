//! The marker block of the status comment (SPEC 5.4, GH-5, GH-6).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use factory_core::status::{CANCELLED, DONE, Marker, Rounds, dollars};
use serde_json::{Value, json};

fn marker() -> Marker {
    Marker {
        run_id: "0193a1b2-0000-7000-8000-000000000001".to_owned(),
        attempt: 1,
        stage: "implement".to_owned(),
        branch: Some("factory/issue-42".to_owned()),
        pr: None,
        base_sha: Some("a".repeat(40)),
        head_sha: None,
        policy_sha: Some("a".repeat(40)),
        snapshot_sha256: Some("b".repeat(64)),
        title_body_sha256: Some("c".repeat(64)),
        tier: Some(1),
        risk: Some("medium".to_owned()),
        plan_sha256: None,
        plan_approved_by: None,
        locked_paths_sha256: None,
        escalation: None,
        spend_usd: 3.41,
        budget_grants: 0,
        rounds: Rounds {
            verify: 1,
            ..Rounds::default()
        },
        size_strikes: 0,
        last_failure: None,
        children: Vec::new(),
        factory_version: "0.3.1".to_owned(),
        unknown: serde_json::Map::new(),
    }
}

/// The object of a block, as JSON.
fn object(block: &str) -> Value {
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(lines.len(), 3, "{block}");
    serde_json::from_str(lines[1]).unwrap()
}

#[test]
fn the_block_opens_and_closes_the_html_comment_on_lines_of_their_own() {
    let block = marker().block();
    assert!(block.starts_with("<!-- factory:state v1\n{"), "{block}");
    assert!(block.ends_with("}\n-->\n"), "{block}");
}

#[test]
fn the_object_holds_every_field_of_v1_in_the_form_of_5_4() {
    let value = object(&marker().block());
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    let mut expected = vec![
        "run_id",
        "attempt",
        "stage",
        "branch",
        "pr",
        "base_sha",
        "head_sha",
        "policy_sha",
        "snapshot_sha256",
        "title_body_sha256",
        "tier",
        "risk",
        "plan_sha256",
        "plan_approved_by",
        "locked_paths_sha256",
        "escalation",
        "spend_usd",
        "budget_grants",
        "rounds",
        "size_strikes",
        "last_failure",
        "children",
        "factory_version",
    ];
    expected.sort_unstable();
    assert_eq!(keys, expected);
    assert_eq!(value["pr"], Value::Null);
    assert_eq!(value["escalation"], Value::Null);
    assert_eq!(value["spend_usd"], json!(3.41));
    assert_eq!(
        value["rounds"],
        json!({"plan":0,"verify":1,"ci":0,"review":0,"human":0,"merge_conflict":0})
    );
    assert_eq!(value["children"], json!([]));
}

#[test]
fn a_block_reads_back_as_the_marker_that_wrote_it() {
    let marker = marker();
    assert_eq!(Marker::read(&marker.block()), Some(marker.clone()));
    let body = format!("{}\n**Stage:** `implement`\n", marker.block());
    assert_eq!(Marker::read(&body), Some(marker));
}

#[test]
fn a_reader_keeps_the_fields_it_does_not_know() {
    let mut value = object(&marker().block());
    value["later_field"] = json!({"nested": [1, 2]});
    value["rounds"]["later_round"] = json!(4);
    let body = format!("<!-- factory:state v1\n{value}\n-->\n");
    let read = Marker::read(&body).unwrap();
    assert_eq!(read.unknown["later_field"], json!({"nested": [1, 2]}));
    let written = object(&read.block());
    assert_eq!(written["later_field"], json!({"nested": [1, 2]}));
    assert_eq!(written["rounds"]["later_round"], json!(4));
    assert_eq!(written["stage"], json!("implement"));
}

#[test]
fn no_text_in_a_field_ends_the_html_comment_early() {
    let mut marker = marker();
    marker.branch = Some("x --> <!-- y --!> & z".to_owned());
    let block = marker.block();
    assert_eq!(block.matches("-->").count(), 1, "{block}");
    assert!(!block.contains("--!>"), "{block}");
    assert!(block.ends_with("-->\n"));
    assert_eq!(Marker::read(&block), Some(marker));
}

#[test]
fn only_a_body_that_starts_with_the_block_holds_a_marker() {
    let block = marker().block();
    assert_eq!(Marker::read(&format!("text\n{block}")), None);
    assert_eq!(Marker::read(&format!(" {block}")), None);
    assert_eq!(
        Marker::read(&block.replace("factory:state v1", "factory:state v2")),
        None
    );
    assert_eq!(Marker::read("<!-- factory:state v1\nnot json\n-->\n"), None);
    assert_eq!(
        Marker::read("<!-- factory:state v1\n{\"stage\":\"ci\"}"),
        None
    );
    assert!(Marker::read(&block.replace('\n', "\r\n")).is_some());
}

#[test]
fn a_marker_of_done_or_cancelled_is_terminal() {
    let mut marker = marker();
    assert!(!marker.is_terminal());
    for stage in [DONE, CANCELLED] {
        stage.clone_into(&mut marker.stage);
        assert!(marker.is_terminal());
    }
}

#[test]
fn spend_is_written_in_dollars_to_the_cent_below() {
    assert!((dollars(3_419_999) - 3.41).abs() < f64::EPSILON);
    assert!(dollars(0).abs() < f64::EPSILON);
    assert!((dollars(10_000) - 0.01).abs() < f64::EPSILON);
}
