//! The Rust half of the model-call parity bench (`tools/parity_modelcalls.py`).
//!
//! The comparison is with upstream's pure functions (`providers.iter_sse`, `providers.read_stream`,
//! `Chat.read_stream`, `Anthropic.relay`), which import fine on Windows — only `cli.py` refuses win32. That makes the
//! layer where the port had real defects (SSE framing, stream assembly, end-of-stream handling, the WebSocket frame)
//! machine-comparable instead of relying on a human reading two implementations.
//!
//! Input: one JSON object per line on stdin. Output: one JSON object per line, in the same order.
//!
//! ```text
//! {"op": "iter_sse", "body": "<SSE bytes>"}                 -> {"events": [{"event", "data"}]}
//! {"op": "responses", "body": "..."}                        -> {"reply": {items, usage, status}} | {"error": …}
//! {"op": "chat", "body": "..."}                             -> {"reply": <assistant message>} | {"error": …}
//! {"op": "anthropic_relay", "events": [<event objects>]}     -> {"events": [[kind, data], …]}
//! {"op": "ws", "body": "<request frame>", "frames": [...]}   -> {"request", "reply", "events"} | {"error": …}
//! ```
//!
//! `ws` runs the real client against a real loopback WebSocket server that replays `frames`, so the frame the port
//! sends and the reply it assembles are both observed rather than simulated.
//!
//! Run: `cargo run -q -p freehand-providers --example parity_stream < cases.jsonl`

use std::io::{self, BufRead, Write};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use freehand_providers::error::ModelError;
use freehand_providers::responses_stream::{self, ResponsesStreamError};
use freehand_providers::ws::{self, Request, SocketAttempt, TransportState, WsSetting};
use freehand_providers::{send, sse};
use tokio_util::sync::CancellationToken;

fn events(body: &str) -> Value {
    let events: Vec<Value> = sse::iter_sse(body)
        .into_iter()
        .map(|event| json!({"event": event.event, "data": event.data}))
        .collect();
    json!({ "events": events })
}

/// The projection the runtime itself uses (`ModelReply::response`): the final response's `output`, `usage` and
/// `status`. Upstream returns the whole response object; comparing these three is what the loop and the cleanup layer
/// read, and it keeps the comparison about behaviour rather than about fields neither side sets.
fn responses(body: &str) -> Value {
    match responses_stream::assemble(sse::iter_sse(body).into_iter()) {
        Ok(reply) => json!({
            "reply": {
                "items": reply.items,
                "usage": reply.usage,
                "status": reply.status,
            }
        }),
        Err(error) => match error {
            ResponsesStreamError::Interrupted(interrupted) => json!({
                "error": {"kind": "interrupted", "message": interrupted.0}
            }),
            ResponsesStreamError::Failure(failure) => json!({
                "error": {
                    "kind": "failure",
                    "code": failure.code,
                    "message": failure.message,
                }
            }),
        },
    }
}

fn chat(body: &str) -> Value {
    match send::chat_assemble_stream(body, None) {
        Ok(reply) => json!({ "reply": reply }),
        Err(error) => model_error(&error),
    }
}

/// `Anthropic.relay`: the Responses event names and payloads the display receives for each streamed SDK event.
fn anthropic_relay(case: &Value) -> Value {
    let frames: Vec<(String, Value)> = case
        .get("events")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    // Two shapes are accepted: the raw SDK event (`{"type": …}`), which is what upstream's `relay`
                    // receives, and a `{"event", "data"}` wrapper for an SSE-shaped frame.
                    let data = item.get("data").cloned().unwrap_or_else(|| item.clone());
                    let name = item
                        .get("event")
                        .and_then(Value::as_str)
                        .or_else(|| data.get("type").and_then(Value::as_str))
                        .map(str::to_string)
                        .unwrap_or_default();
                    (name, data)
                })
                .collect()
        })
        .unwrap_or_default();
    // The observer is `Fn`: it may be called from the relay loop more than once, so the sink is interior-mutable.
    let relayed: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
    let observer = |kind: &str, data: Value| {
        relayed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(json!([kind, data]));
    };
    send::anthropic_relay(&frames, Some(&observer));
    let relayed = relayed.into_inner().unwrap_or_default();
    json!({ "events": relayed })
}

/// Drive the real WebSocket client against a loopback server that replays `frames`.
///
/// The server records the first text frame it receives (the request) and answers with the script; the client is the
/// production one ([`ws::try_call_over_socket`]), so the frame the port builds and the reply it assembles are both
/// observed, not simulated.
fn ws_case(case: &Value) -> Value {
    let raw = case.get("body").and_then(Value::as_str).unwrap_or("{}");
    // The frame the socket carries is the rewritten body (`providers._abortable_opener.wrap_create.create`): `stream`/`background` removed and
    // `type: response.create` appended. Upstream does that inside `send_ws`, so this side must do it before the client
    // sees the body — otherwise the comparison would be between two different frames.
    let body = match serde_json::from_str::<Value>(raw) {
        Ok(value) => send::ws_request_payload(&value),
        Err(_) => raw.to_string(),
    };
    let frames: Vec<String> = case
        .get("frames")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(Value::to_string).collect())
        .unwrap_or_default();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return json!({"error": {"kind": "runtime", "message": error.to_string()}}),
    };
    runtime.block_on(async move {
        let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => return json!({"error": {"kind": "bind", "message": error.to_string()}}),
        };
        let addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(error) => return json!({"error": {"kind": "addr", "message": error.to_string()}}),
        };
        let server = tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return String::new();
            };
            let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                return String::new();
            };
            let mut request = String::new();
            while let Some(message) = socket.next().await {
                match message {
                    Ok(Message::Text(text)) => {
                        request = text.to_string();
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
            for frame in frames {
                if socket.send(Message::Text(frame)).await.is_err() {
                    break;
                }
            }
            let _ = socket.close(None).await;
            request
        });
        let url = format!("ws://{addr}/v1/responses");
        let request = Request {
            url: &url,
            headers: &[],
            body: &body,
            stall: Duration::from_secs(5),
        };
        let token = CancellationToken::new();
        let mut state = TransportState::new();
        let attempt =
            ws::try_call_over_socket(&mut state, Some(WsSetting::On), true, &request, &token, &|| Vec::new()).await;
        let request_frame = server.await.unwrap_or_default();
        match attempt {
            Ok(SocketAttempt::Done(result)) => {
                let items: Vec<Value> = result
                    .reply
                    .items
                    .iter()
                    .filter_map(|item| serde_json::from_str::<Value>(item).ok())
                    .collect();
                let relayed: Vec<Value> = result
                    .events
                    .iter()
                    .map(|event| {
                        let data = event.json().unwrap_or(Value::Null);
                        json!([data.get("type").cloned().unwrap_or(Value::Null), data])
                    })
                    .collect();
                json!({
                    "request": request_frame,
                    "reply": {
                        "items": items,
                        "usage": {
                            "input_tokens": result.reply.usage.input_tokens,
                            "output_tokens": result.reply.usage.output_tokens,
                        },
                    },
                    "events": relayed,
                })
            }
            Ok(SocketAttempt::UseHttp(_)) => {
                json!({"error": {"kind": "fallback", "message": "the socket was not used"}})
            }
            // The two verdicts upstream distinguishes: a service-reported failure keeps its code (the retry gate reads
            // it), an unusable socket is just a sentence.
            Err(ws::SocketError::Failure(failure)) => json!({
                "error": {"kind": "failure", "code": failure.code, "message": failure.message}
            }),
            Err(ws::SocketError::Status(error)) => json!({
                "error": {"kind": "status", "code": error.code(), "message": error.display_message()}
            }),
            Err(error) => json!({"error": {"kind": "socket", "code": Value::Null, "message": format!("{error}")}}),
        }
    })
}

fn model_error(error: &ModelError) -> Value {
    // `ModelError` does not keep upstream's exception class, so the kind is inferred the way the send layer reports
    // it: a 200 with no status is an interrupted stream (`interrupted()`), anything else was the service's failure.
    let kind = if error.status() == 200 {
        "interrupted"
    } else {
        "failure"
    };
    json!({
        "error": {
            "kind": kind,
            "code": error.code(),
            "message": error.display_message(),
        }
    })
}

fn main() {
    let stdin = io::stdin();
    let mut out = io::BufWriter::new(io::stdout());
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let case: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"error": {"kind": "bad-input", "message": error.to_string()}})
                );
                continue;
            }
        };
        let body = case.get("body").and_then(Value::as_str).unwrap_or_default();
        let answer = match case.get("op").and_then(Value::as_str).unwrap_or_default() {
            "iter_sse" => events(body),
            "responses" => responses(body),
            "chat" => chat(body),
            "anthropic_relay" => anthropic_relay(&case),
            "ws" => ws_case(&case),
            other => json!({"error": {"kind": "bad-op", "message": other}}),
        };
        let _ = writeln!(out, "{answer}");
    }
    let _ = out.flush();
}
