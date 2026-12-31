//! M2's real WebSocket channel: handshake and headers, frames, cancellation, steer, and the fall back boundary.
//!
//! Every test starts a local `tokio-tungstenite` server on port 0, so nothing here reaches the network. The server
//! plays a script of frames and records the handshake headers and the requests it received; the client is
//! `freehand_providers::ws`. The upstream reference is `runtime/wsclient.py` and `providers.Responses.send_ws.steer`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use freehand_providers::calltrace::{Reader, Trace};
use freehand_providers::provider::Provider;
use freehand_providers::send::{send_with_steer, ReqwestHttp, SendConfig};
use freehand_providers::ws::SteerQueue;
use freehand_providers::ws::{
    call_over_socket, steer_payload, ws_url, Event, HttpTransport, Reply, Request as WsRequest, SocketError, SteerSend,
    SteerState, Transport, TransportState, Usage, WsConn, WsError, WsSetting,
};
use freehand_providers::ModelError;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

/// What the local server received.
#[derive(Debug, Default)]
struct Record {
    hosts: Vec<String>,
    requests: Vec<String>,
    saw_close: bool,
}

/// One thing the local server does after it has read the client's request.
#[derive(Clone)]
enum Step {
    Text(String),
    /// Drop the connection without a close frame.
    Abort,
    /// Stay open and keep reading.
    Silence,
    /// Read one more text frame and record it (the client's `response.steer`).
    ExpectSteer,
}

/// Bind a server on an ephemeral port and run one connection through `steps`.
async fn serve(refuse: Option<u16>, steps: Vec<Step>) -> (u16, tokio::task::JoinHandle<Record>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let record = Arc::new(Mutex::new(Record::default()));
        let (stream, _) = listener.accept().await.unwrap();
        let seen = record.clone();
        let callback = move |request: &HandshakeRequest,
                             response: HandshakeResponse|
              -> Result<HandshakeResponse, ErrorResponse> {
            if let Some(host) = request.headers().get("host").and_then(|value| value.to_str().ok()) {
                seen.lock().unwrap().hosts.push(host.to_string());
            }
            match refuse {
                // `ErrorResponse` is `http::Response<Option<String>>`, so it is built like one.
                Some(status) => Err(tokio_tungstenite::tungstenite::http::Response::builder()
                    .status(status)
                    .body(Some("denied".to_string()))
                    .unwrap()),
                None => Ok(response),
            }
        };
        let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
            return Arc::try_unwrap(record).unwrap().into_inner().unwrap();
        };
        let mut requested = false;
        while let Some(message) = socket.next().await {
            match message {
                Ok(Message::Text(text)) => {
                    record.lock().unwrap().requests.push(text.to_string());
                    requested = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if requested {
            let mut aborted = false;
            for step in steps {
                match step {
                    Step::Text(text) => {
                        let _ = socket.send(Message::Text(text)).await;
                    }
                    Step::Abort => {
                        aborted = true;
                        break;
                    }
                    Step::Silence => break,
                    Step::ExpectSteer => {
                        if let Some(Ok(Message::Text(text))) = socket.next().await {
                            record.lock().unwrap().requests.push(text.to_string());
                        }
                    }
                }
            }
            if !aborted {
                while let Some(message) = socket.next().await {
                    match message {
                        Ok(Message::Close(_)) | Err(_) => {
                            record.lock().unwrap().saw_close = true;
                            break;
                        }
                        Ok(_) => {}
                    }
                }
            }
        }
        Arc::try_unwrap(record).unwrap().into_inner().unwrap()
    });
    (port, handle)
}

fn no_steer() -> Vec<String> {
    Vec::new()
}

fn http_url(port: u16) -> &'static str {
    Box::leak(format!("http://127.0.0.1:{port}/v1/responses").into_boxed_str())
}

fn ws_url_at(port: u16) -> &'static str {
    Box::leak(format!("ws://127.0.0.1:{port}/v1/responses").into_boxed_str())
}

fn request_with_stall(url: &'static str, stall: std::time::Duration) -> WsRequest<'static> {
    WsRequest {
        url,
        headers: &[],
        body: r#"{"type": "response.create"}"#,
        stall,
    }
}

fn request(url: &'static str) -> WsRequest<'static> {
    WsRequest {
        url,
        headers: &[],
        body: r#"{"type": "response.create"}"#,
        stall: std::time::Duration::from_secs(300),
    }
}

/// An HTTPS transport that answers immediately and counts its calls.
struct FakeHttp {
    calls: usize,
}

impl FakeHttp {
    fn new() -> Self {
        Self { calls: 0 }
    }
}

impl HttpTransport for FakeHttp {
    fn post_stream(&mut self, _url: &str, _headers: &[(String, String)], _body: &str) -> Result<Reply, ModelError> {
        self.calls += 1;
        Ok(Reply {
            items: vec!["http-item".to_string()],
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
            },
            ..Reply::default()
        })
    }
}

fn text(value: serde_json::Value) -> Step {
    Step::Text(value.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_handshake_turns_frames_into_events() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.created", "response": {"id": "resp_1"}})),
            text(json!({"type": "response.output_item.done", "output_index": 1,
                        "item": {"type": "message", "id": "m1"}})),
            text(json!({"type": "response.output_item.done", "output_index": 0,
                        "item": {"type": "message", "id": "m0"}})),
            text(json!({"type": "response.completed",
                        "response": {"id": "resp_1", "status": "completed",
                                     "usage": {"input_tokens": 11, "output_tokens": 7}}})),
            Step::Silence,
        ],
    )
    .await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    let out = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request(http_url(port)),
        &cancel,
        &mut http,
        &no_steer,
    )
    .await
    .unwrap();

    assert_eq!(out.transport, Transport::WebSocket);
    assert_eq!(out.events.len(), 4);
    assert_eq!(
        out.events.first().and_then(|event| event.event.as_deref()),
        Some("response.created")
    );
    assert_eq!(
        out.reply.usage,
        Usage {
            input_tokens: 11,
            output_tokens: 7
        }
    );
    // `output_item.done` arrives out of order; the reply is sorted by `output_index` (`providers.Responses.send_ws`).
    let first: serde_json::Value = serde_json::from_str(&out.reply.items[0]).unwrap();
    let second: serde_json::Value = serde_json::from_str(&out.reply.items[1]).unwrap();
    assert_eq!(first, json!({"type": "message", "id": "m0"}));
    assert_eq!(second, json!({"type": "message", "id": "m1"}));
    assert_eq!(http.calls, 0, "a socket that answers never touches HTTPS");
    assert!(!state.ws_off());

    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert_eq!(record.requests.len(), 1, "one response.create, sent once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_typed_mid_stream_becomes_a_steer_frame() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.created", "response": {"id": "resp_1"}})),
            Step::ExpectSteer,
            text(json!({"type": "response.steer.accepted"})),
            // A continuation response: `on_created` moves the accepted text into `steered_in`.
            text(json!({"type": "response.created", "response": {"id": "resp_2"}})),
            text(json!({"type": "response.completed",
                        "response": {"status": "completed", "usage": {"input_tokens": 1, "output_tokens": 2}}})),
            Step::Silence,
        ],
    )
    .await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    // One message, on the first frame; the closure must not keep handing the same text back.
    let once = Mutex::new(true);
    let source = || {
        let mut first = once.lock().unwrap();
        if *first {
            *first = false;
            vec!["keep going".to_string()]
        } else {
            Vec::new()
        }
    };
    let out = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request(http_url(port)),
        &cancel,
        &mut http,
        &source,
    )
    .await
    .unwrap();

    assert_eq!(out.transport, Transport::WebSocket);
    assert_eq!(out.steered, vec!["keep going".to_string()]);
    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert!(
        record
            .requests
            .iter()
            .any(|body| body.contains("\"type\": \"response.steer\"") && body.contains("keep going")),
        "the steer frame should have been sent: {:?}",
        record.requests
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_header_carries_no_userinfo() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.completed",
                        "response": {"status": "completed", "usage": {"input_tokens": 3, "output_tokens": 4}}})),
            Step::Silence,
        ],
    )
    .await;
    let url = Box::leak(format!("ws://user:secret@127.0.0.1:{port}/v1/responses").into_boxed_str());
    let mut conn = WsConn::connect(url, &[]).await.unwrap();
    // Defect 19: `Host: {u.netloc}` upstream would have sent `user:secret@127.0.0.1:PORT`.
    assert_eq!(conn.host_header(), format!("127.0.0.1:{port}"));
    conn.send_text(r#"{"type": "response.create"}"#).await.unwrap();
    let event = conn.next_event().await.unwrap();
    let freehand_providers::ws::WsEvent::Event(sse) = event else {
        panic!("expected one event")
    };
    assert_eq!(sse.event.as_deref(), Some("response.completed"));
    conn.close().await;

    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert_eq!(record.hosts.len(), 1);
    let host = &record.hosts[0];
    assert_eq!(host, &format!("127.0.0.1:{port}"));
    assert!(
        !host.contains("user"),
        "the Host header must not carry userinfo: {host}"
    );
    assert!(
        !host.contains("secret"),
        "the Host header must not carry userinfo: {host}"
    );
    assert!(!host.contains('@'), "the Host header must not carry userinfo: {host}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_that_is_not_json_is_a_protocol_error() {
    // Upstream lets `json.JSONDecodeError` escape `send_ws`; here it is a protocol failure the call can see.
    let (port, server) = serve(None, vec![Step::Text("this is not json".to_string()), Step::Silence]).await;
    let mut conn = WsConn::connect(ws_url_at(port), &[]).await.unwrap();
    conn.send_text(r#"{"type": "response.create"}"#).await.unwrap();
    let error = conn.next_event().await.unwrap_err();
    assert!(
        matches!(error, WsError::Protocol(_)),
        "a non-JSON frame must be a protocol error: {error:?}"
    );
    conn.close().await;

    let _ = timeout(Duration::from_secs(5), server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_non_json_frame_before_the_first_event_falls_back_to_https() {
    let (port, server) = serve(None, vec![Step::Text("not json".to_string()), Step::Silence]).await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    let out = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request(http_url(port)),
        &cancel,
        &mut http,
        &no_steer,
    )
    .await
    .unwrap();

    assert_eq!(out.transport, Transport::Http);
    assert_eq!(http.calls, 1);
    assert!(state.ws_off(), "a protocol failure before the first event is sticky");
    let detail = match out.fallback_events.first() {
        Some(Event::Log(line)) => line.clone(),
        other => panic!("expected the fall back log line, got {other:?}"),
    };
    assert!(
        detail.contains("WebSocket protocol failed (a WebSocket text frame was not JSON"),
        "unexpected detail: {detail}"
    );
    let _ = timeout(Duration::from_secs(5), server).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_handshake_falls_back_and_sets_ws_off() {
    let (port, server) = serve(Some(400), Vec::new()).await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    let out = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request(http_url(port)),
        &cancel,
        &mut http,
        &no_steer,
    )
    .await
    .unwrap();

    assert_eq!(out.transport, Transport::Http);
    assert_eq!(http.calls, 1);
    assert!(state.ws_off());
    assert_eq!(state.fallbacks(), 1);
    // `providers.Responses.body`, verbatim.
    let detail = match out.fallback_events.first() {
        Some(Event::Log(line)) => line.clone(),
        other => panic!("expected the fall back log line, got {other:?}"),
    };
    assert!(
        detail.ends_with("WebSocket mode refused (HTTP 400)."),
        "unexpected detail: {detail}"
    );
    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert!(record.requests.is_empty(), "a refused upgrade sends no request frame");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_closes_the_connection_without_a_leak() {
    let (port, server) = serve(None, vec![Step::Silence]).await;
    let mut conn = WsConn::connect(ws_url_at(port), &[]).await.unwrap();
    conn.send_text(r#"{"type": "response.create"}"#).await.unwrap();

    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        trigger.cancel();
    });
    // The timeout is the leak assertion: without the close the read would wait for the server.
    let error = timeout(Duration::from_secs(5), conn.next_event_with(&cancel))
        .await
        .expect("the cancelled read must return")
        .unwrap_err();
    assert!(matches!(error, WsError::Cancelled), "unexpected error: {error:?}");
    drop(conn);

    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert!(record.saw_close, "the peer must see the connection end");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_after_the_first_event_is_a_stream_failure_and_is_not_resent() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.output_item.done", "output_index": 0,
                        "item": {"type": "message", "id": "m0"}})),
            Step::Abort,
        ],
    )
    .await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    let error = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request(http_url(port)),
        &cancel,
        &mut http,
        &no_steer,
    )
    .await
    .unwrap_err();

    assert!(matches!(error, SocketError::Stream(_)), "unexpected error: {error:?}");
    assert_eq!(
        http.calls, 0,
        "a stream that already produced an event is not repeated over HTTPS"
    );
    assert!(!state.ws_off(), "a stream failure does not change the transport");
    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert_eq!(record.requests.len(), 1, "the request must be sent exactly once");
    assert_eq!(record.hosts.len(), 1, "no second connection may be dialed");
}

#[test]
fn steer_state_queues_early_text_and_drops_what_was_not_accepted() {
    let mut steer = SteerState::new();
    assert_eq!(steer.steer("first"), SteerSend::Early);
    let created = steer.on_created(Some("resp_1"));
    assert!(!created.continuation);
    assert_eq!(
        created.to_send,
        vec![SteerSend::Now {
            previous: "resp_1".to_string(),
            text: "first".to_string()
        }]
    );
    assert_eq!(steer.current(), Some("resp_1"));

    // Accepted text lands in `accepted`; a continuation consumes it into the transcript.
    steer.on_accepted();
    let continuation = steer.on_created(Some("resp_2"));
    assert!(continuation.continuation);
    assert_eq!(continuation.steered_in, vec!["first"]);
    assert!(!steer.has_work());

    // A steer whose frame failed is dropped from `pending` (`providers.Responses.send_ws.steer`).
    assert!(matches!(steer.steer("second"), SteerSend::Now { .. }));
    steer.on_failed();
    assert!(!steer.has_work());

    steer.close();
    assert_eq!(steer.steer("late"), SteerSend::Rejected);
}

#[test]
fn the_steer_frame_and_the_ws_url_match_upstream() {
    assert_eq!(
        ws_url("https://api.openai.com/v1/responses"),
        "wss://api.openai.com/v1/responses"
    );
    assert_eq!(
        ws_url("http://127.0.0.1:8080/v1/responses"),
        "ws://127.0.0.1:8080/v1/responses"
    );
    assert_eq!(ws_url("ws://already.websocket/x"), "ws://already.websocket/x");
    // Key order and default separators are `json.dumps`'s (`providers.Responses.steerable`).
    assert_eq!(
        steer_payload("resp_1", "hi \"there\""),
        r#"{"type": "response.steer", "previous_response_id": "resp_1", "input": "hi \"there\""}"#
    );
}

/// The socket path records the same request/response pair as HTTPS (`Agent.sending` is provider-independent).
#[tokio::test(flavor = "multi_thread")]
async fn a_socket_reply_is_written_to_the_call_trace() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.created", "response": {"id": "resp_1"}})),
            text(json!({"type": "response.output_item.done", "output_index": 0,
                        "item": {"type": "message", "id": "m0",
                                 "content": [{"type": "output_text", "text": "hi"}]}})),
            text(json!({"type": "response.completed",
                        "response": {"status": "completed", "usage": {"input_tokens": 11, "output_tokens": 7}}})),
            Step::Silence,
        ],
    )
    .await;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("freehand-ws-trace-{}-{nanos}", std::process::id()));
    let trace = std::sync::Arc::new(Mutex::new(Some(Trace::new(&dir).unwrap())));
    let cfg = SendConfig {
        provider: Provider::Responses,
        api_base: format!("http://127.0.0.1:{port}/v1"),
        model: Some("gpt-6.1-sol".to_string()),
        session_id: Some("0123456789abcdef0123456789abcdef".to_string()),
        config: json!({"mid_turn_steering": "on", "prompt_cache_key": false}),
        trace: Some(trace),
        ..SendConfig::default()
    };
    let items = vec![json!({"type": "message", "role": "user",
                             "content": [{"type": "input_text", "text": "hello"}]})];
    let out = send_with_steer(
        &items,
        &cfg,
        &[],
        &ReqwestHttp::new(json!({})),
        None,
        &mut TransportState::new(),
        &SteerQueue::new(),
        None,
    )
    .await
    .expect("a socket reply");
    assert_eq!(out.status, "completed");
    assert_eq!(out.usage["input_tokens"], json!(11));

    let reader = Reader::new(&dir).expect("the trace reads back");
    reader.verify().expect("request and response are consistent");
    assert!(reader.check(1));
    assert_eq!(reader.body(1).expect("the request goes back")["modal"], json!(null));
    assert_eq!(reader.output(1).expect("the response output")[0]["id"], json!("m0"));

    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert_eq!(record.requests.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `response.incomplete` is a finished-but-truncated reply: its `status` and `incomplete_details` must reach
/// `SendReply` over the socket exactly as over HTTPS (the turn's context-exhaustion check reads both). Hard-coding
/// `completed` here hid a full input window and let partial tool calls run.
#[tokio::test(flavor = "multi_thread")]
async fn an_incomplete_socket_response_keeps_its_status_and_details() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.created", "response": {"id": "resp_1"}})),
            text(json!({"type": "response.incomplete",
                        "response": {"id": "resp_1", "status": "incomplete",
                                     "incomplete_details": {"reason": "model_context_window_exceeded"},
                                     "usage": {"input_tokens": 11, "output_tokens": 7}}})),
            Step::Silence,
        ],
    )
    .await;
    let cfg = SendConfig {
        provider: Provider::Responses,
        api_base: format!("http://127.0.0.1:{port}/v1"),
        model: Some("gpt-6.1-sol".to_string()),
        session_id: Some("0123456789abcdef0123456789abcdef".to_string()),
        config: json!({"mid_turn_steering": "on", "prompt_cache_key": false}),
        ..SendConfig::default()
    };
    let items = vec![json!({"type": "message", "role": "user",
                             "content": [{"type": "input_text", "text": "hello"}]})];
    let out = send_with_steer(
        &items,
        &cfg,
        &[],
        &ReqwestHttp::new(json!({})),
        None,
        &mut TransportState::new(),
        &SteerQueue::new(),
        None,
    )
    .await
    .expect("an incomplete socket reply");
    assert_eq!(out.status, "incomplete");
    assert_eq!(
        out.incomplete_details
            .as_ref()
            .and_then(|details| details.get("reason")),
        Some(&json!("model_context_window_exceeded"))
    );
    assert_eq!(out.usage["input_tokens"], json!(11));
    let record = timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    assert_eq!(record.requests.len(), 1);
}

/// A service failure inside the socket stream keeps its structured `code`, raw body and retry-after all the way to
/// the call layer. Rebuilding it from `failure.message` used to erase the code and make `insufficient_quota` look
/// retryable.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_socket_stream_failure_keeps_its_code_and_raw_body() {
    let failure_body = json!({
        "type": "response.failed",
        "response": {
            "status": "failed",
            "error": {"code": "insufficient_quota", "message": "the plan is spent", "retry_after_ms": 2500}
        }
    });
    let (port, server) = serve(None, vec![text(failure_body), Step::Silence]).await;
    let cfg = SendConfig {
        provider: Provider::Responses,
        api_base: format!("http://127.0.0.1:{port}/v1"),
        model: Some("gpt-6.1-sol".to_string()),
        session_id: Some("0123456789abcdef0123456789abcdef".to_string()),
        config: json!({"mid_turn_steering": "on", "prompt_cache_key": false}),
        ..SendConfig::default()
    };
    let items = vec![json!({"type": "message", "role": "user",
                             "content": [{"type": "input_text", "text": "hello"}]})];
    let error = send_with_steer(
        &items,
        &cfg,
        &[],
        &ReqwestHttp::new(json!({})),
        None,
        &mut TransportState::new(),
        &SteerQueue::new(),
        None,
    )
    .await
    .expect_err("the service refused the response");
    assert_eq!(error.status(), 200);
    assert_eq!(
        error.code(),
        Some("insufficient_quota"),
        "code: {:?}, body: {:?}",
        error.code(),
        error.body()
    );
    assert!(
        error.body().contains("\"insufficient_quota\""),
        "raw body: {:?}",
        error.body()
    );
    assert_eq!(error.retry_after(), Some(2.5));
    assert!(
        !freehand_providers::retry::stream_failure_parts_retryable(error.code(), error.retry_after()),
        "insufficient_quota is terminal even though it arrived in a 200 stream"
    );
    let _ = timeout(Duration::from_secs(5), server).await;
}

/// `_StallWatch` on the socket (`providers._StallWatch`): a peer that sends nothing at all is cut at the limit and
/// reported as a stall, not left hanging until the person stops the turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_socket_stalls_at_the_limit() {
    let (port, server) = serve(None, vec![]).await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    let error = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request_with_stall(http_url(port), Duration::from_millis(150)),
        &cancel,
        &mut http,
        &no_steer,
    )
    .await
    .expect_err("a silent socket must stall");
    let text = error.to_string();
    assert!(text.contains("only keep-alives and no reply data"), "{text}");
    let _ = timeout(Duration::from_secs(5), server).await;
}

/// 0.2.0 (`providers._ResponseItems`): a `output_item.done` repeated for an index already reported replaces that
/// item. Appending instead doubled the item in the chain output — and the agent ran the same tool call twice
/// (#533/#570).
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_output_index_replaces_its_item_in_one_response() {
    let (port, server) = serve(
        None,
        vec![
            text(json!({"type": "response.created", "response": {"id": "resp_1"}})),
            text(json!({"type": "response.output_item.done", "output_index": 0,
                        "item": {"type": "function_call", "call_id": "c1", "name": "bash", "arguments": "{}"}})),
            // The same index again: a replayed item, not a second call.
            text(json!({"type": "response.output_item.done", "output_index": 0,
                        "item": {"type": "function_call", "call_id": "c1", "name": "bash",
                                 "arguments": "{\"cmd\":\"ls\"}"}})),
            text(json!({"type": "response.output_item.done", "output_index": 1,
                        "item": {"type": "message", "id": "m1"}})),
            text(json!({"type": "response.completed",
                        "response": {"id": "resp_1", "status": "completed",
                                     "usage": {"input_tokens": 3, "output_tokens": 2}}})),
            Step::Silence,
        ],
    )
    .await;
    let mut state = TransportState::new();
    let mut http = FakeHttp::new();
    let cancel = CancellationToken::new();
    let out = call_over_socket(
        &mut state,
        Some(WsSetting::On),
        true,
        &request(http_url(port)),
        &cancel,
        &mut http,
        &no_steer,
    )
    .await
    .unwrap();

    assert_eq!(
        out.reply.items.len(),
        2,
        "the repeat replaced index 0 instead of adding a third item"
    );
    let first: serde_json::Value = serde_json::from_str(&out.reply.items[0]).unwrap();
    let second: serde_json::Value = serde_json::from_str(&out.reply.items[1]).unwrap();
    assert_eq!(
        first["arguments"], "{\"cmd\":\"ls\"}",
        "the last event for the index wins"
    );
    assert_eq!(second, json!({"type": "message", "id": "m1"}));
    let _ = timeout(Duration::from_secs(5), server).await;
}
