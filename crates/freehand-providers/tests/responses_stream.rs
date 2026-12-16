//! M2 reconciliation for the Responses stream assembly (`crate::responses_stream::assemble`).
//!
//! Every expectation below was produced by the Python runtime itself, not by reading the port and copying it. The
//! probe is short enough to re-run; it prints the `Reply` fields this file asserts:
//!
//! ```text
//! sys.path.insert(0, r"E:\Agent\FreeHand\src")
//! from freehand.runtime.providers import read_stream
//! import json
//! def sse(pairs):
//!     return "".join(f"event: {n}\ndata: {json.dumps(o)}\n\n" for n, o in pairs).encode().splitlines()
//! print(json.dumps(read_stream(sse(TEXT)), sort_keys=True))
//! ```
//!
//! The fixture event names, payload shapes and ordering follow the official Responses stream: `response.created`,
//! `response.output_item.added`, the deltas, `response.output_item.done`, then `response.completed` /
//! `response.incomplete`. The source of truth for the branches is `providers.Responses`, cited per test.

use serde_json::{json, Value};

use freehand_providers::responses_stream::{assemble, assemble_stream, Reply, ResponsesStreamError};
use freehand_providers::sse::SseEvent;
use freehand_providers::StreamInterrupted;

/// One SSE event: the `event:` name plus its JSON payload (`providers.Anthropic.name` reads both).
fn event(kind: &str, payload: Value) -> SseEvent {
    SseEvent::new(
        Some(kind.to_string()),
        serde_json::to_string(&payload).expect("payload is JSON"),
    )
}

/// The message item a normally-finished text stream produces, as `response.output_item.done` carries it
/// (`providers.read_stream`).
fn message_item(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "assistant",
        "id": "msg_1",
        "status": "completed",
        "content": [{"type": "output_text", "text": text, "annotations": []}],
    })
}

fn text_stream() -> Vec<SseEvent> {
    vec![
        event(
            "response.created",
            json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}}),
        ),
        event(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "output_index": 0,
                   "item": {"type": "message", "role": "assistant", "id": "msg_1", "content": []}}),
        ),
        event(
            "response.output_text.delta",
            json!({"type": "response.output_text.delta", "item_id": "msg_1", "output_index": 0,
                   "delta": "Hello"}),
        ),
        event(
            "response.output_text.delta",
            json!({"type": "response.output_text.delta", "item_id": "msg_1", "output_index": 0,
                   "delta": ", world"}),
        ),
        event(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "output_index": 0, "item": message_item("Hello, world")}),
        ),
        event(
            "response.completed",
            json!({"type": "response.completed", "response": {
                "id": "resp_1", "object": "response", "status": "completed", "model": "gpt-5",
                "output": [{"type": "message", "role": "assistant", "id": "msg_1",
                            "content": [{"type": "output_text", "text": "Hello, world"}]}],
                "usage": {
                    "input_tokens": 31,
                    "input_tokens_details": {"cached_tokens": 0},
                    "output_tokens": 7,
                    "output_tokens_details": {"reasoning_tokens": 0},
                    "total_tokens": 38,
                },
            }}),
        ),
    ]
}

/// A-M2-01 / A-M2-09: items and usage survive exactly as the final event carried them (`providers.Chat.usage`).
#[test]
fn a_text_stream_becomes_one_message_item_and_its_usage() {
    let reply = assemble(text_stream().into_iter()).expect("a completed stream is a reply");

    assert_eq!(reply.items, vec![message_item("Hello, world")]);
    assert_eq!(reply.status.as_deref(), Some("completed"));
    // Usage is the response object's own value: nothing is renamed, so the details objects pass through whole.
    assert_eq!(
        reply.usage,
        json!({
            "input_tokens": 31,
            "input_tokens_details": {"cached_tokens": 0},
            "output_tokens": 7,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 38,
        })
    );
    // The completed event's own `output` was replaced by the collected item, which is byte-identical here only
    // because the service echoed it; the assertion below pins that the item came from `output_item.done`.
    assert_eq!(reply.items[0]["content"][0]["annotations"], json!([]));
}

/// A-M2-01: the arguments of a `function_call` item are complete JSON, because the item — not the deltas — is the
/// source (`providers.read_stream`). The fragments below are for the interface (`agent.Agent._on_stream`).
#[test]
fn function_call_arguments_are_a_complete_json_string() {
    let events = vec![
        event(
            "response.created",
            json!({"type": "response.created", "response": {"id": "resp_2", "status": "in_progress"}}),
        ),
        event(
            "response.output_item.added",
            json!({"type": "response.output_item.added", "output_index": 0,
                   "item": {"type": "function_call", "id": "fc_1", "call_id": "call_abc",
                            "name": "get_weather", "arguments": ""}}),
        ),
        event(
            "response.function_call_arguments.delta",
            json!({"type": "response.function_call_arguments.delta", "item_id": "fc_1",
                   "output_index": 0, "delta": "{\"city\":"}),
        ),
        event(
            "response.function_call_arguments.delta",
            json!({"type": "response.function_call_arguments.delta", "item_id": "fc_1",
                   "output_index": 0, "delta": "\"Paris\"}"}),
        ),
        event(
            "response.function_call_arguments.done",
            json!({"type": "response.function_call_arguments.done", "item_id": "fc_1",
                   "output_index": 0, "arguments": "{\"city\":\"Paris\"}"}),
        ),
        event(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "output_index": 0, "item": {
                "type": "function_call", "id": "fc_1", "call_id": "call_abc",
                "name": "get_weather", "arguments": "{\"city\":\"Paris\"}", "status": "completed",
            }}),
        ),
        event(
            "response.completed",
            json!({"type": "response.completed", "response": {
                "id": "resp_2", "status": "completed", "model": "gpt-5",
                "usage": {
                    "input_tokens": 40,
                    "input_tokens_details": {"cached_tokens": 12},
                    "output_tokens": 9,
                    "output_tokens_details": {"reasoning_tokens": 0},
                    "total_tokens": 49,
                },
            }}),
        ),
    ];

    let reply = assemble(events.into_iter()).expect("a completed stream is a reply");

    assert_eq!(reply.items.len(), 1);
    let call = &reply.items[0];
    assert_eq!(call["type"], "function_call");
    assert_eq!(call["call_id"], "call_abc");
    assert_eq!(call["name"], "get_weather");
    let arguments: Value = serde_json::from_str(call["arguments"].as_str().expect("arguments is a string"))
        .expect("arguments is valid JSON, not a half-assembled fragment");
    assert_eq!(arguments, json!({"city": "Paris"}));
    // The delta fragments never reached the item: they were display-only.
    assert_eq!(reply.usage["input_tokens_details"]["cached_tokens"], 12);
}

/// A-M2-02 / A-M2-06: a stream cut before `response.completed` is an interruption, and no half reply comes back —
/// the function's type only allows `Ok` for a finished stream (`providers.read_stream`).
#[test]
fn a_stream_cut_before_completed_is_an_interruption() {
    let mut events = text_stream();
    events.pop(); // drop `response.completed`

    let error = assemble(events.into_iter()).expect_err("no completed event, so no reply");
    assert_eq!(
        error,
        ResponsesStreamError::Interrupted(StreamInterrupted(
            "the stream ended before response.completed".to_string()
        ))
    );

    // The M2 signature reports the same text, and still nothing rather than a partial reply.
    let error = assemble_stream(text_stream().into_iter().take(4)).expect_err("deltas alone are not a reply");
    assert_eq!(error.0, "the stream ended before response.completed");
}

/// `[DONE]` ends the loop without a reply (`providers.read_stream`), so it is an interruption too.
#[test]
fn the_done_marker_without_completed_is_an_interruption() {
    let events = vec![
        event(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "output_index": 0, "item": message_item("Hi")}),
        ),
        SseEvent::new(Some("[DONE]".to_string()), "[DONE]"),
    ];

    let error = assemble(events.into_iter()).expect_err("[DONE] is not a response object");
    assert_eq!(error.to_string(), "the stream ended before response.completed");
}

/// `response.incomplete` **is** a finished call (`providers.Anthropic.send`, accepted by `send` at `providers.Anthropic.send`):
/// the reply comes back with `status: "incomplete"` instead of an interruption.
#[test]
fn incomplete_completes_the_call_and_reports_its_status() {
    let events = vec![
        event(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "output_index": 0, "item": {
                "type": "message", "role": "assistant", "id": "msg_2",
                "content": [{"type": "output_text", "text": "Hel"}],
            }}),
        ),
        event(
            "response.incomplete",
            json!({"type": "response.incomplete", "response": {
                "id": "resp_3", "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "usage": {
                    "input_tokens": 10,
                    "input_tokens_details": {"cached_tokens": 0},
                    "output_tokens": 3,
                    "output_tokens_details": {"reasoning_tokens": 0},
                    "total_tokens": 13,
                },
            }}),
        ),
    ];

    let reply: Reply = assemble(events.into_iter()).expect("incomplete is a finished call");
    assert_eq!(reply.status.as_deref(), Some("incomplete"));
    assert_eq!(reply.items.len(), 1);
    assert_eq!(reply.items[0]["content"][0]["text"], "Hel");
    assert_eq!(reply.usage["output_tokens"], 3);
}

/// The reasoning item is kept whole (summary text plus `encrypted_content`), and the items are ordered by
/// `output_index` even though the events arrived out of order (`providers.read_stream`, stable sort).
#[test]
fn reasoning_items_keep_their_summary_and_sort_by_output_index() {
    let events = vec![
        // Emitted after index 1 on purpose: the done event's `output_index` decides the order.
        event(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "output_index": 1, "item": {
                "type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "answer"}],
            }}),
        ),
        event(
            "response.output_item.done",
            json!({"type": "response.output_item.done", "output_index": 0, "item": {
                "type": "reasoning", "id": "rs_1",
                "summary": [{"type": "summary_text", "text": "summary part one"}],
                "encrypted_content": "gAAAA",
            }}),
        ),
        event(
            "response.reasoning_summary_text.delta",
            json!({"type": "response.reasoning_summary_text.delta", "delta": "summary part one"}),
        ),
        event(
            "response.completed",
            json!({"type": "response.completed", "response": {
                "id": "resp_4", "status": "completed",
                "usage": {
                    "input_tokens": 5,
                    "input_tokens_details": {"cached_tokens": 0},
                    "output_tokens": 5,
                    "output_tokens_details": {"reasoning_tokens": 4},
                    "total_tokens": 10,
                },
            }}),
        ),
    ];

    let reply = assemble(events.into_iter()).expect("a completed stream is a reply");

    assert_eq!(reply.items.len(), 2);
    assert_eq!(reply.items[0]["type"], "reasoning");
    assert_eq!(reply.items[0]["summary"][0]["text"], "summary part one");
    // The encrypted blob is what makes the item replayable (`sendable`, `providers.Responses.sendable`): it must survive.
    assert_eq!(reply.items[0]["encrypted_content"], "gAAAA");
    assert_eq!(reply.items[1]["type"], "message");
    // The delta did not append a second copy of the summary: the item is the only carrier.
    assert_eq!(
        reply.items[0]["summary"].as_array().expect("summary is a list").len(),
        1
    );
    assert_eq!(reply.usage["output_tokens_details"]["reasoning_tokens"], 4);
}

/// A-M2-05: an `error` event is a `StreamFailure` whose body is the event's raw `data`
/// (`providers.StreamFailure.__init__`, message from `StreamFailure.__init__`, `providers.StreamFailure.__init__`).
#[test]
fn an_error_event_fails_the_call_with_the_upstream_message() {
    let events = vec![SseEvent::new(
        Some("error".to_string()),
        r#"{"type": "error", "code": "rate_limit_exceeded", "message": "slow down", "param": null}"#,
    )];

    let error = assemble(events.into_iter()).expect_err("an error event fails the stream");
    match error {
        ResponsesStreamError::Failure(failure) => {
            assert_eq!(
                failure.message,
                concat!(
                    "rate_limit_exceeded: ",
                    r#"{"type": "error", "code": "rate_limit_exceeded", "message": "slow down", "param": null}"#
                )
            );
            // The three parts stay readable: the message is for people, the fields drive the retry decision.
            assert_eq!(failure.code.as_deref(), Some("rate_limit_exceeded"));
            assert_eq!(
                failure.body,
                r#"{"type": "error", "code": "rate_limit_exceeded", "message": "slow down", "param": null}"#
            );
            assert_eq!(failure.retry_after, None);
        }
        other => panic!("an error event is a StreamFailure, got {other:?}"),
    }
}

/// `response.failed` re-serialises the error as `{"error": <error>}` (`providers._StallWatch.error`), with `json.dumps`'
/// default separators — the body below is what Python printed for this payload.
#[test]
fn a_failed_response_fails_the_call_with_its_code() {
    let events = vec![event(
        "response.failed",
        json!({"type": "response.failed", "response": {
            "id": "resp_5", "status": "failed",
            "error": {"code": "server_error", "message": "boom"},
        }}),
    )];

    let error = assemble(events.into_iter()).expect_err("a failed response fails the stream");
    assert_eq!(
        error.to_string(),
        r#"server_error: {"error": {"code": "server_error", "message": "boom"}}"#
    );
}

/// Without any `response.output_item.done`, the final event's own `output` is the reply's items
/// (`providers.read_stream` only overwrites it `if items`).
#[test]
fn a_completed_event_without_done_items_keeps_its_own_output() {
    let events = vec![event(
        "response.completed",
        json!({"type": "response.completed", "response": {
            "id": "resp_6", "status": "completed",
            "output": [message_item("from the final event")],
            "usage": {"input_tokens": 2, "output_tokens": 1, "total_tokens": 3},
        }}),
    )];

    let reply = assemble(events.into_iter()).expect("a completed stream is a reply");
    assert_eq!(reply.items, vec![message_item("from the final event")]);
    // A usage without the detail objects is passed through missing them, not filled in with zeros.
    assert_eq!(
        reply.usage,
        json!({"input_tokens": 2, "output_tokens": 1, "total_tokens": 3})
    );
}

/// Events whose JSON is broken are skipped, and the `event:` name is used when the payload has no `type`
/// (`providers.Anthropic.name`).
#[test]
fn broken_json_is_skipped_and_the_event_name_supplies_the_kind() {
    let events = vec![
        SseEvent::new(Some("response.completed".to_string()), "not json at all"),
        SseEvent::new(
            Some("response.completed".to_string()),
            // No `type` inside: `d.get("type") or event` falls back to the SSE name.
            r#"{"response": {"status": "completed", "output": []}}"#,
        ),
    ];

    let reply = assemble(events.into_iter()).expect("the second event completes the call");
    assert!(reply.items.is_empty());
    assert_eq!(reply.status.as_deref(), Some("completed"));
    assert_eq!(reply.usage, Value::Null);
}
