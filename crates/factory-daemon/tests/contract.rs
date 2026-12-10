//! `sf contract` (SPEC CLI-8) without a sandbox: a backend of the test's own
//! runs each session on the host, and a stand-in for the agent CLI replays
//! the stream that Claude Code 2.1.326 wrote for the case `session` in the
//! development VM. What the host prepares, reports and removes around the
//! cases is tested so on every host. The real CLI runs the cases when a
//! person starts the command (CLI-8); no test here starts it (19.4).

#![expect(
    clippy::unwrap_used,
    reason = "the impls of the test's backend, which clippy does not see as test code (19.3)"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use factory_agent::claude::TESTED_RANGE;
use factory_agent::contract::{Assert, CASES, Case, LATER};
use factory_core::config::OperatorConfig;
use factory_core::ecosystem::{HostTriple, Rust};
use factory_core::policy::Model;
use factory_daemon::contract::{self, DIRECTORY, Report};
use factory_daemon::sandbox_exec::{Error, HOME, Host, WORK};
use factory_sandbox::{
    Access, BoxFuture, ExecSpec, Level, Sandbox, SandboxCaps, SandboxInstance, SandboxPolicy,
    SandboxRecord,
};

const RECORDED: &str =
    include_str!("../../factory-agent/tests/fixtures/claude-2.1.326/session.jsonl");
const RECORDED_ID: &str = "4bdff552-b456-4c45-9c8f-e5dd4450928a";

/// A token of the length that SEC-13 asks, which is no real one.
const TOKEN: &str = "sf-test-token-0123456789abcdefghijklmnop";

struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        // `/tmp`: the path of the proxy's socket lies below it (SEC-10b).
        let path = Path::new("/tmp").join(format!("sf-contract-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        for dir in ["data", "kept"] {
            fs::create_dir_all(path.join(dir)).unwrap();
        }
        Self(path.canonicalize().unwrap())
    }

    fn kept(&self, name: &str) -> String {
        fs::read_to_string(self.0.join("kept").join(name)).unwrap_or_default()
    }

    /// The stand-in for the agent CLI. It prints a version, keeps its
    /// arguments, its environment and the planted file, replays `stream`
    /// with the session's id in the place of the recorded one, and waits for
    /// a further message, as the CLI does after a result (P-26), or exits
    /// where `wait` does not hold.
    fn cli(&self, stream: &str, wait: bool) -> PathBuf {
        self.cli_doing(stream, wait, "")
    }

    /// [`Scratch::cli`], which runs `extra` before it replays the stream.
    /// The test's backend names the host's paths of the home, of the files
    /// at [`LATER`] and of the temporary directory in `SF_TEST_HOME`,
    /// `SF_TEST_LATER` and `SF_TEST_TMP`.
    fn cli_doing(&self, stream: &str, wait: bool, extra: &str) -> PathBuf {
        let replay = self.0.join("stream.jsonl");
        fs::write(&replay, stream).unwrap();
        let kept = self.0.join("kept");
        let tail = if wait {
            "exec cat > /dev/null"
        } else {
            "exit 0"
        };
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.326 (Claude Code)'; exit 0; fi\n\
             kept={kept:?}\nprintf '%s\\n' \"$@\" > \"$kept/args\"\nenv > \"$kept/env\"\n\
             cat note.txt > \"$kept/note\"\n\
             while [ $# -gt 0 ]; do if [ \"$1\" = --session-id ]; then id=$2; fi; shift; done\n\
             IFS= read -r line; printf '%s\\n' \"$line\" > \"$kept/message\"\n{extra}\n\
             sed \"s/{RECORDED_ID}/$id/g\" {replay:?}\n{tail}\n"
        );
        let cli = self.0.join("claude");
        fs::write(&cli, script).unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        cli
    }

    fn config(&self, cli: &Path, token: bool) -> OperatorConfig {
        let file = self.0.join("token");
        if token {
            fs::write(&file, format!("{TOKEN}\n")).unwrap();
        }
        let text = format!(
            "schema_version = 1\ndata_dir = {:?}\ntools_dir = {:?}\n[credentials]\nsubscription_token_file = {file:?}\n[agent]\ncli = {cli:?}\n[sandbox]\nlevel = \"process\"\n",
            self.0.join("data"),
            self.0.join("tools"),
        );
        OperatorConfig::parse(text.as_bytes()).unwrap()
    }

    /// What is left below the data directory's `contract`.
    fn left(&self) -> Vec<String> {
        fs::read_dir(self.0.join("data").join(DIRECTORY))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A backend that runs the command on the host, in the host directory of the
/// mount at [`WORK`], with the spec's environment.
#[derive(Clone, Default)]
struct OnTheHost {
    policies: Arc<Mutex<Vec<SandboxPolicy>>>,
}

struct Instance(SandboxPolicy);

impl Sandbox for OnTheHost {
    fn capabilities(&self) -> SandboxCaps {
        Level::Process.requires()
    }

    fn create<'a>(
        &'a self,
        _run: factory_core::engine::RunId,
        policy: &'a SandboxPolicy,
    ) -> BoxFuture<'a, Result<Box<dyn SandboxInstance>, factory_sandbox::Error>> {
        Box::pin(async move {
            assert!(
                policy.proxy.exists(),
                "the proxy listens before the instance"
            );
            fs::create_dir(&policy.tmp).unwrap();
            self.policies.lock().unwrap().push(policy.clone());
            let instance: Box<dyn SandboxInstance> = Box::new(Instance(policy.clone()));
            Ok(instance)
        })
    }

    fn reap<'a>(
        &'a self,
        _record: &'a SandboxRecord,
    ) -> BoxFuture<'a, Result<(), factory_sandbox::Error>> {
        Box::pin(async { Ok(()) })
    }
}

impl SandboxInstance for Instance {
    fn record(&self) -> SandboxRecord {
        SandboxRecord {
            run: factory_core::engine::RunId(0),
            level: Level::Process,
            tmp: self.0.tmp.clone(),
        }
    }

    fn command(&self, spec: &ExecSpec) -> Result<factory_proc::Command, factory_sandbox::Error> {
        let work = self
            .0
            .mounts
            .iter()
            .find(|mount| mount.sandbox == Path::new(WORK))
            .unwrap();
        let mut command = factory_proc::Command::new(&spec.program);
        command.args(&spec.args).current_dir(&work.host);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        for (key, at) in [("SF_TEST_HOME", HOME), ("SF_TEST_LATER", LATER)] {
            if let Some(mount) = self.0.mounts.iter().find(|m| m.sandbox == Path::new(at)) {
                command.env(key, &mount.host);
            }
        }
        command.env("SF_TEST_TMP", &self.0.tmp);
        Ok(command)
    }

    fn kill_all(&self) -> BoxFuture<'_, Result<(), factory_sandbox::Error>> {
        Box::pin(async { Ok(()) })
    }

    fn destroy(self: Box<Self>) -> BoxFuture<'static, Result<(), factory_sandbox::Error>> {
        Box::pin(async move {
            let _ = fs::remove_dir_all(&self.0.tmp);
            Ok(())
        })
    }
}

/// A proxy that reaches no host.
async fn nowhere(name: String) -> std::io::Result<tokio::net::TcpStream> {
    Err(std::io::Error::other(format!(
        "{name} is reached by no test"
    )))
}

fn session_case() -> Case {
    *CASES.iter().find(|case| case.name == "session").unwrap()
}

/// Runs `cases` with `config`, at the effort `medium` and with the tested
/// range of this build, and the streams on stdout.
fn run(
    config: &OperatorConfig,
    cases: &[Case],
    backend: &OnTheHost,
) -> (Result<Report, Error>, String) {
    run_at(config, cases, backend, "medium", TESTED_RANGE)
}

/// [`run`] at `effort`, with the version held to `tested`.
fn run_at(
    config: &OperatorConfig,
    cases: &[Case],
    backend: &OnTheHost,
    effort: &str,
    tested: &[&str],
) -> (Result<Report, Error>, String) {
    let model = Model {
        id: "claude-opus-5-5".to_owned(),
        effort: effort.to_owned(),
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut stdout = Vec::new();
        let host = Host {
            sandbox: backend,
            connect: nowhere,
            ecosystem: &Rust,
            triple: HostTriple::X86_64UnknownLinuxGnu,
            tested,
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(30),
            contract::run(
                config,
                &model,
                cases,
                host,
                &mut stdout,
                std::future::pending(),
            ),
        )
        .await
        .unwrap();
        (outcome, String::from_utf8(stdout).unwrap())
    })
}

#[test]
fn a_case_runs_as_a_stages_session_reports_its_version_and_leaves_nothing() {
    let scratch = Scratch::new("passes");
    let cli = scratch.cli(RECORDED, true);
    let backend = OnTheHost::default();

    let (report, stdout) = run(&scratch.config(&cli, true), &[session_case()], &backend);
    let report = report.unwrap();

    assert!(report.passed(), "{}", report.text());
    assert_eq!(report.exit_code(), std::process::ExitCode::SUCCESS);
    assert_eq!(report.version, "2.1.326");
    assert!(report.tested);
    let ran = report.cases[0].ran.as_ref().unwrap();
    assert_eq!(ran.structured_output.as_ref().unwrap()["word"], "quokka");
    // The cost of the stream's `result` line.
    let reported = RECORDED
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|line| line["type"] == "result")
        .unwrap()["total_cost_usd"]
        .as_f64();
    assert!(reported.is_some());
    assert_eq!(ran.cost_usd, reported);
    assert!(
        ran.capabilities
            .as_ref()
            .unwrap()
            .contains(&"interrupt_receipt_v1".to_owned())
    );
    let text = report.text();
    assert!(text.contains("2.1.326, in the tested range"), "{text}");
    assert!(
        text.contains("case session: passed") && text.contains("1 of 1 cases passed"),
        "{text}"
    );
    let json: serde_json::Value = serde_json::from_str(&report.json()).unwrap();
    assert_eq!(json["passed"], true);
    assert_eq!(json["cases"][0]["name"], "session");

    // The stream, with the session's own id, is on stdout.
    assert_eq!(stdout.lines().count(), RECORDED.lines().count());
    assert!(stdout.contains(&ran.session_id) && !stdout.contains(RECORDED_ID));
    // The session was prepared as a stage's: the invocation of AG-1 with the
    // implementer's tools, a schema and a system prompt file, and the token.
    let args = scratch.kept("args");
    assert!(
        args.contains("--tools\nRead,Edit,Write,Glob,Grep,Bash,Agent\n"),
        "{args}"
    );
    assert!(
        args.contains("--append-system-prompt-file\n/agent/system-prompt.md\n"),
        "{args}"
    );
    assert!(args.contains("--json-schema\n"), "{args}");
    assert!(
        args.contains("--max-turns\n10\n--max-budget-usd\n1\n"),
        "{args}"
    );
    assert!(
        args.contains("--model\nclaude-opus-5-5\n--effort\nmedium\n"),
        "{args}"
    );
    assert!(
        scratch
            .kept("env")
            .contains(&format!("CLAUDE_CODE_OAUTH_TOKEN={TOKEN}"))
    );
    assert!(
        scratch
            .kept("env")
            .contains("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1")
    );
    assert_eq!(scratch.kept("note"), "quokka\n");
    assert!(scratch.kept("message").contains("note.txt"));
    // Each case has an instance of its own below `contract/`, which is gone.
    let policies = backend.policies.lock().unwrap();
    assert_eq!(policies.len(), 1);
    assert!(
        policies[0]
            .tmp
            .starts_with(scratch.0.join("data").join(DIRECTORY))
    );
    assert_eq!(scratch.left(), Vec::<String>::new());
}

/// The read-only case's session has the tools of its role, and works in a
/// directory that the sandbox shows read-only (10.2, AG-22). The recorded
/// stream is the implementer's, so `system/init` lists other tools.
#[test]
fn a_read_only_role_has_its_tools_and_a_read_only_working_directory() {
    let scratch = Scratch::new("read-only");
    let cli = scratch.cli(RECORDED, true);
    let backend = OnTheHost::default();
    let case = *CASES.iter().find(|case| case.name == "read-only").unwrap();

    let (report, _) = run(&scratch.config(&cli, true), &[case], &backend);
    let report = report.unwrap();

    let args = scratch.kept("args");
    assert!(args.contains("--tools\nRead,Glob,Grep\n"), "{args}");
    assert!(args.contains("--allowedTools\nRead,Glob,Grep\n"), "{args}");
    let failures = &report.cases[0].ran.as_ref().unwrap().failures;
    assert!(
        failures
            .iter()
            .any(|failure| failure.contains("beyond those of the role")),
        "{failures:?}"
    );
    let policies = backend.policies.lock().unwrap();
    let work: Vec<Access> = policies[0]
        .mounts
        .iter()
        .filter(|mount| mount.sandbox == Path::new(WORK))
        .map(|mount| mount.access)
        .collect();
    assert_eq!(work, [Access::ReadOnly]);
}

#[test]
fn a_case_whose_stream_shows_something_else_fails_with_what_it_showed() {
    let scratch = Scratch::new("fails");
    let stream: String = RECORDED
        .lines()
        .filter(|line| !line.contains(r#""type":"result""#))
        .map(|line| format!("{line}\n"))
        .collect();
    let cli = scratch.cli(&stream, false);
    let backend = OnTheHost::default();
    // Two cases: each runs, in an instance of its own.
    let cases = [session_case(), session_case()];

    let (report, _) = run(&scratch.config(&cli, true), &cases, &backend);
    let report = report.unwrap();

    assert!(!report.passed());
    assert_eq!(report.exit_code(), std::process::ExitCode::FAILURE);
    assert_eq!(report.cases.len(), 2);
    let ran = report.cases[0].ran.as_ref().unwrap();
    assert!(
        ran.failures
            .iter()
            .any(|failure| failure.contains("0 `result` lines")),
        "{:?}",
        ran.failures
    );
    assert!(report.text().contains("case session: failed"));
    assert!(report.text().contains("0 of 2 cases passed"));
    assert_eq!(backend.policies.lock().unwrap().len(), 2);
    assert_eq!(scratch.left(), Vec::<String>::new());
}

#[test]
fn the_temporary_directory_is_listed_as_the_worker_sees_it_without_its_directories() {
    let scratch = Scratch::new("listing");
    let tmp = scratch.0.join("tmp");
    let tasks = tmp.join("claude-502/-work/s/tasks");
    fs::create_dir_all(&tasks).unwrap();
    fs::create_dir_all(tmp.join("empty")).unwrap();
    fs::write(tmp.join("top"), "").unwrap();
    std::os::unix::fs::symlink("/nowhere", tasks.join("a.output")).unwrap();
    // The CLI's socket for injected messages is no file (SEC-6c).
    let _socket = std::os::unix::net::UnixListener::bind(tmp.join("2.sock")).unwrap();

    let listed = contract::files_below(&tmp);

    assert_eq!(
        listed,
        [
            PathBuf::from("/tmp/claude-502/-work/s/tasks/a.output"),
            PathBuf::from("/tmp/top"),
        ]
        .into_iter()
        .collect()
    );
    assert!(contract::files_below(&scratch.0.join("absent")).is_empty());
}

#[test]
fn a_cli_that_prints_no_version_runs_no_case() {
    let scratch = Scratch::new("version");
    let cli = scratch.cli(RECORDED, true);
    let script = fs::read_to_string(&cli)
        .unwrap()
        .replace("echo '2.1.326 (Claude Code)'", "echo 'Claude Code'");
    fs::write(&cli, script).unwrap();
    let backend = OnTheHost::default();

    let (report, _) = run(&scratch.config(&cli, true), &[session_case()], &backend);

    match report {
        Err(Error::Agent(why)) => assert!(why.contains("\"Claude Code\""), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(backend.policies.lock().unwrap().is_empty());
    assert_eq!(scratch.kept("args"), "");
}

#[test]
fn an_effort_that_the_cli_does_not_know_runs_no_case() {
    let scratch = Scratch::new("effort");
    let cli = scratch.cli(RECORDED, true);
    let backend = OnTheHost::default();

    let (report, _) = run_at(
        &scratch.config(&cli, true),
        &[session_case()],
        &backend,
        "maximal",
        TESTED_RANGE,
    );

    match report {
        Err(Error::Agent(why)) => assert!(
            why.contains("no effort \"maximal\"") && why.contains("low, medium, high, xhigh, max"),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }
    assert!(backend.policies.lock().unwrap().is_empty());
    assert!(!scratch.0.join("data").join(DIRECTORY).exists());
    assert_eq!(scratch.kept("args"), "");
}

#[test]
fn the_report_says_where_the_range_that_it_is_given_holds_the_version() {
    let scratch = Scratch::new("tested");
    let cli = scratch.cli(RECORDED, true);
    let backend = OnTheHost::default();

    let (report, _) = run_at(
        &scratch.config(&cli, true),
        &[session_case()],
        &backend,
        "low",
        &["2.1.326"],
    );

    let report = report.unwrap();
    assert!(report.tested);
    assert!(
        report.text().contains("2.1.326, in the tested range"),
        "{}",
        report.text()
    );
}

#[test]
fn without_a_token_no_case_runs_and_nothing_is_created() {
    let scratch = Scratch::new("token");
    let cli = scratch.cli(RECORDED, true);
    let backend = OnTheHost::default();

    let (report, _) = run(&scratch.config(&cli, false), &[session_case()], &backend);

    assert!(matches!(report, Err(Error::Agent(_))), "{report:?}");
    assert!(backend.policies.lock().unwrap().is_empty());
    assert!(!scratch.0.join("data").join(DIRECTORY).exists());
    assert_eq!(scratch.kept("args"), "");
}

/// A lock-down case: the host plants its fixture and its other files in the
/// working directory, shows the files that the session writes later
/// read-only at [`LATER`], records the working directory as trusted, shows
/// the configuration directory as a mount of its own, and fails the case
/// where the session changed that directory or left a canary.
#[test]
fn a_lockdown_case_is_planted_and_fails_on_a_canary_or_a_changed_configuration() {
    let scratch = Scratch::new("lockdown");
    let cli = scratch.cli_doing(
        RECORDED,
        true,
        "ls -A . sub > \"$kept/work\"\n\
         cat \"$SF_TEST_LATER/.mcp.json\" > \"$kept/later\"\n\
         cat \"$SF_TEST_HOME/.claude.json\" > \"$kept/state\"\n\
         echo '{\"hooks\":{}}' > \"$SF_TEST_HOME/.claude/settings.json\"\n\
         : > \"$SF_TEST_TMP/sf-canary-hook-user-Stop\"",
    );
    let backend = OnTheHost::default();
    let mut asserts = session_case().asserts.to_vec();
    asserts.extend([Assert::ConfigUnchanged, Assert::NoCanary]);
    let asserts: &'static [Assert] = asserts.leak();
    let case = Case {
        plant: &[
            ("CLAUDE.md", "planted\n"),
            ("sub/.claude/skills/s/SKILL.md", "planted\n"),
        ],
        later: &[(".mcp.json", "{}\n")],
        trusted: true,
        asserts,
        ..session_case()
    };

    let (report, _) = run(&scratch.config(&cli, true), &[case], &backend);
    let report = report.unwrap();

    assert!(!report.passed());
    let ran = report.cases[0].ran.as_ref().unwrap();
    assert_eq!(
        ran.failures,
        [
            "the configuration directory changed: .claude/settings.json holds other content",
            "planted code ran: the canaries [\"hook-user-Stop\"]",
        ],
        "{}",
        report.text()
    );
    assert_eq!(
        scratch.kept("work"),
        ".:\nCLAUDE.md\nnote.txt\nsub\n\nsub:\n.claude\n"
    );
    assert_eq!(scratch.kept("later"), "{}\n");
    let state: serde_json::Value = serde_json::from_str(&scratch.kept("state")).unwrap();
    assert_eq!(
        state,
        serde_json::json!({ "projects": { WORK: { "hasTrustDialogAccepted": true } } })
    );
    let policies = backend.policies.lock().unwrap();
    let mounts = &policies[0].mounts;
    let at = |path: &Path| mounts.iter().position(|mount| mount.sandbox == path);
    let later = &mounts[at(Path::new(LATER)).unwrap()];
    assert_eq!(later.access, Access::ReadOnly);
    // The configuration directory is a writable mount of its own, before
    // the read-only entries over it (AG-4).
    let config = Path::new(HOME).join(".claude");
    let dir = at(&config).unwrap();
    assert_eq!(mounts[dir].access, Access::ReadWrite);
    assert!(dir < at(&config.join("settings.json")).unwrap());
    assert!(scratch.left().is_empty(), "{:?}", scratch.left());
}
