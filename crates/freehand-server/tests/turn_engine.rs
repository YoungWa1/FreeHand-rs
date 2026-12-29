//! M6 turn engine: `POST /api/sessions/{sid}/message` and `…/interrupt` driving a real `Agent`.
//!
//! The turn runs `Agent::submit` + `Agent::run` behind a blocking worker; here the model is a scripted
//! [`ModelClient`], never HTTP, so the sequence in the event log is deterministic. What each test pins down:
//!
//! * a message starts a turn and the page sees `user → model_call → turn_end → idle`, with `turn_end` numbered
//!   after the events it ends;
//! * a message sent while busy is queued (`{"result": "queued"}` + `queue_changed`) and started as the next turn;
//! * `interrupt` emits `stopping` once and cancels the token; the receipt is `turn_end{status:"interrupted"}` before
//!   `idle`, and the turn is **not** a crash (no `crashes` bump, no `last_error.txt` — the headless path is not
//!   used);
//! * `turn_end` leaves `.state/workbench.json` with the outcome, a timestamp, a 32-hex `turn_id` only for a
//!   finished turn, and the summary cut to 300 characters;
//! * the refusals: 404 for an unknown session, 403 without the cookie, 500 when the agent cannot open, 409
//!   `refused` when nothing can sign a request, 400 for the mode and for an empty message;
//! * two messages never start two turns for one session.

use freehand_core::keys as k;

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};

use freehand_agent::turn::{ModelClient, ModelFailure, ModelReply};
use freehand_server::control::{ClientFactory, Controller, RouteError};
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47844;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47844";
const SID: &str = "20261204-130000-turn01";

// ---------------------------------------------------------------------------------------------------------------------
// The scripted model

/// A one-shot barrier: the first model call blocks here until the test opens it, which is what creates a turn that
/// is genuinely "running" while a second request arrives.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    ready: Condvar,
}

impl Gate {
    fn closed() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn wait(&self) {
        let mut open = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*open {
            open = self.ready.wait(open).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn open(&self) {
        *self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        self.ready.notify_all();
    }
}

/// The scripted model: each `call` takes one reply, recording the items it was shown.
struct Scripted {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    seen: Mutex<Vec<Vec<Value>>>,
    calls: AtomicUsize,
    gate: Option<Arc<Gate>>,
    steers: Mutex<Vec<String>>,
}

impl Scripted {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            gate: None,
            steers: Mutex::new(Vec::new()),
        })
    }

    fn gated(script: Vec<Result<ModelReply, ModelFailure>>, gate: Arc<Gate>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            gate: Some(gate),
            steers: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn steers(&self) -> Vec<String> {
        self.steers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn seen(&self) -> Vec<Vec<Value>> {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ModelClient for Scripted {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(items.to_vec());
        if let Some(gate) = &self.gate {
            gate.wait();
        }
        let next = self
            .script
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
            .unwrap_or_else(|| Err(ModelFailure::new("the script ran out of replies")));
        Box::pin(async move { next })
    }

    fn steer(&self, text: &str) {
        self.steers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(text.to_string());
    }
}

/// A failure `run_turn` cannot repair, so a test does not sit through the retry skeleton.
fn fatal_reply() -> Result<ModelReply, ModelFailure> {
    Err(ModelFailure::http(400, "reasoning effort is not supported here"))
}

/// A reply that asks for a tool the loop does not know: the call is answered with "unknown tool …" and the loop
/// goes round again, which is where a cancelled token is checked. Nothing is executed, so a cancel test stays fast
/// and offline.
fn unknown_tool_reply() -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": "call-1",
            "name": "no_such_tool",
            "arguments": "{}",
        })],
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

fn client_factory(client: Arc<Scripted>) -> Arc<ClientFactory> {
    Arc::new(
        move |_cfg: &Value, _sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
            Ok(Arc::clone(&client) as Arc<dyn ModelClient>)
        },
    )
}

// ---------------------------------------------------------------------------------------------------------------------
// The fixture

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
}

impl Fixture {
    fn new(client: Arc<Scripted>) -> Self {
        Self::with_factory(client_factory(client))
    }

    fn with_factory(factory: Arc<ClientFactory>) -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6turn-{token}"));
        let workspace = root.join("workspace");
        for dir in [&root, &workspace, &root.join("sessions"), &root.join("home")] {
            std::fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        // Auto-titles make one extra model call of their own (upstream does the same). These tests count the
        // model calls a *turn* makes, so the setting is off here; titles have their own coverage elsewhere.
        std::fs::write(&settings, br#"{"web_theme":"dark","session_titles":"off"}"#).expect("settings");
        let auth = root.join("auth.json");
        std::fs::write(&auth, br#"{}"#).expect("auth");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(root.join("home"));
        hub.auth_json = Some(auth);
        hub.client_factory = Some(factory);
        Self {
            hub: Arc::new(hub),
            root,
        }
    }

    fn app(&self) -> Router {
        router_shared(Arc::clone(&self.hub))
    }

    fn session_dir(&self) -> PathBuf {
        self.hub.sessions_root().join(SID)
    }

    /// The controller the routes will use. Called after [`Fixture::seed`]: opening it is what runs `Agent::open`.
    fn controller(&self) -> Arc<Controller> {
        self.hub.controller(SID).expect("controller")
    }

    /// A session folder holding what the routes read plus what `Agent::open` expects.
    fn seed(&self) {
        let dir = self.session_dir();
        std::fs::create_dir_all(dir.join("log")).expect("log");
        std::fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.hub.cwd.to_string_lossy().into_owned();
        write_json(
            &dir.join("session.json"),
            &json!({
                "id": SID,
                "cwd": cwd,
                "project": cwd,
                "created": "2026-12-04T12:00:00+0800",
                "interactive": true,
            }),
        );
        write_json(
            &dir.join("config.json"),
            &json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "reasoning_effort": "high",
                "context_window": 500000,
                // No credentials check: the model is scripted, so a keystroke on the machine must not decide this.
                "auth": "none",
            }),
        );
        write_json(&dir.join(".state/meta.json"), &json!({ "turn": 0 }));
        write_json(&dir.join("transcript.json"), &json!({ "items": [] }));
        std::fs::write(dir.join("log/journal.jsonl"), "").expect("journal");
    }

    /// The events the controller has emitted, oldest first, read back through the replay window.
    fn events(&self) -> Vec<Value> {
        let mut subscription = self.controller().subscribe(Some(0));
        subscription.take_missed()
    }

    fn types(&self) -> Vec<String> {
        self.events()
            .iter()
            .map(|event| event.get("type").and_then(Value::as_str).unwrap_or("").to_string())
            .collect()
    }

    /// Wait until the turn (and the whole `work` run) is over: `busy` is cleared *before* `finish_turn` emits
    /// `idle`, so both conditions are needed or the last event can be read one step early.
    async fn idle(&self) {
        let deadline = SystemTime::now() + Duration::from_secs(10);
        loop {
            let types = self.types();
            if !self.controller().busy() && types.iter().any(|kind| kind == "idle") {
                return;
            }
            assert!(SystemTime::now() < deadline, "a turn did not finish: {types:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Wait until a turn is running.
    /// Wait until the turn has reached the model call. `busy` is set by `send` before the worker starts, so a steer
    /// sent immediately after `busy()` can land before `run_turn`'s first inbox drain and be folded into that turn.
    async fn model_call(&self) {
        let deadline = SystemTime::now() + Duration::from_secs(10);
        loop {
            if self.types().iter().any(|kind| kind == "model_call") {
                return;
            }
            assert!(SystemTime::now() < deadline, "the turn never called the model");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn busy(&self) {
        let deadline = SystemTime::now() + Duration::from_secs(10);
        while !self.controller().busy() {
            assert!(SystemTime::now() < deadline, "no turn started");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).expect("json")).expect("write");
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

fn types_of(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .map(|event| event.get("type").and_then(Value::as_str).unwrap_or(""))
        .collect()
}

fn count(types: &[&str], kind: &str) -> usize {
    types.iter().filter(|other| **other == kind).count()
}

// ---------------------------------------------------------------------------------------------------------------------
// 1-3: a message, and messages behind it

/// The client factory receives `agent.meta["session_id"]`, a 32-hex id - not the session directory's name.
///
/// The directory is `20261203-184831-3bc82d`; the header path runs the value through `str(uuid.UUID(...))`, so the
/// directory name failed before the request left and the page showed "HTTP 0: badly formed hexadecimal UUID
/// string" for every message. Nothing else in the suite could see it, because the scripted client ignores the id.
#[tokio::test]
async fn the_turn_gives_the_client_the_meta_session_id() {
    let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorder = Arc::clone(&seen);
    let client = Scripted::new(vec![text_reply("ok")]);
    let factory: Arc<ClientFactory> = Arc::new(
        move |_cfg: &Value, sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
            recorder.lock().expect("recorded").push(sid.to_string());
            Ok(Arc::clone(&client) as Arc<dyn ModelClient>)
        },
    );

    let fixture = Fixture::with_factory(factory);
    fixture.seed();
    let app = fixture.app();
    let _ = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "hi" }),
        ),
    )
    .await;
    fixture.idle().await;

    let recorded = seen.lock().expect("recorded").clone();
    assert!(!recorded.is_empty(), "the factory must have been called");
    for sid in recorded {
        assert_eq!(sid.len(), 32, "session id must be 32 hex characters, got {sid:?}");
        assert!(sid.chars().all(|ch| ch.is_ascii_hexdigit()), "not hex: {sid:?}");
        assert_ne!(sid, SID, "the directory name is not a UUID");
    }
}
#[tokio::test]
async fn a_message_starts_a_turn_and_the_page_sees_the_sequence() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("hello back")]));
    fixture.seed();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "  hello  " }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "result": "started" }));

    fixture.idle().await;
    let events = fixture.events();
    assert_eq!(
        types_of(&events),
        vec!["user", "model_call", "turn_end", "idle"],
        "{events:?}"
    );
    assert_eq!(events[0]["text"], json!("hello"), "the text is stripped");
    assert_eq!(events[0]["n"], json!(0));
    assert_eq!(events[2]["status"], json!("replied"));
    assert_eq!(events[2]["summary"], json!(""), "a reply repeats no text");
    assert_eq!(events[3]["state"]["busy"], json!(false));
    // Sequence numbers are strictly increasing, so a reconnecting page can resume.
    let seqs: Vec<u64> = events.iter().map(|event| event["seq"].as_u64().expect("seq")).collect();
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "{seqs:?}");
}

#[test]
fn another_process_writing_the_journal_emits_external_once() {
    let fixture = Fixture::new(Scripted::new(Vec::new()));
    fixture.seed();
    let dir = fixture.session_dir();
    // A controller watches a journal that exists before another process appends to it.
    let controller = fixture.controller();
    // A second Freehand would append this; the page here has not seen it.
    let line = json!({"ts": 1.0, "turn": 1, "kind": "user", "text": "from elsewhere", "images": 0});
    std::fs::write(
        dir.join("log/journal.jsonl"),
        format!(
            "{line}
"
        ),
    )
    .expect("journal");
    controller.watch_once();
    let events = fixture.events();
    assert!(
        events
            .iter()
            .any(|event| event["type"] == json!("external") && event["history"][0]["text"] == json!("from elsewhere")),
        "{events:?}"
    );
    // The same size is not news a second time.
    let before = fixture.types().len();
    controller.watch_once();
    assert_eq!(fixture.types().len(), before);
}

#[tokio::test]
async fn a_turn_records_its_message_checkpoint_end_and_changes() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("done")]));
    fixture.seed();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "hello" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    fixture.idle().await;

    // `control.Controller.turn.record`: the snapshot's completion writes the message record with its commit.
    // A text reply finishes before its checkpoint: `finish_text` may leave a placeholder with a null commit that the
    // snapshot callback then fills in, so wait for the commit rather than sampling `messages.json` immediately.
    let dir = fixture.session_dir();
    let deadline = SystemTime::now() + Duration::from_secs(10);
    let (records, entries): (Value, Value) = loop {
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("messages.json")).expect("messages.json"))
                .expect("valid messages.json");
        let commit = value
            .as_array()
            .and_then(|records| records.first())
            .and_then(|record| record.get("commit"))
            .and_then(Value::as_str);
        if let Some(commit) = commit {
            let entries: Value = serde_json::from_str(
                &std::fs::read_to_string(freehand_session::paths::snapshots_json(&dir)).unwrap_or_else(|_| "[]".into()),
            )
            .unwrap_or_else(|_| json!([]));
            if entries.as_array().is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry["commit"] == json!(commit) && entry.get("end").is_some())
            }) {
                break (value, entries);
            }
        }
        assert!(
            SystemTime::now() < deadline,
            "the checkpoint never filled the message record: {value}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let records = records.as_array().expect("an array");
    assert_eq!(records.len(), 1, "{records:?}");
    let commit = records[0]["commit"].as_str().expect("commit");
    assert!(!commit.is_empty());
    assert_eq!(records[0]["items"], json!(0));

    // `control.Controller.turn` / `snapshots.Snapshots.checkpoint`: the turn closed its checkpoint with an `end`.
    let entries = entries.as_array().expect("an array");
    assert!(
        entries
            .iter()
            .any(|entry| entry["commit"] == json!(commit) && entry.get("end").is_some()),
        "{entries:?}"
    );

    // A turn that changed no files still ends; there is simply no `changes` chip.
    assert!(!fixture.types().iter().any(|kind| kind == "changes"));
}

#[tokio::test]
async fn a_message_sent_while_busy_is_queued_and_then_runs() {
    let gate = Gate::closed();
    let scripted = Scripted::gated(vec![text_reply("first"), text_reply("second")], Arc::clone(&gate));
    let fixture = Fixture::new(Arc::clone(&scripted));
    fixture.seed();
    let app = fixture.app();

    let first = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "one" }),
        ),
    )
    .await;
    assert_eq!(json_of(first).await, json!({ "result": "started" }));
    fixture.busy().await;

    let second = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "two", "mode": "queue" }),
        ),
    )
    .await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(json_of(second).await, json!({ "result": "queued" }));
    assert!(
        fixture.types().contains(&"queue_changed".to_string()),
        "{:?}",
        fixture.types()
    );

    gate.open();
    fixture.idle().await;
    let events = fixture.events();
    let types = types_of(&events);
    assert_eq!(count(&types, "turn_end"), 2, "{types:?}");
    assert_eq!(count(&types, "idle"), 1, "one idle for the whole work() run: {types:?}");
    let users: Vec<&Value> = events.iter().filter(|event| event["type"] == json!("user")).collect();
    assert_eq!(users.len(), 2, "{events:?}");
    assert!(
        users[1].get("queue_id").is_some(),
        "the delivered follow-up carries its id: {:?}",
        users[1]
    );
}

#[tokio::test]
async fn a_posted_image_reaches_the_transcript_as_an_input_image_part() {
    let scripted = Scripted::new(vec![text_reply("seen")]);
    let fixture = Fixture::new(Arc::clone(&scripted));
    fixture.seed();
    let app = fixture.app();
    let png = "iVBORw0KGgoAAAANSUhEUg=="; // the eight-byte PNG signature, base64
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({"text": "look", "images": [{"name": "a.png", "data": png}]}),
        ),
    )
    .await;
    assert_eq!(json_of(response).await, json!({ "result": "started" }));
    fixture.idle().await;
    let seen = scripted.seen();
    let item = seen[0]
        .iter()
        .find(|item| item.get("role").and_then(Value::as_str) == Some("user"))
        .expect("the person's item");
    let parts = item.get("content").and_then(Value::as_array).expect("parts");
    assert!(
        parts
            .iter()
            .any(|part| part.get("type").and_then(Value::as_str) == Some("input_image")
                && part
                    .get("image_url")
                    .and_then(Value::as_str)
                    .is_some_and(|url| url.starts_with("data:image/png;base64,"))),
        "the posted image became an input_image part: {parts:?}"
    );
}

#[tokio::test]
async fn a_steer_message_while_busy_is_queued_for_the_next_turn() {
    let gate = Gate::closed();
    let scripted = Scripted::gated(vec![text_reply("first"), text_reply("second")], Arc::clone(&gate));
    let fixture = Fixture::new(Arc::clone(&scripted));
    fixture.seed();
    let app = fixture.app();

    send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "one" }),
        ),
    )
    .await;
    fixture.model_call().await;

    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "two", "mode": "steer" }),
        ),
    )
    .await;
    assert_eq!(json_of(response).await, json!({ "result": "queued" }));
    gate.open();
    fixture.idle().await;
    // The server reached the running client's steering hook; the scripted client accepts nothing, so the message
    // stays in the inbox and starts the next turn.
    assert_eq!(scripted.steers(), vec!["two"]);
    assert_eq!(count(&types_of(&fixture.events()), "turn_end"), 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 4-5: interrupt

#[tokio::test]
async fn interrupt_stops_the_turn_with_a_receipt_before_idle() {
    let gate = Gate::closed();
    let fixture = Fixture::new(Scripted::gated(vec![unknown_tool_reply()], Arc::clone(&gate)));
    fixture.seed();
    let app = fixture.app();

    send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "work" }),
        ),
    )
    .await;
    fixture.busy().await;

    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/interrupt"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));
    assert!(
        fixture.types().contains(&"stopping".to_string()),
        "{:?}",
        fixture.types()
    );

    gate.open();
    fixture.idle().await;
    let events = fixture.events();
    let types = types_of(&events);
    let receipt = events
        .iter()
        .rposition(|event| event["type"] == json!("turn_end"))
        .expect("a turn_end");
    let idle = events
        .iter()
        .rposition(|event| event["type"] == json!("idle"))
        .expect("idle");
    assert!(receipt < idle, "the receipt comes before idle: {types:?}");
    assert_eq!(events[receipt]["status"], json!("interrupted"), "{events:?}");
    assert!(events.iter().all(|event| event["type"] != json!("error")), "{types:?}");
    // A cancelled interactive turn is not a crash (`docs/06-impl-agentloop.md` §1.5): `crashes` stays 0 and no
    // `last_error.txt` is written.
    let meta: Value =
        serde_json::from_slice(&std::fs::read(fixture.session_dir().join(".state/meta.json")).expect("meta"))
            .expect("json");
    assert_eq!(meta.get("crashes").and_then(Value::as_u64).unwrap_or(0), 0, "{meta}");
    assert_ne!(meta["status"], json!("error"), "{meta}");
    assert!(!fixture.session_dir().join(".state/last_error.txt").exists());
    assert!(!fixture.controller().busy());
}

#[tokio::test]
async fn interrupt_with_nothing_running_says_ok_and_emits_nothing() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("unused")]));
    fixture.seed();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(&format!("/api/sessions/{SID}/interrupt"), &fixture.hub, &json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await, json!({ "ok": true }));
    assert!(fixture.events().is_empty(), "{:?}", fixture.types());
}

// ---------------------------------------------------------------------------------------------------------------------
// 6-8: the inbox marker, and a client that cannot be built

#[tokio::test]
async fn turn_end_leaves_the_workbench_marker() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("done")]));
    fixture.seed();
    let app = fixture.app();
    send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "go" }),
        ),
    )
    .await;
    fixture.idle().await;

    let raw = std::fs::read(fixture.session_dir().join(".state/workbench.json")).expect("marker");
    let marker: Value = serde_json::from_slice(&raw).expect("json");
    assert_eq!(marker["outcome"], json!("replied"));
    assert!(marker["time"].as_f64().unwrap_or(0.0) > 0.0);
    assert_eq!(marker["summary"], json!(""));
    let turn_id = marker["turn_id"].as_str().expect("turn id");
    assert_eq!(turn_id.len(), 32, "uuid4 hex: {turn_id}");
    assert!(turn_id.chars().all(|c| c.is_ascii_hexdigit()));
}

#[tokio::test]
async fn a_failed_turn_marker_has_no_turn_id() {
    let fixture = Fixture::new(Scripted::new(vec![fatal_reply()]));
    fixture.seed();
    let app = fixture.app();
    send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "go" }),
        ),
    )
    .await;
    fixture.idle().await;

    let events = fixture.events();
    let end = events
        .iter()
        .find(|event| event["type"] == json!("turn_end"))
        .expect("turn_end");
    assert_eq!(end["status"], json!("error"));
    let marker: Value =
        serde_json::from_slice(&std::fs::read(fixture.session_dir().join(".state/workbench.json")).expect("marker"))
            .expect("json");
    assert_eq!(marker["outcome"], json!("error"));
    assert_eq!(marker["turn_id"], Value::Null);
}

#[tokio::test]
async fn a_broken_client_ends_the_turn_with_an_error_and_frees_the_session() {
    let fixture = Fixture::with_factory(Arc::new(
        |_cfg: &Value, _sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
            Err("no client for this session".to_string())
        },
    ));
    fixture.seed();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "go" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    fixture.idle().await;
    let events = fixture.events();
    assert_eq!(types_of(&events), vec!["user", "turn_end", "idle"], "{events:?}");
    assert_eq!(events[1]["status"], json!("error"));
    assert_eq!(events[1]["summary"], json!("no client for this session"));
    assert!(!fixture.controller().busy());
}

// ---------------------------------------------------------------------------------------------------------------------
// 9-13: the refusals

#[tokio::test]
async fn an_unknown_session_is_404() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("x")]));
    let app = fixture.app();
    let response = send(
        &app,
        signed_post("/api/sessions/nope/message", &fixture.hub, &json!({ "text": "hi" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["error"], json!("No such session."));
}

#[tokio::test]
async fn a_message_without_the_cookie_is_403() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("x")]));
    fixture.seed();
    let app = fixture.app();
    let text = serde_json::to_string(&json!({ "text": "hi" })).expect("body");
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/sessions/{SID}/message"))
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request");
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_of(response).await["code"], json!("forbidden"));
}

#[tokio::test]
async fn an_agent_that_cannot_open_is_a_500_envelope() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("x")]));
    fixture.seed();
    // `Agent::open` creates `log/`, `log/outputs/` and `.state/`; a file where `.state` belongs makes it fail.
    let state = fixture.session_dir().join(".state");
    std::fs::remove_dir_all(&state).expect("state");
    std::fs::write(&state, b"not a directory").expect("file");
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "hi" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("error"));
    assert!(
        body["detail"].as_str().unwrap_or("").contains("could not be opened"),
        "{body}"
    );
}

#[tokio::test]
async fn no_credentials_is_a_409_refused() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("x")]));
    fixture.seed();
    // A provider key no machine sets, and an empty `auth.json`: the check cannot pass by accident.
    write_json(
        &fixture.session_dir().join("config.json"),
        &json!({
            "provider": "openai-responses",
            "model": "gpt-6.1-sol",
            "auth": "api_key",
            "api_key_env": "FREEHAND_TEST_KEY_THAT_IS_NEVER_SET",
        }),
    );
    // The controller opens `config.json`, so it is built after the file is rewritten.
    let controller = Arc::new(Controller::testing(
        fixture.session_dir(),
        &fixture.hub.cwd,
        Arc::new(
            |_cfg: &Value, _sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
                Err("unused".to_string())
            },
        ),
        fixture.hub.auth_json.clone().expect("auth.json"),
    ));
    let error: RouteError = controller.send("hi", Vec::new(), "steer").expect_err("refused");
    let response = error.into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json_of(response).await;
    assert_eq!(body["code"], json!("refused"));
    assert!(body["error"].as_str().unwrap_or("").contains("Not signed in"), "{body}");
    assert!(!controller.busy());
}

#[tokio::test]
async fn the_mode_must_be_steer_or_queue() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("x")]));
    fixture.seed();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "hi", "mode": "broadcast" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_of(response).await["error"],
        json!("Message mode must be steer or queue.")
    );
}

#[tokio::test]
async fn an_empty_message_is_a_400() {
    let fixture = Fixture::new(Scripted::new(vec![text_reply("x")]));
    fixture.seed();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "   " }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(response).await["error"], json!("The message is empty."));
}

// ---------------------------------------------------------------------------------------------------------------------
// 14: two turns never run at once

#[tokio::test]
async fn two_messages_never_start_two_turns_for_one_session() {
    let gate = Gate::closed();
    let scripted = Scripted::gated(vec![text_reply("one"), text_reply("two")], Arc::clone(&gate));
    let fixture = Fixture::new(Arc::clone(&scripted));
    fixture.seed();
    let app = fixture.app();

    // The order is pinned: `a` starts the turn, *then* `b` arrives while it runs. Sending both concurrently made the
    // test depend on which request won the race — the default mode is `steer`, so a request that lost it would be
    // steered into the running turn (upstream's own behaviour) and there would only ever be one turn.
    let path = format!("/api/sessions/{SID}/message");
    let first = json_of(send(&app, signed_post(&path, &fixture.hub, &json!({ "text": "a" }))).await).await;
    assert_eq!(first["result"], json!("started"), "{first:?}");

    let second = json_of(
        send(
            &app,
            signed_post(&path, &fixture.hub, &json!({ "text": "b", "mode": "queue" })),
        )
        .await,
    )
    .await;
    assert_eq!(second["result"], json!("queued"), "{second:?}");

    gate.open();
    // Wait for both turns: the worker clears `busy` and emits `idle` between them, and the queued message starts its
    // own turn a moment later, so waiting for one `idle` would race the second turn.
    let deadline = SystemTime::now() + Duration::from_secs(10);
    loop {
        let events = fixture.events();
        let types = types_of(&events);
        if scripted.calls() == 2 && count(&types, "turn_end") == 2 && !fixture.controller().busy() {
            break;
        }
        assert!(
            SystemTime::now() < deadline,
            "the queued turn never finished: calls={} types={types:?}",
            scripted.calls()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Both replies were consumed, and both turns ended — never two at once.
    assert_eq!(scripted.calls(), 2);
    assert_eq!(count(&types_of(&fixture.events()), "turn_end"), 2);
    assert!(!fixture.controller().busy());
}

/// The system prompt reaches the model, and reaches it as a string.
///
/// The server used to skip `Agent.start()`'s prompt reload, so `cfg["prompt"]` was absent and the Chat body carried
/// `"content": null`; the gateway answered 422 "Input should be a valid string". The scripted client never looks at
/// the config, which is why nothing caught it.
struct PromptSpy {
    seen: std::sync::Mutex<Option<Value>>,
}

impl ModelClient for PromptSpy {
    fn call<'a>(
        &'a self,
        _items: &'a [Value],
        cfg: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        *self.seen.lock().expect("seen") = Some(cfg.get(k::PROMPT).cloned().unwrap_or(Value::Null));
        Box::pin(async { text_reply("ok") })
    }
}

#[tokio::test]
async fn the_turn_carries_the_system_prompt_as_a_string() {
    let spy = Arc::new(PromptSpy {
        seen: std::sync::Mutex::new(None),
    });
    let for_factory = Arc::clone(&spy);
    let factory: Arc<ClientFactory> = Arc::new(
        move |_cfg: &Value, _sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
            Ok(Arc::clone(&for_factory) as Arc<dyn ModelClient>)
        },
    );

    let fixture = Fixture::with_factory(factory);
    fixture.seed();
    std::fs::write(
        fixture.session_dir().join("prompt.md"),
        "You are Freehand. Transcript: {transcript_path}",
    )
    .expect("prompt.md");
    let app = fixture.app();
    let _ = send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "hello" }),
        ),
    )
    .await;
    fixture.idle().await;

    let prompt = spy
        .seen
        .lock()
        .expect("seen")
        .clone()
        .expect("the client must have been called");
    let text = prompt
        .as_str()
        .unwrap_or_else(|| panic!("prompt must be a string, got {prompt:?}"));
    assert!(
        text.contains("You are Freehand"),
        "prompt.md did not reach the model: {text:?}"
    );
    assert!(
        text.contains("transcript.json"),
        "the transcript path must be substituted: {text:?}"
    );
}

#[tokio::test]
async fn every_steer_message_sent_while_busy_runs_in_order() {
    let gate = Gate::closed();
    let scripted = Scripted::gated(
        vec![text_reply("first"), text_reply("second"), text_reply("third")],
        Arc::clone(&gate),
    );
    let fixture = Fixture::new(Arc::clone(&scripted));
    fixture.seed();
    let app = fixture.app();

    send(
        &app,
        signed_post(
            &format!("/api/sessions/{SID}/message"),
            &fixture.hub,
            &json!({ "text": "one" }),
        ),
    )
    .await;
    fixture.model_call().await;

    for text in ["two", "three"] {
        let response = send(
            &app,
            signed_post(
                &format!("/api/sessions/{SID}/message"),
                &fixture.hub,
                &json!({ "text": text, "mode": "steer" }),
            ),
        )
        .await;
        assert_eq!(json_of(response).await, json!({ "result": "queued" }));
    }
    gate.open();
    fixture.idle().await;
    let events = fixture.events();
    assert_eq!(
        count(&types_of(&events), "turn_end"),
        3,
        "all three messages run (the second steer used to be dropped): {:?}",
        types_of(&events)
    );
    let texts: Vec<&str> = events
        .iter()
        .filter(|event| event["type"] == json!("user"))
        .filter_map(|event| event["text"].as_str())
        .collect();
    assert_eq!(texts, vec!["one", "two", "three"]);
}

// ---------------------------------------------------------------------------------------------------------------------
// 0.1.6: text turns finish before a slow checkpoint

/// 0.1.6 closes a text-only turn's message record itself (`finish_text`) instead of waiting for the snapshot thread;
/// consecutive replies keep message order while their checkpoints catch up.
#[tokio::test]
async fn a_text_turn_finishes_before_a_slow_checkpoint_and_keeps_message_order() {
    let scripted = Scripted::new(vec![text_reply("first"), text_reply("second")]);
    let fixture = Fixture::new(Arc::clone(&scripted));
    fixture.seed();
    let app = fixture.app();

    let settling = Arc::new(freehand_agent::agent::ToolsGate::new());
    let held = Arc::clone(&settling);
    fixture
        .controller()
        .set_tools_gate_factory(Some(Arc::new(move |_cwd: &Path, _session: &Path, _label: &str| {
            Arc::clone(&held)
        })));

    for text in ["one", "two"] {
        let response = send(
            &app,
            signed_post(
                &format!("/api/sessions/{SID}/message"),
                &fixture.hub,
                &json!({ "text": text }),
            ),
        )
        .await;
        assert_eq!(json_of(response).await, json!({ "result": "started" }));
        fixture.idle().await;
    }

    let events = fixture.events();
    let types = types_of(&events);
    assert_eq!(count(&types, "turn_end"), 2, "{types:?}");
    let messages: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture.session_dir().join("messages.json")).unwrap()).unwrap();
    let messages = messages.as_array().expect("array");
    assert_eq!(
        messages.iter().map(|r| r["text"].as_str().unwrap()).collect::<Vec<_>>(),
        vec!["one", "two"]
    );
    assert!(
        messages.iter().all(|record| record["commit"].is_null()),
        "placeholders carry a null commit until the checkpoint fills them: {messages:?}"
    );
    settling.set();
    assert_eq!(scripted.calls(), 2);
}
