//! Reply assembly: the dispatch by provider, the Responses stream state fed while reading, and the shared
//! normalised-reply / JSON-reply checks.

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::anthropic::AnthropicStreamError;
use crate::chat::py_truthy;
use crate::error::{ModelError, StreamFailure};
use crate::jsonpy;
use crate::provider::Provider;
use crate::responses_stream::{self, ResponsesStreamError};
use crate::sse;
use crate::transport::Response;
use freehand_core::event_kind::EventKind;
use freehand_core::py::py_str;

use super::anthropic_reply::{anthropic_reply, anthropic_reply_prepared, AnthropicStreamState};
use super::chat_stream::chat_reply;
use super::config::{emit_stream, SendReply};

/// The reply of a streamed call assembled incrementally while the body was read. `send_with_observer` builds it
/// through the streaming callback and hands it to [`reply`] instead of a second parse of the raw body.
#[allow(clippy::large_enum_variant)] // one stream state lives at a time; boxing would add indirection on every event
pub(super) enum PreparedReply {
    Responses(ResponsesStreamState),
    Chat(Value),
    Anthropic(AnthropicStreamState),
}

/// Incremental state for a streamed Responses reply, fed by `send_with_observer`'s streaming callback so the reply
/// is assembled while the body arrives (no buffered raw body + parsed event list kept at once).
pub(super) struct ResponsesStreamState {
    assembler: responses_stream::Assembler,
    final_response: Value,
    outcome: Option<Result<responses_stream::Reply, ResponsesStreamError>>,
    stopped: bool,
}

impl ResponsesStreamState {
    pub(super) fn new() -> Self {
        Self {
            assembler: responses_stream::Assembler::new(),
            final_response: json!({}),
            outcome: None,
            stopped: false,
        }
    }

    /// Feed one parsed event, mirroring `responses_reply`'s single pass: `[DONE]` or a terminal outcome stops
    /// assembly; the callback emits to the observer.
    pub(super) fn feed(&mut self, event: &sse::SseEvent, payload: &Value) {
        if self.stopped {
            return;
        }
        if event.data.trim() == "[DONE]" {
            self.stopped = true;
            return;
        }
        let kind = payload
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| event.event.clone())
            .unwrap_or_default();
        if EventKind::is_completed(kind.as_str()) {
            self.final_response = match payload.get("response") {
                Some(Value::Object(object)) => Value::Object(object.clone()),
                _ => json!({}),
            };
        }
        self.outcome = self.assembler.feed_payload(event, payload);
        if self.outcome.is_some() {
            self.stopped = true;
        }
    }

    /// `[DONE]` ends the stream (upstream's `break`): nothing after it is assembled.
    pub(super) fn stop(&mut self) {
        self.stopped = true;
    }

    fn into_parts(mut self) -> (Result<responses_stream::Reply, ResponsesStreamError>, Value) {
        let outcome = match self.outcome.take() {
            Some(result) => result,
            None => self.assembler.finish(),
        };
        (outcome, self.final_response)
    }
}

/// Read the reply the way `_post` does: a stream when the content type says so, one JSON object otherwise.
pub(super) fn reply(
    provider: Provider,
    response: &Response,
    streamed: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
    used_ids: &HashSet<String>,
    prepared: Option<PreparedReply>,
) -> Result<SendReply, ModelError> {
    let content_type = response
        .headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    // `if "event-stream" in ctype or (body.get("stream") and "json" not in ctype)` (`providers.get`).
    let is_sse = content_type.contains("event-stream") || (streamed && !content_type.contains("json"));
    match provider {
        Provider::Responses => match (is_sse, prepared) {
            (true, Some(PreparedReply::Responses(state))) => {
                let (assembled, final_response) = state.into_parts();
                build_responses_reply(assembled, final_response)
            }
            _ => responses_reply(response, is_sse, observer),
        },
        Provider::Chat => match (is_sse, prepared) {
            (true, Some(PreparedReply::Chat(data))) => Ok(reply_from_normalised(&data)),
            _ => chat_reply(response, is_sse, observer, used_ids),
        },
        Provider::Anthropic => match (is_sse, prepared) {
            (true, Some(PreparedReply::Anthropic(state))) => anthropic_reply_prepared(state),
            _ => anthropic_reply(response, is_sse, observer),
        },
        // Unreachable: `send_with_observer` routes Copilot to the adapter. Reading the HTTP body as a normalised
        // reply keeps this match total without inventing behaviour a Copilot call could reach.
        Provider::Copilot => match response.json() {
            Ok(data) => Ok(reply_from_normalised(&data)),
            Err(error) => Err(error),
        },
    }
}

/// Responses: `read_stream` when streamed, `check_json_reply` either way (`providers.check_json_reply`).
///
/// `read_stream` (`providers.check_json_reply`) returns the final event's **whole** response object with `output` replaced
/// by the items it collected, which is how the streamed and buffered paths end up with the same normalised shape.
/// The Rust assembler only keeps items/usage/status, so the response object is read once more here: the model id,
/// the incomplete details and a refusal travel with the reply instead of being thrown away.
fn responses_reply(
    response: &Response,
    is_sse: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<SendReply, ModelError> {
    if !is_sse {
        let data = response.json()?;
        let data = check_json_reply(data, responses_complete)?;
        return Ok(send_reply_from_responses(&data));
    }
    // One pass over the body for all three readers: the relay (`read_stream` calls the listener for every event
    // it parses, *before* interpreting it, `providers.read_stream`), the final `response` object, and the assembler.
    let mut assembler = responses_stream::Assembler::new();
    let mut final_response = json!({});
    let mut outcome = None;
    for event in sse::iter_sse(&response.body) {
        // `if data.strip() == "[DONE]": break` (`providers._StallWatch.data`): the marker ends the stream.
        if event.data.trim() == "[DONE]" {
            break;
        }
        let Some(payload) = event.json() else {
            continue;
        };
        let kind = payload
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| event.event.clone())
            .unwrap_or_default();
        emit_stream(observer, &kind, payload.clone());
        // `final = dict(d.get("response") or {})` (`providers.get`), captured where it arrives.
        if EventKind::is_completed(kind.as_str()) {
            final_response = match payload.get("response") {
                Some(Value::Object(object)) => Value::Object(object.clone()),
                _ => json!({}),
            };
        }
        // `read_stream` returns on the finished event, so nothing after it is relayed or assembled.
        outcome = assembler.feed_payload(&event, &payload);
        if outcome.is_some() {
            break;
        }
    }
    let assembled = match outcome {
        Some(result) => result,
        None => assembler.finish(),
    };
    build_responses_reply(assembled, final_response)
}

/// The tail shared by both Responses SSE paths: write the assembled reply back into the final response object
/// and normalise it.
fn build_responses_reply(
    assembled: Result<responses_stream::Reply, ResponsesStreamError>,
    mut final_response: Value,
) -> Result<SendReply, ModelError> {
    let assembled = assembled.map_err(responses_stream_error)?;
    final_response["status"] = json!(assembled.status);
    // `if items: final["output"] = [...]` (`providers.read_stream`): an empty collection leaves the response's own
    // output in place — and when the service sent none either, the key is written as `[]` so the completeness
    // check below sees a list rather than an absent field.
    if !assembled.items.is_empty() || final_response.get("output").is_none() {
        final_response["output"] = Value::Array(assembled.items);
    }
    final_response["usage"] = assembled.usage;
    let data = check_json_reply(final_response, responses_complete)?;
    Ok(send_reply_from_responses(&data))
}

fn send_reply_from_responses(data: &Value) -> SendReply {
    let items = data
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    SendReply {
        items,
        usage: data.get("usage").cloned().unwrap_or(Value::Null),
        status: data.get("status").map(py_str).unwrap_or_else(|| "completed".into()),
        ..SendReply::default()
    }
    .with_extras(data)
}

/// A provider reply already in upstream's normalised shape (`Chat.from_json`/`read_stream`, and the Copilot adapter's
/// `result`) as the [`SendReply`] the call layer consumes.
///
/// Upstream's contract is one object for all of these: `output` is the assistant message (Chat-shaped for Chat and
/// Copilot), `usage` the Responses-shaped counters, `status` `completed`/`incomplete`, and the four extras are present
/// only when truthy. Reading it once here is what keeps Copilot from growing a third copy of that reading.
pub(crate) fn reply_from_normalised(data: &Value) -> SendReply {
    let output = data.get("output").cloned().unwrap_or(Value::Null);
    reply_with_items(vec![output], data)
}

/// The shared reply constructor behind [`reply_from_normalised`] and the WebSocket path: `items` are already the
/// provider-shaped output items and `data` is the normalised response object (`status`, `usage` and the extras).
pub(super) fn reply_with_items(items: Vec<Value>, data: &Value) -> SendReply {
    SendReply {
        items,
        usage: data.get("usage").cloned().unwrap_or(Value::Null),
        status: data.get("status").map(py_str).unwrap_or_else(|| "completed".into()),
        ..SendReply::default()
    }
    .with_extras(data)
}

/// `check_json_reply` (`providers.check_json_reply`): an HTTP 200 may still carry a failure or an unfinished reply.
///
/// Public because it is the contract `docs/02-runtime-providers.md` §14 names: a caller that reads a JSON reply
/// itself (a gateway adapter, the WebSocket path, a test) must reach the same three verdicts — not an object, an
/// `error` body, an incomplete body in the provider's own sense — instead of re-implementing them.
pub fn check_json_reply(data: Value, complete: impl Fn(&Value) -> bool) -> Result<Value, ModelError> {
    if !data.is_object() {
        return Err(interrupted(format!(
            "the API returned {} instead of a response object",
            py_type_name(&data)
        )));
    }
    if let Some(error) = data.get("error").filter(|value| py_truthy(value)) {
        let error = if error.is_object() {
            error.clone()
        } else {
            json!({"message": py_str(error)})
        };
        let code = ["code", "type"]
            .iter()
            .find_map(|key| error.get(*key).filter(|value| py_truthy(value)))
            .map(py_str);
        let body = jsonpy::dumps_ascii(&json!({"error": error}));
        return Err(from_stream_failure(&StreamFailure::new(code, body)));
    }
    if !complete(&data) {
        let printed: String = jsonpy::dumps_ascii(&data).chars().take(500).collect();
        return Err(interrupted(format!(
            "the API returned an unfinished response: {printed}"
        )));
    }
    Ok(data)
}

/// `status in ("completed", "incomplete") and isinstance(d.get("output", []), list)` (`providers.get`).
///
/// The `output` value must be a JSON array: a string, a number, `null` — or a missing key — is not a finished
/// response, and an [`StreamInterrupted`] makes the call layer retry instead of keeping a partial reply.
///
/// **Deliberate tightening:** upstream's `d.get("output", [])` supplies `[]` for a *missing* key, so strictly speaking
/// Python accepts an absent `output`. That default is what let the previous `map_or(true, …)` treat a body cut short
/// after `{"status": "completed"` as whole, which is the failure the audit named. The key must therefore be present
/// *and* a list here; no compliant service omits it (`read_stream` always writes it, and a buffered reply without it
/// has no items to keep), so the only behaviour this changes is the one that should change.
pub(super) fn responses_complete(data: &Value) -> bool {
    let status = data.get("status").and_then(Value::as_str);
    matches!(status, Some("completed") | Some("incomplete")) && data.get("output").is_some_and(Value::is_array)
}

/// A stream the service reported a failure inside (`StreamFailure`): retryable, so a usage-limit code keeps the `429`
/// status the call layer gives it (`agent.StreamFailure`).
pub(super) fn from_stream_failure(error: &StreamFailure) -> ModelError {
    let status = if error.code.as_deref() == Some(crate::retry::USAGE_LIMIT_CODE) {
        429
    } else {
        200
    };
    // The wait the service asked for rides on the failure in both shapes (`providers.StreamFailure.__init__`); leaving it out here
    // is what made `agent.StreamFailure`'s "came back with a Retry-After" branch unreachable for stream failures.
    let mapped = ModelError::new(status, error.message.clone()).with_retry_after(error.retry_after);
    // `StreamFailure.code` is the service's own code, and the retry gate keys on it (`retry::stream_failure_parts_
    // retryable`). `ModelError::new` guesses a code out of the body, but this body is the *rendered* message
    // (`"code: {json}"`), not JSON, so the guess always missed and every stream failure lost its code.
    mapped.with_code(error.code.clone())
}

pub(super) fn interrupted(message: String) -> ModelError {
    ModelError::new(200, message)
}

pub(super) fn responses_stream_error(error: ResponsesStreamError) -> ModelError {
    match error {
        ResponsesStreamError::Interrupted(error) => interrupted(error.0),
        ResponsesStreamError::Failure(error) => from_stream_failure(&error),
    }
}

pub(super) fn anthropic_stream_error(error: AnthropicStreamError) -> ModelError {
    match error {
        AnthropicStreamError::Interrupted(error) => interrupted(error.0),
        AnthropicStreamError::Failure(error) => from_stream_failure(&error),
    }
}

/// `type(data).__name__` for the shapes a reply can take (`providers._StallWatch.data`).
fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_i64() || number.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}
