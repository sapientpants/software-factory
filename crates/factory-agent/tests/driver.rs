//! A session that a driver starts, with the fake agent in the place of the
//! agent CLI (SPEC 10.1, AG-6, AG-12 to AG-14, and the row "Drivers" of 19.4).
//!
//! This test binary has a harness of its own, so that it can also play the
//! fake agent, whose stdout is the stream and holds no line of libtest's: run
//! with [`ROLE`] set, it does that and runs no test. `factory-testkit` tests
//! the binary `fake-agent` itself. The harness answers `--list` as nextest
//! asks it, and runs the tests that its arguments name, or all.

#![expect(
    clippy::unwrap_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::os::unix::process::ExitStatusExt as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use factory_agent::driver::{
    AgentDriver as _, Cap, Error, Failure, Limits, Logs, MAX_LINE, Outcome, Role, SessionHandle,
    SessionOutcome, SessionSpec, Stop,
};
use factory_agent::event::AgentEvent;
use factory_agent::record::START;
use factory_agent::session::SessionId;
use factory_agent::stream::user_message;
use factory_core::policy::Model;
use factory_proc::{DRAIN, StopTimes, StoppedBy};
use factory_testkit::fake_agent::{self, FakeAgent};
use factory_testkit::passthrough::Passthrough;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// The variable that makes this binary the fake agent.
const ROLE: &str = "SF_TEST_DRIVER_ROLE";

/// The longest that a test may take.
const LIMIT: Duration = Duration::from_secs(15);

/// Times that are long where a test shows that they are not waited for.
const LONG: StopTimes = StopTimes::AG_12;

/// Times that a test waits for.
const SHORT: StopTimes = StopTimes {
    interrupt: Duration::from_millis(300),
    terminate: Duration::from_millis(300),
};

const INIT: &str = r#"{"type":"system","subtype":"init","model":"m"}"#;
const SUCCESS: &str =
    r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{"n":1}}"#;
/// Stands for a line whose entry of the record does not hold it.
const NOT_KEPT: &str = "<not kept>";
const SECOND: &str =
    r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{"n":2}}"#;

/// Runs `test` on a runtime of its own, and fails it after [`LIMIT`].
fn within(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        tokio::time::timeout(LIMIT, test)
            .await
            .unwrap_or_else(|_| panic!("the test took more than {LIMIT:?}"));
    });
}

/// A session of the fake agent, in a directory that is removed with it.
struct Fixture {
    dir: PathBuf,
    agent: FakeAgent,
    spec: SessionSpec,
    instance: Passthrough,
}

impl Fixture {
    fn new(test: &str, script: &[&str], times: StopTimes) -> Self {
        let dir = std::env::temp_dir().join(format!("sf-driver-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| dir.join(name);
        fs::write(file("script"), script.join("\n")).unwrap();
        Self {
            agent: FakeAgent {
                program: std::env::current_exe().unwrap(),
                script: file("script"),
                pids: file("pids"),
                times,
            },
            spec: SessionSpec {
                session_id: SessionId::from_bytes([7; 16]),
                role: Role::Implementer,
                cwd: dir.clone(),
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
                    wall_clock: LIMIT,
                    idle: LIMIT,
                    tool_call: LIMIT,
                },
                env: BTreeMap::from([(ROLE.to_owned(), "agent".to_owned())]),
                logs: Logs {
                    events: file("events.jsonl"),
                    stderr: file("stderr.log"),
                },
            },
            instance: Passthrough::new(&file("pids")),
            dir,
        }
    }

    async fn start(&self) -> SessionHandle<'_> {
        self.agent.start(&self.spec, &self.instance).await.unwrap()
    }

    /// Runs the session to its end, with the events that `wait` gave.
    async fn run(&self) -> (SessionOutcome, Vec<AgentEvent>) {
        self.end(self.start().await).await
    }

    /// Ends `session`, and checks that none of its processes is left.
    async fn end(&self, session: SessionHandle<'_>) -> (SessionOutcome, Vec<AgentEvent>) {
        let mut events = Vec::new();
        let outcome = session.wait(|event| events.push(event)).await.unwrap();
        self.none_left(1);
        assert_eq!(self.recorded().1, outcome.chain_digest);
        (outcome, events)
    }

    /// Checks that the session had `processes`, or more, and none is left.
    fn none_left(&self, processes: usize) {
        let pids = fs::read_to_string(self.dir.join("pids")).unwrap();
        assert!(pids.lines().count() >= processes, "{pids}");
        assert_eq!(self.instance.live().unwrap(), Vec::<i32>::new());
    }

    /// The lines of the record, whose chain is checked, and its last digest.
    fn recorded(&self) -> (Vec<String>, String) {
        let mut prev = START.to_owned();
        let mut lines = Vec::new();
        for entry in fs::read_to_string(&self.spec.logs.events).unwrap().lines() {
            let value: Value = serde_json::from_str(entry).unwrap();
            assert_eq!(value["prev"], prev);
            assert_eq!(value["session_id"], self.spec.session_id.to_string());
            lines.push(value["line"].as_str().unwrap_or(NOT_KEPT).to_owned());
            prev = Sha256::digest(entry)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
        }
        (lines, prev)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn unknown(line: &str) -> AgentEvent {
    AgentEvent::Unknown(line.to_owned())
}

/// Reads `session` up to the event of `line`, which is of no known type.
async fn up_to(session: &mut SessionHandle<'_>, line: &str) {
    while session.next_event().await.unwrap() != unknown(line) {}
}

fn a_session_gives_its_events_and_ends_with_its_structured_result() {
    within(async {
        let fixture = Fixture::new(
            "completes",
            &[
                "!stderr a warning",
                "!message",
                INIT,
                r#"{"type":"new"}"#,
                SUCCESS,
            ],
            LONG,
        );
        let message = user_message("do it").trim_end().to_owned();
        let started = Instant::now();
        let mut session = fixture.start().await;
        assert!(session.process().id() > 1);

        assert_eq!(
            session.next_event().await,
            Some(unknown(r#"{"text":"do it","type":"text"}"#))
        );
        assert!(matches!(
            session.next_event().await,
            Some(AgentEvent::Init { .. })
        ));
        // The record holds a line before its event is handed over (AG-6).
        assert!(fixture.recorded().0.contains(&INIT.to_owned()));
        let (outcome, events) = fixture.end(session).await;

        assert_eq!(outcome.outcome, Outcome::Completed(json!({"n": 1})));
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0], unknown(r#"{"type":"new"}"#));
        assert_eq!(
            events[1],
            AgentEvent::Result(outcome.result.clone().unwrap())
        );
        // The CLI waits for input after its result, and the interrupt ends
        // it.
        assert_eq!(outcome.by, StoppedBy::Interrupt);
        assert_eq!(outcome.status.signal(), Some(2));
        assert!(started.elapsed() < LONG.interrupt);
        assert_eq!(
            fixture.recorded().0,
            [&message, INIT, r#"{"type":"new"}"#, SUCCESS]
        );
        assert_eq!(
            fs::read_to_string(&fixture.spec.logs.stderr).unwrap(),
            "a warning\n"
        );
        assert!(outcome.chain_digest != START);
    });
}

fn no_event_follows_the_result_before_the_session_is_ended() {
    within(async {
        let fixture = Fixture::new("ended", &[SUCCESS, "after"], LONG);
        let mut session = fixture.start().await;

        assert!(matches!(
            session.next_event().await,
            Some(AgentEvent::Result(_))
        ));
        assert_eq!(session.next_event().await, None);
        // Neither changes how a session with a result ended.
        session.interrupt();
        session.kill();
        let (outcome, _) = fixture.end(session).await;

        assert_eq!(outcome.outcome, Outcome::Completed(json!({"n": 1})));
    });
}

fn the_final_result_line_is_the_one_that_counts() {
    within(async {
        let fixture = Fixture::new("final", &[SUCCESS, "!interrupt", SECOND, "!hang"], LONG);

        let (outcome, events) = fixture.run().await;

        assert_eq!(outcome.outcome, Outcome::Completed(json!({"n": 2})));
        assert_eq!(events.len(), 2);
        // The second result ended the wait after the interrupt.
        assert_eq!(outcome.by, StoppedBy::Terminate);
    });
}

fn a_result_line_gives_its_outcome() {
    within(async {
        let error = |subtype: &str| {
            Outcome::Failed(Failure::Error {
                subtype: subtype.to_owned(),
            })
        };
        let output = json!({"n": 1});
        for (subtype, is_error, output, expected) in [
            (
                "error_max_turns",
                json!(true),
                json!(null),
                Outcome::Capped(Cap::Turns),
            ),
            (
                "error_max_budget_usd",
                json!(true),
                json!(null),
                Outcome::Capped(Cap::Budget),
            ),
            (
                "success",
                json!(false),
                json!(null),
                Outcome::Failed(Failure::NoStructuredOutput),
            ),
            // What the API refused, with a subtype of success (P-37).
            ("success", json!(true), output.clone(), error("success")),
            ("success", json!(null), output.clone(), error("success")),
            (
                "error_during_execution",
                json!(false),
                output,
                error("error_during_execution"),
            ),
        ] {
            let line = json!({
                "type": "result", "subtype": subtype, "is_error": is_error,
                "structured_output": output,
            })
            .to_string();
            let fixture = Fixture::new("outcome", &[&line], LONG);

            let (outcome, _) = fixture.run().await;

            assert_eq!(outcome.outcome, expected, "{line}");
            assert_eq!(outcome.result.unwrap().subtype, subtype);
        }
    });
}

fn a_session_that_exits_without_a_result_fails() {
    within(async {
        let fixture = Fixture::new("no-result", &[INIT, "!exit 3"], LONG);

        let (outcome, events) = fixture.run().await;

        assert_eq!(outcome.outcome, Outcome::Failed(Failure::NoResult));
        assert_eq!(outcome.result, None);
        assert_eq!(outcome.by, StoppedBy::Itself);
        assert_eq!(outcome.status.code(), Some(3));
        assert_eq!(events.len(), 1);
    });
}

fn a_session_that_hangs_is_interrupted() {
    within(async {
        // It never reads its message either, which is more than a pipe holds.
        let mut fixture = Fixture::new("hangs", &["ready", "!hang"], LONG);
        fixture.spec.prompt = "x".repeat(1 << 20);
        let started = Instant::now();
        let mut session = fixture.start().await;
        up_to(&mut session, "ready").await;
        let idle = tokio::time::timeout(Duration::from_millis(100), session.next_event()).await;
        assert!(idle.is_err(), "{idle:?}");

        session.interrupt();
        assert_eq!(session.next_event().await, None);
        let (outcome, events) = fixture.end(session).await;

        assert_eq!(outcome.outcome, Outcome::Stopped(Stop::Interrupted));
        assert_eq!(outcome.result, None);
        assert_eq!(outcome.by, StoppedBy::Interrupt);
        assert_eq!(events, []);
        assert!(started.elapsed() < LONG.interrupt);
    });
}

fn an_interrupted_session_keeps_its_outcome_and_gives_the_result_that_follows() {
    within(async {
        let fixture = Fixture::new(
            "interrupted",
            &["ready", "!interrupt", "!garbage", SUCCESS, "!hang"],
            SHORT,
        );
        let mut session = fixture.start().await;
        up_to(&mut session, "ready").await;

        session.interrupt();
        let (outcome, events) = fixture.end(session).await;

        // A line that fails a session does not take the place of the reason
        // for which its caller ended it.
        assert_eq!(outcome.outcome, Outcome::Stopped(Stop::Interrupted));
        assert_eq!(
            outcome.result.as_ref().unwrap().structured_output,
            Some(json!({"n": 1}))
        );
        assert_eq!(events, [AgentEvent::Result(outcome.result.unwrap())]);
        // The record shows that a line is missing.
        assert_eq!(fixture.recorded().0, ["ready", NOT_KEPT, SUCCESS]);
    });
}

fn a_killed_session_is_not_waited_for() {
    within(async {
        let fixture = Fixture::new("killed", &["!ignore-interrupt", "ready", "!hang"], LONG);
        for (interrupted, stop) in [(false, Stop::Killed), (true, Stop::Interrupted)] {
            let started = Instant::now();
            let mut session = fixture.start().await;
            up_to(&mut session, "ready").await;
            if interrupted {
                session.interrupt();
            }

            session.kill();
            assert_eq!(session.next_event().await, None);
            let mut events = Vec::new();
            let outcome = session.wait(|event| events.push(event)).await.unwrap();

            assert_eq!(outcome.outcome, Outcome::Stopped(stop));
            assert!(started.elapsed() < LONG.terminate);
            fixture.none_left(1);
        }
    });
}

fn a_session_that_writes_lines_of_no_json_goes_on() {
    within(async {
        let garbage = ["not json", "{\"type\":", "", "\u{1}\u{fffd}"];
        let mut script = garbage.to_vec();
        script.push(SUCCESS);
        let fixture = Fixture::new("garbage", &script, LONG);

        let (outcome, events) = fixture.run().await;

        assert_eq!(outcome.outcome, Outcome::Completed(json!({"n": 1})));
        assert_eq!(events[..4], garbage.map(unknown));
        assert_eq!(fixture.recorded().0, script);
    });
}

fn a_session_that_writes_without_pause_is_killed() {
    within(async {
        let fixture = Fixture::new("flood", &["!ignore-interrupt", "ready", "!flood"], LONG);
        let started = Instant::now();
        let mut session = fixture.start().await;
        up_to(&mut session, "ready").await;

        session.kill();
        let outcome = session.wait(drop).await.unwrap();

        assert_eq!(outcome.outcome, Outcome::Stopped(Stop::Killed));
        assert!(started.elapsed() < LONG.terminate);
        fixture.none_left(1);
    });
}

fn a_line_that_is_no_utf8_fails_the_session() {
    within(async {
        let fixture = Fixture::new("not-utf8", &["before", "!garbage", "!hang"], LONG);

        let (outcome, events) = fixture.run().await;

        assert_eq!(outcome.outcome, Outcome::Failed(Failure::NotUtf8));
        assert_eq!(outcome.by, StoppedBy::Interrupt);
        assert_eq!(events, [unknown("before")]);
        assert_eq!(fixture.recorded().0, ["before", NOT_KEPT]);
    });
}

fn a_line_over_10_mib_fails_the_session_and_one_of_10_mib_does_not() {
    within(async {
        assert_eq!(MAX_LINE, 10_485_760);
        let fixture = Fixture::new("cap", &["!long 10485760", SUCCESS], LONG);
        let (outcome, _) = fixture.run().await;
        assert_eq!(outcome.outcome, Outcome::Completed(json!({"n": 1})));
        assert_eq!(fixture.recorded().0[0].len(), MAX_LINE);

        let fixture = Fixture::new("over", &["before", "!long 10485761", "!hang"], LONG);
        let (outcome, events) = fixture.run().await;
        assert_eq!(outcome.outcome, Outcome::Failed(Failure::LineTooLong));
        assert_eq!(events, [unknown("before")]);
        assert_eq!(fixture.recorded().0, ["before", NOT_KEPT]);
    });
}

fn a_line_over_the_cap_fails_a_session_whose_result_was_read() {
    within(async {
        let fixture = Fixture::new(
            "over-after",
            &[SUCCESS, "!interrupt", "!long 10485761", "!exit 0"],
            LONG,
        );

        let (outcome, _) = fixture.run().await;

        assert_eq!(outcome.outcome, Outcome::Failed(Failure::LineTooLong));
        assert!(outcome.result.is_some());
    });
}

fn a_session_that_ignores_sigint_is_terminated() {
    within(async {
        let fixture = Fixture::new("ignores", &["!ignore-interrupt", SUCCESS, "!hang"], SHORT);
        let started = Instant::now();

        let (outcome, _) = fixture.run().await;

        assert_eq!(outcome.outcome, Outcome::Completed(json!({"n": 1})));
        assert_eq!(outcome.by, StoppedBy::Terminate);
        assert_eq!(outcome.status.signal(), Some(15));
        assert!(started.elapsed() >= SHORT.interrupt);
    });
}

fn a_grandchild_in_a_session_of_its_own_that_holds_stdout_is_killed() {
    within(async {
        for (script, expected) in [
            (
                &["!grandchild", SUCCESS][..],
                Outcome::Completed(json!({"n": 1})),
            ),
            (
                &["!grandchild", "!exit 0"],
                Outcome::Failed(Failure::NoResult),
            ),
        ] {
            let fixture = Fixture::new("grandchild", script, LONG);
            let started = Instant::now();

            let (outcome, _) = fixture.run().await;

            assert_eq!(outcome.outcome, expected);
            fixture.none_left(2);
            // It held stdout for the whole of the drain (AG-13), and no
            // longer.
            let elapsed = started.elapsed();
            assert!(elapsed >= DRAIN, "{elapsed:?}");
            assert!(elapsed < DRAIN + Duration::from_secs(2), "{elapsed:?}");
        }
    });
}

fn a_session_whose_logs_cannot_be_opened_does_not_start() {
    within(async {
        for events in [true, false] {
            let mut fixture = Fixture::new("logs", &[SUCCESS], LONG);
            let Logs { events: e, stderr } = &mut fixture.spec.logs;
            let log = if events { e } else { stderr };
            // A directory is no file to write.
            fixture.dir.clone_into(log);

            let started = fixture.agent.start(&fixture.spec, &fixture.instance).await;

            let Err(Error::Log { file, .. }) = started else {
                panic!("no error of a log");
            };
            assert_eq!(file, fixture.dir);
            assert!(!fixture.dir.join("pids").exists());
        }
    });
}

fn a_session_whose_program_is_missing_does_not_start() {
    within(async {
        let mut fixture = Fixture::new("missing", &[], LONG);
        fixture.agent.program = PathBuf::from("/nonexistent/agent");

        let started = fixture.agent.start(&fixture.spec, &fixture.instance).await;

        assert!(matches!(started, Err(Error::Process(_))));
    });
}

/// `/dev/full` takes no byte. macOS has none.
#[cfg(target_os = "linux")]
fn a_line_that_cannot_be_recorded_is_not_read_and_the_session_is_ended() {
    within(async {
        let mut fixture = Fixture::new("full", &[SUCCESS, "!interrupt", SECOND], LONG);
        fixture.spec.logs.events = PathBuf::from("/dev/full");
        let session = fixture.start().await;
        let mut events = Vec::new();

        let outcome = session.wait(|event| events.push(event)).await;

        let Err(Error::Log { file, .. }) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(file, PathBuf::from("/dev/full"));
        assert_eq!(events, []);
        fixture.none_left(1);
    });
}

fn an_instance_whose_processes_cannot_be_killed_is_an_error() {
    within(async {
        let fixture = Fixture::new("kill", &[SUCCESS], LONG);
        fs::write(fixture.dir.join("pids"), "no pid\n").unwrap();

        let outcome = fixture.start().await.wait(drop).await;

        assert!(matches!(outcome, Err(Error::Sandbox(_))), "{outcome:?}");
    });
}

const TESTS: &[(&str, fn())] = &[
    (
        "a_session_gives_its_events_and_ends_with_its_structured_result",
        a_session_gives_its_events_and_ends_with_its_structured_result,
    ),
    (
        "no_event_follows_the_result_before_the_session_is_ended",
        no_event_follows_the_result_before_the_session_is_ended,
    ),
    (
        "the_final_result_line_is_the_one_that_counts",
        the_final_result_line_is_the_one_that_counts,
    ),
    (
        "a_result_line_gives_its_outcome",
        a_result_line_gives_its_outcome,
    ),
    (
        "a_session_that_exits_without_a_result_fails",
        a_session_that_exits_without_a_result_fails,
    ),
    (
        "a_session_that_hangs_is_interrupted",
        a_session_that_hangs_is_interrupted,
    ),
    (
        "an_interrupted_session_keeps_its_outcome_and_gives_the_result_that_follows",
        an_interrupted_session_keeps_its_outcome_and_gives_the_result_that_follows,
    ),
    (
        "a_killed_session_is_not_waited_for",
        a_killed_session_is_not_waited_for,
    ),
    (
        "a_session_that_writes_lines_of_no_json_goes_on",
        a_session_that_writes_lines_of_no_json_goes_on,
    ),
    (
        "a_session_that_writes_without_pause_is_killed",
        a_session_that_writes_without_pause_is_killed,
    ),
    (
        "a_line_that_is_no_utf8_fails_the_session",
        a_line_that_is_no_utf8_fails_the_session,
    ),
    (
        "a_line_over_10_mib_fails_the_session_and_one_of_10_mib_does_not",
        a_line_over_10_mib_fails_the_session_and_one_of_10_mib_does_not,
    ),
    (
        "a_line_over_the_cap_fails_a_session_whose_result_was_read",
        a_line_over_the_cap_fails_a_session_whose_result_was_read,
    ),
    (
        "a_session_that_ignores_sigint_is_terminated",
        a_session_that_ignores_sigint_is_terminated,
    ),
    (
        "a_grandchild_in_a_session_of_its_own_that_holds_stdout_is_killed",
        a_grandchild_in_a_session_of_its_own_that_holds_stdout_is_killed,
    ),
    (
        "a_session_whose_logs_cannot_be_opened_does_not_start",
        a_session_whose_logs_cannot_be_opened_does_not_start,
    ),
    (
        "a_session_whose_program_is_missing_does_not_start",
        a_session_whose_program_is_missing_does_not_start,
    ),
    #[cfg(target_os = "linux")]
    (
        "a_line_that_cannot_be_recorded_is_not_read_and_the_session_is_ended",
        a_line_that_cannot_be_recorded_is_not_read_and_the_session_is_ended,
    ),
    (
        "an_instance_whose_processes_cannot_be_killed_is_an_error",
        an_instance_whose_processes_cannot_be_killed_is_an_error,
    ),
];

/// The flags of libtest that take a value, which is no filter.
const WITH_VALUE: &[&str] = &["--format", "--test-threads", "--skip", "--color", "-Z"];

fn main() -> ExitCode {
    if std::env::var_os(ROLE).is_some() {
        return fake_agent::main(std::env::args_os().skip(1));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    if flag("--list") {
        // No test is ignored.
        if !flag("--ignored") {
            for (name, _) in TESTS {
                println!("{name}: test");
            }
        }
        return ExitCode::SUCCESS;
    }
    let mut filters = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            args.next();
        } else if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    let exact = flag("--exact");
    let mut failed = 0;
    for (name, test) in TESTS {
        let selected = filters.is_empty()
            || filters.iter().any(|filter| {
                if exact {
                    filter == name
                } else {
                    name.contains(filter)
                }
            });
        if selected {
            let passed = std::panic::catch_unwind(test).is_ok();
            println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
            failed += usize::from(!passed);
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
