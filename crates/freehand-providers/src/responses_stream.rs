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
use freehand_core::event_kind::EventKind;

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

/// `providers._ResponseItems` (0.2.0): the output items of one response, keyed so a replayed `output_item.done`
/// replaces the item at that index instead of adding a second copy.
///
/// Two things key it: a continuation re-emits items it already reported, and a chain of responses reuses index 0, so
/// appending by arrival order doubled the items — and made the same tool call run twice (#533/#570). An event with no
/// `output_index` has no identity to replace, so it is appended in arrival order, and a positional key never collides
/// with an indexed one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResponseItems {
    /// `(output_index, came_from_an_index)` → item, in insertion order. `finish` sorts by the index only and stably,
    /// which is what Python's `sorted(self.items, key=lambda k: k[0])` does over a dict's insertion order.
    entries: Vec<((i64, bool), Value)>,
}

impl ResponseItems {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `add(event)`: keep `event["item"]` under its `output_index`. A missing (or null) index uses the number of
    /// items held so far, exactly as `len(self.items) if index is None` does.
    pub fn add(&mut self, event: &Value) {
        let Some(item) = event.get("item").filter(|value| value.is_object()) else {
            return;
        };
        let index = event.get("output_index").filter(|value| !value.is_null());
        let (position, keyed) = match index {
            // `int(index)`: a numeric string, a float literal and a bool count too (`py_int`). A value Python would
            // reject falls back to the count here rather than panicking.
            Some(value) => (
                freehand_core::py::py_int(value).unwrap_or(self.entries.len() as i64),
                true,
            ),
            None => (self.entries.len() as i64, false),
        };
        let key = (position, keyed);
        match self.entries.iter_mut().find(|(existing, _)| *existing == key) {
            Some(slot) => slot.1 = item.clone(),
            None => self.entries.push((key, item.clone())),
        }
    }

    /// The items in index order (`[it for _, it in sorted(items, key=lambda p: p[0])]`).
    pub fn ordered(&self) -> Vec<Value> {
        let mut sorted = self.entries.clone();
        sorted.sort_by_key(|(key, _)| key.0);
        sorted.into_iter().map(|(_, item)| item).collect()
    }

    /// `finish(event)`: the final `response` object, with the collected items as its `output` when there are any.
    pub fn finish(&self, event: &Value) -> Map<String, Value> {
        let mut response: Map<String, Value> = event
            .get("response")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if !self.entries.is_empty() {
            response.insert("output".into(), Value::Array(self.ordered()));
        }
        response
    }
}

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
    items: ResponseItems,
}

impl Default for Assembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Assembler {
    pub fn new() -> Self {
        Self {
            items: ResponseItems::new(),
        }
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

        match EventKind::from_str(kind.as_str()) {
            // `providers.read_stream` — the only source of output items. 0.2.0: a repeated index replaces its item.
            Some(EventKind::ResponseOutputItemDone) => self.items.add(payload),

            // `providers.read_stream` — a finished call, whether it completed or was cut by the service's own limit.
            Some(EventKind::ResponseCompleted | EventKind::ResponseIncomplete) => {
                return Some(Ok(assemble_reply(payload, std::mem::take(&mut self.items))));
            }

            // `providers.StreamFailure` — `StreamFailure(err.get("code"), json.dumps({"error": err}))`.
            Some(EventKind::ResponseFailed) => return Some(Err(failed_response(payload).into())),

            // `providers.StreamFailure` — `StreamFailure(d.get("code") or d["error"]["code"], data)`, the raw payload.
            Some(EventKind::Error) => return Some(Err(failed_event(payload, event).into())),

            // Display-only branches (`agent.StreamFailure`): the items above already hold the finished text, arguments
            // and summary. Listing them keeps the port's event map complete and says why they change nothing.
            Some(
                EventKind::ResponseCreated
                | EventKind::ResponseInProgress
                | EventKind::ResponseOutputItemAdded
                | EventKind::ResponseContentPartAdded
                | EventKind::ResponseContentPartDone
                | EventKind::ResponseOutputTextDelta
                | EventKind::ResponseOutputTextDone
                | EventKind::ResponseFunctionCallArgumentsDelta
                | EventKind::ResponseFunctionCallArgumentsDone
                | EventKind::ResponseReasoningSummaryPartAdded
                | EventKind::ResponseReasoningSummaryTextDelta
                | EventKind::ResponseReasoningSummaryTextDone
                | EventKind::ResponseReasoningSummaryPartDone,
            ) => {}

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
fn assemble_reply(payload: &Value, items: ResponseItems) -> Reply {
    let response = items.finish(payload);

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
    use serde_json::json;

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

    /// 0.2.0 (`providers._ResponseItems`): a `output_item.done` for an index already seen replaces that item rather
    /// than adding a second copy — the repeat that made one steered response run the same tool call twice.
    #[test]
    fn a_repeated_output_index_replaces_its_item_instead_of_adding_one() {
        let body = "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"c1\",\"name\":\"bash\",\"arguments\":\"{}\"}}\n\n\
                    data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n\
                    data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"c1\",\"name\":\"bash\",\"arguments\":\"{\\\"new\\\":true}\"}}\n\n\
                    data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{}}}\n\n";
        let reply = assemble(iter_sse(body).into_iter()).expect("the fixture completes");
        assert_eq!(reply.items.len(), 2, "the repeated index replaces, it does not append");
        assert_eq!(reply.items[0]["arguments"], "{\"new\":true}");
        assert_eq!(reply.items[1]["type"], "message");

        // An event with no `output_index` has no identity: it appends in arrival order, after the indexed items.
        let mut items = ResponseItems::new();
        items.add(&json!({"item": {"type": "message", "content": []}}));
        items.add(&json!({"item": {"type": "message", "content": [1]}}));
        assert_eq!(items.ordered().len(), 2);
        assert_eq!(items.ordered()[0]["content"], json!([]));
        assert_eq!(items.ordered()[1]["content"], json!([1]));
        // A null index is a missing index (`index is not None`), not index 0.
        items.add(&json!({"output_index": null, "item": {"type": "message", "content": [2]}}));
        assert_eq!(items.ordered().len(), 3);
    }

    /// `finish`: an empty collection leaves the final event's own `output` alone; a non-empty one replaces it, in
    /// index order.
    #[test]
    fn finish_keeps_the_final_output_only_when_no_item_arrived() {
        let items = ResponseItems::new();
        let finished = items.finish(&json!({"response": {"output": [{"type": "message"}], "status": "completed"}}));
        assert_eq!(finished["output"], json!([{"type": "message"}]));

        let mut items = ResponseItems::new();
        items.add(&json!({"output_index": 1, "item": {"type": "message", "id": "b"}}));
        items.add(&json!({"output_index": 0, "item": {"type": "message", "id": "a"}}));
        let finished = items.finish(&json!({"response": {"output": [], "status": "completed"}}));
        assert_eq!(finished["output"][0]["id"], "a");
        assert_eq!(finished["output"][1]["id"], "b");
        assert_eq!(finished["status"], "completed");
    }
}
