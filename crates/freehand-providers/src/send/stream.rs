//! The call loop: one provider call, the incremental stream state, and the call trace.

use serde_json::{json, Map, Value};

use crate::error::ModelError;
use crate::provider::Provider;
use crate::{copilot, google, jsonpy};

use super::anthropic_reply::AnthropicStreamState;
use super::chat_stream::ChatStreamState;
use super::config::{emit_stream, SendConfig, SendReply, StreamObserver};
use super::http::HttpOnce;
use super::reply::{reply, PreparedReply, ResponsesStreamState};
use super::request::{
    advance_request_ends, anthropic_cache_points, body_streamed, google_auth, request_body, request_headers,
    request_key, request_url,
};

/// `providers.get(name).send(...)`: the whole call, including the stream and its assembly.
pub async fn send(
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    http: &dyn HttpOnce,
) -> Result<SendReply, ModelError> {
    send_with_observer(items, cfg, tools, http, None).await
}

/// Record a request in the session's call trace, returning its number (`calltrace.Trace.request`). A trace that cannot be
/// written is a diagnostic, not a failed turn: the call goes on without it.
pub(super) fn trace_request(cfg: &SendConfig, body: &Value, cache_points: Option<&[usize]>) -> Option<u64> {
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

pub(super) fn trace_response(cfg: &SendConfig, number: Option<u64>, ok: bool, fields: Map<String, Value>) {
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
        let used_ids = crate::chat_calls::chat_used_call_ids(items);
        let chat_state = std::sync::Arc::new(std::sync::Mutex::new(ChatStreamState::new(used_ids.clone())));
        let relay_state = std::sync::Arc::new(std::sync::Mutex::new(AnthropicStreamState::new()));
        let responses_state = std::sync::Arc::new(std::sync::Mutex::new(ResponsesStreamState::new()));
        // A frame that is not JSON cannot travel out of the callback; it is recorded here and raised before the reply
        // is assembled (X B18), instead of being skipped and surfacing later as "the stream ended early".
        let stream_error: std::sync::Arc<std::sync::Mutex<Option<ModelError>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        // Streamed replies are read frame by frame, so the interface draws each increment as it arrives; the reply
        // is also assembled incrementally in the same callback, so the raw body never has to be parsed a second time.
        let response = if incremental {
            let sink = observer.clone();
            let provider = cfg.provider;
            let chat_sink = chat_state.clone();
            let relay_sink = relay_state.clone();
            let responses_sink = responses_state.clone();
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
                let Some(data) = event.json() else {
                    if event.data.trim() == "[DONE]" {
                        if let Ok(mut state) = responses_sink.lock() {
                            state.stop();
                        }
                    }
                    return;
                };
                if let Ok(mut state) = responses_sink.lock() {
                    state.feed(&event, &data);
                }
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
                super::config::REDIRECT_ERROR.to_string()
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
        let mut prepared = None;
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
            // The same state the callback fed builds the reply; nothing parses the body again.
            prepared = Some(PreparedReply::Chat(std::mem::take(&mut *state).into_value()));
        } else if incremental {
            match cfg.provider {
                Provider::Responses => {
                    let state = std::mem::replace(
                        &mut *responses_state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
                        ResponsesStreamState::new(),
                    );
                    prepared = Some(PreparedReply::Responses(state));
                }
                Provider::Anthropic => {
                    let state = std::mem::replace(
                        &mut *relay_state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
                        AnthropicStreamState::new(),
                    );
                    prepared = Some(PreparedReply::Anthropic(state));
                }
                _ => {}
            }
        }
        let out = match reply(
            cfg.provider,
            &response,
            streamed,
            if incremental { None } else { observer.as_deref() },
            &used_ids,
            prepared,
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
