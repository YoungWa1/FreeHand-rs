//! One call over a real socket: gate, connect, drive the read loop, and fall back before the first event.

use std::fmt;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::error::{ModelError, StreamFailure};
use crate::jsonpy;
use crate::sse::SseEvent;
use freehand_core::event_kind::EventKind;

use super::conn::{ws_url, WsConn, WsEvent};
use super::reply::reply_from;
use super::steer::{SteerSend, SteerState};
use super::{Event, HttpTransport, Reply, Request, Transport, TransportState, Verdict, WsError, WsSetting};

/// Why a socket call failed, in the four shapes the caller acts on differently.
#[derive(Debug, Clone)]
pub enum SocketError {
    /// A status the HTTPS call would have failed with too: raise it, keep the WebSocket (`providers.Responses.body`).
    Status(ModelError),
    /// The stream failed after its first event: no fall back, no resend (`providers.Responses.body`).
    Stream(WsError),
    /// `response.failed` or `error` inside the stream: reconnectable, and carries its own retry advice.
    Failure(StreamFailure),
    /// The caller cancelled. The connection is already closed.
    Cancelled,
}

impl fmt::Display for SocketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SocketError::Status(error) => f.write_str(&error.display_message()),
            SocketError::Stream(error) => write!(f, "{error}"),
            SocketError::Failure(failure) => f.write_str(&failure.message),
            SocketError::Cancelled => f.write_str("the WebSocket call was cancelled"),
        }
    }
}

impl std::error::Error for SocketError {}

/// One call made over the socket, or repeated over HTTPS after falling back before its first event.
#[derive(Debug, Clone)]
pub struct SocketCallResult {
    pub transport: Transport,
    /// Every frame the socket produced, in order, non-steer ones only (they are what `relay` sees).
    pub events: Vec<SseEvent>,
    pub reply: Reply,
    /// The steered text that went into the transcript (`_steered`, `providers.Responses.send_ws.steer`).
    pub steered: Vec<String>,
    /// The log line and observation the fall back wrote, empty when the socket answered.
    pub fallback_events: Vec<Event>,
}

/// Make one model call over a real socket, and fall back to HTTPS only while the call has produced no event yet.
///
/// This is the async counterpart of [`TransportState::call`]: the same gates, the same `fallback` bookkeeping, but
/// the connection is real and cancellable. The HTTPS transport is still synchronous, so it is called inline; a
/// production caller would run it on a blocking pool.
pub async fn call_over_socket(
    state: &mut TransportState,
    setting: Option<WsSetting>,
    steerable: bool,
    request: &Request<'_>,
    cancel: &CancellationToken,
    http: &mut dyn HttpTransport,
    steer_source: &dyn Fn() -> Vec<String>,
) -> Result<SocketCallResult, SocketError> {
    if state.choose(setting, steerable) != Transport::WebSocket {
        let reply = http
            .post_stream(request.url, request.headers, request.body)
            .map_err(SocketError::Status)?;
        return Ok(SocketCallResult {
            transport: Transport::Http,
            events: Vec::new(),
            reply,
            steered: Vec::new(),
            fallback_events: Vec::new(),
        });
    }
    state.last_transport = Transport::WebSocket; // providers.Responses.send
    state.response_started = true; // providers.Responses.send
    let url = ws_url(request.url);
    let mut conn = match WsConn::connect_with_timeout(
        &url,
        request.headers,
        request.stall.min(std::time::Duration::from_secs(15)),
    )
    .await
    {
        Ok(conn) => conn,
        Err(error) => match error.verdict() {
            Verdict::Raise(model_error) => return Err(SocketError::Status(model_error)),
            Verdict::Fallback(detail) => {
                let fallback_events = state.fallback(&detail);
                let reply = http
                    .post_stream(request.url, request.headers, request.body)
                    .map_err(SocketError::Status)?;
                return Ok(SocketCallResult {
                    transport: Transport::Http,
                    events: Vec::new(),
                    reply,
                    steered: Vec::new(),
                    fallback_events,
                });
            }
        },
    };
    let mut events = Vec::new();
    let mut reply = Reply::default();
    let mut steered = Vec::new();
    let driven = drive(
        &mut conn,
        request.body,
        request.stall,
        cancel,
        &mut events,
        &mut reply,
        &mut steered,
        steer_source,
    )
    .await;
    conn.close().await;
    match driven {
        Ok(()) => Ok(SocketCallResult {
            transport: Transport::WebSocket,
            events,
            reply,
            steered,
            fallback_events: Vec::new(),
        }),
        Err(DriveError::Cancelled) => Err(SocketError::Cancelled),
        Err(DriveError::Failure(failure)) => Err(SocketError::Failure(failure)),
        Err(DriveError::Ws(error)) if events.is_empty() => match error.verdict() {
            Verdict::Raise(model_error) => Err(SocketError::Status(model_error)),
            Verdict::Fallback(detail) => {
                let fallback_events = state.fallback(&detail);
                let reply = http
                    .post_stream(request.url, request.headers, request.body)
                    .map_err(SocketError::Status)?;
                Ok(SocketCallResult {
                    transport: Transport::Http,
                    events,
                    reply,
                    steered,
                    fallback_events,
                })
            }
        },
        // The first event is out: the caller has seen a response, so this is a stream failure, not a transport
        // one. Retrying over HTTPS here would send the request twice.
        Err(DriveError::Ws(error)) => Err(SocketError::Stream(error)),
    }
}

enum DriveError {
    Ws(WsError),
    Failure(StreamFailure),
    Cancelled,
}

/// What [`try_call_over_socket`] decided: the socket answered, or the caller should use HTTPS.
#[allow(clippy::large_enum_variant)] // the Done reply carries the full response metadata; boxing it would churn every match arm
pub enum SocketAttempt {
    Done(SocketCallResult),
    /// The socket was not usable (gate, handshake refusal, or a connection that died before any event). The events
    /// are the log/observation lines the fall back recorded.
    UseHttp(Vec<Event>),
}

/// The async-only half of [`call_over_socket`]: it never calls HTTPS itself, so a caller whose HTTP path is async
/// (the production `reqwest` client) can fall back without a nested runtime. The gate, handshake, drive and fallback
/// bookkeeping are the same.
pub async fn try_call_over_socket(
    state: &mut TransportState,
    setting: Option<WsSetting>,
    steerable: bool,
    request: &Request<'_>,
    cancel: &CancellationToken,
    steer_source: &dyn Fn() -> Vec<String>,
) -> Result<SocketAttempt, SocketError> {
    if state.choose(setting, steerable) != Transport::WebSocket {
        return Ok(SocketAttempt::UseHttp(Vec::new()));
    }
    state.last_transport = Transport::WebSocket; // providers.Responses.send
    state.response_started = true; // providers.Responses.send
    let url = ws_url(request.url);
    let mut conn = match WsConn::connect_with_timeout(
        &url,
        request.headers,
        request.stall.min(std::time::Duration::from_secs(15)),
    )
    .await
    {
        Ok(conn) => conn,
        Err(error) => {
            return match error.verdict() {
                Verdict::Raise(model_error) => Err(SocketError::Status(model_error)),
                Verdict::Fallback(detail) => Ok(SocketAttempt::UseHttp(state.fallback(&detail))),
            }
        }
    };
    let mut events = Vec::new();
    let mut reply = Reply::default();
    let mut steered = Vec::new();
    let driven = drive(
        &mut conn,
        request.body,
        request.stall,
        cancel,
        &mut events,
        &mut reply,
        &mut steered,
        steer_source,
    )
    .await;
    conn.close().await;
    match driven {
        Ok(()) => Ok(SocketAttempt::Done(SocketCallResult {
            transport: Transport::WebSocket,
            events,
            reply,
            steered,
            fallback_events: Vec::new(),
        })),
        Err(DriveError::Cancelled) => Err(SocketError::Cancelled),
        Err(DriveError::Failure(failure)) => Err(SocketError::Failure(failure)),
        Err(DriveError::Ws(error)) if events.is_empty() => match error.verdict() {
            Verdict::Raise(model_error) => Err(SocketError::Status(model_error)),
            Verdict::Fallback(detail) => Ok(SocketAttempt::UseHttp(state.fallback(&detail))),
        },
        // The first event is out: the caller has seen a response, so this is a stream failure, not a transport one.
        Err(DriveError::Ws(error)) => Err(SocketError::Stream(error)),
    }
}

/// `send_ws`'s read loop (`providers.Responses.send_ws`), without the transcript bookkeeping the agent owns.
async fn drive(
    conn: &mut WsConn,
    body: &str,
    stall: std::time::Duration,
    cancel: &CancellationToken,
    events: &mut Vec<SseEvent>,
    reply: &mut Reply,
    steered: &mut Vec<String>,
    steer_source: &dyn Fn() -> Vec<String>,
) -> Result<(), DriveError> {
    let mut steer = SteerState::new();
    // `items = _ResponseItems()` (`providers.Responses.send_ws`, 0.2.0): one response's items, keyed by
    // `output_index`, so a repeated event replaces its item instead of adding a second copy.
    let mut items = crate::responses_stream::ResponseItems::new();
    // The response chain's output in order (F9): earlier continuations' items and the steered user messages
    // stay in the transcript; only the last response decides status and usage.
    let mut output: Vec<Value> = Vec::new();
    let mut last: Option<Value> = None;
    let mut streaming = true;
    conn.send_text(body).await.map_err(DriveError::Ws)?;
    loop {
        // Texts typed since the previous frame (`providers.Responses.send_ws.steer`): steer them into the live response. A steer
        // that fails to send is rolled back so the next `response.steer.failed` accounting stays aligned.
        if steer.is_open() {
            for text in steer_source() {
                if let SteerSend::Now { previous, text } = steer.steer(&text) {
                    if conn.send_steer(&previous, &text).await.is_err() {
                        steer.on_failed();
                    }
                }
            }
        }
        // `_StallWatch` around the read loop (`providers._StallWatch`): pings keep the socket alive without being a
        // reply, so a limit measured in reply data is what cuts a service that has stopped producing one.
        let event = match tokio::time::timeout(stall, conn.next_event_with(cancel)).await {
            Ok(result) => result.map_err(|error| match error {
                WsError::Cancelled => DriveError::Cancelled,
                other => DriveError::Ws(other),
            })?,
            Err(_) => {
                return Err(DriveError::Ws(WsError::Stalled {
                    limit_secs: stall.as_secs(),
                }))
            }
        };
        let sse = match event {
            WsEvent::Event(sse) => sse,
            WsEvent::Closed(reason) => return Err(DriveError::Ws(WsError::Closed(reason))),
        };
        let Some(data) = sse.json() else {
            // `read_event` only yields objects, so this is unreachable; kept so a future frame type cannot slip by.
            return Err(DriveError::Ws(WsError::Protocol(
                "a WebSocket frame was not JSON".to_string(),
            )));
        };
        let Some(object) = data.as_object() else {
            continue;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("").to_string();
        let mut ended = false;
        if kind == "response.steer.accepted" {
            steer.on_accepted();
        } else if kind == "response.steer.failed" {
            steer.on_failed();
        } else {
            events.push(sse);
            match EventKind::from_str(kind.as_str()) {
                Some(EventKind::ResponseCreated) => {
                    let id = object
                        .get("response")
                        .and_then(|response| response.get("id"))
                        .and_then(Value::as_str);
                    let created = steer.on_created(id);
                    // A continuation carries what was steered in: each accepted text is a user message in its place,
                    // and the earlier response items stay in the chain output (F9).
                    for text in &created.steered_in {
                        output.push(
                            serde_json::json!({"role": "user", "content": [{"type": "input_text", "text": text}]}),
                        );
                        steered.push(text.clone());
                    }
                    for send in created.to_send {
                        if let SteerSend::Now { previous, text } = send {
                            if conn.send_steer(&previous, &text).await.is_err() {
                                steer.on_failed();
                            }
                        }
                    }
                    items = crate::responses_stream::ResponseItems::new();
                    streaming = true;
                }
                Some(EventKind::ResponseOutputItemDone) => items.add(&data),
                Some(EventKind::ResponseCompleted | EventKind::ResponseIncomplete) => {
                    // `final = items.finish(d)`; `output.extend(final.get("output") or [])`.
                    let finished = items.finish(&data);
                    if let Some(chain) = finished.get("output").and_then(Value::as_array) {
                        output.extend(chain.iter().cloned());
                    }
                    let mut final_response = object.get("response").cloned().unwrap_or(Value::Null);
                    if let Some(map) = final_response.as_object_mut() {
                        map.insert("output".to_string(), Value::Array(output.clone()));
                    }
                    *reply = reply_from(Some(&final_response), &items);
                    last = Some(final_response);
                    streaming = false;
                    ended = true;
                }
                Some(EventKind::ResponseFailed) => {
                    let error = object
                        .get("response")
                        .and_then(|response| response.get("error"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let code = error.get("code").and_then(Value::as_str).map(str::to_string);
                    // `json.dumps({"error": err})` (`providers._StallWatch.error`), default separators.
                    let body = jsonpy::dumps_ascii(&serde_json::json!({ "error": error }));
                    return Err(DriveError::Failure(StreamFailure::new(code, body)));
                }
                Some(EventKind::Error) => {
                    let code = object
                        .get("code")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| {
                            object
                                .get("error")
                                .and_then(|error| error.get("code"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        });
                    return Err(DriveError::Failure(StreamFailure::new(
                        code,
                        jsonpy::dumps_ascii(&data),
                    )));
                }
                _ => {}
            }
        }
        if !streaming && (ended || kind.starts_with("response.steer.")) {
            let calls = last
                .as_ref()
                .and_then(|response| response.get("output"))
                .and_then(Value::as_array)
                .map(|output| {
                    output
                        .iter()
                        .any(|item| item.get("type").and_then(Value::as_str) == Some("function_call"))
                })
                .unwrap_or(false);
            if calls || !steer.has_work() {
                steer.close();
                break;
            }
        }
    }
    Ok(())
}
