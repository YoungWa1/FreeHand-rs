//! One turn of the loop: call the model, run the tool calls it asks for, persist, repeat.
//!
//! Ported from `Agent.run_turn` (`agent.Agent.run_turn`). The ordering at the end of a turn is the part that must not
//! be "tidied": `docs/06-impl-agentloop.md` §2.2 shows each swap producing a specific corruption, so the sequence
//! below exists exactly as written:
//!
//! ```text
//! tool calls (serial, in order)  ->  load_transcript_if_edited("mid-turn")  ->  flush_notes()
//!     ->  append_note(status_line())  ->  save_transcript()  ->  save_meta()  ->  log(...)
//! ```
//!
//! Two decisions are visible in the types:
//!
//! * [`ModelClient`] owns the three provider-shaped operations the loop needs (`digest`, `tool_result`, `note`) as
//!   **defaulted** methods. A scripted test double only implements `call`; the real provider crate overrides them
//!   for the Chat/Anthropic transcript formats. That keeps this loop free of a provider enum while leaving the
//!   `call` signature untouched.
//! * Cancellation is a [`TurnEnd`], not an `Err`: a cancelled turn is a normal end state for the caller, and the
//!   `Result` channel is reserved for a model call that could not be answered (`docs/06-impl-agentloop.md` §1.3).

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use freehand_core::pricing::{cost_at, Rates, Usage};
use freehand_core::{base_model, invalid_arguments, lookup_pricing, tokens, LONG_CONTEXT_ABOVE};
use freehand_providers::cleanup::{Cleanup, Digest as CleanupDigest};
use freehand_providers::convert::Api;
use freehand_providers::send::SendReply;
use freehand_providers::{jsonpy, retry as provider_retry};
use serde_json::{json, Map, Value};
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;

use crate::agent::PendingMessage;
use crate::transcript::{self, TranscriptStore};
use crate::{bash, compaction, journal, meta, progress, statusline};
use freehand_core::py::truthy as py_truthy;

mod recovery;
use recovery::*;

/// The interval `tool_bash` polls an unopened snapshot gate at (`gate.wait(0.2)`, `agent.Agent.tool_bash`).
pub const TOOLS_GATE_POLL: Duration = Duration::from_millis(200);

/// A model call's result, in the shape the loop needs. Implemented for tests by a scripted double, and for real
/// runs by the provider crate.
///
/// The four trailing fields are the parts of the normalised reply (`docs/02-runtime-providers.md` §0.2) that the
/// loop and [`freehand_providers::cleanup::Cleanup`] consume. They are carried rather than recomputed here because
/// the wire object they came from is the client's, not the loop's: dropping them made the cut-off note read `null`
/// and made `Cleanup::digest`'s Anthropic `invalid` unreachable.
pub struct ModelReply {
    /// The assistant items the service returned (Responses items, Chat messages, or Anthropic blocks, already in
    /// the transcript's format).
    pub items: Vec<Value>,
    /// Usage numbers as the service reported them, unmodified.
    pub usage: Value,
    /// `"completed"`, `"incomplete"`, or whatever the service said.
    pub status: String,
    /// `resp["incomplete_details"]`: why a reply was cut short (`{"reason": "length"}`), if it was.
    pub incomplete_details: Option<Value>,
    /// `resp["refusal"]`: the classifier-refusal marker, if the service sent one.
    pub refusal: Option<Value>,
    /// `resp["stop_reason"]`: Anthropic's own stop reason, which is what marks a truncated `tool_use` as invalid.
    pub stop_reason: Option<String>,
    /// `resp["model"]`: the model the service says answered, which may differ from the requested one.
    pub model: Option<String>,
    /// `resp["_provider_context_window"]` (0.1.6 Copilot): the active prompt window the runtime reported.
    pub provider_context_window: Option<u64>,
    /// `resp["_provider_context_tokens"]` (0.1.6 Copilot): the imported context size the runtime reported.
    pub provider_context_tokens: Option<u64>,
}

impl Default for ModelReply {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            usage: json!({}),
            status: "completed".to_string(),
            incomplete_details: None,
            refusal: None,
            stop_reason: None,
            model: None,
            provider_context_window: None,
            provider_context_tokens: None,
        }
    }
}

/// The one conversion the real client needs: the provider layer's normalised reply into the loop's shape.
///
/// It is a `From` rather than a constructor so a client can write `reply.into()` at the single point where it hands
/// the reply back, and so the compiler checks every field: adding a field to `SendReply` will not silently drop it
/// here again.
impl From<SendReply> for ModelReply {
    fn from(reply: SendReply) -> Self {
        Self {
            items: reply.items,
            usage: reply.usage,
            status: reply.status,
            incomplete_details: reply.incomplete_details,
            refusal: reply.refusal,
            stop_reason: reply.stop_reason,
            model: reply.model.as_ref().map(model_name),
            provider_context_window: reply.provider_context_window,
            provider_context_tokens: reply.provider_context_tokens,
        }
    }
}

/// `str(resp["model"])` for the shapes a provider can put there; a string is passed through unchanged.
fn model_name(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => jsonpy::dumps(other),
    }
}

impl ModelReply {
    /// The reply as the normalised wire object `providers.py` hands its own `digest` (`providers.Anthropic.digest`,
    /// `:804`, `:1171`).
    /// `output` is per-API, because that is where the three formats disagree: Responses keeps the item list, Chat
    /// keeps one message object, Anthropic keeps content blocks. Everything else is the same object.
    pub fn response(&self, api: Api) -> Value {
        let output = match api {
            Api::Responses => Value::Array(self.items.clone()),
            Api::Chat => self.items.first().cloned().unwrap_or(Value::Null),
            Api::Anthropic => self
                .items
                .first()
                .and_then(|item| item.get("content"))
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        };
        json!({
            "output": output,
            "status": self.status,
            "incomplete_details": self.incomplete_details,
            "refusal": self.refusal,
            "stop_reason": self.stop_reason,
            "model": self.model,
        })
    }
}

/// A model call that failed. Retry policy belongs to the caller of this trait, not to the implementation.
///
/// `status`/`body`/`code` carry what the runtime's recovery branches need (`agent.Agent.interrupted`): a 400 is only
/// recoverable when its body says why (an edited transcript, an image, reasoning, an unpaired call). `layer` names
/// the retry layer that produced the failure (`request` / `stream` / `connection`), so the per-layer retry counts
/// and the one shared `retry_budget_s` accumulator can be reproduced (`agent.Agent.interrupted`, A-M3-11).
#[derive(Debug, Clone, Default)]
pub struct ModelFailure {
    pub message: String,
    /// HTTP status; `0` for a transport failure that never got a response.
    pub status: u16,
    /// The service's own body, used for the recovery regexes and copied into the revert note.
    pub body: String,
    /// The service's error code, when it sent one (`context_length_exceeded`, a usage-limit code, ...).
    pub code: Option<String>,
    /// `"request"`, `"stream"`, or `"connection"` — which retry budget the attempt came from.
    pub layer: String,
    /// The wait the service asked for (`Retry-After`, or a stream failure's `error.retry_after_ms`), in seconds.
    ///
    /// This is upstream's `HTTPStatusError.retry_after` (`providers.HTTPStatusError`), and the retry skeleton reads it
    /// through [`ModelClient::retry_after`]. It is carried on the failure itself because the caller that retries
    /// only ever sees the failure, not the reply it came from; dropping it here made the "server said when to come
    /// back" branch (`agent.Agent.call_model`) unreachable in production.
    /// Kept as `f32` because the value is whole seconds or milliseconds-to-seconds (`Retry-After`, or a stream
    /// failure's `error.retry_after_ms / 1000`), so the narrower type is lossless for every value a service sends and
    /// keeps the struct below the size where `Result<_, ModelFailure>` stops being cheap to move.
    pub retry_after: Option<f32>,
    /// `ModelError.retried_s` (`agent.ModelError`): how long the call had already waited when it gave up, so the
    /// person reads "still after retrying for 42s" (`failure_text`). Zero when nothing was retried.
    pub retried_s: f64,
}

impl ModelFailure {
    /// A failure that retrying cannot fix and that no recovery branch recognises; `run_turn` returns it to the
    /// caller, which turns it into the person-facing `error` status.
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            body: message.clone(),
            message,
            ..Default::default()
        }
    }

    /// An HTTP failure. 429 and 5xx are retryable; everything else is decided by `run_turn`'s branch table.
    pub fn http(status: u16, body: impl Into<String>) -> Self {
        let body = body.into();
        Self {
            message: format!("HTTP {status}: {body}"),
            status,
            body,
            code: None,
            layer: "request".to_string(),
            retry_after: None,
            retried_s: 0.0,
        }
    }

    /// A transport failure (no response): the connection layer retries it.
    pub fn transport(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            message: message.clone(),
            status: 0,
            body: message,
            code: None,
            layer: "connection".to_string(),
            retry_after: None,
            retried_s: 0.0,
        }
    }

    /// The provider layer's failure.
    ///
    /// The provider's own variant decides the retry layer and whether the person sees a status prefix: a transport
    /// failure is the connection layer, a stream failure the stream layer (and upstream renders it as the exception's
    /// own sentence, never as `HTTP 200: …`), a status failure the request layer. The code travels with the failure
    /// instead of being recovered from the rendered message — the old guess only fired when the message happened to
    /// be JSON, which is exactly what a `StreamFailure`'s rendered line is not.
    pub fn from_model_error(error: freehand_providers::error::ModelError) -> Self {
        use freehand_providers::error::ModelError as ProviderError;
        let (status, layer) = match &error {
            ProviderError::Transport { .. } => (0, "connection"),
            ProviderError::Stream { .. } => (200, "stream"),
            ProviderError::Status { status, .. } => (*status, "request"),
        };
        // `str(ModelError)`: `HTTP <status>: <body[:2000]>`, or the body alone when there was no status.
        let message = match &error {
            ProviderError::Status { body, .. } => format!("HTTP {status}: {body}"),
            _ => error.body().to_string(),
        };
        Self {
            message,
            status,
            body: error.body().to_string(),
            code: error.code().map(str::to_string),
            layer: layer.to_string(),
            retry_after: error
                .retry_after()
                .map(|seconds| seconds.clamp(0.0, freehand_providers::retry::MAX_RETRY_AFTER_SECS) as f32),
            retried_s: 0.0,
        }
    }

    /// `ModelError.rejects_transcript_edit()` (`agent.ModelError.rejects_transcript_edit`): can this failure be repaired by restoring the
    /// last accepted transcript?
    ///
    /// * **400** — always: a malformed request is exactly what an edited transcript produces.
    /// * **422** — only when `error_detail(body)` names the *content* of a message **and** a schema error. Both
    ///   regexes must hit: `"input[0].content"` alone can also be a tool-definition complaint, and `"missing field"`
    ///   alone names nothing the transcript could have caused.
    /// * **200 with `validation_error` / `invalid_request_error`** — a gateway accepted the HTTP request and refused
    ///   the tool history inside the stream. Only then does the message text matter (the unpaired-call wording or the
    ///   four `UNPAIRED` sentences).
    ///
    /// Any other status, or any other code, is not about the transcript and must be reported, not rolled back.
    pub fn rejects_transcript_edit(&self) -> bool {
        if self.status == 400 {
            return true;
        }
        if self.status == 422 {
            // "Only content-schema diagnostics identify the edited history, not tool definitions or model settings."
            let message = freehand_core::text::error_detail(&self.body);
            return content_path_regex().is_match(&message) && schema_error_regex().is_match(&message);
        }
        if self.status != 200
            || !matches!(
                self.code.as_deref(),
                Some("validation_error") | Some("invalid_request_error")
            )
        {
            return false;
        }
        let message = freehand_core::text::error_detail(&self.body);
        message
            .to_lowercase()
            .contains("no tool call found for function call output")
            || freehand_core::tools::unpaired_regex().is_match(&message)
    }
}

/// What a digest splits one wire reply into: the items that enter the transcript, the tool calls to run, and the
/// assistant text (which is only journaled, never re-added — the message item already carries it).
#[derive(Debug, Clone, Default)]
pub struct Digest {
    pub items: Vec<Value>,
    /// `{call_id, name, arguments}` for each `function_call` in the reply.
    pub calls: Vec<Value>,
    pub reply: String,
}

impl Digest {
    fn from_cleanup(digest: CleanupDigest) -> Self {
        Self {
            items: digest.items,
            calls: digest.calls,
            reply: digest.text,
        }
    }
}

/// `provider.digest(resp, keep_reasoning)` (`providers.Anthropic.digest`, providers._chat_effort, providers.Chat.read_stream) for one API.
///
/// The three transcript formats are implemented once, in [`freehand_providers::cleanup::Cleanup`]; this is only the
/// adapter that feeds it a [`ModelReply`] and returns the loop's [`Digest`]. A client whose transcript format is not
/// Responses overrides [`ModelClient::digest`] with one call to this function.
pub fn digest_with(api: Api, reply: &ModelReply, keep_reasoning: bool) -> Digest {
    Digest::from_cleanup(Cleanup::new(api).digest(&reply.response(api), keep_reasoning))
}

/// `provider.user([{"type": "input_text", "text": text}])` in the Responses transcript format
/// (`providers.Responses`).
///
/// This is the crate's default (the transcript format `ModelClient` defaults to); it is public so a caller with no
/// client yet — `Agent::submit` before the first `run` — can still append a well-formed person message.
pub fn user_message(text: &str) -> Value {
    json!({"role": "user", "content": [{"type": "input_text", "text": text}]})
}

/// [`user_message`] with the image parts the person attached (`agent.user_message`):
/// `provider.user([{"type": "input_text", "text": text}, *images])`.
pub fn user_parts_message(text: &str, images: &[Value]) -> Value {
    if images.is_empty() {
        return user_message(text);
    }
    let mut content = vec![json!({"type": "input_text", "text": text})];
    content.extend(images.iter().cloned());
    json!({"role": "user", "content": Value::Array(content)})
}

/// The one dependency the loop has on the outside world. Keeping it a trait is what makes A-M3-01 possible: the
/// same loop, driven by a scripted reply, must produce a byte-identical transcript.
///
/// `Send + Sync` is part of the contract because a turn may run on a thread of its own (the web server drives
/// `Agent::run` from a blocking worker while `HTTP` keeps answering), and the agent then has to be `Send`. Every
/// client is stateless or holds a `Mutex`, so this only states what the implementations already are.
pub trait ModelClient: Send + Sync {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>>;

    /// [`ModelClient::call`] with the turn's observer attached, so a streamed reply reports its increments while it
    /// is being read (`agent.Agent._on_stream`).
    ///
    /// The default ignores the observer and calls [`ModelClient::call`]: a scripted test double has no stream, and
    /// the loop must not depend on the transport exposing one. The real client overrides this and reports the
    /// provider's SSE events as `("stream", {"event": kind, "data": data})`.
    fn call_streaming<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        let _ = observer;
        self.call(items, cfg)
    }

    /// [`ModelClient::call_streaming`] with the turn's stop button, for a transport that can poll it.
    ///
    /// Upstream hands `Agent._check_cancel` to the Copilot adapter (`providers.Copilot`), so a cancel closes the
    /// adapter child *before* the reply arrives instead of waiting for the HTTP-shaped drop. The default ignores the
    /// token and delegates, which is right for a client whose transport has no per-poll cancellation point (the HTTP
    /// clients abort when their future is dropped, and a scripted double has nothing to abort).
    fn call_streaming_cancellable<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        let _ = cancel;
        self.call_streaming(items, cfg, observer)
    }

    /// A message typed while the call is in flight (`agent.queue_message` into a live socket). The default drops it:
    /// a scripted double has no mid-turn transport, so the turn loop's inbox keeps the message for the next call.
    /// `agent.Agent.fallback_http` (F11): after a WebSocket call exhausted its retry budget, switch this session to
    /// HTTPS and reset the budget. Returns true when the fallback was taken; the default is no WebSocket transport.
    fn fallback_http(&self, _detail: &str) -> bool {
        false
    }

    fn steer(&self, _text: &str) {}

    /// Text the transport steered into the response that just finished; the loop journals it as delivered.
    fn take_steered(&self) -> Vec<String> {
        Vec::new()
    }

    /// `meta["turn"]`, so a transport that writes the call trace can stamp it (`calltrace.Trace.request`).
    fn set_turn(&self, _turn: i64) {}

    /// `agent.request_ends` (`agent.Agent`): the message counts of the last three Anthropic requests, shared with the
    /// client so the explicit prompt-cache breakpoints survive across turns and across per-turn clients. A scripted
    /// client has no cache history, so the default keeps nothing.
    fn set_request_ends(&self, _ends: Arc<std::sync::Mutex<Vec<usize>>>) {}

    /// `agent.request_ends = []` (`agent.Agent.compact_context`): an accepted compaction starts a fresh cache history.
    fn clear_request_ends(&self) {}

    /// `agent.trace.note(self._req, kind, **fields)` (`agent.Agent._on_stream`, agent.Agent.handle_refusal): a summary or refusal note attached
    /// to the request that produced it. A scripted client has no trace, so the default is a no-op.
    /// `agent.Agent._interactive` (0.1.6): headless runs omit the bash `description` argument from the tool
    /// schema; interactive runs keep it.
    fn set_interactive(&self, _interactive: bool) {}

    /// `Agent.tools` (`agent.Agent.tools`, 0.2.0): the `request_user_input` schema, appended to the interactive tool
    /// list only while the host can collect answers. `None` removes it again — a session that turned headless, or a
    /// host whose questions went away.
    fn set_user_input(&self, _spec: Option<Value>) {}

    /// The exact Anthropic wire body of the last call, when cache keep-alive may refresh it (0.1.6).
    fn anthropic_wire(&self) -> Option<Value> {
        None
    }

    /// Refresh the Anthropic prompt cache with a zero-output request; returns the normalised usage object.
    fn cache_keepalive<'a>(
        &'a self,
        _wire: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ModelFailure>> + Send + 'a>> {
        Box::pin(async { Err(ModelFailure::new("cache keep-alive is not supported by this client")) })
    }

    fn trace_note(&self, _kind: &str, _fields: Map<String, Value>) {}

    /// `agent.trace.edit(...)` (`agent.Agent.handle_refusal`, agent.Agent.compact_context): the transcript before and after a context edit.
    fn trace_edit(&self, _turn: u64, _when: &str, _old: &[Value], _new: &[Value]) {}

    /// `provider.digest(resp, keep_reasoning)` (`providers.Anthropic`). The default is the Responses format, which
    /// is also the transcript format this crate's fixtures use; Chat and Anthropic override it with
    /// [`digest_with`] and their own [`Api`]. The implementation lives in
    /// [`freehand_providers::cleanup::Cleanup`] so that this crate does not keep a second, drifting copy of it.
    fn digest(&self, reply: &ModelReply, keep_reasoning: bool) -> Digest {
        digest_with(Api::Responses, reply, keep_reasoning)
    }

    /// `provider.tool_result(call_id, output)` (`providers.Responses`). Default: the Responses output item.
    fn tool_result(&self, call_id: Option<&str>, output: &str) -> Value {
        json!({"type": "function_call_output", "call_id": call_id, "output": output})
    }

    /// `provider.add_note(agent, text)` (`providers.Responses`): a harness note to the model. Default: the
    /// Responses developer message. This is what makes the status line and `flush_notes` byte-identical.
    fn note(&self, text: &str) -> Value {
        tokens::dev_message(text)
    }

    /// `provider.user(text)` (`providers.Responses`): one person message. Default: the Responses item.
    ///
    /// [`Agent::submit`](crate::agent::Agent::submit) needs this to append the person's text without re-deriving a
    /// wire format; a Chat or Anthropic client overrides it alongside [`ModelClient::note`].
    fn user(&self, text: &str) -> Value {
        user_message(text)
    }

    /// `provider.user([{"type": "input_text", "text": text}, *images])` (`agent.Agent.submit`)
    /// (`agent.Agent.submit`): one person message with its image parts. Only the queue path carries images — `submit`
    /// is text-only upstream — so the default covers the three shapes a client that never sees one needs.
    fn user_parts(&self, text: &str, images: &[Value]) -> Value {
        if images.is_empty() {
            return self.user(text);
        }
        let mut content = vec![json!({"type": "input_text", "text": text})];
        content.extend(images.iter().cloned());
        json!({"role": "user", "content": Value::Array(content)})
    }

    /// The `Retry-After` the service sent with `failure`, when it sent one (`providers._retry_after`,
    /// `providers._retry_after`; parsed by [`freehand_providers::retry::retry_after`]).
    ///
    /// The client is the only part of this loop that sees reply headers, so the advice reaches the retry skeleton
    /// through this seam instead of being re-parsed out of a body. `None` means "no advice", and the layer then
    /// uses its own exponential delay (`agent.Agent._send_once`, `agent.Agent.call_model`).
    fn retry_after(&self, _failure: &ModelFailure) -> Option<f64> {
        None
    }

    /// `provider.strip_images(items)` (`providers.Anthropic.materialize_images.image`): replace every attached image part with the harness's
    /// "an attached image was removed" marker, in the transcript format of the session's API, and return how many
    /// parts were removed.
    ///
    /// The turn loop needs this to recover from a service that rejects an image (`agent.Agent.run_turn`): a rejected
    /// image part poisons every later request, so the transcript has to be cleaned before the turn can continue. The
    /// real client delegates to [`freehand_providers::cleanup::Cleanup`] (the one port of those three branches); the
    /// default is `0`, which is what a scripted client with no images reports, and it makes the recovery branch a
    /// no-op rather than claiming images were removed.
    fn strip_images(&self, _items: &mut [Value]) -> usize {
        0
    }

    /// `provider.pair_calls(items, text)` (`providers.Responses.pair_calls`, providers.Anthropic.strip_images): give every call
    /// without a result an error result. Used when resuming a crashed session and on the 400 UNPAIRED branch.
    fn pair_calls(&self, _items: &mut Vec<Value>, _text: &str) -> usize {
        0
    }

    /// `provider.strip_reasoning(items)` (`providers.Responses.strip_reasoning`, providers.Anthropic.pair_calls): drop reasoning the
    /// service rejected (e.g. after a model switch). Returns how many items/fields/blocks were removed.
    fn strip_reasoning(&self, _items: &mut Vec<Value>) -> usize {
        0
    }
}

/// What a turn ended as.
///
/// An `Incomplete` variant used to sit here, but no code path ever constructed it: a reply cut short is not an end
/// state, it is a reason to call the model again (`agent.Agent.run_turn`), which is what `run_turn` does inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    /// No tool calls were requested: the reply is the answer.
    Replied,
    /// The turn limit was reached.
    TurnsExhausted,
    /// The cost limit was reached. Separate from [`TurnEnd::TurnsExhausted`] so the caller can report which limit
    /// fired (`agent.Agent.submit`/`1688` says `stopped_max_cost`, `agent.Agent.submit` says `stopped_max_turns`).
    MaxCost(String),
    /// `context_full` (`agent.Agent.submit`/`1751`): the conversation no longer fits the model's window and compaction
    /// either was not enabled or could not make it smaller. The text is the person-facing summary upstream returns.
    ContextFull(String),
    /// `stopped_usage_limit` (`agent.Agent.submit`): the ChatGPT plan (or Freehand's share of it) is exhausted.
    StoppedUsageLimit,
    /// `stopped_refusal` (`agent.Agent.submit`): the model's safety classifier declined the turn. The text is what the
    /// person is told.
    StoppedRefusal(String),
    /// The person cancelled.
    Cancelled,
}

/// The read-only inputs and the injected seams of a turn: the person's stop button, the observer, the clocks, the
/// hooks and the tool gate.
///
/// Every `Option` seam lives here on purpose. Nothing in this group is written once a turn is running, so a function
/// may hold a shared borrow of it (`&TurnIo`) while it mutates the turn's state: that split is what lets the retry
/// skeleton read the stop button and the observer without owning the whole context.
pub struct TurnIo<'a> {
    /// The person's stop button (`agent.Agent.__init__`). A fresh token per turn; a cancelled token is never revived.
    pub cancel: Option<CancellationToken>,
    /// `agent.observer`: `fn(kind, data)`, swallowing panics like `agent.Agent.__init__`.
    ///
    /// An `Arc` rather than a borrow because the provider layer runs the call on a thread of its own: the stream
    /// events of `_on_stream` (`agent.Agent.__init__`) have to travel there, which needs a `Send + Sync` handle.
    pub observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    /// `time.monotonic` for [`progress::Reminder`] (`agent.Agent.__init__`); `None` reads the real monotonic clock.
    pub monotonic: Option<progress::Clock>,
    /// `time.time` for the status line and `save_meta`'s `elapsed_s`; fixed clocks keep transcripts byte-stable.
    pub clock: Option<&'a dyn Fn() -> f64>,
    /// `random.uniform(0.9, 1.1)` (`agent.Agent.__init__`), the multiplier on every exponential wait. Left `None` the loop
    /// samples the clock; a test installs a fixed-seed sampler so a backoff sequence can be asserted exactly
    /// (A-M3-11) without depending on randomness.
    pub jitter: Option<&'a dyn Fn() -> f64>,
    /// `agent.tools_gate` (`agent.Agent.__init__`): the files' snapshot, opened by the interface that started the turn.
    ///
    /// A **bash** call waits for it before the command runs (`agent.Agent.__init__`); nothing else in the loop does,
    /// which is the whole point — the model gets its first call while the snapshot is still being taken. `None`
    /// (headless, CLI, a session with no workbench) is upstream's `gate is None`: no wait at all.
    pub tools_gate: Option<Arc<crate::agent::ToolsGate>>,
    /// `self.pre_bash_hook`/`post_bash_hook` (`agent.Agent.__init__`): the session's hooks, when an interface attached
    /// them. `None` runs no hook at all — the default for fixtures and temporary agents.
    pub hooks: Option<Arc<crate::hooks::Hooks>>,
    /// `agent.Agent._interactive` (0.2.0): a session can move between an interactive interface and a headless script,
    /// and `request_user_input` is an interactive host's tool only. [`run_turn`] reads it to decide whether a
    /// `request_user_input` call runs or comes back as `unknown tool`.
    pub interactive: bool,
    /// `self.user_input` (`agent.Agent.__init__`, 0.2.0): only interfaces that can collect answers install this
    /// tool. `None` — a headless run, a fixture, a host that cannot ask — leaves the call unanswered.
    pub user_input: Option<Arc<crate::questions::Questions>>,
}

/// The state a turn accumulates and rewrites: the transcript, its counters, the queued notes and the request
/// bookkeeping.
///
/// This is the only group the loop mutates, which is why the borrowed transcript lives here rather than with the
/// environment: a function that needs to rewrite an item list takes `&mut TurnCtx` and reads `state.store` in place
/// instead of moving the list out and putting it back.
pub struct TurnState<'a> {
    pub store: &'a mut TranscriptStore,
    pub meta: &'a mut Value,
    /// The outstanding notes and alerts, flushed into one message before the status line.
    pub notes: &'a mut Vec<String>,
    /// `agent._req`'s source: the number of the last request the session's call trace recorded (`calltrace.Trace.request`,
    /// `:93-108`), i.e. a **whole-session** counter that starts at `0` and is resumed from `requests.jsonl`
    /// (`calltrace.Trace.request`), never a per-turn one. The session driver passes its own counter here; left `None`, a
    /// bare [`run_turn`] counts in `request_seq` so the journal still gets a number, not `null`.
    pub requests: Option<&'a mut u64>,
    /// The number this state has handed out when `requests` is `None`.
    pub request_seq: u64,
    /// The number the most recent model call was sent as (`agent.Agent.run_turn`): `account()` journals it as `request`.
    pub last_request: Option<u64>,
    /// `resp["_latency_s"]` of the last successful call (`agent.Agent.run_turn`), for `latency_s` and `model_latency_s`.
    pub last_latency_s: f64,
    /// `self._compacting`: true while a summary request runs. It suppresses stream events (`agent.Agent.run_turn`) and
    /// marks the `model_call` journal line with `purpose: "compaction"` (`agent.Agent.run_turn`).
    pub compacting: bool,
    /// `self.context_est` (`agent.Agent`): the estimate after an edit until the next request reports usage (F93).
    pub context_est: Option<u64>,
    /// 0.1.6 cache keep-alive state: when the last request began, its wire body and cached prefix size.
    pub request_started: Option<f64>,
    pub cache_tokens: u64,
    pub keepalive_wire: Option<Value>,
    pub keepalive_t0: Option<f64>,
    pub keepalive_tokens: u64,
    /// `self._summary_key` (`agent.Agent.__init__`, 0.2.0): the fingerprint of the summary request that produced the
    /// compaction in effect. A service that rejects the compacted history gets it written to
    /// `meta["rejected_compaction"]`, so the same summary is never paid for twice.
    pub summary_key: String,
}

/// Where a turn runs: its directory, the config it obeys, the model client it asks, and the queue of messages typed
/// while it runs.
///
/// The values are read-only once the turn starts, so this group is borrowed shared by nearly every helper — which
/// is exactly why it is separate from [`TurnState`]: reading `env.cfg` cannot conflict with mutating `state.meta`.
pub struct TurnEnv<'a> {
    /// Where `transcript.json`, `meta.json` and `log/` live.
    pub dir: &'a Path,
    pub cfg: &'a Value,
    pub client: &'a dyn ModelClient,
    /// `agent._inbox` (`agent.Agent.__init__`): messages typed while a turn runs, with their image parts, in delivery
    /// order. The loop drains it at the top of every iteration (`agent.Agent.__init__`), before `turn += 1`.
    pub inbox: Option<&'a Mutex<Vec<PendingMessage>>>,
    /// Where the turn loop publishes its live context snapshot for the web controller (F92).
    pub live: Option<&'a Arc<Mutex<Value>>>,
}

/// Everything a turn needs that is not the model.
///
/// The three groups exist so a borrow can cover one without the other two: the loop reads the transcript through
/// `state.store` while it still mutates `state.meta`, and the injected seams sit in `io` where nothing writes them.
/// [`TurnCtx::new`] fills every field, so callers never enumerate them.
pub struct TurnCtx<'a> {
    pub state: TurnState<'a>,
    pub env: TurnEnv<'a>,
    pub io: TurnIo<'a>,
}

impl<'a> TurnCtx<'a> {
    pub fn new(
        store: &'a mut TranscriptStore,
        meta: &'a mut Value,
        cfg: &'a Value,
        dir: &'a Path,
        notes: &'a mut Vec<String>,
        client: &'a dyn ModelClient,
    ) -> Self {
        Self {
            state: TurnState {
                store,
                meta,
                notes,
                requests: None,
                request_seq: 0,
                last_request: None,
                last_latency_s: 0.0,
                compacting: false,
                context_est: None,
                request_started: None,
                cache_tokens: 0,
                keepalive_wire: None,
                keepalive_t0: None,
                keepalive_tokens: 0,
                summary_key: String::new(),
            },
            env: TurnEnv {
                dir,
                cfg,
                client,
                inbox: None,
                live: None,
            },
            io: TurnIo {
                cancel: None,
                observer: None,
                monotonic: None,
                clock: None,
                jitter: None,
                tools_gate: None,
                hooks: None,
                interactive: true,
                user_input: None,
            },
        }
    }
}

impl<'a> TurnState<'a> {
    /// The number the next request goes out as, and the one `account()` will journal.
    ///
    /// Upstream gets this from `provider.send` → `Agent.sending` → `Trace.request` (`agent.Agent.sending`), which
    /// bumps `self.n` *before* returning it (`calltrace.Trace.request`/`108`) and starts at `0`, so the
    /// first request of a session is `1` and every attempt — a retry included — takes the next number. That is why
    /// the bump lives here, at the one place an attempt is really sent, and not in `account()`: a retried attempt
    /// that fails still consumed a trace number upstream.
    fn next_request(&mut self) -> u64 {
        let number = match self.requests.as_deref_mut() {
            Some(counter) => {
                *counter += 1;
                *counter
            }
            None => {
                self.request_seq += 1;
                self.request_seq
            }
        };
        self.last_request = Some(number);
        number
    }
}

/// How one model call failed, as the loop sees it: the person stopped it, or the call could not be answered.
enum RunErr {
    Cancelled,
    Failed(ModelFailure),
}

impl From<ModelFailure> for RunErr {
    fn from(failure: ModelFailure) -> Self {
        RunErr::Failed(failure)
    }
}

/// Publish what `GET /api/sessions/{sid}/context` shows while a turn runs (F92): the live items, the last
/// reported context size and the configured window.
pub fn publish_live(ctx: &TurnCtx<'_>) {
    let Some(sink) = ctx.env.live else { return };
    let snapshot = json!({
        "items": ctx.state.store.items,
        "last_context_tokens": meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS),
        "context_window": ctx.env.cfg.get("context_window").cloned().unwrap_or(Value::Null),
    });
    if let Ok(mut slot) = sink.lock() {
        *slot = snapshot;
    }
}

/// Run one turn. The caller loops until this returns something other than [`TurnEnd::Replied`].
pub async fn run_turn(ctx: &mut TurnCtx<'_>) -> Result<TurnEnd, ModelFailure> {
    ensure_meta(ctx);
    publish_live(ctx);
    // `agent.Agent.journal`: "Keep session-wide turn numbers while giving each run its own loop budget." `meta["turn"]`
    // keeps accumulating across runs (the status line, `meta.json` and the journal name the session-wide number);
    // only the stop condition below is a difference. A resumed session therefore gets a fresh budget, which is the
    // #37 fix: `-c/--resume` used to start already over the limit.
    let start_turn = meta_u64(ctx.state.meta, meta::TURN);
    let mut empty_replies = 0u32;
    // `agent.Agent.start`: the reminder exists only when `progress_updates` is exactly `True`.
    let mut progress = progress_enabled(ctx.env.cfg).then(|| progress::Reminder::new(ctx.io.monotonic.clone()));
    // `agent.Agent.start`: after an overflow retry, that turn must not try to compact a second time.
    let mut overflow_compacted = false;
    // `rollback` (0.1.6): the pre-compaction items and edit flag while a summary is in effect.
    let mut rollback: Option<(Vec<Value>, bool)> = None;
    // `agent.Agent.run_turn` (0.2.0): Persistent reasoning keeps a deadline item in the transcript. A *headless* run
    // pins the one it started with — there is nobody to restore it if an edit dropped it — while an interactive run
    // re-reads it after every response, because the service may hand out a new one.
    let persistent = crate::agent::persistent_requested(ctx.env.cfg);
    let mut deadline = if persistent && !ctx.io.interactive {
        crate::agent::latest_deadline(&ctx.state.store.items)
    } else {
        None
    };
    'turn: loop {
        // `agent.Agent.start` — the stop conditions are checked *before* the turn counter moves, and the turn
        // limit compares against this run's first turn, not the session's.
        if meta_u64(ctx.state.meta, meta::TURN).saturating_sub(start_turn) >= max_turns(ctx.env.cfg) {
            return Ok(TurnEnd::TurnsExhausted);
        }
        if let Some(reason) = budget_stop(ctx.state.meta, ctx.env.cfg) {
            return Ok(TurnEnd::MaxCost(reason));
        }
        if is_cancelled(ctx) {
            return Ok(TurnEnd::Cancelled);
        }
        // `agent.Agent.run_turn` — another process or the person may have edited the transcript between turns.
        adopt_edits(ctx, "before the call")?;
        // `agent.Agent.run_turn` (0.2.0): the Persistent clock rides in the transcript, so an edit that dropped it
        // (or replaced it) would make every later request fail at the service. Stop instead of paying for that.
        if deadline.is_some() && crate::agent::latest_deadline(&ctx.state.store.items) != deadline {
            return Err(ModelFailure::new(
                "The edited transcript changed the Persistent deadline. Restore it to continue.",
            ));
        }
        // Older histories and offline edits may still refer to local files. Freeze them before the first send.
        let frozen = crate::agent::capture_transcript_images(ctx.env.cfg, ctx.env.dir, &ctx.state.store.items);
        if frozen != ctx.state.store.items {
            ctx.state.store.items = frozen;
            save_transcript_now(ctx, true)?;
        }
        // `agent.Agent.run_turn`: notes belong *before* the coming request, never after it.
        flush_notes(ctx);
        // `agent.Agent.run_turn`: queued/steered messages enter the transcript here, before the counter moves.
        consume_pending(ctx, rollback.as_mut().map(|(items, _)| items))?;
        bump(ctx.state.meta, meta::TURN, 1);
        publish_live(ctx);

        // `agent.Agent.run_turn`: threshold compaction, unless this turn already compacted for an overflow.
        // 0.1.6: remember the list before a summary; a service rejecting the compacted history restores it.
        if rollback.is_none() {
            let before_items = ctx.state.store.items.clone();
            let before_pending = ctx.state.store.edited_pending;
            match compact_context(ctx, false).await {
                Ok(true) => rollback = Some((before_items, before_pending)),
                Ok(false) => {}
                Err(RunErr::Cancelled) => return Ok(TurnEnd::Cancelled),
                Err(RunErr::Failed(failure)) => return Err(failure),
            }
        }
        // `agent.Agent.run_turn`: the summary call may have spent money, so the limit is checked a second time.
        if let Some(reason) = budget_stop(ctx.state.meta, ctx.env.cfg) {
            return Ok(TurnEnd::MaxCost(reason));
        }
        // `agent.Agent.run_turn`: the reminder is appended straight to the provider, not through `notes`, then
        // journaled and saved so the transcript on disk is what the next request sends.
        if let Some(reminder) = progress.as_mut() {
            if let Some(note) = reminder.note() {
                append_note(ctx, note);
                journal_event(ctx, "progress_reminder", json!({"count": reminder.sent()}));
                save_transcript_now(ctx, true)?;
            }
        }

        observe(ctx, "model_call", json!({"turn": meta_u64(ctx.state.meta, meta::TURN)}));
        ctx.state.request_started = Some(now(ctx));
        // `agent.Agent.run_turn`: with compaction enabled, remember what this request is made of. After the call the
        // service's reported `input_tokens` become the anchor `context_tokens` reuses.
        let provider = compaction::provider_name(ctx.env.cfg);
        let checkpoint = compaction::settings(ctx.env.cfg)
            .enabled
            .then(|| compaction::usage_checkpoint(&ctx.state.store.items, ctx.env.cfg, &provider));
        let reply = match call_model(ctx).await {
            Ok(reply) => reply,
            Err(RunErr::Cancelled) => return Ok(TurnEnd::Cancelled),
            Err(RunErr::Failed(failure)) => {
                // `agent.Agent.run_turn` (0.2.0): the Persistent clock is not something a recovery branch can repair.
                if persistent && failure.code.as_deref() == Some("reasoning_deadline_exceeded") {
                    return Err(ModelFailure::new(crate::agent::DEADLINE_EXPIRED));
                }
                if persistent && matches!(failure.status, 200 | 400 | 422) && persistent_rejection(&failure.body) {
                    // `self.failure_text(exc)`: the status is 200/400/422, so the sign-in hint this call needs for a
                    // 401 is never reached.
                    let provider = crate::compaction::provider_name(ctx.env.cfg);
                    let rendered = crate::failure_text::failure_text(
                        &failure,
                        ctx.env.cfg,
                        &provider,
                        ctx.state.meta.get(meta::AUTH).and_then(Value::as_str),
                        crate::failure_text::LOGIN_HINT,
                    );
                    return Err(ModelFailure::new(format!(
                        "Persistent reasoning was rejected: {rendered}"
                    )));
                }
                // The recovery table is a value: [`classify_recovery`] decides *which* branches apply and in which
                // order (`agent.Agent.run_turn`); this loop only performs them. A branch that changes nothing falls
                // through to the next candidate, which is how the original if-chain behaved.
                let candidates = classify_recovery(
                    &failure,
                    RecoveryInputs {
                        edited_pending: ctx.state.store.edited_pending,
                        last_good_exists: TranscriptStore::last_good_path(ctx.env.dir).exists(),
                        overflow_compacted,
                        rollback: rollback.is_some(),
                    },
                );
                for recovery in candidates {
                    match recovery {
                        // `agent.Agent.run_turn`: an effort validation error cannot be repaired by rewriting.
                        Recovery::EffortInvalid => return Err(failure),
                        // `agent.Agent.run_turn`: one forced compaction; if it cannot help, `context_full`.
                        Recovery::OverflowCompaction => {
                            let before_items = ctx.state.store.items.clone();
                            let before_pending = ctx.state.store.edited_pending;
                            let compacted = match compact_context(ctx, true).await {
                                Ok(compacted) => compacted,
                                Err(RunErr::Cancelled) => return Ok(TurnEnd::Cancelled),
                                Err(RunErr::Failed(inner)) => return Err(inner),
                            };
                            if !compacted {
                                return Ok(TurnEnd::ContextFull(context_full_message(ctx)));
                            }
                            rollback = Some((before_items, before_pending));
                            overflow_compacted = true;
                            continue 'turn;
                        }
                        Recovery::OverflowExhausted => return Ok(TurnEnd::ContextFull(context_full_message(ctx))),
                        // `agent.Agent.run_turn` — A-M3-08 / R-10.
                        Recovery::RollBack => {
                            roll_back_to_last_good(ctx, &failure)?;
                            continue 'turn;
                        }
                        // `agent.Agent.run_turn`: calls without results; only a real repair continues.
                        Recovery::PairMissingCalls => {
                            let added = ctx.env.client.pair_calls(
                                &mut ctx.state.store.items,
                                "[harness] this tool call has no result: the agent process stopped before it returned",
                            );
                            if added == 0 {
                                continue;
                            }
                            ctx.state.notes.push(format!(
                                "[harness] {added} tool call(s) had no result because the agent process stopped before they returned; each got an error result. Re-run them if still needed."
                            ));
                            journal_event(ctx, "tool_result_repair", json!({"added": added}));
                            save_transcript_now(ctx, true)?;
                            save_meta_now(ctx)?;
                            continue 'turn;
                        }
                        // `agent.Agent.run_turn` — R-11: a rejected image poisons every later request.
                        Recovery::StripImages => {
                            let removed = ctx.env.client.strip_images(&mut ctx.state.store.items);
                            if removed == 0 {
                                continue;
                            }
                            let body = truncate_chars(&failure.body, 1000);
                            // Only a status-bearing 400/422 gets the note; a 200 stream failure has already had
                            // its streamed text shown, and upstream writes no note for it (`agent.Agent.run_turn`).
                            if matches!(failure.status, 400 | 422) {
                                append_note(
                                    ctx,
                                    &format!(
                                        "[harness] the API rejected an attached image (HTTP {}), so every image \
                                         attached so far was removed from your transcript. Inspect such files with \
                                         bash before viewing them. Error: {body}",
                                        failure.status
                                    ),
                                );
                            }
                            journal_event(ctx, "image_strip", json!({"error": body}));
                            save_transcript_now(ctx, true)?;
                            save_meta_now(ctx)?;
                            continue 'turn;
                        }
                        // `agent.Agent.run_turn`: reasoning items only verify for the model that wrote them.
                        Recovery::StripReasoning => {
                            let removed = ctx.env.client.strip_reasoning(&mut ctx.state.store.items);
                            if removed == 0 {
                                continue;
                            }
                            let body = truncate_chars(&failure.body, 1000);
                            append_note(
                                ctx,
                                &format!(
                                    "[harness] the API rejected earlier reasoning items (HTTP 400), so they were removed from your transcript. Error: {body}"
                                ),
                            );
                            journal_event(ctx, "reasoning_strip", json!({"error": body}));
                            save_transcript_now(ctx, true)?;
                            save_meta_now(ctx)?;
                            continue 'turn;
                        }
                        // `agent.Agent.run_turn`: the plan's usage limit is a terminal state.
                        Recovery::UsageLimit => return Ok(TurnEnd::StoppedUsageLimit),
                        // `agent.Agent.run_turn`: an explicit context-length error is `context_full`.
                        Recovery::ContextLength => return Ok(TurnEnd::ContextFull(context_full_message(ctx))),
                        // Nothing recognised: report the failure. It leaves the loop rather than returning, so the
                        // compaction revert below still gets its turn (0.2.0 tries every repair first).
                        Recovery::Report => break,
                    }
                }
                // `agent.Agent.run_turn` (0.2.0): the service rejected the compacted history. Restoring the original
                // avoids paying for the same summary again, so the paid summary request is remembered as rejected
                // and the run stops. This sits *after* every repair branch: a compacted tail may only have needed
                // the same image, tool-pair or reasoning repair as any other request.
                if failure.rejects_transcript_edit() {
                    if let Some((items, edited)) = rollback.take() {
                        if let Some(map) = ctx.state.meta.as_object_mut() {
                            map.insert(
                                "rejected_compaction".to_string(),
                                Value::String(ctx.state.summary_key.clone()),
                            );
                        }
                        ctx.state.store.items = items;
                        ctx.state.store.edited_pending = edited;
                        // `if not self.edited_pending: self._edit_tail.clear()` (0.2.0): the restored history is the
                        // one without a pending edit, so there is nothing left for a tail to preserve.
                        if !edited {
                            set_edit_tail(ctx.state.meta, None);
                        }
                        ctx.state.context_est = Some(compaction::context_tokens_with(
                            ctx.env.cfg,
                            &ctx.state.store.items,
                            ctx.state.meta,
                            &compaction::provider_name(ctx.env.cfg),
                        ));
                        journal_event(
                            ctx,
                            "transcript_revert",
                            json!({"reason": "compaction", "error": truncate_chars(&failure.body, 1500)}),
                        );
                        save_transcript_now(ctx, true)?;
                        save_meta_now(ctx)?;
                        return Err(ModelFailure::new(format!(
                            "The service rejected the compacted conversation. Restored the original and stopped to avoid repeated summary charges. {}",
                            failure.message
                        )));
                    }
                }
                return Err(failure);
            }
        };

        // `agent.Agent.run_turn` (0.2.0): the request was accepted, so the last rejected-summary fingerprint no
        // longer applies — a later compaction may try again.
        if let Some(map) = ctx.state.meta.as_object_mut() {
            map.remove("rejected_compaction");
        }
        // `agent.Agent.run_turn`: the API accepted what we sent, so an edit is no longer "pending".
        ctx.state.store.edited_pending = false;
        // `self._edit_tail.clear()` (0.2.0): what the tail was there for — a rejected edit — can no longer happen.
        set_edit_tail(ctx.state.meta, None);
        account(ctx, &reply);
        prepare_keepalive(ctx, &reply);
        rollback = None;
        publish_live(ctx);
        // `agent.Agent.run_turn`: the request was accepted, so its real input count anchors the next estimate.
        if let Some(mut checkpoint) = checkpoint {
            if let Some(map) = checkpoint.as_object_mut() {
                map.insert(
                    "tokens".to_string(),
                    json!(meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS)),
                );
            }
            if let Some(meta) = ctx.state.meta.as_object_mut() {
                meta.insert(crate::meta::COMPACTION_USAGE.to_string(), checkpoint);
            }
        }
        // `agent.Agent.run_turn`: the next turn starts from a clean slate again.
        overflow_compacted = false;

        // `agent.Agent.run_turn`: a classifier refusal ends the turn before any output is digested, saved or run.
        if let Some(details) = refusal_details(&reply) {
            let discarded = reply.items.len();
            let category = details.get("category").cloned().unwrap_or(Value::Null);
            journal_event(
                ctx,
                "refusal",
                json!({"details": details, "discarded_blocks": discarded}),
            );
            let mut fields = Map::new();
            fields.insert("category".to_string(), category.clone());
            fields.insert("discarded_blocks".to_string(), json!(discarded));
            ctx.env.client.trace_note("refusal", fields);
            log(
                ctx,
                &format!(
                    "classifier refusal [{}] on {}: stopped",
                    category.as_str().unwrap_or("unknown"),
                    crate::agent::py_str(ctx.env.cfg.get("model"))
                ),
            );
            let suffix = category
                .as_str()
                .filter(|category| !category.is_empty())
                .map(|category| format!(" ({category})"))
                .unwrap_or_default();
            return Ok(TurnEnd::StoppedRefusal(format!(
                "the model's safety classifier declined this turn{suffix}; nothing from that response was kept or run"
            )));
        }

        // `agent.Agent.run_turn` (0.2.0): an expired Persistent clock ends the run before the response is digested —
        // nothing from it can be sent back.
        if persistent
            && reply
                .incomplete_details
                .as_ref()
                .and_then(|details| details.get("reason"))
                .and_then(Value::as_str)
                == Some("reasoning_deadline_exceeded")
        {
            return Err(ModelFailure::new(crate::agent::DEADLINE_EXPIRED));
        }
        // `keep_reasoning = persistent or bool(cfg.get("keep_reasoning_items", True))`: the encrypted reasoning *is*
        // the Persistent conversation, so it is never dropped for a persistent session.
        let keep_reasoning = persistent || py_bool(ctx.env.cfg.get("keep_reasoning_items"), true);
        let Digest {
            items: new_items,
            calls,
            reply: text,
        } = ctx.env.client.digest(&reply, keep_reasoning);
        if persistent {
            // `latest_deadline(new_items) or deadline`: the service may hand out a new clock on any response.
            deadline = crate::agent::latest_deadline(&new_items).or(deadline);
            if deadline.is_none() {
                return Err(ModelFailure::new(
                    "No Persistent deadline returned. Check whether this connection supports it.",
                ));
            }
        }

        // `agent.Agent.run_turn`: a completed response with no answer is retried without adding empty assistant
        // turns; three in a row end the run.
        if calls.is_empty() && text.trim().is_empty() && reply.status != "incomplete" {
            empty_replies += 1;
            // `kept_new = [item for item in new_items if persistent or item.get("role") == "user"]`: a Persistent
            // session's reasoning items belong to the retry as much as the user items do.
            ctx.state.store.items.extend(
                new_items
                    .iter()
                    .filter(|item| persistent || item.get("role").and_then(Value::as_str) == Some("user"))
                    .cloned(),
            );
            save_transcript_now(ctx, true)?;
            save_meta_now(ctx)?;
            if empty_replies >= 3 {
                return Err(ModelFailure::new(
                    "the model returned no assistant text or tool calls in 3 consecutive responses; \
                     no final answer was received",
                ));
            }
            log(
                ctx,
                &format!(
                    "model returned no assistant text or tool calls; retrying in {}s ({}/2)",
                    fmt_g(RETRY_DELAY_S),
                    empty_replies
                ),
            );
            observe(
                ctx,
                "retry",
                json!({
                    "reason": "the model sent an empty reply",
                    "status": Value::Null,
                    "wait_s": RETRY_DELAY_S,
                    "attempt": empty_replies,
                    "max_retries": 2,
                    "layer": "empty",
                }),
            );
            if sleep_cancellable(ctx, RETRY_DELAY_S).await {
                return Ok(TurnEnd::Cancelled);
            }
            continue;
        }
        empty_replies = 0;
        // `agent.Agent.run_turn`: only a reply with text counts as progress, and only after the empty-reply branch
        // has decided it is not a retry.
        if let Some(reminder) = progress.as_mut() {
            reminder.observe(&text);
        }

        let response_start = ctx.state.store.items.len();
        ctx.state.store.items.extend(new_items);
        publish_live(ctx);
        if reply.status == "incomplete" {
            // `agent.now`: `json.dumps(resp.get("incomplete_details"))`. The value now travels from the client
            // (it used to be absent, so this line always wrote `null`); a client that genuinely had none still
            // prints `null`, which is what upstream prints then too.
            ctx.state.notes.push(format!(
                "[harness] the model response was cut off: {}",
                jsonpy::dumps(reply.incomplete_details.as_ref().unwrap_or(&Value::Null))
            ));
        }
        if !text.is_empty() {
            journal_event(ctx, "assistant", json!({"text": text}));
        }

        // `agent.Agent.run_turn` — tool calls run one at a time, in the order the model asked for them.
        // Optional subtasks (`FREEHAND_SUBTASKS=1`): every `subtask` call of this reply starts together before
        // the loop records results in the model's order, so sibling subtasks really overlap.
        let tool_calls = calls.len();
        // The guard owns a child token: when a turn returns early (cancel or an error from another tool), the
        // token is cancelled and every spawned task gets to run its own `kill_tree` cleanup before this turn ends.
        let mut subtask_handles = SubtaskGuard::default();
        if crate::subtask::enabled() {
            if let Some(binary) = crate::subtask::resolve_binary() {
                let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(crate::subtask::concurrency()));
                let depth = crate::subtask::depth();
                let cwd = workdir(ctx);
                let cancel = ctx.io.cancel.clone().unwrap_or_default().child_token();
                subtask_handles.cancel = cancel.clone();
                let default_timeout = crate::subtask::default_timeout_s();
                for (index, call) in calls.iter().enumerate() {
                    if call.get("name").and_then(Value::as_str) != Some("subtask") {
                        continue;
                    }
                    let Ok(args) = parse_arguments(call.get("arguments")) else {
                        continue;
                    };
                    let Some(task) = args
                        .get("task")
                        .and_then(Value::as_str)
                        .filter(|task| !task.trim().is_empty())
                    else {
                        continue;
                    };
                    let timeout_s = args
                        .get("timeout_s")
                        .and_then(int_float)
                        .filter(|seconds| (1..=3600).contains(seconds))
                        .map(|seconds| seconds as u64)
                        .unwrap_or(default_timeout);
                    let cfg = ctx.env.cfg.clone();
                    let task = task.to_string();
                    let cwd = cwd.clone();
                    let cancel = cancel.clone();
                    let binary = binary.clone();
                    let semaphore = std::sync::Arc::clone(&semaphore);
                    let observer = ctx.io.observer.clone();
                    let slot = index + 1;
                    let progress: Option<std::sync::Arc<dyn Fn(&str, Value) + Send + Sync>> =
                        observer.map(|observer| {
                            std::sync::Arc::new(move |kind: &str, data: Value| {
                                observer(kind, json!({"slot": slot, "data": data}));
                            }) as std::sync::Arc<dyn Fn(&str, Value) + Send + Sync>
                        });
                    subtask_handles.handles.insert(
                        index,
                        tokio::spawn(async move {
                            crate::subtask::run(
                                &cfg,
                                &task,
                                &cwd,
                                Duration::from_secs(timeout_s),
                                &cancel,
                                semaphore,
                                &binary,
                                depth,
                                index + 1,
                                progress,
                            )
                            .await
                        }),
                    );
                }
            }
        }
        for (index, call) in calls.iter().enumerate() {
            if is_cancelled(ctx) {
                subtask_handles.cancel_and_wait().await;
                return Ok(TurnEnd::Cancelled);
            }
            match run_one_call(ctx, call, index + 1, subtask_handles.handles.remove(&index)).await {
                Ok(()) => {}
                Err(RunErr::Cancelled) => {
                    subtask_handles.cancel_and_wait().await;
                    return Ok(TurnEnd::Cancelled);
                }
                Err(RunErr::Failed(failure)) => {
                    subtask_handles.cancel_and_wait().await;
                    return Err(failure);
                }
            }
        }

        // ---- the teardown order of docs §2.2; do not move a line of this block ------------------------------ //
        // `agent.Agent.save_transcript` ★ adopt an edit made through bash during this turn. `saved_len` stays where the last
        // `save_transcript` left it, so the tail is the current turn's items and nothing is appended twice.
        // 0.1.6: the next disposable Copilot session imports the new tool output too; keep this estimate out of billing.
        if !calls.is_empty() && compaction::provider_name(ctx.env.cfg) == "copilot" {
            let extra = compaction::estimate(&Value::Array(ctx.state.store.items[response_start..].to_vec()));
            ctx.state.context_est = Some(meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS) + extra);
        }
        adopt_edits(ctx, "mid-turn")?;
        // `agent.Agent.save_transcript` ★ notes become one provider message, then the status line goes last.
        flush_notes(ctx);
        let status_line = status_line(ctx);
        if status_line_enabled(ctx.env.cfg) {
            // `agent.Agent.save_transcript`
            let note = ctx.env.client.note(&status_line);
            ctx.state.store.items.push(note);
        }
        // `agent.Agent.save_transcript` ★ the transcript first (it updates sha/len and copies last_good) ...
        save_transcript_now(ctx, true)?;
        // `agent.Agent.save_transcript` ★ ... then meta, which persists the sha the transcript just changed.
        save_meta_now(ctx)?;
        // `agent.Agent.save_transcript`
        log(
            ctx,
            &format!(
                "{} | {tool_calls} tool calls | {} items",
                status_line.get(10..).unwrap_or(&status_line),
                ctx.state.store.items.len()
            ),
        );
        // --------------------------------------------------------------------------------------------------- //

        // `agent.Agent.run_turn`: the turn ends only when there were no tool calls **and** the reply was not cut
        // short. An incomplete reply means the model ran out of room, so the loop calls it again rather than
        // ending the turn — the turn limit above is what keeps that from running forever.
        if calls.is_empty() && reply.status != "incomplete" {
            return Ok(TurnEnd::Replied);
        }
    }
}

/// `handle_refusal(resp)` (`agent.Agent.handle_refusal`): the response's refusal marker, including the older shape where the
/// marker is a `refusal` content part rather than a top-level field. `None` means a normal reply.
fn refusal_details(reply: &ModelReply) -> Option<Value> {
    if let Some(details) = &reply.refusal {
        return Some(details.clone());
    }
    for item in &reply.items {
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let parts = item.get("content").and_then(Value::as_array);
        if parts.is_some_and(|parts| {
            parts
                .iter()
                .any(|part| part.get("type").and_then(Value::as_str) == Some("refusal"))
        }) {
            return Some(json!({"type": "refusal"}));
        }
    }
    None
}

/// `RETRY_DELAY_S` — `agent.RETRY_DELAY_S`: the base of every exponential wait.
const RETRY_DELAY_S: f64 = 0.2;

/// `CONNECTION_RETRY_DELAY_S` — `agent.CONNECTION_RETRY_DELAY_S`: the connection layer waits 5, 10, 20, 40, 60, 60, … s
/// (`agent.CONNECTION_RETRY_DELAY_S`), independent of the stream layer's 0.2 s base.
const CONNECTION_RETRY_DELAY_S: f64 = 5.0;

/// `retry_delay()` (`agent.CONNECTION_RETRY_DELAY_S`): `RETRY_DELAY_S * 2 ** min(attempt, 32) * random.uniform(0.9, 1.1)`.
///
/// The multiplier is passed in rather than sampled here: the budget is a sum of these values, so a test that
/// asserts an exact wait sequence must own the randomness (see `TurnCtx::io.jitter`, A-M3-11).
fn retry_delay(attempt: u32, jitter: f64) -> f64 {
    RETRY_DELAY_S * 2f64.powi(attempt.min(32) as i32) * jitter
}

/// The connection layer's wait: `min(5 * 2 ** min(n, 4), 60)` (`agent.retry_delay`).
fn connection_delay(attempt: u32) -> f64 {
    (CONNECTION_RETRY_DELAY_S * 2f64.powi(attempt.min(4) as i32)).min(60.0)
}

/// `_retry_limit` (`agent.Agent._retry_limit`): `min(100, max(0, value))`, with the default when the key is null.
fn retry_limit(cfg: &Value, key: &str, default: u32) -> u32 {
    let value = cfg.get(key).and_then(Value::as_f64).unwrap_or(default as f64);
    value.clamp(0.0, 100.0) as u32
}

/// Which retry budget an attempt belongs to: the three layers `agent.py` keeps separate.
///
/// A type rather than a `&str`: the layer name used to be a string literal repeated in the limit, the wait, the log
/// line and a `HashMap<String, u32>` key, so a typo changed behaviour silently. It is also the L3 contract's
/// vocabulary — the per-layer budgets, the batch hop from request to stream, and the connection layer's unbounded
/// wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Layer {
    /// `_send_request`'s own retries (`agent.Agent._send_request`, `request_max_retries`).
    Request,
    /// The `call_model` loop (`agent.Agent._send_request`, `stream_max_retries`).
    Stream,
    /// The connection branch (`agent.Agent._send_request`); unbounded by default.
    Connection,
}

impl Layer {
    fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Stream => "stream",
            Self::Connection => "connection",
        }
    }

    /// The layer a [`ModelFailure`] names; a failure that named none is a stream failure (`agent.Agent.call_model`).
    fn of(failure: &ModelFailure) -> Self {
        match failure.layer.as_str() {
            "request" => Self::Request,
            "connection" => Self::Connection,
            _ => Self::Stream,
        }
    }
}

/// The three per-layer budgets and the shared wait budget, read from the config once (`agent.Agent.load_state`).
struct RetryPolicy<'a> {
    cfg: &'a Value,
    /// `retry_budget_s`: an additional cap on the sum of waits, shared by every layer and consulted *before*
    /// sleeping, so a refusal costs the person no wait.
    budget: Option<f64>,
}

impl<'a> RetryPolicy<'a> {
    fn new(cfg: &'a Value) -> Self {
        Self {
            budget: cfg.get("retry_budget_s").and_then(Value::as_f64),
            cfg,
        }
    }

    /// How many attempts a layer gets before it gives up, or `None` for "until the budget or the stop button":
    ///
    /// * `request` — `request_max_retries` (default 4), `agent.Agent._send_once`;
    /// * `connection` — unbounded while `unbounded_connection_retries` is true (the default, `agent.Agent._send_once`); it is
    ///   a lost network, not a bad request, and waiting is the fix (`agent.Agent._send_once`). With the flag off it falls back
    ///   to the stream limit, since it no longer has a budget of its own;
    /// * `stream` — `stream_max_retries` (default 5, `agent.Agent._send_once`).
    fn limit(&self, layer: Layer) -> Option<u32> {
        match layer {
            Layer::Request => Some(retry_limit(self.cfg, "request_max_retries", 4)),
            Layer::Connection if py_bool(self.cfg.get("unbounded_connection_retries"), true) => None,
            _ => Some(retry_limit(self.cfg, "stream_max_retries", 5)),
        }
    }

    /// The wait the chosen layer would sleep before its next attempt, given the service's own advice.
    ///
    /// `Retry-After` wins outright and carries no jitter (`agent.Agent._send_once`, `agent.Agent.call_model`): the service named the
    /// moment, and spreading load around it is not this port's business.
    fn delay(&self, layer: Layer, attempt: u32, retry_after: Option<f64>, jitter: f64) -> f64 {
        if let Some(seconds) = retry_after {
            return seconds;
        }
        match layer {
            Layer::Connection => connection_delay(attempt),
            _ => retry_delay(attempt, jitter),
        }
    }
}

/// Which repairs a failed model call may be given, in the order upstream tries them (`agent.Agent.interrupted`).
///
/// The order *is* the policy: an effort error is final; a forced compaction comes before anything else; a transcript
/// roll back beats repairing calls; and a usage limit or an explicit context-length error ends the turn before any
/// transcript is rewritten. Branches whose repair changes nothing (no call to pair, no image to strip) fall through
/// to the next candidate, which is why this is a list and not a single verdict — the original code expressed the same
/// fact by falling out of an `if`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recovery {
    /// An effort validation error: nothing is repairable, report it.
    EffortInvalid,
    /// A context overflow: compact once and continue.
    OverflowCompaction,
    /// The overflow already had its forced compaction: `context_full`.
    OverflowExhausted,
    /// An edited transcript the API rejected, with a last good copy to restore.
    RollBack,
    /// Calls without results: pair them with an error result and retry.
    PairMissingCalls,
    /// A rejected image: strip every image and retry.
    StripImages,
    /// Rejected reasoning items: strip them and retry.
    StripReasoning,
    /// The plan's usage limit: a terminal state.
    UsageLimit,
    /// An explicit context-length error: `context_full`.
    ContextLength,
    /// Nothing recognised: report the failure.
    Report,
}

/// The facts [`classify_recovery`] needs, read once so the decision is a pure function of them.
#[derive(Debug, Clone, Copy)]
struct RecoveryInputs {
    /// A transcript edit is pending (`TranscriptStore::edited_pending`).
    edited_pending: bool,
    /// The last accepted transcript exists and can be restored.
    last_good_exists: bool,
    /// The forced compaction after an overflow already ran this turn.
    overflow_compacted: bool,
    /// A compaction is in effect (`rollback` is held). 0.2.0: only a *manual* edit reverts immediately; a compacted
    /// tail gets the repair branches first, so the summary is not paid for twice.
    rollback: bool,
}

/// The ordered candidates for repairing `failure` (`agent.Agent.interrupted`).
fn classify_recovery(failure: &ModelFailure, inputs: RecoveryInputs) -> Vec<Recovery> {
    let mut candidates = Vec::with_capacity(4);
    // `agent.Agent.interrupted`: an effort validation error cannot be repaired by rewriting the transcript.
    if failure.status == 400 && body_matches(&failure.body, &["effort", "reasoning_effort"]) {
        candidates.push(Recovery::EffortInvalid);
    }
    // `agent.Agent.interrupted`: a context overflow gets one forced compaction; if that cannot help (or already ran), the
    // run ends as `context_full` instead of retrying a request that cannot fit.
    if compaction::overflow(failure.status, failure.code.as_deref(), &failure.body) {
        candidates.push(if inputs.overflow_compacted {
            Recovery::OverflowExhausted
        } else {
            Recovery::OverflowCompaction
        });
    }
    // `agent.Agent.run_turn` — A-M3-08 / R-10: only an *edited* transcript whose failure rejects the edit and whose
    // last good copy exists can be rolled back. 0.2.0: a compaction in effect (`rollback`) is not a manual edit, so
    // it goes to the compaction revert instead, after every repair has had its turn.
    if inputs.edited_pending && !inputs.rollback && failure.rejects_transcript_edit() && inputs.last_good_exists {
        candidates.push(Recovery::RollBack);
    }
    // `agent.Agent.run_turn`: the API found calls without results.
    if failure.status == 400 && freehand_core::tools::unpaired_regex().is_match(&failure.body) {
        candidates.push(Recovery::PairMissingCalls);
    }
    // `agent.Agent.run_turn` — R-11: a rejected image poisons every later request.
    if image_rejected(failure) {
        candidates.push(Recovery::StripImages);
    }
    // `agent.Agent.run_turn`: a rejected reasoning item only verifies for the model that wrote it.
    if failure.status == 400
        && body_matches(
            &failure.body,
            &["reasoning", "encrypted", "thinking", "signature", "thought"],
        )
    {
        candidates.push(Recovery::StripReasoning);
    }
    // `agent.Agent.run_turn`: the plan's usage limit is a terminal state, not a generic error.
    if failure.code.as_deref() == Some(freehand_providers::retry::USAGE_LIMIT_CODE) {
        candidates.push(Recovery::UsageLimit);
    }
    // `agent.Agent.run_turn`: an explicit context-length error is `context_full` even when compaction never ran (the
    // overflow detector is broader than the message patterns).
    if failure.code.as_deref() == Some("context_length_exceeded") || context_length_error(&failure.body) {
        candidates.push(Recovery::ContextLength);
    }
    candidates.push(Recovery::Report);
    candidates
}

/// Whether this failure is worth another attempt, decided by the provider crate's ported gates rather than a
/// second copy of the tables (`freehand_providers::retry`).
///
/// * a transport failure that never got a response has no status to gate on, and the connection layer exists to
///   retry it (`agent.StreamFailure`);
/// * a stream failure is an event, not a status, and follows `StreamFailure`'s rule (`agent.StreamFailure`);
/// * everything else is an HTTP status plus the service's code: every 5xx, 408/409/429, unless the code is one of
///   the 18 that retrying cannot fix (`agent.StreamFailure`, `agent.StreamFailure`).
fn retryable(failure: &ModelFailure, layer: Layer, retry_after: Option<f64>) -> bool {
    // Auth and TLS failures are final (F7/F18): retrying cannot refresh a missing sign-in or trust a bad certificate.
    if matches!(
        failure.code.as_deref(),
        Some("need_login" | "auth_refresh" | "ssl_cert")
    ) {
        return false;
    }
    // `agent.StreamFailure`: the transport already spent its three local attempts and wrote the sentence that says
    // what to start. Retrying it at the call layer would undo that limit and hide the answer.
    if failure.status == 0 && failure.code.as_deref() == Some(freehand_providers::transport::LOCAL_REFUSED_CODE) {
        return false;
    }
    // 0.1.4 (`agent.Agent.start`): some servers report an overflow as a 5xx; resending cannot make it fit.
    if compaction::overflow(failure.status, failure.code.as_deref(), &failure.body) {
        return false;
    }
    match layer {
        // The request layer only ever re-sends 5xx (`_send_request`: `exc.status < 500` raises, F19).
        Layer::Request => freehand_providers::retry::request_retryable(failure.status, failure.code.as_deref()),
        // Call-layer failures: a stream/transport event uses StreamFailure's rule; a real HTTP status uses
        // call_model's stricter advice rule (408/409, rate-limit or Retry-After 429, Retry-After 5xx — F88).
        Layer::Stream if failure.status == 0 || failure.status == 200 => {
            provider_retry::stream_failure_parts_retryable(failure.code.as_deref(), retry_after)
        }
        Layer::Stream => provider_retry::call_layer_retryable(failure.status, failure.code.as_deref(), retry_after),
        Layer::Connection => failure.status == 0,
    }
}

/// `agent.Agent.call_model`: which failures let the call layer open another batch after the request layer gave up.
fn server_advises_another_batch(failure: &ModelFailure, retry_after: Option<f64>) -> bool {
    let rate_limit = matches!(
        failure.code.as_deref(),
        Some("rate_limit_exceeded" | "rate_limit_error")
    );
    failure.status == 408
        || failure.status == 409
        || (failure.status == 429 && rate_limit)
        || ((failure.status == 429 || failure.status >= 500) && retry_after.is_some())
}

/// `random.uniform(0.9, 1.1)` (`agent._innermost`), from the injected sampler when a test installed one.
fn wait_jitter(ctx: &TurnCtx<'_>) -> f64 {
    match ctx.io.jitter {
        Some(sample) => sample(),
        None => default_jitter(),
    }
}

/// A `[0.9, 1.1)` sample from splitmix64 over a clock seed and a process-wide counter.
///
/// Upstream uses `random.uniform`, i.e. the Mersenne Twister; only the distribution matters here, so this avoids a
/// dependency. Two samples taken in the same nanosecond still differ because of the counter, which is what keeps
/// two concurrent turns from marching in lockstep.
fn default_jitter() -> f64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let seed = nanos ^ COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let unit = (z >> 11) as f64 / (1u64 << 53) as f64;
    0.9 + 0.2 * unit
}

/// `call_model()` for the turn's own transcript and config.
///
/// The transcript is passed to the retry skeleton as a borrow of `state.store.items` (see [`CallItems::Turn`]), so
/// there is no move-out/move-back: the loop reads the list in place and the state stays where it is.
async fn call_model(ctx: &mut TurnCtx<'_>) -> Result<ModelReply, RunErr> {
    let cfg = ctx.env.cfg;
    // `agent.Agent.call_model` (0.2.0): `persistent` needs a supported model and an OpenAI Responses API key. The
    // check happens before the first request is built, so an unsupported connection fails once with the sentence
    // instead of retrying a 400 the account can never make work.
    if crate::agent::persistent_requested(cfg) && !crate::agent::supports_persistent(cfg) {
        return Err(RunErr::Failed(ModelFailure::new(crate::agent::PERSISTENT_UNAVAILABLE)));
    }
    let observer = ctx.io.observer.clone();
    call_model_with(ctx, CallItems::Turn, cfg, observer).await
}

/// Which transcript one model call sends.
///
/// The turn's own items are read in place out of `state.store`; a compaction summary request is a body that is not
/// part of the transcript and is passed as an owned slice. The two cases used to be expressed by moving the
/// transcript out of the context and putting it back, which is exactly the borrow dance this variant replaces.
#[derive(Clone, Copy)]
enum CallItems<'a> {
    /// `TurnState::store.items` — the turn's own transcript.
    Turn,
    /// A request body built elsewhere (the compaction summary requests).
    External(&'a [Value]),
}

/// `call_model()` (`agent.Agent.call_model`) over an explicit transcript and config.
///
/// The two are parameters because `compact_context` sends its summary requests through the same retry skeleton
/// (`compaction.SummaryRequest` shares "cancellation, transports and accounting with the real agent"), and those
/// request bodies are not the turn's own items.
async fn call_model_with(
    ctx: &mut TurnCtx<'_>,
    items: CallItems<'_>,
    cfg: &Value,
    observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
) -> Result<ModelReply, RunErr> {
    // Settings → Context prompt (`docs/07` 253): free text injected with every turn's request as a trailing
    // note (developer message on Responses, user message on Chat), built on the side so the transcript on disk
    // never grows with it. Compaction summary requests are left alone.
    let context_prompt = cfg
        .get("context_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let turn_items_with_prompt: Option<Vec<Value>> = match (&items, context_prompt) {
        (CallItems::Turn, Some(text)) => {
            let mut list = ctx.state.store.items.clone();
            list.push(ctx.env.client.note(text));
            Some(list)
        }
        _ => None,
    };
    // `compaction.Context` keeps its own `request_ends = []`: the summary request carries no explicit prompt-cache
    // breakpoints and does not advance the session's history. Built beside the retry loop so the borrow outlives the
    // awaited request future.
    let summary_cfg: Option<Value> = if let CallItems::External(_) = &items {
        let mut guarded = cfg.clone();
        if let Value::Object(map) = &mut guarded {
            map.insert(
                freehand_providers::send::SUMMARY_REQUEST_KEY.to_string(),
                Value::Bool(true),
            );
        }
        Some(guarded)
    } else {
        None
    };
    let policy = RetryPolicy::new(cfg);
    let mut waited = 0.0f64;
    let mut attempts: HashMap<Layer, u32> = HashMap::new();
    loop {
        if is_cancelled(ctx) {
            return Err(RunErr::Cancelled);
        }
        // `agent.now` (`_send_once`): `t1` before the send, `_latency_s = now() - t1` after it, and the
        // request number taken when the body is about to go out (`agent.now`). A failed attempt sets neither.
        ctx.state.next_request();
        ctx.env.client.set_turn(meta_u64(ctx.state.meta, meta::TURN) as i64);
        let started = now(ctx);
        // Dropping the pending future is this port's `resp.fp.raw._sock.shutdown` (`agent.now`): a real
        // client aborts the request when its future is dropped, so the stop button is not deferred to the reply.
        // The token is also handed to the client itself, because the Copilot adapter is a child process that only a
        // polled `check` (`providers.Copilot`) can stop; every other client ignores it.
        let request = match items {
            CallItems::External(items) => {
                let guarded = summary_cfg.as_ref().unwrap_or(cfg);
                ctx.env
                    .client
                    .call_streaming_cancellable(items, guarded, observer.clone(), ctx.io.cancel.clone())
            }
            CallItems::Turn => match &turn_items_with_prompt {
                Some(list) => {
                    ctx.env
                        .client
                        .call_streaming_cancellable(list, cfg, observer.clone(), ctx.io.cancel.clone())
                }
                None => ctx.env.client.call_streaming_cancellable(
                    &ctx.state.store.items,
                    cfg,
                    observer.clone(),
                    ctx.io.cancel.clone(),
                ),
            },
        };
        let result = match &ctx.io.cancel {
            Some(token) => tokio::select! {
                result = request => result,
                _ = token.cancelled() => return Err(RunErr::Cancelled),
            },
            None => request.await,
        };
        let latency = now(ctx) - started;
        // `agent.Agent.call_model`/…: every exception branch re-checks the stop button before deciding anything, so a
        // transport that was cancelled while it reported an error ends the turn as cancelled, never as that error.
        if is_cancelled(ctx) {
            return Err(RunErr::Cancelled);
        }
        let mut failure = match result {
            Ok(reply) => {
                ctx.state.last_latency_s = latency;
                // `agent.steered(texts)` (`agent.Agent.steered`): text the live socket took in mid-turn left the
                // inbox and is journaled as delivered, which is what puts it on the page.
                let steered = ctx.env.client.take_steered();
                if !steered.is_empty() {
                    if let Some(inbox) = ctx.env.inbox {
                        let mut inbox = inbox.lock().unwrap_or_else(|error| error.into_inner());
                        for text in &steered {
                            if let Some(index) = inbox
                                .iter()
                                .position(|message| message.text == *text && message.images.is_empty())
                            {
                                inbox.remove(index);
                            }
                        }
                    }
                    for text in &steered {
                        journal_event(ctx, "user", json!({"text": text, "queued": true, "steered": true}));
                        observe(ctx, "delivered", json!({"text": text, "steered": true}));
                    }
                }
                return Ok(reply);
            }
            Err(failure) => failure,
        };
        // `_gave_up` stamps how long the call had already waited, whether or not this attempt retries again.
        failure.retried_s = waited;
        let mut layer = Layer::of(&failure);
        // Call-layer classification (F88/F19/F18): the request layer owns 5xx only; 408/409/429 use the stream
        // budget; timeouts are bounded like stream failures; 4xx validation errors fail immediately.
        if layer == Layer::Request && failure.status < 500 {
            layer = Layer::Stream;
        }
        if layer == Layer::Connection && failure.code.as_deref() == Some("timeout") {
            layer = Layer::Stream;
        }
        // The client is the only part that sees reply headers: ask it before judging, because a stream failure's
        // retryability depends on whether the service said when to come back (`agent.Agent._gave_up`).
        let retry_after = ctx.env.client.retry_after(&failure);
        // `agent.image_input_error` — R-10/R-11: a failure that arrived inside a successful stream is **not retried**
        // when it would only be refused again: an image rejection (`image_input_error`) or a rejection of the
        // edited transcript while an edit is pending. Retrying first would spend the whole retry budget and hide
        // the recovery branch in `run_turn` behind a different error.
        if (layer == Layer::Stream || failure.status == 200)
            && (image_input_error(&failure.body)
                || (ctx.state.store.edited_pending && failure.rejects_transcript_edit()))
        {
            return Err(RunErr::Failed(failure));
        }
        if !retryable(&failure, layer, retry_after) {
            return Err(RunErr::Failed(failure));
        }
        // `agent.Agent.call_model`: when the request layer's own retries are gone, a server that said when to come
        // back (408/409, a rate-limit 429, or any 429/5xx with `Retry-After`) earns one batch of stream retries.
        // Without this a long rate limit gives up far earlier than upstream.
        let limit = policy.limit(layer);
        let mut used = attempts.get(&layer).copied().unwrap_or(0);
        if limit.is_some_and(|limit| used >= limit) {
            if layer == Layer::Request && server_advises_another_batch(&failure, retry_after) {
                let stream_limit = policy.limit(Layer::Stream);
                let stream_used = attempts.get(&Layer::Stream).copied().unwrap_or(0);
                if stream_limit.is_some_and(|limit| stream_used >= limit) {
                    if ctx.env.client.fallback_http(&failure.message) {
                        attempts.clear();
                        continue;
                    }
                    return Err(RunErr::Failed(failure));
                }
                layer = Layer::Stream;
                used = stream_used;
            } else if ctx.env.client.fallback_http(&failure.message) {
                // The WebSocket budget is spent: the next attempt goes over HTTPS with a fresh budget (F11).
                attempts.clear();
                continue;
            } else {
                return Err(RunErr::Failed(failure));
            }
        }
        let delay = policy.delay(layer, used, retry_after, wait_jitter(ctx));
        // `_backoff` (`agent.Agent._backoff`): the budget is an additional cap on waits, shared by every layer, and
        // it is consulted *before* sleeping — a refusal must not cost the person another wait.
        if let Some(budget) = policy.budget {
            if waited + delay > budget {
                return Err(RunErr::Failed(failure));
            }
        }
        log(
            ctx,
            &format!(
                "model call failed ({}); retrying in {}s ({} retry {})",
                failure.message,
                fmt_g(delay),
                layer.as_str(),
                used + 1
            ),
        );
        observe(
            ctx,
            "retry",
            json!({
                "reason": failure.message,
                "status": failure.status,
                "wait_s": delay,
                "attempt": used + 1,
                "detail": truncate_chars(&failure.body, 2000),
                "layer": layer.as_str(),
                "max_retries": limit,
                "waiting_for_network": layer == Layer::Connection,
            }),
        );
        if sleep_cancellable(ctx, delay).await {
            return Err(RunErr::Cancelled);
        }
        waited += delay;
        *attempts.entry(layer).or_insert(0) += 1;
        if failure.status == 429 || failure.status >= 500 {
            bump(ctx.state.meta, meta::THROTTLE_WAITS, 1);
            bump_f64(ctx.state.meta, meta::THROTTLE_WAIT_S, delay);
        }
    }
}

/// `cfg.get("progress_updates") is True` (`agent.Agent.submit`): only the JSON boolean enables the reminder, so `1`,
/// `"true"` and a missing key all leave it off.
fn progress_enabled(cfg: &Value) -> bool {
    matches!(cfg.get("progress_updates"), Some(Value::Bool(true)))
}

/// `append_note()` (`agent.Agent.append_note`): a harness note straight into the provider, bypassing the `notes` queue.
fn append_note(ctx: &mut TurnCtx<'_>, text: &str) {
    let note = ctx.env.client.note(text);
    ctx.state.store.items.push(note);
}

/// `cfg["context_window"]` as a token count; `0` means "not configured", which [`compaction::threshold`] receives
/// as "no window" the way a missing key does upstream.
fn context_window(cfg: &Value) -> u64 {
    cfg.get("context_window")
        .and_then(int_float)
        .filter(|value| *value > 0)
        .unwrap_or(0) as u64
}

/// `agent.Agent.submit`: drain the inbox into `user` items, in delivery order, before the turn counter moves.
///
/// Journal and observer differ on purpose: the journal records the image *count* (`images=len(images)`), the
/// observer the image parts themselves, because the interface redraws them.
fn consume_pending(ctx: &mut TurnCtx<'_>, rollback: Option<&mut Vec<Value>>) -> Result<(), ModelFailure> {
    let Some(inbox) = ctx.env.inbox else {
        return Ok(());
    };
    let pending = {
        let mut guard = inbox.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut *guard)
    };
    if pending.is_empty() {
        return Ok(());
    }
    let mut rollback = rollback;
    for message in &pending {
        let item = append_user(ctx, &message.text, &message.images);
        if let Some(items) = rollback.as_deref_mut() {
            // `rollback[0].append(message.copy())` (0.2.0): a message that arrived while the forced summary was
            // running belongs to the history a rejected compaction puts back.
            items.push(item);
        }
    }
    // `if pending and self.edited_pending: self.save_transcript(); self.save_meta()` (0.2.0): a message that arrived
    // while an edit was pending is part of the tail a rejection would restore, so it must be on disk too.
    if ctx.state.store.edited_pending {
        save_transcript_now(ctx, true)?;
        save_meta_now(ctx)?;
    }
    for message in &pending {
        journal_event(
            ctx,
            "user",
            json!({"text": message.text, "queued": true, "images": message.images.len()}),
        );
        observe(
            ctx,
            "delivered",
            json!({"text": message.text, "images": message.images}),
        );
    }
    Ok(())
}

/// `_append_user(text, images)` (`agent.Agent._append_user`, 0.2.0): the user message every path appends.
///
/// Two things make it more than an append: while an edit is pending, the item joins the edit tail (so a rejected
/// edit restores it), and an image it carries is captured first, so the transcript and the tail share the snapshot
/// rather than the inline attachment.
fn append_user(ctx: &mut TurnCtx<'_>, text: &str, images: &[Value]) -> Value {
    let mut item = ctx.env.client.user_parts(text, images);
    if ctx.state.store.edited_pending && !images.is_empty() {
        if let Some(captured) =
            crate::agent::capture_transcript_images(ctx.env.cfg, ctx.env.dir, std::slice::from_ref(&item))
                .into_iter()
                .next()
        {
            item = captured;
        }
    }
    ctx.state.store.items.push(item.clone());
    if ctx.state.store.edited_pending {
        let mut tail = edit_tail(ctx.state.meta);
        tail.push(item.clone());
        set_edit_tail(ctx.state.meta, Some(&tail));
    }
    item
}

/// `agent.Agent.run_turn`: the message patterns the API uses for a context that no longer fits.
fn context_length_error(body: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)context (length|window)|maximum context|prompt is too long|input token count.*exceeds|exceeded the model's context size",
        )
        .expect("the context-length regex is valid")
    })
    .is_match(body)
}

/// The `context_full` summary (`agent.Agent.run_turn`): the window and the last request's real input size, so the
/// person can see how far over the line the turn was.
fn context_full_message(ctx: &TurnCtx<'_>) -> String {
    let window = context_window(ctx.env.cfg);
    let window = if window > 0 {
        format!(" of {}", group_thousands(window as i64))
    } else {
        String::new()
    };
    let last = meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS);
    format!(
        "the context no longer fits the model's window{window} tokens \
         (last request: {} tokens before this turn)",
        group_thousands(last as i64)
    )
}

/// `f"{n:,}"`: GB/T-style three-digit grouping, which is what Python's comma format writes for these counts.
fn group_thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// `compaction_event(kind, **fields)` (`agent.Agent.compaction_event`): journal and observer, in that order.
fn compaction_event(ctx: &TurnCtx<'_>, kind: &str, fields: Value) {
    journal_event(ctx, kind, fields.clone());
    observe(ctx, kind, fields);
}

/// `compact_context(force=False)` (`agent.Agent.compact_context`): replace the old part of the transcript with a summary.
///
/// `Ok(false)` is upstream's `False` — nothing was done, or the attempt failed in a way that must not end the turn
/// (the failure is journaled as `compaction_failed`). `Ok(true)` means `ctx.state.store.items` was replaced and saved.
/// A summary call is a real model call: it goes through [`call_model_with`], is accounted in `meta`, and its
/// stream events are suppressed exactly like `_on_stream`'s `_compacting` check (`agent.Agent._on_stream`).
async fn compact_context(ctx: &mut TurnCtx<'_>, force: bool) -> Result<bool, RunErr> {
    let enabled = compaction::settings(ctx.env.cfg).enabled;
    let reason = if force {
        "overflow"
    } else if enabled {
        "threshold"
    } else {
        "fallback"
    };
    let window = context_window(ctx.env.cfg);
    let provider = compaction::provider_name(ctx.env.cfg);
    let plan = if force {
        compaction::plan_forced_with(&ctx.state.store.items, window, ctx.env.cfg, ctx.state.meta, &provider)
    } else {
        compaction::plan_with(&ctx.state.store.items, window, ctx.env.cfg, ctx.state.meta, &provider)
    };
    let Some(plan) = plan else {
        return Ok(false);
    };
    // `agent.Agent.compact_context`: the stop button wins over a compaction that has not sent anything yet.
    if is_cancelled(ctx) {
        return Err(RunErr::Cancelled);
    }
    // `agent.Agent.compact_context` (0.2.0): a follow-up may change the retained tail without changing the paid summary
    // request at all, so the fingerprint is taken over the requests themselves. A compaction the service already
    // rejected is not paid for twice.
    let request = compaction::summary_request(&ctx.state.store.items, &plan);
    let summary_key = compaction::fingerprint(request.get("requests").unwrap_or(&Value::Null));
    if ctx.state.meta.get("rejected_compaction").and_then(Value::as_str) == Some(summary_key.as_str()) {
        return Ok(false);
    }

    let before = plan.tokens_before;
    let original_sha = ctx.state.store.transcript_sha.clone();
    // `last_context, context_est = meta["last_context_tokens"], self.context_est` (`agent.Agent.account`). The summary
    // call's `account()` overwrites the first; `finally` puts the real value back and persists it.
    let saved = compaction::snapshot_accounting(ctx.state.meta, ctx.state.context_est);
    observe(
        ctx,
        "compaction_start",
        json!({"tokens_before": before, "reason": reason}),
    );

    // The transcript stays where it is while the summary runs: `summarize` builds its own owned request bodies from
    // it (`compaction::summary_request` clones what it needs) and never mutates the list, so the old move-out /
    // move-back dance bought nothing and is gone. Nothing else can observe the list mid-summary either — the loop
    // is the only holder of `&mut TurnCtx` and it is awaiting here.
    ctx.state.compacting = true;
    let outcome = summarize(ctx, &request).await;
    ctx.state.compacting = false;

    // `finally` (`agent.Agent.cancel`): restore the real counters and save `meta` on success, failure and cancel
    // alike — the summary request leaves its own input size behind otherwise.
    compaction::restore_on_failure(ctx.state.meta, saved);
    ctx.state.context_est = saved.context_est;
    if let Err(error) = save_meta_now(ctx) {
        return Err(RunErr::Failed(error));
    }

    let summary = match outcome {
        Ok(summary) => summary,
        Err(RunErr::Cancelled) => return Err(RunErr::Cancelled),
        Err(RunErr::Failed(failure)) => {
            compaction_event(ctx, "compaction_failed", json!({"error": failure.message}));
            return Ok(false);
        }
    };

    // `agent.Agent.compact_context`: a summary that is empty or does not shrink the context must not be kept.
    let mut replacement_items = compaction::apply(&ctx.state.store.items, &summary, &plan);
    // 0.2.0: signed thinking (Anthropic) and encrypted reasoning (Responses) belong to the prefix the summary
    // replaced, so both providers lose it here. `apply` clones what it keeps, so the rollback history and the
    // archive still hold the original items.
    let strip_reasoning = matches!(
        compaction::provider_name(ctx.env.cfg).as_str(),
        "anthropic" | freehand_providers::RESPONSES
    );
    if strip_reasoning && replacement_items.len() > 1 {
        let mut kept: Vec<Value> = replacement_items.split_off(1);
        ctx.env.client.strip_reasoning(&mut kept);
        replacement_items.extend(kept);
    }
    // `agent.Agent.compact_context` (0.2.0): a Persistent session's clock item is part of the conversation, so the
    // newest deadline goes back right after the summary even when the summarized head held it.
    if crate::agent::persistent_requested(ctx.env.cfg) {
        if let Some(deadline) = crate::agent::latest_deadline(&ctx.state.store.items) {
            if !replacement_items.contains(&deadline) {
                replacement_items.insert(1.min(replacement_items.len()), deadline);
            }
        }
    }
    let replacement = Value::Array(replacement_items);
    let original = Value::Array(ctx.state.store.items.clone());
    if summary.is_empty() || compaction::estimate(&replacement) >= compaction::estimate(&original) {
        compaction_event(
            ctx,
            "compaction_failed",
            json!({"error": "the summary would not reduce the context"}),
        );
        return Ok(false);
    }

    // `agent.Agent.compact_context`: a concurrent edit of transcript.json must beat a summary of the old version.
    adopt_edits(ctx, "before the call")?;
    if ctx.state.store.transcript_sha != original_sha {
        compaction_event(
            ctx,
            "compaction_failed",
            json!({"error": "the transcript changed while summarizing; kept the edit"}),
        );
        return Ok(false);
    }

    // `agent.Agent.compact_context`: archive the pre-compaction items before replacing them.
    let turn = meta_u64(ctx.state.meta, meta::TURN) as u32;
    let archive = match compaction::write_archive(
        &ctx.env.dir.join("log").join("outputs"),
        turn,
        &random_hex8(),
        &ctx.state.store.items,
    ) {
        Ok(path) => path,
        Err(error) => {
            // `write_json` failing is an `OSError` upstream, which `compact_context` catches and reports.
            compaction_event(
                ctx,
                "compaction_failed",
                json!({"error": format!("the archive could not be written: {error}")}),
            );
            return Ok(false);
        }
    };

    let old_items = ctx.state.store.items.len();
    let replacements = match replacement {
        Value::Array(items) => items,
        _ => unreachable!("apply always returns an array"),
    };
    // `agent.Agent.compact_context`: the compaction is a context edit too.
    ctx.env.client.trace_edit(
        turn as u64,
        "compaction",
        original.as_array().map(Vec::as_slice).unwrap_or(&[]),
        &replacements,
    );
    let new_items = replacements.len();
    // `agent.Agent.compact_context`: remember which paid request produced this summary, for the rejection path.
    ctx.state.summary_key = summary_key;
    ctx.state.store.items = replacements;
    // `agent.Agent.compact_context`: the summary is not accepted by the API yet, so the next save must not promote it to
    // `last_good`; the stale usage anchor and the old context estimate go with the old items.
    ctx.state.store.edited_pending = true;
    if let Some(map) = ctx.state.meta.as_object_mut() {
        map.remove(crate::meta::COMPACTION_USAGE);
    }
    save_transcript_now(ctx, true)?;
    save_meta_now(ctx)?;
    // `agent.Agent.compact_context`: the accepted summary resets the prompt-cache history (`self.request_ends = []`).
    ctx.env.client.clear_request_ends();
    // `agent.Agent.compact_context`: `self.context_est = _compaction.context_tokens(self)` (F93).
    let estimated_after = compaction::context_tokens_with(
        ctx.env.cfg,
        &ctx.state.store.items,
        ctx.state.meta,
        &compaction::provider_name(ctx.env.cfg),
    );
    ctx.state.context_est = Some(estimated_after);
    compaction_event(
        ctx,
        "compaction",
        json!({
            "tokens_before": before,
            "estimated_tokens_after": estimated_after,
            "old_items": old_items,
            "new_items": new_items,
            "archive": archive.display().to_string(),
            "reason": reason,
            "fallback": !enabled,
        }),
    );
    publish_live(ctx);
    Ok(true)
}

/// The summary requests of one compaction (`agent.Agent.compact_context`), as the joined text the replacement uses.
///
/// Each request is `{items, cfg, max_output_tokens}` from [`compaction::summary_request`]; the early-messages split
/// is the second request and carries its own heading (`## Current Task (Early Messages)`), exactly as upstream.
///
/// The requests are built by the caller (0.2.0): `compact_context` fingerprints them before anything is sent, so a
/// summary the service already refused is not paid for again.
async fn summarize(ctx: &mut TurnCtx<'_>, request: &Value) -> Result<String, RunErr> {
    if let Some(error) = request.get("error").and_then(Value::as_str) {
        return Err(RunErr::Failed(ModelFailure::new(error.to_string())));
    }
    let requests: Vec<Value> = request
        .get("requests")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    for (index, wired) in requests.iter().enumerate() {
        let request_items: Vec<Value> = wired
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let request_cfg = wired.get("cfg").cloned().unwrap_or_else(|| json!({}));
        // 0.1.6: a split summary can have spent the budget on its first part.
        if let Some(reason) = budget_stop(ctx.state.meta, ctx.env.cfg) {
            return Err(RunErr::Failed(ModelFailure::new(reason)));
        }
        // `agent.Agent.compact_context`: the same retry skeleton as a normal call, with the summary request's config.
        let reply = call_model_with(ctx, CallItems::External(&request_items), &request_cfg, None).await?;
        account(ctx, &reply);
        let Digest { calls, reply: text, .. } = ctx.env.client.digest(&reply, false);
        // `agent.Agent.compact_context`: only a completed, refusal-free answer with no tool calls and real text summarises.
        if reply.status != "completed"
            || !calls.is_empty()
            || text.trim().is_empty()
            || reply.refusal.is_some()
            || reply.stop_reason.as_deref() == Some("refusal")
        {
            return Err(RunErr::Failed(ModelFailure::new(
                "the summary was empty, incomplete, refused, or contained tool calls",
            )));
        }
        // The second request is the early-messages split (`agent.Agent.compact_context`).
        let heading = if index > 0 {
            "## Current Task (Early Messages)\n"
        } else {
            ""
        };
        parts.push(format!("{heading}{}", text.trim()));
    }
    Ok(parts.join("\n\n"))
}

/// `uuid.uuid4().hex[:8]`: the archive name's random suffix. Same origin as `Agent::session_id` — the format is
/// what matters, not that Python's UUID4 was used to draw it.
fn random_hex8() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let n = COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let seed = nanos ^ n ^ u64::from(std::process::id());
    let mut hasher = sha2::Sha256::new();
    hasher.update(seed.to_le_bytes());
    let digest = hasher.finalize();
    digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect()
}

/// One tool call, in the exact order of `agent.Agent.run_turn`.
///
/// `tool_calls` moves before the journal so a crash mid-command still shows the call was made. `bash_calls` is not
/// touched here: it belongs to `tool_bash` and only counts a command that actually produced output
/// (`agent.Agent.run_turn`), which is why a cancelled command is not counted (`docs/06-impl-agentloop.md` §1.5).
async fn run_one_call(
    ctx: &mut TurnCtx<'_>,
    call: &Value,
    k: usize,
    subtask: Option<tokio::task::JoinHandle<Result<String, String>>>,
) -> Result<(), RunErr> {
    let name = call.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let (args, invalid) = match parse_arguments(call.get("arguments")) {
        Ok(args) => {
            let invalid = call
                .get("invalid")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| invalid_arguments(&name, &args))
                .or_else(|| {
                    if name == "subtask" && crate::subtask::enabled() {
                        let ok = args
                            .get("task")
                            .and_then(Value::as_str)
                            .is_some_and(|task| !task.trim().is_empty());
                        (!ok).then(|| "subtask: missing or invalid argument task; nothing was run".to_string())
                    } else {
                        None
                    }
                });
            (args, invalid)
        }
        Err(error) => (
            json!({}),
            Some(format!("{name}: arguments are not valid JSON ({error})")),
        ),
    };

    bump(ctx.state.meta, meta::TOOL_CALLS, 1);
    journal_event(ctx, "tool_call", json!({"tool": name, "args": jsonpy::dumps(&args)}));

    let out_path = if name == "bash" && invalid.is_none() {
        Some(out_path(ctx, k))
    } else {
        None
    };
    observe(
        ctx,
        "tool_start",
        json!({
            "name": name,
            "args": args,
            "output": out_path.as_ref().map(|path| path.display().to_string()),
        }),
    );

    let result = match invalid {
        Some(text) => text,
        None if name == "bash" => match run_bash(ctx, &args, k).await {
            Ok(text) => text,
            Err(bash::BashFailure::Cancelled) => {
                // Tell the interface the running step is stopped before the turn ends cancelled: without it the
                // server black-box still thinks a tool is live (F85).
                observe(
                    ctx,
                    "tool_end",
                    json!({"name": name, "args": args, "result": "", "stopped": true}),
                );
                return Err(RunErr::Cancelled);
            }
            // `agent.Agent.run_turn`: a tool that raises is the model's to see, not a crash — the error text becomes
            // the result and the turn goes on.
            Err(bash::BashFailure::Tool(message)) => {
                journal_event(
                    ctx,
                    "tool_error",
                    json!({"tool": name, "error": truncate_chars(&message, 3000)}),
                );
                message
            }
        },
        None if name == "subtask" => match (crate::subtask::enabled(), subtask) {
            (false, _) => "unknown tool subtask".to_string(),
            (true, Some(handle)) => match handle.await {
                Ok(Ok(text)) => text,
                Ok(Err(message)) => {
                    if ctx.io.cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                        return Err(RunErr::Cancelled);
                    }
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&message, 3000)}),
                    );
                    message
                }
                Err(error) => {
                    let message = format!("subtask task failed: {error}");
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&message, 3000)}),
                    );
                    message
                }
            },
            (true, None) => "subtask: the sub-agent could not be started".to_string(),
        },
        // `agent.Agent.run_turn` (0.2.0): the interactive host's tool. A headless run, or a host that installed no
        // `Questions`, answers exactly as it did before the tool existed: `unknown tool request_user_input`.
        None if name == "request_user_input" && ctx.io.interactive && ctx.io.user_input.is_some() => {
            let questions = Arc::clone(ctx.io.user_input.as_ref().expect("checked above"));
            let question_args = args.clone();
            let cancel = ctx.io.cancel.clone();
            // `self._check_cancel`: the stop button is a question, so the blocked call can keep asking it.
            let cancelled: Arc<dyn Fn() -> bool + Send + Sync> =
                Arc::new(move || cancel.as_ref().is_some_and(|token| token.is_cancelled()));
            let checked = Arc::clone(&cancelled);
            // A `wait` call blocks until a person answers, so it never runs on the runtime's thread.
            let outcome = tokio::task::spawn_blocking(move || questions.call(&question_args, &*checked)).await;
            match outcome {
                Ok(Ok(result)) => {
                    journal_event(ctx, "tool_result", json!({"tool": name, "result": result}));
                    result
                }
                Ok(Err(crate::questions::QuestionError::Cancelled)) => {
                    observe(
                        ctx,
                        "tool_end",
                        json!({"name": name, "args": args, "result": "", "stopped": true}),
                    );
                    return Err(RunErr::Cancelled);
                }
                // `agent.Agent.run_turn`: a tool that raises is the model's to see, not a crash.
                Ok(Err(crate::questions::QuestionError::Invalid(message))) => {
                    let text = format!("{name}: the tool call failed (ValueError: {message})");
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&text, 3000)}),
                    );
                    text
                }
                Err(error) => {
                    let text = format!("{name}: the tool call failed (RuntimeError: {error})");
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&text, 3000)}),
                    );
                    text
                }
            }
        }
        None => format!("unknown tool {name}"),
    };

    let call_id = call.get("call_id").and_then(Value::as_str);
    let item = ctx.env.client.tool_result(call_id, &result);
    ctx.state.store.items.push(item);
    observe(ctx, "tool_end", json!({"name": name, "args": args, "result": result}));
    Ok(())
}

/// `tool_bash` (`agent.Agent.tool_bash`) minus the two hooks, whose injection points are in the control plane.
///
/// The two knobs upstream reads from the config are read here and passed down: `shell_environment_policy` and
/// `tool_output_max_chars` (`agent.Agent.tool_bash`, `1555`).
async fn run_bash(ctx: &mut TurnCtx<'_>, args: &Value, k: usize) -> Result<String, bash::BashFailure> {
    // `agent.Agent.tool_bash`: `while gate is not None and not gate.wait(0.2): self._check_cancel()`. The wait is the
    // first thing `tool_bash` does — before the command is even read — so no command can start before the snapshot
    // it could be undone to exists. A cancel during the wait raises `Cancelled` upstream (`agent.Agent.tool_bash`)
    // instead of being answered as a tool error, which is the [`bash::BashFailure::Cancelled`] path here: the turn
    // ends cancelled and **the command never runs**.
    if let Some(gate) = ctx.io.tools_gate.clone() {
        if !wait_for_tools_gate(ctx, &gate).await {
            return Err(bash::BashFailure::Cancelled);
        }
    }

    let command = args.get("command").and_then(Value::as_str).unwrap_or("").to_string();

    // `agent.Agent.compact_context`: two validation errors come back as tool text, not as a failed turn.
    let raw_timeout = match args.get("timeout_s") {
        Some(value) if !value.is_null() => value.clone(),
        _ => ctx
            .env
            .cfg
            .get("bash_timeout_s")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| json!(120)),
    };
    let timeout = match int_float(&raw_timeout) {
        Some(seconds) => seconds,
        None => {
            return Ok(format!(
                "bash: timeout_s must be a number of seconds, got {}; the command was not run",
                truncate_chars(&jsonpy::dumps(&raw_timeout), 200)
            ))
        }
    };
    if !(1..=86_400).contains(&timeout) {
        return Ok(format!(
            "bash: timeout_s must be between 1 and 86400 seconds, got {timeout}; the command was not run"
        ));
    }

    // `agent.Agent.tool_bash`: before the shell is started, a configured `pre_bash` hook may refuse the command.
    // Its reason is the source's text (`bash: blocked by hook: …`) and is answered as tool output, not a failed turn.
    // `agent.Agent.tool_bash`: before the shell is started, a configured `pre_bash` hook may refuse the command.
    // Hooks spawn a child and wait on it (up to their timeout); run them on the blocking pool so they do not
    // stall the async runtime thread (F84).
    if let Some(hooks) = ctx.io.hooks.as_ref() {
        let hooks = Arc::clone(hooks);
        let hook_command = command.clone();
        let reason = tokio::task::spawn_blocking(move || hooks.pre_bash(&hook_command))
            .await
            .ok()
            .flatten();
        if let Some(reason) = reason {
            return Ok(format!("bash: blocked by hook: {reason}"));
        }
    }

    let cwd = workdir(ctx);
    let outfile = out_path(ctx, k);
    if let Some(parent) = outfile.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            bash::BashFailure::Tool(format!(
                "bash: the tool call failed (cannot create {}: {error})",
                parent.display()
            ))
        })?;
    }
    let token = ctx.io.cancel.clone().unwrap_or_default();
    let options = bash::BashOptions {
        env_policy: ctx
            .env
            .cfg
            .get("shell_environment_policy")
            .filter(|value| !value.is_null()),
        session: ctx.env.dir,
        // `int(self.cfg.get("tool_output_max_chars") or 40000)` (`agent.Agent.tool_bash`): a zero or missing budget means
        // the default, and the signature carries no negative length.
        max_chars: ctx
            .env
            .cfg
            .get("tool_output_max_chars")
            .and_then(int_float)
            .filter(|value| *value > 0)
            .map(|value| value as usize)
            .unwrap_or(bash::DEFAULT_OUTPUT_MAX_CHARS),
    };
    let mut keepalive_events: Vec<KeepaliveEvent> = Vec::new();
    let outcome = {
        let client = ctx.env.client;
        let cfg_ka = ctx.env.cfg.clone();
        let model_ka = freehand_core::py::py_str(cfg_ka.get("model").unwrap_or(&Value::Null));
        let interval = keepalive_interval(&cfg_ka);
        let last_tokens = ctx.state.keepalive_tokens;
        let rates = interval
            .and_then(|_| keepalive_rates(&cfg_ka, &model_ka, meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS)));
        let max_refreshes = match cfg_ka.get("cache_keepalive_max") {
            Some(Value::Number(number)) => number.as_i64().unwrap_or(200).max(0) as usize,
            _ => 200usize,
        };
        let mut wire = ctx.state.keepalive_wire.clone();
        let mut start = ctx.state.keepalive_t0;
        let mut cost_now = meta_f64(ctx.state.meta, meta::COST_USD);
        let stop_at = cost_now + last_tokens as f64 * rates.map(|(read, write)| write - read).unwrap_or(0.0);
        let budget = cfg_ka.get("max_cost_usd").and_then(Value::as_f64);
        let mut refreshes = 0usize;
        let run = bash::run(
            &command,
            &cwd,
            &outfile,
            Duration::from_secs(timeout as u64),
            token.clone(),
            &options,
        );
        tokio::pin!(run);
        let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout as f64);
        'keep: loop {
            let can_refresh =
                interval.is_some() && rates.is_some() && wire.is_some() && start.is_some() && refreshes < max_refreshes;
            if !can_refresh {
                break 'keep run.await;
            }
            let interval_s = interval.unwrap();
            let (read, _) = rates.unwrap();
            let due = start.unwrap() + interval_s - now(ctx);
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if Duration::from_secs_f64(due.max(0.0)) >= remaining {
                break 'keep run.await;
            }
            if due > 0.0 {
                tokio::select! {
                    result = &mut run => break 'keep result,
                    _ = tokio::time::sleep(Duration::from_secs_f64(due)) => {}
                }
            }
            let now_s = now(ctx);
            let after = cost_now + last_tokens as f64 * read;
            if after >= stop_at || budget.is_some_and(|limit| after > limit) {
                break 'keep run.await;
            }
            if now_s - start.unwrap() >= 300.0 || token.is_cancelled() {
                break 'keep run.await;
            }
            let request_wire = wire.clone().unwrap();
            let mut refresh = Box::pin(client.cache_keepalive(&request_wire));
            let result = tokio::select! {
                result = &mut run => break 'keep result,
                result = &mut refresh => result,
            };
            refreshes += 1;
            match result {
                Ok(usage) => {
                    let reported = ReportedUsage::from_wire(usage.as_object());
                    let (cost, known) = usage_cost(&cfg_ka, &model_ka, &reported, usage.get("cost_usd"));
                    if known {
                        cost_now += cost;
                    }
                    let hit =
                        reported.cached.max(0) as u64 >= last_tokens && reported.written == 0 && reported.output == 0;
                    keepalive_events.push(KeepaliveEvent::Ok {
                        usage,
                        hit,
                        cost,
                        known,
                    });
                    if !hit {
                        wire = None;
                    }
                    start = Some(now(ctx));
                }
                Err(failure) => {
                    let status = if failure.status == 0 {
                        None
                    } else {
                        Some(failure.status)
                    };
                    keepalive_events.push(KeepaliveEvent::Failed { status });
                    wire = None;
                }
            }
        }
    };
    for event in keepalive_events {
        apply_keepalive(ctx, event);
    }
    ctx.state.keepalive_wire = None;
    ctx.state.keepalive_t0 = None;
    let outcome = outcome?;

    // `agent.Agent.tool_bash`: observational, after the command has finished; a hook failure never fails the turn.
    if let Some(hooks) = ctx.io.hooks.as_ref() {
        let hooks = Arc::clone(hooks);
        let hook_command = command.clone();
        let (rc, duration_s) = (outcome.rc, outcome.duration_s);
        let _ = tokio::task::spawn_blocking(move || hooks.post_bash(&hook_command, rc, duration_s)).await;
    }

    // `agent.Agent.tool_bash`: the counter and the journal line live inside `tool_bash`.
    bump(ctx.state.meta, meta::BASH_CALLS, 1);
    journal_event(
        ctx,
        "tool_result",
        json!({
            "tool": "bash",
            "exit_code": outcome.rc,
            "killed": outcome.killed,
            // `round(dur, 1)`: ties to even on the exact decimal expansion, like Python's `round(x, 1)`.
            "duration_s": round1(outcome.duration_s),
            "chars": outcome.chars,
            "output": outfile.display().to_string(),
        }),
    );
    Ok(outcome.text)
}

/// One reply's usage counters, read out of the service's `usage` object once (`agent.Agent.call_model`).
///
/// [`ModelReply::usage`] stays the wire [`Value`]: the journal, the status line and the provider layer all carry it
/// unmodified. The parsing happens here and nowhere else — a missing field is `0` (`usage.get(k, 0)`), and the
/// `as_f64` step keeps Python's `int()`-of-a-float conversion (`123.0` -> `123`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ReportedUsage {
    /// `usage.input_tokens`.
    input: i64,
    /// `usage.input_tokens_details.cached_tokens`.
    cached: i64,
    /// `usage.input_tokens_details.cache_write_tokens`.
    written: i64,
    /// `usage.output_tokens`.
    output: i64,
    /// `usage.output_tokens_details.reasoning_tokens`.
    reasoning: i64,
}

impl ReportedUsage {
    /// The counters of a reply's `usage` object, with a missing object or field reading as `0`.
    fn from_wire(usage: Option<&Map<String, Value>>) -> Self {
        let number = |key: &str| {
            usage
                .and_then(|map| map.get(key))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as i64
        };
        let nested = |outer: &str, inner: &str| {
            usage
                .and_then(|map| map.get(outer))
                .and_then(Value::as_object)
                .and_then(|map| map.get(inner))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as i64
        };
        Self {
            input: number("input_tokens"),
            cached: nested("input_tokens_details", "cached_tokens"),
            written: nested("input_tokens_details", "cache_write_tokens"),
            output: number("output_tokens"),
            reasoning: nested("output_tokens_details", "reasoning_tokens"),
        }
    }
}

/// `account()` (`agent.Agent.journal`): usage counters, the cost, and the `model_call` journal line.
fn account(ctx: &mut TurnCtx<'_>, reply: &ModelReply) {
    let reported = ReportedUsage::from_wire(reply.usage.as_object());

    let priced = crate::agent::py_str(ctx.env.cfg.get("model"));
    let (cost, known) = usage_cost(
        ctx.env.cfg,
        &priced,
        &reported,
        reply.usage.as_object().and_then(|map| map.get("cost_usd")),
    );

    bump(ctx.state.meta, meta::MODEL_CALLS, 1);
    bump(ctx.state.meta, meta::INPUT_TOKENS, reported.input);
    bump(ctx.state.meta, meta::CACHED_TOKENS, reported.cached);
    bump(ctx.state.meta, meta::CACHE_WRITE_TOKENS, reported.written);
    bump(ctx.state.meta, meta::OUTPUT_TOKENS, reported.output);
    bump(ctx.state.meta, meta::REASONING_TOKENS, reported.reasoning);
    let total = round6(meta_f64(ctx.state.meta, meta::COST_USD) + cost);
    set_f64(ctx.state.meta, meta::COST_USD, total);
    if !known {
        set(ctx.state.meta, meta::COST_KNOWN, Value::Bool(false));
    }
    // `agent.Agent.account` (0.1.6): Copilot reports its active prompt window and the imported context size.
    if compaction::provider_name(ctx.env.cfg) == "copilot" {
        if let Some(limit) = reply.provider_context_window.filter(|limit| *limit > 0) {
            if let Some(model) = ctx.env.cfg.get("model").cloned() {
                set(
                    ctx.state.meta,
                    "copilot_window",
                    json!({"model": model, "limit": limit}),
                );
            }
        }
    }
    ctx.state.cache_tokens = (reported.cached.max(0) + reported.written.max(0)) as u64;
    let context = if compaction::provider_name(ctx.env.cfg) == "copilot" {
        let reported = reply
            .provider_context_tokens
            .filter(|tokens| *tokens > 0)
            .map(|tokens| tokens as f64);
        reported.unwrap_or(reported_input(reply))
    } else {
        reported_input(reply)
    };
    set(ctx.state.meta, meta::LAST_CONTEXT_TOKENS, json!(context as u64));
    // `agent.Agent.account`: real usage replaces the post-edit estimate.
    ctx.state.context_est = None;
    // `agent.Agent.account`: the session accumulator is rounded to one decimal after every call, like `latency_s`.
    let latency = round1(ctx.state.last_latency_s);
    set_f64(
        ctx.state.meta,
        meta::MODEL_LATENCY_S,
        round1(meta_f64(ctx.state.meta, meta::MODEL_LATENCY_S) + latency),
    );

    let answered = reply.model.clone().map(Value::String).unwrap_or(Value::Null);
    let mut fields = Map::new();
    fields.insert("request".to_string(), json!(ctx.state.last_request.unwrap_or(0)));
    fields.insert("model".to_string(), answered);
    fields.insert("request_model".to_string(), Value::String(priced.clone()));
    if ctx.state.compacting {
        fields.insert("purpose".to_string(), json!("compaction"));
    }
    fields.insert("status".to_string(), Value::String(reply.status.clone()));
    fields.insert("input_tokens".to_string(), json!(reported.input));
    fields.insert("cached_tokens".to_string(), json!(reported.cached));
    fields.insert("cache_write_tokens".to_string(), json!(reported.written));
    fields.insert("output_tokens".to_string(), json!(reported.output));
    fields.insert("reasoning_tokens".to_string(), json!(reported.reasoning));
    fields.insert(
        "cost_usd".to_string(),
        if known { json!(round6(cost)) } else { Value::Null },
    );
    fields.insert("latency_s".to_string(), json!(latency));
    fields.insert(
        "incomplete".to_string(),
        reply.incomplete_details.clone().unwrap_or(Value::Null),
    );
    journal_event(ctx, "model_call", Value::Object(fields));
}

/// The input size the service reported for this call (`usage.input_tokens`), as the Python float `int(...)`.
fn reported_input(reply: &ModelReply) -> f64 {
    reply
        .usage
        .get("input_tokens")
        .and_then(freehand_core::jsonnum::to_u64)
        .unwrap_or(0) as f64
}

/// `cfg["cache_keepalive_s"]` when it is a usable interval (`0 < value < 300`, not a bool).
fn keepalive_interval(cfg: &Value) -> Option<f64> {
    match cfg.get("cache_keepalive_s") {
        Some(Value::Number(number)) => number.as_f64().filter(|seconds| *seconds > 0.0 && *seconds < 300.0),
        _ => None,
    }
}

/// The read/write cache rates for a model at this input size, from the same tables `usage_cost` uses.
fn keepalive_rates(cfg: &Value, model: &str, input: u64) -> Option<(f64, f64)> {
    let (rates, _) = rates_for(cfg, model, input as i64)?;
    (rates.cached_input > 0.0 && rates.cached_input < rates.cache_write)
        .then_some((rates.cached_input, rates.cache_write))
}

fn rates_for(cfg: &Value, model: &str, input: i64) -> Option<(freehand_core::pricing::Rates, bool)> {
    if let Some(pricing) = cfg.get("pricing_per_token").and_then(Value::as_object) {
        let mut rates = rates_from(pricing);
        if let Some(long) = pricing.get("long").and_then(Value::as_object) {
            let above = pricing
                .get("long_above")
                .and_then(Value::as_f64)
                .map(|v| v as i64)
                .unwrap_or(LONG_CONTEXT_ABOVE as i64);
            if input > above {
                rates = rates_from(long);
            }
        }
        return Some((rates, true));
    }
    if let Some(pricing) = lookup_pricing(&base_model(model)) {
        let rates = match pricing.long {
            Some(long) if input > pricing.long_above as i64 => long,
            _ => pricing.base,
        };
        return Some((rates, true));
    }
    if let Some(pricing) = cached_pricing(model) {
        let mut rates = rates_from(&pricing);
        if let Some(long) = pricing.get("long").and_then(Value::as_object) {
            let above = pricing
                .get("long_above")
                .and_then(Value::as_f64)
                .map(|v| v as i64)
                .unwrap_or(LONG_CONTEXT_ABOVE as i64);
            if input > above {
                rates = rates_from(long);
            }
        }
        return Some((rates, true));
    }
    None
}

/// After a call: remember the exact Anthropic prefix for cache keep-alive while tools run (0.1.6).
fn prepare_keepalive(ctx: &mut TurnCtx<'_>, reply: &ModelReply) {
    ctx.state.keepalive_wire = None;
    ctx.state.keepalive_t0 = None;
    if compaction::provider_name(ctx.env.cfg) != "anthropic" {
        return;
    }
    if keepalive_interval(ctx.env.cfg).is_none() || reply.stop_reason.as_deref() != Some("tool_use") {
        return;
    }
    let usage = ReportedUsage::from_wire(reply.usage.as_object());
    let tokens = (usage.cached.max(0) + usage.written.max(0)) as u64;
    ctx.state.cache_tokens = tokens;
    if tokens == 0 {
        return;
    }
    if let Some(wire) = ctx.env.client.anthropic_wire() {
        ctx.state.keepalive_wire = Some(wire);
        ctx.state.keepalive_t0 = ctx.state.request_started.or_else(|| Some(now(ctx)));
        ctx.state.keepalive_tokens = tokens;
    }
}

/// One keep-alive outcome collected while a command ran; applied to the session counters after it finishes.
enum KeepaliveEvent {
    Ok {
        usage: Value,
        hit: bool,
        cost: f64,
        known: bool,
    },
    Failed {
        status: Option<u16>,
    },
}

fn apply_keepalive(ctx: &mut TurnCtx<'_>, event: KeepaliveEvent) {
    match event {
        KeepaliveEvent::Ok {
            usage,
            hit,
            cost,
            known,
        } => {
            let reported = ReportedUsage::from_wire(usage.as_object());
            bump(ctx.state.meta, meta::INPUT_TOKENS, reported.input);
            bump(ctx.state.meta, meta::CACHED_TOKENS, reported.cached);
            bump(ctx.state.meta, meta::CACHE_WRITE_TOKENS, reported.written);
            bump(ctx.state.meta, meta::OUTPUT_TOKENS, reported.output);
            bump(ctx.state.meta, meta::REASONING_TOKENS, reported.reasoning);
            let total = round6(meta_f64(ctx.state.meta, meta::COST_USD) + if known { cost } else { 0.0 });
            set_f64(ctx.state.meta, meta::COST_USD, total);
            if !known {
                set(ctx.state.meta, meta::COST_KNOWN, Value::Bool(false));
            }
            bump(ctx.state.meta, "cache_keepalives", 1);
            let cp = round6(meta_f64(ctx.state.meta, "cache_keepalive_cost_usd") + if known { cost } else { 0.0 });
            set_f64(ctx.state.meta, "cache_keepalive_cost_usd", cp);
            if !hit {
                ctx.state.keepalive_wire = None;
            }
            journal_event(
                ctx,
                "cache_keepalive",
                json!({
                    "ok": true, "hit": hit, "input_tokens": reported.input, "cached_tokens": reported.cached,
                    "cache_write_tokens": reported.written, "output_tokens": reported.output,
                    "cost_usd": if known { json!(round6(cost)) } else { Value::Null },
                }),
            );
        }
        KeepaliveEvent::Failed { status } => {
            ctx.state.keepalive_wire = None;
            journal_event(ctx, "cache_keepalive", json!({"ok": false, "status": status}));
        }
    }
}

/// The cost of one call: `pricing_per_token` if configured, else the built-in table, else the price the service
/// reported. `None` cost with `known = false` drops the cost segment from the status line (`agent.Agent.account`).
fn usage_cost(cfg: &Value, model: &str, usage: &ReportedUsage, reported_cost: Option<&Value>) -> (f64, bool) {
    // `agent.Agent.account` computes `max(input - cached - written, 0)` in integers; negative wire values (which no
    // service sends) clamp to zero before the `u64` conversion, so `Usage::plain`'s `saturating_sub` sees the same
    // buckets the Python subtraction did. The long-tier thresholds below still compare the *unclamped* `i64`
    // counts, which is the comparison `agent.Agent.account` makes.
    let tokens = Usage {
        input: usage.input.max(0) as u64,
        cached: usage.cached.max(0) as u64,
        written: usage.written.max(0) as u64,
        output: usage.output.max(0) as u64,
    };

    if let Some(pricing) = cfg.get("pricing_per_token").and_then(Value::as_object) {
        let rates = rates_from(pricing);
        let rates = match pricing.get("long").and_then(Value::as_object) {
            Some(long) => {
                let above = pricing
                    .get("long_above")
                    .and_then(Value::as_f64)
                    .map(|value| value as i64)
                    .unwrap_or(LONG_CONTEXT_ABOVE as i64);
                if usage.input > above {
                    rates_from(long)
                } else {
                    rates
                }
            }
            None => rates,
        };
        return (cost_at(&rates, &tokens), true);
    }
    if let Some(pricing) = lookup_pricing(&base_model(model)) {
        let rates = match pricing.long {
            Some(long) if usage.input > pricing.long_above as i64 => long,
            _ => pricing.base,
        };
        return (cost_at(&rates, &tokens), true);
    }
    // `agent.cached_pricing`: the price the catalogue cache (models.json, filled by `freehand models --sync`)
    // carries for a model that is not in the built-in table (F21). Without it such a model has no cost and
    // max_cost_usd never fires.
    if let Some(pricing) = cached_pricing(model) {
        let rates = rates_from(&pricing);
        let rates = match pricing.get("long").and_then(Value::as_object) {
            Some(long) => {
                let above = pricing
                    .get("long_above")
                    .and_then(Value::as_f64)
                    .map(|value| value as i64)
                    .unwrap_or(LONG_CONTEXT_ABOVE as i64);
                if usage.input > above {
                    rates_from(long)
                } else {
                    rates
                }
            }
            None => rates,
        };
        return (cost_at(&rates, &tokens), true);
    }
    if let Some(cost) = reported_cost.and_then(Value::as_f64) {
        return (cost, true);
    }
    (0.0, false)
}

/// `agent.cached_pricing`: per-token pricing from `$FREEHAND_HOME/models.json`, looked up by the exact model, its
/// base name, then the lower-cased base name.
fn cached_pricing(model: &str) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(freehand_session::paths::models_json()).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let models = data.get("models")?.as_object()?;
    let base = base_model(model);
    for key in [model.to_string(), base.clone(), base.to_lowercase()] {
        if let Some(pricing) = models
            .get(&key)
            .and_then(|entry| entry.get("pricing"))
            .and_then(Value::as_object)
        {
            return Some(pricing.clone());
        }
    }
    None
}

fn rates_from(map: &Map<String, Value>) -> Rates {
    let number = |key: &str| map.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let input = number("input");
    Rates {
        input,
        cached_input: if map.contains_key("cached_input") {
            number("cached_input")
        } else {
            input
        },
        cache_write: if map.contains_key("cache_write") {
            number("cache_write")
        } else {
            input
        },
        output: number("output"),
    }
}

/// `_image_message(item)` (`agent._image_message`, 0.2.0): a user message holding images and nothing but images and
/// text — the shape the prompt tells the model to use when it views a file, and the only shape an append-only edit
/// may add (`agent.Agent.load_transcript_if_edited`).
///
/// The walk is upstream's `_edit_tokens` narrowed to the two token kinds that matter: an image part, a text part, or
/// anything else (which disqualifies the message). `freehand_core::tokens`' own walk is private, and the predicate is
/// about the *kinds* only, not about image data.
fn image_message(item: &Value) -> bool {
    if item.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    // `item.get("type") not in (None, "message")`: a non-string type is neither.
    let kind = item.get("type");
    if !matches!(kind, None | Some(Value::Null) | Some(Value::String(_)))
        || matches!(kind.and_then(Value::as_str), Some(kind) if kind != "message")
    {
        return false;
    }
    let mut images = false;
    fn walk(value: &Value, images: &mut bool) -> bool {
        match value {
            Value::String(_) | Value::Null => true,
            // A bare number or boolean in a message's content is not a text part and not an image part.
            Value::Bool(_) | Value::Number(_) => false,
            Value::Array(items) => items.iter().all(|item| walk(item, images)),
            Value::Object(map) => {
                let kind = map.get("type").and_then(Value::as_str);
                if kind.is_some_and(|kind| freehand_core::tokens::IMAGE_TYPES.contains(&kind)) {
                    *images = true;
                    return true;
                }
                // A text part: `value.get("type") in TEXT_TYPES and isinstance(value.get("text"), str)`. A part
                // with no `type` is text only when it carries no `content` of its own (it would be a message).
                let is_text = match kind {
                    None => true,
                    Some(kind) => matches!(kind, "text" | "input_text" | "output_text"),
                };
                is_text && map.get("text").is_some_and(Value::is_string) && !map.contains_key("content")
            }
        }
    }
    let content = item.get("content").unwrap_or(&Value::Null);
    walk(content, &mut images) && images
}

/// `data["items"] if isinstance(data, dict) else data`, plus the "list of dicts" check of
/// `agent.Agent._transcript_items`.
fn transcript_items_from(raw: &[u8]) -> Result<Vec<Value>, String> {
    let data: Value = serde_json::from_slice(raw).map_err(|error| error.to_string())?;
    let candidate = match data {
        Value::Object(mut map) => map
            .remove("items")
            .ok_or_else(|| "expected {\"items\": [ {...}, ... ]}".to_string())?,
        other => other,
    };
    let Value::Array(items) = candidate else {
        return Err("expected {\"items\": [ {...}, ... ]}".to_string());
    };
    if !items.iter().all(Value::is_object) {
        return Err("expected {\"items\": [ {...}, ... ]}".to_string());
    }
    Ok(items)
}

/// `self._edit_tail` (0.2.0): the current turn's items that are not part of the provisional (edited) transcript.
///
/// Upstream keeps this in memory and mirrors it into `meta["transcript_edit_tail"]` on every `save_transcript`, so a
/// crash between the edit and the next save can still put those items back. This port keeps one copy — in `meta`,
/// which is saved the same way and read back by `load_state` — so the two can never disagree.
pub(crate) fn edit_tail(meta: &Value) -> Vec<Value> {
    meta.get("transcript_edit_tail")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// [`edit_tail`]'s writer. `None` removes the key, which is what upstream does when the edit is no longer pending or
/// the tail is empty.
pub(crate) fn set_edit_tail(meta: &mut Value, tail: Option<&[Value]>) {
    let Some(map) = meta.as_object_mut() else { return };
    match tail {
        Some(tail) if !tail.is_empty() => {
            map.insert("transcript_edit_tail".to_string(), Value::Array(tail.to_vec()));
        }
        _ => {
            map.remove("transcript_edit_tail");
        }
    }
}

/// `Agent.save_transcript`'s `transcript_edit_tail` half (0.2.0): kept while an edit is pending and there is a tail,
/// dropped otherwise. Called right after the store's own save, which knows nothing about the tail.
pub(crate) fn sync_edit_tail(meta: &mut Value, edited_pending: bool) {
    let tail = edit_tail(meta);
    set_edit_tail(meta, (edited_pending && !tail.is_empty()).then_some(tail.as_slice()));
}

/// An adopted edit, as `agent.Agent.load_transcript_if_edited` reports it to the journal and the observer.
struct Adopted {
    when: String,
    old: Vec<Value>,
    edited: Vec<Value>,
    items_before: usize,
    items_after: usize,
    tail: usize,
    bytes_before: usize,
    bytes_after: usize,
}

/// `load_transcript_if_edited(when)` (`agent.Agent.load_transcript_if_edited`, 0.2.0): adopt an edited
/// `transcript.json` and keep the current turn's unsaved output.
///
/// 0.2.0 changed two things here, and both are about not losing work:
///
/// * an **append-only image edit** (`append_view`) follows the current turn's output instead of preceding it, so the
///   prefix reasoning was already generated for stays intact (`#470`/`#966`…);
/// * the tail is remembered in `meta["transcript_edit_tail"]` while `edited_pending`, so a rejected edit still has
///   what the turn produced.
///
/// Unlike 0.1.6 this *does* move `saved_len`/`saved_bytes` — to what the file now holds — so a second edit before the
/// next save takes only the items added after it. `save_transcript` is still the only other writer of those fields.
fn load_transcript_if_edited(ctx: &mut TurnCtx<'_>, when: &str) -> Result<Option<Adopted>, ModelFailure> {
    let path = ctx.env.dir.join(crate::TRANSCRIPT);
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_failure("read transcript.json", error)),
    };
    let disk_sha = freehand_core::hash::sha256_hex(&raw);
    if disk_sha == ctx.state.store.transcript_sha {
        return Ok(None);
    }
    let tail_start = ctx.state.store.saved_len.min(ctx.state.store.items.len());
    let tail: Vec<Value> = ctx.state.store.items[tail_start..].to_vec();
    let items = match transcript_items_from(&raw) {
        Ok(items) => items,
        Err(error) => {
            ctx.state.notes.push(format!(
                "[harness] transcript.json was edited but could not be loaded ({error}); the previous transcript is used."
            ));
            // Adopt the hash anyway: the same broken file must not warn on every turn.
            ctx.state.store.transcript_sha = disk_sha;
            return Ok(None);
        }
    };

    let before = ctx.state.store.saved_len;
    let bytes_before = ctx.state.store.saved_bytes;
    let old: Vec<Value> = ctx.state.store.items[..tail_start].to_vec();
    let head = &items[..before.min(items.len())];
    let extra: Vec<Value> = items[before.min(items.len())..].to_vec();
    // `self.items = self.items + extra if append_view else items + tail`
    let append_view =
        when == "mid-turn" && !extra.is_empty() && head == old.as_slice() && extra.iter().all(image_message);
    if !ctx.state.store.edited_pending {
        set_edit_tail(ctx.state.meta, Some(&tail));
    }
    ctx.state.store.items = if append_view {
        let mut merged = ctx.state.store.items.clone();
        merged.extend(extra);
        merged
    } else {
        let mut merged = items.clone();
        merged.extend(tail.clone());
        merged
    };
    ctx.state.store.transcript_sha = disk_sha;
    if !append_view {
        // What the file now holds, so that a second edit before the next save takes only the items added after it.
        ctx.state.store.saved_len = items.len();
        ctx.state.store.saved_bytes = raw.len();
    }
    ctx.state.store.edited_pending = true;
    if let Some(map) = ctx.state.meta.as_object_mut() {
        let next = map.get("transcript_edits").and_then(Value::as_i64).unwrap_or(0) + 1;
        map.insert("transcript_edits".to_string(), Value::from(next));
    }
    let kept = if !tail.is_empty() && !append_view {
        format!(
            "; the {} items of the current turn were appended after them",
            tail.len()
        )
    } else {
        String::new()
    };
    ctx.state.notes.push(format!(
        "[harness] loaded your edited transcript.json ({before} -> {} items{kept}).",
        items.len()
    ));
    Ok(Some(Adopted {
        when: when.to_string(),
        old,
        edited: items.clone(),
        items_before: before,
        items_after: items.len(),
        tail: tail.len(),
        bytes_before,
        bytes_after: raw.len(),
    }))
}

/// `load_transcript_if_edited(when)` plus the journal/observe around it (`agent.Agent.load_transcript_if_edited`).
///
/// The crucial part is what this function does *not* do: it never touches `saved_len`. Only `save_transcript` may
/// move it (`docs/06-impl-agentloop.md` §5.2, A-M3-07). (0.2.0: an adopted *edit* does move it, because the file
/// itself moved — see [`load_transcript_if_edited`].)
pub(crate) fn adopt_edits(ctx: &mut TurnCtx<'_>, when: &str) -> Result<(), ModelFailure> {
    let Some(edit) = load_transcript_if_edited(ctx, when)? else {
        return Ok(());
    };

    // `agent.Agent.load_transcript_if_edited`: `t0 = self.context_est or int(self.meta.get("last_context_tokens") or 0)`
    // and the edit's estimate becomes `self.context_est` until the next request reports usage (F93).
    let t0 = ctx
        .state
        .context_est
        .unwrap_or_else(|| meta_f64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS).max(0.0) as u64) as i64;
    let (estimate, images_before, images_after) =
        tokens::estimate_tokens(t0, &Value::Array(edit.old.clone()), &Value::Array(edit.edited.clone()));
    ctx.state.context_est = estimate.map(|value| value.max(0) as u64).or(Some(t0.max(0) as u64));
    // `agent.Agent.sync`: "the model viewing images (adding them, as the prompt says to) rather than editing what it has
    // seen". `between turns` is a sync, never a view, so it stays null.
    let viewed = if when == "between turns" {
        Value::Null
    } else {
        tokens::viewed_images(&Value::Array(edit.old.clone()), &Value::Array(edit.edited.clone()))
            .map_or(Value::Null, Value::Array)
    };
    let fields = json!({
        "when": edit.when,
        "items_before": edit.items_before,
        "items_after": edit.items_after,
        "tail": edit.tail,
        "bytes_before": edit.bytes_before,
        "bytes_after": edit.bytes_after,
        "tokens_before": if t0 > 0 { json!(t0) } else { Value::Null },
        "tokens_after_est": estimate.map_or(Value::Null, |value| json!(value)),
        "images_before": images_before,
        "images_after": images_after,
        "viewed": viewed.clone(),
    });
    journal_event(ctx, "transcript_edit", fields.clone());
    // `agent.Agent.load_transcript_if_edited`: the trace keeps the before/after lists so a repaired transcript can be audited.
    ctx.env.client.trace_edit(
        meta_u64(ctx.state.meta, meta::TURN),
        &edit.when,
        &edit.old,
        &edit.edited,
    );
    observe(
        ctx,
        "transcript_edit",
        json!({
            "when": edit.when,
            "before": edit.items_before,
            "after": edit.items_after,
            "bytes_before": edit.bytes_before,
            "bytes_after": edit.bytes_after,
            "tail": edit.tail,
            "tokens_before": fields.get("tokens_before").cloned().unwrap_or(Value::Null),
            "tokens_after_est": fields.get("tokens_after_est").cloned().unwrap_or(Value::Null),
            "images_before": images_before,
            "images_after": images_after,
            "viewed": viewed,
        }),
    );
    publish_live(ctx);
    Ok(())
}

/// `agent.Agent.save_transcript` — A-M3-08. Upstream restores the last accepted items and calls the *default*
/// `save_transcript()`, i.e. `good=True` (`agent.Agent.save_transcript`, `990`): `edited_pending` was just cleared, so the copy
/// step runs and re-writes `transcript.last_good.json` from what was restored — the same bytes it already held.
/// Keeping `good=false` here (as this port did) was a deviation, not a safety net: with the source and destination
/// identical the only observable difference is a stale `last_good` file that was not re-serialised.
fn roll_back_to_last_good(ctx: &mut TurnCtx<'_>, failure: &ModelFailure) -> Result<(), ModelFailure> {
    let path = TranscriptStore::last_good_path(ctx.env.dir);
    let raw = std::fs::read(&path).map_err(|error| io_failure("read transcript.last_good.json", error))?;
    let data: Value = serde_json::from_slice(&raw)
        .map_err(|error| ModelFailure::new(format!("transcript.last_good.json: {error}")))?;
    let mut items = data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| ModelFailure::new("transcript.last_good.json has no items list"))?;
    // `self.items = json.loads(last_good)["items"] + self._edit_tail; self._edit_tail = []` (0.2.0): the items the
    // turn produced after the rejected edit are kept — the message the person just sent, its attachments and any
    // tool results are not what the service rejected.
    items.extend(edit_tail(ctx.state.meta));
    set_edit_tail(ctx.state.meta, None);

    let body = truncate_chars(&failure.body, 1500);
    ctx.state.store.items = items;
    // `agent.Agent.run_turn`: a status-bearing rejection names its status; a 200 stream validation has no status to name.
    let reason = if matches!(failure.status, 400 | 422) {
        format!("HTTP {}", failure.status)
    } else {
        "stream validation".to_string()
    };
    let note = format!(
        "[harness] the API rejected your edited transcript ({reason}); the last accepted transcript was \
         restored. Error: {body}"
    );
    let message = ctx.env.client.note(&note);
    ctx.state.store.items.push(message);
    journal_event(ctx, "transcript_revert", json!({"error": body}));
    ctx.state.store.edited_pending = false;
    save_transcript_now(ctx, true)?;
    save_meta_now(ctx)?;
    Ok(())
}

/// `flush_notes()` (`agent.Agent.flush_notes`): every queued note becomes one provider message, and the queue empties.
pub(crate) fn flush_notes(ctx: &mut TurnCtx<'_>) {
    if ctx.state.notes.is_empty() {
        return;
    }
    let text = std::mem::take(&mut *ctx.state.notes).join("\n");
    let note = ctx.env.client.note(&text);
    ctx.state.store.items.push(note);
}

/// `status_line()` (`agent.Agent.status_line`).
fn status_line(ctx: &TurnCtx<'_>) -> String {
    // One typed read of the nine `meta` fields the line shows, in place of nine separate lookups: the defaults
    // (`0`, `0.0`, `cost_known = true`) are the ones the free accessors used, so the rendered line cannot move.
    let counters = meta::snapshot(ctx.state.meta);
    let meter = statusline::Meter {
        turns: counters.turn,
        bash_calls: counters.bash_calls,
        input_tokens: counters.input_tokens,
        cached_tokens: counters.cached_tokens,
        output_tokens: counters.output_tokens,
        context_tokens: counters.last_context_tokens,
        context_window: ctx
            .env
            .cfg
            .get("context_window")
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0)
            .map(|value| value as u64)
            .unwrap_or(0),
        cost: counters.cost_known.then_some(counters.cost_usd),
        elapsed_s: now(ctx) - counters.t0,
    };
    let model = ctx.env.cfg.get("model").and_then(Value::as_str).unwrap_or("");
    let provider = ctx.env.cfg.get("provider").and_then(Value::as_str).unwrap_or("");
    let mut meter = meter;
    // 0.1.6: Copilot shows its tool-loop estimate until the next call reports usage.
    if provider == freehand_providers::COPILOT {
        if let Some(estimate) = ctx.state.context_est {
            meter.context_tokens = estimate;
        }
    }
    statusline::status_line(&meter, model, provider)
}

/// The `status_line` config: `cfg.get("status_line", True)`, i.e. missing means on and `null` means off.
fn status_line_enabled(cfg: &Value) -> bool {
    match cfg.get("status_line") {
        None => true,
        Some(value) => py_truthy(value),
    }
}

/// `int(self.cfg.get("max_turns") or 10**9)` (`agent.Agent.run_turn`): the loop budget of **one run**, not of the session.
/// The comparison that uses it subtracts the turn the run started on (`run_turn`), so `meta["turn"]` may keep
/// accumulating while every `-c/--resume` gets the full budget again.
fn max_turns(cfg: &Value) -> u64 {
    match cfg.get("max_turns").and_then(int_float) {
        Some(value) if value > 0 => value as u64,
        _ => 1_000_000_000,
    }
}

/// `if self.cfg.get("max_cost_usd") and m["cost_usd"] >= float(...)` (`agent.Agent.submit`).
/// `agent.Agent._budget_stop` (0.1.6): the person-facing reason to stop for `max_cost_usd`, if any.
fn budget_stop(meta: &Value, cfg: &Value) -> Option<String> {
    let limit = cfg.get("max_cost_usd").filter(|value| !value.is_null())?;
    let limit_text = freehand_core::py::py_str(limit);
    if !meta.get("cost_known").map(py_truthy).unwrap_or(true) {
        return Some(format!(
            "Cannot enforce max_cost_usd={limit_text}: past spending is unknown. Start a new session with known pricing (pricing_per_token) and a remaining budget. Setting prices now cannot recover past costs."
        ));
    }
    let limit_value = limit.as_f64().unwrap_or(0.0);
    let cost = meta.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
    if cost >= limit_value {
        return Some(format!("max_cost_usd={limit_text} reached"));
    }
    None
}

fn out_path(ctx: &TurnCtx<'_>, k: usize) -> PathBuf {
    let turn = meta_u64(ctx.state.meta, meta::TURN);
    ctx.env
        .dir
        .join("log")
        .join("outputs")
        .join(format!("t{turn:03}_c{k}.txt"))
}

/// `_wincompat.default_workdir`: the configured workdir, or `dir/work` when the config has none (the Python
/// default `/app` is container-only).
fn workdir(ctx: &TurnCtx<'_>) -> PathBuf {
    match ctx.env.cfg.get("workdir").and_then(Value::as_str) {
        Some(text) if !text.is_empty() && text != "/app" => PathBuf::from(text),
        _ => ctx.env.dir.join("work"),
    }
}

fn save_transcript_now(ctx: &mut TurnCtx<'_>, good: bool) -> Result<(), ModelFailure> {
    // `Agent.save_transcript` (0.1.6): freeze local image references before writing the transcript.
    let captured = crate::agent::capture_transcript_images(ctx.env.cfg, ctx.env.dir, &ctx.state.store.items);
    if captured != ctx.state.store.items {
        ctx.state.store.items = captured;
    }
    let edited_pending = ctx.state.store.edited_pending;
    transcript::save_transcript(ctx.state.store, ctx.env.dir, ctx.state.meta, good)
        .map_err(|error| io_failure("save transcript", error))?;
    // `Agent.save_transcript` (0.2.0): the provisional edit's tail rides in `meta` beside `transcript_edit_pending`.
    sync_edit_tail(ctx.state.meta, edited_pending);
    Ok(())
}

fn save_meta_now(ctx: &mut TurnCtx<'_>) -> Result<(), ModelFailure> {
    let t0 = meta_f64(ctx.state.meta, meta::T0);
    transcript::save_meta_at(ctx.env.dir, ctx.state.meta, now(ctx), t0)
        .map(|_| ())
        .map_err(|error| io_failure("save meta", error))
}

/// The counters `agent.Agent.__init__` starts from, so a caller that passes only a partial `meta` still gets the same
/// numbers and a full `meta.json`.
fn ensure_meta(ctx: &mut TurnCtx<'_>) {
    // The set and its order live in [`meta::backfill`], where a unit test pins them against the loop this replaced.
    // The clock is read only when `t0` is actually about to be written: tests inject a clock and count its calls.
    let t0 = if ctx.state.meta.get(meta::T0).is_none() {
        now(ctx)
    } else {
        0.0
    };
    meta::backfill(ctx.state.meta, t0);
}

fn journal_event(ctx: &TurnCtx<'_>, kind: &str, fields: Value) {
    // `journal(kind, **fields)` always writes `meta["turn"]` (`agent.now`), so every call site carries the turn
    // the loop is on now — the loop owns `meta`, and the journal signature only accepts plain fields.
    let fields = match fields {
        Value::Object(mut fields) => {
            if !fields.contains_key("turn") {
                fields.insert("turn".to_string(), json!(meta_u64(ctx.state.meta, meta::TURN)));
            }
            Value::Object(fields)
        }
        other => other,
    };
    // The journal is an audit log: a full disk must not change what the model sees, and upstream's main() would
    // turn an OSError here into a crash report. The bytes on stdout/stderr are not part of this port's contract.
    let _ = journal::journal_event(ctx.env.dir, kind, fields);
}

fn observe(ctx: &TurnCtx<'_>, kind: &str, data: Value) {
    if let Some(observer) = &ctx.io.observer {
        // `agent.Agent.observe`: a display problem must never stop the agent.
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| observer(kind, data)));
    }
}

/// `log()` (`agent.Agent.observe`): append one stamped line to `log/harness.log` and tell the observer.
fn log(ctx: &TurnCtx<'_>, message: &str) {
    use std::io::Write;
    let log_dir = ctx.env.dir.join("log");
    let _ = std::fs::create_dir_all(&log_dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("harness.log"))
    {
        let _ = writeln!(file, "{} {message}", clock_hms());
    }
    observe(ctx, "log", json!({"message": message}));
}

fn is_cancelled(ctx: &TurnCtx<'_>) -> bool {
    ctx.io.cancel.as_ref().is_some_and(|token| token.is_cancelled())
}

/// The gate wait `tool_bash` does before it reads the command (`agent.Agent.tool_bash`): `true` when the snapshot is
/// done, `false` when the person cancelled while waiting.
///
/// Upstream polls with `Event.wait(0.2)` and calls `_check_cancel()` between polls, i.e. a cancel is noticed at the
/// end of the current 200 ms slice. The loop here is async, so the same 200 ms granularity is a `sleep` that
/// `Cancelled` can interrupt: a stop takes effect immediately instead of up to 200 ms later. Nothing spins — every
/// iteration either returns or sleeps — and the gate's own blocking [`crate::agent::ToolsGate::wait`] (which callers
/// outside the runtime use) still reports `false` exactly when its timeout expires.
///
/// The already-open case returns before the first sleep, so the second and later commands of a turn wait zero
/// (`docs/04-modules-extras.md` §4.7: the gate is per turn, not per command).
async fn wait_for_tools_gate(ctx: &TurnCtx<'_>, gate: &crate::agent::ToolsGate) -> bool {
    loop {
        if gate.is_open() {
            return true;
        }
        if is_cancelled(ctx) {
            return false;
        }
        match &ctx.io.cancel {
            Some(token) => tokio::select! {
                _ = token.cancelled() => return false,
                _ = tokio::time::sleep(TOOLS_GATE_POLL) => {}
            },
            None => tokio::time::sleep(TOOLS_GATE_POLL).await,
        }
    }
}

/// `_sleep` (`agent.Agent._sleep`): a cancelled sleep returns immediately and ends the turn.
async fn sleep_cancellable(ctx: &TurnCtx<'_>, seconds: f64) -> bool {
    let duration = Duration::from_secs_f64(seconds.max(0.0));
    match &ctx.io.cancel {
        Some(token) => tokio::select! {
            _ = token.cancelled() => true,
            _ = tokio::time::sleep(duration) => false,
        },
        None => {
            tokio::time::sleep(duration).await;
            false
        }
    }
}

fn now(ctx: &TurnCtx<'_>) -> f64 {
    if let Some(clock) = ctx.io.clock {
        clock()
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs_f64())
            .unwrap_or(0.0)
    }
}

fn io_failure(context: &str, error: std::io::Error) -> ModelFailure {
    ModelFailure::new(format!("{context}: {error}"))
}

/// `json.loads(call["arguments"])`, defaulting to `{}` for the empty string (`agent.Agent.run_turn`).
fn parse_arguments(value: Option<&Value>) -> Result<Value, String> {
    match value {
        None => Ok(json!({})),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(json!({})),
        Some(Value::String(text)) => serde_json::from_str(text).map_err(|error| error.to_string()),
        Some(other) => Ok(other.clone()),
    }
}

/// `int(float(value))`, as `tool_bash` parses `timeout_s` (`agent.Agent.tool_bash`).
fn int_float(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_f64().map(|float| float as i64),
        Value::String(text) => text.trim().parse::<f64>().ok().map(|float| float as i64),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

fn meta_u64(meta: &Value, key: &str) -> u64 {
    meta.get(key)
        .and_then(Value::as_u64)
        .or_else(|| meta.get(key).and_then(Value::as_f64).map(|value| value.max(0.0) as u64))
        .unwrap_or(0)
}

fn meta_f64(meta: &Value, key: &str) -> f64 {
    meta.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn bump(meta: &mut Value, key: &str, delta: i64) {
    // Same rule as `agent::bump` (X C9): integral floats count and overflow saturates instead of panicking.
    let current = match meta.get(key) {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .map(|value| value as i64)
            })
            .unwrap_or(0),
        _ => 0,
    };
    set(meta, key, json!(current.saturating_add(delta)));
}

fn bump_f64(meta: &mut Value, key: &str, delta: f64) {
    let next = meta_f64(meta, key) + delta;
    set_f64(meta, key, next);
}

fn set(meta: &mut Value, key: &str, value: Value) {
    if let Some(map) = meta.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

fn set_f64(meta: &mut Value, key: &str, value: f64) {
    set(meta, key, Value::from(value));
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// Python's `round(x, 1)`, which is ties-to-even on the value's *exact* decimal expansion.
///
/// `(x * 10.0).round_ties_even() / 10.0` looks equivalent but is not: multiplying by ten introduces its own
/// rounding error before the tie is resolved, so `0.15` (stored just below 0.15) came out `0.2` where Python says
/// `0.1`. The fixed-precision formatter rounds the exact binary value with ties to even, which is the same rule
/// `freehand_core::pricing::round6` uses for the cost counter, and reproduces `2.25 -> 2.2`.
fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

fn py_bool(value: Option<&Value>, default: bool) -> bool {
    value.map(py_truthy).unwrap_or(default)
}

/// The recovery regexes of `agent.Agent.interrupted` as plain case-insensitive word checks; the branch only needs "does the
/// body mention effort", not the exact group boundaries.
fn body_matches(body: &str, words: &[&str]) -> bool {
    let lower = body.to_lowercase();
    words.iter().any(|word| {
        let mut start = 0;
        while let Some(index) = lower[start..].find(word) {
            let at = start + index;
            let before_ok = at == 0
                || !lower[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
            let after = at + word.len();
            let after_ok = after >= lower.len()
                || !lower[after..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
            if before_ok && after_ok {
                return true;
            }
            start = at + word.len();
        }
        false
    })
}

/// Python's `f"{value:g}"` for the retry log lines (`agent.Agent.credentials`, `1779`).
fn fmt_g(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        let mut text = format!("{value}");
        if text.contains('.') {
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        text
    }
}

/// Python slicing by characters, not bytes (`shown[:1500]` in the revert note).
fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    text.chars().take(limit).collect()
}

/// `time.strftime("%H:%M:%S")` for the log line. UTC is deliberate: this is a diagnostic aid, and a local-time
/// calculation would need a timezone database this crate does not carry.
fn clock_hms() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
        % 86_400;
    format!("{:02}:{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `HTTPStatusError.retry_after` (`providers.HTTPStatusError`) has to survive the provider boundary: the retry
    /// skeleton asks the client for it (`turn.rs` `call_model_with`), so a failure that dropped it made the
    /// "the service said when to come back" branches unreachable.
    #[test]
    fn a_retry_after_survives_the_provider_boundary() {
        let error = freehand_providers::error::ModelError::new(429, "slow down").with_retry_after(Some(7.0));
        let failure = ModelFailure::from_model_error(error);
        assert_eq!(failure.status, 429);
        assert_eq!(failure.retry_after, Some(7.0));
        // No advice stays no advice, so the layer's own exponential delay is used.
        let failure = ModelFailure::from_model_error(freehand_providers::error::ModelError::new(500, "boom"));
        assert_eq!(failure.retry_after, None);
    }

    /// A reply in the Anthropic transcript shape: one text block and one `tool_use` block.
    fn anthropic_reply(stop_reason: Option<&str>) -> ModelReply {
        ModelReply {
            items: vec![json!({
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "working"},
                    {"type": "tool_use", "id": "tu_1", "name": "bash", "input": {"command": "ls"}},
                ],
            })],
            status: "incomplete".to_string(),
            stop_reason: stop_reason.map(str::to_string),
            ..ModelReply::default()
        }
    }

    // 1. The four fields that used to be dropped are on the wire object the cleanup layer reads.
    #[test]
    fn response_carries_the_normalised_fields() {
        let reply = ModelReply {
            items: vec![json!({"type": "message", "role": "assistant", "content": []})],
            status: "incomplete".to_string(),
            incomplete_details: Some(json!({"reason": "length"})),
            refusal: Some(json!({"type": "refusal"})),
            stop_reason: Some("max_tokens".to_string()),
            model: Some("served-model".to_string()),
            ..ModelReply::default()
        };

        let wire = reply.response(Api::Responses);
        assert_eq!(wire["status"], "incomplete");
        assert_eq!(wire["incomplete_details"], json!({"reason": "length"}));
        assert_eq!(wire["refusal"], json!({"type": "refusal"}));
        assert_eq!(wire["stop_reason"], "max_tokens");
        assert_eq!(wire["model"], "served-model");
        assert_eq!(wire["output"].as_array().unwrap().len(), 1);

        // Anthropic keeps content blocks, not the wrapper message; Chat keeps the single message object.
        assert!(reply.response(Api::Anthropic)["output"].is_array());
        assert!(reply.response(Api::Chat)["output"].is_object());
    }

    // 2. `digest` is the provider crate's implementation, not a second copy: the results are identical and the
    //    edge cases that used to live on both sides now have one answer.
    #[test]
    fn digest_is_delegated_to_cleanup() {
        let reply = ModelReply {
            items: vec![
                json!({"type": "reasoning", "id": "r1", "summary": [], "encrypted_content": "enc", "content": []}),
                json!({"type": "message", "role": "assistant", "id": "m1",
                       "content": [{"type": "output_text", "text": "hi"}]}),
                json!({"type": "function_call", "id": "fc1", "call_id": "c1", "name": "bash",
                       "arguments": ""}),
            ],
            ..ModelReply::default()
        };

        let ours = digest_with(Api::Responses, &reply, false);
        let theirs = Cleanup::new(Api::Responses).digest(&reply.response(Api::Responses), false);
        assert_eq!(ours.items, theirs.items);
        assert_eq!(ours.calls, theirs.calls);
        assert_eq!(ours.reply, theirs.text);

        // `keep_reasoning = false` drops the reasoning item; an empty `arguments` becomes `"{}"`.
        assert!(ours.items.iter().all(|item| item["type"] != "reasoning"));
        assert_eq!(ours.calls[0]["arguments"], "{}");
        assert_eq!(ours.reply, "hi");
    }

    // 3. A truncated Anthropic `tool_use` carries `invalid`, which is what stops `run_one_call` from running it.
    //    Before `stop_reason` travelled with the reply this was always `null` (`cleanup.rs`'s CUT_OFF_CALL was
    //    dead code).
    #[test]
    fn anthropic_cut_off_call_is_marked_invalid() {
        let cut = digest_with(Api::Anthropic, &anthropic_reply(Some("max_tokens")), true);
        let invalid = &cut.calls[0]["invalid"];
        assert!(
            invalid.as_str().is_some_and(|text| text.contains("cut off")),
            "a truncated tool_use must be invalid, got {invalid}"
        );

        let complete = digest_with(Api::Anthropic, &anthropic_reply(None), true);
        assert!(complete.calls[0].get("invalid").is_some());
        assert!(complete.calls[0]["invalid"].is_null());
    }

    // 4. The provider layer's reply converts without losing a field: this is the link that was missing, and a
    //    `From` impl makes the compiler enforce it.
    #[test]
    fn send_reply_converts_with_every_field() {
        let sent = SendReply {
            items: vec![json!({"type": "message", "role": "assistant", "content": []})],
            usage: json!({"input_tokens": 3}),
            status: "incomplete".to_string(),
            model: Some(json!("served-model")),
            stop_reason: Some("max_tokens".to_string()),
            incomplete_details: Some(json!({"reason": "max_tokens"})),
            refusal: Some(json!({"type": "refusal"})),
            steered: Vec::new(),
            provider_context_window: Some(200000),
            provider_context_tokens: Some(1234),
        };
        let reply: ModelReply = sent.into();
        assert_eq!(reply.provider_context_window, Some(200000));
        assert_eq!(reply.provider_context_tokens, Some(1234));
        assert_eq!(reply.model.as_deref(), Some("served-model"));
        assert_eq!(reply.stop_reason.as_deref(), Some("max_tokens"));
        assert_eq!(reply.incomplete_details, Some(json!({"reason": "max_tokens"})));
        assert_eq!(reply.refusal, Some(json!({"type": "refusal"})));
        assert_eq!(reply.status, "incomplete");
        assert_eq!(reply.usage["input_tokens"], 3);
        // The conversion feeds the same wire object the digest reads, so `stop_reason` reaches `cleanup`.
        assert_eq!(reply.response(Api::Responses)["stop_reason"], "max_tokens");
    }

    // 5. `duration_s` rounds like Python's `round(x, 1)`: ties to even, and no error introduced by `x * 10`.
    #[test]
    fn round1_matches_python_bankers_rounding() {
        for (input, expected) in [
            (2.25, 2.2),
            (2.35, 2.4),
            (0.15, 0.1),
            (2.55, 2.5),
            (2.45, 2.5),
            (1.0, 1.0),
            (1.26, 1.3),
        ] {
            assert_eq!(round1(input), expected, "round1({input})");
        }
    }

    /// A failure in the shape `ModelClient` reports it, for the recovery-predicate tests below.
    fn failure(status: u16, body: &str, code: Option<&str>) -> ModelFailure {
        ModelFailure {
            message: format!("HTTP {status}: {body}"),
            status,
            body: body.to_string(),
            code: code.map(str::to_string),
            layer: if status == 200 { "stream" } else { "request" }.to_string(),
            retry_after: None,
            retried_s: 0.0,
        }
    }

    // 6. R-10: `rejects_transcript_edit()` (`agent.ModelError.rejects_transcript_edit`), one assertion per tier.
    #[test]
    fn a_400_always_rejects_the_edit_whatever_it_says() {
        for body in [
            "{\"error\":{\"message\":\"No matching tool call\"}}",
            "not json at all",
            "",
        ] {
            assert!(failure(400, body, None).rejects_transcript_edit(), "{body}");
        }
    }

    #[test]
    fn a_422_rejects_only_with_both_a_content_path_and_a_schema_error() {
        let both = r#"{"error":{"message":"Invalid body for input[0].content: invalid type: string, expected array"}}"#;
        assert!(failure(422, both, Some("invalid_request_error")).rejects_transcript_edit());

        // The dotted form, the message path without `.content`, and every schema wording count.
        for (body, wording) in [
            (
                r#"{"error":{"message":"messages[2].content: missing field `text`"}}"#,
                "missing field",
            ),
            (
                r#"{"error":{"message":"input.1.content: unknown variant `image`"}}"#,
                "unknown variant",
            ),
            (
                r#"{"error":{"message":"messages[0].content: unknown field `foo`"}}"#,
                "unknown field",
            ),
            (
                r#"{"error":{"message":"input.3.content: invalid type"}}"#,
                "invalid type",
            ),
            (
                r#"{"error":{"message":"input[0]: invalid type: string, expected array"}}"#,
                "input[0]",
            ),
        ] {
            assert!(failure(422, body, None).rejects_transcript_edit(), "{wording}");
        }

        // A path without a schema error names no fault this transcript edit could have caused.
        assert!(!failure(
            422,
            r#"{"error":{"message":"input[0].content is not accepted by this model"}}"#,
            None
        )
        .rejects_transcript_edit());
        // A schema error without a content path can be a tool definition or a model setting.
        assert!(
            !failure(422, r#"{"error":{"message":"tools[0]: missing field `name`"}}"#, None).rejects_transcript_edit()
        );
        // The regexes read the unwrapped message, but a body that names neither is still a no.
        assert!(!failure(422, r#"{"error":{"message":"invalid model"}}"#, None).rejects_transcript_edit());
    }

    #[test]
    fn a_200_stream_rejection_needs_the_validation_code_and_the_unpaired_wording() {
        let unpaired = r#"{"error":{"message":"No tool call found for function call output with call_id call_1"}}"#;
        assert!(failure(200, unpaired, Some("validation_error")).rejects_transcript_edit());
        assert!(failure(200, unpaired, Some("invalid_request_error")).rejects_transcript_edit());

        // The four upstream `UNPAIRED` sentences count too, in any case.
        let regex_wording =
            r#"{"error":{"message":"messages: `tool_use` ids were found without `tool_result` blocks"}}"#;
        assert!(failure(200, regex_wording, Some("validation_error")).rejects_transcript_edit());
        let upper = r#"{"error":{"message":"NO TOOL CALL FOUND FOR FUNCTION CALL OUTPUT"}}"#;
        assert!(failure(200, upper, Some("validation_error")).rejects_transcript_edit());

        // The code is a gate: a gateway's capacity error that happens to quote the wording is still not an edit.
        assert!(!failure(200, unpaired, Some("server_error")).rejects_transcript_edit());
        assert!(!failure(200, unpaired, None).rejects_transcript_edit());
        // …and the wording is a gate too.
        assert!(!failure(
            200,
            r#"{"error":{"message":"the stream was closed early"}}"#,
            Some("validation_error")
        )
        .rejects_transcript_edit());
        // A non-200 status never takes the stream branch.
        assert!(!failure(429, unpaired, Some("validation_error")).rejects_transcript_edit());
        assert!(!failure(500, unpaired, Some("validation_error")).rejects_transcript_edit());
    }

    // 7. R-11: `image_input_error()` (`agent.image_input_error`) is verbatim, and only a 200 takes that branch.
    #[test]
    fn image_validation_text_is_recognised_inside_a_200_stream() {
        for body in [
            "input_image image_url normalization error",
            "invalid_image",
            "invalid_image_data",
            "the image is an invalid image",
            "image data failed to decode",
            "image data is invalid",
            "IMAGE DATA IS INVALID",
        ] {
            assert!(image_input_error(body), "{body}");
        }
        for body in [
            "rate limit exceeded",
            "invalid request",
            "image attached",
            "no tool output",
        ] {
            assert!(!image_input_error(body), "{body}");
        }

        // The status decides which rule applies: the 200 rule is the regex, the 400/422 rule is "says image".
        assert!(image_rejected(&failure(400, "the image is too large", None)));
        assert!(image_rejected(&failure(422, "vision is not supported", None)));
        assert!(image_rejected(&failure(422, "multimodal input rejected", None)));
        assert!(image_rejected(&failure(
            200,
            "invalid_image_data",
            Some("server_error")
        )));
        assert!(!image_rejected(&failure(400, "bad tool arguments", None)));
        assert!(!image_rejected(&failure(200, "rate limit", None)));
        // `\b` in the source: a longer word that merely contains "image" is not an image complaint.
        assert!(!image_rejected(&failure(
            400,
            "the file was reimaged by the tool",
            None
        )));
        assert!(!image_rejected(&failure(
            422,
            "multimodality is a research topic",
            None
        )));
        assert!(!image_rejected(&failure(400, "a visionary plan", None)));
    }

    // 7b. A local refusal is already final after the transport's three attempts.
    #[test]
    fn a_local_refusal_is_not_retried_at_the_call_layer() {
        let body = "nothing is listening at 127.0.0.1:4000 (the connection was refused). That address is on this machine: start the server there.";
        let marked = failure(0, body, Some(freehand_providers::transport::LOCAL_REFUSED_CODE));
        assert!(!retryable(&marked, Layer::Connection, None));
        // The marker decides, not the wording: the same sentence without it still follows the connection budget.
        let unmarked = failure(0, body, None);
        assert!(retryable(&unmarked, Layer::Connection, None));
    }

    // 8. R-10: the provider's `ModelError` keeps its code and is classified into the right retry layer.
    #[test]
    fn a_provider_failure_keeps_its_code_and_layer() {
        let error = freehand_providers::error::ModelError::new(
            422,
            r#"{"error":{"message":"input[0].content: invalid type"}}"#,
        );
        let failure = ModelFailure::from_model_error(error);
        assert_eq!(failure.status, 422);
        assert_eq!(failure.code, None, "this body names no code");
        assert_eq!(failure.layer, "request");
        assert_eq!(
            failure.message,
            r#"HTTP 422: {"error":{"message":"input[0].content: invalid type"}}"#
        );

        let with_code = freehand_providers::error::ModelError::new(
            400,
            r#"{"error":{"code":"invalid_request_error","message":"bad"}}"#,
        );
        assert_eq!(
            ModelFailure::from_model_error(with_code).code.as_deref(),
            Some("invalid_request_error")
        );

        // A transport failure is the connection layer and has no status prefix.
        let transport = ModelFailure::from_model_error(freehand_providers::error::ModelError::new(0, "refused"));
        assert_eq!(transport.layer, "connection");
        assert_eq!(transport.message, "refused");
    }

    #[test]
    fn a_stream_failure_carries_its_code_instead_of_having_it_recovered_from_the_rendering() {
        // `freehand_providers` renders `StreamFailure` as `"{code}: {body}"` (`providers.StreamFailure`), so the JSON
        // `ModelError.code` cannot be read from the message. The stream variant carries the code itself; the legacy
        // `new(200, …)` constructor does not guess it out of the message any more.
        let rendered = r#"validation_error: {"error":{"message":"No tool call found for function call output"}}"#;
        let error = freehand_providers::error::ModelError::stream(
            Some("validation_error".to_string()),
            rendered,
            r#"{"error":{"message":"No tool call found for function call output"}}"#,
        );
        let failure = ModelFailure::from_model_error(error);
        assert_eq!(failure.status, 200);
        assert_eq!(failure.code.as_deref(), Some("validation_error"));
        assert_eq!(failure.layer, "stream");
        assert!(
            failure.rejects_transcript_edit(),
            "the code must reach the 200 branch: {failure:?}"
        );

        // The legacy constructor keeps the classifier but never invents a code from prose.
        let guessed = ModelFailure::from_model_error(freehand_providers::error::ModelError::new(200, rendered));
        assert_eq!(guessed.code, None);
        assert_eq!(guessed.layer, "stream");
    }

    /// The recovery table is data: this is the L3 contract for `agent.Agent.interrupted`. The order is the policy, so
    /// each case asserts the whole candidate list, not just its first element.
    #[test]
    fn the_recovery_table_keeps_upstream_s_branch_order() {
        let none = RecoveryInputs {
            edited_pending: false,
            last_good_exists: false,
            overflow_compacted: false,
            rollback: false,
        };

        // `agent.Agent.interrupted`: an effort validation error is final, before anything may rewrite the transcript.
        let effort = failure(400, r#"{"error":{"message":"reasoning_effort: invalid value"}}"#, None);
        assert_eq!(
            classify_recovery(&effort, none),
            vec![Recovery::EffortInvalid, Recovery::Report]
        );

        // `agent.Agent.interrupted`: one forced compaction, then `context_full` once it already ran.
        let overflow = failure(400, "the context length has been exceeded", None);
        assert_eq!(
            classify_recovery(&overflow, none),
            vec![Recovery::OverflowCompaction, Recovery::ContextLength, Recovery::Report]
        );
        let again = RecoveryInputs {
            overflow_compacted: true,
            ..none
        };
        assert_eq!(
            classify_recovery(&overflow, again),
            vec![Recovery::OverflowExhausted, Recovery::ContextLength, Recovery::Report]
        );

        // `agent.Agent.run_turn`: a roll back needs an edited transcript, a rejection of it, and a last good copy.
        let edited = failure(400, r#"{"error":{"message":"bad"}}"#, None);
        assert_eq!(
            classify_recovery(
                &edited,
                RecoveryInputs {
                    edited_pending: true,
                    last_good_exists: true,
                    overflow_compacted: false,
                    rollback: false,
                }
            ),
            vec![Recovery::RollBack, Recovery::Report]
        );
        // …and without the last good copy it is a plain failure.
        assert_eq!(
            classify_recovery(
                &edited,
                RecoveryInputs {
                    edited_pending: true,
                    last_good_exists: false,
                    overflow_compacted: false,
                    rollback: false,
                }
            ),
            vec![Recovery::Report]
        );

        // `agent.Agent.run_turn`: calls without results, *before* the image branch.
        let unpaired = failure(
            400,
            r#"{"error":{"message":"No tool output found for function call with call_id x"}}"#,
            None,
        );
        assert_eq!(
            classify_recovery(&unpaired, none),
            vec![Recovery::PairMissingCalls, Recovery::Report]
        );

        // `agent.Agent.run_turn`: a rejected image, only when the body says so; a 200 stream failure counts too.
        let image = failure(400, r#"{"error":{"message":"Could not process image"}}"#, None);
        assert_eq!(
            classify_recovery(&image, none),
            vec![Recovery::StripImages, Recovery::Report]
        );
        assert_eq!(
            classify_recovery(&image, RecoveryInputs { ..none }),
            vec![Recovery::StripImages, Recovery::Report]
        );

        // `agent.Agent.run_turn`: reasoning items, after images.
        let reasoning = failure(
            400,
            r#"{"error":{"message":"thinking block signature is invalid"}}"#,
            None,
        );
        assert_eq!(
            classify_recovery(&reasoning, none),
            vec![Recovery::StripReasoning, Recovery::Report]
        );

        // `agent.Agent.run_turn`: the usage limit is terminal and comes before the context-length branch.
        let usage = failure(
            429,
            r#"{"error":{"code":"usage_limit_reached"}}"#,
            Some(freehand_providers::retry::USAGE_LIMIT_CODE),
        );
        assert_eq!(
            classify_recovery(&usage, none),
            vec![Recovery::UsageLimit, Recovery::Report]
        );

        // `agent.Agent.run_turn`: an explicit context-length code is `context_full` even with no overflow wording.
        let explicit = failure(
            400,
            r#"{"error":{"code":"context_length_exceeded"}}"#,
            Some("context_length_exceeded"),
        );
        assert_eq!(
            classify_recovery(&explicit, none),
            vec![Recovery::OverflowCompaction, Recovery::ContextLength, Recovery::Report]
        );

        // Nothing recognised: report.
        assert_eq!(
            classify_recovery(&failure(500, "boom", None), none),
            vec![Recovery::Report]
        );
    }
}

/// Owns the subtasks of one model reply.
///
/// Earlier this guard called `JoinHandle::abort()` on early return. That dropped `subtask::run` before its
/// `select!` could enter the cancel branch and call `kill_tree`, so only the direct child was killed by
/// `kill_on_drop`; its shell and tool descendants kept running. Now the guard cancels a dedicated child token and
/// the turn **awaits** every task, so each run performs its own process-tree cleanup. `Drop` still cancels the token
/// as a last-resort signal on panic/unwind, but never aborts a task that still has cleanup to do.
struct SubtaskGuard {
    handles: HashMap<usize, tokio::task::JoinHandle<Result<String, String>>>,
    cancel: CancellationToken,
}

impl Default for SubtaskGuard {
    fn default() -> Self {
        Self {
            handles: HashMap::new(),
            cancel: CancellationToken::new(),
        }
    }
}

impl SubtaskGuard {
    async fn cancel_and_wait(&mut self) {
        self.cancel.cancel();
        let handles: Vec<_> = self.handles.drain().map(|(_, handle)| handle).collect();
        for handle in handles {
            // A task that panicked still cannot be left behind; awaiting every handle is what gives its `run`
            // future time to finish `kill_tree` and close its pipes.
            let _ = handle.await;
        }
    }
}

impl Drop for SubtaskGuard {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod subtask_guard_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn early_return_cancels_and_waits_for_every_subtask_to_clean_up() {
        let mut guard = SubtaskGuard::default();
        let cleaned = Arc::new(AtomicUsize::new(0));
        for index in 0..3 {
            let token = guard.cancel.clone();
            let cleaned = Arc::clone(&cleaned);
            guard.handles.insert(
                index,
                tokio::spawn(async move {
                    token.cancelled().await;
                    // The work after the token fires stands for `kill_tree` and waiting for the process.
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    cleaned.fetch_add(1, Ordering::SeqCst);
                    Ok(String::new())
                }),
            );
        }
        guard.cancel_and_wait().await;
        assert!(
            guard.handles.is_empty(),
            "every handle is joined, not detached or aborted"
        );
        assert_eq!(
            cleaned.load(Ordering::SeqCst),
            3,
            "the early return happened after all cleanups finished"
        );
    }

    #[tokio::test]
    async fn dropping_the_guard_signals_cancel_without_aborting_cleanup() {
        let mut guard = SubtaskGuard::default();
        let token = guard.cancel.clone();
        let cleaned = Arc::new(AtomicUsize::new(0));
        let task_cleaned = Arc::clone(&cleaned);
        guard.handles.insert(
            0,
            tokio::spawn(async move {
                token.cancelled().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
                task_cleaned.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            }),
        );
        drop(guard);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            cleaned.load(Ordering::SeqCst),
            1,
            "Drop only signals cancellation; the task still reaches cleanup"
        );
    }
}
