//! Panel integration tests: a real loopback socket, the four request checks and the one-time page token.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_superagent::config::SuperAgentConfig;
use freehand_superagent::engine::Engine;
use freehand_superagent::panel;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn temp_state_dir(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("fh-sa-panel-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

async fn raw(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn panel_rejects_bad_host_origin_content_type_and_bearer() {
    let dir = temp_state_dir("auth");
    let engine = Engine::open(&dir, SuperAgentConfig::default(), 1.0).unwrap();
    let handle = panel::start(Arc::clone(&engine), 0).await.unwrap();
    let port = handle.port;
    let token = handle.token.clone();
    let good = format!("GET /api/superagent/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n");
    let response = raw(port, &good).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("\"ok\":true"));
    assert!(response.to_lowercase().contains("content-security-policy"));
    assert!(response.to_lowercase().contains("cache-control: no-store"));
    let overview = format!("GET /api/superagent/overview HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n");
    let response = raw(port, &overview).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("\"serverNow\":"), "{response}");
    assert!(response.contains("\"groups\":{}"), "{response}");
    let bad_host = format!("GET /api/superagent/ping HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n");
    assert!(raw(port, &bad_host).await.starts_with("HTTP/1.1 403"));
    let bad_origin = format!("GET /api/superagent/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n");
    assert!(raw(port, &bad_origin).await.starts_with("HTTP/1.1 403"));
    let no_auth = format!("GET /api/superagent/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let refused = raw(port, &no_auth).await;
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(!refused.contains(&token));
    let post_no_ct = format!("POST /api/superagent/executor/pause HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{{\"paused\":true}}");
    assert!(raw(port, &post_no_ct).await.starts_with("HTTP/1.1 403"));
    let body = "{\"paused\":true}";
    let post_ok = format!("POST /api/superagent/executor/pause HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
    let response = raw(port, &post_ok).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("\"paused\":true"));
    assert!(engine.is_paused());
    let page = format!("GET /?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let response = raw(port, &page).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("<!doctype html>"));
    let js = format!("GET /panel.js HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    assert!(raw(port, &js).await.starts_with("HTTP/1.1 200"));
    handle.task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
