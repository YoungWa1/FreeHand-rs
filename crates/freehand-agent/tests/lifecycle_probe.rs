use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

#[test]
fn second_client_on_same_session_does_not_wait_for_trace_lock() {
    let root = std::env::temp_dir().join(format!("freehand-lifecycle-probe-{}", std::process::id()));
    let session = root.join("sessions").join("20261223-160000-probe");
    std::fs::create_dir_all(&session).unwrap();
    let cfg = json!({"provider": "openai-responses", "model": "gpt-6"});
    let first = freehand_agent::send_client::build_client_for_session(&cfg, "sid", &session, None).unwrap();
    let started = Instant::now();
    let second = freehand_agent::send_client::build_client_for_session(&cfg, "sid", &session, None).unwrap();
    let elapsed = started.elapsed();
    drop(first);
    drop(second);
    let _ = std::fs::remove_dir_all(&root);
    assert!(elapsed < Duration::from_secs(1), "second build waited {elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_closes_the_loopback_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_util::sync::CancellationToken;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let closed = Arc::new(AtomicUsize::new(0));
    let closed_server = Arc::clone(&closed);
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        let frame = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"a\"}\n\n";
        let chunk = format!("{:x}\r\n{}\r\n", frame.len(), frame);
        socket.write_all(chunk.as_bytes()).await.unwrap();
        socket.flush().await.unwrap();
        // wait for the client to close: read returns 0 / error
        let mut tmp = [0u8; 1024];
        match tokio::time::timeout(Duration::from_secs(4), socket.read(&mut tmp)).await {
            Ok(Ok(0)) | Ok(Err(_)) => closed_server.store(1, Ordering::SeqCst),
            _ => {}
        }
    });

    let cfg = json!({
        "provider": "openai-responses",
        "model": "gpt-6",
        "api_base": format!("http://127.0.0.1:{port}"),
        "api_key_env": "FREEHAND_LIFECYCLE_KEY",
        "stream": true,
    });
    std::env::set_var("FREEHAND_LIFECYCLE_KEY", "sk-test");
    let client = freehand_agent::send_client::build_client(&cfg, "0123456789abcdef0123456789abcdef").unwrap();
    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        trigger.cancel();
    });
    let started = Instant::now();
    let result = client.call_streaming_cancellable(&[], &cfg, None, Some(token)).await;
    let elapsed = started.elapsed();
    eprintln!(
        "cancelled returned after {elapsed:?} err={} detail={}",
        result.is_err(),
        result.as_ref().err().map(|e| e.message.clone()).unwrap_or_default()
    );
    let server_done = tokio::time::timeout(Duration::from_secs(8), server).await;
    eprintln!(
        "server_done={:?} closed={}",
        server_done.is_ok(),
        closed.load(Ordering::SeqCst)
    );
    assert!(result.is_err(), "cancelled call must fail");
    assert!(elapsed < Duration::from_secs(2), "cancel took {elapsed:?}");
    assert_eq!(
        closed.load(Ordering::SeqCst),
        1,
        "server never saw the connection close"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_before_response_headers_closes_the_loopback_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_util::sync::CancellationToken;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let closed = Arc::new(AtomicUsize::new(0));
    let closed_server = Arc::clone(&closed);
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let queued = socket.write_all(b"").await;
        let _ = queued;
        let mut tmp = [0u8; 1024];
        match tokio::time::timeout(Duration::from_secs(4), socket.read(&mut tmp)).await {
            Ok(Ok(0)) | Ok(Err(_)) => closed_server.store(1, Ordering::SeqCst),
            _ => {}
        }
    });

    std::env::set_var("FREEHAND_LIFECYCLE_KEY", "sk-test");
    let cfg = json!({
        "provider": "openai-responses",
        "model": "gpt-6",
        "api_base": format!("http://127.0.0.1:{port}"),
        "api_key_env": "FREEHAND_LIFECYCLE_KEY",
        "stream": true,
    });
    let client = freehand_agent::send_client::build_client(&cfg, "0123456789abcdef0123456789abcdef").unwrap();
    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        trigger.cancel();
    });
    let started = Instant::now();
    let result = client.call_streaming_cancellable(&[], &cfg, None, Some(token)).await;
    let elapsed = started.elapsed();
    let server_done = tokio::time::timeout(Duration::from_secs(3), server).await;
    eprintln!(
        "pending-header cancel elapsed={elapsed:?} err={} detail={} server_done={} closed={}",
        result.is_err(),
        result.as_ref().err().map(|e| e.message.clone()).unwrap_or_default(),
        server_done.is_ok(),
        closed.load(Ordering::SeqCst)
    );
    assert!(result.is_err());
    assert!(elapsed < Duration::from_secs(2));
    assert_eq!(
        closed.load(Ordering::SeqCst),
        1,
        "server never saw the connection close"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_turn_cancel_closes_the_loopback_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let closed = Arc::new(AtomicUsize::new(0));
    let closed_server = Arc::clone(&closed);
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        let frame = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"a\"}\n\n";
        let chunk = format!("{:x}\r\n{}\r\n", frame.len(), frame);
        socket.write_all(chunk.as_bytes()).await.unwrap();
        socket.flush().await.unwrap();
        let mut tmp = [0u8; 1024];
        match tokio::time::timeout(Duration::from_secs(4), socket.read(&mut tmp)).await {
            Ok(Ok(0)) | Ok(Err(_)) => closed_server.store(1, Ordering::SeqCst),
            _ => {}
        }
    });

    std::env::set_var("FREEHAND_LIFECYCLE_KEY", "sk-test");
    let cfg = json!({
        "provider": "openai-responses",
        "model": "gpt-6",
        "api_base": format!("http://127.0.0.1:{port}"),
        "api_key_env": "FREEHAND_LIFECYCLE_KEY",
        "stream": true,
        "max_turns": 1,
    });
    let dir = std::env::temp_dir().join(format!("freehand-agent-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut agent = freehand_agent::agent::Agent::open(&dir, cfg.clone()).unwrap();
    agent.headless = false;
    let control = agent.control.clone();
    let client = freehand_agent::send_client::build_client(&cfg, "0123456789abcdef0123456789abcdef").unwrap();
    agent.submit_with_images("hello", vec![]).unwrap();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        control.cancel();
    });
    let started = Instant::now();
    let outcome = agent.run_interactive(client).await;
    let elapsed = started.elapsed();
    let server_done = tokio::time::timeout(Duration::from_secs(3), server).await;
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!(
        "agent outcome status={} elapsed={elapsed:?} server_done={} closed={}",
        outcome.status(),
        server_done.is_ok(),
        closed.load(Ordering::SeqCst)
    );
    assert_eq!(outcome.status(), "cancelled");
    assert!(elapsed < Duration::from_secs(2), "turn cancel took {elapsed:?}");
    assert_eq!(
        closed.load(Ordering::SeqCst),
        1,
        "server never saw the connection close"
    );
}
