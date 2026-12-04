//! The binary `fake-agent`, its driver and the passthrough instance (SPEC
//! 19.4, 13.3).

use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use factory_agent::driver::{
    AgentDriver as _, Capabilities, Limits, Logs, Outcome, Role, SessionSpec,
};
use factory_agent::event::{AgentEvent, Reader};
use factory_agent::session::SessionId;
use factory_core::policy::Model;
use factory_proc::{Command, DRAIN, Line, Process, StopTimes, StoppedBy};
use factory_sandbox::{Error, ExecSpec, Level, SandboxInstance as _};
use factory_testkit::fake_agent::{FAILED, FakeAgent, SUPERVISOR};
use factory_testkit::passthrough::Passthrough;
use serde_json::{Value, json};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fake-agent");

const SHORT: StopTimes = StopTimes {
    interrupt: Duration::from_millis(300),
    terminate: Duration::from_millis(300),
};

fn within(test: impl Future<Output = ()>) {
    let limit = Duration::from_secs(15);
    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|error| panic!("{error}"));
    runtime.block_on(async {
        tokio::time::timeout(limit, test)
            .await
            .unwrap_or_else(|_| panic!("the test took more than {limit:?}"));
    });
}

/// A directory with a script, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str, script: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sf-fake-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("{error}"));
        fs::write(dir.join("script"), script).unwrap_or_else(|error| panic!("{error}"));
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn instance(&self) -> Passthrough {
        Passthrough::new(&self.file("pids"))
    }

    fn pids(&self) -> usize {
        fs::read_to_string(self.file("pids"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    async fn start(&self) -> Process {
        let mut command = Command::new(PROGRAM);
        command
            .args([self.file("script"), self.file("pids")])
            .stdin_piped()
            .max_line_length(10);
        command
            .spawn(tokio::io::sink())
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(line: &str) -> Line {
    Line::Text(line.to_owned())
}

async fn next(process: &mut Process) -> Option<Line> {
    process
        .next_line()
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn a_script_is_replayed_as_it_stands_and_ends_with_stdin() {
    within(async {
        let scratch = Scratch::new(
            "replay",
            "{\"a\":  1}\n\n! b\n!message\n!long 11\n!garbage\n",
        );
        let mut process = scratch.start().await;
        for line in [r#"{"a":  1}"#, "", "! b"] {
            assert_eq!(next(&mut process).await, Some(text(line)));
        }
        process.queue_input(b"a line\nmore");
        assert_eq!(next(&mut process).await, Some(text("a line")));
        assert_eq!(next(&mut process).await, Some(Line::TooLong));
        assert_eq!(next(&mut process).await, Some(Line::NotUtf8));
        let more = tokio::time::timeout(Duration::from_millis(100), process.next_line()).await;
        assert!(more.is_err(), "it waits for the end of stdin");

        process.close_stdin();
        assert!(process.wait().await.unwrap().success());
        assert_eq!(scratch.pids(), 1);
    });
}

#[test]
fn it_exits_with_the_code_of_its_script() {
    within(async {
        let scratch = Scratch::new("exit", "!exit 7\nafter\n");
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, None);
        assert_eq!(process.wait().await.unwrap().code(), Some(7));
    });
}

#[test]
fn it_fails_without_a_script_that_it_can_run() {
    within(async {
        for script in ["!long x", "!exit 256"] {
            let scratch = Scratch::new("invalid", script);
            let status = scratch.start().await.wait().await.unwrap();
            assert_eq!(status.code(), Some(i32::from(FAILED)), "{script}");
        }
        let mut process = Command::new(PROGRAM)
            .spawn(tokio::io::sink())
            .await
            .unwrap();
        let status = process.wait().await.unwrap();
        assert_eq!(status.code(), Some(i32::from(FAILED)));
    });
}

#[test]
fn it_answers_an_interrupt_or_ignores_it() {
    within(async {
        let scratch = Scratch::new("answers", "ready\n!interrupt\nanswer\n!exit 0\n");
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, Some(text("ready")));
        let stopped = process.stop(StopTimes::AG_12, |_| false).await.unwrap();
        assert_eq!(stopped.by, StoppedBy::Interrupt);
        assert_eq!(stopped.lines, [text("answer")]);
        assert!(stopped.status.success());

        let scratch = Scratch::new("ignores", "!ignore-interrupt\nready\n!hang\nafter\n");
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, Some(text("ready")));
        // It does not read stdin, so its end does not end it.
        process.close_stdin();
        let stopped = process.stop(SHORT, |_| false).await.unwrap();
        assert_eq!(stopped.by, StoppedBy::Terminate);
        assert_eq!(stopped.lines, []);
    });
}

#[test]
fn its_grandchild_outlives_it_and_its_group_until_the_instance_kills_it() {
    within(async {
        let scratch = Scratch::new("grandchild", "!grandchild\nready\n!exit 0\n");
        let instance = scratch.instance();
        let started = Instant::now();
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, Some(text("ready")));
        assert_eq!(scratch.pids(), 2);
        // Stdout is held until the drain ends, and the group is then killed.
        assert!(process.wait().await.unwrap().success());
        assert!(started.elapsed() >= DRAIN);

        let live = instance.live().unwrap();
        assert_eq!(live.len(), 1, "{live:?}");
        instance.kill_all().await.unwrap();

        assert_eq!(instance.live().unwrap(), Vec::<i32>::new());
    });
}

#[test]
fn a_destroyed_instance_has_no_process() {
    within(async {
        let scratch = Scratch::new("destroyed", "ready\n!hang\n");
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, Some(text("ready")));
        assert_eq!(scratch.instance().live().unwrap().len(), 1);
        // The one that started it reaps it, beside the kill.
        let (destroyed, waited) =
            tokio::join!(Box::new(scratch.instance()).destroy(), process.wait());
        destroyed.unwrap();
        assert!(!waited.unwrap().success());
        assert_eq!(scratch.instance().live().unwrap(), Vec::<i32>::new());
    });
}

// It asks `live` alone, which sends no signal, and never `kill_all`: were a
// guard at fault, that would kill every process of the user.
#[test]
fn an_instance_takes_nothing_for_its_process_that_is_no_other_process() {
    let own = std::process::id().to_string();
    for pid in ["", "x", "-1", "0", "1", &own] {
        let scratch = Scratch::new("pids", "");
        fs::write(scratch.file("pids"), format!("{pid}\n")).unwrap();
        let outcome = scratch.instance().live();
        assert!(matches!(outcome, Err(Error::Host { .. })), "{pid}");
    }
}

#[test]
fn it_kills_its_supervisor_mid_session_and_goes_on() {
    within(async {
        // A process that stands in for `sf`, which supervises the session.
        let mut supervisor = Command::new("/bin/sleep");
        supervisor.arg("30");
        let mut supervisor = supervisor
            .spawn(tokio::io::sink())
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let scratch = Scratch::new("supervisor", "before\n!kill-supervisor\nafter\n!exit 0\n");
        let mut command = Command::new(PROGRAM);
        command
            .args([scratch.file("script"), scratch.file("pids")])
            .env(SUPERVISOR, supervisor.id().to_string());
        let mut process = command
            .spawn(tokio::io::sink())
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(next(&mut process).await, Some(text("before")));
        assert_eq!(next(&mut process).await, Some(text("after")));
        assert!(process.wait().await.unwrap().success());
        let status = supervisor.wait().await.unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
    });
}

#[test]
fn it_kills_no_supervisor_that_is_none() {
    within(async {
        // Only values that no guard can make a pid: the others are the unit
        // tests' alone, which kill nothing.
        for pid in ["", "x"] {
            let scratch = Scratch::new("no-supervisor", "!kill-supervisor\nafter\n");
            let mut command = Command::new(PROGRAM);
            command
                .args([scratch.file("script"), scratch.file("pids")])
                .env(SUPERVISOR, pid);
            let mut process = command
                .spawn(tokio::io::sink())
                .await
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(next(&mut process).await, None, "{pid}");
            let status = process.wait().await.unwrap();
            assert_eq!(status.code(), Some(i32::from(FAILED)), "{pid}");
        }
    });
}

#[test]
fn an_interrupt_ends_a_script_that_does_not_wait_for_one() {
    within(async {
        let scratch = Scratch::new("ends", "ready\n!hang\n");
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, Some(text("ready")));
        let stopped = process.stop(SHORT, |_| false).await.unwrap();
        assert_eq!(stopped.by, StoppedBy::Interrupt);
    });
}

#[test]
fn it_writes_without_pause() {
    within(async {
        let scratch = Scratch::new("flood", "!flood\n");
        let mut process = scratch.start().await;
        for _ in 0..1000 {
            assert_eq!(next(&mut process).await, Some(text("flood")));
        }
    });
}

#[test]
fn it_writes_a_line_to_stderr() {
    within(async {
        let scratch = Scratch::new("stderr", "!stderr a warning\n");
        let log = tokio::fs::File::create(scratch.file("log")).await.unwrap();
        let mut command = Command::new(PROGRAM);
        command.args([scratch.file("script"), scratch.file("pids")]);
        let mut process = command.spawn(log).await.unwrap();
        assert_eq!(next(&mut process).await, None);
        assert!(process.wait().await.unwrap().success());
        assert_eq!(
            fs::read_to_string(scratch.file("log")).unwrap(),
            "a warning\n"
        );
    });
}

#[test]
fn an_instance_is_of_level_none() {
    let instance = Passthrough::new(Path::new("/pids"));
    assert_eq!(instance.record().level, Level::None);
}

#[test]
fn an_instance_gives_a_command_its_directory_and_its_environment_alone() {
    within(async {
        let scratch = Scratch::new("command", "");
        let dir = scratch.0.canonicalize().unwrap();
        let spec =
            ExecSpec::new("/bin/sh", ["-c", "pwd -P; echo $A $USER$HOME"], &dir).with_env("A", "b");
        let mut command = scratch.instance().command(&spec).unwrap();
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        let line = next(&mut process).await;
        assert_eq!(line, Some(text(&dir.display().to_string())));
        assert_eq!(next(&mut process).await, Some(text("b")));
        process.wait().await.unwrap();
    });
}

#[test]
fn its_driver_runs_the_binary_as_a_session() {
    within(async {
        let scratch = Scratch::new(
            "driver",
            r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{}}"#,
        );
        let agent = FakeAgent {
            program: PROGRAM.into(),
            script: scratch.file("script"),
            pids: scratch.file("pids"),
            times: StopTimes::AG_12,
        };
        let wait = Duration::from_secs(15);
        let spec = SessionSpec {
            session_id: SessionId::from_bytes([1; 16]),
            role: Role::Implementer,
            cwd: scratch.0.clone(),
            system_prompt: String::new(),
            prompt: "do it".to_owned(),
            result_schema: Value::Null,
            tools: Vec::new(),
            model: Model {
                id: "m".to_owned(),
                effort: "high".to_owned(),
            },
            limits: Limits {
                turns: 1,
                usd: 1.0,
                wall_clock: wait,
                idle: wait,
                tool_call: wait,
            },
            env: [("A".to_owned(), "b".to_owned())].into(),
            logs: Logs {
                events: scratch.file("events.jsonl"),
                stderr: scratch.file("stderr.log"),
            },
        };
        assert_eq!(
            agent.capabilities(),
            Capabilities {
                resume: false,
                interrupt: true,
                structured_output: true,
                budget_cap: false,
                reports_cost: true,
            }
        );

        let instance = scratch.instance();
        let session = agent.start(&spec, &instance).await.unwrap();
        let outcome = session.wait(drop).await.unwrap();

        assert_eq!(outcome.outcome, Outcome::Completed(json!({})));
        assert_eq!(scratch.pids(), 1);
        assert_eq!(instance.live().unwrap(), Vec::<i32>::new());
    });
}

#[test]
fn it_repeats_its_tool_calls_in_a_loop_of_the_period() {
    within(async {
        let scratch = Scratch::new("loop", "!loop 2\n");
        let mut command = Command::new(PROGRAM);
        command.args([scratch.file("script"), scratch.file("pids")]);
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        let mut reader = Reader::default();
        let mut calls = Vec::new();
        for n in 0..4 {
            let Some(Line::Text(call)) = next(&mut process).await else {
                panic!("no call {n}");
            };
            let [
                AgentEvent::ToolCall {
                    id, name, input, ..
                },
            ] = &reader.read(&call)[..]
            else {
                panic!("{call}");
            };
            calls.push((id.clone(), name.clone(), input.clone()));
            let Some(Line::Text(result)) = next(&mut process).await else {
                panic!("no result {n}");
            };
            let [AgentEvent::ToolResult { id: answered, .. }] = &reader.read(&result)[..] else {
                panic!("{result}");
            };
            assert_eq!(answered, id);
        }
        // Each call is one of its own, and the arguments repeat.
        assert!(calls[0].0 != calls[2].0);
        assert!(calls[0].2 != calls[1].2);
        assert_eq!((&calls[0].1, &calls[0].2), (&calls[2].1, &calls[2].2));
        assert_eq!((&calls[1].1, &calls[1].2), (&calls[3].1, &calls[3].2));
        process.stop(SHORT, |_| false).await.unwrap();
    });
}

#[test]
fn it_pauses_before_its_next_line() {
    within(async {
        let scratch = Scratch::new("pause", "before\n!pause 300\nafter\n!exit 0\n");
        let mut process = scratch.start().await;
        assert_eq!(next(&mut process).await, Some(text("before")));
        let before = Instant::now();
        assert_eq!(next(&mut process).await, Some(text("after")));
        assert!(before.elapsed() >= Duration::from_millis(200));
    });
}
