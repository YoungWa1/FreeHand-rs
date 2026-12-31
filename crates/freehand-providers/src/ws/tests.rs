use super::reply::{reply_from, token_count};
use super::*;
use crate::ws_tls::tls_config;
use crate::ws_tls::TLS_VERSIONS;
use serde_json::json;

/// `account` upstream reads token counters with `int(u.get("input_tokens") or 0)`. The kind of number
/// literal must not decide the count: `11.0`, `1.1e1` and `" 11 "` all mean 11. The old `as_u64` reader
/// answered 0 for every one of those (the pitfall `freehand_core::jsonnum` documents).
#[test]
fn usage_counters_follow_python_int_for_float_and_string_spellings() {
    for (text, expected) in [
        ("11", 11u64),
        ("11.0", 11),
        ("11.9", 11),
        ("1.1e1", 11),
        ("\"11\"", 11),
        ("\" 11 \"", 11),
        ("true", 1),
        ("false", 0),
        ("0", 0),
        ("-0", 0),
        ("-3", 0),
        ("\"-3\"", 0),
        ("1e999", 0),
        ("null", 0),
        ("\"soon\"", 0),
        ("[]", 0),
        ("{}", 0),
    ] {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(token_count(Some(&value)), expected, "token_count({text})");
    }
    assert_eq!(token_count(None), 0);
}

/// The terminal frame's `usage` numbers reach [`Usage`] through the literal-preserving parser: `11.0` is
/// eleven, `1e1` is ten, and an integer written as `11` is still eleven.
#[test]
fn reply_from_reads_usage_from_the_terminal_response() {
    let response: Value = serde_json::from_str(
        r#"{"output":[{"type":"message","id":"m1"}],"usage":{"input_tokens":11.0,"output_tokens":1e1}}"#,
    )
    .unwrap();
    let reply = reply_from(Some(&response), &crate::responses_stream::ResponseItems::new());
    assert_eq!(
        reply.usage,
        Usage {
            input_tokens: 11,
            output_tokens: 10
        }
    );
    assert_eq!(reply.items.len(), 1);
    // An absent usage object is zero, not a parse failure.
    let empty = reply_from(
        Some(&json!({"output": []})),
        &crate::responses_stream::ResponseItems::new(),
    );
    assert_eq!(empty.usage, Usage::default());
}

/// `response.incomplete` is a finished-but-truncated reply: `status` and `incomplete_details` travel with the
/// reply so the socket path does not turn a context-window or output-limit cut into a `completed` one.
#[test]
fn reply_from_keeps_the_terminal_status_and_incomplete_details() {
    let response: Value = serde_json::from_str(
        r#"{"status":"incomplete","incomplete_details":{"reason":"model_context_window_exceeded"},
            "model":"gpt-6.1-sol","refusal":null,"usage":{"input_tokens":3,"output_tokens":2},"output":[]}"#,
    )
    .unwrap();
    let reply = reply_from(Some(&response), &crate::responses_stream::ResponseItems::new());
    assert_eq!(reply.status, "incomplete");
    assert_eq!(
        reply
            .incomplete_details
            .as_ref()
            .and_then(|details| details.get("reason")),
        Some(&json!("model_context_window_exceeded"))
    );
    assert_eq!(reply.refusal, None);
    assert_eq!(reply.model, Some(json!("gpt-6.1-sol")));
    // A response without a status is a completed one, and `Reply::default()` says the same.
    let completed = reply_from(
        Some(&json!({"output": []})),
        &crate::responses_stream::ResponseItems::new(),
    );
    assert_eq!(completed.status, "completed");
    assert_eq!(completed.incomplete_details, None);
    assert_eq!(Reply::default().status, "completed");
}

#[test]
fn websocket_and_proxy_tls_start_at_tls_12() {
    let versions: Vec<_> = TLS_VERSIONS.iter().map(|version| version.version).collect();
    assert_eq!(
        versions,
        vec![rustls::ProtocolVersion::TLSv1_3, rustls::ProtocolVersion::TLSv1_2,]
    );
    let _ = tls_config().expect("the shared TLS roots load");
}
