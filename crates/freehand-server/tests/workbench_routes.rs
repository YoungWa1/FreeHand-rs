//! M6 workbench routes: `GET /api/workbench/bootstrap.js` (G2) and the action routes (G3 GET, P2 POST).
//!
//! The contract pinned here is the one the page depends on:
//!
//! * `bootstrap.js` is JavaScript, not an action, and its body escapes `<` so a draft cannot close the inline
//!   `<script>` — the one `ensure_ascii=True` in the server (`docs/06-impl-server.md` §2.4);
//! * a workbench refusal is `{"error", "code":"workbench"}` with the action's status, never the router's
//!   `code:"error"` envelope;
//! * an unknown action is a 404 from the table (`code:"workbench"`), and `state` is two different actions by method:
//!   GET reads the whole table, POST patches a delta.
//!
//! Every fixture lives under one temporary root: sessions, the FreeHand home and the settings file are injected, so
//! nothing reads the machine's `~/.freehand`.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};

use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47823;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47823";
const SID: &str = "20261204-140000-wb0001";

struct Fixture {
    hub: Arc<Hub>,
    workspace: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6wb-{token}"));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        // The workbench reads `config.json` from its home; the control layer reads the same file, so both see it.
        let settings = home.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: page_dir(),
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        Self {
            hub: Arc::new(hub),
            workspace,
            home,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn seed_session(&self) -> PathBuf {
        let dir = self.hub.sessions_root().join(SID);
        fs::create_dir_all(&dir).expect("session dir");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "cwd": self.workspace.to_string_lossy(),
                "project": self.workspace.to_string_lossy(),
                "created": "2026-12-04T12:00:00+0800",
                "interactive": true,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({ "model": "gpt-6.1-sol", "reasoning_effort": "high" })).expect("config"),
        )
        .expect("config.json");
        dir
    }
}

fn request(method: Method, path: &str, hub: &Hub) -> Request<Body> {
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

fn header_of<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response.headers().get(name).and_then(|value| value.to_str().ok())
}

// ---- G2 bootstrap.js -------------------------------------------------------------------------------------------

#[tokio::test]
async fn bootstrap_js_is_javascript_and_escapes_angle_brackets() {
    let fixture = Fixture::new();
    freehand_workbench::workbench::ui_state_patch(
        &fixture.home,
        Some(&json!({ "freehand.composer": "</script><中文>" })),
        None,
        None,
    )
    .expect("seed ui state");
    let app = fixture.app();

    let response = send(&app, request(Method::GET, "/api/workbench/bootstrap.js", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_of(&response, "content-type"),
        Some("text/javascript; charset=utf-8"),
        "bootstrap.js is JavaScript, not the action route's JSON"
    );
    assert_eq!(
        response.headers().get_all(header::CACHE_CONTROL).iter().count(),
        1,
        "the source sends no second Cache-Control here"
    );
    let body = String::from_utf8(bytes_of(response).await.to_vec()).expect("utf8");
    assert!(
        body.starts_with("window.freehandSavedState=") && body.ends_with(';'),
        "the page expects `window.freehandSavedState=<json>;`, got {body}"
    );
    assert!(!body.contains('<'), "a bare `<` could close the inline script: {body}");
    assert!(
        body.contains("\\u003c/script>"),
        "`<` must be the source's `\\u003c`: {body}"
    );
    assert!(body.contains("\\u4e2d"), "ensure_ascii=True escapes non-ASCII: {body}");
}

#[tokio::test]
async fn bootstrap_js_is_not_dispatched_as_a_workbench_action() {
    let fixture = Fixture::new();
    let app = fixture.app();
    // An action named `bootstrap.js` does not exist: were the static segment lost to `:action`, this would be the
    // table's 404 JSON instead of the JavaScript the page loads.
    let response = send(&app, request(Method::GET, "/api/workbench/bootstrap.js", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = String::from_utf8(bytes_of(response).await.to_vec()).expect("utf8");
    assert!(!body.contains("\"code\":\"workbench\""), "{body}");
}

#[tokio::test]
async fn bootstrap_js_is_still_behind_authorisation() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let unsigned = Request::builder()
        .method(Method::GET)
        .uri("/api/workbench/bootstrap.js")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request");
    let response = send(&app, unsigned).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        bytes_of(response).await.as_ref(),
        freehand_server::http::auth::GET_DENIED,
        "a refused navigation gets the text 403, not JSON"
    );
}

// ---- G3 GET /api/workbench/{action} ---------------------------------------------------------------------------

#[tokio::test]
async fn workbench_state_reads_the_ui_table() {
    let fixture = Fixture::new();
    freehand_workbench::workbench::ui_state_patch(
        &fixture.home,
        Some(&json!({ "freehand.draft": "saved" })),
        Some(&json!("client-1")),
        Some(&json!(1)),
    )
    .expect("seed ui state");
    let app = fixture.app();

    let response = send(&app, request(Method::GET, "/api/workbench/state", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["freehand.draft"], json!("saved"));
}

#[tokio::test]
async fn workbench_health_has_the_documented_fields() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/workbench/health", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    for key in [
        "version",
        "pid",
        "started",
        "busy",
        "build",
        "home",
        "git",
        "disk_free",
        "ui_bytes",
        "terminals",
        "config_ok",
        "config_error",
    ] {
        assert!(body.get(key).is_some(), "health is missing `{key}`: {body}");
    }
    assert_eq!(body["build"], json!("test-build"));
    assert_eq!(body["home"], json!(fixture.home.to_string_lossy()));
}

#[tokio::test]
async fn workbench_unknown_action_is_a_workbench_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        request(Method::GET, "/api/workbench/no-such-action", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["error"], json!("Not found."));
    assert_eq!(
        body["code"],
        json!("workbench"),
        "a workbench refusal keeps its own envelope: {body}"
    );
}

#[tokio::test]
async fn workbench_files_before_a_session_is_a_workbench_409() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/workbench/files", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("workbench"));
    assert_eq!(body["error"], json!("Open or create a conversation first."));
}

#[tokio::test]
async fn workbench_files_lists_the_session_folder() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("notes.txt"), b"hi").expect("file");
    let app = fixture.app();
    let path = format!("/api/workbench/files?session={SID}");
    let response = send(&app, request(Method::GET, &path, &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let items = body["items"].as_array().expect("items");
    assert!(items.iter().any(|item| item["name"] == json!("notes.txt")));
}

// ---- P2 POST /api/workbench/{action} --------------------------------------------------------------------------

#[tokio::test]
async fn workbench_post_state_patches_the_database() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/workbench/state",
            &fixture.hub,
            &json!({ "changes": { "freehand.draft": "typed" }, "client": "c1", "seq": 1 }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));

    let read = send(&app, request(Method::GET, "/api/workbench/state", &fixture.hub)).await;
    assert_eq!(json_of(read).await["freehand.draft"], json!("typed"));
}

#[tokio::test]
async fn workbench_post_unknown_action_is_a_workbench_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, signed_post("/api/workbench/nope", &fixture.hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["error"], json!("Not found."));
    assert_eq!(body["code"], json!("workbench"));
}

#[tokio::test]
async fn workbench_post_purge_without_confirm_is_a_workbench_400() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/workbench/purge",
            &fixture.hub,
            &json!({ "id": "20261204-140000-wb0001" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("workbench"));
    assert_eq!(body["error"], json!("Type the session ID to permanently delete it."));
}

#[tokio::test]
async fn workbench_terminal_start_is_a_real_terminal_now() {
    // It used to be a documented 501; `routes_terminal.rs` serves it through ConPTY, so what matters is that the
    // route reaches that handler and reports its own outcome instead of the unimplemented stub.
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/workbench/terminal",
            &fixture.hub,
            &json!({ "action": "start", "session": SID }),
        ),
    )
    .await;
    assert_ne!(response.status(), StatusCode::NOT_IMPLEMENTED);
    let body = json_of(response).await;
    assert_ne!(body["code"], json!("unimplemented"), "{body}");
    assert!(
        !body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("not implemented yet"),
        "{body}"
    );
}

#[tokio::test]
async fn workbench_terminal_start_with_a_dangerous_command_is_refused_by_the_approval_gate() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(
        fixture.home.join("extras.json"),
        br#"{"approval":{"enabled":true,"mode":"deny","extra_patterns":[]}}"#,
    )
    .expect("extras");
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/workbench/terminal",
            &fixture.hub,
            &json!({ "action": "start", "session": SID, "command": "rm -rf /tmp/x" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("workbench"));
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("approval gate refused"),
        "{body}"
    );
}

#[tokio::test]
async fn percent_encoded_terminal_input_is_refused_by_the_gate() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(
        fixture.home.join("extras.json"),
        br#"{"approval":{"enabled":true,"mode":"deny","extra_patterns":[]}}"#,
    )
    .expect("extras");
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/workbench/%74erminal",
            &fixture.hub,
            &json!({ "action": "input", "session": SID, "id": "no-such-terminal", "text": "rm -rf /tmp/x
" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("workbench"));
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("approval gate refused"),
        "{body}"
    );
}

#[tokio::test]
async fn workbench_tasks_reports_the_running_turns_doing_object() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    fs::create_dir_all(dir.join(".state")).expect("state dir");
    fs::write(
        dir.join(".state").join("meta.json"),
        serde_json::to_vec(&json!({
            "turn": 1,
            "status": "running",
            "model_calls": 2,
            "bash_calls": 1
        }))
        .expect("meta"),
    )
    .expect("meta.json");

    let controller = fixture.hub.controller(SID).expect("controller");
    controller.set_busy(true);
    controller.observe(
        "tool_start",
        &json!({ "name": "bash", "args": { "description": "  Run   tests ", "command": "cargo test" } }),
    );
    assert_eq!(
        controller.doing(),
        Some(json!({ "kind": "command", "text": "Run tests", "label": "Run tests" }))
    );

    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/workbench/tasks", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let row = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == SID)
        .unwrap_or_else(|| panic!("session row missing: {body}"));
    assert_eq!(row["busy"], true);
    assert_eq!(
        row["doing"],
        json!({ "kind": "command", "text": "Run tests", "label": "Run tests" }),
        "0.2.2 Activity draws the object shape `Controller.doing()` returns, not a bare string"
    );
    assert_eq!(row["steps"], 2);
    assert_eq!(row["commands"], 1);

    // An ended turn clears the live step; Activity keeps the row without a `doing` object.
    controller.observe("turn_end", &json!({ "status": "replied", "summary": "done" }));
    controller.set_busy(false);
    let response = send(&app, request(Method::GET, "/api/workbench/tasks", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let row = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == SID)
        .unwrap_or_else(|| panic!("session row missing: {body}"));
    assert_eq!(row["busy"], false);
    assert_eq!(row["doing"], Value::Null, "{row}");
}
