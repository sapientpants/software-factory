//! The cases of the contract test (SPEC 19.4, CLI-8) read against the
//! streams that Claude Code 2.1.326 wrote for them in the development VM,
//! inside the sandbox, and against those streams changed so that each
//! assertion fails.

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside a `#[test]` function, which clippy does not see as test code (19.3)"
)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use factory_agent::claude::{self, STRUCTURED_OUTPUT};
use factory_agent::contract::{Assert, CASES, Case, Observed, TMPDIR};
use factory_agent::driver::Role;
use serde_json::{Value, json};

const SESSION: &str = include_str!("fixtures/claude-2.1.326/session.jsonl");
const SESSION_ID: &str = "4bdff552-b456-4c45-9c8f-e5dd4450928a";
const SUBAGENT: &str = include_str!("fixtures/claude-2.1.326/subagent.jsonl");
const SUBAGENT_ID: &str = "0ef5a34d-467f-456d-b23c-6be0d9c7e204";
/// The model that both sessions were started with.
const MODEL: &str = "claude-opus-5-5";

fn case(name: &str) -> &'static Case {
    CASES.iter().find(|case| case.name == name).unwrap()
}

fn lines(stream: &str) -> Vec<Value> {
    stream
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The output files that the stream names, as the temporary directory held
/// them.
fn outputs(lines: &[Value]) -> BTreeSet<PathBuf> {
    lines
        .iter()
        .filter_map(|line| line.get("output_file").and_then(Value::as_str))
        .map(PathBuf::from)
        .collect()
}

/// What a case's check finds in `lines`, with `denials` and the temporary
/// directory `tmp`.
fn check(
    case: &Case,
    id: &str,
    lines: &[Value],
    denials: usize,
    tmp: &BTreeSet<PathBuf>,
) -> Vec<String> {
    let tools = claude::tools(case.role);
    case.check(&Observed {
        session_id: id,
        model: MODEL,
        tools,
        lines,
        denials,
        tmp_files: tmp,
    })
}

/// What `assert` alone finds in `lines`.
fn one(
    assert: Assert,
    id: &str,
    lines: &[Value],
    denials: usize,
    tmp: &BTreeSet<PathBuf>,
) -> Result<(), String> {
    assert.check(&Observed {
        session_id: id,
        model: MODEL,
        tools: claude::tools(Role::Implementer),
        lines,
        denials,
        tmp_files: tmp,
    })
}

/// The lines of `stream`, each changed by `change`.
fn changed(stream: &str, mut change: impl FnMut(&mut Value)) -> Vec<Value> {
    let mut lines = lines(stream);
    lines.iter_mut().for_each(&mut change);
    lines
}

fn is(line: &Value, kind: &str, subtype: Option<&str>) -> bool {
    line["type"] == kind && subtype.is_none_or(|subtype| line["subtype"] == subtype)
}

#[test]
fn the_recorded_streams_pass_their_cases() {
    let session = lines(SESSION);
    assert_eq!(
        check(case("session"), SESSION_ID, &session, 0, &BTreeSet::new()),
        Vec::<String>::new()
    );
    let subagent = lines(SUBAGENT);
    assert_eq!(
        check(
            case("subagent"),
            SUBAGENT_ID,
            &subagent,
            0,
            &outputs(&subagent)
        ),
        Vec::<String>::new()
    );
    let empty = BTreeSet::new();
    let output = case("subagent").structured_output(&Observed {
        session_id: SUBAGENT_ID,
        model: MODEL,
        tools: claude::IMPLEMENTER_TOOLS,
        lines: &subagent,
        denials: 0,
        tmp_files: &empty,
    });
    assert_eq!(
        output.unwrap()["subagent_tools"],
        json!(["Agent", "Bash", "Edit", "Glob", "Grep", "Read", "Write"])
    );
}

#[test]
fn a_case_gives_each_assertion_that_failed() {
    let no_result: Vec<Value> = lines(SESSION)
        .into_iter()
        .filter(|line| !is(line, "result", None))
        .collect();
    let failures = check(case("session"), SESSION_ID, &no_result, 1, &BTreeSet::new());
    // Completes, the three answers, the result's fields and the denial.
    assert_eq!(failures.len(), 6, "{failures:?}");
    assert!(failures.iter().any(|failure| failure.contains("denied 1")));
}

#[test]
fn the_cases_have_the_implementers_tools_a_schema_and_the_caps_of_cli_6() {
    assert_eq!(
        CASES.iter().map(|case| case.name).collect::<Vec<_>>(),
        ["session", "subagent"]
    );
    for case in CASES {
        // Through M1 the cases name the implementer alone (CLI-8).
        assert_eq!(case.role, Role::Implementer, "{}", case.name);
        let schema: Value = serde_json::from_str(case.schema).unwrap();
        for assert in case.asserts {
            if let Assert::Answer(pointer, _) = assert {
                let field = pointer.trim_start_matches('/');
                assert!(
                    schema["required"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(field)),
                    "{}: {field}",
                    case.name
                );
            }
        }
        assert_eq!((case.limits.turns, case.limits.usd), (10, 1.0));
        assert!(case.asserts.contains(&Assert::Completes));
        assert!(case.asserts.contains(&Assert::ModelHostAlone));
        assert!(case.asserts.contains(&Assert::InitTools));
        assert!(!case.plant.is_empty());
    }
}

#[test]
fn a_session_without_one_successful_result_fails() {
    let none: Vec<Value> = lines(SESSION)
        .into_iter()
        .filter(|line| !is(line, "result", None))
        .collect();
    let error = one(Assert::Completes, SESSION_ID, &none, 0, &BTreeSet::new()).unwrap_err();
    assert!(error.contains("0 `result` lines"), "{error}");

    let refused = changed(SESSION, |line| {
        if is(line, "result", None) {
            line["is_error"] = json!(true);
        }
    });
    let error = one(Assert::Completes, SESSION_ID, &refused, 0, &BTreeSet::new()).unwrap_err();
    assert!(error.contains("`is_error` Some(true)"), "{error}");

    let wrong = changed(SESSION, |line| {
        if is(line, "result", None) {
            line["structured_output"]["word"] = json!("wombat");
        }
    });
    let error = one(
        Assert::Answer("/word", "quokka"),
        SESSION_ID,
        &wrong,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("wombat"), "{error}");
}

#[test]
fn a_shape_that_the_driver_reads_and_is_missing_fails() {
    let ok = one(
        Assert::MessageShapes,
        SESSION_ID,
        &lines(SESSION),
        0,
        &BTreeSet::new(),
    );
    assert_eq!(ok, Ok(()));

    let no_capabilities = changed(SESSION, |line| {
        if let Some(init) = line
            .as_object_mut()
            .filter(|line| line.get("subtype") == Some(&json!("init")))
        {
            init.remove("capabilities");
        }
    });
    let error = one(
        Assert::MessageShapes,
        SESSION_ID,
        &no_capabilities,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("`capabilities`"), "{error}");

    let error = one(
        Assert::MessageShapes,
        SUBAGENT_ID,
        &lines(SESSION),
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("another session"), "{error}");

    let other_mode = changed(SESSION, |line| {
        if is(line, "system", Some("init")) {
            line["permissionMode"] = json!("bypassPermissions");
            line["mcp_servers"] = json!([{ "name": "planted" }]);
        }
    });
    let error = one(
        Assert::MessageShapes,
        SESSION_ID,
        &other_mode,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(
        error.contains("`permissionMode`") && error.contains("`mcp_servers`"),
        "{error}"
    );

    let no_usage = changed(SESSION, |line| {
        if line.pointer("/event/type") == Some(&json!("message_delta")) {
            line["event"].as_object_mut().unwrap().remove("usage");
        }
    });
    let error = one(
        Assert::MessageShapes,
        SESSION_ID,
        &no_usage,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("message_delta"), "{error}");

    let no_delta: Vec<Value> = lines(SESSION)
        .into_iter()
        .filter(|line| line.pointer("/event/type") != Some(&json!("message_delta")))
        .collect();
    let error = one(
        Assert::MessageShapes,
        SESSION_ID,
        &no_delta,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("message_delta"), "{error}");
}

#[test]
fn a_tool_beyond_the_roles_in_init_or_in_a_subagents_hands_fails() {
    let more = changed(SESSION, |line| {
        if is(line, "system", Some("init")) {
            line["tools"]
                .as_array_mut()
                .unwrap()
                .push(json!("WebFetch"));
        }
    });
    let error = one(Assert::InitTools, SESSION_ID, &more, 0, &BTreeSet::new()).unwrap_err();
    assert!(error.contains("[\"WebFetch\"] beyond"), "{error}");

    let fewer = changed(SESSION, |line| {
        if is(line, "system", Some("init")) {
            line["tools"]
                .as_array_mut()
                .unwrap()
                .retain(|tool| tool != STRUCTURED_OUTPUT);
        }
    });
    let error = one(Assert::InitTools, SESSION_ID, &fewer, 0, &BTreeSet::new()).unwrap_err();
    assert!(error.contains("[\"StructuredOutput\"] short"), "{error}");

    let fetched = changed(SUBAGENT, |line| {
        if is(line, "assistant", None) && !line["parent_tool_use_id"].is_null() {
            for block in line["message"]["content"].as_array_mut().unwrap() {
                if block["type"] == "tool_use" && block["name"] == "Bash" {
                    block["name"] = json!("WebFetch");
                }
            }
        }
    });
    let error = one(
        Assert::SubagentTools,
        SUBAGENT_ID,
        &fetched,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("[\"WebFetch\"]"), "{error}");

    // A subagent's Agent call under either of its names is the session's.
    let nested = changed(SUBAGENT, |line| {
        if is(line, "assistant", None) && !line["parent_tool_use_id"].is_null() {
            for block in line["message"]["content"].as_array_mut().unwrap() {
                if block["type"] == "tool_use" && block["name"] == "Bash" {
                    block["name"] = json!("Task");
                }
            }
        }
    });
    assert_eq!(
        one(
            Assert::SubagentTools,
            SUBAGENT_ID,
            &nested,
            0,
            &BTreeSet::new()
        ),
        Ok(())
    );

    let error = one(
        Assert::SubagentTools,
        SESSION_ID,
        &lines(SESSION),
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("no subagent used a tool"), "{error}");
}

#[test]
fn a_denied_request_fails() {
    let error = one(
        Assert::ModelHostAlone,
        SESSION_ID,
        &lines(SESSION),
        2,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert_eq!(error, "the proxy denied 2 requests");
}

#[test]
fn a_subagent_in_the_background_or_a_second_result_fails() {
    let ok = one(
        Assert::ForegroundSubagent,
        SUBAGENT_ID,
        &lines(SUBAGENT),
        0,
        &BTreeSet::new(),
    );
    assert_eq!(ok, Ok(()));

    let background = changed(SUBAGENT, |line| {
        if is(line, "system", Some("task_started")) {
            line["is_backgrounded"] = json!(true);
        }
    });
    let error = one(
        Assert::ForegroundSubagent,
        SUBAGENT_ID,
        &background,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("1 of 1 subagents"), "{error}");

    let mut twice = lines(SUBAGENT);
    let result = twice
        .iter()
        .find(|line| is(line, "result", None))
        .unwrap()
        .clone();
    twice.push(result);
    let error = one(
        Assert::ForegroundSubagent,
        SUBAGENT_ID,
        &twice,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("2 `result` lines"), "{error}");

    let error = one(
        Assert::ForegroundSubagent,
        SESSION_ID,
        &lines(SESSION),
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("no `system/task_started`"), "{error}");
}

#[test]
fn a_subagents_calls_without_their_parent_or_out_of_model_usage_fail() {
    let ok = one(
        Assert::SubagentCalls,
        SUBAGENT_ID,
        &lines(SUBAGENT),
        0,
        &BTreeSet::new(),
    );
    assert_eq!(ok, Ok(()));
    let orphans = changed(SUBAGENT, |line| {
        if is(line, "assistant", None) && !line["parent_tool_use_id"].is_null() {
            line["parent_tool_use_id"] = json!("toolu_none");
        }
    });
    let error = one(
        Assert::SubagentCalls,
        SUBAGENT_ID,
        &orphans,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("toolu_none"), "{error}");

    let ok = one(
        Assert::ModelUsageIncludesSubagent,
        SUBAGENT_ID,
        &lines(SUBAGENT),
        0,
        &BTreeSet::new(),
    );
    assert_eq!(ok, Ok(()));
    let short = changed(SUBAGENT, |line| {
        if is(line, "result", None) {
            for model in line["modelUsage"].as_object_mut().unwrap().values_mut() {
                model["cacheReadInputTokens"] = json!(0);
                model["cacheCreationInputTokens"] = json!(0);
            }
        }
    });
    let error = one(
        Assert::ModelUsageIncludesSubagent,
        SUBAGENT_ID,
        &short,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("fewer than"), "{error}");
}

#[test]
fn a_socket_or_a_task_output_outside_tmpdir_fails() {
    let ok = one(
        Assert::SocketUnderTmpdir,
        SESSION_ID,
        &lines(SESSION),
        0,
        &BTreeSet::new(),
    );
    assert_eq!(ok, Ok(()));
    let elsewhere = changed(SESSION, |line| {
        if is(line, "system", Some("init")) {
            line["messaging_socket_path"] = json!("/run/cc-socks/2.sock");
        }
    });
    let error = one(
        Assert::SocketUnderTmpdir,
        SESSION_ID,
        &elsewhere,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("/run/cc-socks/2.sock"), "{error}");
    let at_tmpdir = changed(SESSION, |line| {
        if is(line, "system", Some("init")) {
            line["messaging_socket_path"] = json!(TMPDIR);
        }
    });
    assert!(
        one(
            Assert::SocketUnderTmpdir,
            SESSION_ID,
            &at_tmpdir,
            0,
            &BTreeSet::new()
        )
        .is_err()
    );

    let subagent = lines(SUBAGENT);
    let ok = one(
        Assert::TaskOutputUnderTmpdir,
        SUBAGENT_ID,
        &subagent,
        0,
        &outputs(&subagent),
    );
    assert_eq!(ok, Ok(()));
    let error = one(
        Assert::TaskOutputUnderTmpdir,
        SUBAGENT_ID,
        &subagent,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("not in the temporary directory"), "{error}");
    let moved = changed(SUBAGENT, |line| {
        if let Some(file) = line.get("output_file").and_then(Value::as_str) {
            line["output_file"] = json!(file.replacen("/tmp/", "/private/tmp/", 1));
        }
    });
    let error = one(
        Assert::TaskOutputUnderTmpdir,
        SUBAGENT_ID,
        &moved,
        0,
        &outputs(&moved),
    )
    .unwrap_err();
    assert!(error.contains("/private/tmp/claude-502/"), "{error}");
    let error = one(
        Assert::TaskOutputUnderTmpdir,
        SESSION_ID,
        &lines(SESSION),
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(error.contains("no line names"), "{error}");
}
