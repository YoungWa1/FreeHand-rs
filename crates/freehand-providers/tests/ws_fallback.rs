//! A-M2-12: the WebSocket channel and the fall back to HTTPS.
//!
//! The connection is a trait, so nothing here opens a socket. What is pinned down is the contract upstream has:
//! the three gates that decide the transport (`providers.Responses.send`), the two failures that fall back
//! (`providers.Responses.send`), the words `Agent.fallback_http` writes (`agent.Agent.fallback_http`), and the counters the
//! switch resets (`agent.Agent.fallback_http`).

use freehand_providers::ws::{
    auto_allows, Event, HttpTransport, Reply, Request, Transport, TransportState, Usage, WsError, WsSetting,
    WsTransport, DETAIL_LIMIT, FALLBACK_MESSAGE, TRANSPORT_FALLBACK,
};
use freehand_providers::ModelError;

const NO_HEADERS: &[(String, String)] = &[];

fn request() -> Request<'static> {
    Request {
        url: "https://api.openai.com/v1/responses",
        headers: NO_HEADERS,
        body: "{}",
        stall: std::time::Duration::from_secs(300),
    }
}

fn reply() -> Reply {
    Reply {
        items: vec!["item-1".to_string(), "item-2".to_string()],
        usage: Usage {
            input_tokens: 1200,
            output_tokens: 340,
        },
        ..Reply::default()
    }
}

/// A WebSocket that answers with a scripted handshake and reply.
struct FakeWs {
    handshake: Result<(), WsError>,
    exchange: Result<Reply, WsError>,
    connects: usize,
    exchanges: usize,
}

impl FakeWs {
    fn replying(reply: Reply) -> Self {
        Self {
            handshake: Ok(()),
            exchange: Ok(reply),
            connects: 0,
            exchanges: 0,
        }
    }

    fn failing(handshake: Result<(), WsError>) -> Self {
        Self {
            handshake,
            exchange: Ok(Reply::default()),
            connects: 0,
            exchanges: 0,
        }
    }

    fn refused(status: u16) -> Self {
        Self::failing(Err(WsError::Handshake {
            status,
            body: "denied".to_string(),
        }))
    }
}

impl WsTransport for FakeWs {
    fn connect(&mut self, _url: &str, _headers: &[(String, String)]) -> Result<(), WsError> {
        self.connects += 1;
        self.handshake.clone()
    }

    fn exchange(&mut self, _body: &str) -> Result<Reply, WsError> {
        self.exchanges += 1;
        self.exchange.clone()
    }
}

/// An HTTPS transport that always answers with one reply.
struct FakeHttp {
    reply: Reply,
    calls: usize,
}

impl FakeHttp {
    fn new(reply: Reply) -> Self {
        Self { reply, calls: 0 }
    }
}

impl HttpTransport for FakeHttp {
    fn post_stream(&mut self, _url: &str, _headers: &[(String, String)], _body: &str) -> Result<Reply, ModelError> {
        self.calls += 1;
        Ok(self.reply.clone())
    }
}

#[test]
fn default_call_goes_over_the_websocket() {
    let mut state = TransportState::new();
    // Setting `None` is the default `auto`, and the gates are open.
    assert_eq!(state.choose(None, true), Transport::WebSocket);
    assert_eq!(state.choose(Some(WsSetting::Auto), true), Transport::WebSocket);
    assert_eq!(state.choose(Some(WsSetting::On), true), Transport::WebSocket);

    let mut ws = FakeWs::replying(reply());
    let mut http = FakeHttp::new(reply());
    let out = state
        .call(Some(WsSetting::Auto), true, &mut ws, &mut http, &request())
        .unwrap();

    assert_eq!(out.transport, Transport::WebSocket);
    assert_eq!(out.reply, reply());
    assert!(out.events.is_empty());
    assert_eq!(ws.connects, 1);
    assert_eq!(ws.exchanges, 1);
    assert_eq!(http.calls, 0);
    assert_eq!(state.last_transport(), Transport::WebSocket);
    assert!(state.response_started());
    assert!(!state.ws_off());

    // `auto`'s endpoint test is available for a caller that wants it (`providers.Responses.send`).
    assert!(auto_allows("api.openai.com", "gpt-6"));
    assert!(auto_allows("api.openai.com", "gpt-6.1-mini"));
    assert!(!auto_allows("api.openai.com", "gpt-5"));
    assert!(!auto_allows("api.openai.com", "gpt-6x"));
    assert!(!auto_allows("gateway.example.com", "gpt-6"));
}

#[test]
fn setting_off_never_dials_the_websocket() {
    let mut state = TransportState::new();
    assert_eq!(state.choose(Some(WsSetting::Off), true), Transport::Http);

    let mut ws = FakeWs::replying(reply());
    let mut http = FakeHttp::new(reply());
    let out = state
        .call(Some(WsSetting::Off), true, &mut ws, &mut http, &request())
        .unwrap();

    assert_eq!(out.transport, Transport::Http);
    assert_eq!(ws.connects, 0);
    assert_eq!(http.calls, 1);
    assert!(!state.ws_off());
}

#[test]
fn a_connection_failure_falls_back_and_the_call_succeeds_over_https() {
    let mut state = TransportState::new();
    let mut ws = FakeWs::failing(Err(WsError::Io("the connection could not be made".to_string())));
    let mut http = FakeHttp::new(reply());
    let out = state
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request())
        .unwrap();

    // The call's own answer came from HTTPS, not from the failed socket.
    assert_eq!(out.transport, Transport::Http);
    assert_eq!(out.reply, reply());
    assert_eq!(ws.connects, 1);
    assert_eq!(ws.exchanges, 0);
    assert_eq!(http.calls, 1);

    // `agent.Agent._backoff`: the flag, then the log line and the observation, word for word.
    assert!(state.ws_off());
    assert_eq!(state.fallbacks(), 1);
    let detail = "WebSocket connection failed (the connection could not be made).";
    assert_eq!(
        out.events,
        vec![
            Event::Log(format!("{FALLBACK_MESSAGE} {detail}")),
            Event::Observe {
                name: TRANSPORT_FALLBACK,
                message: FALLBACK_MESSAGE.to_string(),
                detail: detail.to_string(),
            },
        ]
    );
}

#[test]
fn a_refused_upgrade_falls_back_with_the_upstream_wording() {
    let mut state = TransportState::new();
    let mut ws = FakeWs::refused(403);
    let mut http = FakeHttp::new(reply());
    let out = state
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request())
        .unwrap();

    assert_eq!(out.transport, Transport::Http);
    assert!(state.ws_off());
    // `providers.Responses.body`: the exact sentence, status included.
    let detail = "WebSocket mode refused (HTTP 403).";
    assert_eq!(
        out.events.first(),
        Some(&Event::Log(format!("{FALLBACK_MESSAGE} {detail}")))
    );
}

#[test]
fn the_next_call_stays_on_https() {
    let mut state = TransportState::new();
    let mut ws = FakeWs::failing(Err(WsError::Closed("the socket closed".to_string())));
    let mut http = FakeHttp::new(reply());

    let first = state
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request())
        .unwrap();
    assert_eq!(first.transport, Transport::Http);
    assert_eq!(ws.connects, 1);

    // `providers.Responses.steerable`: `_ws_off` closes the gate for the rest of the session, even with `on` and steerable.
    assert_eq!(state.choose(Some(WsSetting::On), true), Transport::Http);

    let second = state
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request())
        .unwrap();
    assert_eq!(second.transport, Transport::Http);
    assert!(second.events.is_empty(), "a sticky session does not fall back again");
    assert_eq!(ws.connects, 1, "the socket must not be dialed a second time");
    assert_eq!(http.calls, 2);
}

#[test]
fn the_stream_retry_budget_resets_and_connection_waits_do_not() {
    let mut state = TransportState::new();
    let mut ws = FakeWs::replying(reply());
    let mut http = FakeHttp::new(reply());
    // One WebSocket attempt, so `_last_transport` is `"websocket"` like `agent.Agent.call_model` expects.
    state
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request())
        .unwrap();
    assert_eq!(state.last_transport(), Transport::WebSocket);

    state.retries = 3;
    state.connection_retries = 2;
    assert!(state.should_fallback(3, 3));
    assert!(!state.should_fallback(2, 3));

    state.fallback("WebSocket mode refused (HTTP 403).");

    // `agent.Agent.call_model`: `retries = 0`, so the HTTPS attempt has the full stream budget again.
    assert_eq!(state.retries, 0);
    assert!(!state.should_fallback(3, 3));
    // `agent.Agent.call_model`: connection waits keep their own budget and are not reset by the switch.
    assert_eq!(state.connection_retries, 2);
    // `providers.Responses.body`, applied by `fallback`.
    assert_eq!(state.last_transport(), Transport::Http);
    assert!(!state.response_started());
    assert_eq!(state.fallbacks(), 1);
}

#[test]
fn an_auth_or_server_status_is_raised_and_keeps_the_websocket() {
    for status in [401u16, 429, 503] {
        let mut state = TransportState::new();
        let mut ws = FakeWs::refused(status);
        let mut http = FakeHttp::new(reply());
        let err = state
            .call(Some(WsSetting::On), true, &mut ws, &mut http, &request())
            .unwrap_err();

        assert_eq!(err.status(), status);
        // `providers._StallWatch.error`: these are the call's error, not a reason to change transport.
        assert!(!state.ws_off());
        assert_eq!(state.fallbacks(), 0);
        assert_eq!(http.calls, 0);
        assert_eq!(ws.exchanges, 0);
    }
}

#[test]
fn both_paths_deliver_the_same_items_and_usage() {
    // A: the WebSocket answers.
    let mut ws_state = TransportState::new();
    let mut ws = FakeWs::replying(reply());
    let mut http_a = FakeHttp::new(reply());
    let via_ws = ws_state
        .call(Some(WsSetting::On), true, &mut ws, &mut http_a, &request())
        .unwrap();
    assert_eq!(via_ws.transport, Transport::WebSocket);

    // B: the socket cannot connect, so the very same call is answered over HTTPS.
    let mut fallback_state = TransportState::new();
    let mut broken = FakeWs::failing(Err(WsError::Io("connection refused".to_string())));
    let mut http_b = FakeHttp::new(reply());
    let via_fallback = fallback_state
        .call(Some(WsSetting::On), true, &mut broken, &mut http_b, &request())
        .unwrap();
    assert_eq!(via_fallback.transport, Transport::Http);

    // C: a session that already switched goes straight to HTTPS.
    let mut sticky = TransportState::new();
    sticky.fallback("WebSocket connection failed (connection refused).");
    let mut unused = FakeWs::replying(reply());
    let mut http_c = FakeHttp::new(reply());
    let direct = sticky
        .call(Some(WsSetting::On), true, &mut unused, &mut http_c, &request())
        .unwrap();
    assert_eq!(direct.transport, Transport::Http);
    assert_eq!(unused.connects, 0);

    assert_eq!(via_ws.reply.items, via_fallback.reply.items);
    assert_eq!(via_ws.reply.usage, via_fallback.reply.usage);
    assert_eq!(via_ws.reply, direct.reply);
}

#[test]
fn the_observation_cuts_the_detail_but_the_log_line_does_not() {
    let mut state = TransportState::new();
    let detail = "x".repeat(3000);
    let events = state.fallback(&detail);

    let Event::Log(line) = &events[0] else {
        panic!("the first event is the log line")
    };
    assert_eq!(line.len(), FALLBACK_MESSAGE.len() + 1 + 3000);

    let Event::Observe { detail: observed, .. } = &events[1] else {
        panic!("the second event is the observation")
    };
    assert_eq!(observed.chars().count(), DETAIL_LIMIT);
}

#[tokio::test]
async fn proxy_connect_uses_an_unambiguous_authority() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("proxy");
    let port = listener.local_addr().expect("addr").port();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).await.expect("read");
            request.push(byte[0]);
        }
        let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
        socket
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\nHELLO")
            .await
            .expect("write");
        socket.flush().await.expect("flush");
        // Keep the tunnel open long enough for the client to read the payload; closing immediately can RST.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    });
    let proxy = url::Url::parse(&format!("http://user:pass@127.0.0.1:{port}")).expect("proxy url");
    let mut stream = freehand_providers::ws::connect_through_proxy(&proxy, "2001:db8::1", 443)
        .await
        .expect("tunnel");
    let mut hello = [0u8; 5];
    stream.read_exact(&mut hello).await.expect("payload");
    assert_eq!(&hello, b"HELLO");
    let request = rx.await.expect("request");
    let lines: Vec<&str> = request.lines().collect();
    assert_eq!(lines[0], "CONNECT [2001:db8::1]:443 HTTP/1.1");
    assert_eq!(lines[1], "Host: [2001:db8::1]:443");
    assert!(
        lines.iter().any(|line| line.starts_with("Proxy-Authorization: Basic ")),
        "{request}"
    );
}

#[test]
fn proxy_credentials_are_percent_decoded_like_urllib_unquote() {
    assert_eq!(freehand_providers::ws::percent_decode("us%40er"), "us@er");
    assert_eq!(freehand_providers::ws::percent_decode("p%3Ass%20word"), "p:ss word");
    assert_eq!(freehand_providers::ws::percent_decode("plus+stays"), "plus+stays");
    assert_eq!(freehand_providers::ws::percent_decode("bad%2"), "bad%2");
}

#[test]
fn connect_authority_brackets_ipv6_and_keeps_dns_names_plain() {
    assert_eq!(
        freehand_providers::ws::connect_authority("2001:db8::1", 443),
        "[2001:db8::1]:443"
    );
    assert_eq!(
        freehand_providers::ws::connect_authority("api.example.test", 443),
        "api.example.test:443"
    );
}
