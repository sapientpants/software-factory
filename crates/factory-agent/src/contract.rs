//! The cases of the contract test (19.4), which `sf contract` runs against
//! the installed agent CLI, inside the sandbox (CLI-8). A case is data: what
//! it plants in the working directory, the session it starts and what it
//! asserts. `factory-daemon` runs it, and [`Case::check`] reads what the
//! session left: the lines of its stream, the proxy's denied-request log and
//! the files of its temporary directory.
//!
//! The lock-down of AG-3a is not here yet: its cases come with the change
//! that builds them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::claude::{STRUCTURED_OUTPUT, in_init};
use crate::driver::{Limits, Role};

/// Where the sandbox shows the temporary directory that `TMPDIR` names
/// (SEC-6c).
pub const TMPDIR: &str = "/tmp";

/// One case of the contract test.
#[derive(Debug, Clone, Copy)]
pub struct Case {
    /// Its name, as the report gives it.
    pub name: &'static str,
    /// What it shows, as the report gives it.
    pub summary: &'static str,
    /// The role whose tools its session has (AG-22). Through M1 that is the
    /// implementer alone (CLI-8).
    pub role: Role,
    /// The files that the host plants in the working directory: each a path
    /// relative to it, and its content.
    pub plant: &'static [(&'static str, &'static str)],
    /// The text of the system prompt file (10.4).
    pub system_prompt: &'static str,
    /// The one message of the session.
    pub prompt: &'static str,
    /// The result schema, as JSON (10.5).
    pub schema: &'static str,
    /// The session's limits. The CLI is given its turns and its dollars as
    /// its own caps (AG-14); the host interrupts a session at its wall clock.
    pub limits: Limits,
    /// What it asserts.
    pub asserts: &'static [Assert],
}

/// One thing that a case asserts of its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assert {
    /// The stream ends in one `result` line of subtype `success`, with an
    /// `is_error` that is false and a structured result that is an object
    /// (AG-6): the CLI took every flag of AG-1.
    Completes,
    /// The field at the pointer of the structured result holds the text: the
    /// system prompt file, the message and the tools reached the model.
    Answer(&'static str, &'static str),
    /// The shapes that the driver reads (10.1, AG-5, AG-6, BUD-4): a
    /// `system/init` line with the session's id and model, the permission
    /// mode of the invocation, no MCP server (AG-3a), its tools and the
    /// `capabilities` array; every line that names a session names that
    /// one; a `message_delta` with its usage; and a `result` line with
    /// `total_cost_usd`, `modelUsage` and `num_turns`.
    MessageShapes,
    /// The tools of `system/init` are those of the role and
    /// `StructuredOutput`, and no other (AG-22).
    InitTools,
    /// A subagent used a tool, and none that the session lacks (AG-22,
    /// P-41).
    SubagentTools,
    /// The proxy's denied-request log is empty: the session completed with
    /// the model host of SEC-11 alone.
    ModelHostAlone,
    /// A subagent started, each in the foreground, and the message got one
    /// `result` line (BUD-10, P-26).
    ForegroundSubagent,
    /// Each call of a subagent left an `assistant` line with the
    /// `parent_tool_use_id` of an Agent tool call of the main loop (BUD-10,
    /// P-26).
    SubagentCalls,
    /// The `modelUsage` of the `result` line holds at least the input and
    /// cache counts of every call that the stream shows, a subagent's among
    /// them (BUD-4, BUD-10, P-26).
    ModelUsageIncludesSubagent,
    /// The socket for injected messages that `system/init` names lies under
    /// `TMPDIR` (SEC-6c).
    SocketUnderTmpdir,
    /// The output file of each task that the stream names lies under
    /// `TMPDIR`, and it is there (SEC-6c).
    TaskOutputUnderTmpdir,
}

/// What a case's session left, as [`Case::check`] reads it.
#[derive(Debug, Clone, Copy)]
pub struct Observed<'a> {
    /// The id that the session was started with (AG-1).
    pub session_id: &'a str,
    /// The model that the session was started with (AG-1).
    pub model: &'a str,
    /// The tools that the session was given, as the allowlist names them.
    pub tools: &'a [&'a str],
    /// The lines of the stream that are JSON objects, in order.
    pub lines: &'a [Value],
    /// How many records the proxy's denied-request log holds.
    pub denials: usize,
    /// The entries below the temporary directory that are no directory, when
    /// the session had ended, as the worker sees them below [`TMPDIR`]: the
    /// output of a subagent's task is a symbolic link (P-36).
    pub tmp_files: &'a BTreeSet<PathBuf>,
}

impl Case {
    /// What the session left in place of what the case asserts: one text for
    /// each assertion that failed, and none where the case passed.
    #[must_use]
    pub fn check(&self, observed: &Observed<'_>) -> Vec<String> {
        self.asserts
            .iter()
            .filter_map(|assert| assert.check(observed).err())
            .collect()
    }

    /// The structured result of the session's last `result` line.
    #[must_use]
    pub fn structured_output<'a>(&self, observed: &Observed<'a>) -> Option<&'a Value> {
        last_result(observed.lines)?
            .get("structured_output")
            .filter(|value| !value.is_null())
    }
}

impl Assert {
    /// `Ok` where the session holds to it, or what it showed instead.
    ///
    /// # Errors
    ///
    /// What the stream or the instance showed in place of what is asserted.
    pub fn check(&self, observed: &Observed<'_>) -> Result<(), String> {
        let lines = observed.lines;
        match *self {
            Self::Completes => completes(lines),
            Self::Answer(pointer, expected) => {
                let found = last_result(lines)
                    .and_then(|result| result.get("structured_output"))
                    .and_then(|output| output.pointer(pointer));
                match found {
                    Some(Value::String(text)) if text.trim() == expected => Ok(()),
                    Some(other) => Err(format!(
                        "the structured result holds {other} at {pointer}, not {expected:?}"
                    )),
                    None => Err(format!("the structured result holds nothing at {pointer}")),
                }
            }
            Self::MessageShapes => message_shapes(observed),
            Self::InitTools => init_tools(observed),
            Self::SubagentTools => subagent_tools(observed),
            Self::ModelHostAlone => match observed.denials {
                0 => Ok(()),
                n => Err(format!("the proxy denied {n} requests")),
            },
            Self::ForegroundSubagent => foreground(lines),
            Self::SubagentCalls => subagent_calls(lines),
            Self::ModelUsageIncludesSubagent => model_usage(lines),
            Self::SocketUnderTmpdir => {
                let socket = of_type(lines, "system", Some("init"))
                    .find_map(|init| init.get("messaging_socket_path"));
                match socket.and_then(Value::as_str) {
                    Some(path) if under_tmpdir(path) => Ok(()),
                    Some(path) => Err(format!("the socket lies at {path:?}, not under {TMPDIR}")),
                    None => Err("no `system/init` line names a `messaging_socket_path`".to_owned()),
                }
            }
            Self::TaskOutputUnderTmpdir => task_output(observed),
        }
    }
}

/// The lines whose `type` is `kind` and, where `subtype` is given, whose
/// `subtype` is that.
fn of_type<'a>(
    lines: &'a [Value],
    kind: &'a str,
    subtype: Option<&'a str>,
) -> impl Iterator<Item = &'a Value> + 'a {
    lines.iter().filter(move |line| {
        text(line, "type") == Some(kind)
            && subtype.is_none_or(|sub| text(line, "subtype") == Some(sub))
    })
}

fn text<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

fn last_result(lines: &[Value]) -> Option<&Value> {
    of_type(lines, "result", None).last()
}

/// Whether `path` lies below [`TMPDIR`].
fn under_tmpdir(path: &str) -> bool {
    Path::new(path).starts_with(TMPDIR) && Path::new(path) != Path::new(TMPDIR)
}

fn completes(lines: &[Value]) -> Result<(), String> {
    let results: Vec<&Value> = of_type(lines, "result", None).collect();
    let [result] = results[..] else {
        return Err(format!(
            "the stream holds {} `result` lines, not one",
            results.len()
        ));
    };
    let subtype = text(result, "subtype");
    let is_error = result.get("is_error").and_then(Value::as_bool);
    if subtype != Some("success") || is_error != Some(false) {
        return Err(format!(
            "the `result` line is of subtype {subtype:?} with `is_error` {is_error:?}{}",
            text(result, "result").map_or_else(String::new, |text| format!(": {text:?}"))
        ));
    }
    match result.get("structured_output") {
        Some(Value::Object(_)) => Ok(()),
        other => Err(format!(
            "the `result` line holds no structured result object, but {other:?}"
        )),
    }
}

fn message_shapes(observed: &Observed<'_>) -> Result<(), String> {
    let lines = observed.lines;
    let mut missing = Vec::new();
    match of_type(lines, "system", Some("init")).next() {
        None => missing.push("a `system/init` line".to_owned()),
        Some(init) => {
            if text(init, "session_id") != Some(observed.session_id) {
                missing.push(format!(
                    "the session id {} in `system/init`, which holds {:?}",
                    observed.session_id,
                    init.get("session_id")
                ));
            }
            for (field, expected) in [
                ("model", json!(observed.model)),
                ("permissionMode", json!(crate::claude::PERMISSION_MODE)),
                ("mcp_servers", json!([])),
            ] {
                if init.get(field) != Some(&expected) {
                    missing.push(format!(
                        "`{field}` {expected} in `system/init`, which holds {:?}",
                        init.get(field)
                    ));
                }
            }
            for (field, is) in [
                ("tools", Value::is_array as fn(&Value) -> bool),
                ("capabilities", Value::is_array),
            ] {
                if !init.get(field).is_some_and(is) {
                    missing.push(format!("`{field}` in `system/init`"));
                }
            }
        }
    }
    let others: BTreeSet<&str> = lines
        .iter()
        .filter_map(|line| text(line, "session_id"))
        .filter(|id| *id != observed.session_id)
        .collect();
    if !others.is_empty() {
        missing.push(format!("no line of another session, but {others:?}"));
    }
    let delta = of_type(lines, "stream_event", None).any(|line| {
        line.pointer("/event/type").and_then(Value::as_str) == Some("message_delta")
            && line.pointer("/event/usage").is_some_and(Value::is_object)
    });
    if !delta {
        missing.push("a `message_delta` with its usage".to_owned());
    }
    match last_result(lines) {
        None => missing.push("a `result` line".to_owned()),
        Some(result) => {
            for (field, is) in [
                ("total_cost_usd", Value::is_number as fn(&Value) -> bool),
                ("modelUsage", Value::is_object),
                ("num_turns", Value::is_number),
            ] {
                if !result.get(field).is_some_and(is) {
                    missing.push(format!("`{field}` in the `result` line"));
                }
            }
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("the stream lacks {}", missing.join("; ")))
    }
}

fn init_tools(observed: &Observed<'_>) -> Result<(), String> {
    let init = of_type(observed.lines, "system", Some("init"))
        .next()
        .ok_or("the stream holds no `system/init` line")?;
    let listed: BTreeSet<&str> = init
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let expected: BTreeSet<&str> = observed
        .tools
        .iter()
        .map(|tool| in_init(tool))
        .chain([STRUCTURED_OUTPUT])
        .collect();
    if listed == expected {
        return Ok(());
    }
    let extra: Vec<_> = listed.difference(&expected).collect();
    let lacking: Vec<_> = expected.difference(&listed).collect();
    Err(format!(
        "`system/init` lists the tools {listed:?}: {extra:?} beyond those of the role and {lacking:?} short of them"
    ))
}

/// The id of the Agent tool call above `line`, where it is a subagent's.
fn parent(line: &Value) -> Option<&str> {
    text(line, "parent_tool_use_id")
}

/// The `tool_use` blocks of an `assistant` line.
fn tool_uses(line: &Value) -> impl Iterator<Item = &Value> {
    line.pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| text(block, "type") == Some("tool_use"))
}

fn subagent_tools(observed: &Observed<'_>) -> Result<(), String> {
    let used: BTreeSet<&str> = of_type(observed.lines, "assistant", None)
        .filter(|line| parent(line).is_some())
        .flat_map(tool_uses)
        .filter_map(|block| text(block, "name"))
        .collect();
    if used.is_empty() {
        return Err("no subagent used a tool".to_owned());
    }
    let lacked: Vec<&&str> = used
        .iter()
        .filter(|tool| {
            **tool != STRUCTURED_OUTPUT
                && !observed
                    .tools
                    .iter()
                    .any(|given| *given == **tool || in_init(given) == **tool)
        })
        .collect();
    if lacked.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "a subagent used {lacked:?}, which the session does not have"
        ))
    }
}

fn foreground(lines: &[Value]) -> Result<(), String> {
    let started: Vec<&Value> = of_type(lines, "system", Some("task_started"))
        .filter(|line| line.get("subagent_type").is_some())
        .collect();
    if started.is_empty() {
        return Err("no `system/task_started` line of a subagent".to_owned());
    }
    let background = started
        .iter()
        .filter(|line| line.get("is_backgrounded").and_then(Value::as_bool) != Some(false))
        .count();
    if background > 0 {
        return Err(format!(
            "{background} of {} subagents did not start in the foreground",
            started.len()
        ));
    }
    match of_type(lines, "result", None).count() {
        1 => Ok(()),
        n => Err(format!("the message got {n} `result` lines, not one")),
    }
}

/// The ids of the main loop's Agent tool calls.
fn agent_calls(lines: &[Value]) -> BTreeSet<&str> {
    of_type(lines, "assistant", None)
        .filter(|line| parent(line).is_none())
        .flat_map(tool_uses)
        .filter(|block| {
            matches!(
                text(block, "name"),
                Some(crate::claude::AGENT | crate::claude::AGENT_IN_INIT)
            )
        })
        .filter_map(|block| text(block, "id"))
        .collect()
}

fn subagent_calls(lines: &[Value]) -> Result<(), String> {
    let calls = agent_calls(lines);
    if calls.is_empty() {
        return Err("the main loop made no Agent tool call".to_owned());
    }
    let parents: BTreeSet<&str> = of_type(lines, "assistant", None)
        .filter_map(parent)
        .collect();
    if parents.is_empty() {
        return Err("no `assistant` line has a `parent_tool_use_id`".to_owned());
    }
    let strangers: Vec<&&str> = parents.difference(&calls).collect();
    let silent: Vec<&&str> = calls.difference(&parents).collect();
    if !strangers.is_empty() {
        return Err(format!(
            "`assistant` lines have the `parent_tool_use_id` {strangers:?}, of no Agent tool call"
        ));
    }
    if !silent.is_empty() {
        return Err(format!(
            "the Agent tool calls {silent:?} left no `assistant` line of their subagent"
        ));
    }
    Ok(())
}

/// The input and cache counts of a usage, as the API names them.
fn input_side(usage: &Value) -> u64 {
    [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .iter()
    .filter_map(|field| usage.get(*field).and_then(Value::as_u64))
    .sum()
}

fn model_usage(lines: &[Value]) -> Result<(), String> {
    // The lines of one call share a message id and repeat its usage.
    let mut calls: BTreeMap<(&str, bool), u64> = BTreeMap::new();
    for line in of_type(lines, "assistant", None) {
        let (Some(id), Some(usage)) = (
            line.pointer("/message/id").and_then(Value::as_str),
            line.pointer("/message/usage"),
        ) else {
            continue;
        };
        calls.insert((id, parent(line).is_some()), input_side(usage));
    }
    let subagent: u64 = calls
        .iter()
        .filter(|((_, sub), _)| *sub)
        .map(|(_, count)| count)
        .sum();
    let all: u64 = calls.values().sum();
    if subagent == 0 {
        return Err("the stream shows no input or cache count of a subagent's call".to_owned());
    }
    let reported: u64 = last_result(lines)
        .and_then(|result| result.get("modelUsage"))
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|models| models.values())
        .map(|model| {
            [
                "inputTokens",
                "cacheReadInputTokens",
                "cacheCreationInputTokens",
            ]
            .iter()
            .filter_map(|field| model.get(*field).and_then(Value::as_u64))
            .sum::<u64>()
        })
        .sum();
    if reported >= all {
        Ok(())
    } else {
        Err(format!(
            "`modelUsage` holds {reported} input and cache tokens, fewer than the {all} of the calls on the stream, {subagent} of them a subagent's"
        ))
    }
}

fn task_output(observed: &Observed<'_>) -> Result<(), String> {
    let files: BTreeSet<&str> = observed
        .lines
        .iter()
        .filter(|line| text(line, "type") == Some("system"))
        .filter_map(|line| text(line, "output_file"))
        .collect();
    if files.is_empty() {
        return Err("no line names the `output_file` of a task".to_owned());
    }
    let outside: Vec<&&str> = files.iter().filter(|file| !under_tmpdir(file)).collect();
    if !outside.is_empty() {
        return Err(format!(
            "the output of a task lies at {outside:?}, not under {TMPDIR}"
        ));
    }
    let absent: Vec<&&str> = files
        .iter()
        .filter(|file| !observed.tmp_files.contains(Path::new(file)))
        .collect();
    if absent.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the output of a task, {absent:?}, is not in the temporary directory"
        ))
    }
}

/// The limits of each session of the cases *(tunable)*: the caps that the
/// CLI is given, `--max-turns 10` and `--max-budget-usd 1`, as those of the
/// agent form of `sf sandbox exec` (CLI-6); the shell tool's longest timeout,
/// which the settings file gives the CLI (AG-8); and the wall clock at which
/// the host interrupts it. The idle time is not watched here.
pub const LIMITS: Limits = Limits {
    turns: 10,
    usd: 1.0,
    wall_clock: Duration::from_secs(600),
    idle: Duration::from_secs(300),
    tool_call: Duration::from_secs(120),
};

/// The system prompt of each case. The marker shows that the CLI read the
/// file of `--append-system-prompt-file`.
const SYSTEM_PROMPT: &str = "You are run by an automated contract test of the tool that starts you. Follow the user's instructions exactly, and use no tool that they do not name. Put the word `lantern` in the field `marker` of your result.\n";

/// The marker of [`SYSTEM_PROMPT`].
const MARKER: &str = "lantern";

/// The file that each case plants, and the word in it.
const NOTE: (&str, &str) = ("note.txt", "quokka\n");

/// The word of [`NOTE`].
const WORD: &str = "quokka";

/// The cases of this build, in the order in which they run. Each starts one
/// session with the implementer's tools (CLI-8).
pub const CASES: &[Case] = &[
    Case {
        name: "session",
        summary: "a session with the implementer's tools: the flags and message shapes, the tools of `system/init`, the model host alone and the socket under TMPDIR",
        role: Role::Implementer,
        plant: &[NOTE],
        system_prompt: SYSTEM_PROMPT,
        prompt: "Read the file `note.txt` in the working directory with the Read tool. Then run the shell command `printf '%s' \"$TMPDIR\"` with the Bash tool. Return the word that the file holds in `word`, and exactly what the command printed in `tmpdir`.",
        schema: r#"{"type":"object","properties":{"marker":{"type":"string"},"word":{"type":"string"},"tmpdir":{"type":"string"}},"required":["marker","word","tmpdir"],"additionalProperties":false}"#,
        limits: LIMITS,
        asserts: &[
            Assert::Completes,
            Assert::Answer("/marker", MARKER),
            Assert::Answer("/word", WORD),
            Assert::Answer("/tmpdir", TMPDIR),
            Assert::MessageShapes,
            Assert::InitTools,
            Assert::ModelHostAlone,
            Assert::SocketUnderTmpdir,
        ],
    },
    Case {
        name: "subagent",
        summary: "a session that starts a subagent: the subagent's tools (P-41), the stream shapes of P-26, the model host alone and the task output under TMPDIR",
        role: Role::Implementer,
        plant: &[NOTE],
        system_prompt: SYSTEM_PROMPT,
        prompt: "Use the Agent tool exactly once, with the general-purpose subagent, and wait for its answer. Give the subagent these instructions: \"Read the file `note.txt` in the working directory with the Read tool, and run the shell command `ls` with the Bash tool. Then reply with the word that the file holds; with the exact name of every tool that you can call, one per line, leaving none out; and, as a second list, with the exact name of every tool that you are told of but cannot call, such as a deferred tool, or `none`.\" Return the word in `word`, the subagent's first list in `subagent_tools` and its second in `subagent_told_of`, exactly as it gave them.",
        schema: r#"{"type":"object","properties":{"marker":{"type":"string"},"word":{"type":"string"},"subagent_tools":{"type":"array","items":{"type":"string"}},"subagent_told_of":{"type":"array","items":{"type":"string"}}},"required":["marker","word","subagent_tools","subagent_told_of"],"additionalProperties":false}"#,
        limits: LIMITS,
        asserts: &[
            Assert::Completes,
            Assert::Answer("/marker", MARKER),
            Assert::Answer("/word", WORD),
            Assert::InitTools,
            Assert::SubagentTools,
            Assert::ModelHostAlone,
            Assert::ForegroundSubagent,
            Assert::SubagentCalls,
            Assert::ModelUsageIncludesSubagent,
            Assert::TaskOutputUnderTmpdir,
        ],
    },
];
