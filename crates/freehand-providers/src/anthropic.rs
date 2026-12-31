//! The Anthropic Messages API.
//!
//! Two things make this provider different from the other two:
//!
//! * the request is in Anthropic's own shape (system as a top-level field, content blocks, grouped tool results), so
//!   the transcript is converted on the way in and the reply converted on the way out;
//! * the Python runtime delegates streaming to the SDK's `stream` + `get_final_message()`, so there is no upstream
//!   aggregator to copy: the content-block assembly here is new code that must reproduce what the SDK did
//!   (content_block_start / delta / stop, input_json_delta for tool inputs, and the usage fields).
//!
//! Where the two halves come from:
//!
//! * [`request_body`] is `Anthropic.params` (`providers.Anthropic.params`) plus the `stream: true` the SDK appends to the
//!   wire body in `client.beta.messages.stream(**wire)` (`providers.Anthropic.params`). Keys are inserted in upstream's order,
//!   because the key order is observable in the request bytes
//!   (`docs/06-impl-providers.md` §1.7).
//! * [`assemble_stream`] is the SDK's implicit work (`providers.Anthropic.params`,
//!   `docs/06-impl-providers.md` §5 item 2): `message_start` → content blocks → `message_delta` → `message_stop`, then
//!   the reply mapping in `providers.Anthropic.params`.
//!
//! `docs/06-impl-providers.md` §5 item 3 is honoured as well: the `ImportError → 400` branch of `send`
//! (`providers.Anthropic.params`) has no Rust counterpart and is deliberately absent rather than faked.

use std::collections::BTreeMap;
use std::fmt;

use std::path::Path;

use serde_json::{json, Map, Value};

use crate::error::{StreamFailure, StreamInterrupted};
use crate::jsonpy;

use freehand_core::event_kind::EventKind;
use freehand_core::jsonnum;
use freehand_core::py::truthy as py_truthy;
use freehand_core::py::{py_int, py_str};

/// `max_output_tokens` null means the model's maximum (`providers.Chat.body`).
const MAX_TOKENS: i64 = 128_000;

/// What a model without adaptive thinking gets instead (`providers.Chat.body`).
const OLD_MAX_TOKENS: i64 = 64_000;

/// Models that predate adaptive thinking, so `thinking`/`output_config` are left out (`providers.Chat.body`).
const NO_ADAPTIVE_THINKING: [&str; 7] = [
    "claude-haiku-4-5",
    "claude-sonnet-4-5",
    "claude-opus-4-5",
    "claude-opus-4-1",
    "claude-opus-4-0",
    "claude-sonnet-4-0",
    "claude-3",
];

/// Models that take mid-conversation `system` messages (`providers.NO_ADAPTIVE_THINKING`).
const SYSTEM_MESSAGES: [&str; 9] = [
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-opus-4-8",
    "claude-sonnet-5-5",
    "claude-haiku-5-5",
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-fable-5",
    "claude-mythos",
];

/// `providers.SYSTEM_MESSAGES`, verbatim: the one message upstream raises for an assembled stream that is not a reply.
const NO_STOP_REASON: &str = "the stream ended before message_stop (no stop_reason)";

/// A tool block whose `input_json_delta` fragments never formed a JSON object.
///
/// Rust-only wording: the SDK raises `json.JSONDecodeError` out of `get_final_message()` here, which the Python
/// runtime re-raises as-is (`providers.Anthropic.cache_points.cacheable`). Assembly cannot complete the reply, so the same "the reply is
/// incomplete" verdict is spelled out as an interruption.
const INCOMPLETE_TOOL_INPUT: &str = "the stream ended before message_stop (a tool input was not complete)";

/// The request body for one Messages call.
///
/// * `items` is the transcript as the runtime holds it. `Anthropic.sendable` (`providers.Anthropic.sendable`) decides what
///   of it may go out: a thinking block without its signature, redacted thinking without data, an empty text block,
///   and a message left with no content are dropped. The transcript itself keeps them.
/// * `cfg` is the session's `config.json`: `model`, `accounts`, `prompt`, `max_output_tokens`,
///   `reasoning_summary`, `reasoning_effort` and `parallel_tool_calls`.
/// * `tools` is `agent.tools`: `{"name", "description", "parameters"}` entries, re-labelled here into Anthropic's
///   `{"name", "description", "input_schema", "eager_input_streaming"}` shape (`providers.Anthropic`).
///
/// The key order is upstream's, then the SDK's `stream`:
/// `model, max_tokens, system, messages, tools, cache_control` (`providers.Anthropic`), then `thinking` and
/// `output_config` (`providers.Anthropic`, and a disabled `thinking` with no `output_config` for none/off),\n/// then
/// `tool_choice` (`providers.Anthropic`), then `stream` (`providers.Anthropic`: the SDK merges `stream=True` after
/// every wire field). `cache_control` is the *top-level* automatic breakpoint; the per-block `cache_control` that
/// `cache_points` would add is caller state (`agent.request_ends`) and is not built here.
///
/// The top-level `system` is `agent.prompt` upstream (`providers.Anthropic`). This signature has no agent, so it is
/// `cfg["prompt"]`; when that is absent the leading `system`/`developer` transcript items supply it instead (a
/// Rust-interface adaptation: upstream never builds it from `items`).
pub fn request_body(items: &[Value], cfg: &Value, tools: &[Value]) -> Value {
    let model = cfg_get(cfg, "model");
    let old = no_adaptive_thinking(model);
    // `int(cfg.get("max_output_tokens") or (64000 if old else MAX_TOKENS))` (`providers.MAX_TOKENS`). A non-numeric,
    // truthy value would raise upstream; here it falls back to the default so the caller cannot be panicked.
    let max_tokens = cfg_get(cfg, "max_output_tokens")
        .filter(|v| py_truthy(v))
        .and_then(py_int)
        .unwrap_or(if old { OLD_MAX_TOKENS } else { MAX_TOKENS });

    let takes_system = takes_system(model);
    let (system, leading) = system_field(items, cfg);
    // `messages = self.materialize_images(self.sendable(agent.items), cfg.get("workdir") or "/app")`
    // (`providers.get`): a local image path is resolved on the wire only.
    let workdir = cfg_get(cfg, "workdir")
        .filter(|value| py_truthy(value))
        .map(py_str)
        .unwrap_or_else(|| "/app".to_string());
    let messages = wire_messages(&materialize_images(&items[leading..], &workdir), takes_system);

    // `model, max_tokens, system, messages, tools, cache_control` (`providers.Anthropic.tools`).
    let mut body = Map::new();
    body.insert(
        "model".into(),
        Value::String(crate::provider::deployment_for(model, cfg_get(cfg, "accounts"))),
    );
    body.insert("max_tokens".into(), Value::from(max_tokens));
    body.insert("system".into(), system);
    body.insert("messages".into(), Value::Array(messages));
    body.insert("tools".into(), Value::Array(wire_tools(tools)));
    body.insert("cache_control".into(), json!({"type": "ephemeral"}));

    // `thinking` then `output_config`, both only for a model that has adaptive thinking (`providers.Anthropic.sendable`).
    let effort = cfg_get(cfg, "reasoning_effort")
        .filter(|v| py_truthy(v))
        .map(py_str)
        .unwrap_or_else(|| "medium".into());
    if !old && matches!(effort.as_str(), "none" | "off") {
        // Claude has no "none" effort: thinking is turned off instead, and no `output_config` is sent
        // (`providers.Anthropic.sendable.ok`).
        body.insert("thinking".into(), json!({"type": "disabled"}));
    } else if !old {
        let mut thinking = Map::new();
        thinking.insert("type".into(), Value::String("adaptive".into()));
        if cfg_get(cfg, "reasoning_summary").is_some_and(py_truthy) {
            thinking.insert("display".into(), Value::String("summarized".into()));
        }
        body.insert("thinking".into(), Value::Object(thinking));
        body.insert("output_config".into(), json!({ "effort": effort }));
    }

    // `if not cfg.get("parallel_tool_calls", True)` (`providers.get`): an explicit falsy value, including
    // `null`, turns parallel tool use off.
    if !cfg_get(cfg, "parallel_tool_calls").map(py_truthy).unwrap_or(true) {
        body.insert(
            "tool_choice".into(),
            json!({"type": "auto", "disable_parallel_tool_use": true}),
        );
    }

    // The SDK always streams: `Anthropic.send` only ever takes the `beta.messages.stream(...)` path
    // (`providers.Anthropic.send`), so `cfg["stream"]` has nothing to decide here.
    body.insert("stream".into(), Value::Bool(true));

    Value::Object(body)
}

/// What a finished stream amounts to: the assistant items, the usage numbers, and why it stopped.
#[derive(Debug, Default, Clone)]
pub struct Reply {
    pub items: Vec<Value>,
    pub usage: Value,
    pub stop_reason: Option<String>,
    /// `input_transformations` from the final SDK Message: input blocks the service changed or dropped.
    pub input_transformations: Option<Value>,
}

/// Why assembling a stream produced no reply.
///
/// The two kinds are the two verdicts upstream distinguishes, and the caller must treat them differently:
///
/// * [`AnthropicStreamError::Failure`] is a `StreamFailure` — the stream carried an `error` event. Upstream reaches
///   this through the SDK, which raises `APIError` for that event and leaves the runtime with a *retryable* failure
///   (`providers.StreamInterrupted`); the retry policy is what turns it into another attempt.
/// * [`AnthropicStreamError::Interrupted`] is a `StreamInterrupted` — the stream ended before `message_stop` and the
///   assembled message is genuinely incomplete (`providers.StreamInterrupted`).
///
/// `PartialEq` is implemented against both inner types so a test can assert an error without unwrapping it.
#[derive(Debug, Clone, PartialEq)]
pub enum AnthropicStreamError {
    /// The service reported a failure inside the stream: reconnectable, so the call may be retried.
    Failure(StreamFailure),
    /// The stream stopped early: the reply is incomplete, not short.
    Interrupted(StreamInterrupted),
}

impl AnthropicStreamError {
    /// Whether the call can be retried, which is exactly the `StreamFailure` case (`providers.StreamFailure`).
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Failure(_))
    }

    /// The text shown to the person, without the wrapper.
    pub fn message(&self) -> &str {
        match self {
            Self::Failure(error) => &error.message,
            Self::Interrupted(error) => &error.0,
        }
    }
}

impl fmt::Display for AnthropicStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for AnthropicStreamError {}

impl From<StreamFailure> for AnthropicStreamError {
    fn from(error: StreamFailure) -> Self {
        Self::Failure(error)
    }
}

impl From<StreamInterrupted> for AnthropicStreamError {
    fn from(error: StreamInterrupted) -> Self {
        Self::Interrupted(error)
    }
}

impl PartialEq<StreamFailure> for AnthropicStreamError {
    fn eq(&self, other: &StreamFailure) -> bool {
        matches!(self, Self::Failure(mine) if mine == other)
    }
}

impl PartialEq<StreamInterrupted> for AnthropicStreamError {
    fn eq(&self, other: &StreamInterrupted) -> bool {
        matches!(self, Self::Interrupted(mine) if mine == other)
    }
}

/// The incremental form of [`assemble_stream`]: feed each parsed event as it arrives, then finish once the
/// stream ended.
///
/// The streaming send path (`send.rs`) drives this state machine while the HTTP body is still arriving, so no
/// list of parsed events has to stay resident beside the reply being assembled.
#[derive(Default)]
pub struct StreamAssembler {
    blocks: BTreeMap<u64, Block>,
    usage: Map<String, Value>,
    stop_reason: Option<String>,
    input_transformations: Option<Value>,
}

impl StreamAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one parsed event. `name` is the SSE `event:` name; the payload's own `type` wins (see [`assemble_stream`]).
    /// An `error` event fails the call at once, whatever was assembled so far.
    pub fn feed(&mut self, name: &str, data: &Value) -> Result<(), AnthropicStreamError> {
        let kind = event_kind(data, name);
        match EventKind::from_str(&kind) {
            // The SDK raises `APIError` for this event, which upstream lets through as a retryable failure; the
            // assembled blocks are discarded on purpose — half a reply is not a reply.
            Some(EventKind::Error) => return Err(stream_failure(data).into()),
            Some(EventKind::MessageStart) => {
                let message = data.get("message");
                if let Some(usage_in) = message
                    .and_then(|message| message.get("usage"))
                    .and_then(Value::as_object)
                {
                    merge_usage(&mut self.usage, usage_in);
                }
                if let Some(value) = message
                    .and_then(|message| message.get("input_transformations"))
                    .filter(|value| !value.is_null())
                {
                    self.input_transformations = Some(value.clone());
                }
                // A conforming stream leaves `stop_reason` null here; honour it if a gateway filled it in early.
                if let Some(reason) = message
                    .and_then(|message| message.get("stop_reason"))
                    .filter(|v| py_truthy(v))
                {
                    self.stop_reason = Some(py_str(reason));
                }
            }
            Some(EventKind::ContentBlockStart) => {
                let index = block_index(data);
                let mut block = data
                    .get("content_block")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let block_kind = block.get("type").and_then(Value::as_str).unwrap_or("").to_string();
                // `content_block_start` for a tool already carries `input: {}`; the fragments replace it on stop.
                if block_kind == "tool_use" {
                    block.entry("input").or_insert_with(|| json!({}));
                }
                self.blocks.insert(
                    index,
                    Block {
                        kind: block_kind,
                        block,
                        fragments: String::new(),
                    },
                );
            }
            Some(EventKind::ContentBlockDelta) => {
                let index = block_index(data);
                let Some(block) = self.blocks.get_mut(&index) else {
                    return Ok(());
                };
                let delta = data.get("delta");
                match delta
                    .and_then(|delta| delta.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                {
                    "text_delta" => block.append("text", delta.and_then(|delta| delta.get("text"))),
                    "thinking_delta" => block.append("thinking", delta.and_then(|delta| delta.get("thinking"))),
                    "signature_delta" => block.replace("signature", delta.and_then(|delta| delta.get("signature"))),
                    "input_json_delta" => {
                        if let Some(piece) = delta
                            .and_then(|delta| delta.get("partial_json"))
                            .and_then(Value::as_str)
                        {
                            block.fragments.push_str(piece);
                        }
                    }
                    // `citations_delta` and anything newer: the SDK keeps them; nothing to assemble here.
                    _ => {}
                }
            }
            Some(EventKind::ContentBlockStop) => {
                let index = block_index(data);
                let Some(block) = self.blocks.get_mut(&index) else {
                    return Ok(());
                };
                if block.kind != "tool_use" {
                    return Ok(());
                }
                let fragments = block.fragments.trim();
                if fragments.is_empty() {
                    return Ok(());
                }
                // `json.loads` of the concatenated fragments, the step `get_final_message` did.
                let parsed: Value =
                    serde_json::from_str(fragments).map_err(|_| StreamInterrupted(INCOMPLETE_TOOL_INPUT.into()))?;
                block.block.insert("input".into(), parsed);
            }
            Some(EventKind::MessageDelta) => {
                if let Some(reason) = data
                    .get("delta")
                    .and_then(|delta| delta.get("stop_reason"))
                    .filter(|v| py_truthy(v))
                {
                    self.stop_reason = Some(py_str(reason));
                }
                if let Some(usage_in) = data.get("usage").and_then(Value::as_object) {
                    merge_usage(&mut self.usage, usage_in);
                }
                // The SDK only replaces `message_start`'s value when `message_delta` carries a non-null array
                // (a server-side model fallback). An absent or null field preserves the initial value.
                if let Some(value) = data.get("input_transformations").filter(|value| !value.is_null()) {
                    self.input_transformations = Some(value.clone());
                }
            }
            // The end-of-stream marker. It is not part of the completeness test: upstream decides on `stop_reason`
            // alone (`providers.Chat.normalize_parts.part`), and the SDK's snapshot is complete before this event arrives.
            Some(EventKind::MessageStop) => {}
            // `ping` and anything newer: the relay passes them by too (`providers.Chat.normalize_parts.part`).
            _ => {}
        }
        Ok(())
    }

    /// Finish assembly once the stream ended: a reply without a stop reason is an interruption.
    pub fn finish(self) -> Result<Reply, AnthropicStreamError> {
        let Some(stop_reason) = self.stop_reason else {
            return Err(StreamInterrupted(NO_STOP_REASON.into()).into());
        };

        let content: Vec<Value> = self
            .blocks
            .into_values()
            .map(|block| clean_block(block.block))
            .collect();
        let items = if content.is_empty() {
            Vec::new()
        } else {
            vec![json!({"role": "assistant", "content": content})]
        };

        Ok(Reply {
            items,
            usage: usage_value(&self.usage),
            stop_reason: Some(stop_reason),
            input_transformations: self.input_transformations,
        })
    }
}

/// Assemble a Messages stream from its events. `event` is the SSE `event:` name, `data` its JSON payload.
///
/// This is the work the SDK did behind `for event in stream: relay(...)` followed by
/// `stream.get_final_message()` (`providers._StallWatch.data`), reproduced as a small state machine:
///
/// * `message_start` opens the reply and carries `usage.input_tokens` plus the two cache counters;
/// * `content_block_start` opens a block at `index` (`text`, `tool_use`, `thinking`, `redacted_thinking`, …);
/// * `content_block_delta` appends: `text_delta.text` to `text`, `thinking_delta.thinking` to `thinking`,
///   `signature_delta.signature` *replaces* `signature`, and `input_json_delta.partial_json` is concatenated;
/// * `content_block_stop` closes a block; a `tool_use` block's concatenated fragments are parsed as JSON and become
///   `input` (fragments that are empty — a tool with no arguments — leave the `{}` from `content_block_start`);
/// * `message_delta` supplies `stop_reason` and usually `usage.output_tokens`;
/// * `message_stop` ends the stream;
/// * `error` fails the whole call with a retryable [`AnthropicStreamError::Failure`], whatever was assembled so far —
///   the reply is never half-returned.
///
/// Usage follows `providers.Anthropic`: **Anthropic's `input_tokens` excludes the cache**, so the reply's
/// `input_tokens` is `input_tokens + cache_read_input_tokens + cache_creation_input_tokens`, and the two counters are
/// also reported on their own as `input_tokens_details.cached_tokens` /
/// `input_tokens_details.cache_write_tokens`. `output_tokens_details.reasoning_tokens` is always 0.
///
/// Completeness is decided the way upstream decides it (`providers.Anthropic.cache_points`): by `stop_reason`, always with the
/// very same message. The SDK assembles whatever arrived, so a stream cut before `message_delta` yields a message
/// with no stop reason — that is the interruption. A stream that delivered `message_delta` but not `message_stop`
/// still assembled a message with a stop reason, and upstream accepts it
/// (see `stop_reason_without_message_stop_is_still_complete` in the tests).
pub fn assemble_stream<'a>(events: impl Iterator<Item = (&'a str, Value)>) -> Result<Reply, AnthropicStreamError> {
    let mut assembler = StreamAssembler::new();
    for (name, data) in events {
        assembler.feed(name, &data)?;
    }
    assembler.finish()
}

/// One open `content_block`, as the SDK's snapshot holds it (`accumulate_event`).
struct Block {
    /// `content_block.type`, which decides whether fragments are parsed on stop.
    kind: String,
    /// The block's own fields, kept in the order the stream sent them.
    block: Map<String, Value>,
    /// The concatenated `input_json_delta.partial_json` of a `tool_use` block.
    fragments: String,
}

impl Block {
    /// `block.text += delta.text`: a string piece appends, anything else is ignored.
    fn append(&mut self, key: &str, piece: Option<&Value>) {
        let Some(Value::String(piece)) = piece else {
            return;
        };
        let existing = match self.block.get(key) {
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        };
        self.block.insert(key.into(), Value::String(existing + piece));
    }

    /// `block.signature = delta.signature`: the signature arrives whole, in one delta.
    fn replace(&mut self, key: &str, piece: Option<&Value>) {
        if let Some(Value::String(piece)) = piece {
            self.block.insert(key.into(), Value::String(piece.clone()));
        }
    }
}

/// The event's own `type`, falling back to the SSE `event:` name.
///
/// The SDK reads the `type` field of the parsed event, which is the same string the SSE line carries.
fn event_kind(data: &Value, name: &str) -> String {
    match data.get("type").and_then(Value::as_str) {
        Some(kind) if !kind.is_empty() => kind.to_string(),
        _ => name.to_string(),
    }
}

/// The `StreamFailure` for an `error` event.
///
/// The payload is `{"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}` (Anthropic
/// Messages streaming docs). The SDK raises `APIError` for it and the runtime classifies that as a retryable failure,
/// so this is a [`StreamFailure`], never a [`StreamInterrupted`].
///
/// The text keeps both halves the service sent, in the `StreamFailure` shape `<code>: <detail>` (`providers.StreamInterrupted`):
/// the code is `error.type`, then `error.code`, then the literal `error` upstream uses when it has neither. A payload
/// that omits the message falls back to the event's own JSON rather than to an empty string, so the line still says
/// what the service reported.
fn stream_failure(data: &Value) -> StreamFailure {
    let error = data.get("error");
    // No `code` on the error object: upstream renders and stores the literal `error` fallback (`providers._StallWatch.error`).
    let code = error
        .and_then(Value::as_object)
        .and_then(|error| {
            ["type", "code"]
                .iter()
                .find_map(|key| error.get(*key).filter(|value| py_truthy(value)))
        })
        .map(py_str);
    let detail = match error.and_then(Value::as_object) {
        Some(error) => error.get("message").filter(|value| py_truthy(value)).map(py_str),
        // `error` is a bare string (or absent): say it as it is.
        None => error.filter(|value| py_truthy(value)).map(py_str),
    }
    .filter(|text| !text.is_empty())
    // No usable text at all: the event's own JSON still tells the reader what arrived.
    .unwrap_or_else(|| jsonpy::dumps_ascii(data));
    // `body[:2000]`, the width `StreamFailure.__init__` prints (`providers.StreamFailure.__init__`). The SDK path (`providers.StreamFailure.__init__`)
    // never exposes a response body, so the service's `message` is the body here; `retry_after` stays `None` for
    // the same reason — a stream event carries no `Retry-After`, and the SDK raises before any header is read.
    StreamFailure::new(code, detail)
}

/// The event's `index` as a non-negative counter, defaulting to 0 like a single-block stream would.
///
/// The wire field is a JSON number, but `1.0`, `1e3` and `"1"` all mean one to Python's `int()`; the strict
/// `as_u64` would silently turn those spellings into block 0. `to_u64` is the `int()`-shaped reader from the
/// core number module, with the same fallback of 0 for a value it cannot convert.
fn block_index(data: &Value) -> u64 {
    data.get("index").and_then(freehand_core::jsonnum::to_u64).unwrap_or(0)
}

/// `providers.Anthropic.materialize_images.content`: content blocks with `None`-valued keys removed.
///
/// `Anthropic.clean_block` (`providers.Anthropic.materialize_images.content`) is what turns `{"type":"thinking", "signature": null}` into a
/// block the API accepts again.
fn clean_block(block: Map<String, Value>) -> Value {
    Value::Object(block.into_iter().filter(|(_, value)| !value.is_null()).collect())
}

/// Merge a usage payload in, later non-null fields winning (`providers.Chat.usage`).
///
/// `message_start` carries `input_tokens` and the cache counters; `message_delta` carries `output_tokens` and may
/// restate the cache counters, so an incoming `null` must not erase what the start already said.
fn merge_usage(into: &mut Map<String, Value>, from: &Map<String, Value>) {
    for (key, value) in from {
        if !value.is_null() {
            into.insert(key.clone(), value.clone());
        }
    }
}

/// The reply's usage, in the Responses vocabulary (`providers.Responses`).
///
/// The one contract point worth repeating: `input_tokens` **excludes** both cache counters on this API, so it is
/// summed in here — unlike Responses and Chat, where it already includes the cached part.
fn usage_value(usage: &Map<String, Value>) -> Value {
    let input = to_int(usage.get("input_tokens"));
    let read = to_int(usage.get("cache_read_input_tokens"));
    let written = to_int(usage.get("cache_creation_input_tokens"));
    let output = to_int(usage.get("output_tokens"));
    json!({
        "input_tokens": input + read + written,
        "input_tokens_details": {"cached_tokens": read, "cache_write_tokens": written},
        "output_tokens": output,
        "output_tokens_details": {"reasoning_tokens": 0},
    })
}

/// The top-level `system` field and how many leading transcript items it consumed.
///
/// `cfg["prompt"]` is `agent.prompt` (`providers.Anthropic.user`) and consumes nothing. When it is absent, the leading
/// `system`/`developer` items supply the text and are skipped in `messages` — a Rust-interface adaptation, since
/// upstream never builds `system` from `items`.
fn system_field(items: &[Value], cfg: &Value) -> (Value, usize) {
    if let Some(prompt) = cfg_get(cfg, "prompt").filter(|v| py_truthy(v)) {
        return (prompt.clone(), 0);
    }
    let mut texts: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let role = item.get("role").and_then(Value::as_str).unwrap_or_default();
        if role != "system" && role != "developer" {
            return (Value::String(texts.join("\n")), index);
        }
        texts.push(plain_text(item.get("content")));
    }
    (Value::String(texts.join("\n")), items.len())
}

/// `_text(parts)` (`providers._text`): a string as it is, else the `text` of its text-ish blocks.
fn plain_text(parts: Option<&Value>) -> String {
    match parts {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|block| {
                matches!(
                    block.get("type").and_then(Value::as_str),
                    Some("text") | Some("output_text")
                )
            })
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect(),
        _ => String::new(),
    }
}

/// `Anthropic.joined_results` (`providers.Anthropic.joined_results`, 0.1.4): consecutive user messages made only of
/// `tool_result` blocks go out as one.
///
/// The transcript keeps one user message per result. Anthropic's API joins them itself; an Anthropic-compatible
/// endpoint that does not then finds the later results of parallel calls missing from the message after the calls
/// and refuses every request of the session.
fn joined_results(messages: Vec<Value>) -> Vec<Value> {
    fn results(message: &Value) -> bool {
        message.get("role").and_then(Value::as_str) == Some("user")
            && message.get("content").and_then(Value::as_array).is_some_and(|blocks| {
                !blocks.is_empty()
                    && blocks
                        .iter()
                        .all(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
            })
    }
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    for message in messages {
        if results(&message) && out.last().is_some_and(results) {
            if let Some(previous) = out.last_mut() {
                let merged = previous
                    .get("content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .chain(
                        message
                            .get("content")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default(),
                    )
                    .collect::<Vec<_>>();
                previous["content"] = Value::Array(merged);
            }
        } else {
            out.push(message);
        }
    }
    out
}

/// `sendable` + the `system → user` projection (`providers.Anthropic.sendable`).
///
/// The projection builds a **new** message (`dict(m, role="user")` upstream): the transcript keeps the system role,
/// so this must clone rather than mutate.
fn wire_messages(items: &[Value], takes_system: bool) -> Vec<Value> {
    let messages = joined_results(sendable(items));
    let len = messages.len();
    let mut out = Vec::with_capacity(len);
    for (i, message) in messages.iter().enumerate() {
        let is_system = message.get("role").and_then(Value::as_str) == Some("system");
        // A system message stays one only on a model that takes them *and* when it precedes an assistant message
        // or ends the list (`providers.Anthropic.user`).
        let allowed = takes_system
            && (i + 1 == len
                || messages
                    .get(i + 1)
                    .and_then(|next| next.get("role"))
                    .and_then(Value::as_str)
                    == Some("assistant"));
        if !is_system || allowed {
            out.push(message.clone());
            continue;
        }
        let mut projected = message.as_object().cloned().unwrap_or_default();
        projected.insert("role".into(), Value::String("user".into()));
        out.push(Value::Object(projected));
    }
    out
}

/// `Anthropic.sendable` (`providers.Anthropic.sendable`).
///
/// A block is kept unless it cannot be replayed: a `thinking` block needs its signature, `redacted_thinking` its
/// data, `text` non-empty text (`providers.Anthropic.sendable`). A message whose content list ends up empty is dropped
/// whole, as is any message whose non-list content is falsy — either would fail every later request of the session.
fn sendable(items: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for item in items {
        let Some(map) = item.as_object() else {
            out.push(item.clone());
            continue;
        };
        match map.get("content") {
            Some(Value::Array(blocks)) => {
                let kept: Vec<Value> = blocks.iter().filter(|block| block_ok(block)).cloned().collect();
                if kept.is_empty() {
                    continue;
                }
                if kept.len() == blocks.len() {
                    out.push(item.clone());
                } else {
                    let mut trimmed = map.clone();
                    trimmed.insert("content".into(), Value::Array(kept));
                    out.push(Value::Object(trimmed));
                }
            }
            // `elif not c: continue` — a missing or falsy non-list content drops the message.
            _ if !map.get("content").is_some_and(py_truthy) => {}
            _ => out.push(item.clone()),
        }
    }
    out
}

/// Whether one content block may be replayed (`providers.Anthropic.materialize_images.content`).
fn block_ok(block: &Value) -> bool {
    let Some(map) = block.as_object() else {
        return true;
    };
    match map.get("type").and_then(Value::as_str) {
        Some("thinking") => map.get("signature").is_some_and(py_truthy),
        Some("redacted_thinking") => map.get("data").is_some_and(py_truthy),
        Some("text") => map.get("text").is_some_and(py_truthy),
        _ => true,
    }
}

// --------------------------------------------------------------------------------------------------------------- //
// Local images — `providers.image_mime` (`image_mime`, moved out of `agent.py` in 0.1.3) and providers.Anthropic.cache_points
// --------------------------------------------------------------------------------------------------------------- //

/// `image_mime(data)` (`providers.Anthropic.cache_points`): the supported MIME type sniffed from the leading bytes, `""` when
/// the payload is not one of them.
///
/// The extension is not evidence: an HTML error page named `.png` would be rejected by the API for the whole
/// request, and because the part stays in the transcript every later turn would fail the same way.
pub(crate) fn image_mime(head: &[u8]) -> &'static str {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if head.starts_with(b"\xff\xd8\xff") {
        return "image/jpeg";
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return "image/webp";
    }
    ""
}

/// `Anthropic.valid_image_source(source)` (`providers.Anthropic.valid_image_source`): the *schema*, not the payload.
///
/// An image the API already produced must keep its bytes and URLs, so a `url` or `base64` source that satisfies
/// these checks is sent as it is and never re-read from disk.
pub(crate) fn valid_image_source(source: &Value) -> bool {
    let Some(map) = source.as_object() else {
        return false;
    };
    match map.get("type").and_then(Value::as_str) {
        Some("url") => map
            .get("url")
            .and_then(Value::as_str)
            .is_some_and(|url| !url.is_empty()),
        Some("base64") => {
            matches!(
                map.get("media_type").and_then(Value::as_str),
                Some("image/png" | "image/jpeg" | "image/gif" | "image/webp")
            ) && map
                .get("data")
                .and_then(Value::as_str)
                .is_some_and(|data| !data.is_empty())
        }
        _ => false,
    }
}

/// `Anthropic.materialize_images(items, workdir)` (`providers.Anthropic.materialize_images`): resolve local image blocks on the wire
/// so a bad attachment cannot poison later turns.
///
/// A block with a valid source is passed through; otherwise its `path` is read, sniffed with [`image_mime`] and
/// replaced with a base64 `source`. A path that cannot be used becomes a text note carrying the upstream wording,
/// so the model can see the problem and work around it. `tool_result.content` is walked recursively.
pub(crate) fn materialize_images(items: &[Value], workdir: &str) -> Vec<Value> {
    fn cache_of(block: &Map<String, Value>) -> Map<String, Value> {
        let mut cache = Map::new();
        if let Some(cache_control) = block.get("cache_control") {
            cache.insert("cache_control".into(), cache_control.clone());
        }
        cache
    }

    fn with_cache(kind: &str, value: (&str, Value), cache: Map<String, Value>) -> Value {
        let mut out = Map::new();
        out.insert("type".into(), Value::String(kind.into()));
        out.insert(value.0.into(), value.1);
        out.extend(cache);
        Value::Object(out)
    }

    fn image(block: &Value, workdir: &str) -> Value {
        let Some(map) = block.as_object() else {
            return block.clone();
        };
        if map.get("source").is_some_and(valid_image_source) {
            return block.clone();
        }
        let cache = cache_of(map);
        let unavailable = |reason: String| {
            with_cache(
                "text",
                ("text", Value::String(format!("[harness] image not sent: {reason}"))),
                cache.clone(),
            )
        };
        let Some(raw) = map.get("path").and_then(Value::as_str).filter(|raw| !raw.is_empty()) else {
            return unavailable("missing or invalid source and no local image path.".into());
        };
        if raw.contains('\u{0}') {
            return unavailable("local image path contains a NUL byte.".into());
        }
        let read: Result<(&'static str, Vec<u8>), String> = (|| {
            // `imagefiles.local_data(raw, Path(workdir))` (0.1.6): the same allow-list and completeness checks.
            let data = freehand_core::imagefiles::local_data(
                raw,
                Path::new(workdir),
                None,
                freehand_core::imagefiles::MAX_BYTES,
            )?;
            let mime = image_mime(&data);
            if mime.is_empty() {
                return Err("not a supported PNG, JPEG, GIF or WEBP image.".to_string());
            }
            Ok((mime, data))
        })();
        let (mime, data) = match read {
            Ok(read) => read,
            Err(reason) => return unavailable(reason),
        };
        let mut source = Map::new();
        source.insert("type".into(), Value::String("base64".into()));
        source.insert("media_type".into(), Value::String(mime.into()));
        source.insert("data".into(), Value::String(base64_encode(&data)));
        with_cache("image", ("source", Value::Object(source)), cache)
    }

    fn content(blocks: &[Value], workdir: &str) -> Vec<Value> {
        let mut out = Vec::with_capacity(blocks.len());
        for block in blocks {
            let kind = block.get("type").and_then(Value::as_str);
            if kind == Some("image") {
                out.push(image(block, workdir));
            } else if kind == Some("tool_result") {
                match block.get("content").and_then(Value::as_array) {
                    Some(inner) => {
                        let mut copy = block.clone();
                        if let Value::Object(map) = &mut copy {
                            map.insert("content".into(), Value::Array(content(inner, workdir)));
                        }
                        out.push(copy);
                    }
                    None => out.push(block.clone()),
                }
            } else {
                out.push(block.clone());
            }
        }
        out
    }

    items
        .iter()
        .map(|item| match item.get("content").and_then(Value::as_array) {
            Some(blocks) => {
                let mut copy = item.clone();
                if let Value::Object(map) = &mut copy {
                    map.insert("content".into(), Value::Array(content(blocks, workdir)));
                }
                copy
            }
            // `if isinstance(m.get("content"), list)` (`providers.get`): anything else is passed through.
            None => item.clone(),
        })
        .collect()
}

/// Standard base64 with padding, what `base64.b64encode(...).decode("ascii")` produces.
fn base64_encode(data: &[u8]) -> String {
    freehand_core::encoding::base64_encode(data)
}

/// `Anthropic.tools` (`providers.Anthropic.tools`): `parameters` is renamed `input_schema` and every tool opts into
/// streaming its input.
///
/// A missing key becomes `null` instead of raising, as in [`crate::chat`]; upstream indexes the dict directly.
fn wire_tools(specs: &[Value]) -> Vec<Value> {
    specs
        .iter()
        .map(|spec| {
            let mut tool = Map::new();
            for (out_key, in_key) in [
                ("name", "name"),
                ("description", "description"),
                ("input_schema", "parameters"),
            ] {
                tool.insert(out_key.into(), spec.get(in_key).cloned().unwrap_or(Value::Null));
            }
            tool.insert("eager_input_streaming".into(), Value::Bool(true));
            Value::Object(tool)
        })
        .collect()
}

/// `claude_name` (`providers.claude_name`): the Claude name inside a gateway prefix.
///
/// `gw-claude-opus-5-5` → `claude-opus-5-5`; a name with no `claude-` is kept as it is. Case is preserved, which is
/// why an upper-cased model name matches no prefix upstream either.
fn claude_name(model: Option<&Value>) -> String {
    let name = str_or_empty(model);
    match name.find("claude-") {
        Some(index) => name[index..].to_string(),
        None => name,
    }
}

/// `claude_name(model).startswith(NO_ADAPTIVE_THINKING)` (`providers.NO_ADAPTIVE_THINKING`).
fn no_adaptive_thinking(model: Option<&Value>) -> bool {
    let name = claude_name(model);
    NO_ADAPTIVE_THINKING.iter().any(|prefix| name.starts_with(prefix))
}

/// `takes_system` (`providers.takes_system`), including the `\d{2,}` alternative.
fn takes_system(model: Option<&Value>) -> bool {
    let name = claude_name(model).to_lowercase();
    if SYSTEM_MESSAGES.iter().any(|known| name.starts_with(known)) {
        return true;
    }
    let Some(rest) = name.strip_prefix("claude-") else {
        return false;
    };
    let family = ["opus-", "sonnet-", "haiku-", "fable-"]
        .iter()
        .find_map(|prefix| rest.strip_prefix(prefix));
    let Some(family) = family else {
        return false;
    };
    let mut chars = family.chars();
    match chars.next() {
        // `[6-9]`
        Some(digit) if ('6'..='9').contains(&digit) => true,
        // `\d{2,}`: a digit followed by at least one more digit.
        Some(digit) if digit.is_ascii_digit() => chars.next().is_some_and(|more| more.is_ascii_digit()),
        _ => false,
    }
}

fn cfg_get<'a>(cfg: &'a Value, key: &str) -> Option<&'a Value> {
    cfg.as_object()?.get(key)
}

/// `str(x or "")`.
fn str_or_empty(v: Option<&Value>) -> String {
    match v {
        Some(value) if py_truthy(value) => py_str(value),
        _ => String::new(),
    }
}

/// `int(x)` for a token counter: numbers truncate toward zero, numeric strings parse.
fn to_int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Bool(b)) => i64::from(*b),
        Some(value @ Value::Number(_)) => {
            if let Some(i) = jsonnum::as_i64(value) {
                i
            } else if let Some(u) = jsonnum::as_u64(value) {
                i64::try_from(u).unwrap_or(i64::MAX)
            } else {
                jsonnum::as_f64(value).map(|f| f.trunc() as i64).unwrap_or(0)
            }
        }
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests;
