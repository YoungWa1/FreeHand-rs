//! Assembling a streamed Responses call into the object a non-streamed call returns.
//!
//! Ported from `read_stream` (`providers.read_stream`). Only complete items count: the text, the
//! function-call arguments and the reasoning summary travel as deltas for the interface (`agent._on_stream`,
//! `agent.read_stream`), and the reply itself is built from `response.output_item.done` plus the final event. That is
//! why a stream cut before `response.completed` can only be an interruption, never a short reply.
//!
//! The branches, in the order upstream checks them (`providers.py` line numbers):
//!
//! | line | event kind | effect here |
//! |------|------------|-------------|
//! | 106 | `data == "[DONE]"` | stop reading; upstream's `break` leaves the loop without a reply |
//! | 108-111 | unparseable JSON | skipped, not an error |
//! | 112 | — | `kind = d["type"] or event or ""`: the payload's `type` wins over the SSE `event:` name |
//! | 115-116 | `response.output_item.done` | the item is kept with its `output_index` (missing index = current count) |
//! | 117-121 | `response.completed`, `response.incomplete` | the reply: that event's `response` object, its `output` overridden by the kept items when there are any |
//! | 122-124 | `response.failed` | `StreamFailure`, code `response.error.code`, body `{"error": <error>}` |
//! | 125-126 | `error` | `StreamFailure`, code `d["code"]` else `d["error"]["code"]`, body the event's raw `data` |
//! | 127 | end of stream | `StreamInterrupted("the stream ended before response.completed")` |
//!
//! `response.incomplete` **is** a finished call upstream (`send` accepts both statuses, `providers.StreamInterrupted`): it
//! returns the reply with `status: "incomplete"`, and the reason stays in the response object that was streamed to
//! the person, not in this [`Reply`].
//!
//! Not carried here, because upstream keeps them out of the assembled object:
//!
//! * `response.output_text.delta` — display text (`agent.Agent._on_stream`); the message item already holds the whole text.
//! * `response.function_call_arguments.delta` / `.done` — the fragments are for display; the arguments come from the
//!   `function_call` item in `response.output_item.done`, already a complete JSON string.
//! * `response.reasoning_summary_text.delta` / `response.reasoning_summary_part.done` — the summary is accumulated
//!   for the trace (`agent.Agent._on_stream`); the `reasoning` item carries it in `summary` plus `encrypted_content`.
//!
//! Those events still reach the caller through the same iterator, so a listener can be built on top without a second
//! parse; [`assemble`] simply does not let them change the reply.

use serde_json::{Map, Value};

use crate::chat::py_truthy;
use crate::error::{StreamFailure, StreamInterrupted};
use crate::jsonpy;
use crate::sse::SseEvent;

/// What upstream's `read_stream` returns: the output items, the usage the final event carried, and its status.
///
/// `usage` is the response object's own `usage` value, mapped nowhere — `input_tokens_details.cached_tokens`,
/// `output_tokens_details.reasoning_tokens` and the rest keep the exact shape the service sent (`providers.read_stream`
/// copies the response object; it never renames a field). A service that omits it leaves [`Value::Null`].
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub items: Vec<Value>,
    pub usage: Value,
    pub status: Option<String>,
}

/// Why a stream produced no [`Reply`].
///
/// The two kinds are as different as they are in Python: a [`StreamFailure`] came with an error the service named
/// (retryable, shown as `code: body`), an [`StreamInterrupted`] means the bytes stopped early (the call is retried
/// rather than the partial reply kept).
#[derive(Debug, Clone, PartialEq)]
pub enum ResponsesStreamError {
    Interrupted(StreamInterrupted),
    Failure(StreamFailure),
}

impl From<StreamInterrupted> for ResponsesStreamError {
    fn from(error: StreamInterrupted) -> Self {
        Self::Interrupted(error)
    }
}

impl From<StreamFailure> for ResponsesStreamError {
    fn from(error: StreamFailure) -> Self {
        Self::Failure(error)
    }
}

impl std::fmt::Display for ResponsesStreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Interrupted(error) => error.fmt(f),
            Self::Failure(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ResponsesStreamError {}

/// The message upstream raises at `providers.read_stream`, character for character.
const INTERRUPTED: &str = "the stream ended before response.completed";

/// Assemble the stream, telling a service-reported failure apart from a cut connection.
///
/// This is the precise form of [`assemble_stream`]; prefer it when the caller's retry policy depends on the
/// difference (`StreamFailure` is not an interruption).
pub fn assemble(events: impl Iterator<Item = SseEvent>) -> Result<Reply, ResponsesStreamError> {
    let mut assembler = Assembler::new();
    for event in events {
        if let Some(outcome) = assembler.feed(&event) {
            return outcome;
        }
    }
    assembler.finish()
}

/// The incremental form of [`assemble`]: one event in, the outcome once the stream ends.
///
/// The buffered callers (`send.rs`'s `responses_reply`) need the same event three ways — relayed to the observer,
/// scanned for the final response object, and assembled — and building three `iter_sse` passes over the whole body was
/// the port's single largest avoidable cost on a long reply. This lets a caller do all three in one pass and feed the
/// payload it already parsed.
pub struct Assembler {
    items: Vec<(i64, Value)>,
}

impl Default for Assembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Assembler {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    /// Feed one event, parsing its payload. `None` means "keep reading"; `Some` is the stream's outcome.
    pub fn feed(&mut self, event: &SseEvent) -> Option<Result<Reply, ResponsesStreamError>> {
        // `if data.strip() == "[DONE]": break` (`providers._StallWatch.data`) — the marker ends the stream either way, and
        // leaving the loop without a final event is an interruption, not an empty reply.
        if event.data.trim() == "[DONE]" {
            return Some(self.finish());
        }
        // `except json.JSONDecodeError: continue` (`providers.read_stream`): a bad block is skipped, never fatal.
        let payload = event.json()?;
        self.feed_payload(event, &payload)
    }

    /// Feed one event whose payload the caller already parsed, so a single pass can serve every reader.
    pub fn feed_payload(&mut self, event: &SseEvent, payload: &Value) -> Option<Result<Reply, ResponsesStreamError>> {
        // `kind = d.get("type") or event or ""` (`providers.get`): a falsy `type` falls back to the SSE name.
        let kind = match payload.get("type").filter(|value| py_truthy(value)) {
            Some(value) => python_str(value),
            None => event.event.clone().unwrap_or_default(),
        };

        match kind.as_str() {
            // `providers.read_stream` — the only source of output items.
            "response.output_item.done" => {
                if let Some(item) = payload.get("item").filter(|value| value.is_object()) {
                    // `int(d.get("output_index", len(items)))`: the default is the running count, and Python's
                    // `int()` also accepts a numeric string, a float literal and a bool. The shared core
                    // `py_int` is that conversion; a value Python would reject (null, an object) falls back to
                    // the count here rather than panicking.
                    let index = payload
                        .get("output_index")
                        .and_then(freehand_core::py::py_int)
                        .unwrap_or(self.items.len() as i64);
                    self.items.push((index, item.clone()));
                }
            }

            // `providers.read_stream` — a finished call, whether it completed or was cut by the service's own limit.
            "response.completed" | "response.incomplete" => {
                return Some(Ok(assemble_reply(payload, std::mem::take(&mut self.items))));
            }

            // `providers.StreamFailure` — `StreamFailure(err.get("code"), json.dumps({"error": err}))`.
            "response.failed" => return Some(Err(failed_response(payload).into())),

            // `providers.StreamFailure` — `StreamFailure(d.get("code") or d["error"]["code"], data)`, the raw payload.
            "error" => return Some(Err(failed_event(payload, event).into())),

            // Display-only branches (`agent.StreamFailure`): the items above already hold the finished text, arguments
            // and summary. Listing them keeps the port's event map complete and says why they change nothing.
            "response.created"
            | "response.in_progress"
            | "response.output_item.added"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.output_text.delta"
            | "response.output_text.done"
            | "response.function_call_arguments.delta"
            | "response.function_call_arguments.done"
            | "response.reasoning_summary_part.added"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_summary_part.done" => {}

            // An unknown kind is ignored upstream too: only the branches above can end the loop.
            _ => {}
        }
        None
    }

    /// The stream ended with no terminal event: an interruption, not a short reply.
    pub fn finish(&self) -> Result<Reply, ResponsesStreamError> {
        Err(StreamInterrupted(INTERRUPTED.to_string()).into())
    }
}

/// The M2 signature: the reply, or an interruption.
///
/// `read_stream`'s two failure kinds are collapsed into [`StreamInterrupted`] here, so use [`assemble`] when the
/// difference matters. The message text is the same in both entries.
pub fn assemble_stream(events: impl Iterator<Item = SseEvent>) -> Result<Reply, StreamInterrupted> {
    assemble(events).map_err(|error| match error {
        ResponsesStreamError::Interrupted(error) => error,
        ResponsesStreamError::Failure(error) => StreamInterrupted(error.message),
    })
}

/// `final = dict(d.get("response") or {})`, with the collected items as its `output` (`providers.get`).
fn assemble_reply(payload: &Value, mut items: Vec<(i64, Value)>) -> Reply {
    let mut response: Map<String, Value> = payload
        .get("response")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if !items.is_empty() {
        // `sorted(items, key=lambda p: p[0])` is stable, and Rust's `sort_by_key` is too.
        items.sort_by_key(|pair| pair.0);
        response.insert(
            "output".into(),
            Value::Array(items.into_iter().map(|pair| pair.1).collect()),
        );
    }

    // The response object's `output` when no `response.output_item.done` arrived: a service may repeat the whole
    // message in the final event. A non-list value has no `Vec<Value>` form, so it reads as no items.
    let items = response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Reply {
        items,
        usage: response.get("usage").cloned().unwrap_or(Value::Null),
        status: response.get("status").and_then(Value::as_str).map(str::to_string),
    }
}

/// `StreamFailure(err.get("code"), json.dumps({"error": err}))` (`providers.StreamFailure`).
fn failed_response(payload: &Value) -> StreamFailure {
    // `err = (d.get("response") or {}).get("error") or {}` — a falsy or non-object error reads as `{}`.
    let error = payload
        .get("response")
        .and_then(Value::as_object)
        .and_then(|response| response.get("error"))
        .filter(|value| value.is_object() && py_truthy(value))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    // `err.get("code")` is stored as-is, never merged into the message: the retry rule reads this field.
    let code = error.get("code").filter(|value| py_truthy(value)).map(python_str);
    // `json.dumps` defaults to `ensure_ascii=True`, so the body escapes non-ASCII exactly like upstream.
    let body = jsonpy::dumps_ascii(&json_error(&error));
    StreamFailure::new(code, body)
}

/// `StreamFailure(d.get("code") or (d.get("error") or {}).get("code"), data)` (`providers.StreamFailure`).
fn failed_event(payload: &Value, event: &SseEvent) -> StreamFailure {
    let code = payload
        .get("code")
        .filter(|value| py_truthy(value))
        .or_else(|| {
            payload
                .get("error")
                .and_then(Value::as_object)
                .and_then(|error| error.get("code"))
                .filter(|value| py_truthy(value))
        })
        .map(python_str);
    // The body is the raw `data` string — upstream passes it through untouched, not re-serialised.
    StreamFailure::new(code, &event.data)
}

fn json_error(error: &Value) -> Value {
    let mut wrapper = Map::new();
    wrapper.insert("error".into(), error.clone());
    Value::Object(wrapper)
}

/// `str(x)` for the scalar shapes an event code or kind can take.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::iter_sse;

    fn body() -> &'static str {
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n\
         event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\"}]}}\n\n\
         event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":3,\"output_tokens\":2},\"output\":[]}}\n\n"
    }

    /// The incremental form and the whole-body form are one implementation: feeding event by event must land on the
    /// same reply, including the items collected before the terminal event.
    #[test]
    fn feeding_one_event_at_a_time_matches_assemble() {
        let expected = assemble(iter_sse(body()).into_iter()).expect("the fixture completes");
        let mut assembler = Assembler::new();
        let mut outcome = None;
        for event in iter_sse(body()) {
            outcome = assembler.feed(&event);
            if outcome.is_some() {
                break;
            }
        }
        let got = match outcome {
            Some(result) => result.expect("the fixture completes"),
            None => assembler.finish().expect("the fixture completes"),
        };
        assert_eq!(got, expected);
        assert_eq!(got.items.len(), 1);
        assert_eq!(got.status.as_deref(), Some("completed"));
    }

    /// `read_stream` returns on the finished event, so a failure frame *after* it is never read. The old buffered
    /// readers walked the whole body here, which is the behaviour difference this test pins down.
    #[test]
    fn a_terminal_event_ends_the_stream_even_when_more_frames_follow() {
        let body = "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[]}}\n\n\
                    data: {\"type\":\"error\",\"code\":\"boom\"}\n\n";
        let reply = assemble(iter_sse(body).into_iter()).expect("the completed frame comes first");
        assert_eq!(reply.status.as_deref(), Some("completed"));
    }

    /// The interruption message is upstream's, whichever entry point reaches it.
    #[test]
    fn an_unfinished_stream_is_an_interruption_not_an_empty_reply() {
        let error = assemble(iter_sse("data: {\"type\":\"response.created\"}\n\n").into_iter()).unwrap_err();
        assert_eq!(
            error,
            ResponsesStreamError::Interrupted(StreamInterrupted(INTERRUPTED.to_string()))
        );
    }
}
