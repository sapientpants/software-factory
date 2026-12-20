//! The supervision of a session, with the fake agent in the place of the
//! agent CLI (SPEC ORCH-4, section 14, 8.2, 8.7, and the row "Drivers" of
//! 19.4).
//!
//! This test binary has a harness of its own, as the test `driver` of
//! `factory-agent` has, so that it can also play the fake agent: run with
//! [`ROLE`] set, it does that and runs no test.

#![expect(
    clippy::unwrap_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use factory_agent::driver::{
    AgentDriver as _, Error, Limits, Logs, Outcome, Role, SessionSpec, Stop,
};
use factory_agent::session::{Caps, SessionId};
use factory_core::config::{OperatorConfig, PriceRow};
use factory_core::engine::{ActivityId, ActivityOutcome, Event, RunId, Stage};
use factory_core::implementer::{Deadline, Feedback, Limit};
use factory_core::policy::{Limits as PolicyLimits, Model};
use factory_core::usage::{PlanWindow, RateLimit, SpendKind, Usage, UsageBatch, UsageRecord};
use factory_daemon::session::{
    BATCH_INTERVAL, PlanLimit, Prices, Rejection, Supervised, Supervision, interrupts, limits_of,
};
use factory_proc::StopTimes;
use factory_testkit::fake_agent::{self, FakeAgent};
use factory_testkit::passthrough::Passthrough;
use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::Instant;

/// The variable that makes this binary the fake agent.
const ROLE: &str = "SF_TEST_SESSION_ROLE";

/// The longest that a test may take.
const LIMIT: Duration = Duration::from_secs(15);

const ACTIVITY: ActivityId = ActivityId {
    run: RunId(7),
    seq: 3,
};

/// The model of the session, and one that a subagent may run on.
const MODEL: &str = "main";
const OTHER: &str = "other";

/// Each price is another digit, so that the dollars of a call say which
/// tokens were priced as what.
fn prices() -> BTreeMap<String, PriceRow> {
    let row = |model: &str, times: u32| {
        format!(
            "[prices.{model}]\ninput = {}\noutput = {}\ncache_read = {}\n\
             cache_write_5m = {}\ncache_write_1h = {}\n",
            times,
            10 * times,
            100 * times,
            1_000 * times,
            10_000 * times,
        )
    };
    let file = format!(
        "schema_version = 1\ndata_dir = \"/d\"\n[sandbox]\nlevel = \"process\"\n{}{}",
        row(MODEL, 1),
        row(OTHER, 2)
    );
    OperatorConfig::parse(file.as_bytes()).unwrap().prices
}

/// Runs `test` on a runtime of its own, and fails it after [`LIMIT`].
fn within(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        tokio::time::timeout(LIMIT, test)
            .await
            .unwrap_or_else(|_| panic!("the test took more than {LIMIT:?}"));
    });
}

/// Limits that no test reaches, but for those that it sets.
const FAR: Limits = Limits {
    turns: 1_000,
    usd: 1_000.0,
    wall_clock: Duration::from_secs(3_600),
    idle: Duration::from_secs(3_600),
    tool_call: Duration::from_secs(3_600),
};

/// Runs `script` as a session with `limits`. It gives how it ended and the
/// events that the engine was handed. The session counts as started `ago`,
/// and its file of pids holds `pids` already.
async fn supervise(
    test: &str,
    script: &[String],
    limits: Limits,
    batch_interval: Duration,
    ago: Duration,
    (pids, plan): (&str, Option<&PlanLimit>),
) -> (Result<Supervised, Error>, Vec<Event>) {
    let dir = std::env::temp_dir().join(format!("sf-session-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = |name: &str| -> PathBuf { dir.join(name) };
    fs::write(file("pids"), pids).unwrap();
    fs::write(file("script"), script.join("\n")).unwrap();
    let agent = FakeAgent {
        program: std::env::current_exe().unwrap(),
        script: file("script"),
        pids: file("pids"),
        times: StopTimes {
            interrupt: Duration::from_millis(500),
            terminate: Duration::from_millis(500),
        },
    };
    let spec = SessionSpec {
        session_id: SessionId::from_bytes([7; 16]),
        role: Role::Implementer,
        cwd: dir.clone(),
        system_prompt: String::new(),
        prompt: "do it".to_owned(),
        result_schema: Value::Null,
        tools: Vec::new(),
        model: Model {
            id: MODEL.to_owned(),
            effort: "high".to_owned(),
        },
        limits,
        env: BTreeMap::from([(ROLE.to_owned(), "agent".to_owned())]),
        logs: Logs {
            events: file("events.jsonl"),
            stderr: file("stderr.log"),
        },
    };
    let instance = Passthrough::new(&file("pids"));
    let table = prices();
    let (sender, mut receiver) = unbounded_channel();
    let shutdown = tokio_util::sync::CancellationToken::new();
    let supervision = Supervision {
        activity: ACTIVITY,
        started: Instant::now().checked_sub(ago).unwrap(),
        limits: spec.limits,
        prices: Prices::new(&table, MODEL).unwrap(),
        batch_interval,
        shutdown: &shutdown,
        plan,
    };
    let session = agent.start(&spec, &instance).await.unwrap();
    let supervised = supervision
        .run(session, &sender, |output| {
            if output["ok"] == true {
                ActivityOutcome::Succeeded
            } else {
                ActivityOutcome::NeedsHuman
            }
        })
        .await;
    if supervised.is_ok() {
        assert_eq!(instance.live().unwrap(), Vec::<i32>::new());
    }
    let _ = fs::remove_dir_all(&dir);
    drop(sender);
    let mut events = Vec::new();
    while let Some(event) = receiver.recv().await {
        events.push(event);
    }
    (supervised, events)
}

async fn run_with(
    test: &str,
    script: &[String],
    limits: Limits,
    batch_interval: Duration,
    ago: Duration,
) -> (Supervised, Vec<Event>) {
    let (supervised, events) =
        supervise(test, script, limits, batch_interval, ago, ("", None)).await;
    (supervised.unwrap(), events)
}

async fn run(test: &str, script: &[String], limits: Limits) -> (Supervised, Vec<Event>) {
    run_with(test, script, limits, BATCH_INTERVAL, Duration::ZERO).await
}

/// [`run`] as the daemon runs a session, with `plan` as the plan-limit pause
/// that its sessions share (8.3).
async fn run_in_daemon(
    test: &str,
    script: &[String],
    plan: &PlanLimit,
) -> (Supervised, Vec<Event>) {
    let (supervised, events) = supervise(
        test,
        script,
        FAR,
        BATCH_INTERVAL,
        Duration::ZERO,
        ("", Some(plan)),
    )
    .await;
    (supervised.unwrap(), events)
}

/// Checks that the session was interrupted as one that a shutdown or the
/// plan-limit pause stops: no event before the end, and no feedback.
fn interrupted(supervised: &Supervised, events: &[Event]) {
    assert_eq!(
        others(events),
        [ended(supervised, ActivityOutcome::Interrupted)]
    );
    assert_eq!(supervised.feedback, None);
}

/// The `assistant` line of a call, whose output count is a placeholder, with
/// one block.
fn assistant(id: &str, model: &str, parent: Option<&str>, block: Value, usage: Value) -> String {
    json!({
        "type": "assistant", "parent_tool_use_id": parent,
        "message": {"id": id, "model": model, "content": [block], "usage": usage},
    })
    .to_string()
}

/// Token counts as an `assistant` line holds them: input, cache read, and
/// the two kinds of cache write.
fn counts(input: u64, read: u64, write_5m: u64, write_1h: u64) -> Value {
    json!({
        "input_tokens": input, "cache_read_input_tokens": read,
        "cache_creation_input_tokens": write_5m + write_1h,
        "cache_creation": {
            "ephemeral_5m_input_tokens": write_5m, "ephemeral_1h_input_tokens": write_1h,
        },
        "output_tokens": 999,
    })
}

fn text() -> Value {
    json!({"type": "text", "text": "I look."})
}

/// The lines of a call of the main loop, of one input token and `output`
/// output tokens: its `message_start`, two `assistant` lines and its
/// `message_delta` (P-22).
fn call(id: &str, output: u64) -> Vec<String> {
    call_of(id, MODEL, counts(1, 0, 0, 0), output)
}

fn call_of(id: &str, model: &str, usage: Value, output: u64) -> Vec<String> {
    let event = |event: Value| {
        json!({"type": "stream_event", "parent_tool_use_id": null, "event": event}).to_string()
    };
    vec![
        event(json!({"type": "message_start", "message": {"id": id, "model": model}})),
        assistant(id, model, None, text(), usage.clone()),
        assistant(id, model, None, text(), usage),
        event(json!({"type": "message_delta", "usage": {"output_tokens": output}})),
    ]
}

/// A `result` line of `subtype`, with the session's totals: dollars, and for
/// each model its tokens (input, output, cache read, cache write) and
/// dollars.
fn result(subtype: &str, usd: f64, models: &[(&str, [u64; 4], f64)]) -> String {
    let models: serde_json::Map<String, Value> = models
        .iter()
        .map(|(model, [input, output, read, write], usd)| {
            let usage = json!({
                "inputTokens": input, "outputTokens": output, "cacheReadInputTokens": read,
                "cacheCreationInputTokens": write, "costUSD": usd,
            });
            ((*model).to_owned(), usage)
        })
        .collect();
    json!({
        "type": "result", "subtype": subtype, "is_error": subtype != "success",
        "structured_output": {"ok": true}, "total_cost_usd": usd, "modelUsage": models,
    })
    .to_string()
}

fn success() -> String {
    result("success", 0.0, &[])
}

/// The records of every batch among `events`, in order.
fn records(events: &[Event]) -> Vec<UsageRecord> {
    batches(events)
        .into_iter()
        .flat_map(|b| b.records)
        .collect()
}

fn batches(events: &[Event]) -> Vec<UsageBatch> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::UsageBatch { activity, batch } => {
                assert_eq!(*activity, ACTIVITY);
                Some(batch.clone())
            }
            _ => None,
        })
        .collect()
}

/// The events that are no batch. The last event is the end, and the one
/// before it is a batch (ORCH-4).
fn others(events: &[Event]) -> Vec<Event> {
    let [.., Event::UsageBatch { .. }, Event::ActivityEnded { .. }] = events else {
        panic!("{events:?}");
    };
    events
        .iter()
        .filter(|event| !matches!(event, Event::UsageBatch { .. }))
        .cloned()
        .collect()
}

fn ended(supervised: &Supervised, outcome: ActivityOutcome) -> Event {
    assert_eq!(supervised.outcome, outcome);
    Event::ActivityEnded {
        activity: ACTIVITY,
        outcome,
        chain_digest: Some(supervised.session.chain_digest.clone()),
    }
}

fn record(model: &str, kind: SpendKind, usage: [u64; 5]) -> UsageRecord {
    let [input, output, read, write, micro_usd] = usage;
    UsageRecord {
        model: model.to_owned(),
        kind,
        usage: Usage {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: read,
            cache_write_tokens: write,
            micro_usd,
        },
    }
}

fn each_call_of_the_main_loop_is_one_record_priced_by_the_row_of_its_model() {
    within(async {
        let script = [
            call_of("a", MODEL, counts(1, 2, 3, 4), 5),
            call_of("b", OTHER, counts(1, 2, 3, 4), 5),
            // A model without a row has the price of the session's.
            call_of("c", "unknown", counts(1, 2, 3, 4), 5),
            vec![result("success", 0.5, &[(MODEL, [10, 20, 30, 40], 0.5)])],
        ]
        .concat();

        let (supervised, events) = run("records", &script, FAR).await;

        // 1 + 5 * 10 + 2 * 100 + 3 * 1,000 + 4 * 10,000.
        assert_eq!(
            records(&events),
            [
                record(MODEL, SpendKind::Call, [1, 5, 2, 7, 43_251]),
                record(OTHER, SpendKind::Call, [1, 5, 2, 7, 86_502]),
                record("unknown", SpendKind::Call, [1, 5, 2, 7, 43_251]),
            ]
        );
        // The session's own figures are those of the CLI (BUD-4).
        assert_eq!(
            supervised.usage,
            Usage {
                input_tokens: 10,
                output_tokens: 20,
                cache_read_tokens: 30,
                cache_write_tokens: 40,
                micro_usd: 500_000,
            }
        );
        assert_eq!(supervised.feedback, None);
        assert_eq!(
            others(&events),
            [ended(&supervised, ActivityOutcome::Succeeded)]
        );
        assert_eq!(
            supervised.session.outcome,
            Outcome::Completed(json!({"ok": true}))
        );
    });
}

/// The lines of a subagent's call, under the Agent tool call `parent`.
fn subagent_call(id: &str, model: &str, usage: Value) -> Vec<String> {
    let line = assistant(id, model, Some("toolu_agent"), text(), usage);
    vec![line.clone(), line]
}

fn tool_use(id: &str, parent: Option<&str>, command: &str) -> String {
    json!({
        "type": "assistant", "parent_tool_use_id": parent,
        "message": {"content": [{
            "type": "tool_use", "id": id, "name": "Bash", "input": {"command": command},
        }]},
    })
    .to_string()
}

fn tool_result(id: &str) -> String {
    json!({
        "type": "user", "parent_tool_use_id": null,
        "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": ""}]},
    })
    .to_string()
}

fn line(line: &str) -> String {
    line.to_owned()
}

/// Checks that the session was cut short with `event`, and what followed.
fn cut(
    supervised: &Supervised,
    events: &[Event],
    event: Event,
    outcome: ActivityOutcome,
    feedback: Feedback,
) {
    assert_eq!(others(events), [event, ended(supervised, outcome)]);
    assert_eq!(supervised.feedback, Some(feedback));
    assert_eq!(
        supervised.session.outcome,
        Outcome::Stopped(Stop::Interrupted)
    );
}

fn stopped_at(supervised: &Supervised, events: &[Event], limit: Limit) {
    cut(
        supervised,
        events,
        Event::LimitReached {
            activity: ACTIVITY,
            limit,
        },
        ActivityOutcome::LimitReached,
        Feedback::Limit(limit),
    );
}

fn stalled(supervised: &Supervised, events: &[Event], deadline: Deadline) {
    cut(
        supervised,
        events,
        Event::Stalled { activity: ACTIVITY },
        ActivityOutcome::Stalled,
        Feedback::Stall(deadline),
    );
}

fn completed(supervised: &Supervised, events: &[Event]) {
    assert_eq!(
        others(events),
        [ended(supervised, ActivityOutcome::Succeeded)]
    );
    assert_eq!(supervised.feedback, None);
}

fn a_session_leaves_one_remainder_for_each_model_of_its_subagents() {
    within(async {
        let script = [
            call("a", 2),
            subagent_call("s1", MODEL, counts(1, 0, 0, 0)),
            subagent_call("s2", OTHER, counts(1, 0, 0, 0)),
            subagent_call("s3", OTHER, counts(1, 0, 0, 0)),
            vec![result(
                "success",
                0.01,
                &[
                    (MODEL, [11, 12, 13, 14], 0.004),
                    (OTHER, [21, 22, 23, 24], 0.006),
                ],
            )],
        ]
        .concat();

        let (supervised, events) = run("remainder", &script, FAR).await;

        assert_eq!(
            records(&events),
            [
                record(MODEL, SpendKind::Call, [1, 2, 0, 0, 21]),
                record(MODEL, SpendKind::SubagentRemainder, [10, 10, 13, 14, 3_979]),
                record(OTHER, SpendKind::SubagentRemainder, [21, 22, 23, 24, 6_000]),
            ]
        );
        assert_eq!(
            supervised.usage,
            record(MODEL, SpendKind::Call, [32, 34, 36, 38, 10_000]).usage
        );
    });
}

fn without_a_result_the_records_hold_what_the_lines_show() {
    within(async {
        let mut script = call("a", 2);
        script.extend(subagent_call("s1", OTHER, counts(1, 2, 3, 4)));
        script.extend(subagent_call("s2", "unknown", counts(1, 2, 3, 4)));
        // The main loop's last call is cut off before its `message_delta`.
        script.extend(call("b", 5));
        script.pop();
        script.push(line("!exit 1"));

        let (supervised, events) = run("no-result", &script, FAR).await;

        let records = records(&events);
        assert_eq!(
            records,
            [
                record(MODEL, SpendKind::Call, [1, 2, 0, 0, 21]),
                record(MODEL, SpendKind::Call, [1, 999, 0, 0, 9_991]),
                record(OTHER, SpendKind::SubagentRemainder, [1, 0, 2, 7, 86_402]),
                record("unknown", SpendKind::SubagentRemainder, [1, 0, 2, 7, 0]),
            ]
        );
        assert_eq!(
            supervised.usage,
            records
                .iter()
                .fold(Usage::default(), |sum, record| sum.plus(record.usage))
        );
        assert_eq!(
            others(&events),
            [ended(&supervised, ActivityOutcome::Failed)]
        );
        let Some(Feedback::AgentFailure { summary }) = &supervised.feedback else {
            panic!("{:?}", supervised.feedback);
        };
        assert_eq!(summary, "its output ended without a `result` line");
    });
}

fn a_result_that_the_judge_refuses_is_its_outcome() {
    within(async {
        let refused = success().replace("true}", "false}");
        let (supervised, events) = run("judged", &[refused], FAR).await;
        assert_eq!(
            others(&events),
            [ended(&supervised, ActivityOutcome::NeedsHuman)]
        );
    });
}

fn a_session_is_stopped_at_nine_tenths_of_its_turns_with_those_of_subagents() {
    within(async {
        let limits = Limits { turns: 10, ..FAR };
        let mut script: Vec<String> = ["a", "b", "c"].iter().flat_map(|id| call(id, 1)).collect();
        for id in ["s1", "s2", "s3", "s4", "s5"] {
            script.extend(subagent_call(id, MODEL, counts(1, 0, 0, 0)));
        }
        let below = [script.clone(), vec![success()]].concat();
        let (supervised, events) = run("turns-below", &below, limits).await;
        completed(&supervised, &events);

        for (at, reaching) in [call("d", 1), subagent_call("s6", MODEL, counts(1, 0, 0, 0))]
            .into_iter()
            .enumerate()
        {
            let reached = [script.clone(), reaching, vec![line("!hang")]].concat();
            let (supervised, events) = run(&format!("turns-{at}"), &reached, limits).await;
            stopped_at(&supervised, &events, Limit::Turns);
        }
    });
}

fn a_session_is_stopped_at_nine_tenths_of_its_spend() {
    within(async {
        // It is stopped at 90 millionths. The first call costs 81.
        let limits = Limits { usd: 0.0001, ..FAR };
        let first = call("a", 8);
        let cases = [
            ("main", call_of("b", MODEL, counts(8, 0, 0, 0), 0), false),
            ("main", call_of("b", MODEL, counts(9, 0, 0, 0), 0), true),
            // A subagent's output is no part of the figure (BUD-10), and nor
            // is its call on a model without a row.
            ("sub", subagent_call("s", OTHER, counts(4, 0, 0, 0)), false),
            ("sub", subagent_call("s", OTHER, counts(5, 0, 0, 0)), true),
            ("sub", subagent_call("s", "x", counts(50, 0, 0, 0)), false),
        ];
        for (at, (name, second, reached)) in cases.into_iter().enumerate() {
            let last = if reached { line("!hang") } else { success() };
            let script = [first.clone(), second, vec![last]].concat();
            let (supervised, events) = run(&format!("usd-{name}-{at}"), &script, limits).await;
            if reached {
                stopped_at(&supervised, &events, Limit::Spend);
            } else {
                completed(&supervised, &events);
            }
        }
    });
}

fn a_session_is_stopped_at_nine_tenths_of_its_wall_clock_from_its_start() {
    within(async {
        let limits = Limits {
            wall_clock: Duration::from_secs(1_000),
            ..FAR
        };
        let secs = Duration::from_secs;
        // One that writes without pause is stopped too.
        for last in ["!hang", "!flood"] {
            let script = [line(last)];
            let (supervised, events) =
                run_with("wall", &script, limits, BATCH_INTERVAL, secs(900)).await;
            stopped_at(&supervised, &events, Limit::WallClock);
        }
        let (supervised, events) = run_with(
            "wall-below",
            &[success()],
            limits,
            BATCH_INTERVAL,
            secs(880),
        )
        .await;
        completed(&supervised, &events);

        let limits = Limits {
            wall_clock: secs(1),
            ..FAR
        };
        let started = Instant::now();
        let (supervised, events) = run("wall-waits", &[line("!flood")], limits).await;
        stopped_at(&supervised, &events, Limit::WallClock);
        assert!(started.elapsed() >= Duration::from_millis(900));
    });
}

fn a_cap_of_the_cli_is_a_limit_that_was_reached() {
    within(async {
        for (subtype, limit) in [
            ("error_max_turns", Limit::Turns),
            ("error_max_budget_usd", Limit::Spend),
        ] {
            let (supervised, events) = run(subtype, &[result(subtype, 0.5, &[])], FAR).await;
            let reached = Event::LimitReached {
                activity: ACTIVITY,
                limit,
            };
            let end = ended(&supervised, ActivityOutcome::LimitReached);
            assert_eq!(others(&events), [reached, end]);
            assert_eq!(supervised.feedback, Some(Feedback::Limit(limit)));
            assert_eq!(supervised.usage.micro_usd, 500_000);
        }
    });
}

fn what_a_line_shows_of_the_plan_is_recorded_and_credits_in_use_stop_the_session() {
    within(async {
        let info = |status: &str, window: &str, credits: &str, in_use: bool| {
            json!({"type": "rate_limit_event", "rate_limit_info": {
                "status": status, "resetsAt": 1_795_615_200, "rateLimitType": window,
                "overageStatus": credits, "isUsingOverage": in_use,
                "unifiedWindows": {
                    "seven_day": {"utilization": 0.18, "resetsAt": 1_795_615_201},
                },
            }})
            .to_string()
        };
        for (status, window, credits, in_use, limit, refused) in [
            ("allowed", "seven_day", "rejected", false, None, true),
            (
                "allowed_warning",
                "seven_day",
                "allowed",
                false,
                None,
                false,
            ),
            (
                "allowed",
                "seven_day",
                "rejected",
                true,
                Some(Limit::UsageCredits),
                false,
            ),
            (
                "rejected",
                "overage",
                "allowed",
                false,
                Some(Limit::UsageCredits),
                false,
            ),
            (
                "rejected",
                "seven_day",
                "rejected",
                false,
                Some(Limit::PlanWindow),
                true,
            ),
        ] {
            let last = if limit.is_some() {
                line("!hang")
            } else {
                success()
            };
            let script = [info(status, window, credits, in_use), last];
            let (supervised, events) = run("plan", &script, FAR).await;

            let shown = RateLimit {
                status: Some(status.to_owned()),
                window: Some(window.to_owned()),
                resets_at: Some(1_795_615_200),
                windows: vec![PlanWindow {
                    name: "seven_day".to_owned(),
                    utilisation_millionths: Some(180_000),
                    resets_at: Some(1_795_615_201),
                }],
                credits: Some(credits.to_owned()),
                credits_in_use: in_use || window == "overage",
            };
            assert_eq!(shown.credits_refused(), refused);
            let recorded: Vec<_> = batches(&events)
                .into_iter()
                .flat_map(|batch| batch.rate_limits)
                .collect();
            assert_eq!(recorded, [shown]);
            match limit {
                Some(limit) => stopped_at(&supervised, &events, limit),
                None => completed(&supervised, &events),
            }
        }
    });
}

fn a_session_without_an_event_is_interrupted_at_the_idle_deadline() {
    within(async {
        let limits = Limits {
            idle: Duration::from_millis(600),
            ..FAR
        };
        // The deadline runs again once no tool call is outstanding.
        let answered = [tool_use("t", None, "ls"), tool_result("t"), line("!hang")];
        for script in [&[line("event"), line("!hang")][..], &answered] {
            let started = Instant::now();
            let (supervised, events) = run("idle", script, limits).await;
            stalled(&supervised, &events, Deadline::Idle);
            assert!(started.elapsed() >= limits.idle);
        }

        // Each event starts it anew, and it does not run during a tool call.
        let pause = line("!pause 350");
        let script = [
            line("event"),
            pause.clone(),
            line("event"),
            pause.clone(),
            tool_use("t", None, "ls"),
            pause.clone(),
            pause,
            tool_result("t"),
            success(),
        ];
        let (supervised, events) = run("not-idle", &script, limits).await;
        completed(&supervised, &events);
    });
}

fn a_tool_call_that_is_outstanding_too_long_interrupts_the_session() {
    within(async {
        let limits = Limits {
            tool_call: Duration::from_millis(600),
            ..FAR
        };
        // Events do not put it off, and nor does another call's result.
        let waiting = [
            tool_use("t1", None, "a"),
            tool_use("t2", None, "b"),
            tool_result("t2"),
        ];
        for last in ["!hang", "!flood"] {
            let script = [&waiting[..], &[line(last)]].concat();
            let started = Instant::now();
            let (supervised, events) = run("tool", &script, limits).await;
            stalled(&supervised, &events, Deadline::ToolCall);
            assert!(started.elapsed() >= limits.tool_call);
        }

        // A subagent has ended with the call that started it, and what it
        // left unanswered, and a subagent of its own, are not waited for.
        let script = [
            tool_use("t1", None, "agent"),
            tool_use("t2", Some("t1"), "agent"),
            tool_use("t3", Some("t2"), "ls"),
            tool_result("t1"),
            line("!pause 900"),
            success(),
        ];
        let (supervised, events) = run("tool-ended", &script, limits).await;
        completed(&supervised, &events);
    });
}

fn a_repeating_pattern_of_tool_calls_is_a_loop() {
    within(async {
        for period in 1..=3 {
            let script = [format!("!loop {period}")];
            let (supervised, events) = run("loop", &script, FAR).await;

            let Some(Feedback::Loop { note }) = supervised.feedback.clone() else {
                panic!("{:?}", supervised.feedback);
            };
            for step in 0..4 {
                let named = note.contains(&format!(r#"`Bash` {{"command":"step {step}"}}"#));
                assert_eq!(named, step < period, "{note}");
            }
            cut(
                &supervised,
                &events,
                Event::LoopDetected { activity: ACTIVITY },
                ActivityOutcome::Looped,
                Feedback::Loop { note },
            );
        }
    });
}

/// Tool calls with these commands, each with its result.
fn tool_calls(commands: impl IntoIterator<Item = String>) -> Vec<String> {
    commands
        .into_iter()
        .enumerate()
        .flat_map(|(at, command)| {
            let id = format!("toolu_{at}");
            // A block may stand on more than one line.
            let call = tool_use(&id, None, &command);
            [call.clone(), call, tool_result(&id)]
        })
        .collect()
}

fn tool_calls_that_do_not_repeat_for_ten_calls_are_no_loop() {
    within(async {
        let cases = [
            ("nine", tool_calls((0..9).map(|_| line("same")))),
            ("four", tool_calls((0..16).map(|at| format!("{}", at % 4)))),
        ];
        for (name, mut script) in cases {
            script.push(success());
            let (supervised, events) = run(name, &script, FAR).await;
            completed(&supervised, &events);
        }
    });
}

fn the_calls_of_a_subagent_do_not_hide_a_loop_of_the_main_loop() {
    within(async {
        let mut script = Vec::new();
        for (at, call) in tool_calls((0..10).map(|_| line("same")))
            .into_iter()
            .enumerate()
        {
            script.push(call);
            script.push(tool_use(
                &format!("s{at}"),
                Some("toolu_agent"),
                &at.to_string(),
            ));
        }
        script.push(line("!hang"));
        let (supervised, events) = run("loop-beside", &script, FAR).await;
        assert_eq!(supervised.outcome, ActivityOutcome::Looped);
        assert!(events.contains(&Event::LoopDetected { activity: ACTIVITY }));
    });
}

fn a_batch_holds_what_came_since_the_last_and_waits_for_its_interval() {
    within(async {
        let sizes = |events: &[Event]| -> Vec<usize> {
            batches(events).iter().map(|b| b.records.len()).collect()
        };
        assert_eq!(BATCH_INTERVAL, Duration::from_secs(5));
        let script = [call("a", 1), call("b", 1), call("c", 1), vec![success()]].concat();
        let (_, events) = run("batch", &script, FAR).await;
        // The last one, before the end, waits for nothing.
        assert_eq!(sizes(&events), [1, 2]);

        // A batch is handed over at its time, without an event.
        let pause = vec![line("!pause 900")];
        let script = [call("a", 1), call("b", 1), pause, vec![success()]].concat();
        let interval = Duration::from_millis(300);
        let (_, events) = run_with("batch-due", &script, FAR, interval, Duration::ZERO).await;
        assert_eq!(sizes(&events), [1, 1, 0]);
    });
}

fn the_limits_of_a_session_are_those_of_the_two_configurations() {
    let config = b"schema_version = 1\ndata_dir = \"/d\"\n[sandbox]\nlevel = \"process\"\n\
        [limits.session]\nturns = 7\nminutes = 2\nimplement_usd = 1.5\nreview_usd = 0.5\n\
        plan_usd = 0.25\n";
    let session = OperatorConfig::parse(config).unwrap().limits.session;
    let limits = limits_of(Stage::Implement, &session, &PolicyLimits::default()).unwrap();
    assert_eq!(
        limits,
        Limits {
            turns: 7,
            usd: 1.5,
            wall_clock: Duration::from_secs(120),
            idle: Duration::from_secs(300),
            tool_call: Duration::from_secs(1_800),
        }
    );
    // The CLI's own caps are the limits, without the headroom (AG-14).
    assert_eq!(limits.caps(), Caps { turns: 7, usd: 1.5 });
    // The reviewer's session has its own spend limit, and the rest (14).
    let review = limits_of(Stage::Review, &session, &PolicyLimits::default()).unwrap();
    assert_eq!(review, Limits { usd: 0.5, ..limits });
    // And so has the planner's (14, BUD-11).
    let plan = limits_of(Stage::Plan, &session, &PolicyLimits::default()).unwrap();
    assert_eq!(
        plan,
        Limits {
            usd: 0.25,
            ..limits
        }
    );
}

/// The limits of a session are taken by its stage (section 14): no stage but
/// `plan`, `implement` and `review` has a spend limit of the operator
/// configuration yet, so this build starts the session of none.
fn a_stage_without_a_spend_limit_has_no_session_limits() {
    let config = b"schema_version = 1\ndata_dir = \"/d\"\n[sandbox]\nlevel = \"process\"\n";
    let session = OperatorConfig::parse(config).unwrap().limits.session;
    for stage in [Stage::AuthorTests, Stage::Verify] {
        assert_eq!(
            limits_of(stage, &session, &PolicyLimits::default()),
            None,
            "{stage:?}"
        );
    }
}

fn a_session_that_was_stopped_keeps_its_outcome_and_the_totals_of_its_result() {
    within(async {
        let limits = Limits { turns: 1, ..FAR };
        let totals = [(MODEL, [1, 2, 3, 4], 0.25)];
        let script = [
            call("a", 1),
            vec![line("!interrupt"), result("success", 0.25, &totals)],
        ]
        .concat();
        let (supervised, events) = run("stopped-result", &script, limits).await;
        stopped_at(&supervised, &events, Limit::Turns);
        assert_eq!(
            supervised.usage,
            record(MODEL, SpendKind::Call, [1, 2, 3, 4, 250_000]).usage
        );
    });
}

fn a_time_that_cannot_be_reckoned_is_never_reached() {
    within(async {
        let limits = Limits {
            wall_clock: Duration::MAX,
            idle: Duration::MAX,
            tool_call: Duration::MAX,
            ..FAR
        };
        let script = [tool_use("t", None, "ls"), tool_result("t"), success()];
        let (supervised, events) = run("never", &script, limits).await;
        completed(&supervised, &events);
    });
}

fn the_note_of_a_loop_cuts_long_arguments() {
    within(async {
        // With `{"command":"` and `"}` around it, 200 characters and 201.
        for (length, cut_off) in [(186, false), (187, true)] {
            let command = "é".repeat(length);
            let mut script = tool_calls((0..10).map(|_| command.clone()));
            script.push(line("!hang"));
            let (supervised, _) = run("loop-long", &script, FAR).await;
            let Some(Feedback::Loop { note }) = supervised.feedback else {
                panic!("{:?}", supervised.feedback);
            };
            assert_eq!(note.ends_with('…'), cut_off, "{note}");
            assert_eq!(note.ends_with("\"}"), !cut_off, "{note}");
        }
    });
}

fn a_line_of_the_cli_that_stands_for_no_call_is_no_turn_and_no_record() {
    within(async {
        // An API error, as P-22 recorded one.
        let limits = Limits { turns: 1, ..FAR };
        let synthetic = |parent| {
            let usage = counts(0, 0, 0, 0);
            assistant("uuid", "<synthetic>", parent, text(), usage)
        };
        let failure = result("success", 0.0, &[]).replace("false", "true");
        let script = [synthetic(None), synthetic(Some("toolu_agent")), failure];
        let (supervised, events) = run("synthetic", &script, limits).await;
        assert_eq!(records(&events), []);
        assert_eq!(
            others(&events),
            [ended(&supervised, ActivityOutcome::Failed)]
        );
    });
}

fn the_headroom_of_a_limit_of_turns_is_never_less_than_a_tenth() {
    within(async {
        for (turns, stops_at) in [(1, 1), (2, 1), (15, 13)] {
            let limits = Limits { turns, ..FAR };
            let calls = |count: u32| -> Vec<String> {
                (0..count).flat_map(|id| call(&id.to_string(), 1)).collect()
            };
            let below = [calls(stops_at - 1), vec![success()]].concat();
            let (supervised, events) = run("headroom-below", &below, limits).await;
            completed(&supervised, &events);
            let reached = [calls(stops_at), vec![line("!hang")]].concat();
            let (supervised, events) = run("headroom", &reached, limits).await;
            stopped_at(&supervised, &events, Limit::Turns);
        }
    });
}

fn a_limit_of_the_plan_that_is_shown_after_a_result_takes_the_place_of_a_failure() {
    within(async {
        for (in_use, limit) in [(true, Limit::UsageCredits), (false, Limit::PlanWindow)] {
            let shown = json!({"type": "rate_limit_event", "rate_limit_info": {
                "status": "rejected", "isUsingOverage": in_use,
            }})
            .to_string();
            let failure = result("error_during_execution", 0.0, &[]);
            let script = [failure, line("!interrupt"), shown.clone(), line("!exit 1")];
            let (supervised, events) = run("plan-late", &script, FAR).await;
            let reached = Event::LimitReached {
                activity: ACTIVITY,
                limit,
            };
            let end = ended(&supervised, ActivityOutcome::LimitReached);
            assert_eq!(others(&events), [reached, end]);
            assert_eq!(supervised.feedback, Some(Feedback::Limit(limit)));

            // A session that has completed keeps its result.
            let script = [success(), line("!interrupt"), shown, line("!exit 0")];
            let (supervised, events) = run("plan-completed", &script, FAR).await;
            completed(&supervised, &events);
            assert_eq!(batches(&events).pop().unwrap().rate_limits.len(), 1);
        }
    });
}

/// 8.3, BUD-9: in the daemon, a line whose `status` is `rejected` is the
/// report of the plan's limit. The session is interrupted, with no limit
/// reached and no feedback, and the pause takes the report with its reset
/// time and the `rate_limit_info` as it was read; every session that shares
/// the pause is to be interrupted from then. The `allowed` line that every
/// session emits is no report.
fn a_rejection_in_the_daemon_interrupts_the_session_and_reports_the_reset_time() {
    within(async {
        let info = json!({
            "status": "rejected", "resetsAt": 1_795_615_200, "rateLimitType": "five_hour",
            "overageStatus": "rejected", "isUsingOverage": false, "unknown": [1],
        });
        let shown = json!({"type": "rate_limit_event", "rate_limit_info": info}).to_string();
        let plan = PlanLimit::default();
        assert!(!plan.is_met());
        let (supervised, events) =
            run_in_daemon("plan-rejected", &[shown, line("!hang")], &plan).await;
        interrupted(&supervised, &events);
        assert!(plan.is_met());
        assert_eq!(
            plan.take(),
            [Rejection {
                activity: ACTIVITY,
                resets_at: Some(1_795_615_200),
                info,
            }]
        );
        assert!(plan.take().is_empty());

        let allowed = json!({"type": "rate_limit_event", "rate_limit_info": {
            "status": "allowed", "resetsAt": 1_795_615_200, "rateLimitType": "five_hour",
            "overageStatus": "rejected", "isUsingOverage": false,
        }})
        .to_string();
        let plan = PlanLimit::default();
        let (supervised, events) =
            run_in_daemon("plan-allowed", &[allowed, success()], &plan).await;
        completed(&supervised, &events);
        assert!(!plan.is_met() && plan.take().is_empty());
    });
}

/// 8.3, AG-12: a session that runs while another meets the plan's limit is
/// interrupted through the stop sequence, as is one that starts while the
/// pause holds; neither reports anything. Once the pause is lifted, a session
/// runs again.
fn the_pause_interrupts_every_session_that_shares_it() {
    within(async {
        let plan = PlanLimit::default();
        let stop = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            plan.hold();
        };
        let hangs = [line("!hang")];
        let ((supervised, events), ()) =
            tokio::join!(run_in_daemon("plan-other", &hangs, &plan), stop);
        interrupted(&supervised, &events);
        assert!(plan.take().is_empty());

        let (supervised, events) = run_in_daemon("plan-held", &[success()], &plan).await;
        interrupted(&supervised, &events);

        // No session starts while the pause holds, nor after a shutdown.
        let shutdown = tokio_util::sync::CancellationToken::new();
        assert!(interrupts(&shutdown, Some(&plan)));
        assert!(!interrupts(&shutdown, None));

        assert!(plan.lift());
        assert!(!plan.lift(), "lifted once");
        assert!(!interrupts(&shutdown, Some(&plan)));
        shutdown.cancel();
        assert!(interrupts(&shutdown, Some(&plan)));
        let (supervised, events) = run_in_daemon("plan-lifted", &[success()], &plan).await;
        completed(&supervised, &events);
    });
}

/// BUD-8, D-14: in the daemon, usage credits switched on stop the session as
/// a limit, whether they are in use or not, and so does a line that does not
/// say that they are refused. Credits in use come before a rejection, and a
/// rejection comes before credits that are switched on and not in use.
fn credits_switched_on_stop_a_session_of_the_daemon() {
    within(async {
        let shown = |info: Value| json!({"type": "rate_limit_event", "rate_limit_info": info});
        for (info, limit) in [
            (
                json!({"status": "allowed", "overageStatus": "allowed", "isUsingOverage": false}),
                Some(Limit::CreditsOn),
            ),
            (json!({"status": "allowed"}), Some(Limit::CreditsOn)),
            (
                json!({"status": "rejected", "overageStatus": "allowed", "isUsingOverage": true}),
                Some(Limit::UsageCredits),
            ),
            (
                json!({"status": "rejected", "overageStatus": "allowed", "isUsingOverage": false}),
                None,
            ),
        ] {
            let plan = PlanLimit::default();
            let script = [shown(info).to_string(), line("!hang")];
            let (supervised, events) = run_in_daemon("plan-credits", &script, &plan).await;
            match limit {
                Some(limit) => {
                    stopped_at(&supervised, &events, limit);
                    assert!(!plan.is_met());
                }
                None => {
                    interrupted(&supervised, &events);
                    assert_eq!(plan.take().len(), 1);
                }
            }
        }
    });
}

/// BUD-9, 8.3: in the daemon, a rejection after the `result` of a session
/// that failed is the report of the pause as well, and the session is
/// interrupted, not failed.
fn a_rejection_after_a_failed_result_reports_the_pause_in_the_daemon() {
    within(async {
        let shown = json!({"type": "rate_limit_event", "rate_limit_info": {
            "status": "rejected", "overageStatus": "rejected", "isUsingOverage": false,
        }})
        .to_string();
        let failure = result("error_during_execution", 0.0, &[]);
        let script = [failure, line("!interrupt"), shown, line("!exit 1")];
        let plan = PlanLimit::default();
        let (supervised, events) = run_in_daemon("plan-late-daemon", &script, &plan).await;
        interrupted(&supervised, &events);
        let reports = plan.take();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].resets_at, None);

        // BUD-9: a session that has completed keeps its result, and the
        // rejection after it starts no pause.
        let shown = json!({"type": "rate_limit_event", "rate_limit_info": {
            "status": "rejected", "overageStatus": "rejected", "isUsingOverage": false,
        }})
        .to_string();
        let script = [success(), line("!interrupt"), shown, line("!exit 0")];
        let plan = PlanLimit::default();
        let (supervised, events) = run_in_daemon("plan-late-completed", &script, &plan).await;
        completed(&supervised, &events);
        assert!(!plan.is_met() && plan.take().is_empty());
    });
}

fn a_loop_of_one_subagent_is_found_and_two_subagents_make_none() {
    within(async {
        let script = |parents: [&str; 2]| -> Vec<String> {
            (0..10)
                .flat_map(|at| {
                    let id = format!("s{at}");
                    let call = tool_use(&id, Some(parents[at % 2]), "same");
                    [call, tool_result(&id)]
                })
                .collect()
        };
        let one = [script(["a", "a"]), vec![line("!hang")]].concat();
        let (supervised, _) = run("loop-subagent", &one, FAR).await;
        assert_eq!(supervised.outcome, ActivityOutcome::Looped);

        let two = [script(["a", "b"]), vec![success()]].concat();
        let (supervised, events) = run("loop-subagents", &two, FAR).await;
        completed(&supervised, &events);
    });
}

fn an_error_of_the_host_hands_over_the_usage_and_no_end() {
    within(async {
        let script = [call("a", 1), vec![success()]].concat();
        let now = Duration::ZERO;
        let (supervised, events) = supervise(
            "host",
            &script,
            FAR,
            BATCH_INTERVAL,
            now,
            ("no pid\n", None),
        )
        .await;
        assert!(matches!(supervised, Err(Error::Sandbox(_))));
        assert_eq!(records(&events).len(), 1);
        assert_eq!(batches(&events).len(), events.len());
    });
}

const TESTS: &[(&str, fn())] = &[
    (
        "each_call_of_the_main_loop_is_one_record_priced_by_the_row_of_its_model",
        each_call_of_the_main_loop_is_one_record_priced_by_the_row_of_its_model,
    ),
    (
        "a_session_leaves_one_remainder_for_each_model_of_its_subagents",
        a_session_leaves_one_remainder_for_each_model_of_its_subagents,
    ),
    (
        "without_a_result_the_records_hold_what_the_lines_show",
        without_a_result_the_records_hold_what_the_lines_show,
    ),
    (
        "a_result_that_the_judge_refuses_is_its_outcome",
        a_result_that_the_judge_refuses_is_its_outcome,
    ),
    (
        "a_session_is_stopped_at_nine_tenths_of_its_turns_with_those_of_subagents",
        a_session_is_stopped_at_nine_tenths_of_its_turns_with_those_of_subagents,
    ),
    (
        "a_session_is_stopped_at_nine_tenths_of_its_spend",
        a_session_is_stopped_at_nine_tenths_of_its_spend,
    ),
    (
        "a_session_is_stopped_at_nine_tenths_of_its_wall_clock_from_its_start",
        a_session_is_stopped_at_nine_tenths_of_its_wall_clock_from_its_start,
    ),
    (
        "a_cap_of_the_cli_is_a_limit_that_was_reached",
        a_cap_of_the_cli_is_a_limit_that_was_reached,
    ),
    (
        "what_a_line_shows_of_the_plan_is_recorded_and_credits_in_use_stop_the_session",
        what_a_line_shows_of_the_plan_is_recorded_and_credits_in_use_stop_the_session,
    ),
    (
        "a_session_without_an_event_is_interrupted_at_the_idle_deadline",
        a_session_without_an_event_is_interrupted_at_the_idle_deadline,
    ),
    (
        "a_tool_call_that_is_outstanding_too_long_interrupts_the_session",
        a_tool_call_that_is_outstanding_too_long_interrupts_the_session,
    ),
    (
        "a_repeating_pattern_of_tool_calls_is_a_loop",
        a_repeating_pattern_of_tool_calls_is_a_loop,
    ),
    (
        "tool_calls_that_do_not_repeat_for_ten_calls_are_no_loop",
        tool_calls_that_do_not_repeat_for_ten_calls_are_no_loop,
    ),
    (
        "the_calls_of_a_subagent_do_not_hide_a_loop_of_the_main_loop",
        the_calls_of_a_subagent_do_not_hide_a_loop_of_the_main_loop,
    ),
    (
        "a_batch_holds_what_came_since_the_last_and_waits_for_its_interval",
        a_batch_holds_what_came_since_the_last_and_waits_for_its_interval,
    ),
    (
        "the_limits_of_a_session_are_those_of_the_two_configurations",
        the_limits_of_a_session_are_those_of_the_two_configurations,
    ),
    (
        "a_stage_without_a_spend_limit_has_no_session_limits",
        a_stage_without_a_spend_limit_has_no_session_limits,
    ),
    (
        "a_session_that_was_stopped_keeps_its_outcome_and_the_totals_of_its_result",
        a_session_that_was_stopped_keeps_its_outcome_and_the_totals_of_its_result,
    ),
    (
        "a_time_that_cannot_be_reckoned_is_never_reached",
        a_time_that_cannot_be_reckoned_is_never_reached,
    ),
    (
        "the_note_of_a_loop_cuts_long_arguments",
        the_note_of_a_loop_cuts_long_arguments,
    ),
    (
        "a_line_of_the_cli_that_stands_for_no_call_is_no_turn_and_no_record",
        a_line_of_the_cli_that_stands_for_no_call_is_no_turn_and_no_record,
    ),
    (
        "the_headroom_of_a_limit_of_turns_is_never_less_than_a_tenth",
        the_headroom_of_a_limit_of_turns_is_never_less_than_a_tenth,
    ),
    (
        "a_limit_of_the_plan_that_is_shown_after_a_result_takes_the_place_of_a_failure",
        a_limit_of_the_plan_that_is_shown_after_a_result_takes_the_place_of_a_failure,
    ),
    (
        "a_loop_of_one_subagent_is_found_and_two_subagents_make_none",
        a_loop_of_one_subagent_is_found_and_two_subagents_make_none,
    ),
    (
        "a_rejection_in_the_daemon_interrupts_the_session_and_reports_the_reset_time",
        a_rejection_in_the_daemon_interrupts_the_session_and_reports_the_reset_time,
    ),
    (
        "the_pause_interrupts_every_session_that_shares_it",
        the_pause_interrupts_every_session_that_shares_it,
    ),
    (
        "credits_switched_on_stop_a_session_of_the_daemon",
        credits_switched_on_stop_a_session_of_the_daemon,
    ),
    (
        "a_rejection_after_a_failed_result_reports_the_pause_in_the_daemon",
        a_rejection_after_a_failed_result_reports_the_pause_in_the_daemon,
    ),
    (
        "an_error_of_the_host_hands_over_the_usage_and_no_end",
        an_error_of_the_host_hands_over_the_usage_and_no_end,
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
