//! `Provider.send()`: turn the transcript into a request, send it, and assemble the reply.
//!
//! This is the layer the audit found missing. Everything below it exists (request bodies, SSE parsing, stream
//! assembly, transport, retries); what was absent is the dispatcher that ties them together, resolves the API key,
//! and decides between a streamed and a buffered call.
//!
//! The order of work is upstream's:
//!
//! 1. `Chat.send` checks `api_base` before anything else and raises the `400` at `providers.Chat.send`;
//! 2. the credential is resolved — the explicit one, else `api_key_env` from the environment, else the one saved by
//!    `freehand login` (`providers.api_key`, `providers.Anthropic.send`, reached through `Agent.credentials`,
//!    `agent.Agent.credentials`); `Anthropic.send` is the only provider that refuses to go on without it
//!    (`providers.Anthropic.send`);
//! 3. headers are built from the host and the session (`providers.Anthropic.send`, providers.Chat.strip_reasoning, and the SDK's
//!    `x-api-key` + `anthropic-version` for Messages);
//! 4. the body is built by the provider's own builder (`Responses.body`, `Chat.body`, `Anthropic.params`);
//! 5. the reply is read according to `_post`'s `Content-Type` split (`providers.Chat.strip_reasoning`): an `event-stream`
//!    (or a `stream` body whose reply is not JSON) goes through the provider's SSE aggregator, anything else is one
//!    JSON object that `check_json_reply` validates before it may become items.
//!
//! The retry policy is not here: [`HttpOnce`] is a single POST, so the caller can decide whether a failure is worth
//! another attempt with [`crate::retry`] and [`crate::transport::RetryPolicy`].

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::anthropic::{self, AnthropicStreamError};
use crate::chat::{self, py_truthy};
use crate::copilot;
use crate::error::{ModelError, StreamFailure};
use crate::google;
use crate::jsonpy;
use crate::provider::Provider;
use crate::responses;
use crate::responses_stream::{self, ResponsesStreamError};
use crate::sse;
use crate::transport::Response;
use freehand_core::jsonnum;
use freehand_core::py::py_int;
use freehand_core::py::py_str;

/// The SDK's default `anthropic-version` (`anthropic_client`, `providers.anthropic_client`).
///
/// The Messages API rejects a request without it. Upstream never spells it: the SDK adds it on the wire, which is
/// why the value is only visible in a trace.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// `Chat` has no default base (`providers.Chat`), so a missing one is the upstream `400` and not a defaulted URL.
const CHAT_NEEDS_BASE: &str = "openai-chat needs api_base, e.g. https://openrouter.ai/api/v1";

/// `providers._REDIRECT_ERROR` (0.1.6): a 3xx is never followed; the configured endpoint must be the final address.
const REDIRECT_ERROR: &str = "The API returned a redirect. Configure the final API address instead.";

/// `providers.key_env(cfg, provider)` (`providers.key_env`, 0.1.5): the variable that holds a session's key.
///
/// A variable the config names is used as named. The provider's own (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, …)
/// stands in only at the provider's own address: an address set for another service must name the key it is sent.
pub fn key_env(cfg: &Value, provider: Provider) -> Option<String> {
    if let Some(named) = cfg
        .get("api_key_env")
        .filter(|value| !value.is_null())
        .map(|value| {
            if let Value::String(text) = value {
                text.clone()
            } else {
                value.to_string()
            }
        })
        .filter(|name| !name.is_empty())
    {
        return Some(named);
    }
    let own = provider.api_base().trim_end_matches('/');
    if own.is_empty() {
        return None;
    }
    let base = cfg
        .get("api_base")
        .filter(|value| !value.is_null())
        .map(|value| {
            if let Value::String(text) = value {
                text.clone()
            } else {
                value.to_string()
            }
        })
        .filter(|base| !base.is_empty())
        .unwrap_or_else(|| own.to_string());
    (base.trim_end_matches('/') == own).then(|| provider.api_key_env().to_string())
}

/// What one call needs that is not the transcript.
///
/// `config` is `config.json` itself, because every request body reads it (`model`, `api_base`, `prompt`, `tools`,
/// `stream`, `reasoning_effort`, …). The named fields are the few the send layer decides on its own; each one is a
/// fallback for a value `config` may already carry, so a caller that passes the whole document does not have to
/// repeat them.
#[derive(Debug, Clone)]
pub struct SendConfig {
    pub provider: Provider,
    /// `None` or empty = take `api_base` from `config`, then the provider's own default.
    pub api_base: String,
    /// The explicit credential: `Agent.credentials`' `token` (`agent.Agent.credentials`).
    pub api_key: Option<String>,
    /// Which transport the body asks for; used only when `config` has no `stream` of its own.
    pub stream: bool,
    /// `None` = take `model` from `config`.
    pub model: Option<String>,
    /// `config["api_key_env"]`, when the caller did not merge it into `config`.
    pub api_key_env: Option<String>,
    /// The key `auth.json` saved under that name (`auth.Store().api_keys()`, `providers.Responses.api_key_env`).
    pub stored_api_key: Option<String>,
    /// `meta["session_id"]`, the raw string; the header carries [`normalize_uuid`] of it.
    pub session_id: Option<String>,
    /// The session folder holding `image-blobs/` snapshot references (`imagefiles.outgoing`, 0.1.6).
    pub session_dir: Option<PathBuf>,
    /// `$FREEHAND_HOME`, the home whose `copilot-status.json` keys the Copilot adapter's identity. Only Copilot reads
    /// it; a caller that keeps a session-scoped [`crate::copilot::Copilot`] passes it there instead.
    pub copilot_home: Option<PathBuf>,
    /// `config.json` as a JSON object.
    pub config: Value,
    /// `meta["turn"]`, for the call trace's `turn` field (`calltrace.Trace.request`).
    pub turn: i64,
    /// The session's call trace, when the caller keeps one (`agent._trace`). Shared so several calls append to it.
    pub trace: Option<Arc<std::sync::Mutex<Option<crate::calltrace::Trace>>>>,
    /// `agent.request_ends` (`agent.Agent`): the message counts of the last Anthropic requests, where the explicit
    /// prompt-cache breakpoints go (`providers.Anthropic.send`; [`crate::anthropic_cache::REQUEST_ENDS`] kept).
    /// Shared, because the send layer both reads it before building the body and advances it after a reply that
    /// carried a stop reason. A fresh `Arc` (the default) is a caller with no cache history: no breakpoints.
    pub request_ends: Arc<std::sync::Mutex<Vec<usize>>>,
}

impl Default for SendConfig {
    fn default() -> Self {
        Self {
            provider: Provider::default(),
            api_base: String::new(),
            api_key: None,
            stream: true,
            model: None,
            api_key_env: None,
            stored_api_key: None,
            session_id: None,
            session_dir: None,
            copilot_home: None,
            config: json!({}),
            turn: 0,
            trace: None,
            request_ends: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

impl SendConfig {
    /// A config for one provider whose every other setting comes from `config`.
    pub fn new(provider: Provider, config: Value) -> Self {
        Self {
            provider,
            config,
            ..Self::default()
        }
    }

    /// `config.json` as the request builders need it, with this struct's explicit fields filled in where absent.
    ///
    /// `stream` is written only when `config` has no opinion: a caller that changes it must change `config`, which
    /// keeps a stale struct from silently overriding the session's own setting.
    pub fn effective_config(&self) -> Value {
        let mut map = match &self.config {
            Value::Object(map) => map.clone(),
            _ => Map::new(),
        };
        if !self.api_base.is_empty() {
            map.insert("api_base".into(), Value::String(self.api_base.clone()));
        }
        if let Some(model) = &self.model {
            map.insert("model".into(), Value::String(model.clone()));
        }
        if !map.contains_key("stream") {
            map.insert("stream".into(), Value::Bool(self.stream));
        }
        if let Some(env) = self.api_key_env.as_ref().filter(|env| !env.is_empty()) {
            map.entry("api_key_env").or_insert_with(|| Value::String(env.clone()));
        }
        if let Some(session) = &self.session_id {
            map.entry("session_id")
                .or_insert_with(|| Value::String(session.clone()));
        }
        Value::Object(map)
    }

    /// `config["api_base"]`, this struct's field, then the provider's class default (`providers.Anthropic.api_base`, providers._chat_effort,
    /// `:1084`).
    pub fn api_base(&self) -> String {
        if !self.api_base.is_empty() {
            return self.api_base.clone();
        }
        let from_config = self
            .config
            .get("api_base")
            .filter(|value| py_truthy(value))
            .map(py_str)
            .unwrap_or_default();
        if !from_config.is_empty() {
            return from_config;
        }
        self.provider.api_base().to_string()
    }

    /// `meta["session_id"]`, from the field or from `config`.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref().or_else(|| {
            self.config
                .get("session_id")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
    }

    /// `providers.key_env(cfg, provider)` (`providers.key_env`, 0.1.5).
    pub fn api_key_env(&self) -> Option<String> {
        // Build only the two keys `key_env` reads instead of cloning the whole config through `effective_config`
        // on every call (X B17).
        let mut map = Map::new();
        match self.config.get("api_key_env") {
            Some(value) => {
                map.insert("api_key_env".to_string(), value.clone());
            }
            None => {
                if let Some(env) = self.api_key_env.as_ref().filter(|env| !env.is_empty()) {
                    map.insert("api_key_env".to_string(), Value::String(env.clone()));
                }
            }
        }
        if !self.api_base.is_empty() {
            map.insert("api_base".to_string(), Value::String(self.api_base.clone()));
        } else if let Some(base) = self.config.get("api_base") {
            map.insert("api_base".to_string(), base.clone());
        }
        key_env(&Value::Object(map), self.provider)
    }
}

/// The reply, already converted back into the transcript's own format.
///
/// This is upstream's normalised response (`docs/02-runtime-providers.md` §0.2), and every field of it has a caller:
///
/// * `items` — Responses: the `output` item list; Chat: the one assistant message, wrapped as a list so the three
///   formats share a shape; Anthropic: `[{"role": "assistant", "content": [blocks]}]`.
/// * `usage` — Responses: the response object's own `usage`; Chat and Anthropic: the Responses-shaped usage the
///   upstream `Chat.usage` / `Anthropic.send` mapping produces.
/// * `status` — `completed` or `incomplete`, the value upstream's callers test.
/// * `model` — the reply's own model id. The runtime records it in the call trace and, for an account/status line,
///   prefers it over the configured name (`providers.Anthropic.send`).
/// * `stop_reason` — the provider's stop reason (Anthropic always has one, `providers.Anthropic.send`; the OpenAI shapes
///   send it only when the service adds it, so it stays `None` there).
/// * `incomplete_details` — why the reply stopped early: `{"reason": "length"}` for Chat, `{"reason": stop, …}` for
///   Anthropic (`providers.Anthropic.send`). It is what the turn report's "cut off" note reads; dropping it made every
///   truncated turn print `null`.
/// * `refusal` — the safety-classifier refusal, `{"type": "refusal"}` when the service refused
///   (`providers.Anthropic.send`, providers.Anthropic.api_key_env). Kept so `agent.handle_refusal` can see it.
///
/// A field the provider did not send is `None`, never a made-up value: `None` is Python's `None`, and the difference
/// between "the service said nothing" and "the service said `completed`" is one a caller can only preserve here.
#[derive(Debug, Clone, Default)]
pub struct SendReply {
    pub items: Vec<Value>,
    pub usage: Value,
    pub status: String,
    pub model: Option<Value>,
    pub stop_reason: Option<String>,
    pub incomplete_details: Option<Value>,
    pub refusal: Option<Value>,
    /// Text steered into a live WebSocket response and now part of the transcript (`_steered`).
    pub steered: Vec<String>,
    /// `_provider_context_window` / `_provider_context_tokens` (0.1.6 Copilot): the active prompt window and the
    /// imported context size the adapter reported, if any.
    pub provider_context_window: Option<u64>,
    pub provider_context_tokens: Option<u64>,
}

impl SendReply {
    /// The four provider-controlled extras, read out of an upstream-shaped response object.
    ///
    /// Shared by the three reply paths because upstream's contract is shared: `read_stream`, `Chat.from_json`,
    /// `Chat.read_stream` and `Anthropic.send` all build the same normalised object, and a field is present only when
    /// it is truthy (`providers.Chat.read_stream`, providers.Chat.body, providers.Anthropic.clean_block). `stop_reason` is rendered with `str()` because the
    /// protocol treats it as a label, not as JSON.
    fn extras(data: &Value) -> (Option<Value>, Option<String>, Option<Value>, Option<Value>) {
        let truthy = |key: &str| data.get(key).filter(|value| py_truthy(value)).cloned();
        (
            truthy("model"),
            data.get("stop_reason").filter(|value| py_truthy(value)).map(py_str),
            truthy("incomplete_details"),
            truthy("refusal"),
        )
    }

    fn with_extras(mut self, data: &Value) -> Self {
        let (model, stop_reason, incomplete_details, refusal) = Self::extras(data);
        self.model = model;
        self.stop_reason = stop_reason;
        self.incomplete_details = incomplete_details;
        self.refusal = refusal;
        self.provider_context_window = data.get("_provider_context_window").and_then(jsonnum::to_u64);
        self.provider_context_tokens = data.get("_provider_context_tokens").and_then(jsonnum::to_u64);
        self
    }
}

/// `agent._on_stream(kind, data)` (`agent.Agent._on_stream`) as a callback: the runtime hands one in and every streamed
/// increment the provider parses is reported through it.
///
/// `Send`/`Sync` because the call runs on a blocking thread of its own; a panic in the display must never stop the
/// agent (`agent.Agent._on_stream`), so [`emit_stream`] swallows it.
pub type StreamObserver = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// `providers.get(name).send(...)`: the whole call, including the stream and its assembly.
pub async fn send(
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    http: &dyn HttpOnce,
) -> Result<SendReply, ModelError> {
    send_with_observer(items, cfg, tools, http, None).await
}

/// The internal config key that marks a compaction summary request (`compaction.SummaryRequest`): upstream runs
/// those on `compaction.Context`, whose `request_ends` is its own empty list, so they carry no explicit prompt-cache
/// breakpoints and never advance the session's history. Removed from the config before the body is built; it is never
/// sent over the wire.
pub const SUMMARY_REQUEST_KEY: &str = "__freehand_summary_request";

/// The explicit prompt-cache breakpoints for an Anthropic request (`providers.Anthropic.send`):
/// `points = cache_points(agent.request_ends, params["messages"])`. Empty for every other provider.
pub fn anthropic_cache_points(cfg: &SendConfig, body: &Value) -> Vec<usize> {
    if cfg.provider != Provider::Anthropic {
        return Vec::new();
    }
    let ends = cfg.request_ends.lock().map(|ends| ends.clone()).unwrap_or_default();
    let Some(messages) = body.get("messages").and_then(Value::as_array) else {
        return Vec::new();
    };
    crate::anthropic_cache::cache_points(&ends, messages)
}

/// `agent.request_ends = (agent.request_ends + [len(params["messages"])])[-3:]` (`providers.Anthropic.send`),
/// run once a reply reached the service and carried a stop reason.
fn advance_request_ends(cfg: &SendConfig, messages: usize) {
    if cfg.provider != Provider::Anthropic {
        return;
    }
    if let Ok(mut ends) = cfg.request_ends.lock() {
        ends.push(messages);
        let keep = crate::anthropic_cache::REQUEST_ENDS;
        let excess = ends.len().saturating_sub(keep);
        if excess > 0 {
            ends.drain(..excess);
        }
    }
}

/// Record a request in the session's call trace, returning its number (`calltrace.Trace.request`). A trace that cannot be
/// written is a diagnostic, not a failed turn: the call goes on without it.
fn trace_request(cfg: &SendConfig, body: &Value, cache_points: Option<&[usize]>) -> Option<u64> {
    let trace = cfg.trace.as_ref()?;
    let key = match cfg.provider {
        Provider::Responses => "input",
        Provider::Chat | Provider::Anthropic => "messages",
        Provider::Copilot => return None,
    };
    let object = body.as_object()?;
    let mut guard = trace.lock().ok()?;
    let trace = guard.as_mut()?;
    trace.request(object, key, cfg.turn, cache_points).ok()
}

/// Record the outcome of request `n`. `fields` carry the reply's `output`/`usage`/`status` when there is one.
/// Record a failed response row so `requests.jsonl` pairs every request with its outcome (F14).
fn trace_failure(cfg: &SendConfig, number: Option<u64>, error: &ModelError) {
    let mut fields = Map::new();
    fields.insert("status".to_string(), json!(error.status()));
    fields.insert("error".to_string(), Value::String(error.body().to_string()));
    trace_response(cfg, number, false, fields);
}

fn trace_response(cfg: &SendConfig, number: Option<u64>, ok: bool, fields: Map<String, Value>) {
    let (Some(shared), Some(number)) = (cfg.trace.as_ref(), number) else {
        return;
    };
    if let Ok(mut guard) = shared.lock() {
        if let Some(trace) = guard.as_mut() {
            let _ = trace.response(number, ok, fields);
        }
    }
}

/// [`send`] with an observer for the reply's streamed increments.
///
/// The event names are the provider's own normalised ones (`response.output_text.delta`, …), exactly what upstream's
/// three stream readers pass to `_on_stream` before the display maps them. A buffered (non-SSE) reply has no
/// increments and therefore emits nothing.
///
/// Copilot takes the transport branch: it has no URL and no HTTP body, so the whole call goes to
/// [`copilot::send_once`] (the adapter transport, relayed events and the result mapping). This entry point gives up
/// the adapter reuse, because there is no long-lived provider object here; the agent layer should hold a
/// [`copilot::Copilot`] and call its `send` instead. The call blocks on the adapter child, exactly like the other
/// providers block on their transport.
pub async fn send_with_observer(
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    http: &dyn HttpOnce,
    observer: Option<StreamObserver>,
) -> Result<SendReply, ModelError> {
    // `imagefiles.outgoing(agent, provider)` (0.1.6): expand session snapshot references only for the request.
    let expanded;
    let items = if let Some(dir) = cfg.session_dir.as_deref() {
        expanded = freehand_core::imagefiles::outgoing_items(items, cfg.provider.name(), dir);
        expanded.as_slice()
    } else {
        items
    };
    if cfg.provider == Provider::Copilot {
        return copilot::send_once(cfg.copilot_home.as_deref(), items, cfg, tools, observer.as_ref());
    }
    let google = google_auth(cfg);
    let url = request_url(cfg)?;
    let mut body = request_body(cfg, items, tools);
    // `providers.Anthropic.send`: `points = cache_points(agent.request_ends, params["messages"])`, and the wire body is
    // `mark_cache_points(params["messages"], points)` when the points are non-empty.
    let points = anthropic_cache_points(cfg, &body);
    // `providers.Anthropic.send`: `agent.sending(params, "messages", points)` runs *before* the wire body is
    // rewritten (`wire = {**params, "messages": mark_cache_points(...)}`), so the call trace keeps the unmarked
    // messages and receives the points beside them (2026-12-18 review Z2).
    let plain_body: Option<Value> = (!points.is_empty()).then(|| body.clone());
    if !points.is_empty() {
        if let Some(Value::Array(messages)) = body.get_mut("messages") {
            crate::anthropic_cache::mark_cache_points(messages, &points);
        }
    }
    // Marking only edits blocks; the message count is `len(params["messages"])` for `request_ends`.
    let messages_len = body.get("messages").and_then(Value::as_array).map(Vec::len);
    // `_post` (`providers._post`): `json.dumps(body)`, default separators and `ensure_ascii=True`.
    let payload = jsonpy::dumps_ascii(&body).into_bytes();
    let mut force_refresh = false;
    let mut refreshed = false;
    loop {
        // `agent.credentials(force_refresh)` (`agent.Agent.credentials`): the Google sign-in is the credential when
        // `auth` says so, never an API key; everything else keeps the three-step key order.
        let key = if google {
            Some(
                google::access_token(http, force_refresh)
                    .await
                    .map_err(|error| error.into_model_error())?,
            )
        } else {
            request_key(cfg)?
        };
        let headers = request_headers(cfg, key.as_deref())?;
        let traced = trace_request(
            cfg,
            plain_body.as_ref().unwrap_or(&body),
            (!points.is_empty()).then_some(points.as_slice()),
        );
        let streamed = body_streamed(&body);
        // Every provider's frames can be normalised one at a time now: Responses carries a `type`, Chat's choices are
        // independent, Anthropic's relay keeps one block-kind map.
        let incremental =
            streamed && matches!(cfg.provider, Provider::Responses | Provider::Chat | Provider::Anthropic);
        let chat_state = std::sync::Arc::new(std::sync::Mutex::new(ChatStreamState::default()));
        let relay_state = std::sync::Arc::new(std::sync::Mutex::new(AnthropicRelayState::default()));
        // A frame that is not JSON cannot travel out of the callback; it is recorded here and raised before the reply
        // is assembled (X B18), instead of being skipped and surfacing later as "the stream ended early".
        let stream_error: std::sync::Arc<std::sync::Mutex<Option<ModelError>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        // Streamed replies are read frame by frame, so the interface draws each increment as it arrives; the full
        // body is still assembled afterwards for the provider's own reply assembler.
        let response = if incremental {
            let sink = observer.clone();
            let provider = cfg.provider;
            let chat_sink = chat_state.clone();
            let relay_sink = relay_state.clone();
            let error_sink = std::sync::Arc::clone(&stream_error);
            let on_event = move |event: crate::sse::SseEvent| {
                if provider == Provider::Anthropic {
                    let Some(data) = event.json() else {
                        if let Ok(mut slot) = error_sink.lock() {
                            if slot.is_none() {
                                *slot = Some(ModelError::new(
                                    200,
                                    format!(
                                        "the Anthropic stream carried an event that is not valid JSON ({}): {}",
                                        event.event.as_deref().unwrap_or("message"),
                                        event.data
                                    ),
                                ));
                            }
                        }
                        return;
                    };
                    if let Ok(mut state) = relay_sink.lock() {
                        state.feed(event.event.as_deref().unwrap_or(""), &data, sink.as_deref());
                    }
                    return;
                }
                if provider == Provider::Chat {
                    if let Ok(mut state) = chat_sink.lock() {
                        if let Err(error) = state.feed(&event, sink.as_deref()) {
                            if state.error.is_none() {
                                state.error = Some(error);
                            }
                        }
                    }
                    return;
                }
                let Some(data) = event.json() else { return };
                let kind = data
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| event.event.clone())
                    .unwrap_or_default();
                emit_stream(sink.as_deref(), &kind, data);
            };
            http.post_streaming(url.as_str(), headers, payload.clone(), &on_event)
                .await
        } else {
            http.post(url.as_str(), headers, payload.clone()).await
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                trace_failure(cfg, traced, &error);
                return Err(error);
            }
        };
        if !response.status.is_success() {
            let status = response.status.as_u16();
            let body = if (300..400).contains(&status) {
                REDIRECT_ERROR.to_string()
            } else {
                response.body.clone()
            };
            let mut failed = Map::new();
            failed.insert("status".to_string(), json!(status));
            trace_response(cfg, traced, false, failed);
            if (300..400).contains(&status) {
                return Err(ModelError::new(status, body));
            }
            // `agent.Agent.call_model`: a `401` from a sign-in-backed credential refreshes it and tries exactly once
            // more, which is the one place this layer can hold that rule (the agent crate's retry loop does not
            // know `google`). Any other status is the provider error the caller handles.
            if google && response.status.as_u16() == 401 && !refreshed {
                refreshed = true;
                force_refresh = true;
                google::forget_token();
                continue;
            }
            // `HTTPStatusError(status, body, retry_after)` (`providers.HTTPStatusError`): the wait belongs on the error the
            // caller retries on, because that is the object it holds by then.
            let retry_after = response.retry_after();
            return Err(ModelError::new(response.status.as_u16(), response.body).with_retry_after(retry_after));
        }
        if let Ok(mut slot) = stream_error.lock() {
            if let Some(error) = slot.take() {
                trace_failure(cfg, traced, &error);
                return Err(error);
            }
        }
        if incremental && cfg.provider == Provider::Chat {
            // A frame's failure cannot travel out of the callback, so it is re-raised here before the reply is built.
            let mut state = chat_state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(error) = state.error.take() {
                return Err(error);
            }
            if let Err(error) = state.finish(observer.as_deref()) {
                trace_failure(cfg, traced, &error);
                return Err(error);
            }
        }
        let out = match reply(
            cfg.provider,
            &response,
            streamed,
            if incremental { None } else { observer.as_deref() },
        ) {
            Ok(out) => out,
            Err(error) => {
                trace_failure(cfg, traced, &error);
                return Err(error);
            }
        };
        // `agent.request_ends` advances only here, after a reply that reached the service and had a stop reason
        // (`providers.Anthropic.send`); `reply()` already rejected a stream that ended without one.
        if let Some(len) = messages_len {
            advance_request_ends(cfg, len);
        }
        let mut fields = Map::new();
        fields.insert("output".to_string(), Value::Array(out.items.clone()));
        fields.insert("usage".to_string(), out.usage.clone());
        fields.insert("status".to_string(), Value::String(out.status.clone()));
        trace_response(cfg, traced, true, fields);
        return Ok(out);
    }
}

/// [`send_with_observer`] with the WebSocket path tried first, for a session whose interface can steer.
///
/// The socket is used only for `Responses` when `mid_turn_steering` allows it and the endpoint passes the `auto`
/// test (`api.openai.com`, GPT-6+). Anything else — an off setting, a sign-in that is not an API key, a handshake
/// refusal, a connection that died before its first event — falls through to the ordinary HTTPS call, so the
/// request is never sent twice. `steers` is drained between frames; text that went into the response comes back in
/// [`SendReply::steered`].
pub async fn send_with_steer(
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    http: &dyn HttpOnce,
    observer: Option<StreamObserver>,
    state: &mut crate::ws::TransportState,
    steers: &crate::ws::SteerQueue,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<SendReply, ModelError> {
    // The stop button must also end an ordinary HTTPS call. The loop drops this future, but a caller that runs the
    // send inside `spawn_blocking` (the CLI/TUI client does) only drops the *handle*: the blocking task keeps
    // running until the reply ends, keeps billing, and keeps the transport lock, so the next message stalls behind
    // it. Selecting on the token here drops the in-flight request itself (upstream's `_sock.shutdown`,
    // `agent.Agent.cancel`) whichever transport it took.
    let Some(token) = cancel else {
        return send_with_steer_inner(items, cfg, tools, http, observer, state, steers, None).await;
    };
    tokio::select! {
        result = send_with_steer_inner(items, cfg, tools, http, observer, state, steers, Some(token)) => result,
        _ = token.cancelled() => Err(cancelled_request()),
    }
}

/// The one request body a WebSocket frame carries (`send_ws`, `providers._abortable_opener.wrap_create.create`): the HTTPS body without
/// `stream`/`background`, plus `"type": "response.create"`.
///
/// Key order is part of the contract because the frame is compared byte for byte: Python builds the dict with a
/// comprehension (insertion order preserved) and then assigns `type`, so `type` is the last key.
pub fn ws_request_payload(body: &Value) -> String {
    let mut object = match body {
        Value::Object(object) => object.clone(),
        other => return jsonpy::dumps_ascii(other),
    };
    object.remove("stream");
    object.remove("background");
    object.insert("type".to_string(), Value::String("response.create".to_string()));
    jsonpy::dumps_ascii(&Value::Object(object))
}

/// The error a cancelled request ends with. The loop turns a cancelled turn into `TurnEnd::Cancelled` before it
/// judges the failure (`turn.rs`), so this is a value the caller only sees when it cancels without the loop.
fn cancelled_request() -> ModelError {
    ModelError::cancelled()
}

async fn send_with_steer_inner(
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    http: &dyn HttpOnce,
    observer: Option<StreamObserver>,
    state: &mut crate::ws::TransportState,
    steers: &crate::ws::SteerQueue,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<SendReply, ModelError> {
    if cfg.provider != Provider::Responses || google_auth(cfg) {
        return send_with_observer(items, cfg, tools, http, observer).await;
    }
    let expanded;
    let items = if let Some(dir) = cfg.session_dir.as_deref() {
        expanded = freehand_core::imagefiles::outgoing_items(items, cfg.provider.name(), dir);
        expanded.as_slice()
    } else {
        items
    };
    let url = request_url(cfg)?;
    let body = request_body(cfg, items, tools);
    // The HTTPS body keeps `stream`; the socket frame is the rewritten one.
    let payload = ws_request_payload(&body);
    let model = cfg
        .model
        .clone()
        .filter(|model| !model.is_empty())
        .or_else(|| cfg.config.get("model").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .unwrap_or_default();
    let setting = match crate::ws::WsSetting::from_config(cfg.config.get("mid_turn_steering").unwrap_or(&Value::Null)) {
        Some(crate::ws::WsSetting::Off) => {
            return send_with_observer(items, cfg, tools, http, observer).await;
        }
        Some(crate::ws::WsSetting::On) => crate::ws::WsSetting::On,
        _ if crate::ws::auto_allows(&host, &model) => crate::ws::WsSetting::On,
        _ => return send_with_observer(items, cfg, tools, http, observer).await,
    };
    let key = request_key(cfg)?;
    let headers = request_headers(cfg, key.as_deref())?;
    let fallback_cancel = tokio_util::sync::CancellationToken::new();
    let cancel = cancel.unwrap_or(&fallback_cancel);
    let stall = std::time::Duration::from_secs_f64(crate::transport::stall_timeout(Some(&cfg.config)));
    let request = crate::ws::Request {
        url: &url,
        headers: &headers,
        body: &payload,
        stall,
    };
    let attempt =
        crate::ws::try_call_over_socket(state, Some(setting), true, &request, cancel, &|| steers.drain()).await;
    match attempt {
        Ok(crate::ws::SocketAttempt::Done(result)) => {
            // `agent.sending` runs for the socket too: `providers.send_ws` returns the same normalised response
            // and `Agent.sending`/`_outcome` wrap every provider call (`agent.Agent.sending`). The HTTP path below
            // traces itself, so this branch must not also run through it.
            let traced = trace_request(cfg, &body, None);
            for event in &result.events {
                let Some(data) = event.json() else { continue };
                let kind = data
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| event.event.clone())
                    .unwrap_or_default();
                emit_stream(observer.as_deref(), &kind, data);
            }
            let items: Vec<Value> = result
                .reply
                .items
                .iter()
                .filter_map(|item| serde_json::from_str(item).ok())
                .collect();
            let usage = json!({
                "input_tokens": result.reply.usage.input_tokens,
                "output_tokens": result.reply.usage.output_tokens,
            });
            let mut fields = Map::new();
            fields.insert("output".to_string(), Value::Array(items.clone()));
            fields.insert("usage".to_string(), usage.clone());
            fields.insert("status".to_string(), Value::String("completed".to_string()));
            trace_response(cfg, traced, true, fields);
            Ok(SendReply {
                items,
                usage,
                status: "completed".to_string(),
                model: None,
                stop_reason: None,
                incomplete_details: None,
                refusal: None,
                steered: result.steered,
                provider_context_window: None,
                provider_context_tokens: None,
            })
        }
        // The gate declined, or the socket fell back before its first event: the ordinary HTTPS call decides.
        Ok(crate::ws::SocketAttempt::UseHttp(_)) => send_with_observer(items, cfg, tools, http, observer).await,
        Err(error) => {
            // A socket error after the request went out is this call's outcome; record it before returning. A
            // cancellation has no response payload upstream and is not an API failure, so it leaves no response row.
            if !matches!(error, crate::ws::SocketError::Cancelled) {
                let traced = trace_request(cfg, &body, None);
                let mut fields = Map::new();
                fields.insert("status".to_string(), json!(200));
                fields.insert("error".to_string(), Value::String(error.to_string()));
                trace_response(cfg, traced, false, fields);
            }
            match error {
                crate::ws::SocketError::Status(error) => Err(error),
                crate::ws::SocketError::Failure(failure) => {
                    // `failure` already carries the service code, the raw body and any retry-after. Rebuilding a
                    // `ModelError` from its rendered `message` lost the code (the text is not JSON) and made every
                    // terminal code look retryable at the stream layer.
                    Err(ModelError::from_stream_failure(&failure))
                }
                crate::ws::SocketError::Stream(error) => Err(ModelError::new(200, error.to_string())),
                crate::ws::SocketError::Cancelled => Err(ModelError::cancelled()),
            }
        }
    }
}

/// Whether this session's requests are signed by the Google Cloud sign-in (`cfg["auth"] == "google"`).
/// `agent.credentials` reads it before every call (`agent.Agent.credentials`); the send layer needs it because the token
/// is the credential for these calls and is fetched here.
pub fn google_auth(cfg: &SendConfig) -> bool {
    cfg.config
        .get("auth")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode == "google")
}

/// The request body for one provider, with the Vertex AI Claude wire shape applied where `auth` is Google's.
///
/// Anthropic-on-Vertex is the one provider whose body differs from the plain API: the SDK moves the model into the
/// path and adds the API version to the body (`anthropic/lib/vertex/_client.py`), so the body built by
/// [`crate::anthropic::request_body`] is transformed here rather than in three places.
pub fn request_body(cfg: &SendConfig, items: &[Value], tools: &[Value]) -> Value {
    let config = cfg.effective_config();
    match cfg.provider {
        Provider::Responses => responses::request_body(items, &config, tools),
        Provider::Chat => chat::request_body(items, &config, tools),
        Provider::Anthropic => {
            let body = anthropic::request_body(items, &config, tools);
            if google_auth(cfg) {
                vertex_anthropic_body(body)
            } else {
                body
            }
        }
        // Reached only if the branch above is removed: the Copilot body is not an HTTP body, but building it here
        // keeps this match honest about all four providers.
        Provider::Copilot => copilot::request_body(items, cfg, tools),
    }
}

/// The exact Anthropic wire body a request will send (with prompt-cache breakpoints marked), for 0.1.6 cache
/// keep-alive: a refresh must reuse the same prefix or it would write the context again.
pub fn anthropic_wire_body(cfg: &SendConfig, items: &[Value], tools: &[Value]) -> Value {
    let mut body = request_body(cfg, items, tools);
    if cfg.provider == Provider::Anthropic {
        let points = anthropic_cache_points(cfg, &body);
        if !points.is_empty() {
            if let Some(Value::Array(messages)) = body.get_mut("messages") {
                crate::anthropic_cache::mark_cache_points(messages, &points);
            }
        }
    }
    body
}

/// `Anthropic.keepalive` (0.1.6): a zero-output Messages request refreshing the prompt cache while a command runs.
/// The same prefix as the last call, `max_tokens: 0`, not streamed; returns the normalised usage object.
pub async fn anthropic_keepalive(cfg: &SendConfig, wire: &Value) -> Result<Value, ModelError> {
    let mut ping = wire.clone();
    if let Some(map) = ping.as_object_mut() {
        map.remove("stream");
        map.insert("max_tokens".to_string(), json!(0));
    }
    let url = request_url(cfg)?;
    let key = request_key(cfg)?;
    let headers = request_headers(cfg, key.as_deref())?;
    let mut effective = cfg.effective_config();
    let seconds = crate::transport::response_timeout(Some(&effective)).min(30.0);
    if let Some(map) = effective.as_object_mut() {
        map.insert("stream_idle_timeout_ms".to_string(), json!((seconds * 1000.0) as u64));
    }
    let payload = jsonpy::dumps_ascii(&ping).into_bytes();
    let policy = crate::transport::RetryPolicy {
        max_retries: 0,
        ..Default::default()
    };
    let response =
        crate::transport::post_json_with_config(&url, &headers, payload, &policy, None, Some(&effective)).await?;
    if !response.status.is_success() {
        let status = response.status.as_u16();
        let body = if (300..400).contains(&status) {
            REDIRECT_ERROR.to_string()
        } else {
            response.body.clone()
        };
        return Err(ModelError::new(status, body));
    }
    let data: Value = serde_json::from_str(&response.body).map_err(|_| ModelError::new(200, response.body.clone()))?;
    if !data.is_object() {
        return Err(ModelError::new(200, response.body));
    }
    Ok(anthropic_usage(&data))
}

/// `_prepare_options` (`anthropic/lib/vertex/_client.py:420-438`) for a Messages request: the model becomes part of
/// the URL (`:streamRawPredict`, because the SDK only ever streams here) and `anthropic_version` is appended.
fn vertex_anthropic_body(mut body: Value) -> Value {
    if let Value::Object(map) = &mut body {
        map.shift_remove("model");
        map.insert(
            "anthropic_version".to_string(),
            Value::String(google::VERTEX_ANTHROPIC_VERSION.to_string()),
        );
    }
    body
}

/// Report one streamed event, swallowing a display panic the way `Agent.observe` does (`agent.Agent.observe`).
pub(crate) fn emit_stream(observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>, kind: &str, data: Value) {
    if let Some(observer) = observer {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| observer(kind, data)));
    }
}

/// The URL a call goes to: `str(api_base).rstrip("/") + provider.endpoint()` (`providers.Responses.api_base`, providers.Chat.note).
///
/// The Messages API is the one place where upstream's URL is built by the SDK: `Anthropic.send` calls
/// `client.beta.messages.stream`, which posts `{base_url}/v1/messages?beta=true`
/// (`anthropic/resources/beta/messages/messages.py:1732`), so [`Provider::Anthropic`]'s endpoint carries that whole
/// suffix. `api_base` therefore stays the address the person configured — `https://api.anthropic.com` for Anthropic,
/// `https://bedrock-runtime.{region}.amazonaws.com/anthropic` or `https://{resource}.services.ai.azure.com/anthropic`
/// for the two hosted services, a gateway's base without `/v1` (`gateway_route`, `session.gateway_route`) — and the
/// version is never doubled onto it.
pub fn request_url(cfg: &SendConfig) -> Result<String, ModelError> {
    // Upstream's `Copilot.send` builds no URL at all (`providers.Copilot.send`); `endpoint()` is empty for it, so
    // asking for a URL means the caller routed a Copilot config through the HTTP path.
    if cfg.provider == Provider::Copilot {
        return Err(ModelError::new(
            0,
            "Copilot does not use an HTTP endpoint; call copilot::Copilot::send",
        ));
    }
    if cfg.provider == Provider::Chat && cfg.api_base().is_empty() {
        return Err(ModelError::new(
            400,
            jsonpy::dumps_ascii(&json!({"error": {"message": CHAT_NEEDS_BASE}})),
        ));
    }
    let base = cfg.api_base();
    // `anthropic_client(..., google=True)` (`providers.anthropic_client`): a Vertex AI location is not an API base; the
    // Claude endpoint is built from it with the model in the path, which the SDK does for upstream.
    if cfg.provider == Provider::Anthropic && google_auth(cfg) {
        let Some((root, project, location)) = vertex_parts(&base) else {
            // Upstream's `ValueError` text, word for word (`providers.anthropic_client`).
            return Err(ModelError::new(
                400,
                format!(
                    "{base} is not a Vertex AI address like \
                     https://aiplatform.googleapis.com/v1/projects/<project>/locations/global"
                ),
            ));
        };
        let config = cfg.effective_config();
        let model = anthropic::deployment(config.get("model"), config.get("accounts"));
        return Ok(format!(
            "{root}/projects/{project}/locations/{location}/publishers/anthropic/models/{model}:streamRawPredict"
        ));
    }
    Ok(format!("{}{}", base.trim_end_matches('/'), cfg.provider.endpoint()))
}

/// `providers.VERTEX.fullmatch` (`providers.VERTEX`) for an address in the shape
/// `https?://<host>/v1/projects/<project>/locations/<location>`, with the trailing slash upstream allows.
///
/// Returns `(root, project, location)`. A host may carry a port; the regex's `[^/]+` stops at the first slash, so the
/// root is the scheme, the host and `/v1`, and nothing after the location is accepted.
pub fn vertex_parts(base: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = base.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let (host, path) = rest.split_once('/')?;
    if host.is_empty() {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.len() != 5 || segments[0] != "v1" || segments[1] != "projects" || segments[3] != "locations" {
        return None;
    }
    if segments[2].is_empty() || segments[4].is_empty() {
        return None;
    }
    Some((
        format!("{scheme}://{host}/v1"),
        segments[2].to_string(),
        segments[4].to_string(),
    ))
}

/// The credential for this call, in upstream's order.
///
/// `Agent.credentials` takes the token it is given first (`agent.Agent.credentials`); `providers.api_key` then asks the
/// environment before `auth.Store().api_keys()` (`providers.api_key`). A falsy value at any step falls through,
/// exactly as `if key:` does upstream.
pub fn api_key(cfg: &SendConfig) -> Option<String> {
    // 0.1.6: surrounding whitespace is trimmed; a whitespace-only value is an invalid key, not "no key".
    if let Some(key) = cfg.api_key.as_ref().filter(|key| !key.is_empty()) {
        return Some(key.trim().to_string());
    }
    if let Some(env) = cfg.api_key_env() {
        if let Some(value) = std::env::var(&env).ok().filter(|value| !value.is_empty()) {
            return Some(value.trim().to_string());
        }
    }
    cfg.stored_api_key
        .as_ref()
        .filter(|key| !key.is_empty())
        .map(|key| key.trim().to_string())
}

/// `providers.request_key(env_name)` (0.1.6): validate the selected key before it reaches an HTTP header. Bad
/// characters can make the HTTP library echo the whole value in an error.
pub fn request_key(cfg: &SendConfig) -> Result<Option<String>, ModelError> {
    let key = api_key(cfg);
    if let Some(key) = key.as_deref() {
        if key.is_empty() || !key.chars().all(|ch| ch.is_ascii() && !ch.is_ascii_control()) {
            let env = cfg
                .api_key_env()
                .unwrap_or_else(|| cfg.provider.api_key_env().to_string());
            return Err(ModelError::transport(format!(
                "Invalid API key for {env}; check the value for unexpected characters."
            ))
            .with_code(Some("need_login".to_string())));
        }
    }
    Ok(key)
}

/// The headers one request carries, in upstream's order.
///
/// * every provider: `Content-Type` (`providers._post`, providers.api_key); the `User-Agent` is the transport's, not a
///   provider's (`_post`, `providers.api_key`), and 0.1.3 deleted both the browser UA and `Accept`;
/// * `Authorization: Bearer …` for the two OpenAI-shaped APIs when there is a key (`providers.Responses`, providers.api_key);
/// * Responses: `session_id: {uuid}` while `prompt_cache_key` is on (`providers.Responses`);
/// * Chat: `x-session-id` on OpenRouter and the retained `x-opencode-session` on OpenCode, decided by host;
/// * Anthropic: `x-api-key` and `anthropic-version`, the two the SDK adds (`providers.Anthropic`). A missing key is
///   the upstream `401` (`providers.Responses`) and is raised here, before a request is made.
pub fn request_headers(cfg: &SendConfig, key: Option<&str>) -> Result<Vec<(String, String)>, ModelError> {
    let mut headers: Vec<(String, String)> = vec![("Content-Type".into(), "application/json".into())];
    match cfg.provider {
        Provider::Responses => {
            if let Some(key) = key.filter(|key| !key.is_empty()) {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            // `if cfg.get("prompt_cache_key", True)` (`providers.get`).
            if prompt_cache_key(cfg) {
                if let Some(session) = cfg.session_id() {
                    headers.push(("session_id".into(), normalize_or_error(session)?));
                }
            }
        }
        Provider::Chat => {
            if let Some(key) = key.filter(|key| !key.is_empty()) {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            // `_chat_target`'s hostname (`providers._chat_target`), reused rather than re-parsed here. OpenRouter keeps
            // `x-session-id`; OpenCode's `x-opencode-session` is the project's required local patch.
            let host = chat::target(Some(&Value::String(cfg.api_base())), None).host;
            let header = if host.contains("openrouter.ai") {
                Some("x-session-id")
            } else if host.contains("opencode.ai") {
                Some("x-opencode-session")
            } else {
                None
            };
            if let (Some(header), Some(session)) = (header, cfg.session_id()) {
                headers.push((header.into(), normalize_or_error(session)?));
            }
        }
        Provider::Anthropic => {
            let key = key.filter(|key| !key.is_empty()).ok_or_else(|| {
                let message = match cfg.api_key_env() {
                    Some(env) => format!("set {env}"),
                    None => "name the variable that holds the key for this address (\"api_key_env\")".to_string(),
                };
                ModelError::new(
                    401,
                    jsonpy::dumps_ascii(&json!({
                        "error": {"type": "authentication_error", "message": message},
                    })),
                )
            })?;
            if google_auth(cfg) {
                // `AnthropicVertex._prepare_request`: the Google access token goes in `Authorization`, and the API
                // version header is the SDK's own (`anthropic-version` in `default_headers`); no `x-api-key`.
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            } else {
                headers.push(("x-api-key".into(), key.to_string()));
            }
            headers.push(("anthropic-version".into(), ANTHROPIC_VERSION.into()));
        }
        // Copilot sends no HTTP request, so it sends no headers; `send_with_observer` routes it to the adapter before
        // this function is reached.
        Provider::Copilot => {}
    }
    Ok(headers)
}

/// Whether the body asked for a stream: `body.get("stream")` truthiness (`providers.get`).
///
/// `Responses` forces it on for a ChatGPT sign-in (`providers.Anthropic`) and Anthropic always streams
/// (`providers.Responses`), so the body is the only source, not `SendConfig.stream`.
pub fn body_streamed(body: &Value) -> bool {
    body.get("stream").is_some_and(py_truthy)
}

/// `str(uuid.UUID(raw))`: the normalised form the session headers carry (`providers.Responses.body`, providers.Chat.user).
///
/// Ported from `uuid.UUID.__init__`, which is what `providers.py` calls, and in its order:
///
/// 1. `hex.replace('urn:', '').replace('uuid:', '')` — **both** removed wherever they occur, not only as a prefix;
/// 2. `hex.strip('{}')` — braces removed from the two ends, any number of them, and nowhere else;
/// 3. `hex.replace('-', '')` — every hyphen, at any position;
/// 4. `len(hex) == 32` and `hex.isascii()`, all of it hexadecimal, else `ValueError`.
///
/// That is deliberately **more permissive about hyphen placement** than the canonical `8-4-4-4-12`: CPython deletes
/// hyphens before validating them, so `1-2-…` with 32 hex digits in total is a valid UUID there. Tightening this to
/// the canonical positions would reject a session id upstream accepts, so the port keeps the permissive rule and is
/// strict only where Python is: no surrounding whitespace, no braces in the middle, no `urn:uuid:` reading outside
/// the replacement rule. Always answers lower-case `8-4-4-4-12`; `None` where Python raises.
pub fn normalize_uuid(raw: &str) -> Option<String> {
    let text = raw.replace("urn:", "").replace("uuid:", "");
    let text = text.trim_matches(['{', '}']);
    let hex: String = text.chars().filter(|ch| *ch != '-').collect();
    if hex.len() != 32 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// Upstream's `ValueError` text for a session id `uuid.UUID` cannot parse.
const BAD_UUID: &str = "badly formed hexadecimal UUID string";

fn normalize_or_error(raw: &str) -> Result<String, ModelError> {
    normalize_uuid(raw).ok_or_else(|| ModelError::new(0, BAD_UUID))
}

/// `cfg.get("prompt_cache_key", True)` (`providers.get`).
fn prompt_cache_key(cfg: &SendConfig) -> bool {
    cfg.config.get("prompt_cache_key").map(py_truthy).unwrap_or(true)
}

/// Read the reply the way `_post` does: a stream when the content type says so, one JSON object otherwise.
fn reply(
    provider: Provider,
    response: &Response,
    streamed: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<SendReply, ModelError> {
    let content_type = response
        .headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    // `if "event-stream" in ctype or (body.get("stream") and "json" not in ctype)` (`providers.get`).
    let is_sse = content_type.contains("event-stream") || (streamed && !content_type.contains("json"));
    match provider {
        Provider::Responses => responses_reply(response, is_sse, observer),
        Provider::Chat => chat_reply(response, is_sse, observer),
        Provider::Anthropic => anthropic_reply(response, is_sse, observer),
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
    let data = if is_sse {
        // One pass over the body for all three readers: the relay (`read_stream` calls the listener for every event
        // it parses, *before* interpreting it, `providers.read_stream`), the final `response` object, and the assembler.
        // The body used to be parsed three times — twice through `iter_sse` and once more for the final object — which
        // on a long reply is three full JSON parses of every event for one answer.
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
            if matches!(kind.as_str(), "response.completed" | "response.incomplete") {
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
        }
        .map_err(responses_stream_error)?;
        let mut final_response = final_response;
        final_response["status"] = json!(assembled.status);
        // `if items: final["output"] = [...]` (`providers.read_stream`): an empty collection leaves the response's own
        // output in place — and when the service sent none either, the key is written as `[]` so the completeness
        // check below sees a list rather than an absent field.
        if !assembled.items.is_empty() || final_response.get("output").is_none() {
            final_response["output"] = Value::Array(assembled.items);
        }
        final_response["usage"] = assembled.usage;
        final_response
    } else {
        response.json()?
    };
    let data = check_json_reply(data, responses_complete)?;
    let items = data
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(SendReply {
        items,
        usage: data.get("usage").cloned().unwrap_or(Value::Null),
        status: data.get("status").map(py_str).unwrap_or_else(|| "completed".into()),
        ..SendReply::default()
    }
    .with_extras(&data))
}

/// Chat: `read_stream` when streamed, otherwise `check_json_reply` then `from_json` (`providers.check_json_reply`).
///
/// Both assembled shapes already carry the normalised extras (`Chat.from_json`, `Chat.read_stream`), so they are read
/// back out rather than recomputed: `model`, `refusal` and `incomplete_details` are how a truncated or refused Chat
/// turn is told apart from a finished one.
fn chat_reply(
    response: &Response,
    is_sse: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<SendReply, ModelError> {
    let data = if is_sse {
        chat_assemble_stream(&response.body, observer)?
    } else {
        let raw = response.json()?;
        let checked = check_json_reply(raw, chat_complete)?;
        chat_from_json(&checked)
    };
    Ok(reply_from_normalised(&data))
}

/// A provider reply already in upstream's normalised shape (`Chat.from_json`/`read_stream`, and the Copilot adapter's
/// `result`) as the [`SendReply`] the call layer consumes.
///
/// Upstream's contract is one object for all of these: `output` is the assistant message (Chat-shaped for Chat and
/// Copilot), `usage` the Responses-shaped counters, `status` `completed`/`incomplete`, and the four extras are present
/// only when truthy. Reading it once here is what keeps Copilot from growing a third copy of that reading.
pub(crate) fn reply_from_normalised(data: &Value) -> SendReply {
    let output = data.get("output").cloned().unwrap_or(Value::Null);
    SendReply {
        items: vec![output],
        usage: data.get("usage").cloned().unwrap_or(Value::Null),
        status: data.get("status").map(py_str).unwrap_or_else(|| "completed".into()),
        ..SendReply::default()
    }
    .with_extras(data)
}

/// Anthropic: the SDK always streams (`providers.Anthropic`), so a buffered reply is only what a compliant gateway
/// never sends — mapped the same way when it does.
///
/// The normalised object `Anthropic.send` returns (`providers.Anthropic.send`) carries `model`, `stop_reason`,
/// `incomplete_details` (`{"reason": stop, "stop_details": …}` for three stop reasons) and `refusal`
/// (`{"type": "refusal"}` or the service's own `stop_details`). The SDK's assembled message exposes all four; the
/// Rust assembler keeps only `stop_reason`, so the two streamed events that carry the rest are read here:
/// `message_start` has the model, `message_delta` has `stop_details`.
fn anthropic_reply(
    response: &Response,
    is_sse: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<SendReply, ModelError> {
    if is_sse {
        let mut events: Vec<(String, Value)> = Vec::new();
        for event in sse::iter_sse(&response.body) {
            if let Some(payload) = event.json() {
                events.push((event.event.clone().unwrap_or_default(), payload));
            }
        }
        // `Anthropic.relay` (`providers.Anthropic.relay`) passes the SDK's events on in the Responses names the display
        // understands, in arrival order.
        anthropic_relay(&events, observer);
        let assembled = anthropic::assemble_stream(events.iter().map(|(name, data)| (name.as_str(), data.clone())))
            .map_err(anthropic_stream_error)?;
        let stop = assembled.stop_reason.clone();
        let stop_details = anthropic_stop_details(events.iter().map(|(_, data)| data));
        let data = json!({
            "model": anthropic_model(events.iter().map(|(_, data)| data)),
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
        return Ok(reply);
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
    Ok(reply)
}

/// `Anthropic.relay` (`providers.Anthropic.relay`): the SDK's Messages events, translated to the Responses event names
/// the interface understands.
///
/// `content_block_stop` needs the block's type, which only its earlier `content_block_start` carried, so the relay is
/// stateful by block index (`kinds`). A delta type other than text/thinking is ignored here — upstream only checks
/// cancellation on it, and there is nothing to cancel inside a body that has already arrived.
/// `Anthropic.relay` (`providers.Anthropic.relay`) as a state machine: one event in, the display's names out. The only
/// state it keeps is each block's type, because a `content_block_stop` has to know whether it ends thinking or text.
#[derive(Default)]
struct AnthropicRelayState {
    kinds: BTreeMap<i64, String>,
}

impl AnthropicRelayState {
    fn feed(&mut self, name: &str, data: &Value, observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>) {
        let kind = data
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| !kind.is_empty())
            .unwrap_or(name);
        let index = || data.get("index").and_then(py_int).unwrap_or(0);
        match kind {
            "content_block_start" => {
                let block_type = data
                    .get("content_block")
                    .and_then(|block| block.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.kinds.insert(index(), block_type.to_string());
                if block_type == "thinking" {
                    emit_stream(observer, "response.reasoning_summary_part.added", json!({}));
                }
            }
            "content_block_delta" => {
                let delta = data.get("delta").cloned().unwrap_or_else(|| json!({}));
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => emit_stream(
                        observer,
                        "response.output_text.delta",
                        json!({"delta": delta.get("text").cloned().unwrap_or_else(|| json!(""))}),
                    ),
                    Some("thinking_delta") => emit_stream(
                        observer,
                        "response.reasoning_summary_text.delta",
                        json!({"delta": delta.get("thinking").cloned().unwrap_or_else(|| json!(""))}),
                    ),
                    _ => {}
                }
            }
            "content_block_stop" => {
                let thinking = self.kinds.get(&index()).is_some_and(|kind| kind == "thinking");
                emit_stream(
                    observer,
                    if thinking {
                        "response.reasoning_summary_part.done"
                    } else {
                        "response.output_item.done"
                    },
                    json!({}),
                );
            }
            "message_stop" => emit_stream(observer, "response.completed", json!({})),
            _ => {}
        }
    }
}

/// The SDK's `for event in stream: relay(...)` loop (`providers.Anthropic.relay`), over frames already parsed.
///
/// Public because the parity bench drives it directly (`tools/parity_modelcalls.py`): upstream's `Anthropic.relay`
/// maps SDK events to the Responses event names the display understands, and comparing the two needs the same entry
/// point here rather than a test-only copy. It is the relay the streaming path uses.
pub fn anthropic_relay(events: &[(String, Value)], observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>) {
    let mut state = AnthropicRelayState::default();
    for (name, data) in events {
        state.feed(name, data, observer);
    }
}

/// `data["model"]` from the `message_start` event, the SDK's `Message.model` (`providers._StallWatch.data`).
fn anthropic_model<'a>(events: impl Iterator<Item = &'a Value>) -> Value {
    for event in events {
        let name = event.get("type").and_then(Value::as_str).unwrap_or("");
        if name != "message_start" {
            continue;
        }
        if let Some(model) = event.get("message").and_then(|message| message.get("model")) {
            return model.clone();
        }
    }
    Value::Null
}

/// `data["stop_details"]` from the `message_delta` event, which is where the SDK takes it from.
fn anthropic_stop_details<'a>(events: impl Iterator<Item = &'a Value>) -> Value {
    let mut details = Value::Null;
    for event in events {
        let name = event.get("type").and_then(Value::as_str).unwrap_or("");
        if name != "message_delta" {
            continue;
        }
        if let Some(stop) = event
            .get("delta")
            .and_then(|delta| delta.get("stop_details"))
            .or_else(|| event.get("stop_details"))
            .filter(|value| py_truthy(value))
        {
            details = stop.clone();
        }
    }
    details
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
fn anthropic_usage(data: &Value) -> Value {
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
fn responses_complete(data: &Value) -> bool {
    let status = data.get("status").and_then(Value::as_str);
    matches!(status, Some("completed") | Some("incomplete")) && data.get("output").is_some_and(Value::is_array)
}

/// `bool(choices) and isinstance(choices[0].message, dict) and choices[0].finish_reason is not None`
/// (`providers.Chat.pair_calls`).
fn chat_complete(data: &Value) -> bool {
    let first = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let first = if py_truthy(&first) { first } else { json!({}) };
    first.get("message").is_some_and(Value::is_object)
        && first.get("finish_reason").is_some_and(|reason| !reason.is_null())
}

/// `Chat.from_json` (`providers.Chat.from_json`): a buffered Chat reply in the shape `read_stream` would produce.
fn chat_from_json(data: &Value) -> Value {
    let choice = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let choice = if py_truthy(&choice) { choice } else { json!({}) };
    let message = choice
        .get("message")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let mut output = Map::new();
    output.insert("role".into(), Value::String("assistant".into()));
    output.insert(
        "content".into(),
        message
            .get("content")
            .filter(|value| py_truthy(value))
            .cloned()
            .unwrap_or_else(|| Value::String(String::new())),
    );
    if let Some(calls) = message.get("tool_calls").filter(|value| py_truthy(value)) {
        output.insert("tool_calls".into(), calls.clone());
    }
    let reasoning = message
        .get("reasoning_content")
        .filter(|value| py_truthy(value))
        .or_else(|| message.get("reasoning").filter(|value| py_truthy(value)));
    if let Some(reasoning) = reasoning {
        output.insert("reasoning_content".into(), reasoning.clone());
    }
    if let Some(details) = message.get("reasoning_details").filter(|value| py_truthy(value)) {
        output.insert("reasoning_details".into(), details.clone());
    }

    let finish = choice.get("finish_reason");
    json!({
        "output": Value::Object(output),
        "usage": chat_usage(data.get("usage").unwrap_or(&Value::Null)),
        "model": data.get("model").cloned().unwrap_or(Value::Null),
        "status": if finish == Some(&Value::String("length".into())) { "incomplete" } else { "completed" },
        "refusal": if message.get("refusal").is_some_and(py_truthy)
            || finish == Some(&Value::String("content_filter".into())) {
            json!({"type": "refusal"})
        } else {
            Value::Null
        },
        "incomplete_details": if finish == Some(&Value::String("length".into())) {
            json!({"reason": "length"})
        } else {
            Value::Null
        },
    })
}

/// `Chat.usage` (`providers.Chat.usage`): Chat's counters in the Responses shape, `cost_usd` when the service bills.
fn chat_usage(usage: &Value) -> Value {
    let details = usage
        .get("prompt_tokens_details")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let cached = details
        .get("cached_tokens")
        .filter(|value| py_truthy(value))
        .or_else(|| usage.get("prompt_cache_hit_tokens").filter(|value| py_truthy(value)))
        .and_then(py_int)
        .unwrap_or(0);
    let written = details.get("cache_write_tokens").and_then(py_int).unwrap_or(0);
    let reasoning = usage
        .get("completion_tokens_details")
        .and_then(Value::as_object)
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(py_int)
        .unwrap_or(0);
    let mut out = json!({
        "input_tokens": usage.get("prompt_tokens").and_then(py_int).unwrap_or(0),
        "input_tokens_details": {"cached_tokens": cached, "cache_write_tokens": written},
        "output_tokens": usage.get("completion_tokens").and_then(py_int).unwrap_or(0),
        "output_tokens_details": {"reasoning_tokens": reasoning},
    });
    if let Some(cost) = usage.get("cost").filter(|value| value.is_number()) {
        out["cost_usd"] = json!(jsonnum::as_f64(cost).unwrap_or(0.0));
    }
    out
}

/// `Chat.read_stream` (`providers.Chat.read_stream`) as a state machine over the SSE events, so the same code both emits
/// each increment as it arrives and assembles the final reply.
#[derive(Default)]
pub(crate) struct ChatStreamState {
    pub(crate) content: String,
    pub(crate) reasoning: String,
    model: Option<Value>,
    finish: Option<Value>,
    reasoning_details: Vec<Value>,
    calls: BTreeMap<i64, Value>,
    usage: Value,
    done: bool,
    refused: bool,
    started_reasoning: bool,
    /// The first failure a frame signalled; a streaming callback cannot return it, so it is held for the caller.
    pub(crate) error: Option<ModelError>,
}

impl ChatStreamState {
    /// One SSE event. `Ok(true)` means the stream ended with `[DONE]`.
    pub(crate) fn feed(
        &mut self,
        event: &crate::sse::SseEvent,
        observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
    ) -> Result<bool, ModelError> {
        if chat::is_done(event) {
            self.done = true;
            return Ok(true);
        }
        let Some(chunk) = event.json() else {
            return Ok(false);
        };
        if chunk.get("error").is_some_and(py_truthy) {
            if let Some(failure) = chat::stream_failure(event) {
                return Err(from_stream_failure(&failure));
            }
        }
        if let Some(name) = chunk.get("model").filter(|value| py_truthy(value)) {
            self.model = Some(name.clone());
        }
        if let Some(counts) = chunk.get("usage").filter(|value| py_truthy(value)) {
            self.usage = counts.clone();
        }
        let choices = chunk
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for choice in &choices {
            let delta = choice.get("delta").cloned().unwrap_or_else(|| json!({}));
            self.refused |= delta.get("refusal").is_some_and(py_truthy);
            if let Some(details) = delta.get("reasoning_details").filter(|value| py_truthy(value)) {
                chat::merge_stream_list(&mut self.reasoning_details, details);
            }
            let piece = delta
                .get("reasoning_content")
                .filter(|value| py_truthy(value))
                .or_else(|| delta.get("reasoning").filter(|value| py_truthy(value)));
            if let Some(Value::String(piece)) = piece {
                // `providers.Chat.normalize_parts.part`: the first reasoning piece announces the summary block, every piece is a
                // delta; the done event comes after the loop.
                if !self.started_reasoning {
                    self.started_reasoning = true;
                    emit_stream(observer, "response.reasoning_summary_part.added", json!({}));
                }
                self.reasoning.push_str(piece);
                emit_stream(
                    observer,
                    "response.reasoning_summary_text.delta",
                    json!({ "delta": piece }),
                );
            }
            if let Some(Value::String(piece)) = delta.get("content").filter(|value| py_truthy(value)) {
                self.content.push_str(piece);
                emit_stream(observer, "response.output_text.delta", json!({ "delta": piece }));
            }
            for call in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let index = call.get("index").and_then(py_int).unwrap_or(self.calls.len() as i64);
                let slot = self.calls.entry(index).or_insert_with(
                    || json!({"id": null, "type": "function", "function": {"name": "", "arguments": ""}}),
                );
                if let Some(id) = call.get("id").filter(|value| py_truthy(value)) {
                    slot["id"] = id.clone();
                }
                let function = call
                    .get("function")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for key in ["name", "arguments"] {
                    if let Some(Value::String(piece)) = function.get(key) {
                        let existing = slot["function"][key].as_str().unwrap_or("").to_string();
                        slot["function"][key] = Value::String(existing + piece);
                    }
                }
                // Vendor fields (`extra_content.google.thought_signature`) are kept, dicts merged (`providers.Chat.normalize_parts.part`).
                if let Value::Object(call) = &call {
                    for (key, value) in call {
                        if matches!(key.as_str(), "index" | "id" | "type" | "function") || value.is_null() {
                            continue;
                        }
                        let existing = slot.get(key).filter(|value| value.is_object());
                        if let (Some(Value::Object(existing)), Value::Object(incoming)) = (existing, value) {
                            let mut merged = existing.clone();
                            merged.extend(incoming.clone());
                            slot[key] = Value::Object(merged);
                        } else {
                            slot[key] = value.clone();
                        }
                    }
                }
            }
            if let Some(reason) = choice.get("finish_reason").filter(|value| py_truthy(value)) {
                self.finish = Some(reason.clone());
            }
        }
        Ok(false)
    }

    /// The checks and block-level done events that only make sense once the whole stream is in (`providers.Chat.normalize_parts`).
    pub(crate) fn finish(&mut self, observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>) -> Result<(), ModelError> {
        if !self.done && self.finish.is_none() {
            return Err(interrupted("the stream ended before its final chunk".into()));
        }
        if self.started_reasoning {
            emit_stream(observer, "response.reasoning_summary_part.done", json!({}));
        }
        emit_stream(observer, "response.output_item.done", json!({}));
        emit_stream(observer, "response.completed", json!({}));
        Ok(())
    }

    /// The provider's normalised reply (`providers.Chat.body`).
    pub(crate) fn into_value(mut self) -> Value {
        let mut message = Map::new();
        message.insert("role".into(), Value::String("assistant".into()));
        message.insert(
            "content".into(),
            if !self.content.is_empty() {
                Value::String(self.content)
            } else if self.calls.is_empty() {
                Value::Null
            } else {
                Value::String(String::new())
            },
        );
        if !self.calls.is_empty() {
            let mut list: Vec<Value> = std::mem::take(&mut self.calls).into_values().collect();
            for (n, call) in list.iter_mut().enumerate() {
                if !call.get("id").is_some_and(py_truthy) {
                    call["id"] = Value::String(format!("call_{n}"));
                }
            }
            message.insert("tool_calls".into(), Value::Array(list));
        }
        if !self.reasoning.is_empty() {
            message.insert("reasoning_content".into(), Value::String(self.reasoning));
        }
        if !self.reasoning_details.is_empty() {
            message.insert(
                "reasoning_details".into(),
                Value::Array(std::mem::take(&mut self.reasoning_details)),
            );
        }

        let incomplete = self.finish.as_ref() == Some(&Value::String("length".into()));
        json!({
            "output": Value::Object(message),
            "usage": chat_usage(&self.usage),
            "model": self.model.unwrap_or(Value::Null),
            "status": if incomplete { "incomplete" } else { "completed" },
            "refusal": if self.refused || self.finish.as_ref() == Some(&Value::String("content_filter".into())) {
                json!({"type": "refusal"})
            } else {
                Value::Null
            },
            "incomplete_details": if incomplete { json!({"reason": "length"}) } else { Value::Null },
        })
    }
}

/// The buffered form: every event goes through [`ChatStreamState`], which is also what the streaming callback feeds.
///
/// Public because the parity bench drives it directly (`tools/parity_modelcalls.py`): upstream's `Chat.read_stream`
/// is the pure function a streamed reply is assembled with, and comparing the two needs the same entry point here
/// instead of a test-only copy. It is the same assembler the non-streaming `Chat` path returns through.
pub fn chat_assemble_stream(
    body: &str,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<Value, ModelError> {
    let mut state = ChatStreamState::default();
    for event in sse::iter_sse(body) {
        if state.feed(&event, observer)? {
            break;
        }
    }
    state.finish(observer)?;
    Ok(state.into_value())
}

/// A stream the service reported a failure inside (`StreamFailure`): retryable, so a usage-limit code keeps the `429`
/// status the call layer gives it (`agent.StreamFailure`).
fn from_stream_failure(error: &StreamFailure) -> ModelError {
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

fn interrupted(message: String) -> ModelError {
    ModelError::new(200, message)
}

fn responses_stream_error(error: ResponsesStreamError) -> ModelError {
    match error {
        ResponsesStreamError::Interrupted(error) => interrupted(error.0),
        ResponsesStreamError::Failure(error) => from_stream_failure(&error),
    }
}

fn anthropic_stream_error(error: AnthropicStreamError) -> ModelError {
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

/// The single HTTP call, injected so tests do not need a socket and so the retry policy stays above this layer.
pub trait HttpOnce: Send + Sync {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>>;

    /// Like [`HttpOnce::post`], but hands each server-sent event to `on_event` **as it arrives**, before the whole
    /// body is read. The default replays the complete body, which is right for a fake; a real transport overrides it.
    fn post_streaming<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        on_event: &'a (dyn Fn(crate::sse::SseEvent) + Send + Sync),
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>> {
        Box::pin(async move {
            let response = self.post(url, headers, body).await?;
            for event in crate::sse::iter_sse(&response.body) {
                on_event(event);
            }
            Ok(response)
        })
    }
}

/// The real [`HttpOnce`]: one POST through [`crate::transport`], no retries of its own.
///
/// `RetryPolicy::max_retries = 0` keeps the retry decision where the doc comment above puts it — in the caller —
/// while reusing the header handling, the connection timeout and the upstream wording for a connection failure.
///
/// It carries `config.json` because the read timeout is the session's: `providers.response_timeout` reads
/// `stream_idle_timeout_ms` (`providers.response_timeout`), and a hard-coded 300 s would silently ignore that setting.
pub struct ReqwestHttp {
    /// `config.json`, as `SendConfig.config`; only `stream_idle_timeout_ms` is read here.
    pub config: Value,
}

impl ReqwestHttp {
    pub fn new(config: Value) -> Self {
        Self { config }
    }
}

impl Default for ReqwestHttp {
    fn default() -> Self {
        Self { config: json!({}) }
    }
}

impl HttpOnce for ReqwestHttp {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>> {
        Box::pin(async move {
            let policy = crate::transport::RetryPolicy {
                max_retries: 0,
                ..Default::default()
            };
            crate::transport::post_json_with_config(url, &headers, body, &policy, None, Some(&self.config)).await
        })
    }

    fn post_streaming<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        on_event: &'a (dyn Fn(crate::sse::SseEvent) + Send + Sync),
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>> {
        Box::pin(async move {
            use futures_util::StreamExt;
            let policy = crate::transport::RetryPolicy {
                max_retries: 0,
                ..Default::default()
            };
            let (status, reply_headers, mut stream) =
                crate::transport::post_stream_with_config(url, &headers, body, &policy, None, Some(&self.config))
                    .await?;
            let mut all: Vec<u8> = Vec::new();
            // The same decoder the whole-body `iter_sse` is built on: framing, joining and the tail flush live in
            // `sse.rs`, so a chunk boundary cannot make the streaming path disagree with the buffered one.
            let mut decoder = crate::sse::Decoder::new();
            let mut terminal = false;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|error| match error {
                    // `agent.Agent._send_request`: once the headers arrived, a dropped body is a *stream* failure, not a
                    // connection failure — the connection layer retries without a limit, so reporting status 0 here
                    // would retry a half-consumed stream forever (and bill every attempt).
                    crate::transport::BodyError::Interrupted(message) => interrupted(message),
                    crate::transport::BodyError::Failure { body, .. } => ModelError::new(200, body),
                })?;
                if all.len() + chunk.len() > crate::transport::MAX_BODY_BYTES {
                    return Err(ModelError::new(
                        200,
                        format!(
                            "the streamed reply exceeded the {} byte limit",
                            crate::transport::MAX_BODY_BYTES
                        ),
                    ));
                }
                all.extend_from_slice(&chunk);
                // `providers.py` reads event by event: a complete frame is handed over before the next byte arrives.
                for event in decoder.push(&chunk) {
                    if terminal {
                        break;
                    }
                    // Stop at the terminal frame (F10): completed/failed responses, message_stop and [DONE] end the
                    // reply; frames after them are ignored and the connection is not read to the 20-minute idle limit.
                    let end = is_terminal_sse(&event);
                    on_event(event);
                    if end {
                        terminal = true;
                        break;
                    }
                }
                if terminal {
                    break;
                }
            }
            // `iter_sse` flushes a final event when the stream ends without its blank line (`providers.iter_sse`).
            // Dropping the tail frame is what turned a complete Chat reply into "the stream ended before its final
            // chunk" — the `finish_reason` sits in exactly that frame.
            if !terminal {
                for event in decoder.finish() {
                    on_event(event);
                }
            }
            Ok(Response {
                status,
                headers: reply_headers,
                body: String::from_utf8_lossy(&all).into_owned(),
            })
        })
    }
}

/// Whether an SSE frame ends the reply (`response.completed`/`response.failed`/`response.incomplete`,
/// Anthropic `message_stop`, or Chat `[DONE]`) — F10.
fn is_terminal_sse(event: &crate::sse::SseEvent) -> bool {
    if let Some(name) = event.event.as_deref() {
        if matches!(
            name,
            "response.completed" | "response.failed" | "response.incomplete" | "message_stop"
        ) {
            return true;
        }
    }
    let data = event.data.trim();
    if data == "[DONE]" {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|value| value.get("type").and_then(|kind| kind.as_str()).map(str::to_string))
        .is_some_and(|kind| {
            matches!(
                kind.as_str(),
                "response.completed" | "response.failed" | "response.incomplete" | "message_stop"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_normalisation_matches_python() {
        assert_eq!(
            normalize_uuid("urn:uuid:2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D").as_deref(),
            Some("2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d")
        );
        assert_eq!(
            normalize_uuid("{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}").as_deref(),
            Some("2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d")
        );
        assert_eq!(normalize_uuid("not-a-uuid"), None);
    }

    /// `uuid.UUID` deletes every hyphen before validating (`uuid.py:219-222`), strips `{}` at the two ends only, and
    /// removes `urn:`/`uuid:` anywhere. So a hyphen's *position* never matters; what matters is 32 hex digits after
    /// those three steps. The cases and expectations below were printed by CPython 3.14, not guessed.
    #[test]
    fn uuid_normalisation_keeps_pythons_rules_and_nothing_wider() {
        const CANONICAL: &str = "2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d";
        let accepts = [
            // The canonical spelling, upper case in, lower case out.
            "2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D",
            // 32 bare digits.
            "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
            // Braces at the ends; `strip` takes any number of them.
            "{2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d}",
            "{{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}}",
            // An unbalanced brace is still a brace at the end, so it is stripped.
            "{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
            "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}",
            // The URN prefix, and each replacement on its own (Python replaces both individually).
            "urn:uuid:2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D",
            "urn:2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
            "uuid:2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
            // Hyphens anywhere, including none at all and a trailing one: `replace('-', '')` does not care.
            "2c8a9b4e-1d3f4a6b8c7d-9e0f1a2b3c4d",
            "2c8a9b4e1d3f4a6b-8c7d-9e0f1a2b3c4d",
            "2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d-",
        ];
        for raw in accepts {
            assert_eq!(normalize_uuid(raw).as_deref(), Some(CANONICAL), "accepts {raw:?}");
        }

        let rejects = [
            // `strip('{}')` is not `replace`: a brace in the middle stays and breaks the hex.
            "2c8a9b4e{1d3f4a6b8c7d}9e0f1a2b3c4d",
            // No whitespace trimming upstream, so a padded id is not one.
            " 2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d ",
            "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d\n",
            // A brace that is not at an end, and trailing junk after one.
            "{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}x",
            // 31 digits, a non-hex digit, empty.
            "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4",
            "g2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
            "",
            "urn:uuid:",
            "not-a-uuid",
            "sess-0001",
        ];
        for raw in rejects {
            assert_eq!(normalize_uuid(raw), None, "rejects {raw:?}");
        }
    }

    /// `check_json_reply` is public contract (`docs/02-runtime-providers.md` §14): the three verdicts, in order.
    #[test]
    fn check_json_reply_is_the_public_three_verdict_contract() {
        let complete = |data: &Value| data.get("ok").is_some_and(py_truthy);

        // A complete object passes through unchanged.
        let ok = json!({"ok": true, "content": "x"});
        assert_eq!(check_json_reply(ok.clone(), complete).unwrap(), ok);

        // Not an object: an interruption naming the type, `providers.check_json_reply`.
        let error = check_json_reply(json!([1, 2]), complete).unwrap_err();
        assert_eq!(error.status(), 200);
        assert_eq!(error.body(), "the API returned list instead of a response object");

        // An `error` body is a failure, and the code decisive for retries is kept in the rendered line.
        let error = check_json_reply(
            json!({"error": {"type": "rate_limit_error", "message": "slow"}}),
            complete,
        )
        .unwrap_err();
        assert_eq!(error.status(), 200);
        assert!(error.body().starts_with("rate_limit_error: "), "got {}", error.body());

        // An unfinished body is an interruption, cut at 500 characters of the printed source.
        let error = check_json_reply(json!({"ok": false}), complete).unwrap_err();
        assert_eq!(error.status(), 200);
        assert!(
            error.body().starts_with("the API returned an unfinished response: {"),
            "{}",
            error.body()
        );
    }

    /// `status in ("completed", "incomplete") and isinstance(output, list)` (`providers.Responses.body`).
    #[test]
    fn responses_complete_needs_a_status_and_an_output_list() {
        // Both statuses are finished, and an array is required.
        assert!(responses_complete(&json!({"status": "completed", "output": []})));
        assert!(responses_complete(
            &json!({"status": "incomplete", "output": [{"type": "message"}]})
        ));
        // Another status, or none, is not.
        assert!(!responses_complete(&json!({"status": "failed", "output": []})));
        assert!(!responses_complete(&json!({"output": []})));
        // `output` must be a list; `null` and scalars are not.
        assert!(!responses_complete(&json!({"status": "completed"})));
        assert!(!responses_complete(&json!({"status": "completed", "output": null})));
        assert!(!responses_complete(&json!({"status": "completed", "output": "text"})));
        assert!(!responses_complete(&json!({"status": "completed", "output": 3})));
        // …and an unfinished body must become a retryable interruption, not a reply.
        let error = check_json_reply(json!({"status": "completed"}), responses_complete).unwrap_err();
        assert!(error.body().contains("unfinished response"), "{}", error.body());
    }

    /// `send_ws` (`providers._abortable_opener.wrap_create.create`): the frame is the HTTPS body minus `stream`/`background`, plus
    /// `"type": "response.create"` as the **last** key (Python assigns into an ordered dict).
    #[test]
    fn the_socket_frame_is_rewritten_like_python() {
        let body = json!({
            "model": "gpt-6.1",
            "stream": true,
            "background": false,
            "input": [{"role": "user", "content": "hi"}],
        });
        let payload = ws_request_payload(&body);
        assert_eq!(
            payload,
            r#"{"model": "gpt-6.1", "input": [{"role": "user", "content": "hi"}], "type": "response.create"}"#
        );
        // A body that never had the two keys still gains exactly one.
        let payload = ws_request_payload(&json!({"model": "m"}));
        assert_eq!(payload, r#"{"model": "m", "type": "response.create"}"#);
    }

    /// The stream layer keeps the wait the service asked for (`providers.StreamFailure.__init__`), so the call layer's
    /// "came back with a Retry-After" branch can see it.
    #[test]
    fn a_stream_failures_retry_after_survives() {
        let failure = StreamFailure::new(
            Some("server_overloaded".to_string()),
            r#"{"error":{"code":"server_overloaded","retry_after_ms":2500}}"#,
        );
        let error = from_stream_failure(&failure);
        assert_eq!(error.retry_after(), Some(2.5));
    }
}
