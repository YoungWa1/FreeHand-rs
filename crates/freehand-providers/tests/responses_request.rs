//! M2 reconciliation for the Responses request body, plus the fake server the transport tests use.
//!
//! The fixture `tests/fixtures/providers_responses_request.json` is generated from the Python runtime itself, not
//! written by hand: run `python tests/fixtures/gen_responses_request.py` with a Python that imports the upstream
//! source. Its body does:
//!
//! ```text
//! sys.path.insert(0, r"E:\Agent\FreeHand\src")
//! from freehand.runtime import providers
//! class Agent: pass
//! a = Agent(); a.cfg = case["cfg"]; a.items = case["items"]
//! a.prompt = case["cfg"]["prompt"]; a.tools = case["tools"]
//! a.meta = {"session_id": case["cfg"]["session_id"]}
//! entry["expected"] = providers.Responses().body(a, case["plan"])
//! entry["cfg"] = {**case["cfg"], "plan": case["plan"]}   # Rust takes only (items, cfg, tools)
//! ```
//!
//! The `plan` flag rides in `cfg["plan"]` because the Rust signature is `(items, cfg, tools)`.

#[path = "fake_server.rs"]
mod fake_server;

use std::time::{Duration, Instant};

use fake_server::{FakeServer, Script};
use freehand_providers::responses::request_body;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
mod common;

use common::*;

fn fixtures() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/providers_responses_request.json"
    );
    let text = std::fs::read_to_string(path).expect("fixture file");
    serde_json::from_str(&text).expect("fixture is JSON")
}

#[test]
fn request_body_matches_the_python_fixture_case_by_case() {
    let fixtures = fixtures();
    let cases = fixtures["cases"].as_array().expect("cases");
    assert!(cases.len() >= 2, "at least the default and the request_extra cases");
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let cfg = &case["cfg"];
        let items = case["items"].as_array().expect("items");
        let tools = case["tools"].as_array().expect("tools");
        let expected = &case["expected"];
        let actual = request_body(items, cfg, tools);
        assert_same(&actual, expected, name);
    }
}

#[test]
fn the_default_body_carries_the_upstream_values() {
    let fixtures = fixtures();
    let case = fixtures["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "default")
        .expect("default case");
    let body = request_body(
        case["items"].as_array().unwrap(),
        &case["cfg"],
        case["tools"].as_array().unwrap(),
    );

    assert_eq!(body["store"], false);
    assert_eq!(body["include"], serde_json::json!(["reasoning.encrypted_content"]));
    assert_eq!(body["reasoning"]["effort"], "medium");
    assert_eq!(body["parallel_tool_calls"], true);
    assert_eq!(body["stream"], true);
    assert_eq!(body["prompt_cache_key"], "sess-0001");
    assert_eq!(body["model"], "gpt-6-astra");
    assert!(body.get("max_output_tokens").is_none());

    // `sendable` dropped the reasoning item without encrypted_content, and ids are gone from the rest.
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 5);
    assert!(input.iter().all(|it| it.get("id").is_none()));
    assert_eq!(input[1]["type"], "reasoning");
    assert_eq!(input[1]["encrypted_content"], "gAAA");
    assert_eq!(input[0]["content"][0]["text"], "hello");
}

#[test]
fn service_tier_is_sent_verbatim_and_keeps_upstreams_position() {
    // R-02 (`providers.get`): `if cfg.get("service_tier") is not None`, inserted right after `stream`.
    let fixtures = fixtures();
    let case = fixtures["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "service_tier_priority")
        .expect("service_tier case");
    let body = request_body(
        case["items"].as_array().unwrap(),
        &case["cfg"],
        case["tools"].as_array().unwrap(),
    );
    assert_eq!(body["service_tier"], "priority");
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "model",
            "instructions",
            "input",
            "tools",
            "parallel_tool_calls",
            "reasoning",
            "store",
            "include",
            "stream",
            "service_tier",
            "prompt_cache_key"
        ]
    );

    // `null` is "not set": the field is absent, not sent as null.
    let null = fixtures["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "service_tier_null")
        .expect("null service_tier case");
    let body = request_body(
        null["items"].as_array().unwrap(),
        &null["cfg"],
        null["tools"].as_array().unwrap(),
    );
    assert!(body.get("service_tier").is_none());
}

#[test]
fn request_extra_is_not_merged_by_responses() {
    // `providers.Responses.body` merges request_extra in Chat.body only; Responses.body has no such line. The
    // fixture case supplies one precisely to pin that difference down.
    let fixtures = fixtures();
    let case = fixtures["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "request_extra_and_max_output_tokens")
        .expect("request_extra case");
    assert_eq!(case["cfg"]["request_extra"]["temperature"], 0.2);
    let body = request_body(
        case["items"].as_array().unwrap(),
        &case["cfg"],
        case["tools"].as_array().unwrap(),
    );
    assert!(
        body.get("temperature").is_none(),
        "request_extra must not leak into Responses"
    );
    assert!(body.get("tool_choice").is_none());
    assert_eq!(body["max_output_tokens"], 4096);
    assert_eq!(body["reasoning"]["summary"], "auto");
    assert_eq!(body["stream"], false);
    // The accounts prefix renames the model the way deployment() does.
    assert_eq!(body["model"], "gw/gpt-6-astra@team-a");
}

/// One HTTP/1.1 POST of `body` to `/responses`, read to EOF.
fn post_request(body: &Value) -> String {
    let json = serde_json::to_string(body).unwrap();
    format!(
        "POST /responses HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
         Authorization: Bearer test-token\r\nContent-Length: {}\r\n\r\n{}",
        json.len(),
        json
    )
}

async fn exchange(addr: std::net::SocketAddr, request: &str) -> Vec<u8> {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write request");
    let mut out = Vec::new();
    stream.read_to_end(&mut out).await.expect("read reply");
    out
}

fn split_reply(raw: &[u8]) -> (String, &[u8]) {
    let text = String::from_utf8_lossy(raw);
    let split = text.find("\r\n\r\n").expect("reply head");
    (text[..split].to_string(), &raw[split + 4..])
}

#[tokio::test]
async fn fake_server_records_the_request_bytes_and_returns_the_script() {
    let sse = "event: response.completed\ndata: {\"status\":\"completed\"}\n\n";
    let srv = FakeServer::start(Script::sse(sse)).await;

    let fixtures = fixtures();
    let case = &fixtures["cases"][0];
    let body = request_body(
        case["items"].as_array().unwrap(),
        &case["cfg"],
        case["tools"].as_array().unwrap(),
    );
    let body_json = serde_json::to_string(&body).unwrap();
    let request = post_request(&body);
    let raw = exchange(srv.addr(), &request).await;

    assert!(srv.wait_for_requests(1, Duration::from_secs(2)).await);
    let recorded = srv.request_text(0).expect("one recorded request");
    assert!(recorded.starts_with("POST /responses HTTP/1.1\r\n"), "{recorded}");
    assert!(recorded.contains("Content-Type: application/json"));
    assert!(recorded.contains("Authorization: Bearer test-token"));
    assert!(recorded.contains(&format!("Content-Length: {}", body_json.len())));
    assert!(recorded.ends_with(&body_json), "the body must arrive verbatim");
    assert_eq!(recorded.as_str(), request);

    let (head, reply_body) = split_reply(&raw);
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(head.contains("Content-Type: text/event-stream"), "{head}");
    assert_eq!(reply_body, sse.as_bytes());
}

#[tokio::test]
async fn a_script_with_delays_is_written_in_segments() {
    let srv = FakeServer::start(
        Script::new()
            .segment_body("event: response.created\r\n", Duration::ZERO)
            .segment_body("\r\n", Duration::from_millis(30))
            .segment_body("data: {\"a\":1}\r\n\r\n", Duration::ZERO),
    )
    .await;

    let started = Instant::now();
    let raw = exchange(srv.addr(), &post_request(&serde_json::json!({"stream": true}))).await;
    let elapsed = started.elapsed();

    let (_, body) = split_reply(&raw);
    assert_eq!(body, b"event: response.created\r\n\r\ndata: {\"a\":1}\r\n\r\n");
    assert!(
        elapsed >= Duration::from_millis(25),
        "the delay must actually be waited, took {elapsed:?}"
    );
}

#[tokio::test]
async fn a_truncated_script_stops_halfway_through_the_reply() {
    let sse = format!("data: {}\n\n", "x".repeat(400));
    let srv = FakeServer::start(Script::sse(sse.clone()).truncate_at(120)).await;

    let raw = exchange(srv.addr(), &post_request(&serde_json::json!({"stream": true}))).await;
    assert!(
        raw.len() < 120 + 20,
        "only the truncated prefix arrives, got {}",
        raw.len()
    );
    assert!(
        !raw.windows(sse.len()).any(|w| w == sse.as_bytes()),
        "the cut must lose the tail"
    );
    assert!(String::from_utf8_lossy(&raw).starts_with("HTTP/1.1 200 OK"));
}
