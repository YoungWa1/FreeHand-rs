//! M6 second slice: the session lifecycle routes.
//!
//! `GET /api/state` (G6), `GET /api/sessions/{sid}` (G15), `…/context` (G24), `…/events` (G27), `POST /api/sessions`
//! (P5), `/api/projects` (P6), `/api/trust` (P4) and `/api/shutdown` (P3), plus the explicit 501 for the routes of
//! later slices.
//!
//! Every fixture is under one temporary root: the sessions directory, the FreeHand home and the settings file are all
//! injected, so a test never reads or writes the machine's `~/.freehand`. Requests go through
//! `tower::ServiceExt::oneshot`, so no port is opened.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};

use freehand_server::control::{self, Controller};
use freehand_server::server::router_shared;
use freehand_server::sse::Session;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47822;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47822";
const SID: &str = "20261204-120000-abc123";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6s-{token}"));
        let workspace = root.join("workspace");
        for dir in [&root, &workspace, &root.join("sessions"), &root.join("home")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: page_dir(),
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings.clone());
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(root.join("home"));
        // `service`/`account`/`ready` read `auth.json`; an injected path keeps an ambient sign-in on the machine out
        // of the answer.
        hub.auth_json = Some(root.join("home").join("auth.json"));
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
            settings,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn sessions_root(&self) -> PathBuf {
        self.hub.sessions_root()
    }

    /// A session folder with the files the routes read: `session.json`, `config.json`, `.state/meta.json`,
    /// `transcript.json`, `messages.json` and one user/assistant turn in `log/journal.jsonl`.
    fn seed_session(&self) -> PathBuf {
        let dir = self.sessions_root().join(SID);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "cwd": cwd,
                "project": cwd,
                "created": "2026-12-04T12:00:00+0800",
                "interactive": true,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "reasoning_effort": "high",
                "context_window": 500000,
                "progress_updates": true,
            }))
            .expect("config"),
        )
        .expect("config.json");
        fs::write(
            dir.join(".state/meta.json"),
            serde_json::to_vec(&json!({
                "turn": 2,
                "model_calls": 3,
                "bash_calls": 1,
                "last_context_tokens": 1000,
            }))
            .expect("meta"),
        )
        .expect("meta.json");
        fs::write(
            dir.join("transcript.json"),
            serde_json::to_vec(&json!({
                "items": [
                    { "role": "user", "content": "hello there" },
                    { "role": "assistant", "content": [{ "type": "text", "text": "hi" }] },
                ]
            }))
            .expect("transcript"),
        )
        .expect("transcript.json");
        fs::write(dir.join("messages.json"), br#"[{"time":1700000000}]"#).expect("messages.json");
        fs::write(
            dir.join("log/journal.jsonl"),
            "{\"kind\":\"user\",\"text\":\"hello there\",\"at\":1}\n\
             {\"kind\":\"assistant\",\"text\":\"hi\",\"at\":2}\n",
        )
        .expect("journal");
        dir
    }

    /// The same folder the routes resolve to, for comparisons.
    fn resolved_workspace(&self) -> String {
        control::resolve_path(&self.workspace).to_string_lossy().into_owned()
    }
}

fn request(method: Method, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request")
}

fn signed(method: Method, path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

fn signed_post(path: &str, hub: &Hub, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request")
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&bytes_of(response).await).expect("json")
}

fn keys(value: &Value) -> BTreeSet<String> {
    value.as_object().expect("object").keys().cloned().collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| item.to_string()).collect()
}

// ---- G6 /api/state ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn state_overview_has_the_documented_fields_and_nested_shapes() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    let path = format!("/api/state?cwd={}", encode_path(&fixture.workspace));
    let response = send(&app, signed(Method::GET, &path, &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;

    assert_eq!(
        keys(&body),
        set(&[
            "version",
            "message_modes",
            "cwd",
            "no_project",
            "home",
            "sessions",
            "image_input_max",
            "image_max_bytes",
            "model",
            "reasoning_effort",
            "models_scope",
            "service",
            "connection",
            "connection_names",
            "projects",
            "projects_total",
            "pinned",
            "activity",
            "project_name",
            "sidebar_limits",
            "trust",
            "project",
            "efforts",
            "default_efforts",
            "theme",
            "show_thinking",
            "ready",
            "git",
        ]),
        "overview has exactly the source's keys: {body}"
    );
    assert_eq!(body["version"], freehand_core::APP_VERSION);
    assert_eq!(body["message_modes"], json!(["steer", "queue"]));
    assert_eq!(body["cwd"], fixture.resolved_workspace());
    assert_eq!(body["efforts"], json!(["low", "medium", "high", "xhigh", "max"]));
    assert_eq!(
        body["default_efforts"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
    // The picker identity is the same digest the recorded upstream state has for the defaults.
    assert_eq!(
        body["models_scope"],
        "0dcbf44101c5bbe403d3fa33662e705766069f45d52d719378707112db2cd0d0"
    );
    assert_eq!(body["service"], "OpenAI API");
    assert_eq!(body["connection"], "current");
    assert_eq!(body["theme"], "dark");
    assert_eq!(body["show_thinking"], "full");
    assert!(body["ready"].is_boolean());
    assert_eq!(body["git"], control::git_root(&fixture.workspace).is_some());
    assert_eq!(body["trust"], Value::Null, "nobody has decided about this folder yet");
    assert_eq!(body["project"], control::project_key(&fixture.workspace));

    // Project = {path,name,missing,sessions,count,archived}; Row = the ten sidebar keys.
    let projects = body["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 1, "one project, the folder the session was started in");
    assert_eq!(
        keys(&projects[0]),
        set(&["path", "name", "missing", "sessions", "count", "archived"])
    );
    assert_eq!(projects[0]["path"], fixture.resolved_workspace());
    assert_eq!(projects[0]["name"], "workspace");
    assert_eq!(projects[0]["count"], 1);
    assert_eq!(projects[0]["archived"], 0);
    assert_eq!(projects[0]["missing"], false);
    let row = &projects[0]["sessions"][0];
    assert_eq!(
        keys(row),
        set(&[
            "id",
            "title",
            "updated",
            "asked",
            "project",
            "branch",
            "calls",
            "busy",
            "pinned",
            "archived",
            "question_count",
        ])
    );
    assert_eq!(row["id"], SID);
    assert_eq!(row["project"], "workspace");
    assert_eq!(row["calls"], 2);
    assert_eq!(row["busy"], false);
    assert_eq!(row["archived"], false);

    // sessions is the project being looked at.
    assert_eq!(body["sessions"].as_array().expect("sessions").len(), 1);
    assert_eq!(body["sessions"][0]["id"], SID);

    // Project-less list.
    assert_eq!(
        keys(&body["no_project"]),
        set(&["path", "name", "missing", "sessions", "count", "archived"])
    );
    assert_eq!(body["no_project"]["path"], Value::Null);
    assert_eq!(body["no_project"]["name"], "No project");
    assert_eq!(body["no_project"]["count"], 0);
    assert_eq!(body["projects_total"], 1);
    assert_eq!(body["pinned"], json!([]));
    assert_eq!(body["model"], "gpt-6.1-sol", "settings has no model, so the default");
    assert_eq!(body["reasoning_effort"], "high");
    let _ = &fixture.root;
}

#[tokio::test]
async fn state_no_project_projects_limit_and_the_two_folder_errors() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    // `?no_project=1`: cwd is null, and `projects=1` caps the project list.
    let response = send(
        &app,
        signed(Method::GET, "/api/state?no_project=1&projects=1", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["cwd"], Value::Null);
    assert_eq!(body["no_project"]["count"], 0);
    assert_eq!(body["projects"].as_array().expect("projects").len(), 1);
    assert_eq!(body["projects_total"], 1);

    // A folder that does not exist, and a path that is a file: 400 with the path as it was given.
    let missing = fixture.root.join("not-there");
    let response = send(
        &app,
        signed(
            Method::GET,
            &format!("/api/state?cwd={}", encode_path(&missing)),
            &fixture.hub,
        ),
    )
    .await;
    let status = response.status();
    let body = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "error");
    assert!(
        body["error"].as_str().expect("message").ends_with("does not exist."),
        "{body}"
    );

    let file = fixture.settings.clone();
    let response = send(
        &app,
        signed(
            Method::GET,
            &format!("/api/state?cwd={}", encode_path(&file)),
            &fixture.hub,
        ),
    )
    .await;
    let status = response.status();
    let body = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"].as_str().expect("message").ends_with("is not a folder."),
        "{body}"
    );
}

#[tokio::test]
async fn state_without_credentials_is_the_text_403() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/state?no_project=1")).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "text/plain; charset=utf-8");
    let text = String::from_utf8(bytes_of(response).await.to_vec()).expect("utf-8");
    assert_eq!(
        text,
        "Open Freehand with the address `freehand web` printed; this one carries no sign-in.\n"
    );
}

// ---- G15 /api/sessions/{sid} -----------------------------------------------------------------------------------

#[tokio::test]
async fn session_returns_state_and_history() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, &format!("/api/sessions/{SID}"), &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(
        keys(&body),
        set(&[
            "state",
            "history",
            "said",
            "said_turn",
            "seq",
            "asset_ticket",
            "asset_ticket_expires_in",
            "returned",
        ])
    );
    assert!(
        body["seq"].is_u64(),
        "the initial event-stream cursor is a sequence number"
    );

    let state = &body["state"];
    assert_eq!(
        keys(state),
        set(&[
            "id",
            "title",
            "cwd",
            "busy",
            "project",
            "stopping",
            "retry",
            "transport_notice",
            "resuming",
            "elsewhere",
            "pinned",
            "archived",
            "image_max_bytes",
            "model",
            "reasoning_effort",
            "efforts",
            "compaction",
            "models_scope",
            "connection",
            "service",
            "progress_updates",
            "request_user_input",
            "next_question",
            "suggestion_turn",
            "provider",
            "account",
            "context_tokens",
            "context_window",
            "context_share",
            "cost",
            "model_calls",
            "since",
            "steer",
            "commands",
            "items",
            "undo_off",
            "queued",
            "queued_messages",
            "pending",
            // 0.2.0 (`control.Controller.state`): the pending `request_user_input` questions.
            "questions",
        ]),
        "State has exactly the source's keys: {state}"
    );
    assert_eq!(state["id"], SID);
    let cwd = fixture.workspace.to_string_lossy().into_owned();
    assert_eq!(state["cwd"], cwd);
    // `State.project` is `session.project_path` (`control.Controller.state`), the selected folder — not the trust key.
    assert_eq!(state["project"], cwd);
    assert_eq!(state["busy"], false);
    assert_eq!(state["model"], "gpt-6.1-sol");
    assert_eq!(state["reasoning_effort"], "high");
    assert_eq!(state["provider"], "openai-responses");
    assert_eq!(state["progress_updates"], true);
    assert_eq!(state["context_tokens"], 1000);
    assert_eq!(state["context_window"], 500000);
    assert_eq!(state["model_calls"], 3);
    assert_eq!(state["commands"], 1);
    assert_eq!(state["items"], 2);
    assert_eq!(state["queued"], json!([]));
    assert_eq!(state["pending"], json!({}));

    let history = body["history"].as_array().expect("history");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0]["type"], "user");
    assert_eq!(history[0]["text"], "hello there");
    assert_eq!(history[0]["n"], 0);
    assert_eq!(history[1]["type"], "assistant");
    assert_eq!(history[1]["text"], "hi");
}

/// `control.Controller.state`: `efforts` is `session.model_efforts(cfg, pending.model or cfg.model)`, not the static five. A
/// model whose service publishes three levels shows three; `control.Controller.state` then names the service with the kind the
/// last call was signed with, so a ChatGPT-plan session says so.
#[tokio::test]
async fn session_state_efforts_follow_the_model_and_the_service_uses_meta_auth() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let dir = fixture.sessions_root().join(SID);
    fs::write(
        dir.join("config.json"),
        serde_json::to_vec(&json!({
            "provider": "openai-responses",
            "model": "gpt-5",
            "reasoning_effort": "high",
            "api_base": "https://api.openai.com/v1",
            "api_key_env": "OPENAI_API_KEY",
            "auth": "auto",
        }))
        .expect("config"),
    )
    .expect("config.json");
    fs::write(
        dir.join(".state/meta.json"),
        serde_json::to_vec(&json!({
            "turn": 2,
            "model_calls": 3,
            "bash_calls": 1,
            "last_context_tokens": 1000,
            "auth": "chatgpt",
        }))
        .expect("meta"),
    )
    .expect("meta.json");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, &format!("/api/sessions/{SID}"), &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let state = &body["state"];
    // Recorded upstream truth: `model_efforts({"api_base": official OpenAI, ...}, "gpt-5")`.
    assert_eq!(state["efforts"], json!(["low", "medium", "high"]));
    assert_eq!(
        state["service"], "ChatGPT plan",
        "meta.auth is the kind (`control.Controller.state`)"
    );
}

/// `/api/state` uses `session.new_config`, so the settings' model and address decide `efforts` there too.
#[tokio::test]
async fn overview_efforts_follow_the_settings_model() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(&fixture.settings, br#"{"model":"gpt-5"}"#).expect("settings");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/state?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["model"], "gpt-5");
    assert_eq!(body["efforts"], json!(["low", "medium", "high"]));
    assert_eq!(
        body["default_efforts"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
    assert_eq!(body["service"], "OpenAI API");
}

#[tokio::test]
async fn session_unknown_or_unsafe_id_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    for sid in ["nope", "20260101-000000-000000"] {
        let response = send(&app, signed(Method::GET, &format!("/api/sessions/{sid}"), &fixture.hub)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{sid}");
        let body = json_of(response).await;
        assert_eq!(body, json!({ "error": "No such session.", "code": "error" }));
    }
}

// ---- G24 /api/sessions/{sid}/context ---------------------------------------------------------------------------

#[tokio::test]
async fn context_returns_items_tokens_window_and_path() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed(Method::GET, &format!("/api/sessions/{SID}/context"), &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(keys(&body), set(&["items", "tokens", "window", "path"]));
    assert_eq!(body["tokens"], 1000);
    assert_eq!(body["window"], 500000);
    assert_eq!(
        PathBuf::from(body["path"].as_str().expect("path")),
        dir.join("transcript.json")
    );

    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    for item in items {
        assert_eq!(keys(item), set(&["kind", "chars", "preview", "images", "tokens"]));
        assert!(item["chars"].as_u64().expect("chars") > 0);
        assert!(item["tokens"].as_u64().is_some_and(|tokens| tokens > 0));
    }
    assert_eq!(items[0]["kind"], "user");
    assert_eq!(items[0]["chars"], 42); // Python `json.dumps` with default separators
    assert_eq!(items[0]["preview"], "hello there");
    assert_eq!(items[1]["kind"], "assistant");
    assert_eq!(items[1]["chars"], 66);
    assert_eq!(items[1]["preview"], "hi");
}

#[tokio::test]
async fn context_unknown_id_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed(Method::GET, "/api/sessions/not-a-session/context", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["error"], "No such session.");
}

// ---- G27 /api/sessions/{sid}/events ----------------------------------------------------------------------------

struct Frame {
    id: Option<u64>,
    data: Option<String>,
}

fn parse_frame(raw: &str) -> Frame {
    let mut id = None;
    let mut data = String::new();
    for line in raw.split('\n') {
        if let Some(rest) = line.strip_prefix("id: ") {
            id = rest.parse().ok();
        } else if let Some(rest) = line.strip_prefix("data: ") {
            data.push_str(rest);
        }
    }
    Frame {
        id,
        data: (!data.is_empty()).then_some(data),
    }
}

async fn next_frame<S>(stream: &mut S, buffer: &mut String) -> Frame
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    // A wall-clock deadline, not a per-read timeout: the keep-alive emits `: ping` every 50 ms, so a frame that never
    // comes would otherwise keep satisfying a short per-read timeout forever.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(at) = buffer.find("\n\n") {
            let raw = buffer[..at].to_string();
            buffer.drain(..at + 2);
            if raw.starts_with(':') {
                continue;
            }
            return parse_frame(&raw);
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "an SSE frame within five seconds");
        let chunk = tokio::time::timeout(remaining, stream.next())
            .await
            .expect("an SSE frame within five seconds")
            .expect("stream open")
            .expect("chunk");
        buffer.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn events_reuse_the_first_slice_stream_and_replay_from_a_disk_session() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    // First connection: hello for the disk-backed session, no cursor.
    let response = send(
        &app,
        signed(Method::GET, &format!("/api/sessions/{SID}/events"), &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()[header::CONNECTION], "close");
    assert!(response.headers().get(header::CONTENT_LENGTH).is_none());

    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let frame = next_frame(&mut stream, &mut buffer).await;
    let hello: Value = serde_json::from_str(frame.data.as_deref().expect("data")).expect("json");
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["resumed"], false);
    assert_eq!(hello["seq"], 0);
    assert_eq!(hello["state"]["id"], SID);
    assert_eq!(hello.as_object().expect("object").len(), 4);
    drop(stream);

    // Two events on the same controller, then a reconnect from `after=0`: resumed, both replayed, no gap.
    let controller = fixture.hub.controller(SID).expect("controller");
    controller.emit(json!({ "type": "text", "delta": "a" }));
    controller.emit(json!({ "type": "text", "delta": "b" }));

    let response = send(
        &app,
        signed(
            Method::GET,
            &format!("/api/sessions/{SID}/events?after=0"),
            &fixture.hub,
        ),
    )
    .await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    let hello: Value = serde_json::from_str(hello.data.as_deref().expect("data")).expect("json");
    assert_eq!(hello["resumed"], true);
    assert_eq!(hello["seq"], 2);
    for (index, delta) in ["a", "b"].iter().enumerate() {
        let frame = next_frame(&mut stream, &mut buffer).await;
        assert_eq!(frame.id, Some(index as u64 + 1));
        let event: Value = serde_json::from_str(frame.data.as_deref().expect("data")).expect("json");
        assert_eq!(event["type"], "text");
        assert_eq!(event["delta"], *delta);
    }
}

#[tokio::test]
async fn events_unknown_id_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, signed(Method::GET, "/api/sessions/missing/events", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_of(response).await,
        json!({ "error": "No such session.", "code": "error" })
    );
}

// ---- P5 /api/sessions ------------------------------------------------------------------------------------------

#[tokio::test]
async fn create_asks_for_trust_then_creates_the_session() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let cwd = fixture.resolved_workspace();

    // An undecided folder is a 409 `needs_trust` carrying the trust key.
    let response = send(&app, signed_post("/api/sessions", &fixture.hub, &json!({ "cwd": cwd }))).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["error"], "Do you trust the files in this folder?");
    assert_eq!(body["code"], "needs_trust");
    assert_eq!(body["project"], control::project_key(&fixture.workspace));

    // Trust it, then P5 answers {"id": sid} and the folder exists on disk.
    let response = send(
        &app,
        signed_post("/api/trust", &fixture.hub, &json!({ "cwd": cwd, "trusted": true })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));
    let saved: Value = serde_json::from_slice(&fs::read(&fixture.settings).expect("settings")).expect("json");
    assert_eq!(saved["projects"][control::project_key(&fixture.workspace)], "trusted");

    let response = send(&app, signed_post("/api/sessions", &fixture.hub, &json!({ "cwd": cwd }))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(keys(&body), set(&["id"]));
    let sid = body["id"].as_str().expect("id").to_string();
    assert_eq!(
        sid.len(),
        "20261204-120000-abcdef".len(),
        "a session id: stamp and six hex"
    );
    let dir = fixture.sessions_root().join(&sid);
    assert!(dir.join("session.json").is_file());
    assert!(dir.join("config.json").is_file());
    assert!(dir.join("prompt.md").is_file(), "a web session has prompt.md");
    assert_eq!(
        fs::read_to_string(dir.join("prompt.md")).expect("prompt"),
        freehand_core::prompt::session_prompt(true, true),
        "the full harness prompt, the Display Note and the interactive note"
    );
    let session: Value = serde_json::from_slice(&fs::read(dir.join("session.json")).expect("read")).expect("json");
    assert_eq!(session["id"], sid);
    assert_eq!(session["cwd"], cwd);
    assert_eq!(session["project"], cwd);
    assert_eq!(session["interactive"], true);
    // ... and the new session is readable through the routes it was created for.
    let response = send(&app, signed(Method::GET, &format!("/api/sessions/{sid}"), &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["state"]["id"], sid);
    assert_eq!(body["state"]["cwd"], cwd);
    assert_eq!(body["history"], json!([]));
}

#[tokio::test]
async fn create_a_no_project_session_uses_the_freehand_home() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post("/api/sessions", &fixture.hub, &json!({ "project": null })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let sid = body["id"].as_str().expect("id").to_string();
    let dir = fixture.sessions_root().join(&sid);
    let session: Value = serde_json::from_slice(&fs::read(dir.join("session.json")).expect("read")).expect("json");
    assert_eq!(session["project"], Value::Null);
    let workdir = PathBuf::from(session["cwd"].as_str().expect("cwd"));
    assert_eq!(
        workdir,
        fixture.hub.freehand_home().join("workspaces").join(&sid),
        "a No-project session works in its own folder, never the launch directory"
    );
    assert!(workdir.is_dir());
}

#[tokio::test]
async fn create_with_a_broken_settings_file_is_a_409_refused() {
    let fixture = Fixture::new();
    let app = fixture.app();
    fs::write(&fixture.settings, b"{not json").expect("settings");
    let response = send(
        &app,
        signed_post(
            "/api/sessions",
            &fixture.hub,
            &json!({ "cwd": fixture.resolved_workspace() }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], "refused");
    assert!(body["error"].as_str().expect("message").contains("is not valid JSON"));
    assert_eq!(body["detail"], "");
}

#[tokio::test]
async fn post_without_credentials_is_the_json_403() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let text = r#"{"cwd":"x"}"#;
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/sessions")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request");
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.headers()[header::CONNECTION], "close");
    assert_eq!(
        json_of(response).await,
        json!({ "error": "This request did not come from Freehand's own page.", "code": "forbidden" })
    );
}

// ---- P6 /api/projects ------------------------------------------------------------------------------------------

#[tokio::test]
async fn projects_add_then_remove_through_the_settings_file() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let path = fixture.resolved_workspace();

    let response = send(
        &app,
        signed_post("/api/projects", &fixture.hub, &json!({ "path": path })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "path": path }));
    let saved: Value = serde_json::from_slice(&fs::read(&fixture.settings).expect("settings")).expect("json");
    assert_eq!(saved["web_projects"]["added"], json!([path]));
    assert_eq!(saved["web_projects"]["hidden"], json!([]));

    // `remove` does not resolve the path: it is the stored one, taken off the list.
    let response = send(
        &app,
        signed_post("/api/projects", &fixture.hub, &json!({ "path": path, "remove": true })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "path": path }));
    let saved: Value = serde_json::from_slice(&fs::read(&fixture.settings).expect("settings")).expect("json");
    assert_eq!(saved["web_projects"]["added"], json!([]));
    assert_eq!(saved["web_projects"]["hidden"], json!([path]));
}

// ---- P4 /api/trust ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn trust_rejects_a_folder_that_does_not_exist() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let missing = fixture.root.join("gone");
    let response = send(
        &app,
        signed_post(
            "/api/trust",
            &fixture.hub,
            &json!({ "cwd": missing.to_string_lossy(), "trusted": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(json_of(response).await["error"]
        .as_str()
        .expect("message")
        .ends_with("does not exist."));
}

// ---- P3 /api/shutdown ------------------------------------------------------------------------------------------

#[tokio::test]
async fn shutdown_is_404_without_a_daemon_409_while_busy_and_200_otherwise() {
    let fixture = Fixture::new();
    let app = fixture.app();

    // Not a daemon: the same 404 as an unknown path.
    let response = send(&app, signed_post("/api/shutdown", &fixture.hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_of(response).await,
        json!({ "error": "Not found.", "code": "error" })
    );

    let calls = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&calls);
    fixture.hub.set_on_shutdown(Some(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    })));

    let busy = Arc::new(Controller::detached("busy", json!({ "id": "busy" })));
    busy.set_busy(true);
    fixture.hub.register_controller("busy", Arc::clone(&busy));

    let response = send(&app, signed_post("/api/shutdown", &fixture.hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({ "error": "Something is running here.", "code": "error" })
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "a busy server does not stop");

    busy.set_busy(false);
    let response = send(&app, signed_post("/api/shutdown", &fixture.hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

// ---- the routes of later slices --------------------------------------------------------------------------------

#[tokio::test]
async fn later_slice_routes_answer_an_explicit_501() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    // `/api/models` is no longer here: the settings slice (M6) implements it, so it answers 200 or 502. The
    // workbench, MCP-tools, PDF/snapshots/export and the flag/title/interrupt/unqueue routes are implemented too
    // (`routes_workbench.rs`, `routes_extras.rs`); what remains needs a module this build does not have.
    // `/api/model-icons/{name}.svg` is implemented now (G8, served from the bundled index), so nothing is left in
    // this list. Kept as an empty table with the assertion below, so the next route that regresses into a 501 has a
    // place to go rather than being noticed in production.
    let cases: [(Method, String); 0] = [];
    for (method, path) in cases {
        let response = send(&app, signed(method, &path, &fixture.hub)).await;
        assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED, "{path}");
        let body = json_of(response).await;
        assert_eq!(body["code"], "unimplemented", "{path}");
        let asked = path.split('?').next().expect("path");
        assert!(
            body["error"].as_str().expect("message").starts_with(asked),
            "{path}: {body}"
        );
    }

    // A POST that used to be a later slice: `/shell` runs a command now (`routes_terminal.rs`). An empty command is
    // its own refusal, and that is what this checks - the authorisation refusal still comes first.
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/shell"),
            &fixture.hub,
            &json!({ "command": "" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // `/api/mcp` and `file-action` are implemented now (`routes_misc.rs`); what matters here is that neither is a
    // 501 any more, and each gives the refusal its own module defines.
    let response = send(&app, signed_post("/api/mcp", &fixture.hub, &json!({ "name": "x" }))).await;
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a server with no command or url"
    );
    assert!(
        json_of(response).await["error"].is_string(),
        "the refusal carries a message"
    );

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/file-action"),
            &fixture.hub,
            &json!({ "path": "a.txt", "action": "open" }),
        ),
    )
    .await;
    assert_ne!(response.status(), StatusCode::NOT_IMPLEMENTED);
    assert!(
        response.status().is_client_error(),
        "a file that is not there is refused"
    );
}

// ---- the event log is shared, not copied ----------------------------------------------------------------------

#[tokio::test]
async fn a_registered_session_keeps_its_event_log() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let session = Session::new("s9", json!({ "id": "s9" }));
    fixture.hub.register_session("s9", Arc::clone(&session));
    session.emit(json!({ "type": "text", "delta": "kept" }));

    let response = send(
        &app,
        signed(Method::GET, "/api/sessions/s9/events?after=0", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    let hello: Value = serde_json::from_str(hello.data.as_deref().expect("data")).expect("json");
    assert_eq!(hello["seq"], 1);
    assert_eq!(
        hello["resumed"], true,
        "the event emitted before connecting is replayed"
    );
    let frame = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(frame.id, Some(1));
    let event: Value = serde_json::from_str(frame.data.as_deref().expect("data")).expect("json");
    assert_eq!(event["delta"], "kept");
}

// ---------------------------------------------------------------------------------------------------------------
// Starting a session from the web/desktop path

/// `session.new_config`: when the settings name the same provider, the provider-level keys
/// (`api_base`, `auth`, `api_key_env`, `model`, …) are inherited. The web create path used to build its own skeleton —
/// hard-coded `auth: "auto"` and `api_key_env: "OPENAI_API_KEY"`, no `api_base` — so the first turn of every session
/// created there answered `openai-chat needs api_base`.
#[tokio::test]
async fn new_session_inherits_the_active_connections_provider_settings() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.settings,
        json!({
            "provider": "openai-chat",
            "api_base": "https://api.example.com/v1",
            "api_key_env": "EXAMPLE_KEY",
            "auth": "api_key",
            "model": "m",
            "reasoning_effort": "low",
        })
        .to_string(),
    )
    .expect("settings");
    let app = fixture.app();
    let cwd = fixture.workspace.to_string_lossy().into_owned();

    let trusted = send(
        &app,
        signed_post("/api/trust", &fixture.hub, &json!({ "cwd": cwd, "trusted": true })),
    )
    .await;
    assert_eq!(trusted.status(), StatusCode::OK);

    let response = send(&app, signed_post("/api/sessions", &fixture.hub, &json!({ "cwd": cwd }))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = json_of(response).await["id"].as_str().expect("id").to_string();
    let raw = fs::read_to_string(fixture.sessions_root().join(&id).join("config.json")).expect("config");
    let config: Value = serde_json::from_str(&raw).expect("json");

    assert_eq!(config["provider"], "openai-chat");
    assert_eq!(config["api_base"], "https://api.example.com/v1");
    assert_eq!(config["api_key_env"], "EXAMPLE_KEY");
    assert_eq!(config["auth"], "api_key");
    assert_eq!(config["model"], "m");
    assert_eq!(config["reasoning_effort"], "low");
}

#[tokio::test]
async fn create_in_a_worktree_names_the_branch_and_moves_the_session_there() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let repo = fixture.root.join("repo");
    fs::create_dir_all(&repo).expect("repo");
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@example.com"],
        vec!["config", "user.name", "Test"],
        vec!["commit", "-q", "--allow-empty", "-m", "init"],
    ] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    }
    let cwd = control::resolve_path(&repo).to_string_lossy().into_owned();

    let response = send(
        &app,
        signed_post("/api/trust", &fixture.hub, &json!({ "cwd": cwd, "trusted": true })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let response = send(
        &app,
        signed_post(
            "/api/sessions",
            &fixture.hub,
            &json!({ "cwd": cwd, "worktree": { "branch": "topic/one", "base": "" } }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "{}", response.status());
    let body = json_of(response).await;
    let sid = body["id"].as_str().expect("id").to_string();
    let dir = fixture.sessions_root().join(&sid);
    let session: Value = serde_json::from_slice(&fs::read(dir.join("session.json")).expect("read")).expect("json");
    assert_eq!(session["project"], cwd, "the project is the main folder");
    assert_eq!(session["worktree"]["branch"], "topic/one");
    assert_eq!(session["worktree"]["base"], "");
    let workdir = PathBuf::from(session["cwd"].as_str().expect("cwd"));
    assert_ne!(workdir, repo, "the conversation works in the worktree, not the project");
    assert!(workdir.is_dir());
    assert!(
        workdir.starts_with(fixture.hub.freehand_home().join("worktrees")),
        "worktrees live under the injected home: {}",
        workdir.display()
    );
    let current = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(&workdir)
        .output()
        .expect("git");
    assert_eq!(String::from_utf8_lossy(&current.stdout).trim(), "topic/one");
    // The same branch cannot be started twice: 409 with the source's message.
    let response = send(
        &app,
        signed_post(
            "/api/sessions",
            &fixture.hub,
            &json!({ "cwd": cwd, "worktree": { "branch": "topic/one", "base": "" } }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(
        body["error"],
        "A branch named topic/one already exists. Choose another name."
    );
}

#[tokio::test]
async fn session_state_issues_an_asset_ticket_scoped_to_get_assets() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, &format!("/api/sessions/{SID}"), &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let ticket = body["asset_ticket"].as_str().expect("asset ticket").to_string();
    assert!(!ticket.is_empty());
    assert_eq!(body["asset_ticket_expires_in"], 1800.0);

    // A ticket is good for the session's GET assets, not for the whole session.
    let image = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/sessions/{SID}/images/nope.png?ticket={ticket}"))
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request");
    let response = send(&app, image).await;
    assert_ne!(
        response.status(),
        StatusCode::FORBIDDEN,
        "the ticket authorised the image route"
    );

    let context = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/sessions/{SID}/context?ticket={ticket}"))
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request");
    let response = send(&app, context).await;
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "context is not a ticket scope"
    );

    // Only the two documented scopes may receive a ticket.
    let bad = send(
        &app,
        signed(Method::GET, "/api/ticket?scope=/api/sessions/x/context", &fixture.hub),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    let good = send(
        &app,
        signed(
            Method::GET,
            &format!("/api/ticket?scope=/api/sessions/{SID}/&held={ticket}"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(good.status(), StatusCode::OK);
    let body = json_of(good).await;
    assert_ne!(body["ticket"], ticket, "a held ticket is never extended (H5)");
    assert_eq!(body["expires_in"], 1800.0);
    // The event stream is not a ticket route: it carries model/tool output and needs the Bearer token.
    let events = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/sessions/{SID}/events?ticket={ticket}"))
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request");
    assert_eq!(
        send(&app, events).await.status(),
        StatusCode::FORBIDDEN,
        "events is not a ticket route"
    );
}
