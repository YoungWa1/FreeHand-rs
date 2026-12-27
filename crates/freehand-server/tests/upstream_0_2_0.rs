//! The 0.2.0 behaviours the server side gained (`docs/audit/upstream-update-0.2.0.md`):
//!
//! | upstream | what is checked |
//! |---|---|
//! | `control.Controller.emit` / `opening_history` | a `returned` event gets a `return_id` and comes back with the cursor |
//! | `control.Controller.state` / `answer` | `state.questions`, and the two refusals of `answer` |
//! | `control.history` | a `request_user_input` call replays with `questions.receipt` |
//! | `server.Hub.sidebar` | `GET /api/sidebar` pages one list, and 400s on an unknown kind |
//! | `server.Hub.file_search_location` | `GET /api/additional-directories` names the project's extra folders |
//! | `server.Handler.post` | `POST /api/additional-directories` adds and removes one, 400 without a project |
//! | `server.Handler.post` | `POST /api/sessions/{sid}/answer` needs `answers` to be present |
//! | `server.Handler.post` | `POST /api/sessions/{sid}/revert-files` refuses a `to` that is not a checkpoint |
//!
//! Every fixture lives under `CARGO_TARGET_TMPDIR` with the sessions root, the FreeHand home and the settings file
//! injected, so nothing here reads or writes `~/.freehand`.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};

use freehand_server::control::Controller;
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};

const PORT: u16 = 47861;

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    #[allow(dead_code)] // the injected FreeHand home; kept so a case that needs it does not rebuild the fixture
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("freehand-020-{}", Hub::token()));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, b"{}").expect("config.json");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.2.0", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        hub.auth_json = Some(home.join("auth.json"));
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
            home,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    /// One session folder with a turn, so it appears in `listed_sessions`. `project` is the selected folder:
    /// `None` writes an explicit `"project": null`, which is what `kind=conversations` lists.
    fn seed_session(&self, sid: &str, title: &str, pinned: bool) -> PathBuf {
        self.seed_session_in(sid, title, pinned, Some(self.workspace.clone()))
    }

    fn seed_session_in(&self, sid: &str, title: &str, pinned: bool, project: Option<PathBuf>) -> PathBuf {
        let dir = self.hub.sessions_root().join(sid);
        fs::create_dir_all(dir.join(".state")).expect("state");
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": sid,
                "title": title,
                "cwd": self.workspace.to_string_lossy(),
                "project": project.map(|path| path.to_string_lossy().into_owned()),
                "created": "2026-12-04T13:00:00+0800",
                "interactive": true,
                "turns": 1,
                "pinned": pinned,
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
    Request::builder()
        .uri(uri)
        .method(Method::POST)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::from(serde_json::to_vec(body).expect("body")))
        .unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> axum::response::Response {
    tower::ServiceExt::oneshot(app.clone(), request)
        .await
        .expect("response")
}

async fn json_of(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

// ---- `control.Controller.emit` / `opening_history` ------------------------------------------------------------

/// `control.Controller.emit` (0.2.0): a `returned` event carries a `return_id`, and `opening_history` hands the
/// ones the page never saw back with its cursor — that is how a tab that left before a follow-up was returned
/// still gets it.
#[tokio::test]
async fn a_returned_event_gets_a_return_id_and_comes_back_with_the_cursor() {
    let controller = Arc::new(Controller::detached("s1", json!({ "id": "s1" })));
    let before = controller.opening_history(false).expect("page");
    assert_eq!(before["returned"], json!([]), "nothing was returned yet");

    controller.emit(json!({ "type": "returned", "texts": ["later"], "images": [] }));
    controller.emit(json!({ "type": "idle", "state": {} }));

    let page = controller.opening_history(false).expect("page");
    let returned = page["returned"].as_array().expect("returned array");
    assert_eq!(returned.len(), 1, "{page}");
    assert_eq!(returned[0]["type"], "returned");
    assert_eq!(returned[0]["texts"], json!(["later"]));
    let id = returned[0]["return_id"].as_str().expect("return_id");
    assert_eq!(id.len(), 32, "uuid4().hex: {id}");
    assert!(
        returned[0]["seq"].as_u64().is_some(),
        "the stored copy carries its seq: {page}"
    );

    // Any other event is not kept in that list.
    controller.emit(json!({ "type": "text", "delta": "hi" }));
    let page = controller.opening_history(false).expect("page");
    assert_eq!(page["returned"].as_array().expect("returned").len(), 1);
}

// ---- `control.Controller.state` / `answer` ---------------------------------------------------------------------

/// `control.Controller.state` (0.2.0) always carries `questions`; `answer` refuses an unknown id and a stopping
/// turn with the source's two sentences.
#[test]
fn state_carries_questions_and_answer_refuses_like_the_source() {
    let controller = Arc::new(Controller::testing(
        std::env::temp_dir().join(format!("freehand-020-q-{}", Hub::token())),
        &std::env::temp_dir(),
        Arc::new(|_, _, _| Err("no client in this test".to_string())),
        std::env::temp_dir().join("auth.json"),
    ));
    // A controller whose folder holds no `session.json` answers the state it was given; the field is added there
    // only by `state()` on disk, so assert on the disk-backed controller's shape instead.
    let state = controller.state();
    assert!(state.is_object(), "{state}");

    controller.install_user_input();
    assert_eq!(controller.questions(), Vec::<Value>::new());

    let refused = controller.answer("nope", None).expect_err("no such question");
    match refused {
        freehand_server::control::RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(payload["error"], "This question is no longer pending.");
            assert_eq!(payload["code"], "refused");
        }
        other => panic!("unexpected refusal: {other:?}"),
    }
    // `interrupt` on a busy session flips `stopping`, which is the branch `answer` refuses with.
    controller.set_busy(true);
    controller.interrupt();
    let stopping = controller.answer("nope", None).expect_err("stopping");
    match stopping {
        freehand_server::control::RouteError::Api { payload, .. } => {
            assert_eq!(payload["error"], "This turn is stopping.");
        }
        other => panic!("unexpected refusal: {other:?}"),
    }
}

/// `control.Controller.state` on a real session folder: `"questions": []` is part of the document the page reads.
#[tokio::test]
async fn the_states_questions_field_is_part_of_the_document() {
    let fixture = Fixture::new();
    let sid = "20261204-130000-q0001";
    fixture.seed_session(sid, "Questions", false);
    let app = fixture.app();
    let response = send(&app, signed_get(&format!("/api/sessions/{sid}"), &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["state"]["questions"], json!([]), "{body}");
}

// ---- `control.history`: `request_user_input` -------------------------------------------------------------------

/// `control.history` (0.2.0): a `request_user_input` call replays as a tool entry whose `status`/`output` are
/// `questions.receipt` of the result — both journal shapes (kind-per-call and `tool_call`/`tool_result`).
#[test]
fn a_request_user_input_call_replays_with_its_receipt() {
    let records: Vec<Value> = vec![
        json!({ "kind": "user", "text": "ask me", "ts": 1 }),
        json!({
            "kind": "request_user_input",
            "args": { "questions": [{ "title": "Which?" }] },
            "result": { "result": "{\"status\":\"pending\",\"request_id\":\"abc\"}", "ts": 2 },
        }),
        json!({
            "kind": "tool_call",
            "tool": "request_user_input",
            "args": { "questions": [{ "title": "Which?" }] },
            "ts": 3,
        }),
        json!({
            "kind": "tool_result",
            "tool": "request_user_input",
            "result": {
                "result": "{\"status\":\"answered\",\"answers\":[{\"question\":\"Which?\",\"answer\":\"B\"}]}",
                "ts": 4,
            },
        }),
        json!({
            "kind": "request_user_input",
            "args": { "questions": [{ "title": "Which?" }] },
            "result": { "result": "unknown tool request_user_input", "ts": 5 },
        }),
    ];
    let history = freehand_server::control::history_records(std::env::temp_dir().as_path(), &records, 0, 0);
    let entries = history.as_array().expect("history");
    let tools: Vec<&Value> = entries.iter().filter(|entry| entry["type"] == "tool").collect();
    assert_eq!(tools.len(), 3, "{history}");
    assert_eq!(tools[0]["name"], "request_user_input");
    assert_eq!(tools[0]["status"], "Asked");
    assert_eq!(tools[0]["output"], "Sent to the conversation");
    assert_eq!(tools[1]["status"], "Answered");
    assert_eq!(tools[1]["output"], "Which? → B");
    // A result that is not JSON at all keeps the text and has no label (upstream's empty `status`).
    assert_eq!(tools[2]["status"], "");
    assert_eq!(tools[2]["output"], "unknown tool request_user_input");
}

// ---- `server.Hub.sidebar` --------------------------------------------------------------------------------------

/// `GET /api/sidebar` (0.2.0): one list, paged on its own, and a 400 for a kind it does not know.
#[tokio::test]
async fn sidebar_pages_one_list_and_refuses_an_unknown_kind() {
    let fixture = Fixture::new();
    // `kind=conversations` lists the sessions with no project (`project: null`): the pinned one first.
    fixture.seed_session_in("20261204-130000-s0001", "Pinned one", true, None);
    fixture.seed_session_in("20261204-130001-s0002", "Plain two", false, None);
    let app = fixture.app();

    let bad = send(&app, signed_get("/api/sidebar?kind=nonsense", &fixture.hub)).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(bad).await["error"], "Choose a sidebar list.");

    let response = send(&app, signed_get("/api/sidebar?kind=conversations", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["total"], 2, "{body}");
    assert_eq!(body["matches"], 2, "{body}");
    let rows = body["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["title"], "Pinned one", "pinned first: {rows:?}");

    // The filter runs over the whole list before the slice.
    let filtered = json_of(
        send(
            &app,
            signed_get("/api/sidebar?kind=conversations&q=plain", &fixture.hub),
        )
        .await,
    )
    .await;
    assert_eq!(filtered["total"], 2, "{filtered}");
    assert_eq!(filtered["matches"], 1, "{filtered}");
    assert_eq!(filtered["rows"][0]["title"], "Plain two", "{filtered}");

    // `kind=sessions` needs `path`: without it the source answers "Choose a sidebar list.".
    let no_path = send(&app, signed_get("/api/sidebar?kind=sessions", &fixture.hub)).await;
    assert_eq!(no_path.status(), StatusCode::BAD_REQUEST);

    // A project list carries the five keys the page draws.
    let projects = json_of(send(&app, signed_get("/api/sidebar?kind=projects", &fixture.hub)).await).await;
    let row = &projects["rows"][0];
    for key in ["name", "path", "count", "missing", "archived"] {
        assert!(row.get(key).is_some(), "{key} missing from {projects}");
    }
}

// ---- additional folders (`server.Hub.file_search_location`) -----------------------------------------------------

/// `GET`/`POST /api/additional-directories` (0.2.0): the folders the person added for the `@` picker of a project.
#[tokio::test]
async fn additional_directories_are_added_read_back_and_removed() {
    let fixture = Fixture::new();
    let extra = fixture.root.join("extra");
    fs::create_dir_all(&extra).expect("extra");
    let app = fixture.app();

    let added = send(
        &app,
        signed_post(
            "/api/additional-directories",
            &fixture.hub,
            &json!({ "cwd": fixture.workspace.to_string_lossy(), "path": extra.to_string_lossy() }),
        ),
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK, "{}", json_of(added).await);
    let body = json_of(
        send(
            &app,
            signed_get(
                &format!("/api/additional-directories?cwd={}", encode(&fixture.workspace)),
                &fixture.hub,
            ),
        )
        .await,
    )
    .await;
    let listed: Vec<String> = body["directories"]
        .as_array()
        .expect("directories")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    assert_eq!(listed.len(), 1, "{body}");
    assert!(listed[0].ends_with("extra"), "{body}");

    // No project: the source's 400, not an empty list.
    let no_project = send(
        &app,
        signed_post(
            "/api/additional-directories",
            &fixture.hub,
            &json!({ "project": null, "path": extra.to_string_lossy() }),
        ),
    )
    .await;
    assert_eq!(no_project.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_of(no_project).await["error"],
        "Open a project to manage additional folders."
    );

    // Removing it again empties the list.
    let removed = send(
        &app,
        signed_post(
            "/api/additional-directories",
            &fixture.hub,
            &json!({
                "cwd": fixture.workspace.to_string_lossy(),
                "path": extra.to_string_lossy(),
                "remove": true,
            }),
        ),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    assert_eq!(json_of(removed).await["directories"], json!([]));
}

/// `GET /api/files` (0.2.0 `Hub.files`): a folder the person added for the project is searched too, and its hits
/// are shown by their full path.
#[tokio::test]
async fn files_search_the_projects_additional_folders() {
    let fixture = Fixture::new();
    let extra = fixture.root.join("docs");
    fs::create_dir_all(&extra).expect("docs");
    fs::write(extra.join("guide.md"), b"x").expect("guide");
    fs::write(fixture.workspace.join("main.rs"), b"x").expect("main");
    let app = fixture.app();
    assert_eq!(
        send(
            &app,
            signed_post(
                "/api/additional-directories",
                &fixture.hub,
                &json!({ "cwd": fixture.workspace.to_string_lossy(), "path": extra.to_string_lossy() }),
            ),
        )
        .await
        .status(),
        StatusCode::OK
    );

    let body = json_of(
        send(
            &app,
            signed_get(
                &format!("/api/files?cwd={}&q=md", encode(&fixture.workspace)),
                &fixture.hub,
            ),
        )
        .await,
    )
    .await;
    let files: Vec<String> = body["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    assert_eq!(files.len(), 1, "{body}");
    assert!(files[0].ends_with("docs/guide.md"), "shown by its full path: {files:?}");

    // The needle matches the name the picker shows, not only the absolute path.
    let by_name = json_of(
        send(
            &app,
            signed_get(
                &format!("/api/files?cwd={}&q=docs/gu", encode(&fixture.workspace)),
                &fixture.hub,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(by_name["files"].as_array().expect("files").len(), 1, "{by_name}");
}

// ---- `POST /api/sessions/{sid}/answer` ---------------------------------------------------------------------------

/// `POST /api/sessions/{sid}/answer` (0.2.0): `answers` must be present — its absence is not a skip, and an id that
/// is not pending is the source's 409.
#[tokio::test]
async fn answer_requires_the_key_and_refuses_an_unknown_question() {
    let fixture = Fixture::new();
    let sid = "20261204-130002-a0001";
    fixture.seed_session(sid, "Answer", false);
    let app = fixture.app();
    let at = format!("/api/sessions/{sid}");

    let missing = send(
        &app,
        signed_post(&format!("{at}/answer"), &fixture.hub, &json!({ "id": "x" })),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(missing).await["error"],
        "An answer or explicit skip is required."
    );

    let unknown = send(
        &app,
        signed_post(
            &format!("{at}/answer"),
            &fixture.hub,
            &json!({ "id": "x", "answers": ["a"] }),
        ),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::CONFLICT);
    assert_eq!(json_of(unknown).await["error"], "This question is no longer pending.");

    // `{"answers": null}` is the explicit skip, and with no pending question it is still "no longer pending".
    let skip = send(
        &app,
        signed_post(
            &format!("{at}/answer"),
            &fixture.hub,
            &json!({ "id": "x", "answers": null }),
        ),
    )
    .await;
    assert_eq!(skip.status(), StatusCode::CONFLICT);
}

// ---- `POST /api/sessions/{sid}/revert-files` ---------------------------------------------------------------------

/// `revert-files` (0.2.0): a `to` that is not a checkpoint name is a 400 before the store is even opened.
#[tokio::test]
async fn revert_files_refuses_a_to_that_is_not_a_checkpoint() {
    let fixture = Fixture::new();
    let sid = "20261204-130003-r0001";
    fixture.seed_session(sid, "Revert", false);
    let app = fixture.app();

    let bad = send(
        &app,
        signed_post(
            &format!("/api/sessions/{sid}/revert-files"),
            &fixture.hub,
            &json!({ "paths": ["a.txt"], "to": "main" }),
        ),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(bad).await["error"], "That is not a checkpoint.");

    // `paths` is still checked first, with its own 400.
    let no_paths = send(
        &app,
        signed_post(
            &format!("/api/sessions/{sid}/revert-files"),
            &fixture.hub,
            &json!({ "paths": [], "to": "main" }),
        ),
    )
    .await;
    assert_eq!(no_paths.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(no_paths).await["error"], "Choose the files to put back.");
}

/// Percent-encode a path for a query value (the same spelling `tests/common/mod.rs` uses).
fn encode(path: &std::path::Path) -> String {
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
