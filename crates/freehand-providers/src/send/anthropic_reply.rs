//! Anthropic reply assembly: the incremental stream state (shared relay + assembler), the buffered reply reader
//! and the relay entry point.

use serde_json::{json, Map, Value};

use crate::anthropic::{self, AnthropicStreamError};
use crate::anthropic_cache::{Relay, RelayEmit};
use crate::error::ModelError;
use crate::sse;
use crate::transport::Response;
use freehand_core::event_kind::EventKind;
use freehand_core::py::{py_int, py_str, truthy as py_truthy};

use super::config::{emit_stream, SendReply};
use super::reply::anthropic_stream_error;

/// State fed by the streaming callback for an Anthropic reply: the shared [`Relay`], the incremental
/// [`anthropic::StreamAssembler`] and the two fields only `message_start` / `message_delta` carry.
pub(super) struct AnthropicStreamState {
    relay: Relay,
    assembler: anthropic::StreamAssembler,
    assembler_error: Option<AnthropicStreamError>,
    model: Option<Value>,
    stop_details: Value,
}

impl AnthropicStreamState {
    pub(super) fn new() -> Self {
        Self {
            relay: Relay::new(),
            assembler: anthropic::StreamAssembler::new(),
            assembler_error: None,
            model: None,
            stop_details: Value::Null,
        }
    }

    /// Feed one parsed event. The relay emits to `observer`; the assembler stops at its first error while the
    /// relay and metadata keep following the stream (matching the buffered pass, where the relay saw every event
    /// before `assemble_stream` failed).
    pub(super) fn feed(&mut self, name: &str, data: &Value, observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>) {
        for emit in self.relay.relay_named(name, data) {
            if let RelayEmit::Stream { event, data } = emit {
                emit_stream(observer, event, data);
            }
        }
        if self.assembler_error.is_none() {
            if let Err(error) = self.assembler.feed(name, data) {
                self.assembler_error = Some(error);
            }
        }
        let event_type = data.get("type").and_then(Value::as_str).unwrap_or("");
        if EventKind::from_str(event_type) == Some(EventKind::MessageStart) && self.model.is_none() {
            if let Some(model) = data.get("message").and_then(|message| message.get("model")) {
                self.model = Some(model.clone());
            }
        }
        if EventKind::from_str(event_type) == Some(EventKind::MessageDelta) {
            if let Some(stop) = data
                .get("delta")
                .and_then(|delta| delta.get("stop_details"))
                .or_else(|| data.get("stop_details"))
                .filter(|value| py_truthy(value))
            {
                self.stop_details = stop.clone();
            }
        }
    }
}

/// The streamed Anthropic reply from incremental state: `model` from `message_start`, `stop_details` from
/// `message_delta`, and the assembled blocks.
pub(super) fn anthropic_reply_prepared(state: AnthropicStreamState) -> Result<SendReply, ModelError> {
    if let Some(error) = state.assembler_error {
        return Err(anthropic_stream_error(error));
    }
    let assembled = state.assembler.finish().map_err(anthropic_stream_error)?;
    Ok(anthropic_stream_reply(
        assembled,
        state.model.unwrap_or(Value::Null),
        state.stop_details,
    ))
}

/// The shared tail of the streamed Anthropic paths.
fn anthropic_stream_reply(assembled: anthropic::Reply, model: Value, stop_details: Value) -> SendReply {
    let stop = assembled.stop_reason.clone();
    let data = json!({
        "model": model,
        "stop_reason": stop,
        "stop_details": stop_details,
    });
    let mut reply = SendReply {
        items: assembled.items,
        usage: assembled.usage,
        status: anthropic_status(stop.as_deref()),
        ..SendReply::default()
    };
    // `incomplete_details` and `refusal` are derived from the stop reason the same way for both paths.
    let derived = anthropic_extras(&data);
    reply.model = derived.0;
    reply.stop_reason = derived.1;
    reply.incomplete_details = derived.2;
    reply.refusal = derived.3;
    reply.input_transformations = assembled.input_transformations;
    reply
}

/// Anthropic: the SDK always streams (`providers.Anthropic`), so a buffered reply is only what a compliant gateway
/// never sends — mapped the same way when it does.
///
/// The normalised object `Anthropic.send` returns (`providers.Anthropic.send`) carries `model`, `stop_reason`,
/// `incomplete_details` (`{"reason": stop, "stop_details": …}` for three stop reasons) and `refusal`
/// (`{"type": "refusal"}` or the service's own `stop_details`). The SDK's assembled message exposes all four; the
/// Rust assembler keeps only `stop_reason`, so the two streamed events that carry the rest are read here:
/// `message_start` has the model, `message_delta` has `stop_details`.
pub(super) fn anthropic_reply(
    response: &Response,
    is_sse: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<SendReply, ModelError> {
    if is_sse {
        // One pass over the body: relay, metadata and the incremental assembler all consume the same parsed event,
        // with no `Vec<(name, payload)>` of the whole stream kept beside the raw body.
        let mut state = AnthropicStreamState::new();
        for event in sse::iter_sse(&response.body) {
            if let Some(payload) = event.json() {
                state.feed(event.event.as_deref().unwrap_or(""), &payload, observer);
            }
        }
        return anthropic_reply_prepared(state);
    }
    let data = response.json()?;
    let content = data
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let items = if content.is_empty() {
        Vec::new()
    } else {
        vec![json!({"role": "assistant", "content": content})]
    };
    let stop = data
        .get("stop_reason")
        .filter(|value| py_truthy(value))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut reply = SendReply {
        items,
        usage: anthropic_usage(&data),
        status: anthropic_status(stop.as_deref()),
        ..SendReply::default()
    };
    reply.model = data.get("model").filter(|value| py_truthy(value)).cloned();
    let derived = anthropic_extras(&data);
    reply.incomplete_details = derived.2;
    reply.refusal = derived.3;
    reply.stop_reason = stop;
    reply.input_transformations = data
        .get("input_transformations")
        .filter(|value| !value.is_null())
        .cloned();
    Ok(reply)
}

/// The SDK's `for event in stream: relay(...)` loop (`providers.Anthropic.relay`), over frames already parsed.
///
/// Public because the parity bench drives it directly (`tools/parity_modelcalls.py`): upstream's `Anthropic.relay`
/// maps SDK events to the Responses event names the display understands, and comparing the two needs the same entry
/// point here rather than a test-only copy. It is the relay the streaming path uses.
pub fn anthropic_relay(events: &[(String, Value)], observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>) {
    let mut relay = Relay::new();
    for (name, data) in events {
        for emit in relay.relay_named(name, data) {
            if let RelayEmit::Stream { event, data } = emit {
                emit_stream(observer, event, data);
            }
        }
    }
}

/// `incomplete_details` and `refusal` from a stop reason, verbatim from `providers._StallWatch.stop`:
///
/// * `details = {"reason": stop, **({"stop_details": …} if data.get("stop_details") else {})}`;
/// * `incomplete_details = details` for `max_tokens`, `refusal`, `model_context_window_exceeded`, else `None`;
/// * `refusal = (data.get("stop_details") or {"type": "refusal"}) if stop == "refusal" else None`.
///
/// Returns `(model, stop_reason, incomplete_details, refusal)` — the same quadruple as [`SendReply::extras`], so the
/// buffered and streamed paths cannot drift apart.
fn anthropic_extras(data: &Value) -> (Option<Value>, Option<String>, Option<Value>, Option<Value>) {
    let stop = data.get("stop_reason").filter(|value| py_truthy(value)).map(py_str);
    let mut details = Map::new();
    if let Some(stop) = &stop {
        details.insert("reason".into(), Value::String(stop.clone()));
    }
    if let Some(stop_details) = data.get("stop_details").filter(|value| py_truthy(value)) {
        details.insert("stop_details".into(), stop_details.clone());
    }
    let details = Value::Object(details);
    let truncated = matches!(
        stop.as_deref(),
        Some("max_tokens") | Some("refusal") | Some("model_context_window_exceeded")
    );
    let refusal = if stop.as_deref() == Some("refusal") {
        Some(
            data.get("stop_details")
                .filter(|value| py_truthy(value))
                .cloned()
                .unwrap_or_else(|| json!({"type": "refusal"})),
        )
    } else {
        None
    };
    (
        data.get("model").filter(|value| py_truthy(value)).cloned(),
        stop,
        truncated.then_some(details),
        refusal,
    )
}

/// `status = "incomplete" if stop in ("max_tokens", "model_context_window_exceeded") else "completed"`
/// (`providers._StallWatch.stop`).
fn anthropic_status(stop: Option<&str>) -> String {
    match stop {
        Some("max_tokens") | Some("model_context_window_exceeded") => "incomplete".into(),
        _ => "completed".into(),
    }
}

/// `Anthropic.send`'s usage mapping (`providers.Anthropic.send`): the cache counters are part of the input count.
pub(super) fn anthropic_usage(data: &Value) -> Value {
    let usage = data.get("usage").and_then(Value::as_object);
    let get = |key: &str| -> i64 { usage.and_then(|map| map.get(key)).and_then(py_int).unwrap_or(0) };
    let read = get("cache_read_input_tokens");
    let written = get("cache_creation_input_tokens");
    json!({
        "input_tokens": get("input_tokens") + read + written,
        "input_tokens_details": {"cached_tokens": read, "cache_write_tokens": written},
        "output_tokens": get("output_tokens"),
        "output_tokens_details": {"reasoning_tokens": 0},
    })
}
