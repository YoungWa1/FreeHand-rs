//! The 0.2.0 agent-side behaviours, driven through `run_turn` with a scripted [`ModelClient`].
//!
//! * `request_user_input` (`questions.py`): the interactive host's tool. A returning call records
//!   `{"status": "pending", …}`, a waiting call blocks and returns the answers, and a host that did not install one
//!   (or a headless run) still answers `unknown tool request_user_input`.
//! * Persistent reasoning (`agent.supports_persistent`, `latest_deadline`, the `reasoning_deadline` item): the
//!   support gate, the two clock failures, the forced `keep_reasoning`, and the edit that removes the deadline.
#![allow(clippy::await_holding_lock)]

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::questions::Questions;
use freehand_agent::transcript::{py_dumps_indent, save_transcript, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use freehand_providers::jsonpy;
use serde_json::{json, Value};

const T0: f64 = 1_800_000_000.0;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-020-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(path.join(".state")).unwrap();
        // `log/outputs` is where the compaction archive and the bash output files go (`agent.Agent.__init__`
        // creates all three directories).
        std::fs::create_dir_all(path.join("log").join("outputs")).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A scripted model: each `call` pops one reply and records the items it was shown.
struct ScriptedClient {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    seen: Mutex<Vec<Vec<Value>>>,
}

impl ScriptedClient {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn request(&self, index: usize) -> Vec<Value> {
        self.seen.lock().unwrap()[index].clone()
    }
}

impl ModelClient for ScriptedClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.seen.lock().unwrap().push(items.to_vec());
        let next = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("the model script ran out of replies");
        Box::pin(async move { next })
    }
}

fn usage() -> Value {
    json!({"input_tokens": 10, "output_tokens": 2})
}

fn text_reply(text: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn calls_reply(calls: Vec<Value>) -> ModelReply {
    ModelReply {
        items: calls,
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn user(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    })
}

fn base_meta() -> Value {
    json!({
        "turn": 0,
        "model_calls": 0,
        "input_tokens": 0,
        "cached_tokens": 0,
        "cache_write_tokens": 0,
        "output_tokens": 0,
        "reasoning_tokens": 0,
        "cost_usd": 0.0,
        "last_context_tokens": 0,
        "throttle_waits": 0,
        "tool_calls": 0,
        "bash_calls": 0,
        "patches": 0,
        "images": 0,
        "restarts": 0,
        "crashes": 0,
        "transcript_edits": 0,
        "config_reloads": 0,
        "prompt_reloads": 0,
        "cost_known": true,
        "t0": T0,
        "status": "running",
    })
}

fn base_cfg(dir: &Path) -> Value {
    json!({
        "model": "fake-model",
        "provider": "openai-responses",
        "workdir": dir.join("work").display().to_string(),
        "bash_timeout_s": 20,
        "status_line": true,
        "max_turns": 1000,
        "keep_reasoning_items": true,
        "pricing_per_token": {"input": 1e-5, "cached_input": 1e-6, "output": 5e-5},
    })
}

/// Save an initial transcript so `last_good` exists and `saved_len` starts where the runtime expects it.
fn init(tag: &str, items: Vec<Value>) -> (TempDir, TranscriptStore, Value, Value) {
    let dir = TempDir::new(tag);
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items,
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let cfg = base_cfg(dir.path());
    (dir, store, meta, cfg)
}

fn journal(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn tool_result_text(items: &[Value], call_id: &str) -> String {
    items
        .iter()
        .find(|item| item["type"] == "function_call_output" && item["call_id"] == call_id)
        .and_then(|item| item["output"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("no tool result for {call_id}: {items:?}"))
}

// ---------------------------------------------------------------------------------------------------------------------
// `request_user_input`

/// A `Questions` whose `send` collects the `Reply to <id>:` messages instead of delivering them.
fn questions() -> (Arc<Questions>, Arc<Mutex<Vec<String>>>) {
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&sent);
    let questions = Arc::new(Questions::new(
        || {},
        move |text| {
            sink.lock().unwrap().push(text.to_string());
            Ok(())
        },
    ));
    (questions, sent)
}

fn question_call(call_id: &str, args: Value) -> Value {
    json!({
        "type": "function_call",
        "call_id": call_id,
        "name": "request_user_input",
        "arguments": jsonpy::dumps(&args),
    })
}

#[tokio::test]
async fn a_returning_question_call_is_recorded_as_pending_and_answered_by_a_user_message() {
    let (dir, mut store, mut meta, cfg) = init("question-pending", vec![user("task")]);
    let (questions, sent) = questions();
    let args = json!({"questions": [{"title": "Which branch?", "options": ["main", "release"]}]});
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![question_call("q1", args)])),
        Ok(text_reply("continuing while you decide")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.user_input = Some(Arc::clone(&questions));
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2, "the model kept working while the person decides");
    let result = tool_result_text(&store.items, "q1");
    let parsed: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed["status"], "pending", "{result}");
    let key = parsed["request_id"].as_str().unwrap().to_string();
    assert_eq!(key.len(), 12);

    // The journal records the tool result, which is what a replay of the session shows.
    let recorded: Vec<Value> = journal(dir.path())
        .into_iter()
        .filter(|record| record["kind"] == "tool_result")
        .collect();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["tool"], "request_user_input");
    assert_eq!(recorded[0]["result"].as_str(), Some(result.as_str()));

    // The host sees the open question, and answering it becomes a user message.
    assert_eq!(questions.snapshot().len(), 1);
    questions.answer(&key, Some(&["release".to_string()])).unwrap();
    assert_eq!(
        sent.lock().unwrap().as_slice(),
        [format!("Reply to {key}:\nWhich branch?\nrelease")]
    );
    assert!(questions.snapshot().is_empty());
}

#[tokio::test]
async fn a_waiting_question_call_returns_the_answers_before_the_turn_goes_on() {
    let (dir, mut store, mut meta, cfg) = init("question-wait", vec![user("task")]);
    let (questions, sent) = questions();
    let args = json!({"wait": true, "questions": [{"title": "Ship it?"}]});
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![question_call("q1", args)])),
        Ok(text_reply("shipped")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    // The answer comes from the "interface" while the tool call is blocked.
    let answering = Arc::clone(&questions);
    let answerer = std::thread::spawn(move || loop {
        if let Some(request) = answering.snapshot().first() {
            let key = request["id"].as_str().unwrap().to_string();
            answering.answer(&key, Some(&["yes".to_string()])).unwrap();
            return key;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    });

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.user_input = Some(Arc::clone(&questions));
        run_turn(&mut ctx).await.unwrap()
    };
    let key = answerer.join().unwrap();

    assert_eq!(end, TurnEnd::Replied);
    let result = tool_result_text(&store.items, "q1");
    let parsed: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed["status"], "answered", "{result}");
    assert_eq!(parsed["request_id"], key.as_str());
    assert_eq!(parsed["answers"], json!([{"question": "Ship it?", "answer": "yes"}]));
    assert!(
        sent.lock().unwrap().is_empty(),
        "a waiting answer is the tool result, so no user message is sent"
    );
    // The next request carries the answer as the call's result.
    assert_eq!(tool_result_text(&client.request(1), "q1"), result);
}

#[tokio::test]
async fn the_question_tool_is_unknown_without_an_interactive_host() {
    let args = json!({"questions": [{"title": "Which branch?"}]});
    let clock = || T0 + 90.0;

    // No host installed: a headless run, a fixture, an ACP client.
    let (dir, mut store, mut meta, cfg) = init("question-none", vec![user("task")]);
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![question_call("q1", args.clone())])),
        Ok(text_reply("no host")),
    ]);
    let mut notes = Vec::new();
    {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap();
    }
    assert_eq!(tool_result_text(&store.items, "q1"), "unknown tool request_user_input");

    // A host installed, but the run is headless: the tool stays off (`interactive and self.user_input is not None`).
    let (dir, mut store, mut meta, cfg) = init("question-headless", vec![user("task")]);
    let (installed, _sent) = questions();
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![question_call("q1", args)])),
        Ok(text_reply("headless")),
    ]);
    let mut notes = Vec::new();
    {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.user_input = Some(installed);
        ctx.io.interactive = false;
        run_turn(&mut ctx).await.unwrap();
    }
    assert_eq!(tool_result_text(&store.items, "q1"), "unknown tool request_user_input");

    // An invalid call is the model's to see, exactly like any other tool that raises.
    let (dir, mut store, mut meta, cfg) = init("question-invalid", vec![user("task")]);
    let (questions, _sent) = questions();
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![question_call("q1", json!({"questions": []}))])),
        Ok(text_reply("fixed")),
    ]);
    let mut notes = Vec::new();
    {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.user_input = Some(Arc::clone(&questions));
        run_turn(&mut ctx).await.unwrap();
    }
    assert_eq!(
        tool_result_text(&store.items, "q1"),
        "request_user_input: the tool call failed (ValueError: provide one to three questions)"
    );
    assert!(questions.snapshot().is_empty(), "nothing was queued");
}

// ---------------------------------------------------------------------------------------------------------------------
// persistent reasoning, the agent side

/// The 0.2.0 Persistent config: a supported model on OpenAI's own Responses endpoint with an API key.
fn persistent_cfg() -> Value {
    json!({
        "model": freehand_agent::agent::PERSISTENT_MODELS[0],
        "provider": "openai-responses",
        "reasoning_effort": "persistent",
        "api_key_env": "OPENAI_API_KEY",
        "status_line": true,
        "max_turns": 1000,
        "pricing_per_token": {"input": 1e-5, "cached_input": 1e-6, "output": 5e-5},
    })
}

fn with_persistent(mut cfg: Value) -> Value {
    for (key, value) in persistent_cfg().as_object().unwrap() {
        cfg[key] = value.clone();
    }
    cfg
}

fn deadline_item(deadline: &str) -> Value {
    json!({"type": "reasoning_deadline", "deadline": deadline})
}

#[test]
fn supports_persistent_needs_the_model_the_endpoint_and_an_api_key() {
    use freehand_agent::agent::supports_persistent;
    // The plain supported case: `auth` is `auto` and, with no ChatGPT sign-in in the test home, no plan signs it.
    assert!(supports_persistent(&persistent_cfg()));
    let mut cfg = persistent_cfg();
    cfg["model"] = json!("gpt-4o");
    assert!(!supports_persistent(&cfg), "another model");
    let mut cfg = persistent_cfg();
    cfg["provider"] = json!("anthropic");
    assert!(!supports_persistent(&cfg), "another provider");
    let mut cfg = persistent_cfg();
    cfg["gateway"] = json!({"api_base": "https://gateway.test/v1"});
    assert!(!supports_persistent(&cfg), "a gateway");
    let mut cfg = persistent_cfg();
    cfg["api_base"] = json!("https://gateway.test/v1");
    assert!(!supports_persistent(&cfg), "another base address");
    let mut cfg = persistent_cfg();
    cfg["auth"] = json!("chatgpt");
    assert!(!supports_persistent(&cfg), "the ChatGPT plan sign-in");
    // A trailing slash is not a different endpoint.
    let mut cfg = persistent_cfg();
    cfg["api_base"] = json!("https://api.openai.com/v1/");
    assert!(supports_persistent(&cfg));
}

#[test]
fn latest_deadline_is_the_newest_item_that_carries_one() {
    use freehand_agent::agent::latest_deadline;
    assert_eq!(latest_deadline(&[user("no deadline here")]), None);
    let items = vec![
        deadline_item("2027-01-01T00:00:00Z"),
        user("between"),
        json!({"type": "reasoning_deadline"}),
        deadline_item("2027-01-02T00:00:00Z"),
    ];
    assert_eq!(
        latest_deadline(&items),
        Some(deadline_item("2027-01-02T00:00:00Z")),
        "a later deadline wins, and an item without one is skipped"
    );
    // `it.get("deadline")` must be truthy: an empty string is not a deadline.
    assert_eq!(latest_deadline(&[deadline_item("")]), None);
}

#[tokio::test]
async fn persistent_where_it_cannot_work_fails_before_any_request() {
    let (dir, mut store, mut meta, mut cfg) = init("persistent-unsupported", vec![user("task")]);
    cfg["reasoning_effort"] = json!("persistent");
    // The test config's model is not a Persistent model.
    let client = ScriptedClient::new(vec![Ok(text_reply("never sent"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    let failure = result.expect_err("an unsupported connection cannot run persistent");
    assert_eq!(failure.message, freehand_agent::agent::PERSISTENT_UNAVAILABLE);
    assert_eq!(client.calls(), 0, "no request is built or retried");
}

#[tokio::test]
async fn an_expired_persistent_deadline_ends_the_turn_with_its_own_sentence() {
    let (dir, mut store, mut meta, cfg) = init("persistent-deadline", vec![user("task")]);
    let cfg = with_persistent(cfg);
    let body = "{\"error\":{\"code\":\"reasoning_deadline_exceeded\",\"message\":\"deadline exceeded\"}}";
    // The provider layer's `ModelFailure::from_model_error` carries the service's code; a plain `http` failure does
    // not, so the code is set here the way a real reply sets it.
    let mut failure = ModelFailure::http(400, body);
    failure.code = Some("reasoning_deadline_exceeded".to_string());
    let client = ScriptedClient::new(vec![Err(failure)]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    let failure = result.expect_err("an expired clock is final");
    assert_eq!(failure.message, freehand_agent::agent::DEADLINE_EXPIRED);
    assert_eq!(client.calls(), 1, "no recovery branch runs for an expired clock");
}

#[tokio::test]
async fn a_persistent_rejection_names_itself_instead_of_being_rolled_back() {
    let (dir, mut store, mut meta, cfg) = init("persistent-reject", vec![user("task")]);
    let cfg = with_persistent(cfg);
    // A 400 that mentions the clock would otherwise look like a rejected transcript edit.
    let body = "{\"error\":{\"message\":\"the persistent clock is not available for this organization\"}}";
    let client = ScriptedClient::new(vec![Err(ModelFailure::http(400, body))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    let failure = result.expect_err("a persistent rejection is reported, not repaired");
    assert!(
        failure.message.starts_with("Persistent reasoning was rejected: "),
        "{}",
        failure.message
    );
    assert!(failure.message.contains("persistent clock"), "{}", failure.message);
    assert_eq!(client.calls(), 1);
}

#[tokio::test]
async fn a_persistent_session_keeps_its_reasoning_items_and_needs_a_deadline() {
    let (dir, mut store, mut meta, cfg) = init("persistent-keep", vec![user("task")]);
    let mut cfg = with_persistent(cfg);
    // `keep_reasoning_items: false` would drop the reasoning item; `persistent` forces it to stay.
    cfg["keep_reasoning_items"] = json!(false);
    let reply = ModelReply {
        items: vec![
            json!({"type": "reasoning", "id": "rs1", "encrypted_content": "opaque"}),
            deadline_item("2027-01-02T00:00:00Z"),
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi"}]}),
        ],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    };
    let client = ScriptedClient::new(vec![Ok(reply)]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };
    assert_eq!(end, TurnEnd::Replied);
    assert!(
        store.items.iter().any(|item| item["type"] == "reasoning"),
        "the encrypted reasoning is the persistent conversation: {:?}",
        store.items
    );
    assert!(store.items.iter().any(|item| item["type"] == "reasoning_deadline"));

    // A reply that returns no deadline at all cannot continue.
    let (dir, mut store, mut meta, cfg) = init("persistent-none", vec![user("task")]);
    let cfg = with_persistent(cfg);
    let client = ScriptedClient::new(vec![Ok(text_reply("no clock"))]);
    let mut notes = Vec::new();
    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    let failure = result.expect_err("a persistent session without a deadline is not a conversation");
    assert_eq!(
        failure.message,
        "No Persistent deadline returned. Check whether this connection supports it."
    );
}

#[tokio::test]
async fn a_headless_persistent_run_refuses_an_edit_that_changes_its_deadline() {
    let (dir, mut store, mut meta, cfg) = init(
        "persistent-edit",
        vec![user("task"), deadline_item("2027-01-03T00:00:00Z")],
    );
    let cfg = with_persistent(cfg);
    // The person deletes the deadline item from the file between turns.
    std::fs::write(
        dir.path().join("transcript.json"),
        py_dumps_indent(&json!({"items": [user("task")]})),
    )
    .unwrap();
    let client = ScriptedClient::new(vec![Ok(text_reply("never sent"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.interactive = false;
        run_turn(&mut ctx).await
    };
    let failure = result.expect_err("the Persistent deadline cannot be edited away");
    assert_eq!(
        failure.message,
        "The edited transcript changed the Persistent deadline. Restore it to continue."
    );
    assert_eq!(client.calls(), 0, "the request is never sent");
}

// ---------------------------------------------------------------------------------------------------------------------
// 0.2.0: an append-only image edit follows the turn's output, and a rejected edit keeps what the turn produced

/// A scripted model that also rewrites `transcript.json` before its first answer — the person editing the file, or
/// the model's own bash call doing it, without needing a shell in the test.
struct EditingClient {
    inner: ScriptedClient,
    path: PathBuf,
    write: String,
}

impl ModelClient for EditingClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        if self.inner.calls() == 0 {
            std::fs::write(&self.path, &self.write).unwrap();
        }
        self.inner.call(items, cfg)
    }
}

/// A `bash` call whose arguments are not JSON: it becomes a tool result without starting a shell.
fn broken_bash_call(call_id: &str) -> Value {
    json!({"type": "function_call", "call_id": call_id, "name": "bash", "arguments": "not json"})
}

fn item_text_of(item: &Value) -> String {
    item["content"][0]["text"].as_str().unwrap_or("").to_string()
}

#[tokio::test]
async fn an_append_only_image_edit_follows_the_turn_s_output() {
    let (dir, mut store, mut meta, cfg) = init("append-view", vec![user("task")]);
    let image = json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_image", "image_url": "data:image/png;base64,AAAA"}],
    });
    // The file holds the saved history plus one image message the model "viewed".
    let edited = py_dumps_indent(&json!({"items": [user("task"), image]}));
    let client = EditingClient {
        inner: ScriptedClient::new(vec![
            Ok(calls_reply(vec![broken_bash_call("c1")])),
            Ok(text_reply("saw it")),
        ]),
        path: dir.path().join("transcript.json"),
        write: edited,
    };
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    // 0.2.0: `self.items = self.items + extra`. The image lands *after* this turn's output, so the prefix the
    // model's reasoning was generated for is unchanged.
    let image_index = store
        .items
        .iter()
        .position(|item| item["content"][0]["type"] == "input_image")
        .unwrap_or_else(|| panic!("the viewed image is in the transcript: {:?}", store.items));
    let call_index = store
        .items
        .iter()
        .position(|item| item["type"] == "function_call" && item["call_id"] == "c1")
        .expect("the turn's call is in the transcript");
    assert!(
        image_index > call_index,
        "an append-only image edit must follow the current turn: {:?}",
        store.items
    );
    assert_eq!(item_text_of(&store.items[0]), "task");
    // The note names the edit without the "appended after them" clause: nothing was appended after the edit.
    let loaded = store
        .items
        .iter()
        .map(item_text_of)
        .find(|text| text.contains("loaded your edited transcript.json"))
        .unwrap_or_else(|| panic!("the edit note was flushed: {:?}", store.items));
    assert!(loaded.contains("(1 -> 2 items)"), "the edit note: {loaded}");
    assert!(
        !loaded.contains("items of the current turn were appended"),
        "an append-only edit has no tail after it: {loaded}"
    );
    // The next request carries the same order: the image still follows the call it was appended after.
    let next = client.inner.request(1);
    let next_image = next
        .iter()
        .position(|item| item["content"][0]["type"] == "input_image")
        .expect("the image is in the next request");
    let next_call = next
        .iter()
        .position(|item| item["type"] == "function_call" && item["call_id"] == "c1")
        .expect("the call is in the next request");
    assert!(next_image > next_call, "{next:?}");
}

#[tokio::test]
async fn a_rejected_edit_keeps_the_message_the_person_sent() {
    let (dir, mut store, mut meta, cfg) = init("edit-tail", vec![user("task")]);
    // The person edited the file (so the edit is pending) and then typed a message: the message joins the tail a
    // rejection puts back instead of being thrown away with the edit.
    let typed = user("what the person typed");
    store.items = vec![
        user("task"),
        json!({"type": "function_call_output", "call_id": "orphan", "output": "invalid edit"}),
        typed.clone(),
    ];
    store.edited_pending = true;
    meta["transcript_edit_tail"] = json!([typed]);

    let body = "{\"error\":{\"message\":\"No matching tool call for orphan\"}}";
    let client = ScriptedClient::new(vec![Err(ModelFailure::http(400, body)), Ok(text_reply("recovered"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert!(
        !store.items.iter().any(|item| item["call_id"] == "orphan"),
        "the rejected edit is gone: {:?}",
        store.items
    );
    assert_eq!(
        item_text_of(&store.items[1]),
        "what the person typed",
        "the restored transcript keeps the tail: {:?}",
        store.items
    );
    assert!(meta.get("transcript_edit_tail").is_none(), "the tail is spent");
}

// ---------------------------------------------------------------------------------------------------------------------
// 0.2.0: `withdraw_pending`, the question tool's surface on the agent, and `cut_items`

fn agent_in(tag: &str, prompt: &str) -> (TempDir, freehand_agent::agent::Agent) {
    let dir = TempDir::new(tag);
    std::fs::write(dir.path().join("prompt.md"), prompt).unwrap();
    let cfg = base_cfg(dir.path());
    let agent = freehand_agent::agent::Agent::open(dir.path(), cfg).unwrap();
    (dir, agent)
}

#[test]
fn withdraw_pending_hands_back_the_images_of_the_message_it_took_back() {
    let (_dir, agent) = agent_in("withdraw", "Tool: bash.");
    let images = vec![json!({"type": "input_image", "image_url": "data:image/png;base64,AAAA"})];
    agent.queue_message("first");
    agent.queue_message_with_images("second", images.clone());
    assert_eq!(
        agent.withdraw_pending("second"),
        Some(images),
        "the image parts come back with the message"
    );
    assert_eq!(agent.withdraw_pending("second"), None, "only once");
    assert_eq!(agent.withdraw_pending("first"), Some(Vec::new()), "text only");
    assert!(!agent.unqueue("first"), "`unqueue` is `withdraw_pending(..).is_some()`");
}

#[test]
fn installing_the_question_tool_renames_it_in_the_prompt_and_adds_its_schema() {
    let (_dir, mut agent) = agent_in("install", "Tool: bash. Use it carefully.\nTool: bash. Again.");
    assert!(
        !agent.cfg["prompt"].as_str().unwrap().contains("request_user_input"),
        "the template is untouched until a host installs questions"
    );

    let (questions, _sent) = questions();
    agent.install_user_input(questions);
    let prompt = agent.cfg["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("Tools: bash, request_user_input. Use it carefully."),
        "the first `Tool: bash.` is rewritten: {prompt}"
    );
    assert!(
        prompt.ends_with("Tool: bash. Again."),
        "only the first occurrence is rewritten (`replace(…, 1)`): {prompt}"
    );
    let tools = agent.cfg["tools"].as_array().unwrap();
    assert_eq!(
        tools.iter().filter(|tool| tool["name"] == "request_user_input").count(),
        1,
        "the schema is appended once: {tools:?}"
    );

    // A headless run turns the tool off again: the prompt is re-read and the session goes back to bash alone.
    agent.interactive = false;
    agent.reload_prompt();
    let prompt = agent.cfg["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("Tool: bash. Use it carefully."), "{prompt}");
    assert!(agent.cfg["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["name"] != "request_user_input"));
}

#[test]
fn cut_items_drops_the_same_items_from_the_edit_tail() {
    let (_dir, mut agent) = agent_in("cut", "Tool: bash.");
    let first = user("first");
    let second = user("second");
    agent.store.items = vec![user("task"), first.clone(), second.clone()];
    agent.store.edited_pending = true;
    agent.meta["transcript_edit_tail"] = json!([first.clone(), second.clone()]);
    agent.cut_items(2);
    assert_eq!(agent.store.items.len(), 2);
    assert_eq!(
        agent.meta["transcript_edit_tail"],
        json!([first]),
        "a rollback must not bring back an item the person cut"
    );
    agent.cut_items(1);
    assert_eq!(agent.meta.get("transcript_edit_tail"), None);
    assert_eq!(agent.store.items.len(), 1);
}

// ---------------------------------------------------------------------------------------------------------------------
// 0.2.0 compaction: the Persistent deadline survives a summary, and a rejected summary is not paid for twice

fn compacting_cfg(dir: &Path) -> Value {
    let mut cfg = with_persistent(base_cfg(dir));
    cfg["compaction"] = json!({
        "enabled": true,
        "threshold_tokens": 100,
        "reserve_tokens": 0,
        "keep_recent_tokens": 0,
    });
    cfg["context_window"] = json!(200_000);
    cfg
}

/// A transcript whose big first turn is compactable: the deadline lives in the part a summary replaces.
fn compactable_items() -> Vec<Value> {
    vec![
        user(&"x".repeat(4000)),
        deadline_item("2027-01-04T00:00:00Z"),
        json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "a"}]}),
        user("next"),
        json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "b"}]}),
    ]
}

/// A reply a Persistent session can continue on: the service hands out a clock with every response.
fn persistent_text_reply(text: &str) -> ModelReply {
    let mut reply = text_reply(text);
    reply.items.push(deadline_item("2027-01-05T00:00:00Z"));
    reply
}

/// The index of the summary item (`[compaction] …`), if the transcript has one.
fn summary_index(items: &[Value]) -> Option<usize> {
    items
        .iter()
        .position(|item| item_text_of(item).contains(freehand_agent::compaction::PREFIX.trim()))
}

#[tokio::test]
async fn a_compaction_puts_the_persistent_deadline_back_after_the_summary() {
    let (dir, mut store, mut meta, _) = init("compact-deadline", compactable_items());
    let cfg = compacting_cfg(dir.path());
    // One summary request per part (the history, and the early messages of the current task when they split).
    let client = ScriptedClient::new(vec![
        Ok(text_reply("the summary")),
        Ok(text_reply("the early summary")),
        Ok(persistent_text_reply("ok")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert!(
        client.calls() >= 2,
        "at least one summary request, then the real one: {} journal={:?}",
        client.calls(),
        journal(dir.path())
            .iter()
            .map(|record| record["kind"].clone())
            .collect::<Vec<_>>()
    );
    let at = summary_index(&store.items).unwrap_or_else(|| {
        panic!(
            "the summary is in the transcript: {:?}",
            journal(dir.path())
                .into_iter()
                .filter(|record| record["kind"] != "status")
                .collect::<Vec<_>>()
        )
    });
    assert_eq!(
        store.items[at + 1]["type"],
        "reasoning_deadline",
        "the deadline the summary replaced is put back right after it: {:?}",
        store.items
    );
    assert_eq!(store.items[at + 1]["deadline"], "2027-01-04T00:00:00Z");
    assert!(
        store
            .items
            .iter()
            .filter(|item| item["type"] == "reasoning_deadline")
            .count()
            >= 1,
        "the transcript still carries a clock: {:?}",
        store.items
    );
}

#[tokio::test]
async fn a_rejected_compaction_is_not_paid_for_twice() {
    let (dir, mut store, mut meta, _) = init("compact-rejected", compactable_items());
    let cfg = compacting_cfg(dir.path());
    let body = "{\"error\":{\"message\":\"bad compacted transcript\"}}";
    let client = ScriptedClient::new(vec![
        Ok(text_reply("the summary")),
        Ok(text_reply("the early summary")),
        Err(ModelFailure::http(400, body)),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    let failure = result.expect_err("the service rejected the compacted conversation");
    assert!(
        failure
            .message
            .starts_with("The service rejected the compacted conversation."),
        "{}",
        failure.message
    );
    let paid = client.calls();
    assert!(paid >= 2, "the summary requests plus the rejected real one");
    assert_eq!(
        item_text_of(&store.items[0]),
        "x".repeat(4000),
        "the original history is back"
    );
    assert!(
        meta["rejected_compaction"].is_string(),
        "the paid summary request is remembered: {meta}"
    );

    // The next run must not pay for the same summary again: no summary request at all.
    let client = ScriptedClient::new(vec![Ok(persistent_text_reply("ok"))]);
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };
    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 1, "no second summary request");
    assert_eq!(
        item_text_of(&client.request(0)[0]),
        "x".repeat(4000),
        "the real request goes out with the restored history"
    );
    assert!(
        meta.get("rejected_compaction").is_none(),
        "an accepted request clears the marker: {meta}"
    );
}
