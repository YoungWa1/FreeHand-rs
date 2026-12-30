//! The three routes that were kept at `501`: model icons (P1), MCP servers (P11), file actions (P12).
//!
//! `server.rs` still holds the 501 placeholders (another change owns it), so every test mounts
//! [`routes_misc::register`] on a bare router with this crate's `Arc<Hub>`. The handlers do their own
//! `AllowedPost` check, so the requests below are signed exactly as the page signs them.
//!
//! Model-icon answers are compared through a synthetic index: the bundled `model-icons.json` is a build artefact of
//! the sidecar build and a test must not depend on where this checkout happens to keep it.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};

use freehand_server::http::routes_misc::{
    self, action_with, icon_for, linked_file_action, norm, parse_mcp, plan_action, run_file_command_with,
    ActionExecutor, ActionFailure, ActionPlan, ModelIcons,
};
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47829;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47829";
const SID: &str = "20261204-190000-mx0001";

struct Fixture {
    hub: Arc<Hub>,
    workspace: PathBuf,
    settings: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6misc-{token}"));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = home.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings.clone());
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home);
        Self {
            hub: Arc::new(hub),
            workspace,
            settings,
            root,
        }
    }

    fn app(&self) -> Router {
        routes_misc::register(Router::<Arc<Hub>>::new()).with_state(Arc::clone(&self.hub))
    }

    fn seed_session(&self) {
        let dir = self.root.join("sessions").join(SID);
        fs::create_dir_all(&dir).expect("session dir");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "title": "misc",
                "cwd": self.workspace.to_string_lossy(),
                "project": self.workspace.to_string_lossy(),
                "created": "2026-12-04T19:00:00+0800",
                "interactive": true,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(dir.join("config.json"), b"{}").expect("config");
    }

    fn read_settings(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(&self.settings).unwrap_or_default()).unwrap_or_else(|_| json!({}))
    }

    fn seed_mcp(&self, name: &str, spec: Value) {
        let mut settings = self.read_settings();
        settings["mcp_servers"] = json!({ name: spec });
        fs::write(&self.settings, serde_json::to_vec(&settings).expect("settings")).expect("write");
    }
}

fn base_request(path: &str, hub: &Hub) -> axum::http::request::Builder {
    Request::builder()
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
}

fn signed_post(path: &str, hub: &Hub, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    base_request(path, hub)
        .method(Method::POST)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request")
}

async fn post_json(app: &Router, hub: &Hub, path: &str, body: Value) -> (StatusCode, Value) {
    let response = send(app, signed_post(path, hub, &body)).await;
    let status = response.status();
    (status, json_of(response).await)
}

fn names_of(value: &Value) -> Vec<String> {
    value["icons"]
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

// ---- P1: POST /api/model-icons ---------------------------------------------------------------------------------

#[tokio::test]
async fn model_icons_takes_the_first_thousand_names() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let asked: Vec<Value> = (0..1005).map(|i| json!(format!("model-{i}"))).collect();
    let (status, body) = post_json(&app, &fixture.hub, "/api/model-icons", json!({ "models": asked })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names_of(&body).len(), 1000);
}

#[tokio::test]
async fn model_icons_cuts_each_name_at_two_hundred_characters() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let long: String = "a".repeat(250);
    let body = json!({ "models": [long, "b".repeat(200), "c".repeat(199)] });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/model-icons", body).await;
    assert_eq!(status, StatusCode::OK);
    let names = names_of(&answer);
    assert_eq!(names.len(), 3);
    assert!(names.iter().all(|name| name.chars().count() <= 200));
    assert!(names.contains(&"a".repeat(200)));
    assert!(names.contains(&"c".repeat(199)));
}

#[tokio::test]
async fn model_icons_drops_falsy_entries() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({ "models": ["", "claude-opus-5-5", null, 0, false, []] });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/model-icons", body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names_of(&answer), vec!["claude-opus-5-5".to_string()]);
}

#[tokio::test]
async fn model_icons_answers_an_empty_map_without_a_models_list() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let (status, answer) = post_json(&app, &fixture.hub, "/api/model-icons", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(names_of(&answer).is_empty());
}

/// The synthetic catalog of `test_model_icons.CATALOG`, in the bundled document's shape.
fn synthetic_index() -> ModelIcons {
    ModelIcons::from_json(
        &json!({
            "icons": ["claude-color", "openai", "meta-color", "qwen-color", "grok"],
            "models": {
                "claude-opus-4-5": "anthropic",
                "gpt-4o": "openai",
                "llama-3-3-70b": "meta"
            },
            "families": { "claude": "anthropic", "gpt": "openai", "llama": "meta" },
            "family_of": { "claude-opus-4-5": "claude", "llama-3-3-70b": "llama" },
            "heads": ["claude", "gpt", "llama", "qwen", "grok"]
        })
        .to_string(),
    )
}

#[test]
fn model_icons_follow_the_upstream_resolution_order() {
    let index = synthetic_index();
    assert_eq!(icon_for("claude-opus-4-5", &index), "claude-color");
    assert_eq!(icon_for("claude-opus-9-1", &index), "claude-color"); // newer than the catalog
    assert_eq!(
        icon_for("acme-dev-anthropic-claude-opus-4-5-20260101", &index),
        "claude-color"
    );
    assert_eq!(icon_for("gpt-4o", &index), "openai");
    assert_eq!(icon_for("llama-3-3-70b", &index), "meta-color"); // the family's maker, not the host
    assert_eq!(icon_for("qwen3-coder-plus", &index), "qwen-color");
    assert_eq!(icon_for("openrouter/anthropic/claude-opus-4-5", &index), "claude-color");
    assert_eq!(icon_for("totally-unknown-model", &index), "");
    assert_eq!(icon_for("", &index), "");
    assert_eq!(icon_for("claude-opus-4-5", &ModelIcons::default()), "");
    assert_eq!(norm("Claude_Opus 4.5"), "claude-opus-4-5");
}

/// A smoke test over the bundled document when this checkout has it (it is a sidecar build artefact): the same
/// answers `06-impl-core.md` §2.2.15 records for the real index.
#[test]
fn bundled_model_icons_resolve_when_the_resource_is_present() {
    let index = routes_misc::icons_index();
    // When this checkout has the sidecar build, the loader must have found it: an empty index there is a broken
    // candidate path, not a checkout without the resource.
    let bundled = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/sidecar/dist/freehand/_internal/freehand/model-icons.json");
    if index.is_empty() {
        assert!(
            !bundled.is_file(),
            "the bundled model-icons.json exists but was not loaded"
        );
        return; // the resource is optional here; `model_icons_follow_the_upstream_resolution_order` pins the rules
    }
    assert_eq!(icon_for("claude-opus-5-5", index), "claude-color");
    assert_eq!(icon_for("gpt-6-astra", index), "openai");
    assert_eq!(icon_for("nobody-1", index), "");
}

// ---- P11: POST /api/mcp ----------------------------------------------------------------------------------------
#[tokio::test]
async fn mcp_adds_a_stdio_server_from_the_two_lines() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({
        "name": "fs",
        "command_line": "npx -y server-fs /tmp",
        "pairs_line": "TOKEN=a=b ROOT=c"
    });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["mcp"][0]["name"], "fs");
    assert_eq!(answer["mcp"][0]["kind"], "command");
    let spec = fixture.read_settings()["mcp_servers"]["fs"].clone();
    assert_eq!(spec["command"], "npx");
    assert_eq!(spec["args"], json!(["-y", "server-fs", "/tmp"]));
    assert_eq!(spec["env"], json!({ "TOKEN": "a=b", "ROOT": "c" }));
}

#[tokio::test]
async fn mcp_adds_an_http_server_with_headers() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({
        "name": "web.tools",
        "url": "https://example.test/mcp",
        "pairs": { "Authorization": "Bearer x", "ignored": 3 }
    });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["mcp"][0]["kind"], "url");
    let spec = fixture.read_settings()["mcp_servers"]["web.tools"].clone();
    assert_eq!(spec["url"], "https://example.test/mcp");
    assert_eq!(spec["headers"], json!({ "Authorization": "Bearer x" }));
}

#[tokio::test]
async fn mcp_rejects_a_name_that_is_not_allowed() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({ "name": "bad name", "command_line": "npx" });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"], "A server's name is letters, digits, `_`, `.` and `-`.");
    assert_eq!(answer["code"], "error");
}

#[tokio::test]
async fn mcp_removes_a_server_without_checking_the_name() {
    let fixture = Fixture::new();
    fixture.seed_mcp("a", json!({ "command": "npx" }));
    let mut settings = fixture.read_settings();
    settings["mcp_servers"]["b"] = json!({ "url": "https://example.test/mcp" });
    fs::write(&fixture.settings, serde_json::to_vec(&settings).expect("settings")).expect("write");
    let app = fixture.app();
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", json!({ "name": "a", "remove": true })).await;
    assert_eq!(status, StatusCode::OK);
    let servers = answer["mcp"].as_array().cloned().unwrap_or_default();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0]["name"], "b");
}

#[tokio::test]
async fn mcp_replaces_one_server_and_keeps_the_others() {
    let fixture = Fixture::new();
    fixture.seed_mcp("keep", json!({ "url": "https://example.test/old" }));
    let app = fixture.app();
    let body = json!({ "name": "keep", "url": "https://example.test/new" });
    let (status, _) = post_json(&app, &fixture.hub, "/api/mcp", body).await;
    assert_eq!(status, StatusCode::OK);
    let servers = fixture.read_settings()["mcp_servers"].clone();
    assert_eq!(servers.as_object().map(|map| map.len()), Some(1));
    assert_eq!(servers["keep"]["url"], "https://example.test/new");
}

#[tokio::test]
async fn mcp_refuses_a_body_with_neither_command_nor_url() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", json!({ "name": "x" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer["error"],
        "Give the command that starts the server, or its http(s) address."
    );
}

#[tokio::test]
async fn mcp_reports_a_bad_pairs_line_as_a_workbench_error() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({ "name": "x", "command_line": "npx", "pairs_line": "NOVALUE" });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["code"], "workbench");
    assert_eq!(answer["error"], "Use NAME=VALUE for each entry.");
}

#[tokio::test]
async fn mcp_reports_an_unclosed_quote_as_a_workbench_error() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({ "name": "x", "command_line": "\"npx" });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/mcp", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["code"], "workbench");
    assert_eq!(answer["error"], "Check the quotes: No closing quotation");
}

#[test]
fn parse_mcp_splits_like_python_shlex() {
    let (argv, pairs) = parse_mcp("npx -y \"a b\" 'c d' e\\ f", "A=1 B=two\\ words").unwrap();
    assert_eq!(argv, vec!["npx", "-y", "a b", "c d", "e f"]);
    assert_eq!(pairs.get("A").map(String::as_str), Some("1"));
    assert_eq!(pairs.get("B").map(String::as_str), Some("two words"));
    assert_eq!(parse_mcp("", "").unwrap(), (Vec::new(), Default::default()));
    assert_eq!(
        parse_mcp("a\\", "").unwrap_err(),
        "Check the quotes: No escaped character"
    );
    assert_eq!(
        parse_mcp("\"a", "").unwrap_err(),
        "Check the quotes: No closing quotation"
    );
}

// ---- P12: file-action ------------------------------------------------------------------------------------------

#[tokio::test]
async fn file_action_refuses_a_path_outside_the_session() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let outside = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("misc-outside-{}.txt", Hub::token()));
    fs::write(&outside, b"outside").expect("outside file");
    let app = fixture.app();
    // 0.2.1: revealing an explicitly named external file is allowed; every other action still refuses it.
    let body = json!({ "path": outside.to_string_lossy(), "action": "open" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    let _ = fs::remove_file(&outside);
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        answer["error"],
        "This file is outside the session's working, session and temporary directories."
    );
}

#[tokio::test]
async fn file_action_reveal_refuses_a_relative_path_that_leaves_the_session() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    // A relative path with `..` is not an explicitly named location. The fixture root sits in a
    // `freehand-*` temp folder (scoped temp), so the file is put directly in the OS temp directory.
    let name = format!("misc-outside-{}.txt", Hub::token());
    let outside = std::env::temp_dir().join(&name);
    fs::write(&outside, b"outside").expect("outside file");
    let relative = Path::new("..").join("..").join(&name);
    let body = json!({ "path": relative.to_string_lossy(), "action": "reveal" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    let _ = fs::remove_file(&outside);
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        answer["error"],
        "This file is outside the session's working, session and temporary directories."
    );
}

#[tokio::test]
async fn file_action_rejects_an_unknown_action() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("note.txt"), b"hello").expect("note");
    let app = fixture.app();
    let body = json!({ "path": "note.txt", "action": "delete" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"], "Unknown file action.");
}

#[tokio::test]
async fn file_action_refuses_to_open_a_file_type_outside_the_allowlist() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("run.exe"), b"MZ").expect("exe");
    let app = fixture.app();
    let body = json!({ "path": "run.exe", "action": "open" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        answer["error"],
        "This type of file is not opened automatically. Use Show in folder or Download instead."
    );
}

/// `"url"` was this port's 0.1.1 spelling of `open`; upstream's action set dropped it, so it is now a 400 like any
/// other word that is not one of the five.
#[tokio::test]
async fn file_action_rejects_the_old_url_action() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("note.txt"), b"hello").expect("note");
    let app = fixture.app();
    let body = json!({ "path": "note.txt", "action": "url" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"], "Unknown file action.");
}

/// `browser` needs an HTML document *and* the address the preview origin minted; without either it is the 415.
#[tokio::test]
async fn file_action_browser_refuses_non_html_and_the_missing_preview_url() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("note.txt"), b"hello").expect("note");
    let app = fixture.app();
    let body = json!({ "path": "note.txt", "action": "browser" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(answer["error"], "Open in browser is available for HTML pages.");
}

/// `editor` needs a text or code file and one of the four supported editor names.
#[tokio::test]
async fn file_action_editor_refuses_an_unsupported_editor_name() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("note.txt"), b"hello").expect("note");
    let app = fixture.app();
    let body = json!({ "path": "note.txt", "action": "editor", "editor": "vim" });
    let (status, answer) = post_json(&app, &fixture.hub, &format!("/api/sessions/{SID}/file-action"), body).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(answer["error"], "Choose a supported editor and a text or code file.");
}

#[tokio::test]
async fn file_action_answers_404_for_a_session_that_does_not_exist() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let body = json!({ "path": "note.txt", "action": "reveal" });
    let (status, answer) = post_json(&app, &fixture.hub, "/api/sessions/nope/file-action", body).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["error"], "No such session.");
}

/// The planner the source builds (`server.linked_file_action`), pinned per platform.
#[test]
fn file_action_plan_matches_the_source_argv() {
    let path = Path::new("C:\\work\\note.txt");
    if cfg!(windows) {
        assert_eq!(
            plan_action("open", path, "", "code"),
            ActionPlan::ShellOpen(path.to_path_buf())
        );
        assert_eq!(
            plan_action("reveal", path, "", "code"),
            ActionPlan::Spawn {
                program: "explorer.exe".into(),
                args: vec!["/select,".into(), path.as_os_str().to_os_string()],
            }
        );
        // `browser` hands the preview origin's URL to the shell, not the file.
        assert_eq!(
            plan_action("browser", path, "http://127.0.0.1:9/g/note.html", "code"),
            ActionPlan::ShellOpen(PathBuf::from("http://127.0.0.1:9/g/note.html"))
        );
        // `editor` runs the editor's own command with the file as its one argument.
        assert_eq!(
            plan_action("editor", path, "", "cursor"),
            ActionPlan::Spawn {
                program: "cursor".into(),
                args: vec![path.as_os_str().to_os_string()],
            }
        );
    } else {
        assert!(matches!(
            plan_action("reveal", path, "", "code"),
            ActionPlan::Spawn { .. }
        ));
    }
}

struct Recording {
    calls: RefCell<Vec<ActionPlan>>,
    outcome: Recorded,
}

enum Recorded {
    Started,
    Status(i32),
    Failed,
    TimedOut,
}

impl Recording {
    fn new(outcome: Recorded) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            outcome,
        }
    }
}

impl ActionExecutor for Recording {
    fn run(&self, plan: &ActionPlan) -> Result<Option<i32>, ActionFailure> {
        self.calls.borrow_mut().push(plan.clone());
        match self.outcome {
            Recorded::Started => Ok(None),
            Recorded::Status(code) => Ok(Some(code)),
            Recorded::Failed => Err(ActionFailure::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such program",
            ))),
            Recorded::TimedOut => Err(ActionFailure::Timeout),
        }
    }
}

#[test]
fn file_action_runs_both_actions_through_the_executor() {
    let dir = std::env::temp_dir().join(format!("freehand-m6misc-plan-{}", Hub::token()));
    fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("note.txt");
    fs::write(&file, b"hello").expect("file");

    // 0.2.1: `reveal` is run by `run_file_command`, outside `linked_file_action`'s action allowlist.
    let reveal = Recording::new(Recorded::Started);
    run_file_command_with(&file, "reveal", "", "code", &reveal).expect("reveal runs");
    assert_eq!(reveal.calls.borrow().len(), 1);
    if cfg!(windows) {
        assert!(matches!(reveal.calls.borrow()[0], ActionPlan::Spawn { .. }));
    }

    let open = Recording::new(Recorded::Started);
    action_with(&file, "open", "", "code", &open).expect("a .txt may be opened");
    assert_eq!(open.calls.borrow().len(), 1);
    if cfg!(windows) {
        assert_eq!(open.calls.borrow()[0], ActionPlan::ShellOpen(file.clone()));
    }

    // An HTML document with the preview origin's address: `browser` is allowed and hands the URL over.
    let html = dir.join("page.html");
    fs::write(&html, b"<h1>hi</h1>").expect("html");
    let browser = Recording::new(Recorded::Started);
    action_with(&html, "browser", "http://127.0.0.1:9/g/page.html", "code", &browser)
        .expect("an HTML page may be opened in a browser");
    if cfg!(windows) {
        assert_eq!(
            browser.calls.borrow()[0],
            ActionPlan::ShellOpen(PathBuf::from("http://127.0.0.1:9/g/page.html"))
        );
    }

    let failed = Recording::new(Recorded::Status(3));
    let error = action_with(&file, "open", "", "code", &failed).expect_err("a non-zero exit is 409");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);

    let missing = Recording::new(Recorded::Failed);
    let error =
        run_file_command_with(&file, "reveal", "", "code", &missing).expect_err("a program that cannot start is 409");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);

    let timed_out = Recording::new(Recorded::TimedOut);
    let error = run_file_command_with(&file, "reveal", "", "code", &timed_out).expect_err("a timeout is 409 too");
    assert_eq!(error.into_response().status(), StatusCode::CONFLICT);

    // `linked_file_action` no longer accepts `reveal`: it is a 400 unknown action like any other word.
    let error = action_with(&file, "reveal", "", "code", &Recording::new(Recorded::Started))
        .expect_err("reveal left the allowlist");
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn linked_file_action_rejects_unknown_actions_before_starting_anything() {
    let dir = std::env::temp_dir().join(format!("freehand-m6misc-unknown-{}", Hub::token()));
    fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("note.txt");
    fs::write(&file, b"hello").expect("file");
    let error = linked_file_action(&file, "delete").expect_err("unknown action");
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    let _ = fs::remove_dir_all(&dir);
}

// ---- the three routes are served, not 501 ----------------------------------------------------------------------

#[tokio::test]
async fn the_three_routes_are_served_instead_of_501() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fs::write(fixture.workspace.join("note.txt"), b"hello").expect("note");
    let app = fixture.app();

    let (icons, _) = post_json(&app, &fixture.hub, "/api/model-icons", json!({ "models": [] })).await;
    assert_eq!(icons, StatusCode::OK);

    let (mcp, _) = post_json(
        &app,
        &fixture.hub,
        "/api/mcp",
        json!({ "name": "ok", "command_line": "npx -y x" }),
    )
    .await;
    assert_eq!(mcp, StatusCode::OK);

    let (file, _) = post_json(
        &app,
        &fixture.hub,
        &format!("/api/sessions/{SID}/file-action"),
        json!({ "path": "note.txt", "action": "delete" }),
    )
    .await;
    assert_eq!(file, StatusCode::BAD_REQUEST);
    for status in [icons, mcp, file] {
        assert_ne!(status, StatusCode::NOT_IMPLEMENTED);
    }
}
