//! A-M2-01 … A-M2-12: the record/replay reconciliation bench.
//!
//! Each test reads a fixture under `tests/replay/` (built by `build_fixtures.py`),
//! runs our real code against a local fake server that answers *from that
//! fixture*, and compares both halves of the wire:
//!
//! * the request bytes we send (body via `jsonpy::dumps_ascii`, headers via
//!   `send::request_headers` plus the raw bytes the fake server recorded), and
//! * the reply our assembler produces (items / usage / reasoning / tool_calls /
//!   status), or the exact error text when the stream is meant to fail.
//!
//! The *request* fixtures were already dumped from the Python runtime — this
//! bench reuses them instead of hand-writing another copy:
//! `tests/fixtures/providers_responses_request.json`,
//! `tests/fixtures/chat_request.json`,
//! `tests/fixtures/anthropic_request.json`.
//! The SSE/retry/header/WS fixtures are new (`tests/replay/*.json`) because the
//! repository had no recorded *response* bodies; their expectations mirror the
//! Python line numbers cited in each scenario's `source` field.
//!
//! Every test name carries the acceptance id it discharges (`a_m2_01_…`), which
//! is the mapping `tools/acceptance.py` checks before it runs this file.

#[path = "fake_server.rs"]
mod fake_server;

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fake_server::{FakeServer, Script};
use freehand_providers::anthropic;
use freehand_providers::calltrace::{self, Reader, BLOBS_FILE, REQUESTS_FILE};
use freehand_providers::chat::{self, StreamState};
use freehand_providers::jsonpy;
use freehand_providers::provider::Provider;
use freehand_providers::responses;
use freehand_providers::send::{self, SendConfig, SendReply};
use freehand_providers::sse;
use freehand_providers::transport::{post_json_with, post_stream_with, BodyError, RetryLog, RetryPolicy, USER_AGENT};
use freehand_providers::ws::{
    Event, HttpTransport, Reply, Request, Transport, TransportState, Usage, WsError, WsSetting, WsTransport,
};
use freehand_providers::ModelError;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REPLAY_DIR: &str = "tests/replay";
const FIXTURE_DIR: &str = "tests/fixtures";

fn repo_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn load(rel: &str) -> Value {
    let path = repo_path(rel);
    let text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("parse {}: {err}", path.display()))
}

fn replay(name: &str) -> Value {
    load(&format!("{REPLAY_DIR}/{name}"))
}

/// A fixture case from one of the provider request files, by case name.
fn fixture_case(file: &str, name: &str) -> Value {
    let fixtures = load(&format!("{FIXTURE_DIR}/{file}"));
    fixtures["cases"]
        .as_array()
        .unwrap_or_else(|| panic!("{file} has cases"))
        .iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("{file} has case {name}"))
        .clone()
}

/// Turn a `streams.json` scene into the script the fake server sends: either the
/// recorded socket writes (chunks), or an `events` list spelled back into SSE.
fn scene_script(scene: &Value) -> Script {
    if let Some(chunks) = scene.get("chunks").and_then(Value::as_array) {
        let mut script = Script::new();
        for chunk in chunks {
            let text = chunk.as_str().unwrap_or_else(|| panic!("a chunk is a string"));
            // A small delay makes the client observe each recorded write as its
            // own chunk, which is the point of a chunked fixture.
            script = script.segment_body(text.as_bytes().to_vec(), Duration::from_millis(2));
        }
        return script;
    }
    let events = scene["events"]
        .as_array()
        .unwrap_or_else(|| panic!("scene has chunks or events"));
    let mut body = String::new();
    for pair in events {
        let name = pair[0].as_str().expect("event name");
        let data = serde_json::to_string(&pair[1]).expect("event payload");
        body.push_str(&format!("event: {name}\ndata: {data}\n\n"));
    }
    Script::sse(body)
}

fn send_config(provider: Provider, api_base: &str, config: Value, key: Option<&str>) -> SendConfig {
    SendConfig {
        provider,
        api_base: api_base.to_string(),
        api_key: key.map(str::to_string),
        config: match config {
            Value::Object(map) => Value::Object(map),
            other => panic!("config must be an object, got {other}"),
        },
        ..SendConfig::default()
    }
}

/// Send one scene through the production path (`send::send`) and return the reply.
async fn send_scene(
    scene_name: &str,
    provider: Provider,
    config: Value,
    key: Option<&str>,
    items: &[Value],
    tools: &[Value],
) -> Result<SendReply, ModelError> {
    let streams = replay("streams.json");
    let script = scene_script(&streams["scenes"][scene_name]);
    let srv = FakeServer::start(script).await;
    let cfg = send_config(provider, srv.url(), config, key);
    send::send(items, &cfg, tools, &send::ReqwestHttp::new(json!({}))).await
}

// ----------------------------------------------------------------------------------------------------------------------
// The raw HTTP/1.1 request the fake server recorded.

struct Sent {
    head: String,
    body: String,
}

fn parse_request(raw: &[u8]) -> Sent {
    let text = String::from_utf8_lossy(raw).into_owned();
    let split = text
        .find("\r\n\r\n")
        .unwrap_or_else(|| panic!("request has a head: {text:?}"));
    Sent {
        head: text[..split].to_string(),
        body: text[split + 4..].to_string(),
    }
}

fn sent_header(sent: &Sent, name: &str) -> Option<String> {
    sent.head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
    })
}

/// The `Retry-After`-friendly tight policy: exact waits, no jitter.
fn tight(max_retries: u32) -> RetryPolicy {
    RetryPolicy {
        max_retries,
        scale: 0.001,
        jitter: false,
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A replay server that serves one script per connection, in order (retry cases).

struct Sequenced {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl Sequenced {
    async fn start(scripts: Vec<Script>) -> Self {
        assert!(!scripts.is_empty(), "a server needs at least one script");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let accept = tokio::spawn(async move {
            let mut index = 0usize;
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let script = scripts[index.min(scripts.len() - 1)].clone();
                index += 1;
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    loop {
                        match stream.read(&mut tmp).await {
                            Ok(0) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                if request_complete(&buf) {
                                    break;
                                }
                            }
                            Err(_) => return,
                        }
                    }
                    log.lock().unwrap().push(buf);
                    let body = {
                        let mut body = Vec::new();
                        for segment in &script.segments {
                            body.extend_from_slice(&segment.bytes);
                        }
                        body
                    };
                    let mut head = format!("HTTP/1.1 {} OK\r\n", script.status);
                    for (name, value) in &script.headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { addr, requests, accept }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Drop for Sequenced {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Whether the buffered bytes already hold a full request (head complete, body at its Content-Length).
fn request_complete(buf: &[u8]) -> bool {
    let Some(head_end) = buf.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())
            .flatten()
    });
    match length {
        Some(length) => buf.len() >= head_end + 4 + length,
        None => true,
    }
}

fn script_from_reply(reply: &Value) -> Script {
    let status = reply["status"].as_u64().expect("status") as u16;
    let body = reply["body"].as_str().expect("body").to_string();
    let mut script = Script::json(body).status(status);
    if let Some(headers) = reply["headers"].as_array() {
        for pair in headers {
            script = script.header(
                pair[0].as_str().expect("header name"),
                pair[1].as_str().expect("header value"),
            );
        }
    }
    script
}

// ======================================================================================================================
// A-M2-01: the request body we send and the reply we assemble both match the fixture.

#[tokio::test]
async fn a_m2_01_request_bytes_and_reply_payloads_round_trip() {
    let streams = replay("streams.json");

    // 1. Request bytes: the three provider builders against the Python-dumped fixtures.
    let requests = [
        (Provider::Responses, "providers_responses_request.json", "default"),
        (Provider::Chat, "chat_request.json", "default"),
        (Provider::Anthropic, "anthropic_request.json", "text"),
    ];
    for (provider, file, case_name) in requests {
        let case = fixture_case(file, case_name);
        let items = case["items"].as_array().expect("items");
        let tools = case["tools"].as_array().expect("tools");
        let expected = &case["expected"];
        let body = match provider {
            Provider::Responses => responses::request_body(items, &case["cfg"], tools),
            Provider::Chat => chat::request_body(items, &case["cfg"], tools),
            Provider::Anthropic => anthropic::request_body(items, &case["cfg"], tools),
            // Copilot's body goes to the SDK adapter, not on the wire; its own test asserts the bytes.
            Provider::Copilot => continue,
        };
        // Field-by-field, then byte-for-byte in Python's spelling (`json.dumps`).
        assert_eq!(&body, expected, "{file}#{case_name}: request body");
        assert_eq!(
            jsonpy::dumps_ascii(&body),
            jsonpy::dumps_ascii(expected),
            "{file}#{case_name}: request bytes"
        );

        // And those bytes really go on the wire, unchanged.
        let srv = FakeServer::start(Script::json("{}")).await;
        let sent = jsonpy::dumps_ascii(&body).into_bytes();
        let reply = post_json_with(srv.url(), &[], sent.clone(), &tight(0), None)
            .await
            .expect("the fake server answers 200");
        assert_eq!(reply.status.as_u16(), 200);
        assert!(srv.wait_for_requests(1, Duration::from_secs(5)).await);
        let raw = srv.requests();
        let parsed = parse_request(&raw[0]);
        assert_eq!(parsed.body.as_bytes(), sent.as_slice(), "{file}#{case_name}: wire body");
        assert_eq!(
            sent_header(&parsed, "Content-Length"),
            Some(sent.len().to_string()),
            "{file}#{case_name}: Content-Length"
        );
    }

    // 2. Reply payloads: every provider scene read back through `send::send`.
    let scenes = [
        (Provider::Responses, "responses_text"),
        (Provider::Responses, "responses_tool_call"),
        (Provider::Chat, "chat_completion"),
        (Provider::Chat, "chat_tool_call"),
        (Provider::Anthropic, "anthropic_blocks"),
    ];
    for (provider, scene_name) in scenes {
        let scene = &streams["scenes"][scene_name];
        let expect = &scene["send_expect"];
        let reply = send_scene(
            scene_name,
            provider,
            json!({"model": if provider == Provider::Chat { "meta/llama-4-70b" } else { "gpt-6-astra" }, "prompt": "p"}),
            Some("sk-test"),
            &[],
            &[],
        )
        .await
        .unwrap_or_else(|err| panic!("{scene_name}: {err}"));
        assert_eq!(
            &Value::Array(reply.items.clone()),
            &expect["items"],
            "{scene_name}: items"
        );
        assert_eq!(&reply.usage, &expect["usage"], "{scene_name}: usage");
        assert_eq!(
            &Value::String(reply.status.clone()),
            &expect["status"],
            "{scene_name}: status"
        );
        if let Some(model) = expect.get("model") {
            assert_eq!(reply.model.as_ref(), Some(model), "{scene_name}: model");
        }
    }
}

// ======================================================================================================================
// A-M2-02: a stream cut before its final event is an interruption, never a short reply.

#[tokio::test]
async fn a_m2_02_a_cut_stream_is_an_interruption_with_upstreams_words() {
    let streams = replay("streams.json");
    let scene = &streams["scenes"]["responses_truncated"];
    let message = scene["expect_error"]["message"].as_str().expect("message");

    // The reply layer: the events simply stop; no half reply may come back.
    let body = scene["chunks"][0].as_str().expect("chunk");
    let events = sse::iter_sse(body);
    let error = freehand_providers::responses_stream::assemble_stream(events.into_iter())
        .expect_err("deltas alone are not a reply");
    assert_eq!(error.0, message, "the wording is upstream's, character for character");

    // The transport layer: a connection dropped mid-body is a `BodyError::Interrupted`,
    // and it is not re-issued behind the caller's back.
    let full: String = stream_text(&streams["scenes"]["responses_text"]);
    let srv = FakeServer::start(Script::sse(full).truncate_at(120)).await;
    let (status, _headers, stream) = post_stream_with(srv.url(), &[], br#"{"stream":true}"#.to_vec(), &tight(4), None)
        .await
        .expect("the headers arrived");
    assert_eq!(status.as_u16(), 200);
    let mut stream = std::pin::pin!(stream);
    let mut failure = None;
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        if let Err(err) = chunk {
            failure = Some(err);
            break;
        }
    }
    let failure = failure.expect("the body stops short of its Content-Length");
    match &failure {
        BodyError::Interrupted(text) => assert!(text.contains("cut before the reply was finished"), "got {text}"),
        other => panic!("a lost body is an interruption, not a service failure: {other}"),
    }
    assert!(!failure.is_retryable());
    assert_eq!(
        srv.requests().len(),
        1,
        "an interrupted stream must not open a second connection"
    );
}

fn stream_text(scene: &Value) -> String {
    scene["chunks"]
        .as_array()
        .expect("chunks")
        .iter()
        .map(|chunk| chunk.as_str().expect("chunk"))
        .collect()
}

// ======================================================================================================================
// A-M2-03 / A-M2-04: the retry layers — 429 belongs to the call layer, 5xx to the request loop.

#[tokio::test]
async fn a_m2_03_a_429_is_retried_at_the_call_layer_not_by_the_request_loop() {
    let retry = replay("retry.json");

    // The request loop: a 429 is below 500, so it is final there — one request, no wait.
    let scene = &retry["scenes"]["a_429_is_not_retried_by_the_request_loop"];
    let srv = Sequenced::start(
        scene["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(script_from_reply)
            .collect(),
    )
    .await;
    let log = RetryLog::default();
    let policy = policy_from(&scene["policy"]);
    let err = post_json_with(&srv.url(), &[], br#"{}"#.to_vec(), &policy, Some(&log))
        .await
        .expect_err("the request loop does not retry a 429");
    assert_eq!(err.status(), scene["expect"]["error_status"].as_u64().unwrap() as u16);
    assert_eq!(err.code(), scene["expect"]["error_code"].as_str());
    assert_eq!(
        srv.request_count(),
        scene["expect"]["requests"].as_u64().unwrap() as usize
    );
    assert_eq!(log.waits(), Vec::<f64>::new());

    // The call layer: the same status *is* retryable when the service named the reason,
    // and the waits follow `retry_delay(attempt) = 0.2 * 2**attempt` (`agent.retry_delay`).
    let scene = &retry["scenes"]["a_429_retries_at_the_call_layer_with_the_skeleton"];
    let status = scene["status"].as_u64().unwrap() as u16;
    let code = scene["code"].as_str();
    assert!(freehand_providers::retry::is_retryable(status, code));
    let policy = RetryPolicy {
        max_retries: scene["expect"]["max_retries"].as_u64().unwrap() as u32,
        scale: 1.0,
        jitter: false,
    };
    let actual: Vec<f64> = (0..scene["expect"]["delays"].as_array().unwrap().len() as u32)
        .map(|attempt| policy.wait(attempt, None))
        .collect();
    let expected: Vec<f64> = scene["expect"]["delays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    assert_eq!(actual, expected, "the backoff skeleton");
}

#[tokio::test]
async fn a_m2_04_a_500_retries_until_the_budget_is_spent_and_final_codes_do_not() {
    let retry = replay("retry.json");

    // Retry-After wins over the skeleton.
    let scene = &retry["scenes"]["a_500_retries_after_retry_after"];
    let srv = Sequenced::start(
        scene["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(script_from_reply)
            .collect(),
    )
    .await;
    let log = RetryLog::default();
    let reply = post_json_with(
        &srv.url(),
        &[],
        br#"{}"#.to_vec(),
        &policy_from(&scene["policy"]),
        Some(&log),
    )
    .await
    .expect("the second attempt answers 200");
    assert_eq!(reply.status.as_u16(), 200);
    assert_eq!(
        srv.request_count(),
        scene["expect"]["requests"].as_u64().unwrap() as usize
    );
    let waits = scene["expect"]["waits"].as_array().unwrap();
    let expected: Vec<f64> = waits.iter().map(|value| value.as_f64().unwrap()).collect();
    assert_eq!(log.waits(), expected, "Retry-After is used verbatim");

    // `request_max_retries = 4` means at most five requests; the loop must spend exactly that.
    let scene = &retry["scenes"]["a_500_spends_exactly_request_max_retries"];
    let srv = Sequenced::start(
        scene["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(script_from_reply)
            .collect(),
    )
    .await;
    let log = RetryLog::default();
    let err = post_json_with(
        &srv.url(),
        &[],
        br#"{}"#.to_vec(),
        &policy_from(&scene["policy"]),
        Some(&log),
    )
    .await
    .expect_err("every attempt is a 500");
    assert_eq!(err.status(), 500);
    assert_eq!(
        srv.request_count(),
        scene["expect"]["requests"].as_u64().unwrap() as usize
    );
    let expected: Vec<f64> = scene["expect"]["waits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    assert_eq!(log.waits(), expected, "the exponential skeleton, scaled");

    // A final code inside a retryable status is final: one request, no wait.
    let scene = &retry["scenes"]["a_500_with_a_final_code_fails_at_once"];
    let srv = Sequenced::start(
        scene["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(script_from_reply)
            .collect(),
    )
    .await;
    let log = RetryLog::default();
    let err = post_json_with(
        &srv.url(),
        &[],
        br#"{}"#.to_vec(),
        &policy_from(&scene["policy"]),
        Some(&log),
    )
    .await
    .expect_err("quota exhaustion is not fixed by waiting");
    assert_eq!(err.status(), 500);
    assert_eq!(err.code(), scene["expect"]["error_code"].as_str());
    assert_eq!(
        srv.request_count(),
        scene["expect"]["requests"].as_u64().unwrap() as usize
    );
    assert!(log.waits().is_empty());

    // And a 4xx never reaches the request loop's retry at all.
    let scene = &retry["scenes"]["a_400_is_never_retried"];
    let srv = Sequenced::start(
        scene["replies"]
            .as_array()
            .unwrap()
            .iter()
            .map(script_from_reply)
            .collect(),
    )
    .await;
    let log = RetryLog::default();
    let err = post_json_with(
        &srv.url(),
        &[],
        br#"{}"#.to_vec(),
        &policy_from(&scene["policy"]),
        Some(&log),
    )
    .await
    .expect_err("a 400 is final");
    assert_eq!(err.status(), 400);
    assert_eq!(srv.request_count(), 1);
    assert!(log.waits().is_empty());
}

fn policy_from(value: &Value) -> RetryPolicy {
    RetryPolicy {
        max_retries: value["max_retries"].as_u64().expect("max_retries") as u32,
        scale: value["scale"].as_f64().expect("scale"),
        jitter: value["jitter"].as_bool().expect("jitter"),
    }
}

// ======================================================================================================================
// A-M2-05: HTTP 200 with an error *inside* the stream is a failure, with upstream's wording.

#[tokio::test]
async fn a_m2_05_an_error_event_inside_a_200_is_a_failure() {
    let streams = replay("streams.json");
    for scene_name in ["responses_error_event", "responses_failed_event"] {
        let scene = &streams["scenes"][scene_name];
        let expected = &scene["expect_error"];
        let err = send_scene(
            scene_name,
            Provider::Responses,
            json!({"model": "gpt-6-astra", "prompt": "p"}),
            Some("sk-test"),
            &[],
            &[],
        )
        .await
        .expect_err("an error event is not a reply");
        // `StreamFailure` arrives as a 200 with the rendered line as the body (`agent.StreamFailure`).
        assert_eq!(err.status(), 200, "{scene_name}: status");
        assert_eq!(
            err.body(),
            expected["message"].as_str().unwrap(),
            "{scene_name}: message"
        );
    }
}

// ======================================================================================================================
// A-M2-06: Responses without `response.completed` is an interruption (events are otherwise complete).

#[tokio::test]
async fn a_m2_06_responses_needs_its_completed_event() {
    let streams = replay("streams.json");
    let scene = &streams["scenes"]["responses_missing_completed"];
    let body = stream_text(scene);
    // Every event parses; the only thing missing is the final one.
    let events = sse::iter_sse(&body);
    assert_eq!(events.len(), 2, "created + output_item.done, and nothing else");
    let error = freehand_providers::responses_stream::assemble(events.into_iter())
        .expect_err("a complete-looking stream without its final event is still incomplete");
    assert_eq!(
        error.to_string(),
        scene["expect_error"]["message"].as_str().unwrap(),
        "the same sentence `providers.read_stream` raises"
    );

    // End to end it surfaces as a 200 `ModelError` with that message, never a short item list.
    let err = send_scene(
        "responses_missing_completed",
        Provider::Responses,
        json!({"model": "gpt-6-astra", "prompt": "p"}),
        Some("sk-test"),
        &[],
        &[],
    )
    .await
    .expect_err("no reply");
    assert_eq!(err.status(), 200);
    assert_eq!(err.body(), scene["expect_error"]["message"].as_str().unwrap());
}

// ======================================================================================================================
// A-M2-07: Chat without `[DONE]` but with a finish_reason **is** a success.

#[tokio::test]
async fn a_m2_07_chat_accepts_a_finish_reason_without_done() {
    let streams = replay("streams.json");
    let scene = &streams["scenes"]["chat_completion"];
    let text = stream_text(scene);

    // The stream state machine agrees: `finish_reason` closes it, `[DONE]` is optional.
    let mut state = StreamState::default();
    for event in sse::iter_sse(&text) {
        state.push(&event);
    }
    let expect = &scene["expect"];
    assert_eq!(state.content, expect["content"].as_str().unwrap());
    assert_eq!(state.reasoning, expect["reasoning"].as_str().unwrap());
    assert_eq!(state.finish_reason.as_deref(), expect["finish_reason"].as_str());
    assert_eq!(state.done, expect["done"].as_bool().unwrap());
    state.ended().expect("a finish_reason is a complete reply");

    // End to end, `send::send` returns the assembled message.
    let reply = send_scene(
        "chat_completion",
        Provider::Chat,
        json!({"model": "meta/llama-4-70b", "api_base": "https://openrouter.ai/api/v1", "prompt": "p"}),
        Some("sk-test"),
        &[],
        &[],
    )
    .await
    .expect("a finish_reason is enough");
    assert_eq!(&Value::Array(reply.items.clone()), &scene["send_expect"]["items"]);

    // And the negative: neither marker means an interruption with the upstream sentence.
    let scene = &streams["scenes"]["chat_missing_finish"];
    let mut state = StreamState::default();
    for event in sse::iter_sse(&stream_text(scene)) {
        state.push(&event);
    }
    let error = state.ended().expect_err("neither [DONE] nor finish_reason");
    assert_eq!(error.0, scene["expect_error"]["message"].as_str().unwrap());
}

// ======================================================================================================================
// A-M2-08: Anthropic aggregation — content blocks, summed usage, stop_reason.

#[tokio::test]
async fn a_m2_08_anthropic_aggregates_blocks_and_sums_cache_into_input() {
    let streams = replay("streams.json");
    let scene = &streams["scenes"]["anthropic_blocks"];
    let expect = &scene["send_expect"];
    let reply = send_scene(
        "anthropic_blocks",
        Provider::Anthropic,
        json!({"model": "claude-opus-5-5"}),
        Some("sk-ant-test"),
        &[],
        &[],
    )
    .await
    .expect("a complete Anthropic stream");

    assert_eq!(
        &Value::Array(reply.items.clone()),
        &expect["items"],
        "content blocks, fragments joined"
    );
    assert_eq!(&reply.usage, &expect["usage"], "usage is the Responses shape");
    assert_eq!(reply.status, "completed");
    assert_eq!(reply.stop_reason.as_deref(), Some("tool_use"));

    // The three cache counters are summed the way `providers.Anthropic.cache_points` does: 10 + 5 + 3.
    assert_eq!(reply.usage["input_tokens"], json!(18));
    assert_eq!(reply.usage["input_tokens_details"]["cached_tokens"], json!(5));
    assert_eq!(reply.usage["input_tokens_details"]["cache_write_tokens"], json!(3));
    assert_eq!(reply.usage["output_tokens"], json!(7));
    assert_eq!(reply.usage["output_tokens_details"]["reasoning_tokens"], json!(0));

    // An error event discards the half-assembled reply and fails with both halves of the line.
    let scene = &streams["scenes"]["anthropic_error"];
    let err = send_scene(
        "anthropic_error",
        Provider::Anthropic,
        json!({"model": "claude-opus-5-5"}),
        Some("sk-ant-test"),
        &[],
        &[],
    )
    .await
    .expect_err("an error event is not a reply");
    assert_eq!(err.status(), 200);
    assert_eq!(err.body(), scene["expect_error"]["message"].as_str().unwrap());
}

// ======================================================================================================================
// A-M2-09: the three usage shapes — each provider's cache fields as upstream maps them.

#[tokio::test]
async fn a_m2_09_usage_follows_each_providers_shape() {
    let streams = replay("streams.json");

    // Responses: the final event's usage object passes through untouched.
    let expect = &streams["scenes"]["responses_text"]["send_expect"]["usage"];
    let reply = send_scene(
        "responses_text",
        Provider::Responses,
        json!({"model": "gpt-6-astra", "prompt": "p"}),
        Some("sk-test"),
        &[],
        &[],
    )
    .await
    .expect("responses");
    assert_eq!(&reply.usage, expect);
    assert_eq!(reply.usage["input_tokens_details"]["cached_tokens"], json!(8));

    // Chat: prompt/completion renamed, details normalised, `cost` → `cost_usd`.
    let expect = &streams["scenes"]["chat_completion"]["send_expect"]["usage"];
    let reply = send_scene(
        "chat_completion",
        Provider::Chat,
        json!({"model": "meta/llama-4-70b", "api_base": "https://openrouter.ai/api/v1", "prompt": "p"}),
        Some("sk-test"),
        &[],
        &[],
    )
    .await
    .expect("chat");
    assert_eq!(&reply.usage, expect);
    assert_eq!(reply.usage["input_tokens_details"]["cached_tokens"], json!(4));
    assert_eq!(reply.usage["output_tokens_details"]["reasoning_tokens"], json!(2));
    assert_eq!(reply.usage["cost_usd"], json!(0.5));

    // Anthropic: `input_tokens` excludes the cache on the wire and must include it here.
    let expect = &streams["scenes"]["anthropic_blocks"]["send_expect"]["usage"];
    let reply = send_scene(
        "anthropic_blocks",
        Provider::Anthropic,
        json!({"model": "claude-opus-5-5"}),
        Some("sk-ant-test"),
        &[],
        &[],
    )
    .await
    .expect("anthropic");
    assert_eq!(&reply.usage, expect);
    assert_eq!(reply.usage["input_tokens"], json!(18), "10 + 5 read + 3 written");
}

// ======================================================================================================================
// A-M2-10: a calltrace recorded by the Python runtime replays: placeholders rebuild, `check()` is true.

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("m2-replay")
            .join(format!("{name}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch dir");
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_lines(path: &Path, lines: &[String]) {
    let mut text = lines.join("\n");
    text.push('\n');
    fs::write(path, text).expect("write lines");
}

/// The fixture is one bundle: blob lines (`{"h":…`) first, then request/response lines.
fn split_bundle(text: &str) -> (Vec<String>, Vec<String>) {
    let mut blobs = Vec::new();
    let mut requests = Vec::new();
    for line in text.lines() {
        if line.starts_with("{\"h\":\"") {
            assert!(requests.is_empty(), "every blob line precedes the request lines");
            blobs.push(line.to_string());
        } else {
            requests.push(line.to_string());
        }
    }
    (blobs, requests)
}

#[test]
fn a_m2_10_a_recorded_calltrace_replays_and_checks() {
    let sample = fs::read_to_string(repo_path(&format!("{FIXTURE_DIR}/calltrace_sample.jsonl")))
        .expect("the Python-recorded trace fixture");
    let (blobs, requests) = split_bundle(&sample);
    assert!(blobs.len() > 5 && requests.len() >= 3, "the fixture holds both files");

    let scratch = Scratch::new("calltrace");
    write_lines(&scratch.path().join(BLOBS_FILE), &blobs);
    write_lines(&scratch.path().join(REQUESTS_FILE), &requests);

    let reader = Reader::new(scratch.path()).expect("read the recorded trace");
    assert_eq!(reader.requests.len(), 3, "three requests were recorded");
    // Every `sha` recorded by Python reproduces from the placeholder + blobs.
    calltrace::check(&reader).expect("the recorded shas verify");
    calltrace::check_trace(scratch.path()).expect("the directory verifies");

    // A frame carries the `<items>` placeholder; the list itself lives in the blobs.
    let first = &reader.requests[&1].record;
    let frame_hash = first["frame"].as_str().expect("frame hash");
    let frame = reader.blobs.get(frame_hash).expect("frame blob");
    assert_eq!(
        frame["input"],
        json!("<items>"),
        "the placeholder is what `check()` hashes"
    );
    assert!(reader.check(1) && reader.check(2) && reader.check(3));
    assert!(reader.body(1).is_ok() && reader.body(3).is_ok());

    // Rebuilding puts the lists back and the rebuilt trace still checks.
    let rebuilt_dir = scratch.path().join("rebuilt");
    reader.rebuild(&rebuilt_dir).expect("rebuild the trace");
    let rebuilt = Reader::new(&rebuilt_dir).expect("read the rebuilt trace");
    calltrace::check(&rebuilt).expect("the rebuilt trace checks");
    assert_eq!(rebuilt.requests.len(), 3);
    assert_ne!(rebuilt.requests[&1].record["frame"], first["frame"]);
    let rebuilt_frame_hash = rebuilt.requests[&1].record["frame"].as_str().expect("rebuilt frame");
    let rebuilt_frame = rebuilt.blobs.get(rebuilt_frame_hash).expect("rebuilt frame blob");
    assert!(
        rebuilt_frame["input"].is_array(),
        "the placeholder became the real list"
    );
}

// ======================================================================================================================
// A-M2-11: request headers match upstream except transport-owned ones.

#[tokio::test]
async fn a_m2_11_headers_match_upstream_except_the_whitelist() {
    let headers = replay("headers.json");
    let whitelist: Vec<&str> = headers["whitelist"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(whitelist.contains(&"host") && whitelist.contains(&"content-length"));

    for (name, case) in headers["cases"].as_object().expect("cases") {
        let provider = Provider::parse(case["provider"].as_str().expect("provider"))
            .unwrap_or_else(|| panic!("{name}: known provider"));
        let key = case["api_key"].as_str();
        let mut cfg = send_config(
            provider,
            case["api_base"].as_str().expect("api_base"),
            json!({"model": "m"}),
            key,
        );
        cfg.session_id = case["session"].as_str().map(str::to_string);

        // The header list itself, in upstream's order, field by field.
        let mut sent: Vec<(String, String)> = case["expect"]
            .as_array()
            .expect("expect")
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap().to_string(),
                    pair[1].as_str().unwrap().to_string(),
                )
            })
            .collect();
        // This fixture was recorded from upstream 0.1.5, which removed OpenCode's routing header. The project keeps
        // that user-required local patch, so add it to the expected provider list for this one case.
        if name == "chat_opencode" {
            sent.push((
                "x-opencode-session".to_string(),
                case["session"].as_str().expect("session").to_string(),
            ));
        }
        let actual = send::request_headers(&cfg, key).unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(actual, sent, "{name}: header list");

        // 0.1.3 deleted `Accept` from the provider lists and moved the `User-Agent` to `_post`, so neither is in
        // the list the provider builds.
        assert!(
            !actual.iter().any(|(key, _)| key.eq_ignore_ascii_case("Accept")),
            "{name}: the provider list carries no Accept"
        );
        assert!(
            !actual.iter().any(|(key, _)| key.eq_ignore_ascii_case("User-Agent")),
            "{name}: the provider list carries no User-Agent"
        );

        // On the wire the transport adds the upstream UA (`agent.user_agent`, `freehand/<VERSION>`), only
        // whitelisted headers, and never gzips (urllib sends no `Accept-Encoding`; docs/06-impl-providers.md §3.2).
        let srv = FakeServer::start(Script::json("{}")).await;
        let reply = post_json_with(srv.url(), &actual, br#"{"x":1}"#.to_vec(), &tight(0), None)
            .await
            .expect("200");
        assert_eq!(reply.status.as_u16(), 200);
        assert!(srv.wait_for_requests(1, Duration::from_secs(5)).await);
        let parsed = parse_request(&srv.requests()[0]);
        for (key, value) in &actual {
            assert_eq!(
                sent_header(&parsed, key).as_deref(),
                Some(value.as_str()),
                "{name}: wire {key}"
            );
        }
        assert_eq!(
            sent_header(&parsed, "User-Agent").as_deref(),
            Some("freehand/0.1.6"),
            "{name}: the transport UA"
        );
        assert_eq!(sent_header(&parsed, "User-Agent").as_deref(), Some(USER_AGENT));
        // A known transport-library artifact (U-7): reqwest seeds `Accept: */*` and its public API cannot remove
        // it, so the wire keeps one header upstream's urllib request does not send. Nothing adds it back on our
        // side: it is not in the provider list (`actual`, asserted above).
        assert_eq!(
            sent_header(&parsed, "Accept").as_deref(),
            Some("*/*"),
            "{name}: reqwest's seeded Accept (known deviation)"
        );
        assert_eq!(sent_header(&parsed, "Accept-Encoding"), None, "{name}: no gzip");
        for line in parsed.head.lines().skip(1) {
            let (key, _) = line.split_once(':').expect("header line");
            let owned = whitelist.iter().any(|allowed| key.eq_ignore_ascii_case(allowed));
            assert!(
                owned
                    || key.eq_ignore_ascii_case("user-agent")
                    || actual.iter().any(|(sent, _)| sent.eq_ignore_ascii_case(key)),
                "{name}: unexpected transport header {key}"
            );
        }
    }
}

// ======================================================================================================================
// A-M2-12: the WebSocket fails, the call falls back to HTTP, the counters reset.

struct FakeWs {
    failure: Option<WsError>,
    connects: usize,
    exchanges: usize,
}

impl WsTransport for FakeWs {
    fn connect(&mut self, _url: &str, _headers: &[(String, String)]) -> Result<(), WsError> {
        self.connects += 1;
        match &self.failure {
            Some(err) => Err(err.clone()),
            None => Ok(()),
        }
    }

    fn exchange(&mut self, _body: &str) -> Result<Reply, WsError> {
        self.exchanges += 1;
        Ok(reply())
    }
}

struct FakeHttp {
    calls: usize,
}

impl HttpTransport for FakeHttp {
    fn post_stream(&mut self, _url: &str, _headers: &[(String, String)], _body: &str) -> Result<Reply, ModelError> {
        self.calls += 1;
        Ok(reply())
    }
}

fn reply() -> Reply {
    Reply {
        items: vec!["item-1".into()],
        usage: Usage {
            input_tokens: 10,
            output_tokens: 2,
        },
    }
}

fn ws_error(spec: &Value) -> WsError {
    match spec["kind"].as_str().expect("ws kind") {
        "refused" => WsError::Handshake {
            status: spec["status"].as_u64().expect("status") as u16,
            body: "denied".to_string(),
        },
        "io" => WsError::Io(spec["detail"].as_str().expect("detail").to_string()),
        "closed" => WsError::Closed(spec["detail"].as_str().expect("detail").to_string()),
        other => panic!("unknown ws kind {other}"),
    }
}

#[test]
fn a_m2_12_ws_falls_back_to_http_and_resets_the_counters() {
    let ws_fixture = replay("ws.json");
    for (name, scene) in ws_fixture["scenes"].as_object().expect("scenes") {
        let expect = &scene["expect"];
        let setting = match scene["setting"].as_str().expect("setting") {
            "on" => WsSetting::On,
            "off" => WsSetting::Off,
            other => panic!("unknown setting {other}"),
        };
        let mut state = TransportState::new();
        let mut ws = FakeWs {
            failure: Some(ws_error(&scene["ws"])),
            connects: 0,
            exchanges: 0,
        };
        let mut http = FakeHttp { calls: 0 };
        let request = Request {
            url: "https://api.openai.com/v1/responses",
            headers: &[],
            body: "{}",
            stall: std::time::Duration::from_secs(300),
        };
        let result = state.call(Some(setting), true, &mut ws, &mut http, &request);

        if expect["transport"] == "error" {
            let err = result.expect_err("a 401 is the call's error, not a fallback");
            assert_eq!(
                err.status(),
                expect["status"].as_u64().unwrap() as u16,
                "{name}: status"
            );
            assert_eq!(ws.exchanges, expect["ws_exchanges"].as_u64().unwrap() as usize);
            assert_eq!(http.calls, expect["http_calls"].as_u64().unwrap() as usize);
            assert!(!state.ws_off(), "{name}: the WebSocket is kept for the next call");
            assert_eq!(state.fallbacks(), 0);
            continue;
        }

        let out = result.unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(out.transport, Transport::Http);
        assert_eq!(out.reply, reply(), "{name}: the answer came from HTTPS");
        assert_eq!(ws.connects, expect["ws_connects"].as_u64().unwrap() as usize);
        assert_eq!(ws.exchanges, expect["ws_exchanges"].as_u64().unwrap() as usize);
        assert_eq!(http.calls, expect["http_calls"].as_u64().unwrap() as usize);
        assert_eq!(state.ws_off(), expect["ws_off"].as_bool().unwrap());
        assert_eq!(state.fallbacks() as u64, expect["fallbacks"].as_u64().unwrap());
        if let Some(line) = expect["event"].as_str() {
            assert_eq!(
                out.events.first(),
                Some(&Event::Log(line.to_string())),
                "{name}: fallback line"
            );
        }

        // The switch resets the stream retry budget while connection waits keep their own.
        let mut sticky = TransportState::new();
        let mut ws = FakeWs {
            failure: Some(ws_error(&scene["ws"])),
            connects: 0,
            exchanges: 0,
        };
        let mut http = FakeHttp { calls: 0 };
        sticky.retries = 3;
        sticky.connection_retries = 2;
        sticky
            .call(Some(setting), true, &mut ws, &mut http, &request)
            .expect("fallback");
        assert_eq!(sticky.retries, 0, "{name}: stream budget reset");
        assert_eq!(sticky.connection_retries, 2, "{name}: connection budget kept");
    }

    // A session that already switched never dials the socket again.
    let sticky_scene = &ws_fixture["scenes"]["a_sticky_session_stays_on_http"]["expect"];
    let mut sticky = TransportState::new();
    let mut ws = FakeWs {
        failure: Some(WsError::Closed("the socket closed".into())),
        connects: 0,
        exchanges: 0,
    };
    let mut http = FakeHttp { calls: 0 };
    let request = Request {
        url: "https://api.openai.com/v1/responses",
        headers: &[],
        body: "{}",
        stall: std::time::Duration::from_secs(300),
    };
    sticky
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request)
        .expect("fallback once");
    let second = sticky
        .call(Some(WsSetting::On), true, &mut ws, &mut http, &request)
        .expect("second call");
    assert_eq!(second.transport, Transport::Http);
    assert_eq!(ws.connects, 1, "the socket is not dialed again");
    assert_eq!(
        http.calls,
        sticky_scene["session_http_calls"].as_u64().unwrap() as usize
    );
    assert!(second.events.is_empty(), "a sticky session does not fall back again");
}
