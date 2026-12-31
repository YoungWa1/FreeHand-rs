//! The HTTP transport: one POST, the headers it carries, and the retries it makes.
//!
//! Upstream this is `providers._post` together with the request loop in
//! `agent.Agent._send_request`: urllib sends the JSON body, and the caller retries the
//! statuses that can clear up. The two are one module here because the headers, the wait and the decision are
//! facts about the same request — a caller should not have to rebuild the backoff to retry correctly.
//!
//! **This module is the request layer only.** It retries `>= 500` and a connection that never produced a status, and
//! nothing else — `agent.Agent._send_once` says `exc.status < 500` is final there. A 408, 409 or 429 is *not* retried here:
//! those are the call layer's, under a rule that also reads the service's code and `Retry-After`
//! (`agent.Agent._send_once`, [`crate::retry::is_retryable`]). The error this module returns keeps the reply's
//! `Retry-After` ([`ModelError::retry_after`]) so that upper layer can apply it; a module that retried both layers
//! would spend the request budget where upstream spends the stream budget.
//!
//! What this module does *not* do, on purpose:
//!
//! * it does not parse the stream. `post_stream` hands back the bytes; assembling them into a `Reply` is
//!   [`crate::responses_stream`]'s job, and turning an `error` event into a `StreamFailure` is the provider's
//!   ([`crate::retry::stream_failure_retryable`] is the decision that failure then gets);
//! * it does not look for an error inside a 200 body. That is `providers.check_json_reply` (L130-142), which needs
//!   the provider's own idea of a complete reply.
//!
//! The one asymmetry worth stating twice, because it is the thing a port gets wrong: a stream that stops early is
//! a `StreamInterrupted` and is **not** retried here (upstream only reconnects a lost response *before* the reply
//! started — `agent.StreamInterrupted`), while a `StreamFailure` — the service saying it failed, after the 200 — **is**
//! retried, subject to [`crate::retry::stream_failure_retryable`].

use freehand_core::keys as k;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{Stream, StreamExt};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE};
use reqwest::StatusCode;
use tokio::time::{Instant, Sleep};

use crate::error::{error_code, ModelError};
use crate::retry::{self, request_retryable};

/// The `User-Agent` every provider request carries — `agent.user_agent` (`agent.VERSION`), `f"freehand/{VERSION}"`.
///
/// The transport adds it when the caller did not, exactly like `_post`
/// (`providers._post`: `if not req.has_header("User-agent")`); the providers themselves no longer spell a
/// `User-Agent` (0.1.3 deleted the browser string and the `Accept` header), so this is the only source.
///
/// The version follows the *running code*, not the session metadata: `agent.Agent` says the metadata may still
/// name an older version after an upgrade. `env!("CARGO_PKG_VERSION")` is the workspace version, the same source as
/// `freehand_core::VERSION`.
pub const USER_AGENT: &str = concat!("freehand/", env!("CARGO_PKG_VERSION"));

/// `stream_idle_timeout_ms` default, in milliseconds — `providers.Anthropic.name`.
///
/// It bounds the connect and each read rather than the whole call: a stream that keeps sending events must not be
/// cut off at five minutes, but one that goes silent must be. The session can override it, which is what
/// [`response_timeout`] reads; this constant is only the value used when `config.json` says nothing.
pub const DEFAULT_TIMEOUT_MS: u64 = 300_000;

/// A connection carrying keep-alives gets four times the silent idle limit before it is treated as stalled.
/// `providers.KEEPALIVE_GRACE` (`providers.response_timeout`, 0.1.5).
pub const KEEPALIVE_GRACE: u32 = 4;

/// Seconds a stream may carry keep-alives without any reply data.
pub fn stall_timeout(config: Option<&serde_json::Value>) -> f64 {
    response_timeout(config) * f64::from(KEEPALIVE_GRACE)
}

/// Set for a `providers.USER_AGENT`-shaped header. Kept private so the only way to spell it is [`USER_AGENT`].
const USER_AGENT_NAME: &str = "user-agent";

/// A completed JSON reply: the status, the headers it came with, and its body as text.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    /// The body decoded as UTF-8 with replacement, the way upstream reads an error body (`providers._StallWatch.error`) and
    /// a JSON body (`providers._StallWatch.error`).
    pub body: String,
}

impl Response {
    /// The body parsed as JSON.
    ///
    /// A body that is not JSON stays an error rather than a panic: upstream lets `json.loads` raise, and
    /// `agent.call_model` turns that into `ModelError(200, "the API returned a response that could not be
    /// parsed ...")` (`agent.ModelError`).
    pub fn json(&self) -> Result<serde_json::Value, ModelError> {
        serde_json::from_str(&self.body).map_err(|err| {
            ModelError::new(
                200,
                format!("the API returned a response that could not be parsed ({err})"),
            )
        })
    }

    /// What the reply said to do if it is retried (`Retry-After`).
    pub fn retry_after(&self) -> Option<f64> {
        retry_after_of(&self.headers)
    }

    /// The service's own error code from the body, when it carries one.
    pub fn code(&self) -> Option<String> {
        error_code(&self.body)
    }
}

/// A body that failed after its headers arrived.
///
/// The two variants are the upstream split (`providers.Responses.body`), and they differ only in what may be done
/// next: an interrupted reply is thrown away and the call is made again in full, a failed one may be retried
/// after the service's own wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyError {
    /// The reply stopped before its last byte (`StreamInterrupted`). The bytes read so far are an incomplete
    /// reply, never a short one, so they are not kept: **not retried** by this module.
    Interrupted(String),
    /// The service reported a failure inside the stream (`StreamFailure`): **retried**, per
    /// [`crate::retry::stream_failure_retryable`].
    Failure { code: Option<String>, body: String },
}

impl BodyError {
    /// Whether another attempt is worth making, by the upstream rule for this variant.
    ///
    /// The stream itself carries no `Retry-After` (it would have been a header, and a `StreamFailure` arrives as
    /// an event), so the wait is the skeleton unless the provider read one from the reply headers and passes it to
    /// [`retry::stream_failure_retryable`] directly.
    pub fn is_retryable(&self) -> bool {
        match self {
            // A lost connection is a `StreamInterrupted`, which upstream turns into a retry at the call layer
            // (`agent.StreamInterrupted`). The transport cannot re-issue it itself: the caller owns the half-read
            // stream, so it decides.
            BodyError::Interrupted(_) => false,
            // The stream's own `error.retry_after_ms` lives in the body; without it a `server_overloaded` carrying a
            // wait was judged non-retryable here and retryable through `StreamFailure::is_retryable` (X B12).
            BodyError::Failure { code, body } => {
                crate::error::StreamFailure::new(code.clone(), body.clone()).is_retryable()
            }
        }
    }
}

impl std::fmt::Display for BodyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BodyError::Interrupted(message) => f.write_str(message),
            BodyError::Failure { code, body } => match code {
                Some(code) => write!(f, "{code}: {}", body.chars().take(2000).collect::<String>()),
                None => write!(f, "error: {}", body.chars().take(2000).collect::<String>()),
            },
        }
    }
}

impl std::error::Error for BodyError {}

impl From<BodyError> for ModelError {
    /// The provider's error, with the status the upstream `call_model` gives it: a `StreamFailure` carrying
    /// [`retry::USAGE_LIMIT_CODE`] is a 429, anything else is a 200 (`agent.USAGE_LIMIT_CODE`).
    fn from(err: BodyError) -> Self {
        match err {
            BodyError::Interrupted(message) => ModelError::new(200, message),
            BodyError::Failure { code, body } => {
                let status = if code.as_deref() == Some(retry::USAGE_LIMIT_CODE) {
                    429
                } else {
                    200
                };
                ModelError::new(status, body)
            }
        }
    }
}

/// How many attempts a call gets and how long it waits between them.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Retries after the first attempt: `request_max_retries`, 4 by default (`agent.DEFAULT_CONFIG`). A call therefore
    /// sends at most `max_retries + 1` requests.
    pub max_retries: u32,
    /// Scales the exponential skeleton. Tests shrink it to keep a five-attempt case in milliseconds; production
    /// leaves it at 1 so [`retry::delay_base`] is the real wait.
    pub scale: f64,
    /// Whether to spread each wait (upstream multiplies by a uniform `[0.9, 1.1]` — `text.rs:119-122`). Off makes
    /// a test's expected sequence exact.
    pub jitter: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 4,
            scale: 1.0,
            jitter: true,
        }
    }
}

impl RetryPolicy {
    /// The wait before retry number `attempt` (0-based): the service's `Retry-After` when it gave one, otherwise
    /// the exponential skeleton — `agent.retry_delay` (`exc.retry_after if ... is not None else retry_delay(attempt)`).
    pub fn wait(&self, attempt: u32, retry_after: Option<f64>) -> f64 {
        if let Some(seconds) = retry_after {
            if seconds.is_finite() {
                return seconds.clamp(0.0, retry::MAX_RETRY_AFTER_SECS);
            }
        }
        let base = retry::delay_base(attempt) * self.scale;
        if self.jitter {
            base * jitter_factor()
        } else {
            base
        }
    }
}

/// One recorded retry: which attempt, what it answered (0 for a connection that never got a status), and how long
/// the next one waited.
#[derive(Debug, Clone, PartialEq)]
pub struct RetryEvent {
    pub attempt: u32,
    pub status: u16,
    pub wait: f64,
}

/// The retries a call made, in order. Tests assert the sequence; the trace can log it.
#[derive(Debug, Clone, Default)]
pub struct RetryLog(std::sync::Arc<Mutex<Vec<RetryEvent>>>);

impl RetryLog {
    pub fn events(&self) -> Vec<RetryEvent> {
        self.0.lock().map(|events| events.clone()).unwrap_or_default()
    }

    /// Just the waits, which is the sequence a reconciliation test pins down.
    pub fn waits(&self) -> Vec<f64> {
        self.events().into_iter().map(|event| event.wait).collect()
    }

    fn record(&self, attempt: u32, status: u16, wait: f64) {
        if let Ok(mut events) = self.0.lock() {
            events.push(RetryEvent { attempt, status, wait });
        }
    }
}

/// POST a JSON body and read the whole reply, retrying what upstream retries.
///
/// `headers` are added to the two every request carries ([`USER_AGENT`], `Content-Type`); a caller's value for one
/// of those wins. There is no `Accept`: 0.1.3 deleted it from both provider header lists.
pub async fn post_json(
    url: &str,
    headers: &[(String, String)],
    body_bytes: impl Into<Vec<u8>>,
) -> Result<Response, ModelError> {
    post_json_with(url, headers, body_bytes, &RetryPolicy::default(), None).await
}

/// [`post_json`] with the retry policy and an optional log spelled out.
pub async fn post_json_with(
    url: &str,
    headers: &[(String, String)],
    body_bytes: impl Into<Vec<u8>>,
    policy: &RetryPolicy,
    log: Option<&RetryLog>,
) -> Result<Response, ModelError> {
    post_json_with_config(url, headers, body_bytes, policy, log, None).await
}

/// Hard cap for any reply body buffered in memory (X B3).
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Read a reply body chunk by chunk, refusing anything above [`MAX_BODY_BYTES`], and map transport errors the
/// same way the previews tags did: a timeout is its own sentence, a cut connection is "the connection was cut".
pub async fn read_body_capped(mut reply: reqwest::Response) -> Result<String, ModelError> {
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        match reply.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > MAX_BODY_BYTES {
                    return Err(ModelError::new(
                        0,
                        format!("the reply body exceeded the {MAX_BODY_BYTES} byte limit"),
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(error) => {
                return Err(if error.is_timeout() {
                    ModelError::new(0, "the reply did not finish arriving before the request timed out")
                } else {
                    ModelError::new(
                        0,
                        format!("the connection was cut before the reply was finished: {error}"),
                    )
                });
            }
        }
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// [`post_json_with`] with `config.json` in hand, so the read timeout is
/// [`response_timeout`]'s `stream_idle_timeout_ms` rather than the default.
pub async fn post_json_with_config(
    url: &str,
    headers: &[(String, String)],
    body_bytes: impl Into<Vec<u8>>,
    policy: &RetryPolicy,
    log: Option<&RetryLog>,
    config: Option<&serde_json::Value>,
) -> Result<Response, ModelError> {
    let (status, reply_headers, reply) = open(url, headers, body_bytes.into(), policy, log, config).await?;
    // `providers.Chat.normalize_parts.part`: reading the body is part of the request, and a truncated read raises instead of looking
    // like an empty reply. Swallowing it here reported "the service answered something unparseable" and then retried
    // a perfectly good status five times.
    let body = read_body_capped(reply).await?;
    Ok(Response {
        status,
        headers: reply_headers,
        body,
    })
}

/// POST a JSON body and hand back the reply's status, headers and body bytes as they arrive.
///
/// The stream yields the bytes; a read error is a [`BodyError::Interrupted`], because the reply had already
/// started. Such a stream is not re-issued here: the caller owns it, and only it knows how much of the reply was
/// already consumed.
pub async fn post_stream(
    url: &str,
    headers: &[(String, String)],
    body_bytes: impl Into<Vec<u8>>,
) -> Result<
    (
        StatusCode,
        HeaderMap,
        impl Stream<Item = Result<Vec<u8>, BodyError>> + Send,
    ),
    ModelError,
> {
    post_stream_with(url, headers, body_bytes, &RetryPolicy::default(), None).await
}

/// [`post_stream`] with the retry policy and an optional log spelled out.
pub async fn post_stream_with(
    url: &str,
    headers: &[(String, String)],
    body_bytes: impl Into<Vec<u8>>,
    policy: &RetryPolicy,
    log: Option<&RetryLog>,
) -> Result<
    (
        StatusCode,
        HeaderMap,
        impl Stream<Item = Result<Vec<u8>, BodyError>> + Send,
    ),
    ModelError,
> {
    post_stream_with_config(url, headers, body_bytes, policy, log, None).await
}

/// [`post_stream_with`] with `config.json` in hand, for the same reason [`post_json_with_config`] takes it: the idle
/// timeout is the session's, not a constant.
pub async fn post_stream_with_config(
    url: &str,
    headers: &[(String, String)],
    body_bytes: impl Into<Vec<u8>>,
    policy: &RetryPolicy,
    log: Option<&RetryLog>,
    config: Option<&serde_json::Value>,
) -> Result<
    (
        StatusCode,
        HeaderMap,
        impl Stream<Item = Result<Vec<u8>, BodyError>> + Send,
    ),
    ModelError,
> {
    let (status, reply_headers, reply) = open(url, headers, body_bytes.into(), policy, log, config).await?;
    let stream = reply.bytes_stream().map(|chunk| {
        chunk.map(|bytes| bytes.to_vec()).map_err(|error| {
            let message = if error.is_timeout() {
                format!("ReadTimeout: {error}")
            } else {
                "the connection was cut before the reply was finished".to_string()
            };
            BodyError::Interrupted(message)
        })
    });
    let limit = Duration::from_secs_f64(stall_timeout(config));
    let stream = StallStream::new(Box::pin(stream), limit);
    Ok((status, reply_headers, stream))
}

/// The byte stream with the reply-data stall limit applied after the response headers arrive.
///
/// Reqwest's read timeout is reset by every byte, including SSE comments and ping events. That timeout therefore
/// cannot distinguish a live connection from one that sends only keep-alives. This wrapper resets its own deadline
/// only for a complete `data:` line that is not a ping/keepalive object, matching `_StallWatch`
/// (`providers._StallWatch`, 0.1.5). The bytes themselves pass through unchanged.
struct StallStream {
    inner: Pin<Box<dyn Stream<Item = Result<Vec<u8>, BodyError>> + Send>>,
    deadline: Pin<Box<Sleep>>,
    limit: Duration,
    observed: Vec<u8>,
    fired: bool,
}

impl StallStream {
    fn new(inner: Pin<Box<dyn Stream<Item = Result<Vec<u8>, BodyError>> + Send>>, limit: Duration) -> Self {
        Self {
            inner,
            deadline: Box::pin(tokio::time::sleep(limit)),
            limit,
            observed: Vec::new(),
            fired: false,
        }
    }

    fn note_reply_data(&mut self, chunk: &[u8]) {
        // `observed` never holds a newline between calls: every complete line is drained below. A single
        // unterminated line larger than the SSE frame limit can never be a keep-alive line (the decoder rejects
        // that frame on its own); treat it as reply data, reset the stall deadline and drop the buffer so an
        // endless no-newline chunk cannot grow it without bound. The cap is the SSE frame cap so the two
        // limits stay one constant.
        if self.observed.len() + chunk.len() > crate::sse::MAX_FRAME_BYTES {
            self.observed.clear();
            self.deadline.as_mut().reset(Instant::now() + self.limit);
            return;
        }
        self.observed.extend_from_slice(chunk);
        let Some(end) = self.observed.iter().rposition(|byte| *byte == b'\n') else {
            return;
        };
        let complete: Vec<u8> = self.observed.drain(..=end).collect();
        let text = String::from_utf8_lossy(&complete);
        let reply_data = text.lines().any(|raw| {
            let line = raw.trim_end_matches('\r');
            let Some(payload) = line.strip_prefix("data:") else {
                return false;
            };
            let payload = payload.trim();
            if payload.is_empty() {
                return false;
            }
            !matches!(
                serde_json::from_str::<serde_json::Value>(payload),
                Ok(value) if matches!(value.get("type").and_then(|v| v.as_str()), Some("ping" | "keepalive"))
            )
        });
        if reply_data {
            self.deadline.as_mut().reset(Instant::now() + self.limit);
        }
    }
}

impl Stream for StallStream {
    type Item = Result<Vec<u8>, BodyError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.fired {
            return Poll::Ready(None);
        }
        match self.deadline.as_mut().poll(cx) {
            Poll::Ready(()) => {
                self.fired = true;
                let seconds = self.limit.as_secs_f64();
                return Poll::Ready(Some(Err(BodyError::Interrupted(format!(
                    "the service did not answer in time (only keep-alives and no reply data for {seconds} s)"
                )))));
            }
            Poll::Pending => {}
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                self.note_reply_data(&chunk);
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(error))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Send the request, retrying a connection failure or a retryable status, and return the 2xx reply untouched.
///
/// Everything below follows `agent.Agent._send_request`: at most `max_retries + 1`
/// requests, a `Retry-After` when the reply carried one, the exponential skeleton otherwise, and the original
/// failure returned as-is once the attempts are spent.
///
/// Only `>= 500` is retried here ([`request_retryable`]); 408/409/429 are the call layer's business, exactly as
/// `agent.ModelError` has it. The failure that ends the loop carries the reply's `Retry-After`
/// ([`ModelError::retry_after`]), which is the value the call layer then decides on.
async fn open(
    url: &str,
    headers: &[(String, String)],
    body: Vec<u8>,
    policy: &RetryPolicy,
    log: Option<&RetryLog>,
    config: Option<&serde_json::Value>,
) -> Result<(StatusCode, HeaderMap, reqwest::Response), ModelError> {
    let prepared = build_headers(headers)?;
    let timeout = Duration::from_secs_f64(response_timeout(config));
    let local_address = local_refused_address(url);
    let mut attempt = 0u32;

    loop {
        match send(url, prepared.clone(), body.clone(), timeout).await {
            Ok(reply) => {
                let status = reply.status();
                let reply_headers = reply.headers().clone();
                if status.is_success() {
                    return Ok((status, reply_headers, reply));
                }
                // The header must be read before the body is consumed with the reply.
                let retry_after = retry_after_of(&reply_headers);
                let text = match read_body_capped(reply).await {
                    Ok(text) => text,
                    Err(error) => format!("[the error body could not be read: {}]", error.body()),
                };
                let code = error_code(&text);
                let status_code = status.as_u16();
                if attempt >= policy.max_retries || !request_retryable(status_code, code.as_deref()) {
                    return Err(ModelError::new(status_code, text).with_retry_after(retry_after));
                }
                let wait = policy.wait(attempt, retry_after);
                retry_in(log, attempt, status_code, wait).await;
            }
            Err(err) => {
                // A certificate verification or TLS-client configuration failure is final immediately upstream:
                // SSLCertVerificationError raises ModelError(0, ...) without retrying (F18). A local TLS setup
                // error carries the same terminal code so a broken environment fails fast instead of retrying.
                if err.code() == Some(SSL_CERT_CODE) {
                    return Err(err);
                }
                // `agent.Agent.start`: an address on this machine that refuses is tried three times, then
                // answered with the sentence that says what to start. Waiting forever cannot start a server.
                let refused_here = local_address && err.body().starts_with("the connection was refused");
                if refused_here {
                    if attempt >= LOCAL_REFUSED_TRIES - 1 {
                        // A marker, not an English substring: the retry layer must not depend on the transport's wording.
                        return Err(ModelError::new(0, local_refused_message(url))
                            .with_code(Some(LOCAL_REFUSED_CODE.to_string())));
                    }
                    // The local-refused budget is independent of `max_retries`: the production `ReqwestHttp` passes
                    // `max_retries: 0` (the call layer owns retries), and a refused local address must still get its
                    // three attempts and the dedicated final marker before the unbounded connection layer sees it.
                } else if attempt >= policy.max_retries {
                    // A connection that never produced a status is retried too (`agent.Agent._send_once`); upstream
                    // spends its request retries on it as well, which is why it shares this loop.
                    return Err(err);
                }
                let wait = policy.wait(attempt, None);
                retry_in(log, attempt, 0, wait).await;
            }
        }
        attempt += 1;
    }
}

async fn send(
    url: &str,
    headers: HeaderMap,
    body: Vec<u8>,
    timeout: Duration,
) -> Result<reqwest::Response, ModelError> {
    client(timeout)?
        .post(url)
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|err| {
            // Transport failures carry a code the retry layer can act on (F18/F7): TLS certificate failures are
            // terminal, timeouts use the bounded stream budget, and everything else is a lost connection.
            let code = if is_certificate_error(&err) {
                Some(SSL_CERT_CODE)
            } else if err.is_timeout() {
                Some("timeout")
            } else {
                None
            };
            ModelError::transport(connection_message(&err)).with_code(code.map(str::to_string))
        })
}

/// The terminal code the call layer treats as a TLS failure (`agent.turn`: `ssl_cert` is not retried). Used both
/// for a peer certificate that did not verify and for a local TLS client that could not be configured.
const SSL_CERT_CODE: &str = "ssl_cert";

/// Whether the error or one of its causes is rustls reporting a certificate that failed verification.
///
/// Checked on the typed error chain first: reqwest error strings carry the full URL, so a URL path that happens
/// to contain the word "certificate" must never decide the terminal `ssl_cert` verdict.
fn is_certificate_source(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cause) = source {
        if let Some(tls) = cause.downcast_ref::<rustls::Error>() {
            return matches!(tls, rustls::Error::InvalidCertificate(_));
        }
        // `io::Error::source` skips the custom payload itself; hyper-rustls wraps a `rustls::Error` in an
        // `io::Error`, so inspect the payload too.
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            if let Some(inner) = io.get_ref() {
                if let Some(tls) = inner.downcast_ref::<rustls::Error>() {
                    return matches!(tls, rustls::Error::InvalidCertificate(_));
                }
            }
        }
        source = cause.source();
    }
    false
}

/// Error text with the request URL and its host replaced, so neither can match the certificate keywords.
fn error_text_without_url(text: &str, url: Option<&str>) -> String {
    let Some(url) = url.filter(|url| !url.is_empty()) else {
        return text.to_string();
    };
    let without_url = text.replace(url, "<url>");
    match url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
    {
        Some(host) if !host.is_empty() => without_url.replace(&host, "<host>"),
        _ => without_url,
    }
}

/// Whether reqwest failed because the peer certificate did not verify.
fn is_certificate_error(err: &reqwest::Error) -> bool {
    if is_certificate_source(err) {
        return true;
    }
    let url = err.url().map(|url| url.as_str());
    let mut text = error_text_without_url(&err.to_string(), url).to_lowercase();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        text.push(' ');
        text.push_str(&error_text_without_url(&cause.to_string(), url).to_lowercase());
        source = cause.source();
    }
    text.contains("certificate")
        || text.contains("unknown issuer")
        || text.contains("certvalidity")
        || text.contains("certnotvalid")
        || text.contains("invalid peer")
}

/// The two headers every provider request carries (`providers._post`, `providers._post`, plus `_post`'s UA at
/// `providers._post`), then the caller's. 0.1.3 deleted `Accept` from the provider header lists, so it is not
/// inserted here either.
fn build_headers(extra: &[(String, String)]) -> Result<HeaderMap, ModelError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        HeaderName::from_static(USER_AGENT_NAME),
        HeaderValue::from_static(USER_AGENT),
    );
    for (name, value) in extra {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|err| ModelError::new(0, format!("invalid header name {name:?}: {err}")))?;
        let header_value = HeaderValue::from_str(value)
            .map_err(|err| ModelError::new(0, format!("invalid value for header {name:?}: {err}")))?;
        headers.insert(header_name, header_value);
    }
    Ok(headers)
}

/// `Retry-After` from a reply's headers, in seconds.
pub fn retry_after_of(headers: &HeaderMap) -> Option<f64> {
    let pairs: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), value.to_string()))
        })
        .collect();
    retry::retry_after(&pairs)
}

/// Record the wait, then wait. Kept in one place so a retry can never be logged without being slept (or the
/// reverse), which would make the log a fiction in exactly the tests that read it.
async fn retry_in(log: Option<&RetryLog>, attempt: u32, status: u16, wait: f64) {
    if let Some(log) = log {
        log.record(attempt, status, wait);
    }
    let wait = wait.clamp(0.0, retry::MAX_RETRY_AFTER_SECS);
    if wait > 0.0 {
        let delay =
            Duration::try_from_secs_f64(wait).unwrap_or(Duration::from_secs(retry::MAX_RETRY_AFTER_SECS as u64));
        tokio::time::sleep(delay).await;
    }
}

/// `providers.response_timeout`, in seconds.
///
/// `max(0.001, float(300000 if value is None else value) / 1000)`: the session's `stream_idle_timeout_ms`, the
/// 5-minute constant when the setting is absent, and never below a millisecond. The floor is not cosmetic — a
/// timeout of `0` would otherwise make every request fail instantly, and upstream guards it the same way.
///
/// A value Python's `float()` would reject (an object, a non-numeric string) is treated like the absent setting: a
/// model call should not fail because a config file holds a wrong type where the runtime reads a timeout.
///
/// **Recorded deviation (R7-15, X B1):** upstream only applies `max(0.001, …)` and has no upper bound. This port
/// additionally clamps to [`MAX_RESPONSE_TIMEOUT_SECS`] (3600 s) so a mistyped or hostile setting cannot create a
/// practically unbounded connect/read timeout. The cap is intentional, registered for `docs/18`, and pinned by
/// tests; re-check it when tracking a new upstream release.
pub fn response_timeout(config: Option<&serde_json::Value>) -> f64 {
    let millis = config
        .and_then(|cfg| cfg.get(k::STREAM_IDLE_TIMEOUT_MS))
        .map(py_float)
        .unwrap_or(Some(DEFAULT_TIMEOUT_MS as f64));
    let seconds = millis.unwrap_or(DEFAULT_TIMEOUT_MS as f64) / 1000.0;
    if seconds.is_finite() {
        seconds.clamp(0.001, MAX_RESPONSE_TIMEOUT_SECS)
    } else {
        DEFAULT_TIMEOUT_MS as f64 / 1000.0
    }
}

/// Upper bound on `stream_idle_timeout_ms` in seconds (3600 s), a deliberate local hardening that upstream does
/// not have (R7-15); see [`response_timeout`].
pub const MAX_RESPONSE_TIMEOUT_SECS: f64 = 3600.0;

/// `float(x)`: numbers are themselves, strings parse, booleans are 1/0, anything else is `None`.
///
/// `None` covers both "no value" and "Python would raise `TypeError`"; [`response_timeout`] falls back to the
/// default for both instead of failing the call.
fn py_float(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(_) => freehand_core::jsonnum::as_f64(value),
        serde_json::Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        serde_json::Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// The client for one read timeout, cached per (timeout, TLS-root environment) pair (X B9, R7-12).
///
/// A `reqwest::Client` is a connection pool: rebuilding it for every call throws away keep-alive and repeats the
/// TLS setup. Previously only the default timeout was cached, so any `stream_idle_timeout_ms` customisation paid
/// that cost on every model call. The `SSL_CERT_FILE`/`SSL_CERT_DIR` signature is part of the key so a changed
/// root environment never reuses a client built against the old roots. The table is small and bounded (32 entries).
///
/// Building the client is fallible (R7-13): a TLS setup failure is returned to the caller as a terminal
/// [`SSL_CERT_CODE`] error and never falls back to a default `reqwest::Client`.
fn client(timeout: Duration) -> Result<reqwest::Client, ModelError> {
    static CLIENTS: OnceLock<Mutex<std::collections::HashMap<(u64, String), reqwest::Client>>> = OnceLock::new();
    let key = (timeout.as_millis() as u64, crate::ws_tls::env_signature());
    let cache = CLIENTS.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(client) = guard.get(&key) {
            return Ok(client.clone());
        }
    }
    let client = build_client(timeout)?;
    let mut guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.len() >= 32 {
        guard.clear();
    }
    guard.insert(key, client.clone());
    Ok(client)
}

/// The builder invariants every transport client must keep: TLS 1.2+, the connect/read timeout and no redirects
/// (`Policy::none()`; a 3xx is reported, never followed with the request's credentials).
fn client_builder(timeout: Duration) -> reqwest::ClientBuilder {
    // **Known deviation (U-7):** `reqwest::ClientBuilder::new` seeds `Accept: */*` into its default headers
    // (`reqwest/src/async_impl/client.rs`: `headers.insert(ACCEPT, "*/*")`), and its public API only *merges*
    // default headers — there is no way to remove the seeded one. 0.1.3's urllib request carries no `Accept`
    // (the providers deleted theirs and `_post` adds only a `User-Agent`), so the wire still has one extra
    // header that this port cannot suppress without replacing the HTTP stack. Everything else about the header
    // set matches upstream; `tests/replay.rs` records the artifact as transport-owned.
    reqwest::Client::builder()
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .connect_timeout(timeout)
        .read_timeout(timeout)
        // 0.1.6: only the configured endpoint may receive the API request and its headers; a 3xx is reported.
        .redirect(reqwest::redirect::Policy::none())
}

fn build_client(timeout: Duration) -> Result<reqwest::Client, ModelError> {
    let roots = crate::ws_tls::load_extra_roots().map_err(tls_config_error)?;
    build_client_with_roots(timeout, &roots)
}

/// [`build_client`] with the extra roots passed in, so the negative test can exercise a build failure without
/// touching the process environment.
fn build_client_with_roots(
    timeout: Duration,
    roots: &[rustls::pki_types::CertificateDer<'static>],
) -> Result<reqwest::Client, ModelError> {
    let mut builder = client_builder(timeout);
    for cert in roots {
        let certificate = reqwest::Certificate::from_der(cert.as_ref()).map_err(|err| {
            tls_config_error(crate::ws_tls::TlsError::new(format!(
                "a root certificate could not be loaded: {err}"
            )))
        })?;
        builder = builder.add_root_certificate(certificate);
    }
    // Fail closed (R7-13): no `unwrap_or_default()`. A default client would follow redirects and lose the TLS
    // version/timeout invariants above, silently weakening the request's security posture.
    builder.build().map_err(tls_config_error)
}

fn tls_config_error(err: impl std::fmt::Display) -> ModelError {
    ModelError::transport(format!("the TLS client could not be configured: {err}"))
        .with_code(Some(SSL_CERT_CODE.to_string()))
}

/// `LOCAL_REFUSED_TRIES` (`agent.LOCAL_REFUSED_TRIES`): attempts at an address on this machine that refuses, before the turn
/// says so.
const LOCAL_REFUSED_TRIES: u32 = 3;
/// `ModelError.code` marker for a local address that refused: `retryable` reads this, never the message text.
pub const LOCAL_REFUSED_CODE: &str = "local_refused";

/// `refused_here`'s host half (`agent.refused_here`): localhost, 127.x, ::1 and 0.0.0.0 are this machine.
fn local_refused_address(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    host == "localhost"
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .map(|ip| ip.is_loopback() || ip.is_unspecified())
            .unwrap_or(false)
}

/// `agent._gave_up(..., local=True)`'s body (`agent.Agent.failure_text`). `failure_text` adds the leading
/// `No answer from <host>: ` and the final full stop, exactly as it does for every other status-0 failure.
fn local_refused_message(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let where_ = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let where_ = if where_.is_empty() { url } else { where_ };
    format!(
        "nothing is listening at {where_} (the connection was refused). That address is on this machine: start \
         the server there (a gateway such as LiteLLM, or Ollama), or point api_base at the right port. Not \
         retried for longer, because waiting does not start a server"
    )
}

/// A connection failure in the words `agent._connection_problem` would use: there was no answer, not an error one.
fn connection_message(err: &reqwest::Error) -> String {
    // `agent._connection_problem`: words for what went wrong, not an exception's repr.
    if err.is_timeout() {
        return "the service did not answer in time".to_string();
    }
    let text = err.to_string();
    // reqwest's Display is only the outer context (`error sending request for url (...)`); the operating-system
    // reason (`Connection refused`, `actively refused`, WSAECONNREFUSED) is in the `source()` chain. Inspecting
    // the whole chain is what lets the production client reach the local `local_refused` marker at all.
    let mut lower = text.to_lowercase();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        lower.push(' ');
        lower.push_str(&cause.to_string().to_lowercase());
        source = cause.source();
    }
    let refused = lower.contains("connection refused")
        || lower.contains("actively refused")
        || lower.contains("wsaeconnrefused")
        || lower.contains("os error 10061")
        || lower.contains("os error 111")
        || lower.contains("econnrefused");
    if refused {
        return "the connection was refused (is the service running at that address?)".to_string();
    }
    if err.is_connect() {
        if lower.contains("dns")
            || lower.contains("failed to lookup address")
            || lower.contains("name or service not known")
        {
            return "the service's address could not be found (DNS); check the network or api_base".to_string();
        }
        return format!("could not reach the service: {text}");
    }
    if err.is_body() || err.is_decode() {
        return "the connection was cut before the reply was finished".to_string();
    }
    if text.is_empty() {
        "the connection failed".to_string()
    } else {
        format!("the connection failed ({text})")
    }
}

/// A uniform in `[0.9, 1.1)`, the spread `text.retry_delay` applies to the skeleton.
fn jitter_factor() -> f64 {
    // Mix the clock with a process-wide counter and the pid through a splitmix64 finaliser (X B16): raw subsecond
    // nanos correlate when several calls start in the same clock tick, which defeats the point of jitter.
    static STATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::from(since.subsec_nanos()))
        .unwrap_or(0);
    let mut x = nanos
        ^ STATE.fetch_add(0x9e37_79b9_7f4a_7c15, std::sync::atomic::Ordering::Relaxed)
        ^ (u64::from(std::process::id()) << 32);
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    0.9 + 0.2 * (x as f64 / u64::MAX as f64)
}

#[cfg(test)]
mod tests;
