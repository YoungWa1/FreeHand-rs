//! The 0.2.2 behaviours the server side gained (`E:\Agent\FreeHand\FreeHand-0.2.2/src/freehand/`):
//!
//! | upstream | what is checked |
//! |---|---|
//! | `server.py` `SETTINGS` / `TEXT_SETTINGS` removed | `custom_context` is no longer exposed or accepted |
//! | `session.local_path`, `server.linked_file` | `~other/...` is a 400 before any lookup; only own home expands |
//! | `server.run_file_command` | the launcher itself accepts only the four configured editors |
//! | `modelicons.py` `rstrip(digits)` | a numbered brand keeps internal digits, only a numeric suffix is stripped |
//! | `server.Hub.sign_in` / `_chatgpt_signin` | a pending ChatGPT sign-in is reused across a service switch |

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use freehand_server::http::routes_misc::{
    action_with, icon_for, plan_action, run_file_command_with, ActionExecutor, ActionFailure, ActionPlan, ModelIcons,
};
use freehand_server::hub::SignInState;
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};

const PORT: u16 = 47864;
const SID: &str = "20261230-100000-b0c1d2";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    home: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("freehand-022-{}", Hub::token()));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, b"{}").expect("settings");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.2.2", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings.clone());
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        hub.auth_json = Some(home.join("auth.json"));
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
            home,
            settings,
        }
    }

    fn app(&self) -> Router {
        router_shared(Arc::clone(&self.hub))
    }

    fn seed_session(&self, sid: &str) {
        let dir = self.hub.sessions_root().join(sid);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": sid,
                "title": "A session",
                "cwd": self.workspace.to_string_lossy(),
                "project": self.workspace.to_string_lossy(),
                "created": "2026-12-30T10:00:00+0800",
                "interactive": true,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(dir.join(".state").join("meta.json"), br#"{"turn":1}"#).expect("meta");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({ "provider": "openai-responses", "model": "gpt-6.1-sol" })).expect("config"),
        )
        .expect("config.json");
        fs::write(
            dir.join("log").join("journal.jsonl"),
            "{\"kind\":\"user\",\"text\":\"hi\"}\n",
        )
        .expect("journal");
    }

    fn settings_json(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.settings).unwrap_or_default()).unwrap_or_else(|_| json!({}))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn signed_get(uri: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method(Method::GET)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .unwrap()
}

fn signed_post(uri: &str, hub: &Hub, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    Request::builder()
        .uri(uri)
        .method(Method::POST)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> axum::response::Response {
    app.clone().oneshot(request).await.expect("response")
}

async fn json_of(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn custom_context_is_no_longer_exposed_or_accepted() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let shown = json_of(send(&app, signed_get("/api/settings?no_project=1", &fixture.hub)).await).await;
    assert_eq!(shown["global_conversation_settings"], true);
    let values = shown["values"].as_object().expect("values");
    let keys: HashSet<&str> = values.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        HashSet::from([
            "show_thinking",
            "web_theme",
            "notify",
            "progress_updates",
            "request_user_input",
            "next_question",
            "context_prompt",
        ]),
        "0.2.2 drops `server.TEXT_SETTINGS` from the settings document: {shown}"
    );

    fs::write(
        &fixture.settings,
        json!({ "web_theme": "dark", "custom_context": "kept on disk" }).to_string(),
    )
    .expect("settings");
    for value in [json!("  keep this  "), Value::Null, json!(5)] {
        let response = send(
            &app,
            signed_post(
                "/api/settings",
                &fixture.hub,
                &json!({ "key": "custom_context", "value": value }),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = json_of(response).await;
        assert_eq!(body["error"], "custom_context cannot be set to that here.");
    }
    assert_eq!(fixture.settings_json()["custom_context"], "kept on disk");
    let shown = json_of(send(&app, signed_get("/api/settings?no_project=1", &fixture.hub)).await).await;
    assert!(shown["values"].get("custom_context").is_none(), "{shown}");

    // The 0.2.1 conversation switches still save and come back.
    for (key, value) in [
        ("request_user_input", false),
        ("next_question", true),
        ("progress_updates", false),
    ] {
        let response = send(
            &app,
            signed_post("/api/settings", &fixture.hub, &json!({ "key": key, "value": value })),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{key}");
        let body = json_of(response).await;
        assert_eq!(body["values"][key], value, "{key}");
    }
    let response = send(
        &app,
        signed_post(
            "/api/settings",
            &fixture.hub,
            &json!({ "key": "request_user_input", "value": 1 }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_of(response).await["error"],
        "request_user_input cannot be set to that here."
    );
}

#[tokio::test]
async fn file_info_rejects_a_named_home_before_lookup() {
    let fixture = Fixture::new();
    fixture.seed_session(SID);
    let app = fixture.app();
    let response = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file-info?path=~other/notes.md"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["error"], "That is not a local file path.");
}

struct Counting {
    calls: RefCell<Vec<ActionPlan>>,
}

impl ActionExecutor for Counting {
    fn run(&self, plan: &ActionPlan) -> Result<Option<i32>, ActionFailure> {
        self.calls.borrow_mut().push(plan.clone());
        Ok(None)
    }
}

#[test]
fn editor_launcher_itself_only_accepts_known_editors() {
    let dir = std::env::temp_dir().join(format!("freehand-022-editor-{}", Hub::token()));
    fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("notes.txt");
    fs::write(&file, b"hello").expect("file");

    let executor = Counting {
        calls: RefCell::new(Vec::new()),
    };
    let error = run_file_command_with(&file, "editor", "", "unknown", &executor)
        .expect_err("an unknown editor is refused by the launcher itself");
    assert_eq!(error.into_response().status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(executor.calls.borrow().is_empty(), "nothing may be started");

    let error = action_with(&file, "editor", "", "sh -c calc", &executor)
        .expect_err("a request field never becomes the executable");
    assert_eq!(error.into_response().status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(executor.calls.borrow().is_empty());

    let plan = plan_action("editor", &file, "", "unknown");
    match &plan {
        ActionPlan::Spawn { program, .. } => assert_ne!(program, &std::ffi::OsString::from("unknown")),
        other => panic!("unexpected plan: {other:?}"),
    }
    for editor in ["code", "cursor", "windsurf", "zed"] {
        let ok = Counting {
            calls: RefCell::new(Vec::new()),
        };
        action_with(&file, "editor", "", editor, &ok).expect("a configured editor runs");
        assert_eq!(ok.calls.borrow().len(), 1, "{editor}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn numbered_brand_keeps_internal_digits_and_only_strips_the_suffix() {
    let data = ModelIcons::from_json(r#"{"icons": ["demo2lab"], "heads": ["demo2lab"]}"#);
    assert_eq!(icon_for("demo2lab12345", &data), "demo2lab");
    assert_eq!(icon_for("demo2lab12345x", &data), "");
}

#[tokio::test]
async fn create_hands_the_picker_to_the_hub_for_validation() {
    let fixture = Fixture::new();
    let projects = freehand_server::control::project_key(&fixture.workspace);
    fs::write(
        &fixture.settings,
        json!({
            "connections": {
                "a": { "name": "Desk A", "config": { "provider": "openai-responses", "model": "shared", "auth": "none" } },
                "b": { "name": "Desk B", "config": { "provider": "openai-chat", "api_base": "https://b.example/v1", "model": "other", "auth": "none" } }
            },
            "active_connection": "a",
            "projects": { projects: "trusted" }
        })
        .to_string(),
    )
    .expect("settings");
    let app = fixture.app();
    let cwd = fixture.workspace.to_string_lossy().into_owned();
    let response = send(
        &app,
        signed_post(
            "/api/sessions",
            &fixture.hub,
            &json!({ "cwd": cwd, "picker": { "connection": 5 } }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(response).await["error"], "Invalid connection selection.");

    let response = send(
        &app,
        signed_post(
            "/api/sessions",
            &fixture.hub,
            &json!({ "cwd": cwd, "picker": { "connection": "b", "model": "  " } }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(response).await["error"], "Choose a model.");
    assert!(fs::read_dir(fixture.hub.sessions_root())
        .expect("sessions")
        .next()
        .is_none());
}

#[tokio::test]
async fn a_pending_chatgpt_signin_is_reused_across_a_service_switch() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let first = send(
        &app,
        signed_post("/api/login", &fixture.hub, &json!({ "service": "chatgpt" })),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK);
    let first = json_of(first).await["signin"].clone();
    let url = first["url"].as_str().expect("authorize url").to_string();
    assert_eq!(first["service"], "chatgpt");
    assert_eq!(first["done"], false);

    // Settings currently displaying another service must not stop the ChatGPT listener; signing in again
    // reuses the pending flow instead of starting a second one.
    fixture.hub.set_signin(SignInState {
        url: None,
        error: None,
        done: Some(false),
        code: None,
        service: Some("copilot".to_string()),
    });
    let second = send(
        &app,
        signed_post("/api/login", &fixture.hub, &json!({ "service": "chatgpt" })),
    )
    .await;
    assert_eq!(second.status(), StatusCode::OK);
    let second = json_of(second).await["signin"].clone();
    assert_eq!(second["url"], url);
    assert_eq!(second["service"], "chatgpt");
    assert_eq!(second["done"], false);

    let settings = json_of(send(&app, signed_get("/api/settings?no_project=1", &fixture.hub)).await).await;
    assert_eq!(settings["signin"]["url"], url);
    assert_eq!(settings["signin"]["service"], "chatgpt");
    assert!(fixture.home.exists());
}
