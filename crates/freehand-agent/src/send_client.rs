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

mod build;
mod credentials;
mod request;
mod shared;
#[cfg(test)]
mod tests;

pub(crate) use build::plan_signs_for;
use build::*;
pub use build::{
    build_client, build_client_for_session, build_client_for_session_shared, build_client_with_auth,
    build_client_with_copilot_home,
};
pub use credentials::credentials_problem;
pub use shared::{shared_for_session, SessionShared};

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
        self.request(items, None, cfg.clone(), None, None)
    }

    fn call_streaming<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.request(items, None, cfg.clone(), observer, None)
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
        self.request(items, None, cfg.clone(), observer, cancel)
    }

    fn call_streaming_cancellable_with_note<'a>(
        &'a self,
        items: &'a [Value],
        note: Option<Value>,
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.request(items, note, cfg.clone(), observer, cancel)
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

/// `_data_url(url)` for the Anthropic user shape: `data:<media>;base64,<data>`, media type kept as written.
fn data_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (media, data) = rest.split_once(";base64,")?;
    if media.is_empty() || data.is_empty() {
        return None;
    }
    Some((media, data))
}
