//! Public turn types and the model-client seam.
//!
//! Moved out of `turn.rs` unchanged; re-exported from `turn` so the public paths are identical.

use super::*;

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
    /// `resp["input_transformations"]` (0.2.1): reasoning/thinking blocks the service says it dropped from the request.
    pub input_transformations: Option<Value>,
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
            input_transformations: None,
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
            input_transformations: reply.input_transformations,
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
                .and_then(|item| item.get(ik::CONTENT))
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

    /// `ModelError::is_context_overflow()` (0.2.2): whether the service said the input no longer fits its context
    /// window — the dedicated code, or the same phrases `_compaction.overflow` reads (with rate-limit wording
    /// taking precedence). Used before any retry decision, including a 5xx with `Retry-After`.
    pub fn is_context_overflow(&self) -> bool {
        let error = freehand_providers::error::ModelError::new(self.status, self.body.clone());
        let error = match &self.code {
            Some(_) => error.with_code(self.code.clone()),
            None => error,
        };
        error.is_context_overflow()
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

    /// Like [`Self::call_streaming_cancellable`], with an optional trailing note that must be visible to the model
    /// without being persisted into the transcript (the live context prompt). The default materialises the note
    /// on a borrowed copy; clients that own the request buffer override this to avoid the extra transcript clone.
    fn call_streaming_cancellable_with_note<'a>(
        &'a self,
        items: &'a [Value],
        note: Option<Value>,
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        Box::pin(async move {
            match note {
                None => self.call_streaming_cancellable(items, cfg, observer, cancel).await,
                Some(note) => {
                    let mut list = Vec::with_capacity(items.len() + 1);
                    list.extend_from_slice(items);
                    list.push(note);
                    self.call_streaming_cancellable(&list, cfg, observer, cancel).await
                }
            }
        })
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

    /// `provider.prune_transformations(items, entries, keep_ids)` (0.2.1): drop the reasoning items the
    /// service reports it already removed (`input_transformations`). The default is a no-op: only the
    /// Responses API reports the field.
    fn prune_transformations(&self, _items: &mut Vec<Value>, _entries: &[Value], _keep_ids: &[String]) -> usize {
        0
    }
}
