//! The WebSocket branch of `send`: try the socket first when the session allows steering, else HTTPS.

use serde_json::{json, Map, Value};

use crate::error::ModelError;
use crate::jsonpy;
use crate::provider::Provider;
use freehand_core::keys as k;

use super::config::{emit_stream, SendConfig, SendReply, StreamObserver};
use super::http::HttpOnce;
use super::reply::reply_with_items;
use super::request::{google_auth, request_body, request_headers, request_key, request_url};
use super::stream::{send_with_observer, trace_request, trace_response};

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
pub(super) fn cancelled_request() -> ModelError {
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
        .or_else(|| cfg.config.get(k::MODEL).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .unwrap_or_default();
    let setting = match crate::ws::WsSetting::from_config(cfg.config.get(k::MID_TURN_STEERING).unwrap_or(&Value::Null))
    {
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
            // The socket reply is the same normalised response object the HTTPS readers return: `status` and the
            // four extras (`model`, `stop_reason`, `incomplete_details`, `refusal`) come from the final response,
            // never hard-coded `completed`, so `response.incomplete` reaches the turn's context-exhaustion check.
            let data = json!({
                "output": items.clone(),
                "usage": usage,
                "status": result.reply.status,
                "model": result.reply.model,
                "stop_reason": result.reply.stop_reason,
                "incomplete_details": result.reply.incomplete_details,
                "refusal": result.reply.refusal,
            });
            let reply = reply_with_items(items, &data);
            let mut fields = Map::new();
            fields.insert("output".to_string(), Value::Array(reply.items.clone()));
            fields.insert("usage".to_string(), reply.usage.clone());
            fields.insert("status".to_string(), Value::String(reply.status.clone()));
            trace_response(cfg, traced, true, fields);
            Ok(SendReply {
                steered: result.steered,
                ..reply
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
