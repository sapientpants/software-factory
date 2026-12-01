//! The lines of a stream as the events of SPEC 10.1, in the shapes that the
//! probes P-22 and P-26 recorded.

use factory_agent::event::{AgentEvent, Reader, ResultMessage, UsageSource};
use serde_json::{Value, json};

fn read(line: &Value) -> Vec<AgentEvent> {
    Reader::default().read(&line.to_string())
}

#[test]
fn an_init_line_gives_the_model_the_tools_and_the_capabilities() {
    let line = json!({
        "type": "system", "subtype": "init", "model": "claude-opus-5-5",
        "tools": ["Task", "Bash"], "capabilities": ["interrupt"], "new_field": 1,
    });

    assert_eq!(
        read(&line),
        [AgentEvent::Init {
            model: Some("claude-opus-5-5".to_owned()),
            tools: vec!["Task".to_owned(), "Bash".to_owned()],
            capabilities: vec!["interrupt".to_owned()],
            raw: line,
        }]
    );
}

#[test]
fn an_assistant_line_gives_its_blocks_in_order_and_then_its_usage() {
    let usage = json!({"input_tokens": 8, "cache_read_input_tokens": 5, "output_tokens": 1});
    let thinking = json!({"type": "thinking", "thinking": "hm"});
    let line = json!({
        "type": "assistant", "parent_tool_use_id": "toolu_0",
        "message": {
            "id": "msg_1", "model": "claude-haiku-5-5", "usage": usage,
            "content": [
                {"type": "text", "text": "I look."},
                thinking,
                {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "ls"}},
            ],
        },
    });

    assert_eq!(
        read(&line),
        [
            AgentEvent::AssistantText {
                parent: Some("toolu_0".to_owned()),
                text: "I look.".to_owned(),
            },
            AgentEvent::Unknown(thinking.to_string()),
            AgentEvent::ToolCall {
                parent: Some("toolu_0".to_owned()),
                id: Some("toolu_1".to_owned()),
                name: "Bash".to_owned(),
                input: json!({"command": "ls"}),
            },
            AgentEvent::Usage {
                source: UsageSource::Assistant,
                parent: Some("toolu_0".to_owned()),
                message_id: Some("msg_1".to_owned()),
                model: Some("claude-haiku-5-5".to_owned()),
                usage,
            },
        ]
    );
}

#[test]
fn a_tool_result_is_an_event_with_its_error() {
    let line = |block: Value| {
        json!({
            "type": "user", "parent_tool_use_id": null,
            "message": {"role": "user", "content": [block]},
        })
    };
    for (is_error, expected) in [
        (Value::Null, false),
        (json!(false), false),
        (json!(true), true),
    ] {
        let block = json!({
            "type": "tool_result", "tool_use_id": "toolu_1", "content": "out", "is_error": is_error,
        });
        assert_eq!(
            read(&line(block)),
            [AgentEvent::ToolResult {
                parent: None,
                id: Some("toolu_1".to_owned()),
                is_error: expected,
                content: json!("out"),
            }]
        );
    }
}

#[test]
fn the_message_delta_of_a_call_gives_its_usage_under_the_id_of_its_start() {
    let mut reader = Reader::default();
    let start = json!({
        "type": "stream_event", "parent_tool_use_id": null,
        "event": {"type": "message_start", "message": {"id": "msg_7", "model": "claude-opus-5-5"}},
    })
    .to_string();
    let delta = json!({
        "type": "stream_event", "parent_tool_use_id": null,
        "event": {"type": "message_delta", "usage": {"output_tokens": 123}},
    })
    .to_string();

    assert_eq!(reader.read(&start), [AgentEvent::Unknown(start.clone())]);
    assert_eq!(
        reader.read(&delta),
        [AgentEvent::Usage {
            source: UsageSource::MessageDelta,
            parent: None,
            message_id: Some("msg_7".to_owned()),
            model: Some("claude-opus-5-5".to_owned()),
            usage: json!({"output_tokens": 123}),
        }]
    );
}

#[test]
fn a_rate_limit_event_keeps_all_that_it_says() {
    let info = json!({
        "status": "allowed", "resetsAt": 1_795_615_200, "rateLimitType": "seven_day",
        "overageStatus": "rejected", "isUsingOverage": false, "new_field": [1],
    });

    assert_eq!(
        read(&json!({"type": "rate_limit_event", "rate_limit_info": info})),
        [AgentEvent::RateLimited { info }]
    );
}

#[test]
fn a_result_line_keeps_the_whole_message() {
    let line = json!({
        "type": "result", "subtype": "success", "is_error": false,
        "structured_output": {"status": "success"}, "total_cost_usd": 0.5,
    });

    assert_eq!(
        read(&line),
        [AgentEvent::Result(ResultMessage {
            subtype: "success".to_owned(),
            is_error: Some(false),
            structured_output: Some(json!({"status": "success"})),
            raw: line,
        })]
    );
}

#[test]
fn a_structured_output_that_is_null_is_absent() {
    let line = json!({"type": "result", "structured_output": null});

    let [AgentEvent::Result(result)] = &read(&line)[..] else {
        panic!("no result");
    };
    assert_eq!(result.subtype, "");
    assert_eq!(result.is_error, None);
    assert_eq!(result.structured_output, None);
}

#[test]
fn every_other_line_is_one_unknown_event_with_its_bytes() {
    for line in [
        "",
        "not json",
        "[1, 2]",
        "7",
        r#"{"no":"type"}"#,
        r#"{"type":  "a_type_of_tomorrow", "x": 1}"#,
        r#"{"type":"system","subtype":"api_retry","attempt":1}"#,
        r#"{"type":"assistant"}"#,
        r#"{"type":"assistant","message":{"content":[]}}"#,
        r#"{"type":"user","message":{"content":"the prompt of a subagent"}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta"}}"#,
        r#"{"type":"stream_event","event":{"type":"message_delta"}}"#,
        r#"{"type":"rate_limit_event"}"#,
    ] {
        assert_eq!(
            Reader::default().read(line),
            [AgentEvent::Unknown(line.to_owned())],
            "{line}"
        );
    }
}

#[test]
fn a_block_without_what_its_event_needs_is_unknown() {
    for (kind, block) in [
        ("assistant", json!({"type": "text"})),
        ("assistant", json!({"type": "tool_use", "id": "toolu_1"})),
        (
            "assistant",
            json!({"type": "tool_result", "content": "in no user line"}),
        ),
        (
            "user",
            json!({"type": "text", "text": "in no assistant line"}),
        ),
        ("user", json!({"type": "tool_use", "name": "Bash"})),
    ] {
        assert_eq!(
            read(&json!({"type": kind, "message": {"content": [block]}})),
            [AgentEvent::Unknown(block.to_string())]
        );
    }
}
