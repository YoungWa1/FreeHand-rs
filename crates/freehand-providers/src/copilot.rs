//! `providers.Copilot`: the official SDK, through the out-of-process adapter.
//!
//! Copilot is a provider without an HTTP request. Every call is one `call` line on the adapter's stdin and a series of
//! `{"event","data"}` lines plus one `{"result": …}` line on its stdout; the transport for that is
//! [`freehand_core::copilot`] (the port of `runtime/copilot.py`), and the adapter on the other side is the frozen
//! `freehand.copilot_bridge` protocol. This module is only the provider layer on top:
//!
//! * [`validate`] — the five settings upstream refuses before touching the SDK (a custom endpoint, a non-auto `auth`,
//!   a `gateway`, `request_extra`, `max_output_tokens`);
//! * [`request_body`] — the request object in upstream's key order, `model, prompt, items, tools, effort`;
//! * [`Copilot::send`] — one turn through the reused [`Bridge`], events relayed to the provider stream observer, and
//!   the adapter's `result` turned into the same normalised [`SendReply`] the Chat path produces;
//! * [`Copilot`]'s lifetime — one instance per session, so the child adapter is started once and killed by
//!   [`Copilot::close`] / `Drop`, exactly like upstream's one `Copilot` instance per `Agent`.
//!
//! What is deliberately *not* here: an SSE parser. The adapter already aggregated the SDK's stream into the
//! Responses-shaped events and one final `result`; upstream's `Copilot.send` forwards those events with `notify` and
//! returns the result verbatim, and so does this module. The event names are the adapter's own (already
//! `response.output_text.delta`, `response.reasoning_summary_part.added`, …), which is why they are relayed, not
//! translated. The reply is mapped by [`crate::send::reply_from_normalised`], the same helper the Chat path uses, so
//! there is no second copy of the "output/usage/status/extras" reading either.
//!
//! Deliberate differences from the Python original, each forced by the Rust process having no `sys.executable`:
//!
//! * `available()` is the core probe over `FREEHAND_COPILOT_PYTHON` (spec §7.2); this module never substitutes its own
//!   interpreter. When the probe is false the bridge raises `INSTALL`, which becomes the upstream `400`.
//! * `agent.sending(body, "items")`, `agent._last_transport = "copilot-sdk"` and `agent._resp = bridge` are `Agent`
//!   state, not provider state. The trace line is the agent's to write ([`crate::calltrace::Trace::request`]); this
//!   module publishes the constant [`TRANSPORT`] so the wiring cannot misspell it.
//! * A `check` hook is an optional argument, like `check=agent._check_cancel`, so the transport's cancellation point
//!   is preserved; it is not wired to anything until the agent layer passes one.

use freehand_core::keys as k;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use freehand_core::copilot::{Bridge, CopilotError};

use crate::chat::py_truthy;
use crate::error::ModelError;
use crate::provider::Provider;
use crate::send::{self, SendConfig, SendReply, StreamObserver};

/// The `INSTALL` sentence every "Copilot is not installed here" path prints. Re-exported so a caller does not have to
/// depend on `freehand-core` just to name the message.
pub use freehand_core::copilot::INSTALL;

/// `agent._last_transport` for this provider (`providers.Copilot`), for the call-trace frame the agent writes.
pub const TRANSPORT: &str = "copilot-sdk";

/// The `400` upstream raises for every setting the official SDK path cannot honour (`providers.Copilot`).
pub const REJECT: &str =
    "Copilot uses the official SDK sign-in; custom endpoints, authentication modes, request_extra \
                          and max_output_tokens are not supported.";

/// `cfg.get(k::GATEWAY) or (cfg.get(k::API_BASE) or self.api_base).rstrip("/") != self.api_base or cfg.get(k::AUTH) not in
/// (None, "auto") or cfg.get(k::REQUEST_EXTRA) or cfg.get(k::MAX_OUTPUT_TOKENS)` (`providers.get`).
///
/// This runs *before* the adapter is started, which is what makes the invalid-settings test pass without Python
/// installed: the answer is the same `400` on every machine.
pub fn validate(cfg: &SendConfig) -> Result<(), ModelError> {
    let config = cfg.effective_config();
    let reject = || ModelError::new(400, REJECT);

    if config.get(k::GATEWAY).is_some_and(py_truthy) {
        return Err(reject());
    }
    let base = match config.get(k::API_BASE) {
        Some(value) if py_truthy(value) => string_value(value),
        _ => Provider::Copilot.api_base().to_string(),
    };
    if base.trim_end_matches('/') != Provider::Copilot.api_base() {
        return Err(reject());
    }
    // Python's `cfg.get(k::AUTH) not in (None, "auto")`: a missing key and `null` are `None`; `"auto"` passes; any
    // other value — including the empty string — does not.
    match config.get(k::AUTH) {
        None | Some(Value::Null) => {}
        Some(Value::String(mode)) if mode == "auto" => {}
        Some(_) => return Err(reject()),
    }
    if config.get(k::REQUEST_EXTRA).is_some_and(py_truthy) {
        return Err(reject());
    }
    if config.get(k::MAX_OUTPUT_TOKENS).is_some_and(py_truthy) {
        return Err(reject());
    }
    Ok(())
}

/// The `call` request body, in upstream's key order (`providers.Anthropic.tools`):
/// `{"model": cfg["model"], "prompt": agent.prompt, "items": agent.items, "tools": agent.tools,
/// "effort": cfg.get(k::REASONING_EFFORT)}`.
///
/// `agent.prompt` and `agent.items` reach the runtime through `config.json` and the caller, as they do for the other
/// request builders; `effort` is always present, `null` when the session has none, because that is what
/// `cfg.get(k::REASONING_EFFORT)` serialises to. `preserve_order` is on in the workspace, so this order is also the
/// order the adapter reads back.
pub fn request_body(items: &[Value], cfg: &SendConfig, tools: &[Value]) -> Value {
    let config = cfg.effective_config();
    let mut body = Map::new();
    body.insert(
        "model".to_string(),
        config.get(k::MODEL).cloned().unwrap_or(Value::Null),
    );
    body.insert(
        "prompt".to_string(),
        config.get(k::PROMPT).cloned().unwrap_or(Value::Null),
    );
    body.insert("items".to_string(), Value::Array(items.to_vec()));
    body.insert("tools".to_string(), Value::Array(tools.to_vec()));
    body.insert(
        "effort".to_string(),
        config.get(k::REASONING_EFFORT).cloned().unwrap_or(Value::Null),
    );
    Value::Object(body)
}

/// `response_timeout(agent)` (`providers.response_timeout`): `max(0.001, stream_idle_timeout_ms / 1000)`, default 300 s.
///
/// The adapter resets the deadline after every stream event for `call` (core does the same), so this is an idle
/// timeout, not a wall clock on the whole turn.
pub fn response_timeout(cfg: &SendConfig) -> Duration {
    Duration::from_secs_f64(crate::transport::response_timeout(Some(&cfg.effective_config())))
}

/// `agent._on_stream(kind, data)` for the adapter's `{"event", "data"}` lines (`providers._StallWatch.lines`).
///
/// Upstream only forwards a message that carries an `event`, and uses `message.get("data") or {}`; a login notice or
/// any other protocol line is not a stream event. The event name is relayed verbatim — the adapter already emits the
/// Responses names the interface understands.
fn notify_events(message: &Value, observer: Option<&StreamObserver>) {
    let Some(event) = message.get("event").and_then(Value::as_str) else {
        return;
    };
    let data = match message.get("data") {
        Some(data) if py_truthy(data) => data.clone(),
        _ => json!({}),
    };
    send::emit_stream(observer.map(|observer| observer.as_ref()), event, data);
}

/// One session's Copilot provider: the reused adapter child and the home whose status file keys its identity.
///
/// Upstream holds one `Copilot` instance on the `Agent` and reuses `self.bridge` across turns; the child exits after
/// [`freehand_core::copilot::IDLE_SECONDS`] without a request and is restarted on the next one. [`Copilot::close`] and
/// `Drop` release it immediately, which is what `Agent` teardown does.
pub struct Copilot {
    home: PathBuf,
    bridge: Option<Bridge>,
}

impl Copilot {
    /// A provider whose adapter reads `home/copilot-status.json` to notice a fresh sign-in between turns.
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            bridge: None,
        }
    }

    /// Test-only: use an already configured [`Bridge`] (for example `Bridge::with_command_for_test` with the fake
    /// adapter) instead of spawning `FREEHAND_COPILOT_PYTHON`. Never use this in production: `Bridge::start`'s
    /// `available()` gate is what guarantees the configured interpreter can import the real adapter.
    #[doc(hidden)]
    pub fn with_bridge_for_test(home: impl Into<PathBuf>, bridge: Bridge) -> Self {
        Self {
            home: home.into(),
            bridge: Some(bridge),
        }
    }

    /// Is the adapter child alive? A diagnostic, the same question upstream's `bridge.process.poll()` answers.
    pub fn is_running(&mut self) -> bool {
        self.bridge.as_mut().map(Bridge::is_running).unwrap_or(false)
    }

    /// [`Copilot::send_checked`] without a cancellation hook.
    pub fn send(
        &mut self,
        items: &[Value],
        cfg: &SendConfig,
        tools: &[Value],
        observer: Option<&StreamObserver>,
    ) -> Result<SendReply, ModelError> {
        self.send_checked(items, cfg, tools, observer, None)
    }

    /// One `call` turn: validate, build the body, reuse/start the adapter, relay its events, return its result.
    ///
    /// `check` is upstream's `check=agent._check_cancel`: it runs once per transport poll and its error closes the
    /// adapter before it is returned. The reply is the adapter's `{"output", "usage", "status", "model", …}` object,
    /// mapped exactly like a Chat reply ([`send::reply_from_normalised`]).
    pub fn send_checked(
        &mut self,
        items: &[Value],
        cfg: &SendConfig,
        tools: &[Value],
        observer: Option<&StreamObserver>,
        check: Option<&mut dyn FnMut() -> Result<(), CopilotError>>,
    ) -> Result<SendReply, ModelError> {
        validate(cfg)?;
        let body = request_body(items, cfg, tools);
        let body = body
            .as_object()
            .cloned()
            .ok_or_else(|| ModelError::new(0, "the Copilot request body is not an object"))?;
        let timeout = response_timeout(cfg);
        let home = self.home.clone();
        let bridge = self.bridge.get_or_insert_with(|| Bridge::new(home));
        let mut notify = |message: &Value| notify_events(message, observer);
        let result = bridge.request(
            freehand_core::copilot::wire::CALL,
            Some(&body),
            timeout,
            Some(&mut notify),
            check,
        );
        match result {
            // `raise HTTPStatusError(exc.status, str(exc))` (`providers.HTTPStatusError`): the adapter's status becomes the
            // HTTP status and its message the body, byte for byte. `INSTALL` arrives this way when the interpreter
            // probe fails, and the fixed `not signed in` message when the SDK says so.
            Err(error) => Err(to_model_error(error)),
            Ok(result) => Ok(send::reply_from_normalised(&result)),
        }
    }

    /// Kill the adapter child, if any. Idempotent; the next [`Copilot::send`] starts a new one.
    pub fn close(&mut self) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.close();
        }
    }
}

impl Drop for Copilot {
    fn drop(&mut self) {
        self.close();
    }
}

/// One turn through a throw-away provider: the HTTP `send` layer's route for a Copilot config, and a convenience for
/// callers that do not keep a session-scoped [`Copilot`]. It gives up the adapter reuse, so the agent layer should
/// hold [`Copilot`] instead.
pub fn send_once(
    home: Option<&Path>,
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    observer: Option<&StreamObserver>,
) -> Result<SendReply, ModelError> {
    let home = home.map(Path::to_path_buf).unwrap_or_else(default_home);
    let mut copilot = Copilot::new(home);
    copilot.send(items, cfg, tools, observer)
}

/// Where the status-file identity is read from when the caller names no home. The file is only read, never created, so
/// a missing directory simply means "no identity", the same as upstream's `OSError -> None`.
fn default_home() -> PathBuf {
    std::env::temp_dir().join("freehand-copilot")
}

fn to_model_error(error: CopilotError) -> ModelError {
    ModelError::new(error.status, error.message)
}

/// `str(value)` for the string `api_base` comparison; containers have no `rstrip` upstream either, and a non-string
/// base is the same rejected setting.
fn string_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(value: Value) -> SendConfig {
        SendConfig::new(Provider::Copilot, value)
    }

    #[test]
    fn the_reject_message_is_upstreams_and_keeps_its_two_spaces() {
        // The Python source breaks the sentence across two string literals, so the joined text has one space after
        // "custom endpoints," and one before "and max_output_tokens".
        assert_eq!(
            REJECT,
            "Copilot uses the official SDK sign-in; custom endpoints, authentication modes, request_extra and \
             max_output_tokens are not supported."
        );
        assert_eq!(TRANSPORT, "copilot-sdk");
    }

    #[test]
    fn the_body_has_upstreams_five_keys_in_upstreams_order() {
        let items = vec![json!({"role": "user", "content": "hello"})];
        let tools = vec![json!({"name": "bash", "description": "d", "parameters": {}})];
        let cfg = config(json!({
            "model": "claude-sonnet-4",
            "prompt": "the system prompt",
            "reasoning_effort": "low",
        }));
        let body = request_body(&items, &cfg, &tools);
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["model", "prompt", "items", "tools", "effort"]);
        assert_eq!(body["model"], json!("claude-sonnet-4"));
        assert_eq!(body["prompt"], json!("the system prompt"));
        assert_eq!(body["items"], json!(items));
        assert_eq!(body["tools"], json!(tools));
        assert_eq!(body["effort"], json!("low"));
        // Python's `cfg.get(k::REASONING_EFFORT)` is `None`, which `json.dumps` writes as `null`.
        let no_effort = request_body(&[], &config(json!({"model": "m"})), &[]);
        assert_eq!(no_effort["effort"], Value::Null);
        assert_eq!(
            crate::jsonpy::dumps_ascii(&no_effort),
            "{\"model\": \"m\", \"prompt\": null, \"items\": [], \"tools\": [], \"effort\": null}"
        );
    }

    #[test]
    fn accepted_settings_are_exactly_upstreams_five_ways_out() {
        assert!(validate(&config(json!({}))).is_ok());
        assert!(validate(&config(json!({"api_base": "https://api.githubcopilot.com"}))).is_ok());
        // `.rstrip("/")` makes a trailing slash the same base.
        assert!(validate(&config(json!({"api_base": "https://api.githubcopilot.com/"}))).is_ok());
        // `auth` may be absent, null, or exactly "auto".
        assert!(validate(&config(json!({"auth": null}))).is_ok());
        assert!(validate(&config(json!({"auth": "auto"}))).is_ok());
        // A falsy gateway / request_extra / max_output_tokens is not a setting at all.
        assert!(validate(&config(
            json!({"gateway": null, "request_extra": {}, "max_output_tokens": 0})
        ))
        .is_ok());
    }

    #[test]
    fn every_rejected_setting_is_the_upstream_400_before_any_adapter_starts() {
        let cases = [
            json!({"api_base": "https://example.com"}),
            json!({"api_base": "https://api.githubcopilot.com/v1"}),
            json!({"auth": "none"}),
            json!({"auth": "chatgpt"}),
            json!({"auth": "api_key"}),
            json!({"auth": ""}),
            json!({"request_extra": {"model": "bad"}}),
            json!({"max_output_tokens": 1000}),
            json!({"gateway": {"api_base": "https://example.com"}}),
            // Any *truthy* gateway counts, not only an object.
            json!({"gateway": true}),
        ];
        for case in cases {
            let error = validate(&config(case.clone())).expect_err(&format!("rejects {case}"));
            assert_eq!(error.status(), 400, "{case}");
            assert_eq!(error.body(), REJECT, "{case}");
            assert_eq!(error.code(), None, "{case}");
        }
    }

    #[test]
    fn adapter_context_fields_reach_the_send_reply() {
        // 0.1.6: the bridge reports `_provider_context_window` / `_provider_context_tokens` on completed, incomplete
        // and refusal results; `send::reply_from_normalised` carries them for the agent layer.
        for shape in [
            json!({"output": {"role": "assistant", "content": "ok"}, "usage": {"input_tokens": 1}, "status": "completed"}),
            json!({"output": {"role": "assistant", "content": "ok"}, "usage": {"input_tokens": 1}, "status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}}),
            json!({"output": {}, "usage": {}, "status": "completed", "refusal": {"type": "content_filter"}}),
        ] {
            let mut result = shape.clone();
            result["_provider_context_window"] = json!(200000);
            result["_provider_context_tokens"] = json!(198000);
            let reply = crate::send::reply_from_normalised(&result);
            assert_eq!(reply.provider_context_window, Some(200000), "{shape}");
            assert_eq!(reply.provider_context_tokens, Some(198000), "{shape}");
        }
        // Absent measurements stay None.
        let plain = crate::send::reply_from_normalised(&json!({
            "output": {"role": "assistant", "content": "ok"}, "usage": {}, "status": "completed"
        }));
        assert_eq!(plain.provider_context_window, None);
        assert_eq!(plain.provider_context_tokens, None);
    }
}
