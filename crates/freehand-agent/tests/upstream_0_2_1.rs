//! The 0.2.1 agent-side behaviours:
//!
//! * `Resume` retries a failed model call without adding a passive user message; a stale retry is refused.
//! * `headless_checkpoint` wraps headless turns (task.md first run and non-interactive submit) and never a resumed
//!   start or an interactive submit.
//! * a plain HTTP 413 is reported with the new attachments sentence and never triggers compaction or recovery.
//! * `input_transformations` is journaled and prunes the removed reasoning from the transcript while keeping the
//!   response's own items.
//! * `request_user_input: false` removes the question tool from prompt and tool list and answers its calls as
//!   unknown.
//! * `questions.py` 0.2.1: request ids, append, drafts, watched windows, finish_turn, reopen, pending_id/answered.
#![allow(clippy::await_holding_lock)]

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::failure_text::failure_text;
use freehand_agent::questions::{answered, decorate, pending_id, receipt, validate, QuestionError, Questions};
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
        let path = std::env::temp_dir().join(format!("freehand-021-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(path.join(".state")).unwrap();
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

fn base_cfg(dir: &Path) -> Value {
    json!({
        "model": "fake-model",
        "provider": "openai-responses",
        "workdir": dir.join("work").display().to_string(),
        "bash_timeout_s": 20,
        "status_line": false,
        "max_turns": 1000,
        "keep_reasoning_items": true,
        "pricing_per_token": {"input": 1e-5, "cached_input": 1e-6, "output": 5e-5},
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

fn journal(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn bad_request() -> ModelFailure {
    ModelFailure {
        message: "HTTP 400: invalid_request_error".to_string(),
        status: 400,
        body: "invalid_request_error: bad request".to_string(),
        code: Some("invalid_request_error".to_string()),
        layer: "request".to_string(),
        retry_after: None,
        retried_s: 0.0,
    }
}

fn user_texts(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.get("role").and_then(Value::as_str) == Some("user"))
        .map(|item| {
            item["content"]
                .as_array()
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default()
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// Agent::submit_resume / can_resume

#[tokio::test]
async fn resume_after_restart_retries_without_adding_another_user_message() {
    let dir = TempDir::new("resume");
    let client = Arc::new(ScriptedClient::new(vec![
        Err(bad_request()),
        Ok(text_reply("Recovered.")),
    ]));
    let mut agent = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    agent.set_client(client.clone());
    agent.queue_message("include the report");
    agent.submit("check this").unwrap();
    let outcome = agent.run_interactive(Arc::clone(&client) as Arc<dyn ModelClient>).await;
    assert_eq!(outcome, RunOutcome::Error);
    let summary = agent.last_summary.clone();
    agent.settle_interactive(&outcome, &summary).unwrap();
    assert_eq!(agent.meta["status"], "error");
    assert_eq!(agent.meta["turn"], 1, "the failed call advanced the turn");
    drop(agent);

    let observed = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let sink = Arc::clone(&observed);
    let mut reopened = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    reopened.set_client(client.clone());
    reopened.observer = Some(Arc::new(move |kind: &str, data: Value| {
        sink.lock().unwrap().push((kind.to_string(), data));
    }));
    assert!(reopened.can_resume(1), "draft-free failed call at turn 1 is resumable");
    assert!(!reopened.can_resume(2), "another turn is not");

    reopened.submit_resume(1).unwrap();
    let resume_event = journal(dir.path())
        .into_iter()
        .find(|record| record["kind"] == "turn_resume")
        .expect("submit_resume journals turn_resume");
    assert_eq!(
        resume_event["turn"], 1,
        "turn_resume carries the failed turn: {resume_event}"
    );
    assert_eq!(
        observed.lock().unwrap().as_slice(),
        &[("turn_resume".to_string(), json!({}))]
    );

    let outcome = reopened
        .run_interactive(Arc::clone(&client) as Arc<dyn ModelClient>)
        .await;
    assert_eq!(outcome, RunOutcome::Replied);
    assert_eq!(reopened.last_summary, "Recovered.");
    let summary = reopened.last_summary.clone();
    reopened.settle_interactive(&outcome, &summary).unwrap();
    assert_eq!(reopened.meta["status"], "idle");

    // The failed request and the recovered one both carried the two delivered messages once, in order, and the
    // resume did not append a third user message.
    for index in 0..2 {
        assert_eq!(
            user_texts(&client.request(index)),
            vec!["check this".to_string(), "include the report".to_string()],
            "request {index}"
        );
    }
    assert_eq!(client.calls(), 2);

    // A stale retry is refused without touching the newer outcome or the transcript.
    let items_before = reopened.store.items.clone();
    let error = reopened.submit_resume(1).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("no longer current"), "{error}");
    assert_eq!(reopened.store.items, items_before);
    assert_eq!(reopened.meta["status"], "idle");
    assert_eq!(
        journal(dir.path())
            .into_iter()
            .filter(|record| record["kind"] == "turn_resume")
            .count(),
        1,
        "a stale resume leaves no journal event"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// headless_checkpoint

struct EndGuard(Arc<Mutex<Vec<String>>>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("end".to_string());
    }
}

fn checkpoint_hook(events: Arc<Mutex<Vec<String>>>) -> freehand_agent::agent::HeadlessCheckpoint {
    Arc::new(move |text: &str, at: usize| {
        events.lock().unwrap().push(format!("start:{text}:{at}"));
        Box::new(EndGuard(Arc::clone(&events))) as Box<dyn std::any::Any + Send>
    })
}

#[tokio::test]
async fn headless_checkpoint_wraps_a_first_run_but_not_a_resumed_start() {
    let dir = TempDir::new("checkpoint-start");
    std::fs::write(dir.path().join("task.md"), "first task").unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("done"))]));
    let mut agent = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    agent.headless = true;
    agent.headless_checkpoint = Some(checkpoint_hook(Arc::clone(&events)));
    let outcome = agent.run(Arc::clone(&client) as Arc<dyn ModelClient>).await;
    assert_eq!(outcome, RunOutcome::Done);
    let summary = agent.last_summary.clone();
    agent.finish(&outcome, &summary).unwrap();
    assert_eq!(events.lock().unwrap().as_slice(), ["start:first task:0", "end"]);
    let records = journal(dir.path());
    let first_kind = records[0]["kind"].as_str().unwrap();
    assert_eq!(first_kind, "user");
    assert_eq!(records[0]["text"], "first task");
    assert_eq!(records[0]["turn"], 0);
    drop(agent);

    // Reopening marks the session resumed: no task.md read, no new user event, no checkpoint.
    events.lock().unwrap().clear();
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("second"))]));
    let mut resumed = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    assert!(resumed.resumed);
    resumed.headless = true;
    resumed.headless_checkpoint = Some(checkpoint_hook(Arc::clone(&events)));
    let outcome = resumed.run(Arc::clone(&client) as Arc<dyn ModelClient>).await;
    assert_eq!(outcome, RunOutcome::Done);
    assert!(events.lock().unwrap().is_empty(), "a resumed start takes no checkpoint");
    assert_eq!(
        journal(dir.path())
            .into_iter()
            .filter(|record| record["kind"] == "user")
            .count(),
        1,
        "a resumed start appends no user journal event"
    );
}

#[tokio::test]
async fn headless_checkpoint_wraps_a_non_interactive_submit_with_its_before_count() {
    let dir = TempDir::new("checkpoint-submit");
    std::fs::write(dir.path().join("task.md"), "seed").unwrap();
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("seeded"))]));
    let mut agent = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    agent.headless = true;
    let outcome = agent.run(Arc::clone(&client) as Arc<dyn ModelClient>).await;
    assert_eq!(outcome, RunOutcome::Done);
    let summary = agent.last_summary.clone();
    agent.finish(&outcome, &summary).unwrap();
    let before = TranscriptStore::load_with_meta(dir.path(), &mut json!({})).items.len();
    drop(agent);

    // A headless follow-up: `submit` captures `(text, len(items) before)` and the turn wraps with it.
    let events = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("followed"))]));
    let mut reopened = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    assert!(reopened.resumed);
    reopened.headless = true;
    reopened.set_client(client.clone());
    reopened.headless_checkpoint = Some(checkpoint_hook(Arc::clone(&events)));
    reopened.submit("follow up").unwrap();
    assert!(
        events.lock().unwrap().is_empty(),
        "submit itself does not enter the checkpoint"
    );
    let outcome = reopened
        .run_interactive(Arc::clone(&client) as Arc<dyn ModelClient>)
        .await;
    assert_eq!(outcome, RunOutcome::Replied);
    assert_eq!(
        *events.lock().unwrap(),
        vec![format!("start:follow up:{before}"), "end".to_string()]
    );
    let summary = reopened.last_summary.clone();
    reopened.settle_interactive(&outcome, &summary).unwrap();
    drop(reopened);

    // An interactive submit takes no checkpoint even on a headless-capable port.
    events.lock().unwrap().clear();
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("chat"))]));
    let mut interactive = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
    interactive.headless = false;
    interactive.set_client(client.clone());
    interactive.headless_checkpoint = Some(checkpoint_hook(Arc::clone(&events)));
    interactive.submit("chat").unwrap();
    let outcome = interactive
        .run_interactive(Arc::clone(&client) as Arc<dyn ModelClient>)
        .await;
    assert_eq!(outcome, RunOutcome::Replied);
    assert!(
        events.lock().unwrap().is_empty(),
        "an interactive submit takes no checkpoint"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// HTTP 413 and input_transformations

fn init_turn(tag: &str, items: Vec<Value>) -> (TempDir, TranscriptStore, Value, Value) {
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

#[tokio::test]
async fn a_plain_413_is_reported_with_the_attachment_hint_and_no_repair() {
    let (dir, mut store, mut meta, cfg) = init_turn("413", vec![user("task")]);
    let original = store.items.clone();
    let mut failure = ModelFailure::new("HTTP 413: Request Entity Too Large");
    failure.status = 413;
    failure.body = "Request Entity Too Large".to_string();
    failure.layer = "request".to_string();
    let client = ScriptedClient::new(vec![Err(failure.clone())]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        run_turn(&mut ctx).await
    };
    let error = end.expect_err("a plain 413 is a terminal error");
    assert_eq!(error.status, 413);
    assert_eq!(client.calls(), 1, "a 413 is never retried or compacted");
    assert_eq!(store.items, original, "no image or reasoning was stripped");
    let journal = journal(dir.path());
    assert!(!journal.iter().any(|record| record["kind"] == "compaction_failed"));
    assert!(!journal.iter().any(|record| record["kind"] == "compaction"));
    let text = failure_text(&failure, &cfg, "openai-responses", None, "/login");
    assert!(text.contains("HTTP 413"), "{text}");
    assert!(text.contains("Request Entity Too Large"), "{text}");
    assert!(text.contains("Earlier images count toward the size limit"), "{text}");
    assert!(
        text.contains("Try fewer or smaller attachments, or start a new conversation."),
        "{text}"
    );
}

struct TransformClient {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    pruned: Mutex<Vec<(Vec<Value>, Vec<String>)>>,
    seen: Mutex<Vec<Vec<Value>>>,
}

impl TransformClient {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            pruned: Mutex::new(Vec::new()),
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl ModelClient for TransformClient {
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

    fn prune_transformations(&self, items: &mut Vec<Value>, entries: &[Value], keep_ids: &[String]) -> usize {
        self.pruned.lock().unwrap().push((entries.to_vec(), keep_ids.to_vec()));
        freehand_providers::cleanup::prune_transformations(items, entries, keep_ids)
    }
}

#[tokio::test]
async fn input_transformations_are_journaled_and_prune_old_reasoning_but_keep_new_items() {
    let old_reasoning = json!({"type": "reasoning", "id": "r_old", "summary": []});
    let (dir, mut store, mut meta, cfg) = init_turn("transform", vec![user("task"), old_reasoning]);
    let transformations = json!([
        {"type": "reasoning", "action": "removed", "id": "r_old"},
        {"type": "reasoning", "action": "removed", "id": "r_new"},
    ]);
    let reply = ModelReply {
        items: vec![
            json!({
                "type": "reasoning",
                "id": "r_new",
                "summary": [],
                "encrypted_content": "opaque-new",
            }),
            json!({
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "answer"}],
            }),
        ],
        usage: usage(),
        status: "completed".to_string(),
        input_transformations: Some(transformations.clone()),
        ..ModelReply::default()
    };
    let client = TransformClient::new(vec![Ok(reply)]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        run_turn(&mut ctx).await.unwrap()
    };
    assert_eq!(end, TurnEnd::Replied);
    let ids: Vec<&str> = store
        .items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .collect();
    assert!(
        !ids.contains(&"r_old"),
        "the service-removed reasoning is pruned: {ids:?}"
    );
    assert!(
        ids.contains(&"r_new"),
        "the response's own reasoning item is kept: {ids:?}"
    );
    let pruned = client.pruned.lock().unwrap();
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].0, value_vec(&transformations));
    assert_eq!(pruned[0].1, vec!["r_new".to_string()]);
    let recorded: Vec<Value> = journal(dir.path())
        .into_iter()
        .filter(|record| record["kind"] == "input_transformations")
        .collect();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["entries"], transformations);
}

fn value_vec(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

#[tokio::test]
async fn an_empty_reply_retry_applies_input_transformations_too() {
    let (dir, mut store, mut meta, cfg) = init_turn(
        "transform-empty",
        vec![user("task"), json!({"type": "reasoning", "id": "r_old", "summary": []})],
    );
    let transformations = json!([{"type": "reasoning", "action": "removed", "id": "r_old"}]);
    let empty = ModelReply {
        items: Vec::new(),
        usage: usage(),
        status: "completed".to_string(),
        input_transformations: Some(transformations.clone()),
        ..ModelReply::default()
    };
    let client = TransformClient::new(vec![Ok(empty), Ok(text_reply("finally"))]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        run_turn(&mut ctx).await.unwrap()
    };
    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.pruned.lock().unwrap().len(), 1);
    let second = &client.seen.lock().unwrap()[1];
    assert!(
        !second.iter().any(|item| item.get("id") == Some(&json!("r_old"))),
        "the retry request already honors the removal: {second:?}"
    );
    let recorded: Vec<Value> = journal(dir.path())
        .into_iter()
        .filter(|record| record["kind"] == "input_transformations")
        .collect();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["entries"], transformations);
}

// ---------------------------------------------------------------------------------------------------------------------
// request_user_input: false

#[tokio::test]
async fn request_user_input_false_hides_the_tool_and_refuses_its_calls() {
    let dir = TempDir::new("no-questions");
    std::fs::write(dir.path().join("prompt.md"), "You are a coding agent.\nTool: bash.").unwrap();
    let mut cfg = base_cfg(dir.path());
    cfg["request_user_input"] = json!(false);
    let mut agent = Agent::open(dir.path(), cfg).unwrap();
    let questions = Arc::new(Questions::new(|| {}, |_text| Ok(())));
    agent.install_user_input(Arc::clone(&questions));
    let prompt = agent.cfg["prompt"].as_str().unwrap_or("");
    assert!(!prompt.contains("request_user_input"), "{prompt}");
    let tools = agent.cfg["tools"].as_array().cloned().unwrap_or_default();
    assert!(
        !tools
            .iter()
            .any(|tool| tool.get("name") == Some(&json!("request_user_input"))),
        "{tools:?}"
    );

    // Turning it back on through reload_prompt restores both; turning it off removes both again.
    agent.cfg["request_user_input"] = json!(true);
    agent.reload_prompt();
    let prompt = agent.cfg["prompt"].as_str().unwrap_or("");
    assert!(prompt.contains("Tools: bash, request_user_input."), "{prompt}");
    let tools = agent.cfg["tools"].as_array().cloned().unwrap_or_default();
    assert!(tools
        .iter()
        .any(|tool| tool.get("name") == Some(&json!("request_user_input"))));
    agent.cfg["request_user_input"] = json!(false);
    agent.reload_prompt();
    let prompt = agent.cfg["prompt"].as_str().unwrap_or("");
    assert!(!prompt.contains("request_user_input"), "{prompt}");
    let tools = agent.cfg["tools"].as_array().cloned().unwrap_or_default();
    assert!(!tools
        .iter()
        .any(|tool| tool.get("name") == Some(&json!("request_user_input"))));

    // A call while disabled is the same unknown tool a headless run gets; the host receives nothing.
    let (turn_dir, mut store, mut meta, cfg) = init_turn("no-questions-turn", vec![user("task")]);
    let mut meta_cfg = cfg;
    meta_cfg["request_user_input"] = json!(false);
    let call = json!({
        "type": "function_call",
        "call_id": "q1",
        "name": "request_user_input",
        "arguments": jsonpy::dumps(&json!({"questions": [{"title": "Q?"}]})),
    });
    let client = ScriptedClient::new(vec![Ok(calls_reply(vec![call])), Ok(text_reply("done"))]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &meta_cfg, turn_dir.path(), &mut notes, &client);
        ctx.io.user_input = Some(Arc::clone(&questions));
        ctx.io.interactive = true;
        run_turn(&mut ctx).await.unwrap()
    };
    assert_eq!(end, TurnEnd::Replied);
    assert!(questions.snapshot().is_empty());
    let result = store
        .items
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .and_then(|item| item["output"].as_str().map(str::to_string))
        .expect("a tool result");
    assert_eq!(result, "unknown tool request_user_input");
}

// ---------------------------------------------------------------------------------------------------------------------
// questions.py 0.2.1

fn question(title: &str) -> Value {
    json!({"title": title})
}

fn questions_fixture() -> (Arc<Questions>, Arc<Mutex<Vec<String>>>, Arc<AtomicUsize>) {
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&sent);
    let changed = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&changed);
    let questions = Arc::new(Questions::new(
        move || {
            counter.fetch_add(1, Ordering::SeqCst);
        },
        move |text| {
            sink.lock().unwrap().push(text.to_string());
            Ok(())
        },
    ));
    (questions, sent, changed)
}

fn pending_call(questions: &Questions, title: &str) -> String {
    let result = questions
        .call(&json!({"questions": [question(title)]}), &|| false)
        .unwrap();
    serde_json::from_str::<Value>(&result).unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn validate_accepts_request_id_and_append_shapes() {
    assert!(validate(&json!({"request_id": "abc123", "wait": true})).is_ok());
    assert!(validate(&json!({"questions": [question("Q?")], "append": true})).is_ok());
    for args in [
        json!({"request_id": "abc"}),
        json!({"request_id": "abc", "wait": false}),
        json!({"request_id": "abc", "wait": true, "questions": [question("Q?")]}),
        json!({"request_id": "", "wait": true}),
        json!({"request_id": "  ", "wait": true}),
        json!({"request_id": "a\nb", "wait": true}),
        json!({"request_id": 5, "wait": true}),
    ] {
        assert_eq!(
            validate(&args).unwrap_err(),
            "to wait for an existing request, provide only request_id and wait=true",
            "{args}"
        );
    }
    assert_eq!(
        validate(&json!({"questions": [question("Q?")], "append": "yes"})).unwrap_err(),
        "append must be a boolean"
    );
}

#[test]
fn a_pending_group_refuses_new_questions_unless_append_has_only_new_titles() {
    let (questions, _sent, changed) = questions_fixture();
    let first = pending_call(&questions, "格式？");
    let refused: Value = serde_json::from_str(
        &questions
            .call(&json!({"questions": [question("格式？")], "wait": true}), &|| false)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(refused["status"], "already_pending");
    assert_eq!(
        refused["pending"],
        json!([{"request_id": first, "questions": ["格式？"]}])
    );
    let raw = questions
        .call(&json!({"questions": [question("格式？")]}), &|| false)
        .unwrap();
    assert!(
        raw.contains("格式？"),
        "ensure_ascii=False keeps the title readable: {raw}"
    );
    assert_eq!(questions.snapshot().len(), 1, "nothing was merged or added");

    // append with a title already pending is refused too.
    let duplicate = questions
        .call(&json!({"questions": [question("格式？")], "append": true}), &|| {
            false
        })
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&duplicate).unwrap()["status"],
        "already_pending"
    );
    assert_eq!(questions.snapshot().len(), 1);

    // append with only new, distinct titles adds a second group.
    let added = questions
        .call(&json!({"questions": [question("另存为？")], "append": true}), &|| false)
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&added).unwrap()["status"], "pending");
    assert_eq!(questions.snapshot().len(), 2);
    assert!(changed.load(Ordering::SeqCst) >= 2);
}

#[test]
fn waiting_for_an_existing_request_reuses_it_and_unknown_ids_are_not_pending() {
    let (questions, sent, _) = questions_fixture();
    let key = pending_call(&questions, "Export format?");
    let unknown: Value = serde_json::from_str(
        &questions
            .call(&json!({"request_id": "missing", "wait": true}), &|| false)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(unknown["status"], "not_pending");
    assert_eq!(unknown["request_id"], "missing");
    assert_eq!(
        unknown["message"],
        "Check for a reply with this ID. Do not infer an answer."
    );

    // Reuse the pending id with wait=true: one request, now blocking for its answers.
    let waiter = {
        let questions = Arc::clone(&questions);
        let args = json!({"request_id": key, "wait": true});
        std::thread::spawn(move || questions.call(&args, &|| false).unwrap())
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let waiting = questions
            .snapshot()
            .first()
            .and_then(|request| request["wait"].as_bool())
            .unwrap_or(false);
        if waiting {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the reused request never entered wait mode"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        questions.snapshot().len(),
        1,
        "reusing the id must not create a second request"
    );
    questions.answer(&key, Some(&["报告.csv".to_string()])).unwrap();
    let result = waiter.join().unwrap();
    assert!(
        result.contains("报告.csv"),
        "the wait result keeps non-ASCII unescaped: {result}"
    );
    let parsed: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed["status"], "answered");
    assert_eq!(parsed["request_id"], key);
    assert!(
        sent.lock().unwrap().is_empty(),
        "a waited request never sends a Reply message"
    );
}

#[test]
fn draft_tracking_watched_windows_and_finish_turn_expiry() {
    let (questions, _sent, changed) = questions_fixture();
    let kept = pending_call(&questions, "Kept?");
    let expired = {
        let result = questions
            .call(&json!({"questions": [question("Expired?")], "append": true}), &|| false)
            .unwrap();
        serde_json::from_str::<Value>(&result).unwrap()["request_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let drafts = Arc::new(Mutex::new(Vec::<String>::new()));
    let events = Arc::new(Mutex::new(Vec::<Value>::new()));
    let check_seen = Arc::new(Mutex::new(String::new()));
    {
        let weak = Arc::downgrade(&questions);
        let drafts = Arc::clone(&drafts);
        let events = Arc::clone(&events);
        let check_seen = Arc::clone(&check_seen);
        let kept = kept.clone();
        let id = questions.watch(Arc::new(move |event: Value| {
            events.lock().unwrap().push(event.clone());
            let check = event["check"].as_str().unwrap_or("").to_string();
            *check_seen.lock().unwrap() = check.clone();
            drafts.lock().unwrap().push("window".to_string());
            if let Some(questions) = weak.upgrade() {
                questions.report_drafts(&check, std::slice::from_ref(&kept));
            }
        }));
        assert!(id >= 1);
    }
    let before = changed.load(Ordering::SeqCst);
    questions.finish_turn(true);
    let seen = events.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["type"], "question_drafts");
    let check = check_seen.lock().unwrap().clone();
    assert_eq!(check.len(), 32, "the check is uuid4().hex: {check}");
    assert!(check.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    let remaining: Vec<String> = questions
        .snapshot()
        .iter()
        .map(|request| request["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        remaining,
        vec![kept.clone()],
        "the drafted request stays; the untouched one expires"
    );
    assert_ne!(kept, expired);
    assert!(changed.load(Ordering::SeqCst) > before, "expiry notifies the host");

    // A failed turn keeps every pending request; drafts are cleared, not the questions.
    questions.finish_turn(false);
    let ids: Vec<String> = questions
        .snapshot()
        .iter()
        .map(|request| request["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec![kept.clone()]);

    // `draft(key, true)` also keeps a new request; one with no draft and no window report expires.
    let manual = {
        let result = questions
            .call(&json!({"questions": [question("Manual?")], "append": true}), &|| false)
            .unwrap();
        serde_json::from_str::<Value>(&result).unwrap()["request_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    questions.draft(&manual, true);
    questions.finish_turn(true);
    let ids: Vec<String> = questions
        .snapshot()
        .iter()
        .map(|request| request["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec![kept.clone(), manual.clone()]);
    let dropped = {
        let result = questions
            .call(&json!({"questions": [question("Dropped?")], "append": true}), &|| false)
            .unwrap();
        serde_json::from_str::<Value>(&result).unwrap()["request_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    questions.finish_turn(true);
    let ids: Vec<String> = questions
        .snapshot()
        .iter()
        .map(|request| request["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec![kept.clone(), manual]);
    assert!(!ids.contains(&dropped));
}

#[test]
fn a_drafted_wait_request_and_unwatch_and_clear_behave_like_upstream() {
    let (questions, _sent, _) = questions_fixture();
    let key = pending_call(&questions, "Later?");
    // Reusing the id turns it into a wait request: finish_turn must not expire it even without a draft.
    let waiter = {
        let questions = Arc::clone(&questions);
        let args = json!({"request_id": key, "wait": true});
        std::thread::spawn(move || questions.call(&args, &|| false).unwrap())
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if questions
            .snapshot()
            .first()
            .and_then(|request| request["wait"].as_bool())
            .unwrap_or(false)
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    questions.finish_turn(true);
    assert_eq!(
        questions.snapshot().len(),
        1,
        "a wait request is never expired by finish_turn"
    );
    questions.answer(&key, None).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&waiter.join().unwrap()).unwrap()["status"],
        "skipped"
    );

    // unwatch stops a window from being asked; clear drops open requests and checks.
    let notified = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&notified);
    let id = questions.watch(Arc::new(move |_event: Value| {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    questions.unwatch(id);
    let _pending = pending_call(&questions, "Clear me?");
    questions.finish_turn(true);
    assert_eq!(notified.load(Ordering::SeqCst), 0, "an unwatched window is not asked");
    assert!(
        questions.snapshot().is_empty(),
        "an undrafted request expires once no live window reported it"
    );
    let _ = questions
        .call(&json!({"questions": [question("Again?")]}), &|| false)
        .unwrap();
    questions.clear();
    assert!(questions.snapshot().is_empty());
}

#[test]
fn reopen_restores_the_request_and_answered_draft_for_answers_and_skips() {
    let (questions, sent, changed) = questions_fixture();
    let key = pending_call(&questions, "Export format?");
    // A wrong answer count is refused and leaves the request pending.
    assert!(questions
        .answer(&key, Some(&["CSV".to_string(), "report.csv".to_string()]))
        .is_err());
    questions.answer(&key, Some(&["CSV".to_string()])).unwrap();
    let reply = sent.lock().unwrap().last().cloned().unwrap();
    assert!(reply.starts_with(&format!("Reply to {key}:\n")), "{reply}");
    assert!(questions.snapshot().is_empty());
    let before = changed.load(Ordering::SeqCst);
    assert!(questions.reopen(&reply));
    assert!(changed.load(Ordering::SeqCst) > before);
    let restored = &questions.snapshot()[0];
    assert_eq!(restored["id"], key, "the restored request keeps its id");
    assert_eq!(restored["draft"], json!(["CSV"]));
    assert!(
        !questions.reopen("not a reply"),
        "another message is not taken back to a question"
    );
    assert!(!questions.reopen(&reply), "a reply can be reopened only once");

    // Upstream slices `head[9:-1]`: it drops the final character of the head whatever it is, so
    // `"Reply to <key>x"` still matches the id once the request is answered again.
    questions.answer(&key, Some(&["JSON".to_string()])).unwrap();
    let malformed = format!("Reply to {key}x");
    assert!(
        questions.reopen(&malformed),
        "reopen slices the final character off the head"
    );

    // A skip restores with a null draft holding no answer.
    questions.answer(&key, None).unwrap();
    let reply = sent.lock().unwrap().last().cloned().unwrap();
    assert!(reply.contains("Skipped."), "{reply}");
    assert!(questions.reopen(&reply));
    assert!(questions.snapshot()[0]["draft"].is_null());

    // Two questions in a fresh fixture: the draft holds each trimmed answer in order.
    let (questions, sent, _) = questions_fixture();
    let result = questions
        .call(&json!({"questions": [question("A?"), question("B?")]}), &|| false)
        .unwrap();
    let key = serde_json::from_str::<Value>(&result).unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    questions
        .answer(&key, Some(&["JSON".to_string(), " demo.json ".to_string()]))
        .unwrap();
    let reply = sent.lock().unwrap().last().cloned().unwrap();
    assert!(questions.reopen(&reply));
    let restored = &questions.snapshot()[0];
    assert_eq!(restored["draft"], json!(["JSON", "demo.json"]));
}

#[test]
fn pending_id_answered_decorate_and_the_new_receipts() {
    assert_eq!(
        pending_id(r#"{"status": "pending", "request_id": "0123456789ab"}"#),
        "0123456789ab"
    );
    for result in [
        r#"{"status": "skipped", "request_id": "0123456789ab"}"#,
        r#"{"status": "answered", "request_id": "0123456789ab", "answers": []}"#,
        "Error: provide one to three questions",
        "[]",
        r#"{"status": "pending", "request_id": ""}"#,
        r#"{"status": "pending", "request_id": false}"#,
        r#"{"status": "pending", "request_id": 0}"#,
    ] {
        assert_eq!(pending_id(result), "", "{result}");
    }
    assert_eq!(
        answered(r#"{"status": "pending", "request_id": "k"}"#),
        Vec::<Value>::new()
    );
    assert_eq!(answered("not json"), Vec::<Value>::new());
    assert_eq!(
        answered(r#"{"status": "answered", "answers": [{"question": "Q?", "answer": "A"}]}"#),
        vec![json!({"question": "Q?", "answer": "A"})]
    );
    let mut entry = json!({"type": "tool", "name": "request_user_input"});
    decorate(
        &mut entry,
        r#"{"status": "pending", "request_id": "k"}"#,
        Some(&json!(12.5)),
    );
    assert_eq!(entry["answers"], json!([]));
    assert_eq!(entry["request"], "k");
    assert_eq!(entry["asked_at"], 12.5);

    assert_eq!(
        receipt(r#"{"status": "already_pending", "pending": []}"#),
        ("Pending".to_string(), "Questions already pending".to_string())
    );
    assert_eq!(
        receipt(r#"{"status": "not_pending", "request_id": "x"}"#),
        (
            "Not pending".to_string(),
            "No longer waiting for this request".to_string()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_request_sets_the_providers_compacting_flag() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let bodies = Arc::clone(&bodies);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).ok();
                        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let header_end = loop {
                            let read = stream.read(&mut chunk).expect("read request");
                            if read == 0 {
                                break 0;
                            }
                            buffer.extend_from_slice(&chunk[..read]);
                            if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                                break at;
                            }
                        };
                        let head = String::from_utf8_lossy(&buffer[..header_end]).to_lowercase();
                        let length: usize = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse().ok())
                            .unwrap_or(0);
                        let body_start = header_end + 4;
                        while buffer.len() < body_start + length {
                            let read = stream.read(&mut chunk).expect("read body");
                            if read == 0 {
                                break;
                            }
                            buffer.extend_from_slice(&chunk[..read]);
                        }
                        let body = buffer[body_start..(body_start + length).min(buffer.len())].to_vec();
                        bodies.lock().unwrap().push(body);
                        let reply = r#"{"id":"r","object":"response","status":"completed","output":[{"type":"message","role":"assistant","id":"m","content":[{"type":"output_text","text":"ok"}]}],"usage":{"input_tokens":1,"output_tokens":1}}"#;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                            reply.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        })
    };

    let key_env = "FREEHAND_021_COMPACT_KEY";
    std::env::set_var(key_env, "sk-test");
    let cfg = json!({
        "provider": "openai-responses",
        "model": "gpt-6.3-astra",
        "reasoning_effort": "persistent",
        "api_base": format!("http://{addr}/v1"),
        "api_key_env": key_env,
        "stream": false,
        "prompt": "SYSTEM",
    });
    let client = freehand_agent::send_client::build_client(&cfg, "0123456789abcdef0123456789abcdef").unwrap();
    let normal = client.call(&[], &cfg).await;
    assert!(
        normal.is_ok(),
        "normal request: {:?}",
        normal.err().map(|error| error.message)
    );
    let mut summary_cfg = cfg.clone();
    summary_cfg[freehand_providers::send::SUMMARY_REQUEST_KEY] = json!(true);
    let summary = client.call(&[], &summary_cfg).await;
    assert!(
        summary.is_ok(),
        "summary request: {:?}",
        summary.err().map(|error| error.message)
    );

    stop.store(true, Ordering::SeqCst);
    let _ = server.join();
    let captured = bodies.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    let normal_body: Value = serde_json::from_slice(&captured[0]).unwrap();
    let summary_body: Value = serde_json::from_slice(&captured[1]).unwrap();
    for body in [&normal_body, &summary_body] {
        assert!(body.get(freehand_providers::send::SUMMARY_REQUEST_KEY).is_none());
        assert!(
            body.get("compacting").is_none(),
            "the internal flag is not sent to the service"
        );
    }
    assert_eq!(
        normal_body["reasoning"],
        json!({"experimental": {"persistent": {"deadline": "24h"}}}),
        "a normal persistent request starts its clock"
    );
    assert!(normal_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["type"] == "clock"));
    assert!(
        summary_body.get("reasoning").is_none(),
        "a compaction summary must not start its own Persistent clock: {summary_body}"
    );
    assert!(
        !summary_body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["type"] == "clock"),
        "a compaction summary carries no clock tool: {summary_body}"
    );
}

#[test]
fn a_call_cancelled_or_invalid_before_queueing_is_refused_for_the_new_shapes() {
    let (questions, _sent, _) = questions_fixture();
    assert_eq!(
        questions.call(&json!({"request_id": "x", "wait": false}), &|| false),
        Err(QuestionError::Invalid(
            "to wait for an existing request, provide only request_id and wait=true".to_string()
        ))
    );
    assert_eq!(
        questions.call(&json!({"request_id": "x", "wait": true}), &|| true),
        Err(QuestionError::Cancelled)
    );
    assert!(questions.snapshot().is_empty());
}

// Keep unused helper imports honest: `py_dumps_indent` is the transcript spelling used by saved stores.
#[allow(dead_code)]
fn _transcript_spelling(value: &Value) -> String {
    py_dumps_indent(value)
}
