//! The 0.2.1 behaviours the server side gained (`E:\Agent\FreeHand\FreeHand-0.2.1/src/freehand/server.py`):
//!
//! | upstream | what is checked |
//! |---|---|
//! | `Hub.rename_project`, `Hub.projects(..., sessions=)` | rename route, saved label, stale aliases, search |
//! | `server.project_names` / `project_matches` | disambiguation still counts renamed folders |
//! | `Hub.overview` | `activity`, `project_name`, `sidebar_limits` |
//! | `Hub.search_results` | hits by renamed project, folder name and body line |
//! | `server.TEXT_SETTINGS` | `custom_context` validation and removal |
//! | `server.open_settings_file` | exclusive creation, malformed file kept, errors |
//! | `control.Controller.reply_image` | per-turn freeze under `image-blobs/reply-<turn>-<sha256>` |
//! | `POST /api/sessions/{sid}/resume` | \`turn\` type check and refusal of a non-current turn |
//! | `POST /api/sessions/{sid}/question-draft` | body validation |
//! | `server.linked_file(purpose=…)` | `menu` location, `reveal` external rule, symlink refusal |
//! | `server.LANGUAGE_PACKS` | \`locale-*.js\` still served from the startup snapshot |

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use tower::ServiceExt;

use freehand_server::http::routes_linked::{linked_file_for, FilePurpose};
use freehand_server::http::routes_misc::{ActionExecutor, ActionFailure, ActionPlan};
use freehand_server::http::routes_settings_open::open_settings_file_with;
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};

const PORT: u16 = 47863;
const SID: &str = "20261230-090000-a0b1c2";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfirst-image";
const PNG2: &[u8] = b"\x89PNG\r\n\x1a\nsecond-image";
const OUTSIDE: &str = "This file is outside the session's working, session and temporary directories.";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    home: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::with_settings(json!({ "web_theme": "dark" }))
    }

    fn with_settings(settings_value: Value) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("freehand-021-{}", Hub::token()));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, serde_json::to_vec(&settings_value).expect("settings")).expect("settings");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.2.1", config);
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

    fn settings_json(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.settings).unwrap_or_default()).unwrap_or_else(|_| json!({}))
    }

    fn seed_session(&self, sid: &str, title: &str, project: Option<&Path>, journal: &str) -> PathBuf {
        let dir = self.hub.sessions_root().join(sid);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": sid,
                "title": title,
                "cwd": cwd,
                "project": project.map(|path| path.to_string_lossy().into_owned()),
                "created": "2026-12-30T09:00:00+0800",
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
        fs::write(dir.join("log").join("journal.jsonl"), journal).expect("journal");
        dir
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

async fn post_json(app: &Router, hub: &Hub, uri: &str, body: &Value) -> (StatusCode, Value) {
    let response = send(app, signed_post(uri, hub, body)).await;
    let status = response.status();
    (status, json_of(response).await)
}

fn encode(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || "-_.~/".contains(ch) {
                ch.to_string()
            } else {
                format!("%{:02X}", ch as u32)
            }
        })
        .collect()
}

fn write_settings(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).expect("settings")).expect("write settings");
}

// ---- overview: activity, project_name, sidebar_limits ------------------------------------------------

#[tokio::test]
async fn overview_carries_the_021_fields_and_sidebar_limits() {
    let fixture = Fixture::with_settings(json!({
        "web_theme": "dark",
        "web_sidebar_limits": { "conversations": 2, "sessions": 0, "projects": 99, "bogus": 5 }
    }));
    fixture.seed_session(
        SID,
        "A session",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let app = fixture.app();
    let response = send(
        &app,
        signed_get(&format!("/api/state?cwd={}", encode(&fixture.workspace)), &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["activity"], json!([]));
    assert_eq!(body["project_name"], "workspace");
    assert_eq!(body["sidebar_limits"], json!({ "conversations": 2 }));
    assert_eq!(body["projects"][0]["name"], "workspace");
    assert_eq!(body["projects"][0]["sessions"][0]["project"], "workspace");
}

// ---- rename_project / project_names -------------------------------------------------------------------

#[tokio::test]
async fn rename_project_keeps_the_folder_and_other_project_settings() {
    let fixture = Fixture::new();
    fixture.seed_session(
        SID,
        "A session",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let resolved = freehand_server::control::resolve_path(&fixture.workspace);
    let resolved_text = resolved.to_string_lossy().into_owned();
    write_settings(
        &fixture.settings,
        &json!({
            "web_theme": "dark",
            "web_projects": {
                "added": [fixture.root.join("other").to_string_lossy()],
                "hidden": ["/kept"],
                "names": { "old": "Old name" }
            }
        }),
    );
    let app = fixture.app();

    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/projects/rename",
        &json!({ "path": fixture.workspace.to_string_lossy(), "name": "  Alpha  " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true }));
    let saved = fixture.settings_json();
    assert_eq!(saved["web_projects"]["names"][&resolved_text], "Alpha");
    assert_eq!(saved["web_projects"]["names"]["old"], "Old name");
    assert_eq!(saved["web_projects"]["hidden"], json!(["/kept"]));
    assert_eq!(
        saved["web_projects"]["added"],
        json!([fixture.root.join("other").to_string_lossy()])
    );

    let state = json_of(
        send(
            &app,
            signed_get(&format!("/api/state?cwd={}", encode(&fixture.workspace)), &fixture.hub),
        )
        .await,
    )
    .await;
    assert_eq!(state["project_name"], "Alpha");
    assert_eq!(state["projects"][0]["name"], "Alpha");
    assert_eq!(state["projects"][0]["sessions"][0]["project"], "Alpha");

    // The sidebar finds it by the new name and still by the folder's own name.
    for needle in ["alpha", "workspace"] {
        let sidebar = json_of(
            send(
                &app,
                signed_get(
                    &format!(
                        "/api/sidebar?kind=projects&cwd={}&q={needle}",
                        encode(&fixture.workspace)
                    ),
                    &fixture.hub,
                ),
            )
            .await,
        )
        .await;
        assert_eq!(sidebar["rows"][0]["name"], "Alpha", "needle {needle}: {sidebar}");
    }

    // An empty name clears the alias.
    let (status, _) = post_json(
        &app,
        &fixture.hub,
        "/api/projects/rename",
        &json!({ "path": fixture.workspace.to_string_lossy(), "name": "   " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let state = json_of(
        send(
            &app,
            signed_get(&format!("/api/state?cwd={}", encode(&fixture.workspace)), &fixture.hub),
        )
        .await,
    )
    .await;
    assert_eq!(state["project_name"], "workspace");

    // Refusals of the route.
    for body in [
        json!({ "path": "", "name": "X" }),
        json!({ "path": fixture.workspace.to_string_lossy(), "name": 7 }),
        json!({ "name": "X" }),
    ] {
        let (status, answer) = post_json(&app, &fixture.hub, "/api/projects/rename", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"], "Provide a project path and name.");
    }
    let missing = fixture.root.join("not-there");
    let (status, answer) = post_json(
        &app,
        &fixture.hub,
        "/api/projects/rename",
        &json!({ "path": missing.to_string_lossy(), "name": "X" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer["error"].as_str().unwrap_or("").contains("does not exist."));
}

#[tokio::test]
async fn project_names_disambiguate_and_count_renamed_folders() {
    let fixture = Fixture::new();
    let a = fixture.root.join("work").join("proj");
    let b = fixture.root.join("play").join("proj");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let resolved_a = freehand_server::control::resolve_path(&a);
    write_settings(
        &fixture.settings,
        &json!({
            "web_projects": {
                "added": [a.to_string_lossy(), b.to_string_lossy()],
                "names": { resolved_a.to_string_lossy(): "Alpha" }
            }
        }),
    );
    let app = fixture.app();
    let state = json_of(send(&app, signed_get("/api/state?no_project=1", &fixture.hub)).await).await;
    let names: std::collections::HashMap<String, String> = state["projects"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|row| {
            (
                row["path"].as_str().unwrap_or("").to_string(),
                row["name"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        names.get(a.to_string_lossy().as_ref()).map(String::as_str),
        Some("Alpha")
    );
    assert_eq!(
        names.get(b.to_string_lossy().as_ref()).map(String::as_str),
        Some("play/proj"),
        "the renamed folder is still counted: {state}"
    );
}

// ---- search_results -----------------------------------------------------------------------------------

#[tokio::test]
async fn search_finds_a_renamed_project_by_name_and_folder_and_a_body_line() {
    let fixture = Fixture::new();
    fixture.seed_session(
        SID,
        "Plain",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"unrelated\"}\n",
    );
    fixture.seed_session(
        "20261230-090001-second",
        "Second",
        Some(&fixture.workspace),
        "{\"kind\":\"assistant\",\"text\":\"A line about the ZeBra crossing\"}\n",
    );
    let resolved = freehand_server::control::resolve_path(&fixture.workspace);
    write_settings(
        &fixture.settings,
        &json!({
            "web_theme": "dark",
            "web_projects": { "names": { resolved.to_string_lossy(): "Nebula" } }
        }),
    );
    let app = fixture.app();

    let by_name = json_of(send(&app, signed_get("/api/search?q=nebula", &fixture.hub)).await).await;
    let projects = by_name["projects"].as_array().expect("projects");
    assert!(projects.iter().any(|project| project["name"] == "Nebula"), "{by_name}");
    let hits = by_name["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 2, "{by_name}");
    assert!(
        hits.iter().all(|hit| hit["line"] == ""),
        "project matches carry no line: {by_name}"
    );

    // The original folder name still finds the renamed project.
    let by_folder = json_of(send(&app, signed_get("/api/search?q=workspace", &fixture.hub)).await).await;
    assert!(
        by_folder["projects"]
            .as_array()
            .expect("projects")
            .iter()
            .any(|project| project["name"] == "Nebula"),
        "{by_folder}"
    );

    // A body-only match carries the excerpt from the journal.
    let by_line = json_of(send(&app, signed_get("/api/search?q=zebra", &fixture.hub)).await).await;
    let hits = by_line["hits"].as_array().expect("hits");
    assert_eq!(hits.len(), 1, "{by_line}");
    assert_eq!(hits[0]["id"], "20261230-090001-second");
    assert_eq!(hits[0]["line"], "A line about the ZeBra crossing");
}

// ---- settings: custom_context and conversation defaults -----------------------------------------------

#[tokio::test]
async fn settings_save_and_clear_custom_context_and_conversation_defaults() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let shown = json_of(send(&app, signed_get("/api/settings?no_project=1", &fixture.hub)).await).await;
    assert_eq!(shown["global_conversation_settings"], true);
    assert!(
        shown.get("sidebar_limits").is_none(),
        "sidebar_limits belong to /api/state: {shown}"
    );
    assert!(shown["values"].get("request_user_input").is_some(), "{shown}");
    assert!(shown["values"].get("custom_context").is_some(), "{shown}");

    write_settings(&fixture.settings, &json!({ "web_theme": "dark" }));
    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/settings",
        &json!({ "key": "custom_context", "value": "  keep this  " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["values"]["custom_context"], "keep this");
    assert_eq!(fixture.settings_json()["custom_context"], "keep this");

    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/settings",
        &json!({ "key": "custom_context", "value": "   " }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["values"]["custom_context"], Value::Null);
    assert!(fixture.settings_json().get("custom_context").is_none());

    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/settings",
        &json!({ "key": "custom_context", "value": 5 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "custom_context cannot be set to that here.");
    let too_long = "x".repeat(freehand_session::skills::CUSTOM_CONTEXT_MAX + 1);
    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/settings",
        &json!({ "key": "custom_context", "value": too_long }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"],
        format!(
            "custom_context is at most {} characters.",
            freehand_session::skills::CUSTOM_CONTEXT_MAX
        )
    );

    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/settings",
        &json!({ "key": "request_user_input", "value": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["values"]["request_user_input"], false);
    assert_eq!(fixture.settings_json()["request_user_input"], false);
    let (status, body) = post_json(
        &app,
        &fixture.hub,
        "/api/settings",
        &json!({ "key": "request_user_input", "value": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "request_user_input cannot be set to that here.");
}

// ---- open_settings_file -------------------------------------------------------------------------------

struct Recording {
    calls: RefCell<Vec<ActionPlan>>,
}

impl ActionExecutor for Recording {
    fn run(&self, plan: &ActionPlan) -> Result<Option<i32>, ActionFailure> {
        self.calls.borrow_mut().push(plan.clone());
        Ok(None)
    }
}

#[test]
fn open_settings_file_creates_once_and_keeps_a_malformed_file() {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("freehand-021-open-{}", Hub::token()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("config.json");
    let recorder = Recording {
        calls: RefCell::new(Vec::new()),
    };
    open_settings_file_with(&path, &recorder).expect("create and open");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}\n");
    assert_eq!(recorder.calls.borrow().len(), 1);
    if cfg!(windows) {
        assert!(matches!(recorder.calls.borrow()[0], ActionPlan::ShellOpen(_)));
    }

    fs::write(&path, b"not json").unwrap();
    open_settings_file_with(&path, &recorder).expect("existing malformed file is opened untouched");
    assert_eq!(fs::read_to_string(&path).unwrap(), "not json");
    assert_eq!(recorder.calls.borrow().len(), 2);

    let missing_parent = root.join("no-such-dir").join("config.json");
    let error = open_settings_file_with(&missing_parent, &recorder).expect_err("cannot create");
    let response = error.into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn settings_open_route_reports_a_missing_settings_folder() {
    let fixture = Fixture::new();
    let missing = fixture.root.join("no-such-folder").join("config.json");
    let config = ServerConfig {
        ping: Duration::from_millis(50),
        web_dir: None,
        ..ServerConfig::default()
    };
    let mut hub = Hub::new(fixture.workspace.clone(), "test-build", "0.2.1", config);
    hub.set_port(PORT);
    hub.settings_path = Some(missing);
    hub.sessions_root = Some(fixture.root.join("sessions"));
    hub.freehand_home = Some(fixture.home.clone());
    let hub = Arc::new(hub);
    let app = router_shared(Arc::clone(&hub));
    let response = send(&app, signed_post("/api/settings/open", &hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(
        body["error"],
        "Could not create config.json. Check the settings folder permissions."
    );
}

// ---- reply_image --------------------------------------------------------------------------------------

#[tokio::test]
async fn reply_image_freezes_snapshots_per_turn_and_reuses_them() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session(
        SID,
        "Chart",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let chart = fixture.workspace.join("chart.png");
    fs::write(&chart, PNG).unwrap();
    let app = fixture.app();

    let response = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file?path=chart.png&reply=7"),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..], PNG);
    let blobs = dir.join("image-blobs");
    let saved: Vec<String> = fs::read_dir(&blobs)
        .expect("image-blobs")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let digest: String = Sha256::digest(b"chart.png")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(saved, vec![format!("reply-7-{digest}")]);

    // A changed original still serves the frozen snapshot for the same turn.
    fs::write(&chart, PNG2).unwrap();
    let cached = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file?path=chart.png&reply=7"),
            &fixture.hub,
        ),
    )
    .await;
    let bytes = axum::body::to_bytes(cached.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..], PNG, "the first snapshot is kept for turn 7");

    // Another turn reads the changed file and freezes its own snapshot.
    let fresh = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file?path=chart.png&reply=8"),
            &fixture.hub,
        ),
    )
    .await;
    let bytes = axum::body::to_bytes(fresh.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..], PNG2);
    assert_eq!(fs::read(blobs.join(format!("reply-8-{digest}"))).unwrap(), PNG2);

    // No numeric reply (a preview or Markdown example) never freezes.
    let plain = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file?path=chart.png&reply=abc"),
            &fixture.hub,
        ),
    )
    .await;
    let bytes = axum::body::to_bytes(plain.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..], PNG2);
    assert_eq!(fs::read_dir(&blobs).unwrap().count(), 2);
}

// ---- resume and question-draft ------------------------------------------------------------------------

#[tokio::test]
async fn resume_validates_the_turn_type_and_refuses_a_non_current_turn() {
    let fixture = Fixture::new();
    fixture.seed_session(
        SID,
        "Resume",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let app = fixture.app();
    let at = format!("/api/sessions/{SID}/resume");

    for body in [
        json!({ "turn": "1" }),
        json!({ "turn": true }),
        json!({ "turn": 1.5 }),
        json!({ "turn": null }),
        json!({}),
    ] {
        let (status, answer) = post_json(&app, &fixture.hub, &at, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"], "Choose a failed request to retry.");
    }

    for turn in [json!(1), json!(-1)] {
        let (status, answer) = post_json(&app, &fixture.hub, &at, &json!({ "turn": turn })).await;
        assert_eq!(status, StatusCode::CONFLICT, "{turn}: {answer}");
        assert_eq!(answer["error"], "This failed request is no longer current.");
    }

    let (status, answer) = post_json(&app, &fixture.hub, "/api/sessions/nope/resume", &json!({ "turn": 1 })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["error"], "No such session.");
}

#[tokio::test]
async fn question_draft_route_validates_the_report() {
    let fixture = Fixture::new();
    fixture.seed_session(
        SID,
        "Draft",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let app = fixture.app();
    let at = format!("/api/sessions/{SID}/question-draft");

    let (status, body) = post_json(&app, &fixture.hub, &at, &json!({ "check": "abc", "ids": ["q1"] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true }));

    for body in [
        json!({ "check": "abc", "ids": "q1" }),
        json!({ "check": "abc", "ids": ["q1", 2] }),
        json!({ "check": 5, "ids": [] }),
        json!({ "ids": [] }),
        json!({}),
    ] {
        let (status, answer) = post_json(&app, &fixture.hub, &at, &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(answer["error"], "Invalid question draft report.");
        assert_eq!(answer["code"], "refused");
    }
}

// ---- linked_file purpose ------------------------------------------------------------------------------

#[tokio::test]
async fn linked_file_purpose_menu_and_reveal_follow_the_external_path_rule() {
    let fixture = Fixture::new();
    fixture.seed_session(
        SID,
        "Files",
        Some(&fixture.workspace),
        "{\"kind\":\"user\",\"text\":\"hi\"}\n",
    );
    let outside = fixture.root.join("outside.txt");
    fs::write(&outside, b"outside").unwrap();
    let outside_text = outside.to_string_lossy().into_owned();
    let app = fixture.app();

    let info = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file-info?path={}", encode(&outside)),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(info.status(), StatusCode::NOT_FOUND);
    let body = json_of(info).await;
    assert_eq!(body["error"], OUTSIDE);
    assert_eq!(body["code"], "error");
    assert_eq!(body["location"]["name"], "outside.txt");
    assert_eq!(
        Path::new(body["location"]["path"].as_str().unwrap()),
        freehand_server::control::resolve_path(&outside)
    );
    let label = if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in folder"
    };
    assert_eq!(body["location"]["reveal_label"], label);

    // file-preview (purpose access) refuses without metadata.
    let preview = send(
        &app,
        signed_get(
            &format!("/api/sessions/{SID}/file-preview?path={}", encode(&outside)),
            &fixture.hub,
        ),
    )
    .await;
    assert_eq!(preview.status(), StatusCode::NOT_FOUND);
    let body = json_of(preview).await;
    assert_eq!(body["error"], OUTSIDE);
    assert!(body.get("location").is_none(), "{body}");

    let controller = fixture.hub.controller(SID).expect("controller");
    let menu = linked_file_for(&controller, &outside_text, FilePurpose::Menu).expect_err("menu refuses");
    match menu {
        freehand_server::control::RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(payload["location"]["name"], "outside.txt");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let access = linked_file_for(&controller, &outside_text, FilePurpose::Access).expect_err("access refuses");
    match access {
        freehand_server::control::RouteError::Api { payload, .. } => {
            assert!(payload.get("location").is_none(), "{payload}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let revealed = linked_file_for(&controller, &outside_text, FilePurpose::Reveal).expect("reveal allows");
    assert_eq!(revealed, freehand_server::control::resolve_path(&outside));

    // A relative escape is not an explicitly named location: reveal refuses it too.
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/file-action"),
            &fixture.hub,
            &json!({ "path": "../outside.txt", "action": "reveal" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["error"], OUTSIDE);

    // A symlink inside the workspace pointing outside is never revealed nor given location metadata.
    let link = fixture.workspace.join("link.txt");
    let created = {
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(&outside, &link).is_ok()
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(&outside, &link).is_ok()
        }
    };
    if created {
        let link_text = link.to_string_lossy().into_owned();
        let symlink_menu = linked_file_for(&controller, &link_text, FilePurpose::Menu).expect_err("symlink menu");
        match symlink_menu {
            freehand_server::control::RouteError::Api { payload, .. } => {
                assert!(
                    payload.get("location").is_none(),
                    "a link target is never named: {payload}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
        let symlink_reveal = linked_file_for(&controller, &link_text, FilePurpose::Reveal).expect_err("symlink reveal");
        match symlink_reveal {
            freehand_server::control::RouteError::Api { status, .. } => {
                assert_eq!(status, StatusCode::NOT_FOUND);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}

// ---- language packs ------------------------------------------------------------------------------------

#[tokio::test]
async fn locale_language_packs_are_served_from_the_startup_snapshot() {
    let fixture = Fixture::new();
    let web = fixture.root.join("web");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join("index.html"), b"<html lang=\"en\"><body>page</body></html>").unwrap();
    fs::write(web.join("app.js"), b"console.log(1);").unwrap();
    fs::write(web.join("locale-xx.js"), b"window.LOCALE='xx';").unwrap();
    let config = ServerConfig {
        ping: Duration::from_millis(50),
        web_dir: Some(web),
        ..ServerConfig::default()
    };
    let mut hub = Hub::new(fixture.workspace.clone(), "test-build", "0.2.1", config);
    hub.set_port(PORT);
    hub.settings_path = Some(fixture.settings.clone());
    hub.sessions_root = Some(fixture.root.join("sessions"));
    hub.freehand_home = Some(fixture.home.clone());
    let hub = Arc::new(hub);
    let app = router_shared(Arc::clone(&hub));

    let response = send(&app, signed_get("/locale-xx.js", &hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&bytes[..], b"window.LOCALE='xx';");

    let app_js = send(&app, signed_get("/app.js", &hub)).await;
    assert_eq!(app_js.status(), StatusCode::OK);
    let page = send(&app, signed_get("/", &hub)).await;
    assert_eq!(page.status(), StatusCode::OK);
}
