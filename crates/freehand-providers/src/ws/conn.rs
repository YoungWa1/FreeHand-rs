//! The live WebSocket connection: handshake, frames and close.
use tokio::net::TcpStream;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::sse::SseEvent;
use crate::ws_tls::tls_config;

use super::proxy::{connect_through_proxy, proxy_for, tls_config_error, Prefixed, ProxyTunnel};
use super::steer::steer_payload;
use super::WsError;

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
        let connector = tokio_tungstenite::Connector::Rustls(tls_config().map_err(tls_config_error)?);
        let (socket, _answer) = tokio_tungstenite::client_async_tls_with_config(request, stream, None, Some(connector))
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
