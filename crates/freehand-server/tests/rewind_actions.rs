//! The three actions that edit the past: `POST …/undo` (P16), `…/revert-files` (P15) and `…/rewind` (P17).
//!
//! These tests assert the **files on disk**, not only the reply: a route that answers `{"files":[…]}` while leaving
//! the working tree alone would pass an envelope-only test and lose the person's work on the next turn. So every
//! restore test reads the file back, every transcript test parses `transcript.json`, and the two refusals of
//! `A-M8-03` — a checkpoint with no `end` boundary, and one another session owns — are checked with the working tree
//! untouched afterwards.
//!
//! The snapshot repository is real: `freehand-workbench` drives git, so these tests need `git` on `PATH` (the same
//! requirement `extras_routes.rs` and `freehand-workbench/tests/snapshots.rs` already have).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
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

const PORT: u16 = 47825;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47825";
const SID: &str = "20261204-150000-rw0001";
const OTHER: &str = "20261204-150500-rw0002";

// ---------------------------------------------------------------------------------------------------------------------
// The fixture

struct Fixture {
    hub: Arc<Hub>,
    workspace: PathBuf,
    home: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        git_home();
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6rw-{token}"));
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
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        Self {
            hub: Arc::new(hub),
            workspace,
            home,
            root,
        }
    }

    fn app(&self) -> Router {
        router_shared(Arc::clone(&self.hub))
    }

    fn session_dir(&self, sid: &str) -> PathBuf {
        self.hub.sessions_root().join(sid)
    }

    fn write(&self, name: &str, body: &str) {
        fs::write(self.workspace.join(name), body).expect("file write");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.workspace.join(name)).expect("file read")
    }

    /// A session folder holding everything a route reads plus what `Agent::open` expects.
    fn seed_session(&self, sid: &str, items: Value, journal: &str, records: Value) -> PathBuf {
        let dir = self.session_dir(sid);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        write_json(
            &dir.join("session.json"),
            &json!({ "id": sid, "cwd": cwd, "project": cwd, "interactive": true }),
        );
        write_json(
            &dir.join("config.json"),
            &json!({ "provider": "openai-responses", "model": "gpt-6.1-sol", "reasoning_effort": "high" }),
        );
        write_json(&dir.join(".state/meta.json"), &json!({ "turn": 2, "t0": 1.0 }));
        write_json(&dir.join("transcript.json"), &json!({ "items": items }));
        write_json(&dir.join("messages.json"), &records);
        fs::write(dir.join("log/journal.jsonl"), journal).expect("journal");
        dir
    }

    fn begin(&self, session: &Path) -> snapshots::Store {
        snapshots::begin_under(&self.home, &control::home_dir(), &self.workspace, session).expect("snapshot store")
    }

    /// The `end` a turn's closing `diff()` records (`control.Controller.turn`), then written into the index.
    fn finish_turn(&self, store: &snapshots::Store, commit: &str) {
        let report = snapshots::diff(store, commit, None, 0, "").expect("diff");
        let to = report["to"].as_str().expect("the closing commit").to_string();
        snapshots::finish(store, commit, &to).expect("finish");
    }

    fn index(&self, session: &Path) -> Vec<Value> {
        fs::read_to_string(freehand_session::paths::snapshots_json(session))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
    }

    fn transcript(&self, session: &Path) -> Value {
        let text = fs::read_to_string(session.join("transcript.json")).expect("transcript");
        serde_json::from_str(&text).expect("transcript json")
    }

    fn messages(&self, session: &Path) -> Value {
        let text = fs::read_to_string(freehand_session::paths::messages_json(session));
        serde_json::from_str(&text.unwrap_or_else(|_| "[]".to_string())).expect("messages json")
    }

    fn journal_lines(&self, session: &Path) -> Vec<Value> {
        fs::read_to_string(session.join("log/journal.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    fn controller(&self, sid: &str) -> Arc<control::Controller> {
        self.hub.controller(sid).expect("controller")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The host's own `.gitconfig` decides line endings and the committer identity; both would make these checks depend
/// on the machine, so `HOME`/`USERPROFILE` point at a throwaway git config (`core.autocrlf=false`), exactly as
/// `freehand-workbench/tests/snapshots.rs` does. The runtime strips `GIT_*` variables but not `HOME`.
fn git_home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("fh-m6rw-git-home-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("the isolated git home is created");
        fs::write(
            dir.join(".gitconfig"),
            "[core]\n\tautocrlf = false\n[init]\n\tdefaultBranch = main\n[user]\n\tname = freehand test\n\
             \temail = freehand@localhost\n[commit]\n\tgpgsign = false\n",
        )
        .expect("the isolated git config is written");
        std::env::set_var("HOME", &dir);
        std::env::set_var("USERPROFILE", &dir);
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        dir
    })
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, serde_json::to_vec(value).expect("json")).expect("write");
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
    let bytes: Bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

/// The transcript the two-message conversation of the rewind tests has in it.
fn two_turn_items() -> Value {
    json!([
        { "role": "user", "content": "first" },
        { "role": "assistant", "content": [{"type": "output_text", "text": "one"}] },
        { "role": "user", "content": "second" },
        { "role": "assistant", "content": [{"type": "output_text", "text": "two"}] },
    ])
}

fn two_turn_journal() -> &'static str {
    "{\"kind\":\"user\",\"text\":\"first\",\"ts\":1}\n\
     {\"kind\":\"assistant\",\"text\":\"one\",\"ts\":2}\n\
     {\"kind\":\"user\",\"text\":\"second\",\"ts\":3}\n\
     {\"kind\":\"assistant\",\"text\":\"two\",\"ts\":4}\n"
}

/// One message's checkpoint per turn, as `control.py` records them: turn 1 before "first" (`c1`), turn 2 before
/// "second" (`c2`). Both have a recorded end. Returns `(c1, c2)`.
fn seed_two_turns(fixture: &Fixture, session: &Path) -> (String, String) {
    fixture.write("a.txt", "one\n");
    // `begin_under` records the empty-labelled initial checkpoint; the turn's own is the next one.
    let store = fixture.begin(session);
    let c1 = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "two\n");
    fixture.finish_turn(&store, &c1);
    let c2 = snapshots::checkpoint(&store, "second")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "three\n");
    fixture.finish_turn(&store, &c2);
    write_json(
        &freehand_session::paths::messages_json(session),
        &json!([
            { "items": 0, "commit": c1, "text": "first", "time": 1 },
            { "items": 2, "commit": c2, "text": "second", "time": 3 },
        ]),
    );
    (c1, c2)
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. undo: the normal path

#[tokio::test]
async fn undo_puts_the_files_back_and_consumes_the_checkpoint() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(
        SID,
        two_turn_items(),
        two_turn_journal(),
        json!([{"items": 0, "commit": "0".repeat(40), "text": "first", "time": 1}]),
    );
    fixture.write("a.txt", "one\n");
    let store = fixture.begin(&session);
    let commit = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "two\n");
    fixture.finish_turn(&store, &commit);
    assert_eq!(fixture.index(&session).len(), 2, "initial + the turn's");

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/undo"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["label"], json!("first"));
    assert_eq!(body["files"], json!([{ "status": "M", "path": "a.txt" }]));
    assert!(body["state"].is_object(), "the page needs the new state");

    // On disk: the file is back, and the checkpoint is gone (the initial one stays).
    assert_eq!(fixture.read("a.txt"), "one\n");
    assert_eq!(fixture.index(&session).len(), 1);
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. undo: a checkpoint with no `end` boundary is refused (`A-M8-03`)

#[tokio::test]
async fn undo_refuses_a_checkpoint_without_an_end_boundary() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    fixture.write("a.txt", "one\n");
    let store = fixture.begin(&session);
    let _ = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "two\n");
    // No `finish`: the turn's end was never recorded.

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/undo"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("refused"));
    let error = body["error"].as_str().unwrap_or_default();
    assert!(error.starts_with("The files could not be restored:"), "{error}");
    // The refusal is not cosmetic: nothing was restored and the checkpoint is still there.
    assert_eq!(fixture.read("a.txt"), "two\n");
    assert_eq!(fixture.index(&session).len(), 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. undo: a checkpoint another session owns makes authorship ambiguous (`A-M8-03`)

#[tokio::test]
async fn undo_refuses_a_checkpoint_another_session_owns() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    fixture.write("a.txt", "one\n");
    let store = fixture.begin(&session);
    let commit = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "two\n");
    fixture.finish_turn(&store, &commit);

    // Another session that *owns* its entry (its directory is `sess-b`), in the same folder, overlapping the turn.
    let other = fixture.session_dir("sess-b");
    fs::create_dir_all(&other).expect("other session");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    fs::write(
        other.join("snapshots.json"),
        format!(
            "[{{\"commit\":\"{}\",\"label\":\"theirs\",\"time\":{},\"owner\":\"sess-b\",\
             \"end\":\"{}\",\"end_time\":{}}}]",
            "b".repeat(40),
            now - 5.0,
            "c".repeat(40),
            now + 600.0
        ),
    )
    .expect("their index");
    fs::write(
        other.join("config.json"),
        format!(
            "{{\"workdir\": {}}}",
            serde_json::json!(fixture.workspace.display().to_string())
        ),
    )
    .expect("their config");

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/undo"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("refused"));
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Authorship is ambiguous"),
        "{body}"
    );
    assert_eq!(fixture.read("a.txt"), "two\n", "nothing was restored");
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. revert-files: only the named paths

#[tokio::test]
async fn revert_files_puts_back_only_the_named_paths() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    fixture.write("a.txt", "one\n");
    fixture.write("b.txt", "one\n");
    let store = fixture.begin(&session);
    let commit = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "two\n");
    fixture.write("b.txt", "two\n");
    fixture.finish_turn(&store, &commit);
    let before = fixture.index(&session).len();

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/revert-files"),
            &fixture.hub,
            &json!({ "paths": ["a.txt"] }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["files"], json!([{ "status": "M", "path": "a.txt" }]));
    assert_eq!(body["label"], json!("first"));
    assert!(body.get("state").is_none(), "revert-files has no state");

    // Only `a.txt` went back; the checkpoint is kept, because only a part of the turn was undone.
    assert_eq!(fixture.read("a.txt"), "one\n");
    assert_eq!(fixture.read("b.txt"), "two\n");
    assert_eq!(fixture.index(&session).len(), before);
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. revert-files: `paths` must be a non-empty array of strings

#[tokio::test]
async fn revert_files_refuses_paths_that_are_not_a_non_empty_string_array() {
    let fixture = Fixture::new();
    fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    let app = fixture.app();
    for paths in [
        json!([]),
        json!([1, 2]),
        json!([true]),
        json!("a.txt"),
        json!({ "path": "a.txt" }),
        json!([null]),
    ] {
        let response = send(
            &app,
            signed_post(
                &format!("/api/sessions/{SID}/revert-files"),
                &fixture.hub,
                &json!({ "paths": paths }),
            ),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "paths {paths} must be a 400"
        );
        let body = json_of(response).await;
        assert_eq!(body["error"], json!("Choose the files to put back."));
    }
    // A missing key is the same 400.
    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/revert-files"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. rewind `what: "code"`: the files go back, the conversation stays

#[tokio::test]
async fn rewind_code_restores_the_files_and_keeps_the_conversation() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    let (_c1, _c2) = seed_two_turns(&fixture, &session);
    let transcript_before = fixture.transcript(&session);
    let messages_before = fixture.messages(&session);
    let journal_before = fixture.journal_lines(&session).len();

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 1, "what": "code" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["conversation"], json!(false));
    assert_eq!(body["text"], json!(""));
    assert_eq!(body["files"], json!(1));
    assert_eq!(body["pictures"], json!([]));
    assert!(body["state"].is_object());
    assert!(body["history"].is_array());

    assert_eq!(fixture.read("a.txt"), "two\n", "back to the checkpoint");
    assert_eq!(
        fixture.transcript(&session),
        transcript_before,
        "conversation untouched"
    );
    assert_eq!(fixture.messages(&session), messages_before);
    assert_eq!(
        fixture.journal_lines(&session).len(),
        journal_before,
        "no rewind event when only the files went back"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 7. rewind `what: "conversation"`: the transcript is cut, the files stay

#[tokio::test]
async fn rewind_conversation_cuts_the_transcript_and_keeps_the_files() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    seed_two_turns(&fixture, &session);

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 1, "what": "conversation" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["conversation"], json!(true));
    assert_eq!(body["text"], json!("second"));
    assert_eq!(body["files"], json!(0));
    // The `history` the page redraws is the *remaining* conversation: the rewind event truncates it.
    let history = body["history"].as_array().expect("history");
    assert_eq!(history.len(), 2, "{history:?}");
    assert_eq!(history[0]["text"], json!("first"));
    assert_eq!(history[1]["text"], json!("one"));

    // transcript.json really has only the first turn left.
    let transcript = fixture.transcript(&session);
    assert_eq!(transcript["items"].as_array().expect("items").len(), 2);
    let records = fixture.messages(&session);
    let records = records.as_array().expect("records");
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["text"], json!("first"));
    assert_eq!(records[0]["items"], json!(0));
    // The files are untouched.
    assert_eq!(fixture.read("a.txt"), "three\n");
    // The rewind is in the journal, which is what the export and the history read.
    let journal = fixture.journal_lines(&session);
    assert_eq!(
        journal.last().and_then(|line| line["kind"].as_str()),
        Some("rewind"),
        "{journal:?}"
    );
    assert_eq!(journal.last().and_then(|line| line["users"].as_i64()), Some(1));
}

// ---------------------------------------------------------------------------------------------------------------------
// 8. rewind `what: "both"`

#[tokio::test]
async fn rewind_both_puts_the_files_back_and_cuts_the_transcript() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    seed_two_turns(&fixture, &session);

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 0, "what": "both" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["conversation"], json!(true));
    assert_eq!(body["text"], json!("first"));
    assert_eq!(body["files"], json!(1));

    assert_eq!(fixture.read("a.txt"), "one\n", "back before the first turn");
    assert_eq!(
        fixture.transcript(&session)["items"].as_array().expect("items").len(),
        0
    );
    assert_eq!(fixture.messages(&session), json!([]));
}

// ---------------------------------------------------------------------------------------------------------------------
// 9. rewind: another conversation in the folder is a 409 `folder_busy`, but only for the code

#[tokio::test]
async fn rewind_refuses_a_busy_folder_only_when_the_code_is_asked_for() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    seed_two_turns(&fixture, &session);
    // A second conversation in the same folder with a turn running.
    fixture.seed_session(OTHER, json!({ "items": [] }), "", json!([]));
    let other = fixture.controller(OTHER);
    other.set_busy(true);

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 1, "what": "code" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("folder_busy"));
    assert_eq!(
        body["error"],
        json!(
            "Another conversation is working in this folder. Uncheck ‘Revert file changes’ to undo the \
             conversation only, or stop that conversation first."
        )
    );
    // Nothing was restored on the way to the refusal.
    assert_eq!(fixture.read("a.txt"), "three\n");

    // The conversation alone is not blocked by that.
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 1, "what": "conversation" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(fixture.read("a.txt"), "three\n");
}

// ---------------------------------------------------------------------------------------------------------------------
// 10. rewind: `n` outside the conversation

#[tokio::test]
async fn rewind_refuses_a_message_number_that_is_not_there() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    seed_two_turns(&fixture, &session);
    let app = fixture.app();
    for n in [json!(5), json!(-1), json!(2)] {
        let response = send(
            &app,
            signed_post(
                &format!("/api/sessions/{SID}/rewind"),
                &fixture.hub,
                &json!({ "n": n, "what": "conversation" }),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "n {n} must be refused");
        let body = json_of(response).await;
        assert_eq!(body["error"], json!("There is no such message to go back to."));
    }
    // A `what` outside the three words is the same refusal.
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 0, "what": "everything" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

// ---------------------------------------------------------------------------------------------------------------------
// 11. rewind: the message's pictures come back with it

#[tokio::test]
async fn rewind_returns_the_pictures_of_the_message_it_goes_back_to() {
    let fixture = Fixture::new();
    let journal = "{\"kind\":\"user\",\"text\":\"first\",\"images\":1,\"ts\":1}\n\
                   {\"kind\":\"assistant\",\"text\":\"one\",\"ts\":2}\n\
                   {\"kind\":\"user\",\"text\":\"second\",\"ts\":3}\n\
                   {\"kind\":\"assistant\",\"text\":\"two\",\"ts\":4}\n";
    let session = fixture.seed_session(SID, two_turn_items(), journal, json!([]));
    seed_two_turns(&fixture, &session);
    fs::create_dir_all(session.join("images")).expect("images");
    fs::write(session.join("images/aaaa.png"), b"png").expect("picture");

    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/rewind"),
            &fixture.hub,
            &json!({ "n": 0, "what": "conversation" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["pictures"], json!(["aaaa.png"]));
    // The file is still in the folder: the input re-attaches it by name.
    assert!(session.join("images/aaaa.png").is_file());
}

// ---------------------------------------------------------------------------------------------------------------------
// 12. all three: a running turn refuses with `idle()`'s own sentence

#[tokio::test]
async fn the_three_actions_refuse_while_the_model_is_working() {
    let fixture = Fixture::new();
    let session = fixture.seed_session(SID, two_turn_items(), two_turn_journal(), json!([]));
    fixture.write("a.txt", "one\n");
    let store = fixture.begin(&session);
    let commit = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fixture.write("a.txt", "two\n");
    fixture.finish_turn(&store, &commit);
    fixture.controller(SID).set_busy(true);

    let app = fixture.app();
    for (path, body) in [
        (format!("/api/sessions/{SID}/undo"), json!({})),
        (
            format!("/api/sessions/{SID}/revert-files"),
            json!({ "paths": ["a.txt"] }),
        ),
        (
            format!("/api/sessions/{SID}/rewind"),
            json!({ "n": 0, "what": "conversation" }),
        ),
    ] {
        let response = send(&app, signed_post(&path, &fixture.hub, &body)).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{path}");
        let body = json_of(response).await;
        assert_eq!(body["code"], json!("refused"));
        assert_eq!(body["error"], json!("This waits until the model is done."));
    }
    // None of the refusals touched the working tree.
    assert_eq!(fixture.read("a.txt"), "two\n");
}
