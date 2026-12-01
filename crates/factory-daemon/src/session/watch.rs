//! The deadlines of an agent stage (SPEC 8.2) and the loop of 8.7, as the
//! events of a session's stream show them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::time::Duration;

use factory_agent::event::AgentEvent;
use factory_core::implementer::Deadline;
use serde_json::Value;
use tokio::time::Instant;

/// The number of tool calls that are searched for a pattern *(tunable)*
/// (8.7).
const WINDOW: usize = 10;

/// The longest period of a pattern *(tunable)* (8.7).
const LONGEST_PERIOD: usize = 3;

/// The longest text of a call's arguments in the note of a loop, in
/// characters *(tunable)* (8.7).
const NOTED: usize = 200;

/// A year, which no session lasts, in the place of a time that cannot be
/// reckoned.
const NEVER: Duration = Duration::from_secs(31_536_000);

/// `time` after `start`.
pub(super) fn after(start: Instant, time: Duration) -> Instant {
    start.checked_add(time).unwrap_or_else(|| start + NEVER)
}

/// A tool call without a result.
#[derive(Debug)]
struct Outstanding {
    since: Instant,
    parent: Option<String>,
}

/// The idle deadline and the tool-call deadline of a session.
#[derive(Debug)]
pub(super) struct Deadlines {
    idle: Duration,
    tool_call: Duration,
    last_event: Instant,
    outstanding: BTreeMap<String, Outstanding>,
}

impl Deadlines {
    pub(super) fn new(idle: Duration, tool_call: Duration, now: Instant) -> Self {
        Self {
            idle,
            tool_call,
            last_event: now,
            outstanding: BTreeMap::new(),
        }
    }

    /// Reads `event`, which came `now`.
    pub(super) fn read(&mut self, event: &AgentEvent, now: Instant) {
        self.last_event = now;
        match event {
            // A call without an id is given no result that could be matched.
            AgentEvent::ToolCall {
                parent,
                id: Some(id),
                ..
            } => {
                let parent = parent.clone();
                self.outstanding
                    .entry(id.clone())
                    .or_insert(Outstanding { since: now, parent });
            }
            AgentEvent::ToolResult { id: Some(id), .. } => self.answered(id),
            _ => {}
        }
    }

    /// Takes away the call `id`, and what the subagent that it started left
    /// unanswered, which has ended with it (P-26).
    fn answered(&mut self, id: &str) {
        let mut ended = vec![id.to_owned()];
        while let Some(id) = ended.pop() {
            self.outstanding.remove(&id);
            ended.extend(
                self.outstanding
                    .iter()
                    .filter(|(_, call)| call.parent.as_ref() == Some(&id))
                    .map(|(id, _)| id.clone()),
            );
        }
    }

    /// The deadline that runs, and when it passes: that of the oldest tool
    /// call, or the idle deadline where none is outstanding.
    pub(super) fn next(&self) -> (Instant, Deadline) {
        match self.outstanding.values().map(|call| call.since).min() {
            Some(since) => (after(since, self.tool_call), Deadline::ToolCall),
            None => (after(self.last_event, self.idle), Deadline::Idle),
        }
    }
}

/// A tool call as a pattern is searched for it: the hash of its name and its
/// arguments, and what a note says of it.
#[derive(Debug)]
struct Call {
    hash: u64,
    noted: String,
}

/// The last tool calls of the main loop and of each subagent, under the
/// Agent tool call that started it: calls that run beside each other make no
/// pattern and hide none.
#[derive(Debug, Default)]
pub(super) struct Calls {
    /// The ids of the calls that were read. A block may stand on more than
    /// one line.
    read: BTreeSet<String>,
    last: BTreeMap<Option<String>, VecDeque<Call>>,
}

impl Calls {
    /// Reads `event`, and gives the note that describes a loop where it
    /// closes one.
    pub(super) fn read(&mut self, event: &AgentEvent) -> Option<String> {
        let AgentEvent::ToolCall {
            parent,
            id,
            name,
            input,
        } = event
        else {
            return None;
        };
        if id.as_ref().is_some_and(|id| !self.read.insert(id.clone())) {
            return None;
        }
        let last = self.last.entry(parent.clone()).or_default();
        last.push_back(Call::new(name, input));
        if last.len() > WINDOW {
            last.pop_front();
        }
        let period = period(last)?;
        let pattern: Vec<&str> = last
            .iter()
            .take(period)
            .map(|call| call.noted.as_str())
            .collect();
        Some(format!(
            "its last {WINDOW} tool calls repeated {}",
            pattern.join(", then ")
        ))
    }
}

impl Call {
    fn new(name: &str, input: &Value) -> Self {
        let input = input.to_string();
        let mut hasher = DefaultHasher::new();
        (name, &input).hash(&mut hasher);
        let noted: String = input.chars().take(NOTED).collect();
        let cut = if noted.len() < input.len() { "…" } else { "" };
        Self {
            hash: hasher.finish(),
            noted: format!("`{name}` {noted}{cut}"),
        }
    }
}

/// The shortest period with which the whole window repeats, if it does.
fn period(calls: &VecDeque<Call>) -> Option<usize> {
    if calls.len() < WINDOW {
        return None;
    }
    (1..=LONGEST_PERIOD).find(|period| {
        calls
            .iter()
            .zip(calls.iter().skip(*period))
            .all(|(call, later)| call.hash == later.hash)
    })
}
