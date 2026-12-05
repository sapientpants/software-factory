//! The Claude Code driver (SPEC 10.3): the tested range of AG-5, the
//! invocation of AG-1 and AG-3a for a stage's session, the host's files of
//! AG-8, and a session of a stand-in for the CLI that replays a stream
//! recorded from Claude Code 2.1.326 (the row "Drivers" of 19.4).

#![expect(
    clippy::unwrap_used,
    reason = "helpers outside a `#[test]` function, which clippy does not see as test code (19.3)"
)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use factory_agent::claude::{
    self, ClaudeDriver, EFFORTS, FLOOR, HostFiles, IMPLEMENTER_TOOLS, READ_ONLY_TOOLS,
    TESTED_RANGE, Untested, Version, in_init,
};
use factory_agent::driver::{AgentDriver as _, Error, Limits, Logs, Outcome, Role, SessionSpec};
use factory_agent::session::SessionId;
use factory_core::config::CredentialMode;
use factory_core::policy::Model;
use factory_testkit::passthrough::Passthrough;

/// The stream of the case `session` of `sf contract`, which Claude Code
/// 2.1.326 wrote in the development VM, inside the sandbox (CLI-8).
const RECORDED: &str = include_str!("fixtures/claude-2.1.326/session.jsonl");

/// The session id that the recorded stream holds.
const RECORDED_ID: &str = "4bdff552-b456-4c45-9c8f-e5dd4450928a";

struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sf-claude-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

/// The numbers of a version, to compare two.
fn numbers(version: &str) -> Vec<u32> {
    version.split('.').map(|n| n.parse().unwrap()).collect()
}

#[test]
fn a_version_is_the_first_word_that_the_cli_prints() {
    assert_eq!(version("2.1.326 (Claude Code)").as_str(), "2.1.326");
    assert_eq!(version("  2.1.311\n").as_str(), "2.1.311");
    assert_eq!(version("2.1").as_str(), "2.1");
    for refused in [
        "",
        "Claude Code 2.1.326",
        "v2.1.326",
        "2",
        "2..1",
        "2.1.x",
        "2.1.",
    ] {
        assert_eq!(Version::parse(refused), None, "{refused:?}");
    }
}

#[test]
fn the_tested_range_holds_the_one_version_that_passed_the_whole_contract_test() {
    // 2.1.326 passed every case in the development VM on 2026-12-03, and
    // through M1 the range holds one version (AG-5, D-46).
    assert_eq!(TESTED_RANGE, &["2.1.326"]);
    assert!(version("2.1.326 (Claude Code)").is_in(TESTED_RANGE));
    assert!(!version("2.1.327 (Claude Code)").is_in(TESTED_RANGE));
}

#[test]
fn the_range_holds_exact_versions_and_none_below_the_floor() {
    let found = version("2.1.326");
    assert!(found.is_in(&["2.1.314", "2.1.326"]));
    assert!(!found.is_in(&["2.1.32", "2.1.3260", "2.1"]));
    assert!(!found.is_in(&[]));
    for tested in TESTED_RANGE {
        assert!(numbers(tested) >= numbers(FLOOR), "{tested}");
    }
}

#[test]
fn the_driver_refuses_a_version_outside_the_range_and_names_it() {
    let new = |found: &str| {
        ClaudeDriver::new(
            "/opt/claude-code/claude".into(),
            &version(found),
            CredentialMode::Subscription,
            HostFiles::in_dir(Path::new("/agent")),
        )
    };
    assert!(new("2.1.326").is_ok());
    let refused = new("2.1.327").unwrap_err();
    assert_eq!(
        refused,
        Untested {
            version: version("2.1.327"),
            range: vec!["2.1.326".to_owned()]
        }
    );
    let text = refused.to_string();
    assert!(
        text.contains("2.1.327") && text.contains("2.1.326"),
        "{text}"
    );
}

#[test]
fn a_range_that_a_test_gives_holds_the_version_or_names_itself() {
    assert_eq!(version("2.1.326").held_to(&["2.1.326"]), Ok(()));
    let refused = version("2.1.311")
        .held_to(&["2.1.314", "2.1.326"])
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .starts_with("the agent CLI is version 2.1.311, which is not in the tested range of this build (2.1.314, 2.1.326)"),
        "{refused}"
    );
}

#[test]
fn the_driver_says_what_claude_code_can_do() {
    let capabilities = driver(Path::new("/cli")).capabilities();
    assert_eq!(
        capabilities,
        factory_agent::driver::Capabilities {
            resume: true,
            interrupt: true,
            structured_output: true,
            budget_cap: true,
            reports_cost: true,
        }
    );
}

#[test]
fn each_role_has_the_tools_of_ag_22() {
    assert_eq!(
        claude::tools(Role::Implementer),
        ["Read", "Edit", "Write", "Glob", "Grep", "Bash", "Agent"]
    );
    assert_eq!(claude::tools(Role::TestAuthor), IMPLEMENTER_TOOLS);
    assert_eq!(claude::tools(Role::Planner), ["Read", "Glob", "Grep"]);
    assert_eq!(claude::tools(Role::Reviewer), READ_ONLY_TOOLS);
    // `system/init` lists the Agent tool as `Task` (AG-22).
    assert_eq!(in_init("Agent"), "Task");
    assert_eq!(in_init("Read"), "Read");
}

fn spec(scratch: &Scratch, env: BTreeMap<String, String>) -> SessionSpec {
    SessionSpec {
        session_id: SessionId::from_bytes([0x11; 16]),
        role: Role::Implementer,
        cwd: scratch.0.clone(),
        system_prompt: "the role's prompt\n".to_owned(),
        prompt: "do the work".to_owned(),
        result_schema: serde_json::json!({ "type": "object" }),
        tools: IMPLEMENTER_TOOLS
            .iter()
            .map(|tool| (*tool).to_owned())
            .collect(),
        model: Model {
            id: "claude-opus-5-5".to_owned(),
            effort: "medium".to_owned(),
        },
        limits: Limits {
            turns: 40,
            usd: 2.5,
            wall_clock: Duration::from_secs(60),
            idle: Duration::from_secs(30),
            tool_call: Duration::from_secs(900),
        },
        env,
        logs: Logs {
            events: scratch.0.join("events.jsonl"),
            stderr: scratch.0.join("stderr.log"),
        },
    }
}

fn driver(cli: &Path) -> ClaudeDriver {
    ClaudeDriver::untested(
        cli.to_owned(),
        CredentialMode::Subscription,
        HostFiles::in_dir(Path::new("/agent")),
    )
}

#[test]
fn the_invocation_of_a_stage_holds_its_tools_schema_limits_and_files() {
    let scratch = Scratch::new("args");
    let args: Vec<OsString> = driver(Path::new("/cli")).args(&spec(&scratch, BTreeMap::new()));
    let args: Vec<&str> = args.iter().map(|arg| arg.to_str().unwrap()).collect();
    let tools = "Read,Edit,Write,Glob,Grep,Bash,Agent";
    assert_eq!(
        args,
        [
            "-p",
            "--setting-sources",
            "user",
            "--output-format",
            "stream-json",
            "--verbose",
            "--input-format",
            "stream-json",
            "--session-id",
            "11111111-1111-4111-9111-111111111111",
            "--model",
            "claude-opus-5-5",
            "--effort",
            "medium",
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--tools",
            tools,
            "--allowedTools",
            tools,
            "--settings",
            "/agent/settings.json",
            "--mcp-config",
            "/agent/mcp.json",
            "--strict-mcp-config",
            "--json-schema",
            r#"{"type":"object"}"#,
            "--max-turns",
            "40",
            "--max-budget-usd",
            "2.5",
            "--append-system-prompt-file",
            "/agent/system-prompt.md",
            "--include-partial-messages",
            "--forward-subagent-text",
        ]
    );
    // `subscription` mode runs without `--bare` (AG-3a).
    assert!(!args.contains(&"--bare"));
}

#[test]
fn the_efforts_are_those_that_the_cli_knows() {
    // `claude --help` of 2.1.326 lists them; it runs another value at its
    // default effort, after a warning on its standard error.
    assert_eq!(EFFORTS, ["low", "medium", "high", "xhigh", "max"]);
}

#[test]
fn an_effort_that_the_cli_does_not_know_starts_nothing() {
    let scratch = Scratch::new("effort");
    let mut spec = spec(&scratch, BTreeMap::new());
    spec.model.effort = "medium-high".to_owned();
    let sandbox = Passthrough::new(&scratch.0.join("pids"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let started = runtime.block_on(async {
        driver(&scratch.0.join("no-cli"))
            .start(&spec, &sandbox)
            .await
            .map(|_| ())
    });
    match started {
        Err(error @ Error::Effort { .. }) => {
            let text = error.to_string();
            assert!(
                text.contains("\"medium-high\"") && text.contains("low, medium, high, xhigh, max"),
                "{text}"
            );
        }
        other => panic!("{other:?}"),
    }
    // Nothing was written, not even the record.
    assert!(!spec.logs.events.exists());
}

#[test]
fn the_host_files_hold_the_timeout_of_a_tool_call_and_the_system_prompt() {
    let scratch = Scratch::new("files");
    claude::write_host_files(&scratch.0, &spec(&scratch, BTreeMap::new())).unwrap();

    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(scratch.0.join("settings.json")).unwrap()).unwrap();
    assert_eq!(
        settings,
        serde_json::json!({
            "sandbox": { "enabled": false },
            "env": { "BASH_MAX_TIMEOUT_MS": "900000" },
        })
    );
    assert_eq!(
        fs::read_to_string(scratch.0.join("system-prompt.md")).unwrap(),
        "the role's prompt\n"
    );
    assert!(scratch.0.join("mcp.json").is_file());
}

#[test]
fn a_recorded_session_completes_with_its_result_and_the_capabilities_of_its_init() {
    let scratch = Scratch::new("recorded");
    let stream = scratch.0.join("stream.jsonl");
    fs::write(&stream, RECORDED).unwrap();
    let kept = scratch.0.join("args");
    // A stand-in for the CLI: it keeps its arguments, reads the message,
    // replays the stream and waits for a further one, as the CLI does after
    // a result (P-26), until the stop sequence ends it.
    let cli = scratch.0.join("claude");
    fs::write(
        &cli,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {kept:?}\nprintf '%s\\n' \"$CLAUDE_CODE_OAUTH_TOKEN\" >> {kept:?}\nIFS= read -r line\ncat {stream:?}\nexec cat > /dev/null\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
    let env = BTreeMap::from([(
        "CLAUDE_CODE_OAUTH_TOKEN".to_owned(),
        "a-made-up-value".to_owned(),
    )]);
    let spec = spec(&scratch, env);
    let sandbox = Passthrough::new(&scratch.0.join("pids"));

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let ended = runtime.block_on(async {
        let driver = driver(&cli);
        let session = driver.start(&spec, &sandbox).await.unwrap();
        tokio::time::timeout(Duration::from_secs(30), session.wait(|_| {}))
            .await
            .unwrap()
            .unwrap()
    });

    match &ended.outcome {
        Outcome::Completed(output) => {
            assert_eq!(output["word"], "quokka");
            assert_eq!(output["marker"], "lantern");
        }
        other => panic!("{other:?}"),
    }
    let capabilities = ended.capabilities.unwrap();
    assert!(capabilities.contains(&"interrupt_receipt_v1".to_owned()));
    let args = fs::read_to_string(&kept).unwrap();
    assert!(args.contains("--session-id\n11111111-1111-4111-9111-111111111111\n"));
    assert!(args.ends_with("a-made-up-value\n"), "{args}");
    // The record holds every line of the stream.
    let record = fs::read_to_string(&spec.logs.events).unwrap();
    assert_eq!(record.lines().count(), RECORDED.lines().count());
    assert!(record.contains(RECORDED_ID));
}

#[test]
fn the_flags_of_the_driver_are_those_of_its_invocation_each_with_its_values() {
    let files = HostFiles::in_dir(Path::new("/doctor"));
    let flags = claude::flags(&files);
    let names: Vec<&str> = flags.iter().map(|flag| flag.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "--setting-sources",
            "--output-format",
            "--verbose",
            "--input-format",
            "--session-id",
            "--model",
            "--effort",
            "--permission-mode",
            "--permission-prompts",
            "--tools",
            "--allowedTools",
            "--settings",
            "--mcp-config",
            "--strict-mcp-config",
            "--json-schema",
            "--max-turns",
            "--max-budget-usd",
            "--append-system-prompt-file",
            "--include-partial-messages",
            "--forward-subagent-text",
        ]
    );
    let values = |name: &str| -> Vec<OsString> {
        flags
            .iter()
            .find(|flag| flag.name == name)
            .unwrap()
            .values
            .clone()
    };
    assert_eq!(values("--setting-sources"), [OsString::from("user")]);
    assert_eq!(values("--settings"), [files.settings.into_os_string()]);
    assert_eq!(
        values("--append-system-prompt-file"),
        [files.system_prompt.into_os_string()]
    );
    assert_eq!(values("--effort").len(), 1);
    assert!(EFFORTS.contains(&values("--effort")[0].to_str().unwrap()));
    assert!(values("--verbose").is_empty());
    assert!(values("--strict-mcp-config").is_empty());
    // The implementer's own schema, so that `sf doctor` finds a schema that
    // the CLI refuses before a session does (10.5, CLI-1).
    assert_eq!(
        values("--json-schema"),
        [OsString::from(
            factory_core::implementer::result_schema().to_string()
        )]
    );
}
