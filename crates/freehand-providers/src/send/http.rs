//! The single HTTP call injected into the send layer, and the real `reqwest` implementation.

use std::pin::Pin;

use serde_json::{json, Value};

use crate::error::ModelError;
use crate::transport::Response;
use freehand_core::event_kind::EventKind;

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
            // A successful Server-Sent Events reply is assembled incrementally from the callback (the provider's
            // state lives in `send_with_observer`), so keeping the raw body as well would keep a second copy of the
            // whole reply in memory. Only its byte count is tracked, for the `MAX_BODY_BYTES` cap. Error replies and
            // a buffered JSON reply still need the body text.
            let content_type = reply_headers
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            let is_sse = content_type.contains("event-stream") || !content_type.contains("json");
            let keep_body = !status.is_success() || !is_sse;
            let mut all: Vec<u8> = Vec::new();
            let mut received = 0usize;
            // The same decoder the whole-body `iter_sse` is built on: framing, joining and the tail flush live in
            // `sse.rs`, so a chunk boundary cannot make the streaming path disagree with the buffered one.
            let mut decoder = crate::sse::Decoder::new();
            let mut terminal = false;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|error| match error {
                    // `agent.Agent._send_request`: once the headers arrived, a dropped body is a *stream* failure, not a
                    // connection failure — the connection layer retries without a limit, so reporting status 0 here
                    // would retry a half-consumed stream forever (and bill every attempt).
                    crate::transport::BodyError::Interrupted(message) => super::reply::interrupted(message),
                    crate::transport::BodyError::Failure { body, .. } => ModelError::new(200, body),
                })?;
                if received + chunk.len() > crate::transport::MAX_BODY_BYTES {
                    return Err(ModelError::new(
                        200,
                        format!(
                            "the streamed reply exceeded the {} byte limit",
                            crate::transport::MAX_BODY_BYTES
                        ),
                    ));
                }
                received += chunk.len();
                if keep_body {
                    all.extend_from_slice(&chunk);
                }
                // `providers.py` reads event by event: a complete frame is handed over before the next byte arrives.
                let pushed = decoder.push(&chunk);
                if decoder.overflow() {
                    return Err(ModelError::new(
                        200,
                        format!(
                            "the streamed reply exceeded the {} MiB event limit",
                            crate::sse::MAX_FRAME_BYTES / (1024 * 1024)
                        ),
                    ));
                }
                for event in pushed {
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
                body: if keep_body {
                    String::from_utf8_lossy(&all).into_owned()
                } else {
                    String::new()
                },
            })
        })
    }
}

/// Whether an SSE frame ends the reply (`response.completed`/`response.failed`/`response.incomplete`, a stream
/// `error` event, Anthropic `message_stop`, or Chat `[DONE]`) — F10. An `error` frame is terminal because the
/// providers' reply readers raise it as the stream failure; reading on would wait for the stall limit.
fn is_terminal_sse(event: &crate::sse::SseEvent) -> bool {
    if event.event.as_deref().is_some_and(EventKind::is_terminal_sse) {
        return true;
    }
    let data = event.data.trim();
    if data == "[DONE]" {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|value| value.get("type").and_then(|kind| kind.as_str()).map(str::to_string))
        .is_some_and(|kind| EventKind::is_terminal_sse(&kind))
}
