//! P19/P20/P24: `branch`, `delete` and `config` — the three actions the page calls on a session.
//!
//! Every test asserts the **disk side effect**, not only the reply: the folder in `trash/`, the transcript item
//! count of the branched session, and the bytes of `config.json`. The fixture injects the sessions directory, the
//! FreeHand home and the settings file, so nothing here reads the machine's `~/.freehand`; requests go through
//! `tower::ServiceExt::oneshot`, so no port is opened.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};

use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47831;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47831";
const SID: &str = "20261204-120000-abc123";

struct Fixture {
    hub: Arc<Hub>,
    workspace: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-actions-{token}"));
        let workspace = root.join("workspace");
        for dir in [
            &root,
            &workspace,
            &root.join("sessions"),
            &root.join("home"),
            &root.join("home/trash"),
        ] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("settings.json");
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
        Self {
            hub: Arc::new(hub),
            workspace,
            settings,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn session_dir(&self) -> PathBuf {
        self.hub.sessions_root().join(SID)
    }

    fn home(&self) -> PathBuf {
        self.hub.freehand_home()
    }

    /// A session with two user turns and the assistant replies between them: `transcript.json` has four items,
    /// `messages.json` two records, and the journal the same two exchanges.
    fn seed_session(&self) -> PathBuf {
        let dir = self.session_dir();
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
                "next_question": false,
            }))
            .expect("config"),
        )
        .expect("config.json");
        fs::write(
            dir.join(".state/meta.json"),
            serde_json::to_vec(&json!({
                "turn": 2,
                "model_calls": 2,
                "status": "done",
                "finish_summary": "first answer",
            }))
            .expect("meta"),
        )
        .expect("meta.json");
        fs::write(
            dir.join("transcript.json"),
            serde_json::to_vec(&json!({
                "items": [
                    { "role": "user", "content": "first question" },
                    { "role": "assistant", "content": [{ "type": "text", "text": "first answer" }] },
                    { "role": "user", "content": "second question" },
                    { "role": "assistant", "content": [{ "type": "text", "text": "second answer" }] },
                ]
            }))
            .expect("transcript"),
        )
        .expect("transcript.json");
        fs::write(
            dir.join("messages.json"),
            serde_json::to_vec(&json!([
                { "items": 0, "commit": "", "text": "first question", "time": 1700000000.0 },
                { "items": 2, "commit": "", "text": "second question", "time": 1700000100.0 },
            ]))
            .expect("messages"),
        )
        .expect("messages.json");
        fs::write(
            dir.join("log/journal.jsonl"),
            [
                json!({ "kind": "user", "text": "first question", "at": 1 }),
                json!({ "kind": "assistant", "text": "first answer", "at": 2 }),
                json!({ "kind": "user", "text": "second question", "at": 3 }),
                json!({ "kind": "assistant", "text": "second answer", "at": 4 }),
            ]
            .iter()
            .map(|event| event.to_string())
            .collect::<Vec<_>>()
            .join("\n")
                + "\n",
        )
        .expect("journal");
        dir
    }

    fn transcript_items(&self, dir: &Path) -> Vec<Value> {
        let text = fs::read_to_string(dir.join("transcript.json")).expect("transcript");
        serde_json::from_str::<Value>(&text).expect("json")["items"]
            .as_array()
            .cloned()
            .expect("items")
    }

    fn config_json(&self, dir: &Path) -> Value {
        let text = fs::read_to_string(dir.join("config.json")).expect("config");
        serde_json::from_str(&text).expect("config json")
    }
}

fn signed_get(path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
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

// ---- P20 delete ------------------------------------------------------------------------------------------------

#[tokio::test]
async fn delete_moves_the_folder_to_trash_and_evicts_the_controller() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let controller = fixture.hub.controller(SID).expect("controller");
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/delete"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));

    assert!(!dir.exists(), "the session folder left the sessions directory");
    let trashed = fixture.home().join("trash").join(SID);
    assert!(trashed.is_dir(), "the folder is under trash/, not deleted");
    assert!(trashed.join("session.json").is_file(), "its files came along");
    // `session._move_to_trash`: the timestamp is written *before* the folder becomes visible to gc.
    assert!(
        trashed.join(".trashed-at").is_file(),
        "the trash marker is what gc reads (`TRASHED_AT`)"
    );

    // The memory side: the registry no longer answers for it, and the Arc a caller still holds says so.
    assert!(fixture.hub.registered(SID).is_none(), "the controller was evicted");
    assert!(controller.closed(), "the evicted controller is closed");
    // The event was emitted before the eviction; the Arc still held here replays it.
    let mut events = controller.subscribe(Some(0));
    let types: Vec<String> = events
        .take_missed()
        .iter()
        .filter_map(|event| event.get("type").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert!(types.contains(&"deleted".to_string()), "the page is told: {types:?}");

    let response = send(&app, signed_get(&format!("/api/sessions/{SID}"), &fixture.hub)).await;
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "a later request cannot reopen it"
    );
}

#[tokio::test]
async fn delete_of_an_unknown_session_is_404_and_moves_nothing() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, signed_post("/api/sessions/nope/delete", &fixture.hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_of(response).await,
        json!({ "error": "No such session.", "code": "error" })
    );
    assert!(!fixture.home().join("trash").join("nope").exists());
}

#[tokio::test]
async fn delete_while_a_turn_runs_is_refused_with_the_sources_sentence() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let controller = fixture.hub.controller(SID).expect("controller");
    controller.set_busy(true);
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/delete"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "This waits until the model is done.",
            "code": "refused",
            "detail": "",
        })
    );
    assert!(dir.is_dir(), "a refused delete moves nothing");
    assert!(fixture.hub.registered(SID).is_some());
}

#[tokio::test]
async fn delete_refuses_a_session_locked_by_another_process_and_keeps_it() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let guard = freehand_session::lock::acquire(&dir, 0).expect("hold the session lock");
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/delete"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "This session is working in another process. Stop it before deleting it.",
            "code": "error",
        })
    );
    assert!(dir.is_dir());
    drop(guard);
}

/// F5: deleting a session while readers keep resolving its controller must move the folder exactly once and leave
/// no registration behind. Before the fix, `remove` evicted first and moved after, so a reader that missed the
/// registry in that window re-ran the disk check against the not-yet-moved folder and registered a controller
/// pointing into `trash/` (the deleted session came back on the next request).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_racing_controller_lookups_never_revives_the_session_or_fails_the_move() {
    const ROUNDS: usize = 32;
    const READERS: usize = 8;
    for round in 0..ROUNDS {
        let fixture = Fixture::new();
        let dir = fixture.seed_session();
        let hub = fixture.hub.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let start = Arc::new(tokio::sync::Barrier::new(READERS + 1));
        let mut readers = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            let hub = Arc::clone(&hub);
            let stop = Arc::clone(&stop);
            let start = Arc::clone(&start);
            readers.push(tokio::spawn(async move {
                start.wait().await;
                let mut outcomes = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    let outcome = hub.controller_async(SID).await;
                    let code = match outcome {
                        Ok(controller) if controller.closed() => "closed-ok",
                        Ok(_) => "open-ok",
                        Err(freehand_server::control::RouteError::Api { status, .. })
                            if status == StatusCode::NOT_FOUND =>
                        {
                            "not-found"
                        }
                        Err(_) => "other-error",
                    };
                    outcomes.push(code);
                }
                outcomes
            }));
        }
        start.wait().await;
        // Let the first cold loads and cache hits overlap with the delete that follows.
        tokio::time::sleep(Duration::from_millis(2)).await;

        let removed = hub.remove(SID);
        stop.store(true, Ordering::Relaxed);
        let mut outcomes = Vec::new();
        for reader in readers {
            outcomes.extend(reader.await.expect("reader task"));
        }

        assert!(removed.is_ok(), "round {round}: delete failed: {removed:?}");
        assert!(
            !dir.exists(),
            "round {round}: the session folder left the sessions root"
        );
        let trashed = fixture.home().join("trash").join(SID);
        assert!(
            trashed.join("session.json").is_file(),
            "round {round}: the folder is under trash/ with its session.json"
        );
        assert!(
            hub.registered(SID).is_none(),
            "round {round}: a racing lookup left a controller registered for the deleted session"
        );
        assert_eq!(
            hub.controller_count(),
            0,
            "round {round}: the registry still holds a controller after delete"
        );
        for outcome in &outcomes {
            assert!(
                matches!(*outcome, "open-ok" | "closed-ok" | "not-found"),
                "round {round}: a racing lookup returned {outcome:?} (outcomes: {outcomes:?})"
            );
        }
        // The public request path agrees after the delete has returned: the session stays gone.
        let app = fixture.app();
        let response = send(&app, signed_get(&format!("/api/sessions/{SID}"), &fixture.hub)).await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "round {round}: a later GET must not reopen the deleted session"
        );
    }
}

/// F5 through the public request path: `GET /api/sessions/{sid}` racing `POST …/delete`. The handler resolves the
/// controller with `controller_async`, so a reader that misses the registry at the wrong moment used to build a
/// controller from the not-yet-moved folder and register it after the delete had evicted the old one. The route also
/// reads history/state from disk, which on Windows used to make the folder rename fail while a request held a file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_get_racing_delete_stays_404_and_leaves_no_controller() {
    for round in 0..16 {
        let fixture = Fixture::new();
        let dir = fixture.seed_session();
        let hub = fixture.hub.clone();
        let app = fixture.app();
        let stop = Arc::new(AtomicBool::new(false));
        let start = Arc::new(tokio::sync::Barrier::new(7));
        let mut readers = Vec::new();
        for _ in 0..6 {
            let app = app.clone();
            let hub = Arc::clone(&hub);
            let stop = Arc::clone(&stop);
            let start = Arc::clone(&start);
            readers.push(tokio::spawn(async move {
                start.wait().await;
                let mut statuses = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    let response = send(&app, signed_get(&format!("/api/sessions/{SID}"), &hub)).await;
                    let status = response.status();
                    let _ = axum::body::to_bytes(response.into_body(), usize::MAX).await;
                    statuses.push(status);
                }
                statuses
            }));
        }
        start.wait().await;
        tokio::time::sleep(Duration::from_millis(2)).await;
        let removed = hub.remove(SID);
        stop.store(true, Ordering::Relaxed);
        let mut statuses = Vec::new();
        for reader in readers {
            statuses.extend(reader.await.expect("reader"));
        }
        assert!(
            removed.is_ok(),
            "round {round}: delete failed: {removed:?}; statuses={statuses:?}"
        );
        assert!(!dir.exists(), "round {round}: the folder left the sessions root");
        assert!(
            fixture.home().join("trash").join(SID).join("session.json").is_file(),
            "round {round}: the folder is under trash/"
        );
        assert!(
            hub.registered(SID).is_none(),
            "round {round}: revived; statuses={statuses:?}"
        );
        assert_eq!(hub.controller_count(), 0);
        for status in &statuses {
            // 409 is the route's own "Conversation changed" for a reader that had already opened the old controller
            // while the tree was moving; the registry must never yield anything else.
            assert!(
                matches!(*status, StatusCode::OK | StatusCode::NOT_FOUND | StatusCode::CONFLICT),
                "round {round}: unexpected {status}; statuses={statuses:?}"
            );
        }
        let after = send(&app, signed_get(&format!("/api/sessions/{SID}"), &hub)).await;
        assert_eq!(
            after.status(),
            StatusCode::NOT_FOUND,
            "round {round}: the deleted session must stay deleted"
        );
        assert!(
            hub.registered(SID).is_none(),
            "round {round}: the follow-up GET revived nothing"
        );
        assert_eq!(hub.controller_count(), 0);
    }
}

// ---- P19 branch ------------------------------------------------------------------------------------------------

#[tokio::test]
async fn branch_before_the_last_reply_cuts_the_transcript_and_the_messages() {
    let fixture = Fixture::new();
    let source = fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/branch"), &fixture.hub, &json!({ "n": 0 })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let id = body["id"].as_str().expect("new id").to_string();
    assert_ne!(id, SID);

    let fresh = fixture.hub.sessions_root().join(&id);
    assert!(fresh.is_dir(), "the new session folder exists");

    // The transcript ends with the turn message 0 started: its user item and the reply.
    let items = fixture.transcript_items(&fresh);
    assert_eq!(items.len(), 2, "transcript cut before the second message: {items:?}");
    assert_eq!(items[0]["content"], "first question");
    assert_eq!(items[1]["role"], "assistant");

    // messages.json keeps one record, and the journal says the rest was rewound.
    let messages: Value =
        serde_json::from_str(&fs::read_to_string(fresh.join("messages.json")).expect("messages")).expect("json");
    assert_eq!(messages.as_array().expect("array").len(), 1);
    let journal = fs::read_to_string(fresh.join("log/journal.jsonl")).expect("journal");
    assert!(journal.contains("\"kind\":\"rewind\""), "{journal}");
    assert!(journal.contains("\"users\":1"), "{journal}");
    assert_eq!(
        fixture.transcript_items(&source).len(),
        4,
        "the source session is untouched"
    );

    // The title and the meta the page reads.
    let session: Value =
        serde_json::from_str(&fs::read_to_string(fresh.join("session.json")).expect("session")).expect("json");
    assert_eq!(session["title"], "first question (branch)");
    let meta: Value =
        serde_json::from_str(&fs::read_to_string(fresh.join(".state/meta.json")).expect("meta")).expect("json");
    assert_eq!(meta["status"], "idle");
    assert_eq!(meta["finish_summary"], Value::Null);
}

#[tokio::test]
async fn branch_at_the_last_reply_keeps_the_whole_conversation() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/branch"), &fixture.hub, &json!({ "n": 1 })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = json_of(response).await["id"].as_str().expect("id").to_string();
    let fresh = fixture.hub.sessions_root().join(&id);
    assert_eq!(fixture.transcript_items(&fresh).len(), 4);
    let messages: Value =
        serde_json::from_str(&fs::read_to_string(fresh.join("messages.json")).expect("messages")).expect("json");
    assert_eq!(messages.as_array().expect("array").len(), 2);
    let journal = fs::read_to_string(fresh.join("log/journal.jsonl")).expect("journal");
    assert!(!journal.contains("\"kind\":\"rewind\""), "nothing was cut: {journal}");
}

#[tokio::test]
async fn branch_out_of_range_is_refused_and_creates_nothing() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let before = fs::read_dir(fixture.hub.sessions_root()).expect("sessions").count();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/branch"), &fixture.hub, &json!({ "n": 7 })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "There is no such reply to branch from.",
            "code": "refused",
            "detail": "",
        })
    );
    let after = fs::read_dir(fixture.hub.sessions_root()).expect("sessions").count();
    assert_eq!(before, after, "a refused branch creates no session");
}

#[tokio::test]
async fn branch_while_a_turn_runs_is_refused() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let controller = fixture.hub.controller(SID).expect("controller");
    controller.set_busy(true);
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/branch"), &fixture.hub, &json!({ "n": 0 })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "This waits until the model is done.",
            "code": "refused",
            "detail": "",
        })
    );
}

#[tokio::test]
async fn the_branched_session_is_readable_through_the_session_route() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/branch"), &fixture.hub, &json!({ "n": 0 })),
    )
    .await;
    let id = json_of(response).await["id"].as_str().expect("id").to_string();

    let response = send(&app, signed_get(&format!("/api/sessions/{id}"), &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["state"]["id"], id);
    assert_eq!(body["state"]["items"], 2, "the page counts the cut transcript");
    assert_eq!(body["state"]["title"], "first question (branch)");
}

#[tokio::test]
async fn branch_of_an_unknown_session_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post("/api/sessions/nope/branch", &fixture.hub, &json!({ "n": 0 })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_of(response).await,
        json!({ "error": "No such session.", "code": "error" })
    );
}

// ---- P24 config ------------------------------------------------------------------------------------------------

#[tokio::test]
async fn config_sets_the_model_and_writes_both_documents() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({ "key": "model", "value": "gpt-6.1-mini" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["state"]["model"], "gpt-6.1-mini");
    assert_eq!(fixture.config_json(&dir)["model"], "gpt-6.1-mini");

    let saved: Value =
        serde_json::from_str(&fs::read_to_string(&fixture.settings).expect("settings file")).expect("json");
    assert_eq!(
        saved["model"], "gpt-6.1-mini",
        "the choice is saved for new sessions too: {saved}"
    );
    assert_eq!(saved["web_theme"], "dark", "the write kept the other keys");
}

#[tokio::test]
async fn config_sets_the_reasoning_effort_and_reflects_it_in_the_state() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({ "key": "reasoning_effort", "value": "xhigh" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["state"]["reasoning_effort"], "xhigh");
    assert_eq!(fixture.config_json(&dir)["reasoning_effort"], "xhigh");
}

#[tokio::test]
async fn config_refuses_an_unknown_effort_with_the_sources_sentence() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({ "key": "reasoning_effort", "value": "turbo" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    // `control.Controller.IMAGE_FILE_MAX`: `{model} takes the effort {ui.efforts_text(offered)}.` — default model, default five levels.
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "gpt-6.1-sol takes the effort low, medium, high, xhigh or max.",
            "code": "refused",
            "detail": "",
        })
    );
    assert_eq!(
        fixture.config_json(&dir)["reasoning_effort"],
        "high",
        "nothing was written"
    );
}

#[tokio::test]
async fn config_refuses_a_non_boolean_progress_update() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({ "key": "progress_updates", "value": "yes" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "progress_updates must be true or false.",
            "code": "refused",
            "detail": "",
        })
    );
}

#[tokio::test]
async fn config_refuses_a_key_that_cannot_be_set_here() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    for key in ["theme", "model"] {
        let value = if key == "model" { json!("") } else { json!("dark") };
        let response = send(
            &app,
            signed_post(
                &format!("/api/sessions/{SID}/config"),
                &fixture.hub,
                &json!({ "key": key, "value": value }),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{key}");
        assert_eq!(
            json_of(response).await,
            json!({
                "error": format!("{key} cannot be set here."),
                "code": "refused",
                "detail": "",
            }),
            "{key}"
        );
    }
    assert_eq!(fixture.config_json(&dir)["model"], "gpt-6.1-sol");
}

#[tokio::test]
async fn config_validates_and_stores_compaction() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({
                "key": "compaction",
                "value": { "enabled": false, "threshold_tokens": 120000 },
            }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await["state"]["compaction"],
        json!({ "enabled": false, "threshold_tokens": 120000 })
    );
    assert_eq!(
        fixture.config_json(&dir)["compaction"],
        json!({ "enabled": false, "threshold_tokens": 120000 })
    );

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({ "key": "compaction", "value": { "mystery": 1 } }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(response).await,
        json!({
            "error": "unknown compaction setting",
            "code": "refused",
            "detail": "",
        })
    );
}

#[tokio::test]
async fn config_chosen_while_busy_waits_in_pending_and_changes_no_file() {
    let fixture = Fixture::new();
    let dir = fixture.seed_session();
    let controller = fixture.hub.controller(SID).expect("controller");
    controller.set_busy(true);
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/config"),
            &fixture.hub,
            &json!({ "key": "model", "value": "gpt-6.1-mini" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["state"]["pending"], json!({ "model": "gpt-6.1-mini" }));
    assert_eq!(
        fixture.config_json(&dir)["model"],
        "gpt-6.1-sol",
        "not applied mid-turn"
    );
}

#[tokio::test]
async fn config_of_an_unknown_session_is_404() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/sessions/nope/config",
            &fixture.hub,
            &json!({ "key": "model", "value": "x" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_of(response).await,
        json!({ "error": "No such session.", "code": "error" })
    );
}

#[test]
fn an_idle_action_blocks_send_and_delete_closes_the_controller() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let controller = fixture.hub.controller(SID).expect("controller");
    let lease = controller.idle_guard().expect("idle");
    // F86: while undo/rewind/delete-like work holds the idle lease, a send must not start a turn.
    let refused = controller
        .send("hello", Vec::new(), "queue")
        .expect_err("send during an idle action");
    assert!(format!("{refused:?}").contains("current action"), "{refused:?}");
    drop(lease);
    // Deleting closes the controller; an in-flight Arc cannot start a turn in the moved folder.
    fixture.hub.remove(SID).expect("remove");
    assert!(controller.closed());
    let closed = controller
        .send("again", Vec::new(), "queue")
        .expect_err("send after delete");
    assert!(format!("{closed:?}").contains("deleted"), "{closed:?}");
}
