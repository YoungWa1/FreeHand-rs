//! M6 P23: `POST /api/sessions/{sid}/suggestion`, the optional prediction of the person's next message.
//!
//! Ported from `server.Handler.post`, `control.Controller.invalidate_suggestion` and `suggestions.py`. What each test pins down:
//!
//! * one **independent** model call, with `reasoning_effort: "low"`, `max_output_tokens: 512` and the suggestion
//!   prompt as the system message — not a turn's call, and not the session's `Agent`;
//! * the answer is `{"turn", "status", "text"}` with `ready` and the cleaned text, while the HTTP reply is the
//!   store's `pending` (the same shape the source returns before its worker thread has finished);
//! * `cancel` stops a running attempt and leaves `cancelled` saved, and no late answer is published;
//! * a turn the controller does not recognise is `stale`, and never reaches the model;
//! * a second request for the same turn is answered from what is saved, so clicking twice bills once;
//! * the suggestion neither sets `busy` nor enters the transcript, the meta or the journal;
//! * `turn_end` replaces the turn id, so the previous turn's suggestion is stale afterwards;
//! * a failing model is `failed` in the event, with a 200 and no service detail in the reply;
//! * `next_question` false is `disabled`; an unknown session is 404, no cookie 403.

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
use freehand_server::control::{ClientFactory, Controller};
use freehand_server::http::routes_actions::register_suggestion;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47847;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47847";
const SID: &str = "20261204-131000-suggest";

// ---------------------------------------------------------------------------------------------------------------------
// The scripted model

/// A one-shot barrier: the model call blocks here until the test opens it, which is how a suggestion is genuinely
/// "running" while a second request, or a cancel, arrives.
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

/// The scripted model: each `call` takes one reply, recording the items and the config it was shown.
struct Scripted {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    seen: Mutex<Vec<Vec<Value>>>,
    configs: Mutex<Vec<Value>>,
    calls: AtomicUsize,
    gate: Option<Arc<Gate>>,
}

impl Scripted {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            configs: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            gate: None,
        })
    }

    fn gated(script: Vec<Result<ModelReply, ModelFailure>>, gate: Arc<Gate>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            configs: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            gate: Some(gate),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn seen(&self) -> Vec<Vec<Value>> {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn configs(&self) -> Vec<Value> {
        self.configs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ModelClient for Scripted {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(items.to_vec());
        self.configs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(cfg.clone());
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
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6suggest-{token}"));
        let workspace = root.join("workspace");
        for dir in [&root, &workspace, &root.join("sessions"), &root.join("home")] {
            std::fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        std::fs::write(&settings, br#"{"web_theme":"dark","next_question":true}"#).expect("settings");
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
        hub.client_factory = Some(client_factory(client));
        Self {
            hub: Arc::new(hub),
            root,
        }
    }

    /// The suggestion route alone: `server.rs` owns the full table and is wired by the lead, so this mounts the
    /// handler the same way the rest of the suite mounts a module's router.
    fn app(&self) -> Router {
        register_suggestion(Router::new()).with_state(Arc::clone(&self.hub))
    }

    fn controller(&self) -> Arc<Controller> {
        self.hub.controller(SID).expect("controller")
    }

    fn session_dir(&self) -> PathBuf {
        self.hub.sessions_root().join(SID)
    }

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
                "created": "2026-12-04T13:10:00+0800",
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
                "next_question": true,
                "auth": "none",
            }),
        );
        write_json(&dir.join(".state/meta.json"), &json!({ "turn": 0 }));
        write_json(&dir.join("transcript.json"), &json!({ "items": [] }));
        // The only thing a suggestion may read: public conversation text.
        std::fs::write(
            dir.join("log/journal.jsonl"),
            concat!(
                "{\"kind\":\"user\",\"text\":\"把测试补上\",\"at\":1}\n",
                "{\"kind\":\"assistant\",\"text\":\"好，我来加。\",\"at\":2}\n"
            ),
        )
        .expect("journal");
    }

    /// `turn_end{status}` through the controller, then the turn id a page would read from `state`.
    fn turn_end(&self, status: &str) -> String {
        let controller = self.controller();
        controller.emit(json!({ "type": "turn_end", "status": status, "summary": "" }));
        controller.state()["suggestion_turn"]
            .as_str()
            .unwrap_or_else(|| panic!("{status} must leave a suggestion turn: {}", controller.state()))
            .to_string()
    }

    fn events(&self) -> Vec<Value> {
        self.controller().subscribe(Some(0)).take_missed()
    }

    fn suggestions(&self) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| event["type"] == json!("suggestion"))
            .collect()
    }

    async fn wait_suggestion(&self) -> Value {
        let deadline = SystemTime::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = self.suggestions().pop() {
                return event;
            }
            assert!(SystemTime::now() < deadline, "no suggestion event: {:?}", self.events());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn wait_calls(&self, client: &Scripted, wanted: usize) {
        let deadline = SystemTime::now() + Duration::from_secs(10);
        while client.calls() < wanted {
            assert!(
                SystemTime::now() < deadline,
                "the model was called {} times, wanted {wanted}",
                client.calls()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn post(&self, app: &Router, body: Value) -> Response {
        send(
            app,
            signed_post(&format!("/api/sessions/{SID}/suggestion"), &self.hub, &body),
        )
        .await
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

fn saved_suggestion(fixture: &Fixture) -> Value {
    let text =
        std::fs::read_to_string(fixture.session_dir().join(".state/suggestion.json")).expect(".state/suggestion.json");
    serde_json::from_str(&text).expect("json")
}

// ---------------------------------------------------------------------------------------------------------------------
// 1: the independent call and its answer

#[tokio::test]
async fn a_suggestion_is_one_independent_call_and_publishes_the_text() {
    let client = Scripted::new(vec![text_reply("  \"继续补测试\"  ")]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");

    let response = fixture.post(&app, json!({ "turn": turn })).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await,
        json!({ "turn": turn, "status": "pending", "text": "" }),
        "the reply is the store's pending answer, like the source"
    );

    let event = fixture.wait_suggestion().await;
    assert_eq!(event["turn"], json!(turn));
    assert_eq!(event["status"], json!("ready"));
    assert_eq!(event["text"], json!("继续补测试"), "quotes and spaces are cleaned");
    assert_eq!(client.calls(), 1, "exactly one model call");
    assert_eq!(saved_suggestion(&fixture)["status"], json!("ready"));

    // The call carries the suggestion's own settings, and only public conversation text.
    let config = &client.configs()[0];
    assert_eq!(config["reasoning_effort"], json!("low"));
    assert_eq!(config["max_output_tokens"], json!(512));
    assert_eq!(config["stream_idle_timeout_ms"], json!(15000));
    assert_eq!(config["progress_updates"], json!(false));
    let prompt = config["prompt"].as_str().expect("prompt");
    assert!(prompt.starts_with("Predict the person's next message"), "{prompt}");
    let seen = client.seen();
    let context = seen[0][0]["content"][0]["text"]
        .as_str()
        .expect("the context is the person message's text");
    assert!(context.contains("把测试补上"), "{context}");
    assert!(context.contains("好，我来加。"), "{context}");
    assert!(!context.contains("transcript"), "{context}");
}

// ---------------------------------------------------------------------------------------------------------------------
// 2: cancel

#[tokio::test]
async fn cancel_stops_the_running_attempt_and_no_late_answer_is_published() {
    let gate = Gate::closed();
    let client = Scripted::gated(vec![text_reply("重跑一下")], Arc::clone(&gate));
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");

    assert_eq!(
        json_of(fixture.post(&app, json!({ "turn": turn })).await).await["status"],
        json!("pending")
    );
    fixture.wait_calls(&client, 1).await;

    let cancelled = fixture.post(&app, json!({ "turn": turn, "cancel": true })).await;
    assert_eq!(cancelled.status(), StatusCode::OK);
    assert_eq!(
        json_of(cancelled).await,
        json!({ "turn": turn, "status": "cancelled", "text": "" })
    );

    gate.open();
    // The call finishes, but its answer belongs to a cancelled attempt: it is dropped, not shown.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        fixture.suggestions().is_empty(),
        "a cancelled attempt must not publish: {:?}",
        fixture.events()
    );
    assert_eq!(saved_suggestion(&fixture)["status"], json!("cancelled"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 3: a turn that is not the current one

#[tokio::test]
async fn a_turn_that_does_not_match_is_stale_and_never_reaches_the_model() {
    let client = Scripted::new(vec![text_reply("不该被调用")]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");

    let response = fixture
        .post(&app, json!({ "turn": "0123456789abcdef0123456789abcdef" }))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await,
        json!({ "turn": "0123456789abcdef0123456789abcdef", "status": "stale", "text": "" })
    );

    // A missing turn is the empty string, which no turn matches.
    let missing = fixture.post(&app, json!({})).await;
    assert_eq!(
        json_of(missing).await,
        json!({ "turn": "", "status": "stale", "text": "" })
    );
    assert_eq!(client.calls(), 0);
    assert_eq!(fixture.state_turn(), Some(turn), "the turn is untouched");
}

impl Fixture {
    fn state_turn(&self) -> Option<String> {
        self.controller().state()["suggestion_turn"]
            .as_str()
            .map(str::to_string)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 4: one attempt at a time

#[tokio::test]
async fn a_second_request_for_the_same_turn_is_answered_from_the_saved_one() {
    let gate = Gate::closed();
    let client = Scripted::gated(vec![text_reply("只算一次")], Arc::clone(&gate));
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");

    let first = fixture.post(&app, json!({ "turn": turn })).await;
    assert_eq!(json_of(first).await["status"], json!("pending"));
    fixture.wait_calls(&client, 1).await;

    let second = fixture.post(&app, json!({ "turn": turn })).await;
    assert_eq!(
        json_of(second).await,
        json!({ "turn": turn, "status": "pending", "text": "" }),
        "the same turn is not asked twice"
    );
    assert_eq!(client.calls(), 1);

    gate.open();
    let event = fixture.wait_suggestion().await;
    assert_eq!(event["status"], json!("ready"));
    assert_eq!(event["text"], json!("只算一次"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 5: it does not touch the turn

#[tokio::test]
async fn a_suggestion_does_not_make_the_session_busy() {
    let client = Scripted::new(vec![text_reply("下一步")]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");
    let controller = fixture.controller();

    assert_eq!(
        json_of(fixture.post(&app, json!({ "turn": turn })).await).await["status"],
        json!("pending")
    );
    assert!(!controller.busy(), "a suggestion is not a turn");
    assert_eq!(controller.state()["busy"], json!(false));
    assert_eq!(controller.state()["stopping"], json!(false));

    let event = fixture.wait_suggestion().await;
    assert_eq!(event["status"], json!("ready"));
    assert!(!controller.busy(), "and it does not leave one behind");
    let events = fixture.events();
    let types: Vec<&str> = events
        .iter()
        .map(|event| event["type"].as_str().unwrap_or(""))
        .collect();
    assert!(!types.contains(&"user"), "{types:?}");
    assert!(!types.contains(&"model_call"), "{types:?}");
    assert!(!types.contains(&"idle"), "{types:?}");
}

// ---------------------------------------------------------------------------------------------------------------------
// 6: it does not enter the transcript, the meta or the journal

#[tokio::test]
async fn a_suggestion_never_enters_the_transcript() {
    let client = Scripted::new(vec![text_reply("再试一次")]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");
    let dir = fixture.session_dir();

    assert_eq!(
        json_of(fixture.post(&app, json!({ "turn": turn })).await).await["status"],
        json!("pending")
    );
    assert_eq!(fixture.wait_suggestion().await["status"], json!("ready"));

    let transcript: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("transcript.json")).expect("transcript")).expect("json");
    assert_eq!(
        transcript["items"],
        json!([]),
        "a suggestion is never a transcript item"
    );
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(".state/meta.json")).expect("meta")).expect("json");
    assert_eq!(meta["turn"], json!(0), "no turn was counted");
    assert!(
        meta.get("model_calls").is_none(),
        "a suggestion is not billed into the session: {meta}"
    );
    let journal = std::fs::read_to_string(dir.join("log/journal.jsonl")).expect("journal");
    assert!(!journal.contains("再试一次"), "{journal}");
    assert!(!journal.contains("suggestion"), "{journal}");
}

// ---------------------------------------------------------------------------------------------------------------------
// 7: the next turn retires the previous turn's suggestion

#[tokio::test]
async fn a_finished_turn_invalidates_the_previous_suggestion() {
    let client = Scripted::new(vec![text_reply("第一条"), text_reply("第二条")]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();

    let first = fixture.turn_end("replied");
    assert_eq!(
        json_of(fixture.post(&app, json!({ "turn": first })).await).await["status"],
        json!("pending")
    );
    assert_eq!(fixture.wait_suggestion().await["text"], json!("第一条"));

    let second = fixture.turn_end("replied");
    assert_ne!(first, second, "turn_end mints a new turn id");

    let stale = fixture.post(&app, json!({ "turn": first })).await;
    assert_eq!(
        json_of(stale).await,
        json!({ "turn": first, "status": "stale", "text": "" })
    );
    assert_eq!(client.calls(), 1, "the stale turn is not asked again");

    // A turn that did not reply leaves no suggestion turn at all.
    fixture
        .controller()
        .emit(json!({ "type": "turn_end", "status": "interrupted", "summary": "" }));
    assert_eq!(fixture.controller().state()["suggestion_turn"], Value::Null);
    let refused = fixture.post(&app, json!({ "turn": second })).await;
    assert_eq!(json_of(refused).await["status"], json!("stale"));
    assert_eq!(client.calls(), 1);
}

// ---------------------------------------------------------------------------------------------------------------------
// 8: a failing model is a failed suggestion, not an HTTP error

#[tokio::test]
async fn a_failing_model_is_a_failed_suggestion_and_the_reply_stays_an_answer() {
    let client = Scripted::new(vec![Err(ModelFailure::http(400, "no such model"))]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    let turn = fixture.turn_end("replied");

    let response = fixture.post(&app, json!({ "turn": turn })).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await,
        json!({ "turn": turn, "status": "pending", "text": "" })
    );

    let event = fixture.wait_suggestion().await;
    assert_eq!(event["status"], json!("failed"));
    assert_eq!(event["text"], json!(""));
    assert_eq!(event["turn"], json!(turn));
    // The service's own message must not reach the composer: only the status does.
    assert!(event.get("error").is_none(), "{event}");
    assert!(!event.to_string().contains("no such model"), "{event}");
    assert_eq!(saved_suggestion(&fixture)["status"], json!("failed"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 9: the feature switch

#[tokio::test]
async fn next_question_off_is_disabled_and_never_reaches_the_model() {
    let client = Scripted::new(vec![text_reply("不该被调用")]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();
    // 0.2.1: `next_question` is a global conversation preference; the session value is overlaid by it.
    std::fs::write(
        fixture.root.join("config.json"),
        br#"{"web_theme":"dark","next_question":false}"#,
    )
    .expect("settings");
    let turn = fixture.turn_end("replied");

    let dir = fixture.session_dir();
    write_json(
        &dir.join("config.json"),
        &json!({
            "provider": "openai-responses",
            "model": "gpt-6.1-sol",
            "next_question": false,
            "auth": "none",
        }),
    );
    let response = fixture.post(&app, json!({ "turn": turn })).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await,
        json!({ "turn": turn, "status": "disabled", "text": "" })
    );
    assert_eq!(client.calls(), 0);
    assert!(
        !dir.join(".state/suggestion.json").exists(),
        "a disabled request saves nothing"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 10: the two refusals before the handler

#[tokio::test]
async fn an_unknown_session_is_404_and_no_cookie_is_403() {
    let client = Scripted::new(vec![]);
    let fixture = Fixture::new(Arc::clone(&client));
    fixture.seed();
    let app = fixture.app();

    let unknown = send(
        &app,
        signed_post(
            "/api/sessions/20260101-000000-missing/suggestion",
            &fixture.hub,
            &json!({ "turn": "x" }),
        ),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_of(unknown).await,
        json!({ "error": "No such session.", "code": "error" })
    );

    let text = serde_json::to_string(&json!({ "turn": "x" })).expect("body");
    let unsigned = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/sessions/{SID}/suggestion"))
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request");
    let denied = send(&app, unsigned).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_of(denied).await,
        json!({
            "error": "This request did not come from Freehand's own page.",
            "code": "forbidden",
        })
    );
    assert_eq!(client.calls(), 0);
}
