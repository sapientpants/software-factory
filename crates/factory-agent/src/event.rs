//! The lines of a session's stream as the normalised events of 10.1. A line,
//! or a block of one, that is of no known type is an event too, and never an
//! error. The shapes are those that the probes P-22 and P-26 recorded.

use serde_json::Value;

/// A normalised event of a session (10.1). `events.jsonl` holds the whole of
/// each line that the events were read from (AG-6).
///
/// `parent` is the id of the Agent tool call whose subagent the line is of,
/// and none for a line of the main loop (BUD-10).
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// The `system/init` line, which a session can have more than one of
    /// (P-26).
    Init {
        /// The session's model.
        model: Option<String>,
        /// The tools of the session (AG-22).
        tools: Vec<String>,
        /// What the CLI says it can do (AG-5).
        capabilities: Vec<String>,
        /// The whole line.
        raw: Value,
    },
    /// A text of the model.
    AssistantText {
        /// The Agent tool call above it.
        parent: Option<String>,
        /// The text.
        text: String,
    },
    /// A use of a tool.
    ToolCall {
        /// The Agent tool call above it.
        parent: Option<String>,
        /// The id of the call.
        id: Option<String>,
        /// The name of the tool.
        name: String,
        /// The arguments of the call.
        input: Value,
    },
    /// What a tool returned.
    ToolResult {
        /// The Agent tool call above it.
        parent: Option<String>,
        /// The id of the call that it answers.
        id: Option<String>,
        /// Whether the call failed.
        is_error: bool,
        /// What the tool returned.
        content: Value,
    },
    /// Token counts of one model call, which leaves more than one such event
    /// (BUD-4).
    Usage {
        /// The line that gave them.
        source: UsageSource,
        /// The Agent tool call above it.
        parent: Option<String>,
        /// The id of the call's message.
        message_id: Option<String>,
        /// The model of the call.
        model: Option<String>,
        /// The counts as the line holds them.
        usage: Value,
    },
    /// What a `rate_limit_event` says of the plan's window and of usage
    /// credits (BUD-8, BUD-9).
    RateLimited {
        /// Its `rate_limit_info`.
        info: Value,
    },
    /// A `result` line.
    Result(ResultMessage),
    /// A line, or a block of an `assistant` or a `user` line, that is none of
    /// these: the line as it was read, or the block's JSON.
    Unknown(String),
}

/// Which counts of a [`AgentEvent::Usage`] are real (BUD-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSource {
    /// An `assistant` line: its input and cache counts are, and its output
    /// count is a placeholder.
    Assistant,
    /// The `message_delta` that closes a call of the main loop: its output
    /// count is.
    MessageDelta,
}

/// A `result` line.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultMessage {
    /// Its `subtype`, or an empty one.
    pub subtype: String,
    /// Its `is_error`, where that is a boolean. The subtype alone does not
    /// say that a session succeeded (P-22, P-37).
    pub is_error: Option<bool>,
    /// The structured result, where there is one (AG-6).
    pub structured_output: Option<Value>,
    /// The whole line, with the dollars and the usage of the session (BUD-4).
    pub raw: Value,
}

/// Reads the lines of one session's stream, in order.
#[derive(Debug, Default)]
pub struct Reader {
    call: Call,
}

/// What the main loop's last `message_start` says of its model call, which
/// the `message_delta` of the call does not repeat.
#[derive(Debug, Default, Clone)]
struct Call {
    message_id: Option<String>,
    model: Option<String>,
}

impl Reader {
    /// The events of `line`, of which there is at least one.
    pub fn read(&mut self, line: &str) -> Vec<AgentEvent> {
        serde_json::from_str::<Value>(line)
            .ok()
            .and_then(|value| self.events(value))
            .filter(|events| !events.is_empty())
            .unwrap_or_else(|| vec![AgentEvent::Unknown(line.to_owned())])
    }

    /// The events of a line, or none where it is of no known type.
    fn events(&mut self, value: Value) -> Option<Vec<AgentEvent>> {
        let parent = text(&value, "parent_tool_use_id");
        match value.get("type")?.as_str()? {
            "system" if value.get("subtype")? == "init" => Some(vec![AgentEvent::Init {
                model: text(&value, "model"),
                tools: texts(&value, "tools"),
                capabilities: texts(&value, "capabilities"),
                raw: value,
            }]),
            "assistant" => {
                let message = value.get("message")?;
                let mut events: Vec<_> = blocks(message)
                    .map(|block| assistant_block(block, &parent).unwrap_or_else(|| unknown(block)))
                    .collect();
                if let Some(usage) = message.get("usage") {
                    events.push(AgentEvent::Usage {
                        source: UsageSource::Assistant,
                        parent,
                        message_id: text(message, "id"),
                        model: text(message, "model"),
                        usage: usage.clone(),
                    });
                }
                Some(events)
            }
            "user" => Some(
                blocks(value.get("message")?)
                    .map(|block| tool_result(block, &parent).unwrap_or_else(|| unknown(block)))
                    .collect(),
            ),
            "stream_event" => self.partial(value.get("event")?, parent),
            "rate_limit_event" => Some(vec![AgentEvent::RateLimited {
                info: value.get("rate_limit_info")?.clone(),
            }]),
            "result" => Some(vec![AgentEvent::Result(ResultMessage {
                subtype: text(&value, "subtype").unwrap_or_default(),
                is_error: value.get("is_error").and_then(Value::as_bool),
                structured_output: value
                    .get("structured_output")
                    .filter(|output| !output.is_null())
                    .cloned(),
                raw: value,
            })]),
            _ => None,
        }
    }

    /// The event of a partial message: the usage of a `message_delta`, under
    /// the id of the `message_start` before it.
    fn partial(&mut self, event: &Value, parent: Option<String>) -> Option<Vec<AgentEvent>> {
        match event.get("type")?.as_str()? {
            "message_start" => {
                let message = event.get("message")?;
                self.call = Call {
                    message_id: text(message, "id"),
                    model: text(message, "model"),
                };
                None
            }
            "message_delta" => {
                let Call { message_id, model } = self.call.clone();
                Some(vec![AgentEvent::Usage {
                    source: UsageSource::MessageDelta,
                    parent,
                    message_id,
                    model,
                    usage: event.get("usage")?.clone(),
                }])
            }
            _ => None,
        }
    }
}

/// The event of a block of an `assistant` line.
fn assistant_block(block: &Value, parent: &Option<String>) -> Option<AgentEvent> {
    match block.get("type")?.as_str()? {
        "text" => Some(AgentEvent::AssistantText {
            parent: parent.clone(),
            text: text(block, "text")?,
        }),
        "tool_use" => Some(AgentEvent::ToolCall {
            parent: parent.clone(),
            id: text(block, "id"),
            name: text(block, "name")?,
            input: block.get("input").cloned().unwrap_or_default(),
        }),
        _ => None,
    }
}

/// The event of a block of a `user` line.
fn tool_result(block: &Value, parent: &Option<String>) -> Option<AgentEvent> {
    (block.get("type")? == "tool_result").then(|| AgentEvent::ToolResult {
        parent: parent.clone(),
        id: text(block, "tool_use_id"),
        is_error: block.get("is_error").and_then(Value::as_bool) == Some(true),
        content: block.get("content").cloned().unwrap_or_default(),
    })
}

fn unknown(block: &Value) -> AgentEvent {
    AgentEvent::Unknown(block.to_string())
}

/// The content blocks of a message. A content that is a text has none.
fn blocks(message: &Value) -> impl Iterator<Item = &Value> {
    message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The text of a field, where it holds one.
fn text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::to_owned)
}

/// The texts of a field that holds a list.
fn texts(value: &Value, field: &str) -> Vec<String> {
    value
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|text| text.as_str().map(str::to_owned))
        .collect()
}
