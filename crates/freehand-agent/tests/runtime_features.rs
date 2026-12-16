//! The runtime seams R-M3 still had open: compaction in the main loop, the progress reminder, the mid-turn inbox,
//! and the observer events each of them emits.
//!
//! Everything is driven through the real [`run_turn`] with a scripted [`ModelClient`], so these tests move the loop's
//! own ordering rather than a helper's. Expected event names and journal fields are the ones in
//! `docs/03-interfaces-tui.md` §7 and `docs/06-impl-agentloop.md` §1.6/§1.9/§2.5.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use freehand_agent::transcript::{save_transcript, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use freehand_agent::{compaction, progress};
use serde_json::{json, Value};

const T0: f64 = 1_800_000_000.0;

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-runtime-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(path.join(".state")).unwrap();
        // `Agent::__init__` (`agent.Agent`) creates the three folders every session has; a bare transcript
        // fixture needs the same so the journal and the compaction archive have somewhere to go.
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
    steered: Mutex<Vec<String>>,
}

impl ScriptedClient {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            steered: Mutex::new(Vec::new()),
        }
    }

    fn steers(&self) -> Vec<String> {
        self.steered.lock().unwrap().clone()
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

    fn steer(&self, text: &str) {
        self.steered.lock().unwrap().push(text.to_string());
    }
}

fn usage() -> Value {
    json!({"input_tokens": 10, "output_tokens": 2})
}

fn text_reply(text: &str) -> ModelReply {
    text_reply_with_usage(text, 10)
}

fn text_reply_with_usage(text: &str, input_tokens: u64) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: json!({"input_tokens": input_tokens, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn tool_call_reply(call_id: &str, name: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": call_id,
            "name": name,
            "arguments": "{}",
        })],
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
        "status_line": false,
        "max_turns": 1000,
        "keep_reasoning_items": true,
        "pricing_per_token": {"input": 1e-5, "cached_input": 1e-6, "output": 5e-5},
    })
}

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

/// The transcript both compaction tests summarize: one huge early item, then a tail that fits `keep_recent_tokens`.
fn compactable_items() -> Vec<Value> {
    vec![
        user(&"T".repeat(40_000)),
        user(&"middle ".repeat(40)),
        user(&"tail ".repeat(10)),
    ]
}

fn compaction_cfg() -> Value {
    // An explicit `threshold_tokens` is what makes the threshold test deterministic: with `null` upstream defaults
    // the limit to the whole window, and a 200k-token window is not something this fixture is ever over.
    json!({"enabled": true, "threshold_tokens": 1000, "reserve_tokens": 0, "keep_recent_tokens": 50})
}

fn journal(dir: &Path) -> Vec<Value> {
    // A turn that never got a successful call writes no journal line at all; an absent file is an empty journal.
    let Ok(text) = std::fs::read_to_string(dir.join("log").join("journal.jsonl")) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn kinds(records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|record| record["kind"].as_str().unwrap().to_string())
        .collect()
}

fn item_text(item: &Value) -> String {
    match item.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn disk_items(dir: &Path) -> Vec<Value> {
    let data: Value = serde_json::from_slice(&std::fs::read(dir.join("transcript.json")).unwrap()).unwrap();
    data["items"].as_array().unwrap().clone()
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. compaction: threshold trigger, replacement, archive and events

#[tokio::test]
async fn compaction_replaces_the_old_items_before_the_call() {
    let (dir, mut store, mut meta, mut cfg) = init("compaction", compactable_items());
    cfg["compaction"] = compaction_cfg();
    cfg["context_window"] = json!(200_000);
    let before = compaction::context_tokens(&cfg, &store.items);
    let limit = compaction::threshold(&cfg, 200_000);
    let prepared = compaction::prepare(&store.items, 50);
    assert!(
        compaction::plan(&store.items, 200_000, &cfg).is_some(),
        "the fixture must be over the threshold with a safe cut (before={before}, limit={limit:?}, prepared={})",
        prepared.is_some()
    );
    let client = ScriptedClient::new(vec![Ok(text_reply("SUMMARY")), Ok(text_reply("done"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let observer = {
        let events = Arc::clone(&events);
        move |kind: &str, data: Value| events.lock().unwrap().push((kind.to_string(), data))
    };

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2, "the summary call, then the turn's own call");

    // The second request already carries the summary instead of the old item.
    let second = client.request(1);
    assert!(
        item_text(&second[0]).starts_with(compaction::PREFIX),
        "the compacted transcript must be what the next call sends, got {:?}",
        item_text(&second[0])
    );
    assert!(item_text(&second[0]).contains("SUMMARY"));
    assert!(item_text(&second[0]).ends_with(compaction::SUFFIX));

    // …and the transcript on disk is the same thing.
    let disk = disk_items(dir.path());
    assert!(item_text(&disk[0]).starts_with(compaction::PREFIX));
    assert_eq!(
        disk.len(),
        4,
        "summary + the two kept items + the reply the turn appended"
    );

    // `compaction_start` → `compaction` → the turn's `model_call`, in that order.
    let event_kinds: Vec<String> = events.lock().unwrap().iter().map(|(kind, _)| kind.clone()).collect();
    let start = event_kinds
        .iter()
        .position(|kind| kind == "compaction_start")
        .expect("compaction_start");
    let done = event_kinds
        .iter()
        .position(|kind| kind == "compaction")
        .expect("compaction");
    let call = event_kinds
        .iter()
        .position(|kind| kind == "model_call")
        .expect("model_call");
    assert!(start < done && done < call, "event order was {event_kinds:?}");
    let start_data = &events.lock().unwrap()[start].1;
    assert_eq!(start_data["reason"], "threshold");
    assert!(start_data["tokens_before"].as_u64().unwrap() > 1000);

    // Journal: both compaction events, plus the summary call marked `purpose: "compaction"`.
    let records = journal(dir.path());
    assert!(kinds(&records).contains(&"compaction".to_string()));
    assert!(!kinds(&records).contains(&"compaction_failed".to_string()));
    let summary_call = records
        .iter()
        .find(|record| record["kind"] == "model_call" && record["purpose"] == "compaction")
        .expect("the summary request is journaled with its purpose");
    assert_eq!(summary_call["request_model"], "fake-model");

    // The archive holds the pre-compaction items in the outputs directory.
    let record = records.iter().find(|record| record["kind"] == "compaction").unwrap();
    let archive = record["archive"].as_str().unwrap();
    assert!(archive.ends_with(".json"), "archive name: {archive}");
    let archived: Value = serde_json::from_slice(&std::fs::read(archive).unwrap()).unwrap();
    let archived_items = archived["items"].as_array().unwrap();
    assert_eq!(archived_items.len(), 3, "the archive is the original transcript");
    assert!(item_text(&archived_items[0]).starts_with("TTT"));
    assert!(Path::new(archive).starts_with(dir.path().join("log").join("outputs")));
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. compaction failures leave the transcript alone and restore the context counter

async fn failed_compaction(tag: &str, items: Vec<Value>, summary: ModelReply) -> (TempDir, Vec<Value>) {
    let (dir, mut store, mut meta, mut cfg) = init(tag, items);
    cfg["compaction"] = compaction_cfg();
    cfg["context_window"] = json!(200_000);
    // The summary call reports a different input size (999) so the restore is observable: the call after it fails
    // before `account()` can overwrite `last_context_tokens` again.
    let summary = ModelReply {
        usage: json!({"input_tokens": 999, "output_tokens": 2}),
        ..summary
    };
    let client = ScriptedClient::new(vec![
        Ok(summary),
        Err(ModelFailure::http(400, "bad request for testing")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let outcome = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    assert!(outcome.is_err(), "{tag}: the turn itself continues into the 400");
    assert_eq!(client.calls(), 2, "{tag}: summary, then the turn's own call");
    assert_eq!(
        meta["last_context_tokens"], 0,
        "{tag}: the summary call's input size must not become the real context count"
    );
    let disk = disk_items(dir.path());
    (dir, disk)
}

#[tokio::test]
async fn an_unsuitable_summary_fails_the_compaction_not_the_turn() {
    // (a) an empty summary: the validation at agent.Agent.compact_context rejects it.
    let (dir, disk) = failed_compaction("summary-empty", compactable_items(), text_reply_with_usage("", 999)).await;
    let records = journal(dir.path());
    let failure = records
        .iter()
        .find(|record| record["kind"] == "compaction_failed")
        .expect("compaction_failed is journaled");
    assert!(
        failure["error"]
            .as_str()
            .unwrap()
            .contains("empty, incomplete, refused"),
        "error was {}",
        failure["error"]
    );
    assert_eq!(disk.len(), 3, "the transcript is untouched");
    assert!(item_text(&disk[0]).starts_with("TTT"));

    // (b) a summary that would not shrink the context.
    let (dir, disk) = failed_compaction(
        "summary-bigger",
        vec![user(&"T".repeat(100)), user(&"R".repeat(40_000))],
        text_reply_with_usage("S", 999),
    )
    .await;
    let records = journal(dir.path());
    let failure = records
        .iter()
        .find(|record| record["kind"] == "compaction_failed")
        .unwrap();
    assert_eq!(failure["error"], "the summary would not reduce the context");
    assert_eq!(disk.len(), 2);
    assert!(item_text(&disk[1]).starts_with("RRR"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. overflow: one forced compaction, then `context_full` when it cannot help

fn overflow_failure() -> ModelFailure {
    ModelFailure {
        message: "HTTP 413: maximum context length exceeded".to_string(),
        status: 413,
        body: "maximum context length exceeded".to_string(),
        code: None,
        layer: "request".to_string(),
        retry_after: None,
        retried_s: 0.0,
    }
}

#[tokio::test]
async fn an_overflow_error_compacts_forced_and_retries_the_same_turn() {
    let (dir, mut store, mut meta, mut cfg) = init("overflow-ok", compactable_items());
    // The point here is the overflow retry, so the threshold must not fire before the first request: a huge fixed
    // threshold keeps `plan` (not `plan_forced`) out of the way.
    cfg["compaction"] = json!({
        "enabled": true, "threshold_tokens": 10_000_000, "reserve_tokens": 0, "keep_recent_tokens": 50
    });
    cfg["context_window"] = json!(200_000);
    // `plan_forced` skips only the threshold, so this history still has to be large enough for a safe cut.
    let client = ScriptedClient::new(vec![
        Err(overflow_failure()),
        Ok(text_reply("SUMMARY")),
        Ok(text_reply("done")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let observer = {
        let events = Arc::clone(&events);
        move |kind: &str, data: Value| events.lock().unwrap().push((kind.to_string(), data))
    };

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied, "the forced compaction lets the turn continue");
    assert_eq!(client.calls(), 3, "failed call, summary, retried call");
    let start = events
        .lock()
        .unwrap()
        .iter()
        .find(|(kind, _)| kind == "compaction_start")
        .cloned()
        .expect("compaction_start");
    assert_eq!(start.1["reason"], "overflow");
    let records = journal(dir.path());
    let compaction = records.iter().find(|record| record["kind"] == "compaction").unwrap();
    assert_eq!(compaction["reason"], "overflow");
    assert_eq!(store.items[0]["content"][0]["type"], "input_text");
    assert!(item_text(&disk_items(dir.path())[0]).starts_with(compaction::PREFIX));
}

#[tokio::test]
async fn an_unhelpable_overflow_ends_the_turn_as_context_full() {
    // A dangling tool call makes `prepare` refuse, so even the forced compaction cannot produce a plan.
    let items = vec![
        user("hello"),
        json!({"type": "function_call", "call_id": "open-call", "name": "bash", "arguments": "{}"}),
    ];
    let (dir, mut store, mut meta, mut cfg) = init("overflow-full", items);
    cfg["compaction"] = compaction_cfg();
    cfg["context_window"] = json!(200_000);
    let client = ScriptedClient::new(vec![Err(overflow_failure())]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };
    let TurnEnd::ContextFull(message) = end else {
        panic!("expected context_full, got {end:?}");
    };
    assert!(
        message.contains("the context no longer fits the model's window of 200,000 tokens"),
        "message was {message}"
    );
    assert_eq!(client.calls(), 1, "no retry was sent");
    let records = journal(dir.path());
    assert!(
        !kinds(&records).contains(&"compaction".to_string()),
        "nothing was compacted"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. progress: five silent replies ask for an update, once, before the next call

#[tokio::test]
async fn five_silent_replies_put_one_progress_reminder_before_the_next_call() {
    let (dir, mut store, mut meta, mut cfg) = init("progress", vec![user("task")]);
    cfg["progress_updates"] = json!(true);
    let mut script = Vec::new();
    for index in 0..progress::SILENT_RESPONSES {
        script.push(Ok(tool_call_reply(&format!("c{index}"), "mystery")));
    }
    script.push(Ok(text_reply("done")));
    let client = ScriptedClient::new(script);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let now = Arc::new(Mutex::new(Instant::now()));
    let monotonic = Arc::clone(&now);

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.monotonic = Some(Arc::new(move || *monotonic.lock().unwrap()));
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 6, "five silent tool replies, then the answer");
    // The reminder rides the sixth request, not a turn of its own.
    let sixth = client.request(5);
    let reminder = sixth
        .iter()
        .find(|item| item_text(item).contains(progress::REMINDER))
        .expect("the sixth request carries the reminder");
    assert_eq!(
        reminder["role"], "developer",
        "a harness note, added through the provider"
    );

    let records = journal(dir.path());
    let reminders: Vec<&Value> = records
        .iter()
        .filter(|record| record["kind"] == "progress_reminder")
        .collect();
    assert_eq!(reminders.len(), 1, "one reminder after five silent replies");
    assert_eq!(reminders[0]["count"], 1);
    assert_eq!(reminders[0]["turn"], 6, "it is journaled on the turn it was sent with");
    // It was saved before the call, so the disk transcript is what the request carried.
    let disk = disk_items(dir.path());
    assert!(disk.iter().any(|item| item_text(item).contains(progress::REMINDER)));
}

#[tokio::test]
async fn progress_updates_only_append_the_prompt_when_the_flag_is_true() {
    let dir = TempDir::new("prompt");
    std::fs::write(dir.path().join("prompt.md"), "You are a coding agent.\n").unwrap();

    let mut cfg = json!({"provider": "openai-responses", "progress_updates": true});
    freehand_agent::load_prompt(dir.path(), &mut cfg);
    let with = cfg["prompt"].as_str().unwrap();
    assert!(with.starts_with("You are a coding agent.\n"));
    assert!(with.ends_with(progress::PROMPT), "the addendum is appended verbatim");

    let mut cfg = json!({"provider": "openai-responses", "progress_updates": false});
    freehand_agent::load_prompt(dir.path(), &mut cfg);
    assert_eq!(cfg["prompt"], "You are a coding agent.\n");
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. the inbox: queued messages are delivered in order, after the pending notes

#[tokio::test]
async fn queued_messages_are_delivered_in_order_before_the_next_call() {
    let (dir, mut store, mut meta, cfg) = init("inbox", vec![user("task")]);
    let client = ScriptedClient::new(vec![Ok(text_reply("ok"))]);
    let mut notes = vec!["[harness] a note from earlier".to_string()];
    let inbox = Mutex::new(Vec::new());
    inbox.lock().unwrap().push(freehand_agent::agent::PendingMessage {
        text: "first".to_string(),
        images: Vec::new(),
    });
    inbox.lock().unwrap().push(freehand_agent::agent::PendingMessage {
        text: "second".to_string(),
        images: Vec::new(),
    });
    let clock = || T0 + 90.0;
    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let observer = {
        let events = Arc::clone(&events);
        move |kind: &str, data: Value| events.lock().unwrap().push((kind.to_string(), data))
    };

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        ctx.env.inbox = Some(&inbox);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    // The request the model saw: the fixture note first (`flush_notes` runs before `take_pending`), then the queue.
    let seen = client.request(0);
    assert!(item_text(&seen[0]).starts_with("task"));
    assert!(item_text(&seen[1]).contains("a note from earlier"));
    assert_eq!(item_text(&seen[2]), "first");
    assert_eq!(item_text(&seen[3]), "second");

    let disk = disk_items(dir.path());
    let texts: Vec<String> = disk.iter().map(item_text).collect();
    assert_eq!(
        &texts[..4],
        &[
            "task".to_string(),
            "[harness] a note from earlier".to_string(),
            "first".to_string(),
            "second".to_string()
        ]
    );

    // Journal: `queued: true` for both, and the observer reports the delivery.
    let records = journal(dir.path());
    let queued: Vec<&Value> = records
        .iter()
        .filter(|record| record["kind"] == "user" && record["queued"] == true)
        .collect();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0]["text"], "first");
    assert_eq!(queued[1]["text"], "second");
    assert_eq!(queued[0]["images"], 0);

    let delivered: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|(kind, _)| kind == "delivered")
        .map(|(_, data)| data["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(delivered, vec!["first".to_string(), "second".to_string()]);
    assert!(inbox.lock().unwrap().is_empty(), "the inbox is drained");
}

#[test]
fn queue_message_take_pending_and_unqueue_keep_delivery_order() {
    let dir = TempDir::new("queue");
    let agent = freehand_agent::agent::Agent::open(dir.path(), json!({})).unwrap();
    agent.queue_message("one");
    agent.queue_message_with_images(
        "two",
        vec![json!({"type": "input_image", "image_url": "data:image/png;base64,AA=="})],
    );
    agent.queue_message("three");

    assert!(agent.unqueue("two"), "the latest matching message can be taken back");
    assert!(!agent.unqueue("missing"));
    let pending = agent.take_pending();
    assert_eq!(
        pending.iter().map(|message| message.text.as_str()).collect::<Vec<_>>(),
        vec!["one", "three"],
        "delivery order is insertion order"
    );
    assert!(pending[1].images.is_empty());
    assert!(agent.take_pending().is_empty(), "the first drain emptied the inbox");

    agent.queue_message("four");
    agent.queue_message("five");
    assert_eq!(agent.take_inbox(), vec!["four", "five"]);
}

#[test]
fn test_image_messages_wait_whole_and_later_text_does_not_overtake_them() {
    let dir = TempDir::new("image-order");
    let mut agent = freehand_agent::agent::Agent::open(dir.path(), json!({})).unwrap();
    let image = json!({"type": "input_image", "image_url": "data:image/png;base64,AA=="});
    // The live transport is what a text-only message is steered into; recording it is how this test sees the
    // decision (`agent.Agent.steered`).
    let client = Arc::new(ScriptedClient::new(Vec::new()));
    agent.set_client(client.clone());
    agent.queue_message("same");
    assert_eq!(
        client.steers(),
        vec!["same"],
        "an empty inbox lets a text-only message steer"
    );
    agent.queue_message_with_images("same", vec![image.clone()]);
    assert_eq!(
        client.steers(),
        vec!["same"],
        "an image already waiting blocks steering"
    );
    agent
        .steered(&["same".to_string()])
        .expect("the text-only message is delivered");
    agent.queue_message("after the screenshot");
    assert_eq!(
        client.steers(),
        vec!["same"],
        "the image still waiting keeps later text from overtaking it"
    );
    let pending = agent.take_pending();
    assert_eq!(
        pending.iter().map(|message| message.text.as_str()).collect::<Vec<_>>(),
        vec!["same", "after the screenshot"],
        "the image message stays whole and keeps its place"
    );
    assert_eq!(pending[0].images, vec![image.clone()]);
    assert!(pending[1].images.is_empty());

    agent.queue_message_with_images("withdraw", vec![image]);
    assert!(
        agent.unqueue("withdraw"),
        "an image never handed to the transport can be taken back"
    );
    assert!(agent.take_pending().is_empty());
}
