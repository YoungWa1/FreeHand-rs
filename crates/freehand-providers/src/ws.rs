//! The WebSocket channel, and the fall back to HTTPS when it cannot be used.
//!
//! Upstream this is three pieces of the runtime:
//!
//! * `Provider.steerable` decides whether a call may go over the WebSocket at all — the three gates on
//!   `providers.Responses.steerable` (a setting of `False`/`"off"`, an interface nobody types into, and the session-wide
//!   `_ws_off`), then the `on` shortcut and the `auto` endpoint test (`providers.Responses.steerable`);
//! * `Provider.send` makes the call and changes transport on the two failures it can fall back from — a handshake
//!   refusal that is not 401/429/5xx, and a connection that never completed (`providers.Responses.steerable`);
//! * `Agent.fallback_http` records the switch (`agent.Agent.fallback_http`), and the retry loop in `call_model` gives the
//!   HTTPS attempt a fresh budget afterwards (`agent.Agent.fallback_http`).
//!
//! No socket library is used on purpose: the connection is [`WsTransport`], which a test fills with a fake. What
//! this module pins down is the state machine, the exact words it logs, and the counters it resets.

use crate::error::ModelError;
use freehand_core::jsonnum;
use freehand_core::py::py_int;

/// The two transports a model call can take, as `agent._last_transport` spells them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transport {
    WebSocket,
    Http,
}

impl Transport {
    /// The string upstream stores in `_last_transport` (`providers.Responses.body`, `providers.Responses.send`).
    pub fn as_str(self) -> &'static str {
        match self {
            Transport::WebSocket => "websocket",
            Transport::Http => "http",
        }
    }
}

/// `cfg["mid_turn_steering"]`: `False`/`"off"`, `True`/`"on"`, or `"auto"` (`providers.Responses.send`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsSetting {
    /// Steering is wanted where the endpoint supports it — the default (`providers.Responses.send`).
    Auto,
    /// Steering is wanted wherever the interface can carry it (`providers.Responses.send`).
    On,
    /// Steering is switched off for this call (`providers.Responses.send`).
    Off,
}

impl WsSetting {
    /// `"auto"`, `"on"`/`"true"`, `"off"`/`"false"` — the spellings the configuration accepts.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" | "false" => Some(WsSetting::Off),
            "on" | "true" => Some(WsSetting::On),
            "auto" => Some(WsSetting::Auto),
            _ => None,
        }
    }

    /// The setting as `config.json` carries it: a JSON `false`/`true`/string, anything else is the default.
    pub fn from_config(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::Bool(false) => Some(WsSetting::Off),
            serde_json::Value::Bool(true) => Some(WsSetting::On),
            serde_json::Value::String(text) => Self::parse(text),
            _ => None,
        }
    }
}

/// `"auto"` at `providers.Responses.send`: only OpenAI itself, and only the GPT-6 family and later.
///
/// [`TransportState::choose`] only sees the three gates; a caller that wants the `auto` endpoint test as well folds
/// the answer into [`WsSetting::On`] or [`WsSetting::Off`] with this before calling it.
pub fn auto_allows(host: &str, model: &str) -> bool {
    if host != "api.openai.com" {
        return false;
    }
    let slug = model.rsplit('/').next().unwrap_or(model).to_ascii_lowercase();
    let Some(rest) = slug.strip_prefix("gpt-") else {
        return false;
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return false;
    }
    let tail = &rest[digits.len()..];
    // The regex ends with `(?:[.\-]|$)`, so `gpt-6x` is not the sixth family.
    if !(tail.is_empty() || tail.starts_with('.') || tail.starts_with('-')) {
        return false;
    }
    // `(?:[6-9]|\d{2,})`: one digit in 6..=9, or two or more digits.
    digits.len() >= 2 || matches!(digits.as_str(), "6" | "7" | "8" | "9")
}

/// The line upstream logs and the observation it records, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `agent.log(f"{message} {detail}")` (`agent.Agent._backoff`) — the detail is not cut here.
    Log(String),
    /// `agent.observe("transport_fallback", message=..., detail=...[:2000])` (`agent.Agent._backoff`).
    Observe {
        name: &'static str,
        message: String,
        detail: String,
    },
}

/// The sentence `Agent.fallback_http` writes, verbatim (`agent.Agent.fallback_http`).
pub const FALLBACK_MESSAGE: &str = "Falling back from WebSockets to HTTPS transport.";

/// The observation name `fallback_http` records (`agent.Agent.fallback_http`).
pub const TRANSPORT_FALLBACK: &str = "transport_fallback";

/// `detail[:2000]`, the cut the observation applies to what it was told (`agent.Agent.fallback_http`).
pub const DETAIL_LIMIT: usize = 2000;

/// A WebSocket call that did not produce a reply, classified the way `providers.send` classifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsError {
    /// The upgrade was refused with an HTTP status (`ws.HandshakeError`).
    Handshake { status: u16, body: String },
    /// The socket closed before the response finished (`ws.Closed`, `providers.Responses.body`).
    Closed(String),
    /// A socket-level failure: `OSError`, `TimeoutError` (`providers.Responses.body`).
    Io(String),
    /// A text frame that was not JSON. Upstream lets `json.JSONDecodeError` escape `send_ws`; here it is a
    /// transport-level failure, so a call that has not produced its first event can still fall back.
    Protocol(String),
    /// The caller cancelled through a [`CancellationToken`]; the socket has already been closed.
    Cancelled,
    /// Keep-alives kept the socket alive but no part of the reply came (`StreamStalled`, `providers.StreamStalled`).
    Stalled { limit_secs: u64 },
}

impl WsError {
    /// What `providers.send` does with this failure (`providers.Anthropic.send`).
    pub fn verdict(&self) -> Verdict {
        match self {
            // A status the service would have given the HTTPS call too: raised as the call's own error, so the
            // request retries and the sign-in refresh see it. `providers.Anthropic.send`.
            WsError::Handshake { status, body } if *status == 401 || *status == 429 || *status >= 500 => {
                Verdict::Raise(ModelError::new(*status, body.clone()))
            }
            // Any other refusal: the transport is the problem, not the request. `providers.Anthropic.send`.
            WsError::Handshake { status, .. } => {
                Verdict::Fallback(format!("WebSocket mode refused (HTTP {status})."))
            }
            // Corporate proxies and firewalls block the upgrade or the TCP connection itself. `providers.Anthropic.send`.
            WsError::Closed(text) | WsError::Io(text) => {
                Verdict::Fallback(format!("WebSocket connection failed ({text})."))
            }
            // A frame that was not JSON is a protocol failure of the socket, classified like a broken connection.
            WsError::Protocol(text) => Verdict::Fallback(format!("WebSocket protocol failed ({text}).")),
            // Cancellation is not the service's answer. The socket path reports it as `SocketError::Cancelled`
            // before consulting a verdict; this arm exists so the enum stays total.
            WsError::Cancelled => Verdict::Raise(ModelError::cancelled()),
            // Mid-stream this never reaches a verdict; a stall before the first event is a retry, not a fallback.
            WsError::Stalled { limit_secs } => Verdict::Raise(ModelError::new(
                200,
                format!("the service did not answer in time (the WebSocket stalled: only keep-alives and no reply data for {limit_secs} s)"),
            )),
        }
    }
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WsError::Handshake { status, body } if body.is_empty() => write!(f, "HTTP {status}"),
            WsError::Handshake { status, body } => write!(f, "HTTP {status}: {body}"),
            WsError::Closed(text) | WsError::Io(text) | WsError::Protocol(text) => f.write_str(text),
            WsError::Cancelled => f.write_str("the WebSocket call was cancelled"),
            WsError::Stalled { limit_secs } => write!(
                f,
                "the service did not answer in time (the WebSocket stalled: only keep-alives and no reply data for {limit_secs} s)"
            ),
        }
    }
}

/// The decision taken on a failed WebSocket call.
#[derive(Debug, Clone)]
pub enum Verdict {
    /// Give up on the WebSocket for this session and repeat the call over HTTPS; this is the detail to log.
    Fallback(String),
    /// Raise it as the call's error and keep the WebSocket for the next call.
    Raise(ModelError),
}

/// One completed model reply: the items the response produced and the tokens it spent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub items: Vec<String>,
    pub usage: Usage,
}

/// The token counts a reply reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// The request both transports receive.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub url: &'a str,
    pub headers: &'a [(String, String)],
    /// Upstream strips `stream` and `background` and adds `"type": "response.create"` for the WebSocket
    /// (`providers._abortable_opener.wrap_create.create`). That rewriting belongs to the provider; this module hands the same bytes to both
    /// transports so the two paths are comparable.
    pub body: &'a str,
    /// How long the socket may go without reply data before it is treated as stalled
    /// (`stall_timeout`, `providers._abortable_opener.wrap_create.create`): 4× the silent idle limit.
    pub stall: std::time::Duration,
}

/// The WebSocket side of one call. A real implementation is the socket; a test supplies a fake.
pub trait WsTransport {
    /// The upgrade (`ws.HandshakeError` when it is refused, `OSError` when TCP never connected).
    fn connect(&mut self, url: &str, headers: &[(String, String)]) -> Result<(), WsError>;

    /// Send `response.create` and collect the whole chain, or fail the way a live socket does.
    fn exchange(&mut self, body: &str) -> Result<Reply, WsError>;
}

/// The HTTPS side: one complete reply, or the status the service answered with.
pub trait HttpTransport {
    fn post_stream(&mut self, url: &str, headers: &[(String, String)], body: &str) -> Result<Reply, ModelError>;
}

/// One call's answer, the transport it actually took, and the lines it logged on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallResult {
    pub reply: Reply,
    pub transport: Transport,
    pub events: Vec<Event>,
}

/// The session's transport state: the sticky `_ws_off`, the transport the last attempt used, and the two counters
/// `call_model` keeps (`agent.Agent.call_model`).
///
/// The counters are fields rather than locals because the switch reads them:
///
/// * `retries` — the stream retry budget (`stream_max_retries`). [`TransportState::fallback`] sets it to 0, which is
///   what `agent.Agent.call_model` does right before the loop continues: the HTTPS attempt gets the budget a fresh call has.
/// * `connection_retries` — how many connection waits were spent (`agent.Agent.call_model`). It is **not** reset: the
///   switch replaces the transport, not the fact that the network was unreachable, and a lost connection keeps its
///   own unbounded budget.
///
/// `_last_transport` starts as `"http"` because `_send_once` writes that before every call (`agent.Agent.call_model`).
#[derive(Debug, Clone)]
pub struct TransportState {
    ws_off: bool,
    /// The stream retry budget spent so far — the caller increments it, [`Self::fallback`] clears it.
    pub retries: u32,
    /// The connection waits spent so far — the caller increments it, and the switch leaves it alone.
    pub connection_retries: u32,
    last_transport: Transport,
    response_started: bool,
    fallbacks: usize,
}

impl Default for TransportState {
    fn default() -> Self {
        Self {
            ws_off: false,
            retries: 0,
            connection_retries: 0,
            last_transport: Transport::Http,
            response_started: false,
            fallbacks: 0,
        }
    }
}

impl TransportState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether this session has already given up on the WebSocket (`agent._ws_off`).
    pub fn ws_off(&self) -> bool {
        self.ws_off
    }

    /// The transport the last attempt used (`agent._last_transport`).
    pub fn last_transport(&self) -> Transport {
        self.last_transport
    }

    /// Whether the previous attempt had already started a response (`agent._response_started`).
    pub fn response_started(&self) -> bool {
        self.response_started
    }

    /// How many times this session fell back, i.e. how often [`Self::fallback`] ran.
    pub fn fallbacks(&self) -> usize {
        self.fallbacks
    }

    /// The three gates on `providers.Responses.send`, then the `on`/`auto` answer.
    ///
    /// A setting of `None` is the default `"auto"`. `auto`'s endpoint test needs the host and the model, which this
    /// signature does not carry: a caller that wants it folds the answer into [`WsSetting::On`] or
    /// [`WsSetting::Off`] with [`auto_allows`] first. With no such folding, `auto` means "the gates say yes".
    pub fn choose(&self, setting: Option<WsSetting>, steerable: bool) -> Transport {
        if matches!(setting.unwrap_or(WsSetting::Auto), WsSetting::Off) || !steerable || self.ws_off {
            return Transport::Http;
        }
        Transport::WebSocket
    }

    /// `agent.Agent.call_model`: the last attempt went over the WebSocket, its retry budget is spent, and this session
    /// has not switched yet — so the next attempt is HTTPS with the budget reset.
    pub fn should_fallback(&self, retries: u32, limit: u32) -> bool {
        retries >= limit && self.last_transport == Transport::WebSocket && !self.ws_off
    }

    /// `Agent.fallback_http` (`agent.Agent.fallback_http`) plus the two writes `providers.send` makes before the HTTPS
    /// call (`providers.Anthropic.send`).
    ///
    /// The session is now sticky on HTTPS (`_ws_off`), the stream retry budget is reset (`agent.Agent.fallback_http`), and the
    /// counters keep the connection waits they had. The returned events are the log line and the observation, in
    /// that order, so a caller can write them without rebuilding either.
    pub fn fallback(&mut self, detail: &str) -> Vec<Event> {
        self.ws_off = true;
        self.retries = 0;
        self.last_transport = Transport::Http;
        self.response_started = false;
        self.fallbacks += 1;
        let message = FALLBACK_MESSAGE.to_string();
        vec![
            Event::Log(format!("{message} {detail}")),
            Event::Observe {
                name: TRANSPORT_FALLBACK,
                message,
                detail: detail.chars().take(DETAIL_LIMIT).collect(),
            },
        ]
    }

    /// Make one model call, over the WebSocket when [`Self::choose`] says so, and fall back to HTTPS on the two
    /// failures `providers.send` falls back from (`providers.Anthropic.send`).
    ///
    /// A 401/429/5xx handshake is *not* a fall back: it is the call's own error, and the session keeps the
    /// WebSocket for the next attempt. A connection that fails is a fall back, and the same call is repeated over
    /// HTTPS — so its answer is the one returned.
    pub fn call(
        &mut self,
        setting: Option<WsSetting>,
        steerable: bool,
        ws: &mut dyn WsTransport,
        http: &mut dyn HttpTransport,
        request: &Request<'_>,
    ) -> Result<CallResult, ModelError> {
        let mut events = Vec::new();
        if self.choose(setting, steerable) == Transport::WebSocket {
            self.last_transport = Transport::WebSocket; // providers.Responses.send
            self.response_started = true; // providers.Responses.send
            let answer = ws
                .connect(request.url, request.headers)
                .and_then(|()| ws.exchange(request.body));
            match answer {
                Ok(reply) => {
                    return Ok(CallResult {
                        reply,
                        transport: Transport::WebSocket,
                        events,
                    });
                }
                Err(err) => match err.verdict() {
                    Verdict::Raise(model_error) => return Err(model_error),
                    Verdict::Fallback(detail) => events.extend(self.fallback(&detail)),
                },
            }
        }
        // `fallback` already made these two writes; a call that never tried the WebSocket needs them here.
        self.last_transport = Transport::Http; // providers.Responses.body
        self.response_started = false; // providers.Responses.body
        let reply = http.post_stream(request.url, request.headers, request.body)?;
        Ok(CallResult {
            reply,
            transport: Transport::Http,
            events,
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The socket itself.
//
// Everything above is the state machine, driven through `WsTransport` by a fake. What follows is the real channel:
// the handshake and the frames (`wsclient._connect`), the steer state machine (`providers.Responses.send_ws.steer`), and the
// call that decides between falling back before the first event and failing the stream after it.
//
// Two departures are deliberate and marked where they happen: a non-JSON text frame is a protocol error the call
// can still fall back from (upstream raises `json.JSONDecodeError` out of `send_ws`), and cancellation closes the
// socket (upstream leaves a reader blocked behind `_send_lock`).
// ---------------------------------------------------------------------------------------------------------------

use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::StreamFailure;
use crate::jsonpy;
use crate::sse::SseEvent;

type Socket = WebSocketStream<MaybeTlsStream<ProxyTunnel>>;

/// One message read off a live socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsEvent {
    /// A text frame that decoded to a JSON object: the shape `relay` receives from `recv_json`.
    Event(SseEvent),
    /// The peer closed cleanly (a close frame, or the stream ended). This is an ending, not an error.
    Closed(String),
}

/// The mapping the `ws://` URL is made with (`providers._StallWatch.ended`: `"ws" + url[len("http"):]`).
pub fn ws_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        url.to_string()
    }
}

/// A live WebSocket connection to the Responses endpoint.
///
/// The upstream client reads and writes on two threads and guards the writer with `_send_lock`; this one is driven
/// by the caller, and [`WsConn::next_event_with`] is woken by a [`CancellationToken`] instead, so no lock can be
/// held across a blocking read.
/// The two bytes HTTP requires between header lines, named so no source escaping can alter them.
const CRLF: &str = "\r\n";

/// `"(host, port)"` with IPv6 literals bracketed (`wsclient._connect`).
pub fn connect_authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn proxy_bypassed(host: &str) -> bool {
    if host.is_empty() || matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return true;
    }
    let no_proxy = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    no_proxy
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .any(|item| {
            item == "*"
                || item.eq_ignore_ascii_case(host)
                || (item.starts_with('.') && host.to_ascii_lowercase().ends_with(&item.to_ascii_lowercase()))
        })
}

/// `_proxy_for` (`wsclient._proxy_for`): an HTTP proxy for this host/scheme, unless loopback or `NO_PROXY`.
pub fn proxy_for(scheme: &str, host: &str) -> Option<Url> {
    if proxy_bypassed(host) {
        return None;
    }
    let secure = matches!(scheme, "wss" | "https");
    let names: &[&str] = if secure {
        &[
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ]
    } else {
        &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    };
    for name in names {
        let Ok(value) = std::env::var(name) else { continue };
        let Ok(url) = Url::parse(&value) else { continue };
        if matches!(url.scheme(), "http" | "https") {
            return Some(url);
        }
    }
    None
}

/// A stream that replays some bytes before the bytes the peer actually sends.
///
/// The CONNECT reply and the tunnel payload arrive in one TCP segment often enough that a block read of the reply
/// head has to be able to hand the bytes past `\r\n\r\n` back: they are the first bytes of the TLS handshake (or, for
/// `ws://`, of the first WebSocket frame), so swallowing them would break the tunnel. The prefix is empty on the direct
/// path, which keeps one [`Socket`] type for both branches.
pub struct Prefixed<S> {
    prefix: Vec<u8>,
    consumed: usize,
    inner: S,
}

impl<S> Prefixed<S> {
    fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            consumed: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.consumed < this.prefix.len() {
            let take = (this.prefix.len() - this.consumed).min(buf.remaining());
            buf.put_slice(&this.prefix[this.consumed..this.consumed + take]);
            this.consumed += take;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// The offset just past the `\r\n\r\n` that ends an HTTP reply head, if it is in `head`.
fn head_end(head: &[u8]) -> Option<usize> {
    head.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|start| start + 4)
}

/// `urllib.parse.unquote` for proxy credentials (F13): `%XX` escapes are decoded as UTF-8, `+` stays literal.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let hex = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(high * 16 + low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The default TLS configuration for the HTTPS-proxy leg (`ssl.create_default_context()` upstream).
fn proxy_tls_config() -> std::sync::Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    std::sync::Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// The stream a CONNECT tunnel runs over: plain TCP for an `http://` proxy, TLS for an `https://` proxy (F13).
pub enum ProxyTunnel {
    Plain(Prefixed<TcpStream>),
    Tls(Box<Prefixed<tokio_rustls::client::TlsStream<TcpStream>>>),
}

impl AsyncRead for ProxyTunnel {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ProxyTunnel {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_flush(cx),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ProxyTunnel::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            ProxyTunnel::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Send the CONNECT request on an established (plain or TLS) proxy connection and read its reply head.
async fn proxy_connect_handshake<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    proxy: &Url,
    host: &str,
    port: u16,
) -> Result<(S, Vec<u8>), WsError> {
    let authority = connect_authority(host, port);
    let mut request = format!("CONNECT {authority} HTTP/1.1{CRLF}Host: {authority}{CRLF}");
    if !proxy.username().is_empty() {
        use base64::Engine as _;
        let password = proxy.password().unwrap_or("");
        // `urllib.parse.unquote(p.username)` / `unquote(p.password or "")` (F13).
        let credentials = format!("{}:{}", percent_decode(proxy.username()), percent_decode(password));
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {encoded}{CRLF}"));
    }
    request.push_str(CRLF);
    request.push_str(CRLF);
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| WsError::Io(error.to_string()))?;
    stream.flush().await.map_err(|error| WsError::Io(error.to_string()))?;
    let mut head = Vec::new();
    let mut chunk = [0u8; 4096];
    // Whatever one block read took past the head is the tunnel's first payload — the TLS handshake or the first frame.
    let rest = loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| WsError::Io(error.to_string()))?;
        if read == 0 {
            return Err(WsError::Closed("the proxy closed during CONNECT".to_string()));
        }
        let scanned = head.len().saturating_sub(3);
        head.extend_from_slice(&chunk[..read]);
        if let Some(end) = head_end(&head[scanned..]) {
            break head.split_off(scanned + end);
        }
        if head.len() > 65_536 {
            return Err(WsError::Closed("proxy CONNECT response too large".to_string()));
        }
    };
    let first = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
    let status = first
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    if status != 200 {
        return Err(WsError::Handshake {
            status: if status == 0 { 502 } else { status },
            body: first,
        });
    }
    Ok((stream, rest))
}

/// `_connect`'s CONNECT branch (`wsclient._connect`): tunnel to the target and leave the stream ready for TLS.
///
/// An `https://` proxy is wrapped in TLS before CONNECT, as upstream `ssl.create_default_context()` does (F13);
/// its default port is 443, an `http://` proxy defaults to 8080. The reply head is read in blocks and whatever a
/// block read took past the head is replayed by [`Prefixed`] to the handshake instead of being dropped.
pub async fn connect_through_proxy(proxy: &Url, host: &str, port: u16) -> Result<ProxyTunnel, WsError> {
    let proxy_host = proxy
        .host_str()
        .ok_or_else(|| WsError::Protocol("the proxy URL names no host".to_string()))?;
    let proxy_port = match proxy.scheme() {
        "https" => proxy.port().unwrap_or(443),
        _ => proxy.port().unwrap_or(8080),
    };
    let tcp = TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|error| WsError::Io(error.to_string()))?;
    if proxy.scheme() == "https" {
        let server_name = rustls::pki_types::ServerName::try_from(proxy_host.to_string())
            .map_err(|_| WsError::Protocol("the proxy host is not a valid TLS server name".to_string()))?;
        let tls = tokio_rustls::TlsConnector::from(proxy_tls_config())
            .connect(server_name, tcp)
            .await
            .map_err(|error| WsError::Io(error.to_string()))?;
        let (tls, rest) = proxy_connect_handshake(tls, proxy, host, port).await?;
        Ok(ProxyTunnel::Tls(Box::new(Prefixed::new(rest, tls))))
    } else {
        let (tcp, rest) = proxy_connect_handshake(tcp, proxy, host, port).await?;
        Ok(ProxyTunnel::Plain(Prefixed::new(rest, tcp)))
    }
}

pub struct WsConn {
    socket: Socket,
    host: String,
    closed: bool,
}

impl WsConn {
    /// Perform the upgrade. `headers` are the call's own (Content-Type, Authorization, session_id); the handshake
    /// headers are generated here.
    ///
    /// Defect 19 fixed: upstream wrote `Host: {u.netloc}` (`wsclient.WebSocket.__init__`), which put `user:password@` into the
    /// request when the URL carried userinfo. The authority here is `host[:port]` only.
    pub async fn connect(url: &str, headers: &[(String, String)]) -> Result<Self, WsError> {
        Self::connect_with_timeout(url, headers, std::time::Duration::from_secs(30)).await
    }

    /// [`Self::connect`] with an explicit handshake deadline covering TCP connect, proxy CONNECT and the TLS/WS
    /// upgrade (X B6): before this none of those phases had any timeout.
    pub async fn connect_with_timeout(
        url: &str,
        headers: &[(String, String)],
        timeout: std::time::Duration,
    ) -> Result<Self, WsError> {
        match tokio::time::timeout(timeout, Self::connect_inner(url, headers)).await {
            Ok(result) => result,
            Err(_) => Err(WsError::Io(format!(
                "the WebSocket handshake did not finish within {:.1} s",
                timeout.as_secs_f64()
            ))),
        }
    }

    async fn connect_inner(url: &str, headers: &[(String, String)]) -> Result<Self, WsError> {
        let parsed = Url::parse(url)
            .map_err(|error| WsError::Protocol(format!("the WebSocket URL could not be parsed: {error}")))?;
        let secure = match parsed.scheme() {
            "wss" => true,
            "ws" => false,
            other => {
                return Err(WsError::Protocol(format!(
                    "unsupported WebSocket scheme {other:?}; expected ws or wss"
                )))
            }
        };
        let host = parsed
            .host_str()
            .ok_or_else(|| WsError::Protocol("the WebSocket URL names no host".to_string()))?
            .to_string();
        let default_port = if secure { 443 } else { 80 };
        let display_host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        let port = parsed.port().unwrap_or(default_port);
        let host_header = match parsed.port() {
            Some(port) if port != default_port => format!("{display_host}:{port}"),
            _ => display_host.clone(),
        };
        let path = match parsed.query() {
            Some(query) if parsed.path().is_empty() => format!("/?{query}"),
            Some(query) => format!("{}?{query}", parsed.path()),
            None if parsed.path().is_empty() => "/".to_string(),
            None => parsed.path().to_string(),
        };
        let target = format!("{}://{host_header}{path}", if secure { "wss" } else { "ws" });
        // Starting from the URL is what fills in `Sec-WebSocket-Key`, `Upgrade`, `Connection` and the version;
        // a hand-built `Request<()>` would have to provide all five itself. The Host the URL derivation writes
        // is host-only, so it is replaced with `host[:port]`.
        let mut request = target
            .as_str()
            .into_client_request()
            .map_err(|error| WsError::Protocol(format!("the handshake request could not be built: {error}")))?;
        let host_value = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&host_header)
            .map_err(|error| WsError::Protocol(format!("the Host header is not valid: {error}")))?;
        request.headers_mut().insert("Host", host_value);
        for (name, value) in headers {
            if is_handshake_header(name) {
                continue;
            }
            let header = tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| WsError::Protocol(format!("a request header name is not valid: {error}")))?;
            let value = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value)
                .map_err(|error| WsError::Protocol(format!("the {header} header value is not valid: {error}")))?;
            request.headers_mut().insert(header, value);
        }
        let stream = match proxy_for(parsed.scheme(), &host) {
            Some(proxy) => connect_through_proxy(&proxy, &host, port).await?,
            None => ProxyTunnel::Plain(Prefixed::new(
                Vec::new(),
                TcpStream::connect((host.as_str(), port))
                    .await
                    .map_err(|error| WsError::Io(error.to_string()))?,
            )),
        };
        let (socket, _answer) = tokio_tungstenite::client_async_tls_with_config(request, stream, None, None)
            .await
            .map_err(socket_error)?;
        Ok(Self {
            socket,
            host: host_header,
            closed: false,
        })
    }

    /// The `Host` this connection sent, host and non-default port only.
    pub fn host_header(&self) -> &str {
        &self.host
    }

    /// Send one text frame — `response.create` or any other JSON the endpoint takes.
    pub async fn send_text(&mut self, body: &str) -> Result<(), WsError> {
        if self.closed {
            return Err(WsError::Closed("the connection is closed".to_string()));
        }
        self.socket
            .send(Message::text(body.to_string()))
            .await
            .map_err(socket_error)
    }

    /// Read until one message is a JSON object or the peer closes.
    ///
    /// Pings are answered by the library, pongs and binary frames are skipped (opcode 0x2 returned `None`
    /// upstream, and `send_ws` skipped anything that was not a dict), and a text frame that is a JSON array or
    /// scalar is skipped too — only an object is an event.
    pub async fn next_event(&mut self) -> Result<WsEvent, WsError> {
        read_event(&mut self.socket).await
    }

    /// [`Self::next_event`], abandoned as soon as `cancel` fires. The socket is closed before returning, so the
    /// peer sees the connection end instead of a reader left waiting.
    pub async fn next_event_with(&mut self, cancel: &CancellationToken) -> Result<WsEvent, WsError> {
        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            event = read_event(&mut self.socket) => Some(event),
        };
        match outcome {
            Some(event) => event,
            None => {
                self.shut().await;
                Err(WsError::Cancelled)
            }
        }
    }

    /// One `response.steer` frame (`providers.Responses.send_ws.steer`). The bytes are what `json.dumps` would write: same key
    /// order and the default separators.
    pub async fn send_steer(&mut self, previous_response_id: &str, text: &str) -> Result<(), WsError> {
        let payload = steer_payload(previous_response_id, text);
        self.send_text(&payload).await
    }

    /// Send a close frame and forget the connection. Idempotent.
    pub async fn close(&mut self) {
        self.shut().await;
    }

    async fn shut(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self.socket.close(None).await;
    }
}

/// `json.dumps({"type": "response.steer", "previous_response_id": ..., "input": ...})`, default separators.
pub fn steer_payload(previous_response_id: &str, text: &str) -> String {
    format!(
        r#"{{"type": "response.steer", "previous_response_id": {}, "input": {}}}"#,
        jsonpy::dumps_ascii(&Value::String(previous_response_id.to_string())),
        jsonpy::dumps_ascii(&Value::String(text.to_string())),
    )
}

/// What [`SteerState::steer`] decided about a message typed while the model works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerSend {
    /// Send it now, against the current response's id.
    Now { previous: String, text: String },
    /// The response has no id yet: it is queued until `response.created` names one.
    Early,
    /// The chain has ended: the text stays in the inbox for the next call.
    Rejected,
}

/// What one `response.created` means for the steers queued behind it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteerCreated {
    /// The previous response ended with accepted text: this is its continuation, and `steered_in` belongs in the
    /// transcript as user messages where it went in (`providers._StallWatch.ended`).
    pub continuation: bool,
    pub steered_in: Vec<String>,
    /// Early steers to send now that an id exists.
    pub to_send: Vec<SteerSend>,
}

/// The steer half of `send_ws` (`providers.Responses.send_ws.steer`), with no socket in it: which text is early, which was
/// accepted, and which is still waiting.
#[derive(Debug, Clone)]
pub struct SteerState {
    current: Option<String>,
    pending: Vec<String>,
    accepted: Vec<String>,
    early: Vec<String>,
    open: bool,
}

impl Default for SteerState {
    fn default() -> Self {
        Self::new()
    }
}

impl SteerState {
    pub fn new() -> Self {
        Self {
            current: None,
            pending: Vec::new(),
            accepted: Vec::new(),
            early: Vec::new(),
            open: true,
        }
    }

    /// `steer(text)` (`providers.Responses.send_ws.steer`). A send that fails is rolled back with [`Self::on_failed`].
    pub fn steer(&mut self, text: &str) -> SteerSend {
        if !self.open {
            return SteerSend::Rejected;
        }
        match self.current.clone() {
            None => {
                self.early.push(text.to_string());
                SteerSend::Early
            }
            Some(previous) => {
                // Optimistic on purpose: `pending` is the queue, and `on_failed` pops what never landed.
                self.pending.push(text.to_string());
                SteerSend::Now {
                    previous,
                    text: text.to_string(),
                }
            }
        }
    }

    /// `response.created` (`providers.Responses.send_ws.steer`).
    pub fn on_created(&mut self, id: Option<&str>) -> SteerCreated {
        let continuation = self.current.is_some();
        let mut steered_in = Vec::new();
        if continuation {
            steered_in = std::mem::take(&mut self.accepted);
        }
        self.current = id.map(str::to_string);
        let early = std::mem::take(&mut self.early);
        let mut to_send = Vec::new();
        for text in early {
            match self.current.clone() {
                Some(previous) => {
                    self.pending.push(text.clone());
                    to_send.push(SteerSend::Now { previous, text });
                }
                // Still no id: keep it early rather than lose it.
                None => self.early.push(text),
            }
        }
        SteerCreated {
            continuation,
            steered_in,
            to_send,
        }
    }

    /// `response.steer.accepted` (`providers.Responses.send_ws.steer`).
    pub fn on_accepted(&mut self) {
        if !self.pending.is_empty() {
            let text = self.pending.remove(0);
            self.accepted.push(text);
        }
    }

    /// `response.steer.failed` (`providers.Responses.send_ws.steer`).
    pub fn on_failed(&mut self) {
        if !self.pending.is_empty() {
            self.pending.remove(0);
        }
    }

    /// Whether a steer is still unanswered — the reason not to stop reading at a completed response.
    pub fn has_work(&self) -> bool {
        !self.pending.is_empty() || !self.accepted.is_empty()
    }

    /// Whether a new steer may still be taken (`providers.Responses.send_ws.steer` sets `open=False` when the call is over).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// `state["open"] = False` (`providers.Responses.send_ws`, `providers.Responses.send_ws`): what is left waits in the inbox.
    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }
}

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

/// Texts typed while a call is in flight, waiting to be steered into it (`agent._inbox`'s text half).
///
/// The agent pushes text-only messages here while a WebSocket call is live; [`call_over_socket`] drains it between
/// frames. A message with images never enters: steering carries text only, so it stays in the inbox for the next turn.
#[derive(Debug, Clone, Default)]
pub struct SteerQueue(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl SteerQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, text: &str) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(text.to_string());
    }

    /// Take everything queued; the caller owns it from here.
    pub fn drain(&self) -> Vec<String> {
        let mut queue = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *queue)
    }

    /// Put texts back when the call ended before they could be steered.
    pub fn restore(&self, texts: Vec<String>) {
        let mut queue = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for text in texts {
            queue.push(text);
        }
    }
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
    let mut items: Vec<(i64, Value)> = Vec::new();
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
            match kind.as_str() {
                "response.created" => {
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
                    items.clear();
                    streaming = true;
                }
                "response.output_item.done" => {
                    if let Some(item) = object.get("item").cloned() {
                        let index = object
                            .get("output_index")
                            .and_then(py_int)
                            .unwrap_or(items.len() as i64);
                        items.push((index, item));
                    }
                }
                "response.completed" | "response.incomplete" => {
                    let mut final_response = object.get("response").cloned().unwrap_or(Value::Null);
                    if !items.is_empty() {
                        let mut sorted = items.clone();
                        sorted.sort_by_key(|(index, _)| *index);
                        output.extend(sorted.into_iter().map(|(_, item)| item));
                    }
                    if let Some(map) = final_response.as_object_mut() {
                        map.insert("output".to_string(), Value::Array(output.clone()));
                    }
                    *reply = reply_from(Some(&final_response), &items);
                    last = Some(final_response);
                    streaming = false;
                    ended = true;
                }
                "response.failed" => {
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
                "error" => {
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

/// The reply's items and usage, from the last response of the chain (`providers.Chat.usage`, `providers.Chat.usage`).
fn reply_from(last: Option<&Value>, items: &[(i64, Value)]) -> Reply {
    let ordered: Vec<Value> = match last
        .and_then(|response| response.get("output"))
        .and_then(Value::as_array)
    {
        Some(output) => output.clone(),
        None => {
            let mut sorted = items.to_vec();
            sorted.sort_by_key(|(index, _)| *index);
            sorted.into_iter().map(|(_, item)| item).collect()
        }
    };
    let usage = last.and_then(|response| response.get("usage"));
    Reply {
        items: ordered.iter().map(jsonpy::dumps_ascii).collect(),
        usage: Usage {
            input_tokens: token_count(usage.and_then(|usage| usage.get("input_tokens"))),
            output_tokens: token_count(usage.and_then(|usage| usage.get("output_tokens"))),
        },
    }
}

fn token_count(value: Option<&Value>) -> u64 {
    // `int(u.get("input_tokens") or 0)` upstream: `1.0`, `1e3` and `" 12 "` count as 1, 1000 and 12. Reading the
    // number with `as_u64` here used to turn the float spellings into zero (the pitfall the core matrix pins).
    value.and_then(jsonnum::to_u64).unwrap_or(0)
}

/// Read frames until one carries a JSON object, the peer closes, or the socket fails.
async fn read_event(socket: &mut Socket) -> Result<WsEvent, WsError> {
    loop {
        let message = match socket.next().await {
            Some(Ok(message)) => message,
            Some(Err(error)) => return Err(socket_error(error)),
            None => return Ok(WsEvent::Closed("the connection closed".to_string())),
        };
        match message {
            Message::Text(text) => {
                let text = text.as_str();
                match serde_json::from_str::<Value>(text) {
                    Ok(Value::Object(object)) => {
                        let kind = object.get("type").and_then(Value::as_str).map(str::to_string);
                        return Ok(WsEvent::Event(SseEvent::new(kind, text)));
                    }
                    // `if not isinstance(d, dict): continue` (`providers.Responses.send_ws.send_steer`).
                    Ok(_) => continue,
                    Err(error) => {
                        // Departure from upstream, which lets `json.JSONDecodeError` escape `send_ws`: a frame
                        // that is not JSON is a protocol error, and the call may still fall back before its
                        // first event.
                        return Err(WsError::Protocol(format!(
                            "a WebSocket text frame was not JSON: {error}"
                        )));
                    }
                }
            }
            // Opcode 0x2 made `recv_json` return `None`, which `send_ws` skipped (`wsclient.WebSocket.recv_json`).
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            Message::Close(frame) => return Ok(WsEvent::Closed(close_reason(frame))),
        }
    }
}

fn close_reason(frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>) -> String {
    match frame {
        Some(frame) => {
            let code = u16::from(frame.code);
            let reason = frame.reason.to_string();
            if reason.is_empty() {
                format!("closed by the server ({code})")
            } else {
                format!("closed by the server ({code}) {reason}")
            }
        }
        // No close frame at all: upstream unpacked code 0 from an empty payload (`wsclient.WebSocket.close`).
        None => "closed by the server (0)".to_string(),
    }
}

fn is_handshake_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host"
            | "upgrade"
            | "connection"
            | "sec-websocket-key"
            | "sec-websocket-version"
            | "sec-websocket-protocol"
            | "sec-websocket-extensions"
    )
}

fn socket_error(error: tokio_tungstenite::tungstenite::Error) -> WsError {
    use tokio_tungstenite::tungstenite::Error as E;
    match error {
        // `ws.HandshakeError(status, body, headers)` (`providers.Responses.body`).
        E::Http(response) => WsError::Handshake {
            status: response.status().as_u16(),
            body: response
                .body()
                .as_ref()
                .map(|body| String::from_utf8_lossy(body).to_string())
                .unwrap_or_default(),
        },
        E::Io(error) => WsError::Io(error.to_string()),
        E::ConnectionClosed | E::AlreadyClosed => WsError::Closed("the connection is closed".to_string()),
        // A frame-level protocol failure: `ws.Closed` covers it upstream.
        E::Protocol(error) => WsError::Closed(error.to_string()),
        other => WsError::Io(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `account` upstream reads token counters with `int(u.get("input_tokens") or 0)`. The kind of number
    /// literal must not decide the count: `11.0`, `1.1e1` and `" 11 "` all mean 11. The old `as_u64` reader
    /// answered 0 for every one of those (the pitfall `freehand_core::jsonnum` documents).
    #[test]
    fn usage_counters_follow_python_int_for_float_and_string_spellings() {
        for (text, expected) in [
            ("11", 11u64),
            ("11.0", 11),
            ("11.9", 11),
            ("1.1e1", 11),
            ("\"11\"", 11),
            ("\" 11 \"", 11),
            ("true", 1),
            ("false", 0),
            ("0", 0),
            ("-0", 0),
            ("-3", 0),
            ("\"-3\"", 0),
            ("1e999", 0),
            ("null", 0),
            ("\"soon\"", 0),
            ("[]", 0),
            ("{}", 0),
        ] {
            let value: Value = serde_json::from_str(text).unwrap();
            assert_eq!(token_count(Some(&value)), expected, "token_count({text})");
        }
        assert_eq!(token_count(None), 0);
    }

    /// The terminal frame's `usage` numbers reach [`Usage`] through the literal-preserving parser: `11.0` is
    /// eleven, `1e1` is ten, and an integer written as `11` is still eleven.
    #[test]
    fn reply_from_reads_usage_from_the_terminal_response() {
        let response: Value = serde_json::from_str(
            r#"{"output":[{"type":"message","id":"m1"}],"usage":{"input_tokens":11.0,"output_tokens":1e1}}"#,
        )
        .unwrap();
        let reply = reply_from(Some(&response), &[]);
        assert_eq!(
            reply.usage,
            Usage {
                input_tokens: 11,
                output_tokens: 10
            }
        );
        assert_eq!(reply.items.len(), 1);
        // An absent usage object is zero, not a parse failure.
        let empty = reply_from(Some(&json!({"output": []})), &[]);
        assert_eq!(empty.usage, Usage::default());
    }
}
