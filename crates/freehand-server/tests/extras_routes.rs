//! M6 extras routes: PDF (G4), MCP tools (G14), snapshot views (G22/G23), export (G25) and the session operations
//! that are a file write (P18 `flag`, P21 `interrupt`, P22 `unqueue`, P25 `title`).
//!
//! The module under test (`freehand-workbench`) already has its own acceptance suite; these tests pin the HTTP
//! contract this crate adds: which status, which envelope, which header, and the validation order.
//!
//! The snapshot tests do run `git` (the private store under the injected home); the MCP test needs a Python
//! interpreter for its fake stdio server, resolved the same way `freehand-workbench/tests/mcp.rs` resolves it.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};

use freehand_server::control;
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
use freehand_workbench::snapshots;
mod common;

use common::*;

const PORT: u16 = 47824;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47824";
const SID: &str = "20261204-140000-ex0001";

struct Fixture {
    hub: Arc<Hub>,
    workspace: PathBuf,
    home: PathBuf,
    settings: PathBuf,
    root: PathBuf,
}

fn page_dir() -> Option<PathBuf> {
    let local = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    if local.is_dir() {
        return Some(local);
    }
    let upstream = PathBuf::from(r"E:\Agent\FreeHand\src\freehand\web");
    upstream.is_dir().then_some(upstream)
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6ex-{token}"));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = home.join("config.json");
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
        hub.freehand_home = Some(home.clone());
        Self {
            hub: Arc::new(hub),
            workspace,
            home,
            settings,
            root,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    /// One session: `session.json` (with a title that exercises the export file name), `config.json`, a journal with
    /// one user turn, and an empty `messages.json`.
    fn seed_session(&self) -> PathBuf {
        let dir = self.hub.sessions_root().join(SID);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "title": "Hello 世界",
                "cwd": self.workspace.to_string_lossy(),
                "project": self.workspace.to_string_lossy(),
                "created": "2026-12-04T12:00:00+0800",
                "interactive": true,
                "turns": 1,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({ "model": "gpt-6.1-sol", "reasoning_effort": "high" })).expect("config"),
        )
        .expect("config.json");
        fs::write(dir.join("messages.json"), b"[]").expect("messages");
        fs::write(
            dir.join("log/journal.jsonl"),
            "{\"kind\":\"user\",\"text\":\"hello there\",\"at\":1}\n\
             {\"kind\":\"assistant\",\"text\":\"hi\",\"at\":2}\n",
        )
        .expect("journal");
        dir
    }

    /// A session whose one checkpoint has a recorded turn end and one changed file, as `/changes` and
    /// `/rewind-preview` read them. Returns the checkpoint commit.
    fn seed_checkpoint(&self) -> String {
        let dir = self.seed_session();
        fs::write(self.workspace.join("tracked.txt"), b"one\n").expect("first version");
        let store = snapshots::begin_under(&self.home, &control::home_dir(), &self.workspace, &dir)
            .expect("begin snapshot store");
        let first = store.last_commit().expect("the first checkpoint");
        fs::write(self.workspace.join("tracked.txt"), b"two\n").expect("second version");
        let report = snapshots::diff(&store, &first, None, 0, "").expect("diff");
        let to = report["to"].as_str().expect("the closing commit").to_string();
        snapshots::finish(&store, &first, &to).expect("record the turn end");
        first
    }

    /// Set the `mcp_servers` table, keeping the rest of the settings.
    fn seed_mcp(&self, name: &str, spec: Value) {
        let mut settings: Value =
            serde_json::from_str(&fs::read_to_string(&self.settings).unwrap_or_default()).unwrap_or(json!({}));
        settings["mcp_servers"] = json!({ name: spec });
        fs::write(&self.settings, serde_json::to_vec(&settings).expect("settings")).expect("write settings");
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

// ---- G4 /api/sessions/{sid}/pdf -------------------------------------------------------------------------------

#[tokio::test]
async fn pdf_route_serves_the_bytes_inline() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("manual.pdf"), b"%PDF-1.4\n%fake\n").expect("pdf");
    let app = fixture.app();

    let response = send(
        &app,
        request(
            Method::GET,
            &format!("/api/sessions/{SID}/pdf?path=manual.pdf"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_of(&response, "content-type"), Some("application/pdf"));
    assert_eq!(header_of(&response, "content-disposition"), Some("inline"));
    assert_eq!(
        header_of(&response, "content-security-policy"),
        Some("sandbox; frame-ancestors 'self'")
    );
    assert_eq!(&bytes_of(response).await[..5], b"%PDF-");
}

#[tokio::test]
async fn pdf_route_refuses_a_file_that_is_not_a_pdf() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("notes.txt"), b"plain").expect("text");
    let app = fixture.app();

    let response = send(
        &app,
        request(
            Method::GET,
            &format!("/api/sessions/{SID}/pdf?path=notes.txt"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let body = json_of(response).await;
    assert_eq!(body["error"], json!("Not a PDF."));
}

// ---- G14 /api/mcp/{name}/tools --------------------------------------------------------------------------------

const FAKE_MCP: &str = r#"
import json, sys

def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    message = json.loads(line)
    method = message.get("method")
    mid = message.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "fake", "version": "1"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [
            {"name": "echo", "description": "  Say it back.  "},
            {"name": "long", "description": "x" * 500},
            {"description": "no name, so the route drops it"}]}})
"#;

fn python() -> &'static PathBuf {
    static FOUND: OnceLock<PathBuf> = OnceLock::new();
    FOUND.get_or_init(|| {
        let mut interpreters: Vec<PathBuf> = Vec::new();
        if let Ok(path) = std::env::var("FREEHAND_TEST_PYTHON") {
            // The variable names the interpreter itself, not a virtualenv directory.
            interpreters.push(PathBuf::from(path));
        }
        let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        if let Some(workspace) = crate_dir.parent().and_then(|path| path.parent()) {
            if let Some(sibling) = workspace.parent() {
                let venv = sibling.join("FreeHand").join(".venv");
                interpreters.push(venv.join("Scripts").join("python.exe"));
                interpreters.push(venv.join("bin").join("python"));
            }
            let venv = workspace.join(".venv");
            interpreters.push(venv.join("Scripts").join("python.exe"));
            interpreters.push(venv.join("bin").join("python"));
        }
        interpreters.extend([PathBuf::from("python"), PathBuf::from("python3"), PathBuf::from("py")]);
        let mut tried = Vec::new();
        for candidate in interpreters {
            match Command::new(&candidate).args(["-c", "print(1)"]).output() {
                Ok(output) if output.status.success() => return candidate,
                Ok(output) => tried.push(format!("{}: exit {:?}", candidate.display(), output.status.code())),
                Err(error) => tried.push(format!("{}: {error}", candidate.display())),
            }
        }
        panic!(
            "no Python interpreter for the fake MCP server; tried {}; set FREEHAND_TEST_PYTHON",
            tried.join(", ")
        );
    })
}

#[tokio::test]
async fn mcp_tools_lists_a_stdio_server() {
    let fixture = Fixture::new();
    let script = fixture.root.join("fake_mcp.py");
    fs::write(&script, FAKE_MCP).expect("fake server");
    fixture.seed_mcp(
        "fake",
        json!({
            "command": python().to_string_lossy(),
            "args": [script.to_string_lossy()],
        }),
    );
    let app = fixture.app();

    let response = send(&app, request(Method::GET, "/api/mcp/fake/tools", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let tools = body["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 2, "the tool without a name is dropped: {body}");
    assert_eq!(tools[0]["name"], json!("echo"));
    assert_eq!(
        tools[0]["description"],
        json!("Say it back."),
        "the description is trimmed"
    );
    assert_eq!(
        tools[1]["description"].as_str().unwrap_or_default().chars().count(),
        400,
        "and cut at 400 characters"
    );
}

#[tokio::test]
async fn mcp_tools_unknown_server_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/mcp/nope/tools", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["error"], json!("No such MCP server."));
    assert_eq!(body["code"], json!("error"));
}

#[tokio::test]
async fn mcp_tools_unreachable_server_is_502() {
    let fixture = Fixture::new();
    fixture.seed_mcp("dead", json!({ "url": "http://127.0.0.1:1/mcp" }));
    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/mcp/dead/tools", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("error"));
    assert!(
        body["error"].as_str().unwrap_or_default().starts_with("dead:"),
        "the message is `<name>: <why>`: {body}"
    );
}

// ---- G22 /api/sessions/{sid}/changes ---------------------------------------------------------------------------

#[tokio::test]
async fn changes_refuses_a_commit_that_is_not_a_checkpoint() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    for query in ["commit=not-a-sha", "to=NOTHEX123", "commit=abc"] {
        let response = send(
            &app,
            request(
                Method::GET,
                &format!("/api/sessions/{SID}/changes?{query}"),
                &fixture.hub,
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "query {query}");
        let body = json_of(response).await;
        assert_eq!(body["error"], json!("That is not a checkpoint."));
    }
}

#[tokio::test]
async fn changes_without_a_checkpoint_is_the_empty_report() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        request(Method::GET, &format!("/api/sessions/{SID}/changes"), &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body, json!({ "files": [], "patch": "", "label": "" }));
}

#[tokio::test]
async fn changes_shows_the_last_checkpoint() {
    let fixture = Fixture::new();
    fixture.seed_checkpoint();
    let app = fixture.app();
    let response = send(
        &app,
        request(Method::GET, &format!("/api/sessions/{SID}/changes"), &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["label"], json!(""), "the checkpoint's own label");
    let files = body["files"].as_array().expect("files");
    assert!(files.iter().any(|file| file["path"] == json!("tracked.txt")), "{body}");
    assert!(!body["patch"].as_str().unwrap_or_default().is_empty());
}

// ---- G23 /api/sessions/{sid}/rewind-preview --------------------------------------------------------------------

#[tokio::test]
async fn rewind_preview_out_of_range_is_a_refusal() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        request(
            Method::GET,
            &format!("/api/sessions/{SID}/rewind-preview?n=3"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("refused"));
    assert_eq!(body["error"], json!("There is no such message to go back to."));
    assert_eq!(body["detail"], json!(""));
}

#[tokio::test]
async fn rewind_preview_without_a_checkpoint_says_off() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        request(
            Method::GET,
            &format!("/api/sessions/{SID}/rewind-preview?n=0"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["files"], json!([]));
    assert_eq!(body["off"], json!("No saved file checkpoint for this message."));
}

#[tokio::test]
async fn rewind_preview_lists_the_files_a_rewind_would_restore() {
    let fixture = Fixture::new();
    let commit = fixture.seed_checkpoint();
    fs::write(
        fixture.hub.sessions_root().join(SID).join("messages.json"),
        serde_json::to_vec(&json!([{ "commit": commit, "items": 0, "time": 1700000000 }])).expect("messages"),
    )
    .expect("messages.json");
    let app = fixture.app();
    let response = send(
        &app,
        request(
            Method::GET,
            &format!("/api/sessions/{SID}/rewind-preview?n=0"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let files = body["files"].as_array().expect("files");
    assert!(files.iter().any(|file| file["path"] == json!("tracked.txt")), "{body}");
}

// ---- G25 /api/sessions/{sid}/export ----------------------------------------------------------------------------

#[tokio::test]
async fn export_markdown_is_an_attachment_with_two_file_names() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        request(
            Method::GET,
            &format!("/api/sessions/{SID}/export?format=md"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_of(&response, "content-type"),
        Some("text/markdown; charset=utf-8")
    );
    let disposition = header_of(&response, "content-disposition").expect("attachment");
    assert!(
        disposition.starts_with("attachment; filename=\"freehand-Hello.md\"; filename*=UTF-8''"),
        "an ASCII name and the real one: {disposition}"
    );
    assert!(disposition.contains("%E4%B8%96%E7%95%8C"), "{disposition}");
    assert_eq!(header_of(&response, "content-security-policy"), Some("sandbox"));
    let body = String::from_utf8(bytes_of(response).await.to_vec()).expect("utf8");
    assert!(body.contains("hello there"), "{body}");
}

#[tokio::test]
async fn export_html_is_an_attachment() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        request(Method::GET, &format!("/api/sessions/{SID}/export"), &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_of(&response, "content-type"), Some("text/html; charset=utf-8"));
    assert_eq!(header_of(&response, "content-security-policy"), Some("sandbox"));
    let disposition = header_of(&response, "content-disposition").expect("attachment");
    assert!(disposition.ends_with(".html"), "{disposition}");
    let body = String::from_utf8(bytes_of(response).await.to_vec()).expect("utf8");
    assert!(body.to_lowercase().contains("<!doctype html>"), "{body}");
}

#[tokio::test]
async fn export_unknown_session_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, request(Method::GET, "/api/sessions/nope/export", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["code"], json!("error"));
}

// ---- P18 flag --------------------------------------------------------------------------------------------------

#[tokio::test]
async fn flag_pins_and_archiving_clears_the_pin() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    let pinned = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/flag"),
            &fixture.hub,
            &json!({ "name": "pinned", "on": true }),
        ),
    )
    .await;
    assert_eq!(pinned.status(), StatusCode::OK);
    assert_eq!(json_of(pinned).await["state"]["pinned"], json!(true));

    let archived = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/flag"),
            &fixture.hub,
            &json!({ "name": "archived", "on": true }),
        ),
    )
    .await;
    assert_eq!(archived.status(), StatusCode::OK);
    let state = json_of(archived).await;
    assert_eq!(state["state"]["archived"], json!(true));
    assert_eq!(
        state["state"]["pinned"],
        json!(false),
        "an archived session is out of the list, so the pin goes too"
    );
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("session.json")).expect("session")).expect("json");
    assert_eq!(saved["archived"], json!(true));
    assert!(saved.get("pinned").is_none(), "{saved}");
}

#[tokio::test]
async fn flag_refuses_another_flag() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/flag"),
            &fixture.hub,
            &json!({ "name": "starred", "on": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_of(response).await["error"],
        json!("A session is pinned or archived.")
    );
}

// ---- P25 title -------------------------------------------------------------------------------------------------

#[tokio::test]
async fn title_collapses_whitespace_and_saves_it() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/title"),
            &fixture.hub,
            &json!({ "title": "  a   b  " }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["state"]["title"], json!("a b"));
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("session.json")).expect("session")).expect("json");
    assert_eq!(saved["title"], json!("a b"));
}

#[tokio::test]
async fn title_unknown_session_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post("/api/sessions/nope/title", &fixture.hub, &json!({ "title": "x" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

// ---- P21 interrupt / P22 unqueue / the routes still unimplemented ----------------------------------------------

#[tokio::test]
async fn interrupt_answers_ok_when_nothing_is_running() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/interrupt"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));
}

#[tokio::test]
async fn interrupt_unknown_session_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post("/api/sessions/nope/interrupt", &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["code"], json!("error"));
}

#[tokio::test]
async fn unqueue_is_refused_because_nothing_can_be_queued() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/unqueue"),
            &fixture.hub,
            &json!({ "text": "hello", "queue_id": "" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("refused"));
    assert_eq!(body["error"], json!("The model has read it already."));
}

#[tokio::test]
async fn nothing_answers_501_any_more() {
    // `shell` was the last one; it runs through ConPTY now (`routes_terminal.rs`). An empty command is its own
    // refusal, which is the check that the route reaches a handler rather than the unimplemented stub.
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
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
    assert_ne!(json_of(response).await["code"], json!("unimplemented"));
}
