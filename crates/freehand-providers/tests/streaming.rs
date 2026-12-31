//! D3: a streamed reply reaches the observer **before** the body is complete.
//!
//! A tiny local HTTP server writes one SSE frame, then waits for the observer to report it before writing the next.
//! A full-body read would deadlock here (the server never finishes until it hears about frame 1), so this test fails
//! if `send_with_observer` ever goes back to `reply.text()`.

use std::sync::Arc;
use std::time::Duration;

#[path = "fake_server.rs"]
mod fake_server;

use fake_server::{FakeServer, Script};
use freehand_providers::provider::Provider;
use freehand_providers::retry::stream_failure_parts_retryable;
use freehand_providers::send::{send_with_observer, ReqwestHttp, SendConfig, StreamObserver};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::unbounded_channel;

#[tokio::test(flavor = "multi_thread")]
async fn a_streamed_frame_reaches_the_observer_before_the_body_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, mut seen_rx) = unbounded_channel::<()>();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        socket.write_all(head.as_bytes()).await.unwrap();
        socket
            .write_all(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"a\"}\n\n")
            .await
            .unwrap();
        socket.flush().await.unwrap();
        // The rest is only written once the observer has already seen frame 1.
        let prompt = tokio::time::timeout(Duration::from_secs(5), seen_rx.recv()).await;
        assert!(
            prompt.is_ok() && prompt.unwrap().is_some(),
            "the observer never saw the first frame"
        );
        socket
            .write_all(
                b"data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{}}}\n\n",
            )
            .await
            .unwrap();
        socket.flush().await.unwrap();
    });

    let url = format!("http://127.0.0.1:{port}");
    let cfg = SendConfig::new(Provider::Responses, json!({"model": "gpt-6", "api_base": url}));
    let http = ReqwestHttp::new(cfg.config.clone());
    let observer: StreamObserver = {
        let seen_tx = seen_tx.clone();
        Arc::new(move |kind: &str, _data: serde_json::Value| {
            if kind == "response.output_text.delta" {
                let _ = seen_tx.send(());
            }
        })
    };

    let reply = send_with_observer(&[], &cfg, &[], &http, Some(observer))
        .await
        .expect("send");
    assert_eq!(reply.status, "completed");
    server.await.expect("server");
}

/// Anthropic too: the relay's `response.output_text.delta` has to arrive while the server still holds the tail.
#[tokio::test(flavor = "multi_thread")]
async fn an_anthropic_frame_reaches_the_observer_before_the_body_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, mut seen_rx) = unbounded_channel::<()>();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        socket.write_all(head.as_bytes()).await.unwrap();
        for frame in [
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-x\",\"usage\":{\"input_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"a\"}}\n\n",
        ] {
            socket.write_all(frame.as_bytes()).await.unwrap();
        }
        socket.flush().await.unwrap();
        let prompt = tokio::time::timeout(Duration::from_secs(5), seen_rx.recv()).await;
        assert!(
            prompt.is_ok() && prompt.unwrap().is_some(),
            "the observer never saw the first frame"
        );
        for frame in [
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ] {
            socket.write_all(frame.as_bytes()).await.unwrap();
        }
        socket.flush().await.unwrap();
    });

    let url = format!("http://127.0.0.1:{port}");
    std::env::set_var("FREEHAND_TEST_ANTHROPIC_KEY", "sk-ant-test");
    let cfg = SendConfig::new(
        Provider::Anthropic,
        json!({"model": "claude-x", "api_base": url, "stream": true, "api_key_env": "FREEHAND_TEST_ANTHROPIC_KEY"}),
    );
    let http = ReqwestHttp::new(cfg.config.clone());
    let observer: StreamObserver = {
        let seen_tx = seen_tx.clone();
        Arc::new(move |kind: &str, _data: serde_json::Value| {
            if kind == "response.output_text.delta" {
                let _ = seen_tx.send(());
            }
        })
    };

    let reply = send_with_observer(&[], &cfg, &[], &http, Some(observer))
        .await
        .expect("send");
    assert_eq!(reply.status, "completed");
    server.await.expect("server");
}
/// 0.1.5: keep-alives keep the socket alive but do not keep a reply-less stream alive forever. The regular read
/// timeout is 50 ms and keep-alives arrive every 15 ms, so only the reply-data deadline can end this request.
#[tokio::test(flavor = "multi_thread")]
async fn keepalives_do_not_hide_a_stalled_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        loop {
            if socket.write_all(b": keep-alive\n\n").await.is_err() || socket.flush().await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    });

    let url = format!("http://127.0.0.1:{port}");
    let cfg = SendConfig::new(
        Provider::Responses,
        json!({"model": "gpt-6", "api_base": url, "stream": true, "stream_idle_timeout_ms": 50}),
    );
    let http = ReqwestHttp::new(cfg.config.clone());
    let error = send_with_observer(&[], &cfg, &[], &http, None)
        .await
        .expect_err("a stream with no reply data must stall");
    // The headers arrived, so this is a *stream* failure, not a connection failure (`agent.Agent._send_request`,
    // `:1311-1314`): the status-200 marker is what puts it on the stream budget in `turn.rs`. Reporting `0` here
    // would put a half-consumed stream on the connection layer, which retries without a limit.
    assert_eq!(error.status(), 200);
    assert!(
        error.body().contains("only keep-alives and no reply data"),
        "{}",
        error.body()
    );
    server.abort();
}

/// An `error` SSE event is a terminal frame: the read loop must stop and return the stream failure at once, not
/// wait for the stall timeout while the service keeps the connection alive with keep-alives.
#[tokio::test(flavor = "multi_thread")]
async fn an_error_event_ends_the_stream_without_waiting_for_the_stall_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        socket
            .write_all(b"event: error\ndata: {\"type\":\"error\",\"code\":\"server_error\",\"message\":\"boom\"}\n\n")
            .await
            .unwrap();
        socket.flush().await.unwrap();
        loop {
            if socket.write_all(b": keep-alive\n\n").await.is_err() || socket.flush().await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    });

    let url = format!("http://127.0.0.1:{port}");
    let cfg = SendConfig::new(
        Provider::Responses,
        json!({"model": "gpt-6", "api_base": url, "stream": true, "stream_idle_timeout_ms": 600_000}),
    );
    let http = ReqwestHttp::new(cfg.config.clone());
    let error = tokio::time::timeout(Duration::from_secs(3), send_with_observer(&[], &cfg, &[], &http, None))
        .await
        .expect("an error event must terminate the stream at once, not at the stall timeout")
        .expect_err("the service reported a stream error");
    assert_eq!(error.status(), 200);
    assert!(
        !error.body().contains("only keep-alives and no reply data"),
        "an error event must not surface as a stall: {}",
        error.body()
    );
    assert!(
        error.body().contains("server_error"),
        "the stream error keeps the service code: {}",
        error.body()
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anthropic_body_read_timeout_is_a_retryable_stream_interruption() {
    let server = FakeServer::start(
        Script::sse(
            "event: message_start\n\
             data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-x\",\"usage\":{}}}\n\n",
        )
        .segment_body(
            b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec(),
            Duration::from_millis(250),
        ),
    )
    .await;
    let mut cfg = SendConfig::new(
        Provider::Anthropic,
        json!({
            "model": "claude-x",
            "api_base": server.url(),
            "stream": true,
            "stream_idle_timeout_ms": 40,
        }),
    );
    cfg.api_key = Some("sk-ant-test".into());
    let http = ReqwestHttp::new(cfg.config.clone());
    let error = send_with_observer(&[], &cfg, &[], &http, None)
        .await
        .expect_err("the stream read timed out");

    assert_eq!(error.status(), 200);
    assert!(error.body().contains("ReadTimeout"), "{}", error.body());
    assert!(stream_failure_parts_retryable(error.code(), error.retry_after()));
}

#[tokio::test]
async fn an_anthropic_protocol_error_is_a_retryable_stream_interruption() {
    let server = FakeServer::start(Script::sse(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":}\n\n",
    ))
    .await;
    let mut cfg = SendConfig::new(
        Provider::Anthropic,
        json!({"model": "claude-x", "api_base": server.url(), "stream": true}),
    );
    cfg.api_key = Some("sk-ant-test".into());
    let http = ReqwestHttp::new(cfg.config.clone());
    let error = send_with_observer(&[], &cfg, &[], &http, None)
        .await
        .expect_err("the stream event is not JSON");

    assert_eq!(error.status(), 200);
    assert!(error.body().contains("not valid JSON"), "{}", error.body());
    assert!(stream_failure_parts_retryable(error.code(), error.retry_after()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_frame_reaches_the_observer_before_the_body_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, mut seen_rx) = unbounded_channel::<()>();

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        socket.write_all(head.as_bytes()).await.unwrap();
        socket
            .write_all(
                b"data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":null}]}\n\n",
            )
            .await
            .unwrap();
        socket.flush().await.unwrap();
        let prompt = tokio::time::timeout(Duration::from_secs(5), seen_rx.recv()).await;
        assert!(
            prompt.is_ok() && prompt.unwrap().is_some(),
            "the observer never saw the first frame"
        );
        socket
            .write_all(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
            .await
            .unwrap();
        socket.flush().await.unwrap();
    });

    let url = format!("http://127.0.0.1:{port}");
    let cfg = SendConfig::new(Provider::Chat, json!({"model": "m", "api_base": url, "stream": true}));
    let http = ReqwestHttp::new(cfg.config.clone());
    let observer: StreamObserver = {
        let seen_tx = seen_tx.clone();
        Arc::new(move |kind: &str, _data: serde_json::Value| {
            if kind == "response.output_text.delta" {
                let _ = seen_tx.send(());
            }
        })
    };

    let reply = send_with_observer(&[], &cfg, &[], &http, Some(observer))
        .await
        .expect("send");
    assert_eq!(reply.status, "completed");
    server.await.expect("server");
}
