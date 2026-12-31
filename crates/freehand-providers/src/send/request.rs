//! Credential resolution, request bodies, URLs and headers for one provider call.

use serde_json::{json, Value};

use crate::anthropic;
use crate::chat;
use crate::error::ModelError;
use crate::provider::Provider;
use crate::{copilot, google, jsonpy, responses};
use freehand_core::keys as k;
use freehand_core::py::truthy as py_truthy;

use super::anthropic_reply::anthropic_usage;
use super::config::{SendConfig, ANTHROPIC_VERSION, CHAT_NEEDS_BASE, REDIRECT_ERROR};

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
pub(super) fn advance_request_ends(cfg: &SendConfig, messages: usize) {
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
        let model = crate::provider::deployment_for(config.get(k::MODEL), config.get(k::ACCOUNTS));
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

/// `_opencode_headers` (0.2.1): OpenCode routes each conversation by `x-opencode-session`.
fn add_opencode_session(cfg: &SendConfig, headers: &mut Vec<(String, String)>) -> Result<(), ModelError> {
    let host = chat::target(Some(&Value::String(cfg.api_base())), None).host;
    let opencode = host == "opencode.ai" || host.ends_with(".opencode.ai");
    let present = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("x-opencode-session"));
    if opencode && !present {
        if let Some(session) = cfg.session_id() {
            headers.push(("x-opencode-session".into(), normalize_or_error(session)?));
        }
    }
    Ok(())
}

/// The headers one request carries, in upstream's order. A missing Anthropic key is the upstream `401`.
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
            add_opencode_session(cfg, &mut headers)?;
        }
        Provider::Chat => {
            if let Some(key) = key.filter(|key| !key.is_empty()) {
                headers.push(("Authorization".into(), format!("Bearer {key}")));
            }
            // `_chat_target`'s hostname (`providers._chat_target`), reused rather than re-parsed here.
            let host = chat::target(Some(&Value::String(cfg.api_base())), None).host;
            if host.contains("openrouter.ai") {
                if let Some(session) = cfg.session_id() {
                    headers.push(("x-session-id".into(), normalize_or_error(session)?));
                }
            }
            add_opencode_session(cfg, &mut headers)?;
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
            add_opencode_session(cfg, &mut headers)?;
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
    cfg.config.get(k::PROMPT_CACHE_KEY).map(py_truthy).unwrap_or(true)
}
