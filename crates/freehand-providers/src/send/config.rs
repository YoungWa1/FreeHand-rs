//! The send layer's public types: the call config, the normalised reply, and the stream observer.

pub(super) use super::SendReply;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::chat::py_truthy;
use crate::provider::Provider;
use freehand_core::py::py_str;

use freehand_core::keys as k;

/// The SDK's default `anthropic-version` (`anthropic_client`, `providers.anthropic_client`).
///
/// The Messages API rejects a request without it. Upstream never spells it: the SDK adds it on the wire, which is
/// why the value is only visible in a trace.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// `Chat` has no default base (`providers.Chat`), so a missing one is the upstream `400` and not a defaulted URL.
pub(super) const CHAT_NEEDS_BASE: &str = "openai-chat needs api_base, e.g. https://openrouter.ai/api/v1";

/// `providers._REDIRECT_ERROR` (0.1.6): a 3xx is never followed; the configured endpoint must be the final address.
pub(super) const REDIRECT_ERROR: &str = "The API returned a redirect. Configure the final API address instead.";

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
        match self.config.get(k::API_KEY_ENV) {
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
        } else if let Some(base) = self.config.get(k::API_BASE) {
            map.insert("api_base".to_string(), base.clone());
        }
        key_env(&Value::Object(map), self.provider)
    }
}

/// `agent._on_stream(kind, data)` (`agent.Agent._on_stream`) as a callback: the runtime hands one in and every streamed
/// increment the provider parses is reported through it.
///
/// `Send`/`Sync` because the call runs on a blocking thread of its own; a panic in the display must never stop the
/// agent (`agent.Agent._on_stream`), so [`emit_stream`] swallows it.
pub type StreamObserver = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// The internal config key that marks a compaction summary request (`compaction.SummaryRequest`): upstream runs
/// those on `compaction.Context`, whose `request_ends` is its own empty list, so they carry no explicit prompt-cache
/// breakpoints and never advance the session's history. Removed from the config before the body is built; it is never
/// sent over the wire.
pub const SUMMARY_REQUEST_KEY: &str = "__freehand_summary_request";

/// Report one streamed event, swallowing a display panic the way `Agent.observe` does (`agent.Agent.observe`).
pub(crate) fn emit_stream(observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>, kind: &str, data: Value) {
    if let Some(observer) = observer {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| observer(kind, data)));
    }
}
