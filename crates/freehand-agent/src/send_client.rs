//! The real provider behind [`ModelClient`], and the credentials check that guards it.
//!
//! This is the one adapter from the loop to `freehand_providers::send`; it lives here rather than in a caller
//! because two callers need it — `freehand -p` (headless.rs) and the web server's turn engine — and a second copy
//! would be a second place for the three APIs' item shapes to drift.
//!
//! The `call` future is driven on a blocking thread with a runtime of its own: `send::send` takes `&dyn HttpOnce`,
//! and that trait object is not `Sync`, so its future cannot be `Send` — while [`ModelClient::call`]'s return type
//! must be. That is also where the request's own reactor (which `reqwest` needs) lives.
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use freehand_core::{copilot::CopilotError, tools::tool_specs_with, Settings as CfgSettings};
use freehand_providers::cleanup::Cleanup;
use freehand_providers::convert::Api;
use freehand_providers::copilot::{Copilot, INSTALL};
use freehand_providers::provider::Provider;
use freehand_providers::send::{self, ReqwestHttp, SendConfig, StreamObserver};
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::item::{key as ik, ItemKind};
use crate::turn::{self, digest_with, Digest, ModelClient, ModelFailure, ModelReply};

/// The transport resources a session owns for as long as the session itself lives.
///
/// Upstream (`agent.Agent`) constructs one provider object per session and keeps it across turns. The Rust port
/// builds a [`SendClient`] per turn (the server's `client_factory`), so anything expensive or exclusive has to live
/// here, on a handle owned by the session (`Agent::open` creates one) and merely borrowed by each client:
///
/// * the call trace holds `calltrace.lock` for its whole lifetime; a second `Trace::new` on the same directory waits
///   3 seconds and then fails (previously swallowed with `.ok()`), silently dropping every trace from turn 2 on;
/// * the WebSocket transport state (`_ws_off`, fallback counters), the Copilot child process and the Anthropic
///   prompt-cache breakpoints are session state upstream, not per-call state;
/// * the reqwest HTTP carrier is one handle for the session's timeout config.
///
/// A trace that cannot be opened is logged to the session's `log/harness.log` and journaled once as `trace_error`
/// instead of disappearing behind `.ok()`; [`SessionShared::trace_failure`] exposes the reason for diagnostics.
pub struct SessionShared {
    /// The session folder the shared resources belong to. `None` for a session-less client (`build_client`).
    root: Option<PathBuf>,
    /// `agent._trace`: opened at most once per session.
    trace: Arc<Mutex<Option<freehand_providers::calltrace::Trace>>>,
    /// Serialises the one opening attempt (a second client built while it waits uses the same result).
    trace_init: Mutex<()>,
    trace_attempted: std::sync::atomic::AtomicBool,
    trace_error: Mutex<Option<String>>,
    /// The session's HTTP carrier, created from the first config it is built with.
    http: Mutex<Option<Arc<ReqwestHttp>>>,
    /// The sticky WebSocket state (`_ws_off`, the fallback counters) across the session's calls.
    ws: Arc<tokio::sync::Mutex<freehand_providers::ws::TransportState>>,
    /// A Copilot session's one adapter: the child is started once and reused by every turn.
    copilot: Arc<Mutex<Option<Copilot>>>,
    /// Text typed while a call is in flight, drained into the socket between frames.
    steers: freehand_providers::ws::SteerQueue,
    /// Text the socket reported as steered, for [`ModelClient::take_steered`].
    delivered: Arc<Mutex<Vec<String>>>,
    /// `agent.request_ends` (`agent.Agent`): the Anthropic prompt-cache history shared with the Controller.
    request_ends: Arc<Mutex<Arc<Mutex<Vec<usize>>>>>,
    /// The last call went over the WebSocket and did not switch yet (F11).
    last_ws: Arc<std::sync::atomic::AtomicBool>,
    /// Set by `fallback_http`; the next request applies `TransportState::fallback` under the WS lock.
    pending_fallback: Arc<std::sync::atomic::AtomicBool>,
    /// The exact Anthropic wire body of the last request (0.1.6 cache keep-alive), while a tool call runs.
    last_wire: Arc<Mutex<Option<Value>>>,
    /// A service that refused a keep-alive (400/404/422) is not asked again this session.
    keepalive_off: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for SessionShared {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionShared {
    /// Shared handles with no session folder yet (a session-less `build_client` or a detached test controller).
    pub fn new() -> Self {
        Self {
            root: None,
            trace: Arc::new(Mutex::new(None)),
            trace_init: Mutex::new(()),
            trace_attempted: std::sync::atomic::AtomicBool::new(false),
            trace_error: Mutex::new(None),
            http: Mutex::new(None),
            ws: Arc::new(tokio::sync::Mutex::new(freehand_providers::ws::TransportState::new())),
            copilot: Arc::new(Mutex::new(None)),
            steers: freehand_providers::ws::SteerQueue::new(),
            delivered: Arc::new(Mutex::new(Vec::new())),
            request_ends: Arc::new(Mutex::new(Arc::new(Mutex::new(Vec::new())))),
            last_ws: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_fallback: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_wire: Arc::new(Mutex::new(None)),
            keepalive_off: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Shared handles for the session rooted at `dir` (called by [`crate::agent::Agent::open`]).
    pub fn for_session(dir: &Path) -> Self {
        let mut shared = Self::new();
        shared.root = Some(dir.to_path_buf());
        shared
    }

    /// Open the session's trace once; a failure is recorded, logged and journaled rather than dropped.
    fn ensure_trace(&self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let Some(root) = self.root.as_deref() else { return };
        let _init = self.trace_init.lock().unwrap_or_else(|error| error.into_inner());
        if self.trace_attempted.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let dir = freehand_providers::calltrace::trace_dir(root);
        match freehand_providers::calltrace::Trace::new(&dir) {
            Ok(trace) => {
                *self.trace.lock().unwrap_or_else(|error| error.into_inner()) = Some(trace);
            }
            Err(error) => {
                let message = format!(
                    "the session's call trace at {} could not be opened: {error}",
                    dir.display()
                );
                *self.trace_error.lock().unwrap_or_else(|error| error.into_inner()) = Some(message.clone());
                crate::agent::log_line(root, &message);
                let _ = crate::journal::journal_event(
                    root,
                    "trace_error",
                    json!({"error": error, "dir": dir.display().to_string()}),
                );
            }
        }
    }

    fn http_for(&self, cfg: &Value) -> Arc<ReqwestHttp> {
        let mut slot = self.http.lock().unwrap_or_else(|error| error.into_inner());
        Arc::clone(slot.get_or_insert_with(|| Arc::new(ReqwestHttp::new(cfg.clone()))))
    }

    /// Why the session's trace could not be opened, when it failed; `None` means it opened or was never attempted.
    pub fn trace_failure(&self) -> Option<String> {
        self.trace_error
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

/// The one shared-handle set per session folder, for as long as any client or agent holds it.
///
/// `build_client_for_session` only receives the session's folder: two builds for the same folder (two turns of a
/// caller that does not go through the server, a test, a retry path) must still land on the one call trace. A fresh
/// [`SessionShared`] each time would open a second `Trace` for the same directory, which waits 3 s on the exclusive
/// `calltrace.lock` and then fails. The map holds a weak reference, so the handles — and the trace lock — are
/// released when the last holder drops and a later open after that starts a new trace.
fn shared_sessions() -> &'static Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<SessionShared>>> {
    static SHARED: std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<SessionShared>>>> =
        std::sync::OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The shared handles of the session rooted at `dir`, reused while something still holds them.
pub fn shared_for_session(dir: &Path) -> Arc<SessionShared> {
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut sessions = shared_sessions().lock().unwrap_or_else(|error| error.into_inner());
    sessions.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = sessions.get(&key).and_then(std::sync::Weak::upgrade) {
        return existing;
    }
    let shared = Arc::new(SessionShared::for_session(dir));
    sessions.insert(key, Arc::downgrade(&shared));
    shared
}

/// One session's provider call, exactly as `Agent.call_model` would make it in Python.
///
/// The trait's default `digest`/`user`/`note`/`tool_result` are the Responses shapes; Chat and Anthropic override
/// them here because the transcript's format is the session's, not the loop's (`docs/06-impl-agentloop.md` §1.3).
pub struct SendClient {
    provider: Provider,
    api: Api,
    /// Per-route request overrides for the failover wrapper (`model`, `api_base`, `api_key_env`, `auth`): merged
    /// into the call-time session config before the body is built, so one client can stand for a routing-pool
    /// route while the plain client (`None`) keeps using the session config untouched.
    overrides: Option<Value>,
    session_id: String,
    /// The session folder (holds `image-blobs/` snapshot references for the provider layer).
    session_dir: Option<PathBuf>,
    tools: Vec<Value>,
    /// The bash schema without the `description` argument, used by headless runs (0.1.6 #795).
    tools_headless: Vec<Value>,
    interactive: std::sync::atomic::AtomicBool,
    /// `agent.user_input`'s spec (`agent.Agent.tools`, 0.2.0): `None` until an interactive host installs questions,
    /// and never sent by a headless run.
    user_input: Mutex<Option<Value>>,
    http: Arc<ReqwestHttp>,
    /// `auth.json`'s `api_keys[api_key_env]`, read when the client is built. Upstream's order is explicit token,
    /// then the environment, then this (`providers.Anthropic.api_key_env`); leaving it out meant a key saved by `login` was
    /// never used and the gateway answered 401 "requires an API key".
    stored_key: Option<String>,
    /// `plan_signs(config)`: the ChatGPT sign-in signs this client's calls (`agent.plan_signs`). The token is read
    /// and refreshed per call, because it expires while a session stays open.
    plan: bool,
    /// `~/.freehand/auth.json`, the file the plan token is read from and refreshed into.
    auth_json: Option<PathBuf>,
    /// A Copilot session's one adapter ([`Copilot`]): `providers.Copilot.bridge` (`providers.Copilot`) is session
    /// state upstream, so the child is started once and reused by every turn. It is created on the first Copilot call
    /// (the object itself starts no process) and `None` for every HTTP provider. The `Mutex` is what lets the shared
    /// [`ModelClient`] call the `&mut self` transport.
    copilot: Arc<Mutex<Option<Copilot>>>,
    /// The home whose `copilot-status.json` keys the adapter's identity: `$FREEHAND_HOME` in a real run.
    copilot_home: PathBuf,
    /// The sticky WebSocket state (`_ws_off`, the fallback counters) across the session's calls.
    ws: Arc<tokio::sync::Mutex<freehand_providers::ws::TransportState>>,
    /// Text typed while a call is in flight, drained into the socket between frames.
    steers: freehand_providers::ws::SteerQueue,
    /// Text the socket reported as steered, for [`ModelClient::take_steered`].
    delivered: Arc<Mutex<Vec<String>>>,
    /// `agent._trace`: the session's call trace, written as each request goes out.
    trace: Arc<Mutex<Option<freehand_providers::calltrace::Trace>>>,
    /// `meta["turn"]`, set by the loop before each call so the trace's `turn` field is current.
    turn: Arc<std::sync::atomic::AtomicI64>,
    /// `agent.request_ends` (`agent.Agent`): the session's Anthropic prompt-cache history, shared with the Controller
    /// so it survives the per-turn client. The outer lock lets [`ModelClient::set_request_ends`] install the
    /// session's list; a client with no shared session keeps a fresh empty one.
    request_ends: Arc<Mutex<Arc<Mutex<Vec<usize>>>>>,
    /// The last call went over the WebSocket and did not switch yet (F11).
    last_ws: Arc<std::sync::atomic::AtomicBool>,
    /// Set by `fallback_http`; the next request applies `TransportState::fallback` under the WS lock.
    pending_fallback: Arc<std::sync::atomic::AtomicBool>,
    /// The exact Anthropic wire body of the last request (0.1.6 cache keep-alive), while a tool call runs.
    last_wire: Arc<Mutex<Option<Value>>>,
    /// A service that refused a keep-alive (400/404/422) is not asked again this session.
    keepalive_off: Arc<std::sync::atomic::AtomicBool>,
    /// Keeps the session's shared handle set (and its trace lock) alive for as long as this client lives, so a
    /// second client built for the same folder from [`build_client_for_session`] finds the one trace.
    _shared: Arc<SessionShared>,
}

impl ModelClient for SendClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.request(items.to_vec(), cfg.clone(), None, None)
    }

    fn call_streaming<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.request(items.to_vec(), cfg.clone(), observer, None)
    }

    /// The stop button reaches the Copilot adapter's polled `check` (`providers.Copilot`); the HTTP providers
    /// abort when their future is dropped and need nothing here.
    fn call_streaming_cancellable<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.request(items.to_vec(), cfg.clone(), observer, cancel)
    }

    fn set_interactive(&self, interactive: bool) {
        self.interactive
            .store(interactive, std::sync::atomic::Ordering::Relaxed);
    }

    /// `Agent.tools`: `specs = tool_specs(self.user, interactive=self._interactive); if self._interactive and
    /// self.user_input is not None: specs.append(self.user_input.spec)`.
    fn set_user_input(&self, spec: Option<Value>) {
        *self.user_input.lock().unwrap_or_else(|error| error.into_inner()) = spec;
    }

    fn anthropic_wire(&self) -> Option<Value> {
        if self.keepalive_off.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        self.last_wire.lock().ok().and_then(|slot| slot.clone())
    }

    fn cache_keepalive<'a>(
        &'a self,
        wire: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ModelFailure>> + Send + 'a>> {
        Box::pin(async move {
            let mut config = self.http.config.clone();
            if let Some(overrides) = self.overrides.as_ref() {
                merge_route_overrides(&mut config, Some(overrides));
            }
            let mut send_cfg = SendConfig::new(Provider::Anthropic, config);
            send_cfg.stored_api_key = self.stored_key.clone();
            send_cfg.copilot_home = Some(self.copilot_home.clone());
            match freehand_providers::send::anthropic_keepalive(&send_cfg, wire).await {
                Ok(usage) => Ok(usage),
                Err(error) => {
                    if matches!(error.status(), 400 | 404 | 422) {
                        self.keepalive_off.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Err(ModelFailure::from_model_error(error))
                }
            }
        })
    }

    /// `agent._inbox`'s text half for a live call: a message with images is not steered, so it stays in the inbox.
    fn steer(&self, text: &str) {
        self.steers.push(text);
    }

    fn take_steered(&self) -> Vec<String> {
        let mut delivered = self.delivered.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *delivered)
    }

    /// The `Retry-After` the failure already carries.
    ///
    /// The provider layer parses the header (and a stream failure's `error.retry_after_ms`) and stores it on
    /// `ModelError`; [`ModelFailure::from_model_error`] keeps it. This seam existed but had no production
    /// implementation, so the retry skeleton's "the service said when to come back" branches were dead code.
    fn retry_after(&self, failure: &ModelFailure) -> Option<f64> {
        failure.retry_after.map(f64::from)
    }

    fn fallback_http(&self, detail: &str) -> bool {
        let _ = detail;
        if self.last_ws.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.pending_fallback.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    fn set_turn(&self, turn: i64) {
        self.turn.store(turn, std::sync::atomic::Ordering::Relaxed);
    }

    fn set_request_ends(&self, ends: Arc<std::sync::Mutex<Vec<usize>>>) {
        *self.request_ends.lock().unwrap_or_else(|error| error.into_inner()) = ends;
    }

    fn clear_request_ends(&self) {
        self.request_ends
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    fn trace_note(&self, kind: &str, fields: Map<String, Value>) {
        let mut guard = self.trace.lock().unwrap_or_else(|error| error.into_inner());
        let Some(trace) = guard.as_mut() else { return };
        let n = trace.n();
        if n > 0 {
            let _ = trace.note(Some(n), kind, fields);
        }
    }

    fn trace_edit(&self, turn: u64, when: &str, old: &[Value], new: &[Value]) {
        let mut guard = self.trace.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(trace) = guard.as_mut() {
            let _ = trace.edit(turn, when, old, new);
        }
    }

    fn digest(&self, reply: &ModelReply, keep_reasoning: bool) -> Digest {
        digest_with(self.api, reply, keep_reasoning)
    }

    fn user(&self, text: &str) -> Value {
        self.user_parts(text, &[])
    }

    fn user_parts(&self, text: &str, images: &[Value]) -> Value {
        match self.api {
            // `Responses.user` (`providers.Responses.user`): the parts list as given, `input_text` first.
            Api::Responses => {
                if images.is_empty() {
                    return turn::user_message(text);
                }
                let mut content = vec![json!({"type": "input_text", "text": text})];
                content.extend(images.iter().cloned());
                json!({"type": "message", "role": "user", "content": content})
            }
            // `Chat.user` (`providers.Chat.user`): all-text parts collapse to one string; an `input_image` becomes
            // an `image_url` part and everything else a `text` part.
            Api::Chat => {
                if images.is_empty() {
                    return json!({"role": "user", "content": text});
                }
                let mut content = vec![json!({"type": "text", "text": text})];
                for image in images {
                    if ItemKind::of(image) == ItemKind::InputImage {
                        content.push(json!({
                            "type": "image_url",
                            "image_url": {"url": image.get("image_url").cloned().unwrap_or(Value::Null)},
                        }));
                    } else {
                        content.push(json!({
                            "type": "text",
                            "text": image.get(ik::TEXT).cloned().unwrap_or_else(|| json!("")),
                        }));
                    }
                }
                json!({"role": "user", "content": content})
            }
            // `Anthropic.user` (`providers.Anthropic.user`): inline data URLs become base64 image blocks, everything
            // else is text. A URL that is not inline stays a text block with an empty body, as upstream leaves it.
            Api::Anthropic => {
                let mut content = Vec::new();
                for image in images {
                    let inline = (ItemKind::of(image) == ItemKind::InputImage)
                        .then(|| image.get("image_url").and_then(Value::as_str))
                        .flatten()
                        .and_then(data_url);
                    match inline {
                        Some((media, data)) => content.push(json!({
                            "type": "image",
                            "source": {"type": "base64", "media_type": media, "data": data},
                        })),
                        None => content.push(
                            json!({"type": "text", "text": image.get(ik::TEXT).cloned().unwrap_or_else(|| json!(""))}),
                        ),
                    }
                }
                content.insert(0, json!({"type": "text", "text": text}));
                json!({"role": "user", "content": content})
            }
        }
    }

    fn note(&self, text: &str) -> Value {
        match self.api {
            Api::Responses => freehand_core::tokens::dev_message(text),
            Api::Chat => json!({"role": "user", "content": text}),
            Api::Anthropic => json!({"role": "user", "content": [{"type": "text", "text": text}]}),
        }
    }

    fn tool_result(&self, call_id: Option<&str>, output: &str) -> Value {
        match self.api {
            Api::Responses => json!({"type": "function_call_output", "call_id": call_id, "output": output}),
            Api::Chat => json!({"role": "tool", "tool_call_id": call_id, "content": output}),
            Api::Anthropic => json!({
                "role": "user",
                "content": [{"type": "tool_result", "tool_use_id": call_id, "content": output}],
            }),
        }
    }

    /// `provider.strip_images(items)` (`providers.Anthropic.materialize_images.image`): the image-recovery branch of `run_turn`
    /// (`agent.text_size.strip`) needs the transcript-format-aware strip, and the provider crate already owns it.
    fn strip_images(&self, items: &mut [Value]) -> usize {
        Cleanup::new(self.api).strip_images(items).len()
    }

    fn pair_calls(&self, items: &mut Vec<Value>, text: &str) -> usize {
        Cleanup::new(self.api).pair_calls(items, text)
    }

    fn strip_reasoning(&self, items: &mut Vec<Value>) -> usize {
        Cleanup::new(self.api).strip_reasoning(items)
    }

    fn prune_transformations(&self, items: &mut Vec<Value>, entries: &[Value], keep_ids: &[String]) -> usize {
        Cleanup::new(self.api).prune_transformations(items, entries, keep_ids)
    }
}

/// The runtime that drives `send::send` on the blocking thread.
///
/// One shared multi-thread runtime replaces the `current_thread` runtime that used to be built and torn down on
/// every model call (`docs/28` §1.1). Its worker threads drive the HTTP client while the blocking thread runs the
/// future, so `block_on` can be called from several requests at once.
fn request_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("freehand-model-io")
            .enable_all()
            .build()
            .expect("model request runtime")
    })
}

impl SendClient {
    /// The one request path behind [`ModelClient::call`] and [`ModelClient::call_streaming`].
    ///
    /// Everything is cloned into the future, so it owns only `Send` values; the actual POST runs on a blocking
    /// thread because `send::send` takes a `&dyn HttpOnce`, which is not `Sync`.
    // The WebSocket state is a `tokio::sync::Mutex`: an async lock held across the send await is allowed, and it
    // replaces the standard mutex guard that used to sit across the await.
    fn request(
        &self,
        items: Vec<Value>,
        config: Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'static>> {
        let provider = self.provider;
        let last_ws = Arc::clone(&self.last_ws);
        let pending_fallback = Arc::clone(&self.pending_fallback);
        let session_id = self.session_id.clone();
        let session_dir = self.session_dir.clone();
        let last_wire = Arc::clone(&self.last_wire);
        let keepalive_off = Arc::clone(&self.keepalive_off);
        let tools = if self.interactive.load(std::sync::atomic::Ordering::Relaxed) {
            let mut tools = self.tools.clone();
            // `agent.Agent.tools` (0.2.0): the question tool is the interactive host's, so it is never sent by a
            // headless run even when an agent object still carries a `Questions`.
            if let Some(spec) = self
                .user_input
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
            {
                tools.push(spec);
            }
            tools
        } else {
            self.tools_headless.clone()
        };
        let http = Arc::clone(&self.http);
        let overrides = self.overrides.clone();
        let stored_key = self.stored_key.clone();
        let plan = self.plan;
        let auth_json = self.auth_json.clone();
        let copilot = Arc::clone(&self.copilot);
        let copilot_home = self.copilot_home.clone();
        let ws_state = Arc::clone(&self.ws);
        let steers = self.steers.clone();
        let delivered = Arc::clone(&self.delivered);
        let trace = Arc::clone(&self.trace);
        let stream_trace = Arc::clone(&self.trace);
        let request_ends = Arc::clone(&self.request_ends);
        // `agent._summary` (`agent.Agent.take_pending`): reasoning-summary deltas accumulate until the summary part done
        // event writes one `summary` note on the trace. This is display/audit state, so it stays beside the
        // observer instead of the turn loop.
        let summary = Arc::new(Mutex::new(String::new()));
        let turn = self.turn.load(std::sync::atomic::Ordering::Relaxed);
        Box::pin(async move {
            let joined = tokio::task::spawn_blocking(move || {
                let mut config = config;
                // A summary request runs on its own cache history; the marker becomes upstream's `_compacting` (0.2.1).
                let summary_request = config
                    .as_object_mut()
                    .and_then(|map| map.remove(freehand_providers::send::SUMMARY_REQUEST_KEY))
                    .is_some_and(|value| value.as_bool().unwrap_or(false));
                config["compacting"] = Value::Bool(summary_request);
                // A routing-pool route client carries its own endpoint/model/key-variable choices: the turn loop
                // passes the session config to `call`, and without this merge every route would still send the
                // primary route's model and base URL (found by the real-server smoke test).
                merge_route_overrides(&mut config, overrides.as_ref());
                if plan {
                    // `providers.Responses` forces streaming and drops `max_output_tokens` when this is true
                    // (`providers.Responses`); upstream sets it from `kind == "chatgpt"` (`agent.Agent.load_state`).
                    config["plan"] = Value::Bool(true);
                }
                let mut send_cfg = SendConfig::new(provider, config);
                send_cfg.request_ends = if summary_request {
                    Arc::new(Mutex::new(Vec::new()))
                } else {
                    Arc::clone(&request_ends.lock().unwrap_or_else(|error| error.into_inner()))
                };
                send_cfg.session_id = Some(session_id);
                send_cfg.session_dir = session_dir.clone();
                send_cfg.stored_api_key = stored_key.clone();
                send_cfg.turn = turn;
                send_cfg.trace = Some(trace);
                // Remember the exact Anthropic wire body for cache keep-alive (0.1.6).
                if provider == Provider::Anthropic {
                    let expanded = if let Some(dir) = session_dir.as_deref() {
                        freehand_core::imagefiles::outgoing_items(&items, "anthropic", dir)
                    } else {
                        items.clone()
                    };
                    let wire = freehand_providers::send::anthropic_wire_body(&send_cfg, &expanded, &tools);
                    if keepalive_off.load(std::sync::atomic::Ordering::Relaxed) {
                        if let Ok(mut slot) = last_wire.lock() {
                            *slot = None;
                        }
                    } else if let Ok(mut slot) = last_wire.lock() {
                        *slot = Some(wire);
                    }
                }
                let runtime = request_runtime();
                // `agent._on_stream` (`agent.Agent._on_stream`) wraps the provider's event in the one observer kind the
                // interface knows: `("stream", {"event": kind, "data": data})`.
                let stream_trace = Arc::clone(&stream_trace);
                let stream_summary = Arc::clone(&summary);
                let handler = observer;
                // The stop button must also silence the display: the request itself is dropped by the caller, but a
                // transport that is mid-read (or the Copilot adapter) keeps delivering events for a moment. Upstream
                // drops the callback with the socket, so nothing reaches the interface after a stop.
                let observer_cancel = cancel.clone();
                // The wrapper exists even without a display listener: `agent._on_stream` always maintains the
                // trace's summary note (`agent.Agent._on_stream`); only the final observer call is conditional.
                let stream: Option<StreamObserver> = Some(Arc::new(move |event: &str, data: Value| {
                    if observer_cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                        return;
                    }
                    if event == "response.reasoning_summary_text.delta" {
                        if let Some(delta) = data.get("delta").and_then(Value::as_str) {
                            stream_summary
                                .lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .push_str(delta);
                        }
                    } else if event == "response.reasoning_summary_part.done" {
                        let text =
                            std::mem::take(&mut *stream_summary.lock().unwrap_or_else(|error| error.into_inner()));
                        if !text.is_empty() {
                            if let Ok(mut guard) = stream_trace.lock() {
                                if let Some(trace) = guard.as_mut() {
                                    let n = trace.n();
                                    if n > 0 {
                                        let mut fields = Map::new();
                                        fields.insert("text".to_string(), Value::String(text));
                                        let _ = trace.note(Some(n), "summary", fields);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(handler) = handler.as_ref() {
                        handler("stream", json!({"event": event, "data": data}));
                    }
                }) as StreamObserver);
                runtime.block_on(async move {
                    if plan {
                        // `agent.credentials` (`agent.Agent.credentials`): the sign-in is the token, refreshed with the
                        // 300-second margin. A `NeedLogin` keeps its sentence and is not retried by the loop.
                        let Some(auth_json) = auth_json.as_deref() else {
                            return Err(ModelFailure::new("not signed in with ChatGPT; run `freehand login`"));
                        };
                        match freehand_providers::chatgpt::access_token(http.as_ref(), auth_json, false).await {
                            Ok(token) => send_cfg.api_key = Some(token),
                            Err(error) => return Err(ModelFailure::from_model_error(error.into_model_error())),
                        }
                    }
                    // `providers.Copilot.send` is the adapter branch: no URL, no HTTP body,
                    // and the session-scoped `Copilot` is what keeps the child process alive between turns. Doing
                    // this through `send_with_observer` would call `copilot::send_once` and start a child per turn.
                    if provider == Provider::Copilot {
                        return copilot_turn(
                            &copilot,
                            &copilot_home,
                            &items,
                            &send_cfg,
                            &tools,
                            stream.as_ref(),
                            cancel,
                        );
                    }
                    // The async guard is held across the send on purpose: this whole block runs inside the
                    // `spawn_blocking` closure, and upstream serialises the socket the same way (`_send_lock`). The
                    // async mutex keeps the exclusion without holding a standard guard across an await.
                    let mut ws_state = ws_state.lock().await;
                    if pending_fallback.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        // `agent.Agent.fallback_http`: sticky HTTPS and a fresh retry budget (F11).
                        let _ = ws_state.fallback("the WebSocket kept failing; continuing over HTTPS.");
                    }
                    let retry_stream = stream.clone();
                    let mut result = send::send_with_steer(
                        &items,
                        &send_cfg,
                        &tools,
                        http.as_ref(),
                        stream,
                        &mut ws_state,
                        &steers,
                        cancel.as_ref(),
                    )
                    .await;
                    // `agent.Agent.call_model`: a 401 on the ChatGPT sign-in forces one refresh and one retry; the token
                    // can be revoked server-side while its expiry still looks valid.
                    if plan && matches!(&result, Err(error) if error.status() == 401) {
                        if let Some(auth_json) = auth_json.as_deref() {
                            if let Ok(token) =
                                freehand_providers::chatgpt::access_token(http.as_ref(), auth_json, true).await
                            {
                                send_cfg.api_key = Some(token);
                                result = send::send_with_steer(
                                    &items,
                                    &send_cfg,
                                    &tools,
                                    http.as_ref(),
                                    retry_stream,
                                    &mut ws_state,
                                    &steers,
                                    cancel.as_ref(),
                                )
                                .await;
                            }
                        }
                    }
                    let used_ws = matches!(ws_state.last_transport(), freehand_providers::ws::Transport::WebSocket)
                        && !ws_state.ws_off();
                    last_ws.store(used_ws, std::sync::atomic::Ordering::SeqCst);
                    drop(ws_state);
                    match result {
                        Ok(reply) => {
                            if !reply.steered.is_empty() {
                                delivered
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .extend(reply.steered.iter().cloned());
                            }
                            Ok(ModelReply::from(reply))
                        }
                        // `agent.ModelError`: the provider's `ModelError` is the runtime's `ModelError`. Keeping
                        // `code` is what lets `rejects_transcript_edit()` recognise a 200-stream validation error.
                        Err(error) => Err(ModelFailure::from_model_error(error)),
                    }
                })
            })
            .await;
            match joined {
                Ok(result) => result,
                Err(error) => Err(ModelFailure::new(format!("the request task failed: {error}"))),
            }
        })
    }
}

/// `providers.Copilot.send` over the session-scoped adapter: validate, reuse/start the child, relay its events, and
/// map its `CopilotError` exactly as the provider layer already does (`status` becomes the HTTP status and `message`
/// the body, `providers.Copilot.send`).
///
/// `cancel` is upstream's `check=agent._check_cancel`: the adapter transport polls it every `min(remaining, 100 ms)`,
/// and returning an error there closes the child before the turn unwinds.
fn copilot_turn(
    copilot: &Mutex<Option<Copilot>>,
    home: &Path,
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    observer: Option<&StreamObserver>,
    cancel: Option<CancellationToken>,
) -> Result<ModelReply, ModelFailure> {
    // A panic while another turn held the lock must not turn every later call into a transport failure.
    let mut slot = copilot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let copilot = slot.get_or_insert_with(|| Copilot::new(home));
    let has_cancel = cancel.is_some();
    let mut check = move || -> Result<(), CopilotError> {
        match &cancel {
            Some(token) if token.is_cancelled() => {
                // `_check_cancel` raises `Cancelled`, which never becomes an HTTPStatusError upstream. The caller
                // turns this into `TurnEnd::Cancelled` before the failure is examined; the status keeps any race from
                // looking retryable in the meantime.
                Err(CopilotError::with_status(CANCELLED, 499))
            }
            _ => Ok(()),
        }
    };
    let checked: Option<&mut dyn FnMut() -> Result<(), CopilotError>> = if has_cancel {
        Some(&mut check as &mut dyn FnMut() -> Result<(), CopilotError>)
    } else {
        None
    };
    match copilot.send_checked(items, cfg, tools, observer, checked) {
        Ok(reply) => Ok(ModelReply::from(reply)),
        Err(error) => Err(ModelFailure::from_model_error(error)),
    }
}

/// The sentence the Copilot adapter's `check` returns when the turn was cancelled; never shown as an error.
const CANCELLED: &str = "the turn was cancelled";

/// `_data_url(url)` for the Anthropic user shape: `data:<media>;base64,<data>`, media type kept as written.
fn data_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (media, data) = rest.split_once(";base64,")?;
    if media.is_empty() || data.is_empty() {
        return None;
    }
    Some((media, data))
}

/// A session's client from its `config.json`: the provider names the API, and the tool description is the command
/// a server is reached with (`agent.DEFAULT_CONFIG`).
pub fn build_client(cfg: &Value, session_id: &str) -> Result<Arc<dyn ModelClient>, String> {
    build_client_full(cfg, session_id, None, None, None, Arc::new(SessionShared::new()))
}

/// A session's client with its call trace directed exactly like `calltrace.trace_dir(root)`.
///
/// `build_client` cannot know the session directory from `session_id` (one is a 32-hex header id, the other a
/// timestamped folder name), and writing `trace/<session_id>` made `gc` report every trace as orphaned. Production
/// callers pass the root; tests that do not care about tracing keep using [`build_client`] and write none.
pub fn build_client_for_session(
    cfg: &Value,
    session_id: &str,
    session_dir: &Path,
    auth_json: Option<&Path>,
) -> Result<Arc<dyn ModelClient>, String> {
    let shared = shared_for_session(session_dir);
    build_client_full(cfg, session_id, Some(session_dir), auth_json, None, shared)
}

/// [`build_client_for_session`] that borrows the session's shared transport handles instead of creating them.
///
/// This is what a session-scoped caller (the controller's turn engine, a test driving two turns in a row) uses:
/// the [`SessionShared`] is created once — [`crate::agent::Agent::open`] makes one per session — and every client
/// built from it shares the one call trace (the exclusive `calltrace.lock` is taken once, not per turn), the
/// WebSocket transport state, the Copilot adapter and the HTTP carrier.
pub fn build_client_for_session_shared(
    cfg: &Value,
    session_id: &str,
    session_dir: &Path,
    auth_json: Option<&Path>,
    shared: Arc<SessionShared>,
) -> Result<Arc<dyn ModelClient>, String> {
    build_client_full(cfg, session_id, Some(session_dir), auth_json, None, shared)
}

/// [`build_client`] with the `auth.json` to read a saved key from.
pub fn build_client_with_auth(
    cfg: &Value,
    session_id: &str,
    auth_json: Option<&Path>,
) -> Result<Arc<dyn ModelClient>, String> {
    build_client_with_copilot_home(cfg, session_id, auth_json, None)
}

/// [`build_client_with_auth`] with the Copilot home named by the caller.
///
/// The home is only where `copilot-status.json` lives (`$FREEHAND_HOME` upstream), so a caller that already knows it
/// passes it here instead of relying on the environment. Resolving from the path of `auth.json` keeps the existing
/// two call sites — the CLI and the web server — working unchanged.
pub fn build_client_with_copilot_home(
    cfg: &Value,
    session_id: &str,
    auth_json: Option<&Path>,
    copilot_home: Option<PathBuf>,
) -> Result<Arc<dyn ModelClient>, String> {
    build_client_full(
        cfg,
        session_id,
        None,
        auth_json,
        copilot_home,
        Arc::new(SessionShared::new()),
    )
}

/// Merge a routing-pool route's endpoint/model/key-variable choices into the call-time session config.
///
/// `None` leaves the config untouched (the plain client's exact old behaviour). A key absent from the override map
/// is removed, so a route with no `api_base` really falls back to the provider default rather than inheriting the
/// primary route's gateway URL.
fn merge_route_overrides(config: &mut Value, overrides: Option<&Value>) {
    let Some(overrides) = overrides else { return };
    let Some(map) = config.as_object_mut() else { return };
    for key in ["model", "api_base", "api_key_env", "auth"] {
        match overrides.get(key) {
            Some(value) => {
                map.insert(key.to_string(), value.clone());
            }
            None => {
                map.remove(key);
            }
        }
    }
}

/// One client; `overrides` is the full config of a routing-pool route when this client stands for that route.
fn build_single_client_with_overrides(
    cfg: &Value,
    session_id: &str,
    session_dir: Option<&Path>,
    auth_json: Option<&Path>,
    copilot_home: Option<PathBuf>,
    overrides: Option<Value>,
    shared: &Arc<SessionShared>,
) -> Result<Arc<dyn ModelClient>, String> {
    let name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES);
    let provider = Provider::get(Some(name))?;
    let api = provider.transcript_api();
    // With no server configured the description is used as it is, which is the same bytes the Python
    // `tool_specs` produces.
    let user = freehand_core::tools::current_user();
    let mut tools = tool_specs_with(&user, true);
    let mut tools_headless = tool_specs_with(&user, false);
    if crate::subtask::enabled() {
        tools.push(crate::subtask::tool_spec());
        tools_headless.push(crate::subtask::tool_spec());
    }
    let copilot_home = copilot_home.unwrap_or_else(|| resolve_copilot_home(auth_json));
    let plan = plan_signs(cfg, auth_json);
    // Every transport resource comes from the session's shared handles: the trace (opened once by `ensure_trace`,
    // because a second `Trace::new` on the same directory waits on the exclusive `calltrace.lock` for 3 s and then
    // fails — F16 / H1), the WebSocket state, the Copilot adapter, the steer queues and the HTTP carrier.
    shared.ensure_trace(session_id);
    Ok(Arc::new(SendClient {
        provider,
        api,
        overrides,
        session_id: session_id.to_string(),
        session_dir: session_dir.map(|path| path.to_path_buf()),
        tools,
        tools_headless,
        interactive: std::sync::atomic::AtomicBool::new(true),
        user_input: Mutex::new(None),
        http: shared.http_for(cfg),
        stored_key: stored_key(cfg, provider, auth_json),
        plan,
        auth_json: auth_json.map(|path| path.to_path_buf()),
        copilot: Arc::clone(&shared.copilot),
        copilot_home,
        ws: Arc::clone(&shared.ws),
        steers: shared.steers.clone(),
        delivered: Arc::clone(&shared.delivered),
        trace: Arc::clone(&shared.trace),
        request_ends: Arc::clone(&shared.request_ends),
        turn: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        last_ws: Arc::clone(&shared.last_ws),
        pending_fallback: Arc::clone(&shared.pending_fallback),
        last_wire: Arc::clone(&shared.last_wire),
        keepalive_off: Arc::clone(&shared.keepalive_off),
        _shared: Arc::clone(shared),
    }))
}

/// Build the session's model client. When the optional wrapper set `FREEHAND_EXTRAS_ROUTING` (a plan file), wrap
/// the plain client in the request-level failover client ([`crate::failover`]); otherwise this returns exactly the
/// plain single-provider client it always did.
fn build_client_full(
    cfg: &Value,
    session_id: &str,
    session_dir: Option<&Path>,
    auth_json: Option<&Path>,
    copilot_home: Option<PathBuf>,
    shared: Arc<SessionShared>,
) -> Result<Arc<dyn ModelClient>, String> {
    // Open the session's trace once and share it with every route client: in failover mode the old code created
    // the base client (taking calltrace.lock) and then one more Trace per route, each blocking 3 s and ending up
    // with no trace at all (F16). A trace that cannot be opened is logged and journaled, never dropped silently.
    shared.ensure_trace(session_id);
    let make = |route_cfg: &Value| {
        build_single_client_with_overrides(
            route_cfg,
            session_id,
            session_dir,
            auth_json,
            copilot_home.clone(),
            Some(route_cfg.clone()),
            &shared,
        )
    };
    if let Some(client) = crate::failover::wrap_from_env(cfg, make)? {
        return Ok(client);
    }
    build_single_client_with_overrides(cfg, session_id, session_dir, auth_json, copilot_home, None, &shared)
}

/// The home whose `copilot-status.json` keys the adapter identity: an explicit value, `$FREEHAND_HOME`, the directory
/// `auth.json` lives in, then `~/.freehand` (`auth.home()`, `auth.home`).
fn resolve_copilot_home(auth_json: Option<&Path>) -> PathBuf {
    if let Some(value) = std::env::var_os("FREEHAND_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    if let Some(parent) = auth_json
        .and_then(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        return parent.to_path_buf();
    }
    // `~/.freehand` without depending on `freehand-session`: same rule as `paths::home` (`HOME`, then `USERPROFILE`,
    // then `HOMEDRIVE`+`HOMEPATH`).
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = nonempty("HOME") {
        return PathBuf::from(home).join(".freehand");
    }
    if let Some(home) = nonempty("USERPROFILE") {
        return PathBuf::from(home).join(".freehand");
    }
    if let (Some(drive), Some(path)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
        let mut home = drive;
        home.push(path);
        return PathBuf::from(home).join(".freehand");
    }
    PathBuf::from(".freehand")
}

/// `plan_signs(cfg)` (`agent.plan_signs`) with the home's `auth.json` resolved: `agent.supports_persistent` asks the
/// same question, and the agent has no `auth.json` of its own to hand in.
pub(crate) fn plan_signs_for(cfg: &Value) -> bool {
    let auth_json = resolve_copilot_home(None).join("auth.json");
    plan_signs(cfg, Some(&auth_json))
}

/// `plan_signs(cfg)` (`agent.plan_signs`): only OpenAI's own responses address, only when no key is named, and only
/// when there is a ChatGPT sign-in.
fn plan_signs(cfg: &Value, auth_json: Option<&Path>) -> bool {
    let name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or(freehand_providers::RESPONSES);
    if name != freehand_providers::RESPONSES {
        return false;
    }
    let mode = CfgSettings::new(cfg).auth().unwrap_or("auto");
    if !matches!(mode, "auto" | "chatgpt") {
        return false;
    }
    let base = cfg
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| Provider::Responses.api_base());
    let own = Provider::Responses.api_base();
    if base.trim_end_matches('/') != own.trim_end_matches('/') {
        return false;
    }
    if mode == "chatgpt" {
        return true;
    }
    let env = cfg
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let default_env = Provider::Responses.api_key_env();
    if let Some(env) = env.filter(|env| *env != default_env) {
        if std::env::var_os(env).is_some_and(|value| !value.is_empty()) || saved_key(env, auth_json).is_some() {
            return false;
        }
    }
    auth_json.is_some_and(freehand_providers::chatgpt::has_login)
}

/// One key saved in `auth.json:api_keys[env]`, without the provider/key-env indirection.
fn saved_key(env: &str, auth_json: Option<&Path>) -> Option<String> {
    let text = std::fs::read_to_string(auth_json?).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let raw = value
        .get("api_keys")?
        .get(env)?
        .as_str()
        .filter(|key| !key.is_empty())?;
    // R3: a DPAPI-sealed value is unsealed here; legacy plain values come back unchanged.
    freehand_core::secrets::reveal(raw)
}

/// `auth.Store().api_keys()[api_key_env]` (`providers.Anthropic.api_key_env`), for the service this config names.
fn stored_key(cfg: &Value, provider: Provider, auth_json: Option<&Path>) -> Option<String> {
    let auth_json = auth_json?;
    let bytes = std::fs::read(auth_json).ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    let env = freehand_providers::send::key_env(cfg, provider)?;
    let raw = root
        .get("api_keys")
        .and_then(|keys| keys.get(env))
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())?;
    freehand_core::secrets::reveal(raw)
}

// ----------------------------------------------------------------------------------------------------------------------
// Credentials (`session.model_changes`)

/// `session.model_changes`: the exact sentence for a present Copilot runtime with no signed-in identity.
const NOT_SIGNED_IN_COPILOT: &str = "Not signed in with GitHub Copilot. Run `freehand login copilot`.";

/// Why a session with this config has nothing to sign its requests with, in the person's words.
///
/// `auth_json` is `~/.freehand/auth.json` (or the injected home's): this crate must not depend on
/// `freehand-session` just to name a path, and both callers already know where their home is.
///
/// `None` for any service but the two public ones: a gateway or a local server may need no key at all. The two
/// sign-ins are credentials too: a ChatGPT login when `auth` is `auto`/`chatgpt` on OpenAI's own address, and the
/// Google Cloud login when `auth == "google"` (`session.gateway`).
pub fn credentials_problem(cfg: &Map<String, Value>, auth_json: &Path) -> Option<String> {
    let name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let provider = Provider::get(Some(&name)).ok()?;
    // `session.credentials_problem`: Copilot's official-SDK sign-in is not an API key and not an endpoint, so its branch sits
    // before the auth-mode and base-address checks. `available()` false is the install sentence; a present runtime
    // that has never signed in is the exact `freehand login copilot` sentence.
    if provider == Provider::Copilot {
        if !freehand_core::copilot::available() {
            return Some(INSTALL.to_string());
        }
        let home = resolve_copilot_home(Some(auth_json));
        return if freehand_core::copilot::ready(&home) {
            None
        } else {
            Some(NOT_SIGNED_IN_COPILOT.to_string())
        };
    }
    let mode = cfg
        .get("auth")
        .and_then(Value::as_str)
        .filter(|mode| !mode.is_empty())
        .unwrap_or("auto")
        .to_string();
    // `session.credentials_problem`: the Google Cloud sign-in is the credential for the two Vertex services, checked before
    // the "no key needed" branch (a Vertex `openai-chat` service has no `api_key_env`, so the order matters).
    if mode == "google" {
        return freehand_providers::google::problem();
    }
    let cfg_value = Value::Object(cfg.clone());
    let env = freehand_providers::send::key_env(&cfg_value, provider).unwrap_or_default();
    if mode == "none" || name == freehand_providers::CHAT {
        return None;
    }
    let base = cfg
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|base| !base.is_empty())
        .unwrap_or(provider.api_base())
        .trim_end_matches('/')
        .to_string();
    if base != provider.api_base().trim_end_matches('/') {
        return None;
    }
    // `session.credentials_problem`: only OpenAI's own address gets the sign-in (`agent.plan_signs`), and a login is a
    // credential even when no API key exists.
    if provider == Provider::Responses
        && (mode == "auto" || mode == "chatgpt")
        && freehand_providers::chatgpt::has_login(auth_json)
    {
        return None;
    }
    if (mode == "auto" || mode == "api_key") && api_key(&env, auth_json).is_some() {
        return None;
    }
    if provider == Provider::Anthropic {
        return Some(format!(
            "No Anthropic API key. Save one with `freehand login anthropic`, or set {env}.\n\
             (Claude subscriptions cannot be used; Claude models need an API key.)"
        ));
    }
    if mode == "chatgpt" {
        return Some("Not signed in with ChatGPT. Run `freehand login`.".to_string());
    }
    Some(format!(
        "Not signed in. One of these sets Freehand up:\n\
         \x20 freehand login             sign in with ChatGPT (uses your Plus or Pro plan)\n\
         \x20 freehand login openai      save an OpenAI API key (or set {env})\n\
         \x20 freehand login anthropic   save an Anthropic API key and use Claude models"
    ))
}

/// `providers.api_key`: the environment first, then the key `auth.json` saved under that name.
fn api_key(env: &str, auth_json: &Path) -> Option<String> {
    if let Some(value) = std::env::var(env).ok().filter(|value| !value.is_empty()) {
        return Some(value);
    }
    let saved = std::fs::read_to_string(auth_json).ok()?;
    let value: Value = serde_json::from_str(&saved).ok()?;
    let raw = value
        .get("api_keys")?
        .get(env)?
        .as_str()
        .filter(|key| !key.is_empty())?;
    freehand_core::secrets::reveal(raw)
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::*;

    #[test]
    fn a_gateway_needs_no_key() {
        let mut cfg = Map::new();
        cfg.insert("api_base".into(), Value::String("http://127.0.0.1:9/v1".into()));
        assert_eq!(credentials_problem(&cfg, Path::new("missing.json")), None);
    }

    #[test]
    fn auth_none_needs_no_key() {
        let mut cfg = Map::new();
        cfg.insert("auth".into(), Value::String("none".into()));
        assert_eq!(credentials_problem(&cfg, Path::new("missing.json")), None);
    }

    #[test]
    fn a_chatgpt_login_is_a_credential_and_plan_signs() {
        let dir = std::env::temp_dir().join(format!("fh-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let auth = dir.join("auth.json");
        std::fs::write(
            &auth,
            serde_json::json!({
                "active": "acct",
                "accounts": {"acct": {
                    "access_token": "token", "refresh_token": "refresh",
                    "expires_at": 9_999_999_999.0, "plan_usage": true,
                }},
                "api_keys": {},
            })
            .to_string(),
        )
        .unwrap();
        let cfg = json!({
            "provider": "openai-responses",
            "api_base": "https://api.openai.com/v1",
            "auth": "auto",
            "model": "gpt-6.1-sol",
        });
        assert_eq!(credentials_problem(cfg.as_object().unwrap(), &auth), None);
        assert!(plan_signs(&cfg, Some(&auth)));
        // A named key of its own stops the sign-in from being used, as `agent.plan_signs` does.
        let mut named = cfg.as_object().unwrap().clone();
        named.insert("api_key_env".into(), json!("MY_KEY"));
        std::fs::write(&auth, json!({"active":"acct","accounts":{"acct":{"refresh_token":"r","plan_usage":true}},"api_keys":{"MY_KEY":"k"}}).to_string()).unwrap();
        assert!(!plan_signs(&Value::Object(named), Some(&auth)));
        // Explicit chatgpt auth does not override the endpoint rule: only OpenAI's official address gets the token.
        let mut custom = cfg.as_object().unwrap().clone();
        custom.insert("auth".into(), json!("chatgpt"));
        custom.insert("api_base".into(), json!("https://attacker.example/v1"));
        assert!(!plan_signs(&Value::Object(custom), Some(&auth)));
        let mut official = cfg.as_object().unwrap().clone();
        official.insert("auth".into(), json!("chatgpt"));
        assert!(plan_signs(&Value::Object(official), Some(&auth)));
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod override_tests {
    use super::*;

    #[test]
    fn route_overrides_replace_endpoint_model_and_key_variable_in_the_call_config() {
        let mut cfg = json!({
            "model": "m1", "api_base": "http://a.test/v1", "api_key_env": "A_KEY", "auth": "chatgpt", "other": 1
        });
        let route = json!({"model": "m2", "api_base": "http://b.test/v1", "auth": "api_key", "other": 99});
        merge_route_overrides(&mut cfg, Some(&route));
        assert_eq!(cfg["model"], "m2");
        assert_eq!(cfg["api_base"], "http://b.test/v1");
        assert_eq!(cfg["auth"], "api_key");
        assert!(
            cfg.get(freehand_core::keys::API_KEY_ENV).is_none(),
            "an absent route key removes the primary route's variable"
        );
        assert_eq!(
            cfg["other"], 1,
            "keys outside the route-controlled set are the session's"
        );
        let before = cfg.clone();
        merge_route_overrides(&mut cfg, None);
        assert_eq!(cfg, before, "the plain client's config is untouched");
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod credentials_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-auth-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("auth.json")
    }

    #[test]
    fn a_saved_key_is_read_from_auth_json() {
        let path = scratch("saved");
        std::fs::write(
            &path,
            br#"{"active":null,"accounts":{},"api_keys":{"OPENCODEGO_API_KEY":"oc_sk_test"}}"#,
        )
        .expect("auth.json");
        let cfg = json!({"provider": "openai-chat", "api_key_env": "OPENCODEGO_API_KEY"});
        let provider = Provider::get(Some("openai-chat")).expect("provider");
        assert_eq!(stored_key(&cfg, provider, Some(&path)).as_deref(), Some("oc_sk_test"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_config_names_the_variable_when_it_differs_from_the_service() {
        let path = scratch("named");
        std::fs::write(&path, br#"{"api_keys":{"MY_GATEWAY_KEY":"gw_sk"}}"#).expect("auth.json");
        let cfg = json!({"provider": "openai-chat", "api_key_env": "MY_GATEWAY_KEY"});
        let provider = Provider::get(Some("openai-chat")).expect("provider");
        assert_eq!(stored_key(&cfg, provider, Some(&path)).as_deref(), Some("gw_sk"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_or_empty_entry_is_not_a_key() {
        let path = scratch("empty");
        std::fs::write(&path, br#"{"api_keys":{"OPENCODEGO_API_KEY":""}}"#).expect("auth.json");
        let cfg = json!({"provider": "openai-chat", "api_key_env": "OPENCODEGO_API_KEY"});
        let provider = Provider::get(Some("openai-chat")).expect("provider");
        assert_eq!(
            stored_key(&cfg, provider, Some(&path)),
            None,
            "an empty value is not a credential"
        );
        assert_eq!(
            stored_key(&cfg, provider, None),
            None,
            "no auth.json means no stored key"
        );
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(
            stored_key(&cfg, provider, Some(&path)),
            None,
            "a missing file is not an error"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod copilot_tests {
    //! The Copilot branch of the real client: the absent-runtime failure, the settings rejection and the credentials
    //! words. There is no fake adapter in this repository; tests that need the real Copilot runtime print `SKIP`
    //! when the interpreter named by `FREEHAND_COPILOT_PYTHON` cannot import `copilot, freehand.copilot_bridge`.

    use super::*;
    use std::ffi::OsString;
    use std::sync::{Mutex, MutexGuard};

    use freehand_providers::copilot::INSTALL;

    /// Environment mutation and the process-wide `available()` cache are shared by every test in this binary.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "fh-agent-copilot-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&path).expect("create temporary directory");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    struct EnvGuard {
        key: String,
        previous: Option<OsString>,
    }

    impl EnvGuard {
        fn set(key: &str, value: &Path) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self {
                key: key.to_string(),
                previous,
            }
        }

        fn remove(key: &str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self {
                key: key.to_string(),
                previous,
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(value) => std::env::set_var(&self.key, value),
                None => std::env::remove_var(&self.key),
            }
        }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // The unavailable runtime branch (no Python required).

    #[tokio::test]
    async fn a_missing_copilot_runtime_is_the_install_sentence_and_a_400() {
        let _guard = serial();
        let temp = TempDir::new("absent");
        freehand_core::copilot::set_available_cache(Some(false));
        let _env = EnvGuard::remove(freehand_core::copilot::ENV_PYTHON);

        let cfg = json!({"provider": "copilot", "model": "auto", "prompt": "p"});
        // `session.credentials_problem` first: no adapter means the install sentence, before anything is sent.
        assert_eq!(
            credentials_problem(cfg.as_object().unwrap(), &temp.path().join("auth.json")).as_deref(),
            Some(INSTALL)
        );

        let client = build_client(&cfg, "session-1").expect("a Copilot client");
        let failure = match client.call(&[json!({"role": "user", "content": "hi"})], &cfg).await {
            Ok(reply) => panic!("an absent runtime cannot answer, got {:?}", reply.items),
            Err(failure) => failure,
        };
        // `providers.Copilot.send`: `Bridge.start` fails with `CopilotError(INSTALL)`, which becomes `400`/INSTALL.
        assert_eq!(failure.status, 400);
        assert_eq!(failure.body, INSTALL);
        assert_eq!(failure.layer, "request");
        assert!(
            !freehand_providers::retry::is_retryable(failure.status, failure.code.as_deref()),
            "missing runtime is not a retryable transport failure"
        );
        assert!(failure.message.starts_with("HTTP 400: "), "{}", failure.message);

        freehand_core::copilot::set_available_cache(None);
    }

    /// Upstream rejects the five unsupported settings before the adapter is touched (`providers.Anthropic.params`).
    #[tokio::test]
    async fn copilot_rejects_custom_settings_with_the_upstream_400() {
        let _guard = serial();
        let temp = TempDir::new("reject");
        freehand_core::copilot::set_available_cache(Some(false));
        let cfg = json!({
            "provider": "copilot",
            "model": "auto",
            "api_base": "https://example.com",
        });
        let client = build_client(&cfg, "session-1").expect("a Copilot client");
        let failure = match client.call(&[json!({"role": "user", "content": "hi"})], &cfg).await {
            Ok(reply) => panic!("a custom endpoint is rejected, got {:?}", reply.items),
            Err(failure) => failure,
        };
        assert_eq!(failure.status, 400);
        assert_eq!(failure.body, freehand_providers::copilot::REJECT);
        freehand_core::copilot::set_available_cache(None);
        drop(temp);
    }

    // -----------------------------------------------------------------------------------------------------------------
    // A whole turn through the injected fake adapter.

    // -----------------------------------------------------------------------------------------------------------------
    // `credentials_problem` (`session.credentials_problem`).

    #[test]
    fn copilot_credentials_follow_the_install_and_sign_in_state() {
        let _guard = serial();
        let temp = TempDir::new("credentials");
        let auth = temp.path().join("auth.json");
        let cfg = json!({"provider": "copilot"});
        let map = cfg.as_object().unwrap();

        // Not installed: the `INSTALL` sentence, not a sign-in one.
        freehand_core::copilot::set_available_cache(Some(false));
        assert_eq!(
            credentials_problem(map, &auth).as_deref(),
            Some(INSTALL),
            "no adapter is an install problem"
        );

        // Installed, nothing signed in: upstream's exact `freehand login copilot` sentence.
        freehand_core::copilot::set_available_cache(Some(true));
        let _home = EnvGuard::set("FREEHAND_HOME", temp.path());
        let _copilot_token = EnvGuard::remove("COPILOT_GITHUB_TOKEN");
        let _gh_token = EnvGuard::remove("GH_TOKEN");
        let _github_token = EnvGuard::remove("GITHUB_TOKEN");
        assert_eq!(
            credentials_problem(map, &auth).as_deref(),
            Some("Not signed in with GitHub Copilot. Run `freehand login copilot`.")
        );

        // A remembered sign-in (`copilot-status.json`) clears it.
        std::fs::write(
            temp.path().join(freehand_core::copilot::STATUS_FILE),
            br#"{"authenticated":true,"login":"octocat"}"#,
        )
        .expect("copilot-status.json");
        assert_eq!(credentials_problem(map, &auth), None);

        freehand_core::copilot::set_available_cache(None);
    }
}
