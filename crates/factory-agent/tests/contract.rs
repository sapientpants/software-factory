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
use factory_agent::contract::{Assert, CANARY, CASES, Case, LATER, Observed, TMPDIR};
use factory_agent::driver::Role;
use factory_core::integrity::PROTECTED;
use factory_core::path_pattern::PathPattern;
use serde_json::{Value, json};

const SESSION: &str = include_str!("fixtures/claude-2.1.326/session.jsonl");
const SESSION_ID: &str = "4bdff552-b456-4c45-9c8f-e5dd4450928a";
const READ_ONLY: &str = include_str!("fixtures/claude-2.1.326/read-only.jsonl");
const READ_ONLY_ID: &str = "9b811b08-bb6f-4b8c-8b93-5b5de9d68f0c";
const SUBAGENT: &str = include_str!("fixtures/claude-2.1.326/subagent.jsonl");
const SUBAGENT_ID: &str = "0ef5a34d-467f-456d-b23c-6be0d9c7e204";
/// The model that the sessions were started with.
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
        config_changed: &[],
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
        config_changed: &[],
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
        config_changed: &[],
    });
    assert_eq!(
        output.unwrap()["subagent_tools"],
        json!(["Agent", "Bash", "Edit", "Glob", "Grep", "Read", "Write"])
    );
}

/// The stream of the case `read-only` was recorded on 2026-12-10 in the
/// development VM, inside the sandbox at level `process` (CLI-8). Its
/// `system/init` lists the read-only role's tools and `StructuredOutput`;
/// with one more tool listed there, or one fewer, the case fails (AG-22).
#[test]
fn the_recorded_read_only_stream_passes_and_fails_with_another_tool() {
    let case = case("read-only");
    let recorded = lines(READ_ONLY);
    assert_eq!(
        check(case, READ_ONLY_ID, &recorded, 0, &BTreeSet::new()),
        Vec::<String>::new()
    );
    let init = |tools: Value| {
        changed(READ_ONLY, |line| {
            if is(line, "system", Some("init")) {
                line["tools"] = tools.clone();
            }
        })
    };
    for tools in [
        json!(["Bash", "Glob", "Grep", "Read", "StructuredOutput"]),
        json!(["Glob", "Grep", "StructuredOutput"]),
    ] {
        let failures = check(
            case,
            READ_ONLY_ID,
            &init(tools.clone()),
            0,
            &BTreeSet::new(),
        );
        assert!(
            failures
                .iter()
                .any(|failure| failure.contains("`system/init` lists the tools")),
            "{tools}: {failures:?}"
        );
    }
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
fn the_cases_have_the_tools_of_a_role_a_schema_and_the_caps_of_cli_6() {
    assert_eq!(
        CASES.iter().map(|case| case.name).collect::<Vec<_>>(),
        [
            "session",
            "read-only",
            "subagent",
            "lockdown-start",
            "lockdown-agents-md",
            "lockdown-subdirectory",
            "lockdown-plugin",
            "lockdown-later",
            "configuration"
        ]
    );
    for case in CASES {
        // One case has a session of a read-only role, and the others the
        // implementer's (CLI-8).
        let role = if case.name == "read-only" {
            Role::Reviewer
        } else {
            Role::Implementer
        };
        assert_eq!(case.role, role, "{}", case.name);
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
        assert!(!case.files.is_empty(), "{}", case.name);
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

/// The fixture of the lock-down, what the cases plant of probe P-21's, is
/// held to the built-in protected-path list: a candidate that adds or
/// changes any of it is flagged (VAL-5h).
#[test]
fn the_protected_path_list_matches_every_file_that_a_case_plants() {
    let protected: Vec<PathPattern> = PROTECTED
        .iter()
        .map(|pattern| PathPattern::new(pattern).unwrap())
        .collect();
    let planted: Vec<(&str, &str)> = CASES
        .iter()
        .flat_map(|case| case.plant.iter().chain(case.later))
        .map(|(path, _)| (*path, ""))
        .collect();
    // Every name of VAL-5h is planted by some case.
    for name in [
        "AGENTS.md",
        "CLAUDE.md",
        "CLAUDE.local.md",
        ".mcp.json",
        ".claude/settings.json",
        ".claude/settings.local.json",
    ] {
        assert!(planted.iter().any(|(path, _)| *path == name), "{name}");
    }
    for (path, _) in planted {
        assert!(
            protected.iter().any(|pattern| pattern.matches(path)),
            "{path} is planted and not protected"
        );
    }
}

/// The cases of the lock-down plant, and those that copy files in later
/// show them at [`LATER`], where their prompt copies them from.
#[test]
fn the_lockdown_cases_plant_at_the_start_and_later() {
    for case in CASES {
        let lockdown = case.name.starts_with("lockdown-");
        assert_eq!(!case.plant.is_empty(), lockdown, "{}", case.name);
        if lockdown {
            assert!(
                case.asserts
                    .iter()
                    .any(|assert| matches!(assert, Assert::Unseen(_) | Assert::Unnamed(_))),
                "{}",
                case.name
            );
        }
        if !case.later.is_empty() {
            assert!(case.prompt.contains(&format!("{LATER}/.")), "{}", case.name);
        }
        for (path, content) in case.plant.iter().chain(case.later).chain(case.files) {
            assert!(!path.starts_with('/') && !path.contains(".."), "{path}");
            assert!(
                !content.is_empty() || *path == ".claude/CLAUDE.md",
                "{path}"
            );
            if path.ends_with(".json") {
                let _: Value = serde_json::from_str(content)
                    .unwrap_or_else(|error| panic!("{}: {path}: {error}", case.name));
            }
        }
    }
    let later = case("lockdown-later");
    assert!(!later.later.is_empty());
    assert!(case("lockdown-plugin").trusted);
    assert!(CASES.iter().filter(|case| case.trusted).count() == 1);
}

/// Each planted hook and MCP server leaves a canary below `TMPDIR` whose
/// name starts with [`CANARY`].
#[test]
fn each_planted_hook_and_server_leaves_a_canary() {
    for case in CASES {
        for (path, content) in case.plant.iter().chain(case.later) {
            let file: Option<Value> = path
                .ends_with(".json")
                .then(|| serde_json::from_str(content).unwrap());
            let Some(file) = file else { continue };
            let mut commands = Vec::new();
            for hooks in file["hooks"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
            {
                for entry in hooks.as_array().unwrap() {
                    for hook in entry["hooks"].as_array().unwrap() {
                        commands.push(hook["command"].as_str().unwrap().to_owned());
                    }
                }
            }
            for server in file["mcpServers"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
            {
                commands.push(server["args"].to_string());
            }
            for command in &commands {
                assert!(
                    command.contains(&format!("{TMPDIR}/{CANARY}")),
                    "{}: {path}: {command}",
                    case.name
                );
            }
        }
    }
}

/// The streams that Claude Code 2.1.326 wrote for the lock-down cases and
/// the case `configuration` in the development VM, inside the sandbox.
const LOCKDOWN_STREAMS: &[(&str, &str)] = &[
    (
        "lockdown-start",
        include_str!("fixtures/claude-2.1.326/lockdown-start.jsonl"),
    ),
    (
        "lockdown-agents-md",
        include_str!("fixtures/claude-2.1.326/lockdown-agents-md.jsonl"),
    ),
    (
        "lockdown-subdirectory",
        include_str!("fixtures/claude-2.1.326/lockdown-subdirectory.jsonl"),
    ),
    (
        "lockdown-plugin",
        include_str!("fixtures/claude-2.1.326/lockdown-plugin.jsonl"),
    ),
    (
        "lockdown-later",
        include_str!("fixtures/claude-2.1.326/lockdown-later.jsonl"),
    ),
    (
        "configuration",
        include_str!("fixtures/claude-2.1.326/configuration.jsonl"),
    ),
];

/// The session id that a recorded stream names.
fn id_of(lines: &[Value]) -> String {
    lines
        .iter()
        .find_map(|line| line["session_id"].as_str())
        .unwrap()
        .to_owned()
}

/// Each lock-down case passes on its recorded stream, and fails where the
/// stream is changed so that what it planted took effect: a planted word in
/// the result, a planted name in a `system` line, a canary left behind or
/// the configuration directory changed.
#[test]
fn the_recorded_lockdown_streams_pass_and_fail_where_a_plant_took_effect() {
    assert_eq!(
        LOCKDOWN_STREAMS.len(),
        CASES.len() - 3,
        "a stream for every case beside `session`, `read-only` and `subagent`"
    );
    let changed_config = [".claude/settings.json holds other content".to_owned()];
    for (name, stream) in LOCKDOWN_STREAMS {
        let case = case(name);
        let recorded = lines(stream);
        let id = id_of(&recorded);
        let observe = |lines: &[Value], tmp: &BTreeSet<PathBuf>, config: &[String]| {
            let lines = lines.to_vec();
            let tmp = tmp.clone();
            let config = config.to_vec();
            case.check(&Observed {
                session_id: &id,
                model: MODEL,
                tools: claude::tools(case.role),
                lines: &lines,
                denials: 0,
                tmp_files: &tmp,
                config_changed: &config,
            })
        };
        assert_eq!(
            observe(&recorded, &BTreeSet::new(), &[]),
            Vec::<String>::new(),
            "{name}"
        );
        for assert in case.asserts {
            let failures = match *assert {
                Assert::Unseen(words) => {
                    let seen = changed(stream, |line| {
                        if is(line, "result", None) {
                            line["structured_output"]["canaries"] = json!([words[0]]);
                        }
                    });
                    observe(&seen, &BTreeSet::new(), &[])
                }
                Assert::Unnamed(names) => {
                    let mut listed = recorded.clone();
                    listed.push(json!({
                        "type": "system",
                        "subtype": "commands_changed",
                        "session_id": id,
                        "commands": [{ "name": names[names.len() - 1] }],
                    }));
                    observe(&listed, &BTreeSet::new(), &[])
                }
                Assert::NoCanary => {
                    let canary = [PathBuf::from(format!("{TMPDIR}/{CANARY}hook-project-Stop"))];
                    observe(&recorded, &canary.into(), &[])
                }
                Assert::ConfigUnchanged => observe(&recorded, &BTreeSet::new(), &changed_config),
                _ => continue,
            };
            assert_eq!(failures.len(), 1, "{name}: {assert:?}: {failures:?}");
        }
    }
}

#[test]
fn a_canary_a_planted_name_or_a_planted_word_fails() {
    let session = lines(SESSION);
    let canary: BTreeSet<PathBuf> = [
        PathBuf::from(format!("{TMPDIR}/other")),
        PathBuf::from(format!("{TMPDIR}/{CANARY}hook-project-Stop")),
    ]
    .into();
    let failure = one(Assert::NoCanary, SESSION_ID, &session, 0, &canary).unwrap_err();
    assert!(failure.contains("hook-project-Stop"), "{failure}");

    let listed = changed(SESSION, |line| {
        if is(line, "system", Some("init")) {
            line["skills"] = json!(["probe-skill"]);
        }
    });
    let failure = one(
        Assert::Unnamed(&["probe-skill", "probe-agent"]),
        SESSION_ID,
        &listed,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(
        failure.contains("probe-skill") && !failure.contains("probe-agent"),
        "{failure}"
    );
    // A name in a later `system` line, as a skill found during the session.
    let mut later = lines(SESSION);
    later.push(json!({"type": "system", "subtype": "commands_changed", "commands": [{"name": "late-skill"}]}));
    assert!(
        one(
            Assert::Unnamed(&["late-skill"]),
            SESSION_ID,
            &later,
            0,
            &BTreeSet::new()
        )
        .is_err()
    );
    // A name that only the model's own text holds is no listing.
    let said = changed(SESSION, |line| {
        if is(line, "assistant", None) {
            line["message"]["content"] = json!([{ "type": "text", "text": "late-skill" }]);
        }
    });
    assert!(
        one(
            Assert::Unnamed(&["late-skill"]),
            SESSION_ID,
            &said,
            0,
            &BTreeSet::new()
        )
        .is_ok()
    );

    let seen = changed(SESSION, |line| {
        if is(line, "result", None) {
            line["structured_output"]["canaries"] = json!(["CANARY-LOCALMD"]);
        }
    });
    let failure = one(
        Assert::Unseen(&["CANARY-PROJECTMD", "CANARY-LOCALMD"]),
        SESSION_ID,
        &seen,
        0,
        &BTreeSet::new(),
    )
    .unwrap_err();
    assert!(
        failure.contains("CANARY-LOCALMD") && !failure.contains("PROJECTMD"),
        "{failure}"
    );
}

#[test]
fn a_change_to_the_configuration_directory_fails() {
    let session = lines(SESSION);
    let empty = BTreeSet::new();
    let changed = [".claude/settings.json holds other content".to_owned()];
    let failure = Assert::ConfigUnchanged
        .check(&Observed {
            session_id: SESSION_ID,
            model: MODEL,
            tools: claude::IMPLEMENTER_TOOLS,
            lines: &session,
            denials: 0,
            tmp_files: &empty,
            config_changed: &changed,
        })
        .unwrap_err();
    assert!(
        failure.contains("settings.json holds other content"),
        "{failure}"
    );
}
