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

mod reply;
pub use reply::{Reply, Usage};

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
// Everything above is the state machine, driven through `WsTransport` by a fake. The real channel lives in the
// submodules: the handshake and frames (`ws::conn`, `wsclient._connect`), the proxy tunnel (`ws::proxy`), the steer
// state machine (`ws::steer`, `providers.Responses.send_ws.steer`) and the call that decides between falling back
// before the first event and failing the stream after it (`ws::call`). Everything public is re-exported here so the
// module path `crate::ws::*` is unchanged.
// ---------------------------------------------------------------------------------------------------------------

mod call;
mod conn;
mod proxy;
mod steer;

pub use call::{call_over_socket, try_call_over_socket, SocketAttempt, SocketCallResult, SocketError};
pub use conn::{ws_url, WsConn, WsEvent};
pub use proxy::{connect_authority, connect_through_proxy, percent_decode, proxy_for, Prefixed, ProxyTunnel};
pub use steer::{steer_payload, SteerCreated, SteerQueue, SteerSend, SteerState};
