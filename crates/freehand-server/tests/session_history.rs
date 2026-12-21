//! Paged history, the incremental journal index, and the SSE `hello.snapshot` replacement (0.1.6).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{json, Value};

use freehand_server::control::{self, Controller};
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;
use common::*;

const PORT: u16 = 47871;
const SID: &str = "20261221-120000-hist01";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-history-{tag}-{token}"));
        let workspace = root.join("workspace");
        for dir in [&root, &workspace, &root.join("sessions"), &root.join("home")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");
        let auth = root.join("home").join("auth.json");
        fs::write(&auth, b"{}").expect("auth");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: page_dir(),
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.6", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(root.join("home"));
        hub.auth_json = Some(auth);
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
        }
    }

    fn seed_session(&self) -> PathBuf {
        let dir = self.hub.sessions_root().join(SID);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "cwd": cwd,
                "project": cwd,
                "created": "2026-12-21T12:00:00+0800",
                "interactive": true,
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "reasoning_effort": "high",
                "context_window": 500000,
                "auth": "none",
                "workdir": self.workspace.to_string_lossy(),
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(dir.join("transcript.json"), br#"{"items":[]}"#).unwrap();
        fs::write(dir.join("messages.json"), b"[]").unwrap();
        fs::write(dir.join("log/journal.jsonl"), b"").unwrap();
        dir
    }

    fn app(&self) -> axum::Router {
        router_shared(Arc::clone(&self.hub))
    }

    fn get(&self, path: &str) -> Request<Body> {
        Request::builder()
            .method(Method::GET)
            .uri(path)
            .header(header::HOST, format!("127.0.0.1:{PORT}"))
            .header(header::AUTHORIZATION, format!("Bearer {}", self.hub.token))
            .body(Body::empty())
            .expect("request")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn append(dir: &Path, events: &[Value]) {
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log").join("journal.jsonl"))
        .expect("journal");
    for event in events {
        writeln!(file, "{}", serde_json::to_string(event).unwrap()).unwrap();
    }
}

#[tokio::test]
async fn history_windows_match_full_replay_and_extend_the_cached_index() {
    let fixture = Fixture::new("paged");
    let dir = fixture.seed_session();
    fs::create_dir_all(dir.join("images")).unwrap();
    for i in 1..84 {
        fs::write(dir.join("images").join(format!("{i:04}.png")), b"x").unwrap();
    }
    for i in 0..80 {
        append(
            &dir,
            &[
                json!({"kind":"user","ts":i,"text":format!("Question {i}"),"images":1}),
                json!({"kind":"user","ts":i as f64 + 0.1,"text":"Also this","queued":true}),
                json!({"kind":"assistant","text":"Answer"}),
            ],
        );
    }
    append(
        &dir,
        &[
            json!({"kind":"rewind","users":74}),
            json!({"kind":"user","ts":81,"text":"Replacement","images":1}),
        ],
    );
    let app = fixture.app();
    let expected = control::history(&dir);
    let url = format!("/api/sessions/{SID}?history=recent");
    let response = send(&app, fixture.get(&url)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = json_of(response).await;
    assert!(!page["history"].as_array().unwrap().is_empty());
    assert!(page["history"].as_array().unwrap().len() < expected.as_array().unwrap().len());
    assert_eq!(
        page["history"][page["history"].as_array().unwrap().len() - 1]["pictures"],
        json!(["0081.png"])
    );
    assert_eq!(page["history"][page["history"].as_array().unwrap().len() - 1]["n"], 74);
    assert_eq!(
        page["previews"].as_array().unwrap().len(),
        page["history"][0]["n"].as_u64().unwrap() as usize
    );
    assert_eq!(page["previews"][0]["text"], "Question 0");
    let older = page["older"].as_str().expect("older cursor").to_string();
    let sent_url = format!("/api/sessions/{SID}?history=sent");
    assert_eq!(
        send(&app, fixture.get(&sent_url)).await.status(),
        StatusCode::BAD_REQUEST
    );

    let mut combined = page["history"].as_array().unwrap().clone();
    let mut current = page;
    while let Some(cursor) = current["older"].as_str().map(str::to_string) {
        assert_eq!(current["history"][0]["type"], "user");
        assert!(current["history"][0].get("n").is_some());
        let next = send(&app, fixture.get(&format!("{url}&before={cursor}"))).await;
        assert_eq!(next.status(), StatusCode::OK);
        current = json_of(next).await;
        let sent: Vec<Value> = current["history"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["type"] == "user")
            .map(|entry| entry["text"].clone())
            .collect();
        let sent_response = send(&app, fixture.get(&format!("{sent_url}&before={cursor}"))).await;
        assert_eq!(sent_response.status(), StatusCode::OK);
        assert_eq!(
            json_of(sent_response).await,
            json!({"sent": sent, "older": current["older"]})
        );
        let mut newer = current["history"].as_array().unwrap().clone();
        newer.extend(combined);
        combined = newer;
    }
    assert_eq!(Value::Array(combined), expected);

    let plain = json_of(send(&app, fixture.get(&format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(plain["history"], expected);
    assert_eq!(
        send(&app, fixture.get(&format!("{url}&before=invalid"))).await.status(),
        StatusCode::BAD_REQUEST
    );

    append(&dir, &[json!({"kind":"assistant","text":"Newest reply"})]);
    let grown = json_of(send(&app, fixture.get(&url)).await).await;
    assert_eq!(
        grown["history"][grown["history"].as_array().unwrap().len() - 1]["text"],
        "Newest reply"
    );

    append(
        &dir,
        &[
            json!({"kind":"rewind","users":1}),
            json!({"kind":"user","text":"Again","ts":100,"images":1}),
        ],
    );
    for stale in [format!("{url}&before={older}"), format!("{sent_url}&before={older}")] {
        let response = send(&app, fixture.get(&stale)).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{stale}");
        let body = json_of(response).await;
        assert_eq!(body["code"], "history_changed");
    }
    let fresh = json_of(send(&app, fixture.get(&url)).await).await;
    assert_eq!(fresh["history"], control::history(&dir));

    fs::write(
        dir.join("log/journal.jsonl"),
        format!("{}\n", json!({"kind":"user","text":"New file"})),
    )
    .unwrap();
    let replaced = json_of(send(&app, fixture.get(&url)).await).await;
    assert_eq!(replaced["history"], control::history(&dir));
}

#[test]
fn oversized_turn_stays_whole_and_incomplete_result_is_retried() {
    let fixture = Fixture::new("index");
    let dir = fixture.seed_session();
    let index = control::HistoryIndex::new();
    append(
        &dir,
        &[
            json!({"kind":"user","text":"Earlier"}),
            json!({"kind":"assistant","text":"First answer"}),
            json!({"kind":"user","text":"Long task"}),
            json!({"kind":"assistant","text":"x".repeat(control::HistoryIndex::BYTES as usize)}),
            json!({"kind":"tool_call","tool":"bash","args":"{}"}),
        ],
    );
    let result = json!({"kind":"tool_result","tool":"bash","exit_code":0});
    let result = serde_json::to_string(&result).unwrap();
    {
        use std::io::Write as _;
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(dir.join("log/journal.jsonl"))
            .unwrap();
        file.write_all(&result.as_bytes()[..12]).unwrap();
    }
    let page = index.page(&dir, "", false).expect("a page");
    assert!(page["older"].is_string(), "{page}");
    assert_eq!(page["history"][0]["n"], 1);
    assert_ne!(
        page["history"][page["history"].as_array().unwrap().len() - 1]["done"],
        true
    );
    {
        use std::io::Write as _;
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(dir.join("log/journal.jsonl"))
            .unwrap();
        file.write_all(&result.as_bytes()[12..]).unwrap();
        file.write_all(b"\n").unwrap();
    }
    let page = index.page(&dir, "", false).expect("a page");
    assert_eq!(
        page["history"][page["history"].as_array().unwrap().len() - 1]["done"],
        true
    );
    let older = page["older"].as_str().expect("older");
    let older_page = index.page(&dir, older, false).expect("older page");
    let mut combined = older_page["history"].as_array().unwrap().clone();
    combined.extend(page["history"].as_array().unwrap().clone());
    assert_eq!(Value::Array(combined), control::history(&dir));
}

fn parse_frame(raw: &str) -> (Option<u64>, Value) {
    let mut id = None;
    let mut data = String::new();
    for line in raw.split('\n') {
        if let Some(rest) = line.strip_prefix("id: ") {
            id = rest.parse().ok();
        } else if let Some(rest) = line.strip_prefix("data: ") {
            data.push_str(rest);
        }
    }
    (id, serde_json::from_str(&data).expect("JSON data"))
}

async fn next_frame<S>(stream: &mut S, buffer: &mut String) -> (Option<u64>, Value)
where
    S: futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin,
{
    loop {
        if let Some(at) = buffer.find("\n\n") {
            let raw = buffer[..at].to_string();
            buffer.drain(..at + 2);
            if raw.starts_with(':') {
                continue;
            }
            return parse_frame(&raw);
        }
        let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("a frame")
            .expect("open")
            .expect("chunk");
        buffer.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn events_hello_carries_a_recent_snapshot_when_the_cursor_is_too_old() {
    let fixture = Fixture::new("hello");
    let dir = fixture.seed_session();
    append(
        &dir,
        &[
            json!({"kind":"user","text":"hello","ts":1}),
            json!({"kind":"assistant","text":"hi","ts":2,"at":2}),
        ],
    );
    let app = fixture.app();
    let controller = fixture.hub.controller(SID).expect("controller");
    controller.refresh_state();
    let response = send(&app, fixture.get(&format!("/api/sessions/{SID}/events?after=99"))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let (id, hello) = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["resumed"], false);
    let snapshot = &hello["snapshot"];
    assert!(snapshot.is_object(), "{hello}");
    assert_eq!(snapshot["history"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot["seq"], hello["seq"]);
    assert_eq!(id, hello["seq"].as_u64());

    controller.emit(json!({"type":"text","delta":"live"}));
    let (live_id, live) = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(live["type"], "text");
    assert_eq!(live_id, hello["seq"].as_u64().map(|seq| seq + 1));
}

#[tokio::test]
async fn state_advertises_image_budgets_and_connection_names() {
    let fixture = Fixture::new("state");
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(fixture.hub.settings_path.as_ref().unwrap()).unwrap()).unwrap();
    settings["connections"] = json!({
        "work": {"name": "Work"},
        "bad": {"name": 5},
        "unnamed": {},
    });
    fs::write(
        fixture.hub.settings_path.as_ref().unwrap(),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    let dir = fixture.seed_session();
    let mut config: Value = serde_json::from_str(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
    config["image_max_bytes"] = json!(1_500_000);
    fs::write(dir.join("config.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    let app = fixture.app();

    let state = json_of(send(&app, fixture.get("/api/state?no_project=1")).await).await;
    assert_eq!(state["image_input_max"], 20_000_000);
    assert_eq!(state["image_max_bytes"], 4_000_000);
    assert_eq!(state["connection_names"], json!({"work": "Work"}));

    let session = json_of(send(&app, fixture.get(&format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(session["state"]["image_max_bytes"], 1_500_000);
}

#[allow(dead_code)]
fn _controller_type_check(_: &Controller) {}
