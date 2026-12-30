//! M3: the `run_turn` loop, driven by a scripted [`ModelClient`] and a real `bash`.
//!
//! Every assertion here is a statement from `docs/06-impl-agentloop.md` §2.2 or `docs/11-acceptance.md` §5.4:
//!
//! * A-M3-07 (0.2.2): an edited transcript keeps the edit *in front of* this turn's tail; adopting it moves
//!   `saved_len`/`saved_bytes` to the edited file (except an append-only image edit), and the mid-turn tail starts at
//!   `step_len` with tail items already in the file deduplicated from the live view.
//! * A-M3-08: a rejected edit rolls back to `transcript.last_good.json`, surfaces the error text in a note whose
//!   reason names the rejection (400 / 422, or `stream validation`), and a `good = false` save never overwrites that
//!   copy. R-10 adds the 422 text test and the 200-stream validation branch; a rejection while the edit is pending
//!   is never retried first.
//! * R-09: `max_turns` is the budget of one run; `meta["turn"]` keeps accumulating across resumed runs.
//! * R-11: a rejected image is stripped from the transcript (400/422 by body words, 200 by the image-validation
//!   regex), the note names the real status, and a strip that removed nothing does not recover the turn.
//! * A-M3-11: every retry layer draws on one `retry_budget_s` accumulator, and the accumulator is reset for each
//!   model call.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::transcript::{py_dumps_indent, save_transcript, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use freehand_core::tokens::dev_message;
use freehand_providers::cleanup::IMAGE_REMOVED as IMAGE_REMOVED_MARKER;
use freehand_providers::jsonpy;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;

const T0: f64 = 1_800_000_000.0;

/// Git Bash (MSYS2) intermittently fails to create its shared-memory object when many copies start at once
/// (`NtCreateDirectoryObject(...): 0xC0000022`). These tests are about the loop's ordering, not concurrent process
/// creation, so the tests that really run bash take turns. A `std::sync::Mutex` is safe across awaits here: each
/// `#[tokio::test]` owns a current-thread runtime on its own test thread, so waiting on the mutex blocks only that
/// test.
static BASH_GATE: Mutex<()> = Mutex::new(());

fn bash_gate() -> std::sync::MutexGuard<'static, ()> {
    BASH_GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-loop-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        // State files live under .state/; Agent::open creates it, a test harness has to as well.
        std::fs::create_dir_all(path.join(".state")).unwrap();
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

    #[allow(dead_code)] // only the image cases read the recorded request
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

fn bash_call(call_id: &str, command: &str) -> Value {
    json!({
        "type": "function_call",
        "call_id": call_id,
        "name": "bash",
        "arguments": jsonpy::dumps(&json!({"command": command})),
    })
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

/// Save an initial transcript (the equivalent of the headless first `save_transcript`) so `last_good` exists and
/// `saved_len` starts where the runtime expects it.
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

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn sha(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn journal(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn kinds(records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|record| record["kind"].as_str().unwrap().to_string())
        .collect()
}

/// [`journal`] for a turn that ended before writing any line: the journal is created by the first event, so "no
/// file" and "no events" are the same fact, not a test error.
fn journal_or_empty(dir: &Path) -> Vec<Value> {
    match std::fs::read_to_string(dir.join("log").join("journal.jsonl")) {
        Ok(text) => text.lines().map(|line| serde_json::from_str(line).unwrap()).collect(),
        Err(_) => Vec::new(),
    }
}

fn disk_items(dir: &Path) -> Vec<Value> {
    let data: Value = serde_json::from_slice(&read(&dir.join("transcript.json"))).unwrap();
    data["items"].as_array().unwrap().clone()
}

/// A bash command that replaces `transcript.json` with one user item holding `text`.
fn edit_command(transcript: &Path, text: &str) -> String {
    let path = transcript.display().to_string().replace('\\', "/");
    format!(
        "cat > '{path}' <<'JSON'\n\
         {{\"items\": [{{\"type\": \"message\", \"role\": \"user\", \"content\": [{{\"type\": \"input_text\", \"text\": \"{text}\"}}]}}]}}\n\
         JSON"
    )
}

fn item_text(item: &Value) -> String {
    item["content"][0]["text"].as_str().unwrap_or("").to_string()
}

/// The fixed status line the tests compare against (turn 1, 10 in / 2 out, $0.0002 -> `$0.00`, 90 s elapsed).
fn expected_status_line_1() -> String {
    "[harness] turn 1 | context 10 tokens | total in 10 (cached 0) out 2 | $0.00 | 1.5 min elapsed".to_string()
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. a pure reply: the transcript bytes, including the status line

#[tokio::test]
async fn pure_reply_writes_the_exact_transcript_bytes() {
    let (dir, mut store, mut meta, cfg) = init("pure", vec![user("task")]);
    let client = ScriptedClient::new(vec![Ok(text_reply("all done"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    // What the next request must send: the task, the assistant message, and the status line as the last note.
    let expected = json!({
        "items": [
            user("task"),
            {
                "type": "message",
                "role": "assistant",
                "id": null,
                "content": [{"type": "output_text", "text": "all done"}],
            },
            dev_message(&expected_status_line_1()),
        ]
    });
    let expected_bytes = py_dumps_indent(&expected).into_bytes();
    let on_disk = read(&dir.path().join("transcript.json"));
    assert_eq!(
        String::from_utf8_lossy(&on_disk),
        String::from_utf8_lossy(&expected_bytes),
        "transcript.json must be exactly what the next call sends"
    );
    assert_eq!(store.items, disk_items(dir.path()));
    assert_eq!(meta["turn"], 1);
    assert_eq!(meta["model_calls"], 1);
    assert_eq!(meta["transcript_sha"].as_str().unwrap(), sha(&on_disk));
}

// ---------------------------------------------------------------------------------------------------------------------
// 1b. a classifier refusal ends the turn before any output is kept or run

#[tokio::test]
async fn a_refusal_stops_the_turn_without_keeping_the_response() {
    let (dir, mut store, mut meta, cfg) = init("refusal", vec![user("task")]);
    let mut reply = text_reply("this must not be kept");
    reply.refusal = Some(json!({"type": "refusal", "category": "safety"}));
    let client = ScriptedClient::new(vec![Ok(reply)]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(
        end,
        TurnEnd::StoppedRefusal(
            "the model's safety classifier declined this turn (safety); nothing from that response was kept or run"
                .to_string()
        )
    );
    assert_eq!(
        store.items,
        vec![user("task")],
        "the refused reply is not in the transcript"
    );
    assert_eq!(meta["turn"], 1);
    assert_eq!(meta["model_calls"], 1);
    let journal = journal(dir.path());
    let refusal = journal
        .iter()
        .find(|line| line["kind"] == json!("refusal"))
        .expect("a refusal journal line");
    assert_eq!(refusal["details"]["category"], json!("safety"));
    assert_eq!(refusal["discarded_blocks"], json!(1));
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. one tool call: result item, journal, counters, observer order

#[tokio::test]
async fn one_tool_call_puts_the_result_before_the_status_line() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("tool", vec![user("task")]);
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![bash_call("call1", "echo hi")])),
        Ok(text_reply("done")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let observer = {
        let events = Arc::clone(&events);
        move |kind: &str, _data: Value| events.lock().unwrap().push(kind.to_string())
    };

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    let result = store
        .items
        .iter()
        .position(|item| item["type"] == "function_call_output")
        .expect("a tool result item");
    assert_eq!(store.items[result]["call_id"], "call1");
    let output = store.items[result]["output"].as_str().unwrap();
    assert!(
        output.contains("hi") && output.contains("[exit 0, "),
        "the output is the command's body plus the exit tail: {output}"
    );
    // The status line is appended after the result, never before it.
    let after = &store.items[result + 1];
    assert_eq!(after["role"], "developer");
    assert!(item_text(after).starts_with("[harness] turn 1 |"));

    let records = journal(dir.path());
    let tool_calls: Vec<&Value> = records.iter().filter(|record| record["kind"] == "tool_call").collect();
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0]["tool"], "bash");
    let tool_results: Vec<&Value> = records
        .iter()
        .filter(|record| record["kind"] == "tool_result")
        .collect();
    assert_eq!(tool_results.len(), 1);
    assert_eq!(tool_results[0]["tool"], "bash");
    assert_eq!(tool_results[0]["exit_code"], 0);
    assert_eq!(tool_results[0]["killed"], false);

    assert_eq!(meta["tool_calls"], 1);
    assert_eq!(meta["bash_calls"], 1);

    let events = events.lock().unwrap().clone();
    let start = events.iter().position(|kind| kind == "tool_start").unwrap();
    let finish = events.iter().position(|kind| kind == "tool_end").unwrap();
    assert!(start < finish, "tool_start must precede tool_end: {events:?}");
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. several rounds, until a reply has no tool call

#[tokio::test]
async fn multiple_rounds_until_the_model_stops_calling_tools() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("rounds", vec![user("task")]);
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![bash_call("c1", "echo one")])),
        Ok(calls_reply(vec![bash_call("c2", "echo two")])),
        Ok(text_reply("finished")),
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
    assert_eq!(client.calls(), 3);
    assert_eq!(meta["turn"], 3);
    assert_eq!(meta["model_calls"], 3);
    assert_eq!(meta["tool_calls"], 2);
    assert_eq!(meta["bash_calls"], 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. an incomplete reply is not a decision to stop: the loop calls the model again (agent.Agent.run_turn)

#[tokio::test]
async fn an_incomplete_reply_makes_the_loop_call_again() {
    let (dir, mut store, mut meta, cfg) = init("incomplete", vec![user("task")]);
    let client = ScriptedClient::new(vec![
        Ok(ModelReply {
            items: vec![json!({
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "a partial answer"}],
            })],
            usage: usage(),
            status: "incomplete".to_string(),
            // The reason travels with the reply: the cut-off note has to print it instead of `null`.
            incomplete_details: Some(json!({"reason": "length"})),
            ..ModelReply::default()
        }),
        Ok(ModelReply {
            items: vec![json!({
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": " the rest"}],
            })],
            usage: usage(),
            status: "completed".to_string(),
            ..ModelReply::default()
        }),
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
    // Two calls: the incomplete reply did not end the turn.
    assert_eq!(client.calls(), 2);
    // The note carries the service's reason, not `null` (the field used to be dropped on the way here).
    let note = store
        .items
        .iter()
        .map(item_text)
        .find(|text| text.contains("the model response was cut off"))
        .expect("the cut-off note must be in the transcript");
    assert!(
        note.contains("{\"reason\": \"length\"}") || note.contains("{\"reason\":\"length\"}"),
        "the note must name the cut-off reason, got: {note:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. A-M3-07 (0.2.0): an edit adopted mid-turn replaces what the file held and keeps only the unsaved tail

#[tokio::test]
async fn mid_turn_edit_replaces_the_saved_history_and_keeps_only_the_unsaved_tail() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("midturn", vec![user("task")]);
    // The person edits the transcript between turns: two items, while `saved_len` is still 1.
    let edited_before = json!({"items": [user("edited-a"), user("edited-b")]});
    std::fs::write(dir.path().join("transcript.json"), py_dumps_indent(&edited_before)).unwrap();

    // During the turn, bash replaces the file with a single item. 0.2.0/0.2.2 moved `saved_len` to what the file
    // held when the first edit was adopted (2), so this second adoption takes `items[2:]` — the unsaved tail — and the
    // file's own content replaces `edited-a`/`edited-b`. `edited-b` is gone because the newest edit removed it
    // (`agent.Agent.load_transcript_if_edited`: "What the file now holds, so that a second edit before the next save
    // takes only the items added after it").
    let command = edit_command(&dir.path().join("transcript.json"), "edited-c");
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![bash_call("c1", &command)])),
        Ok(text_reply("seen")),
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
    assert_eq!(meta["transcript_edits"], 2, "two adopted edits");

    // The edit's own content first, then this turn's tail (the function call and its output).
    assert_eq!(item_text(&store.items[0]), "edited-c");
    assert!(
        store
            .items
            .iter()
            .any(|item| item["type"] == "function_call" && item["call_id"] == "c1"),
        "the current turn's call must survive the second adoption: {:?}",
        store.items
    );
    assert!(
        !store.items.iter().any(|item| item_text(item) == "edited-b"),
        "the newest edit replaced the file; items it removed do not come back: {:?}",
        store.items
    );

    // The request after the edit carries the edit's items in front and the tail after them.
    let next = client.request(1);
    assert_eq!(item_text(&next[0]), "edited-c");
    assert!(
        next.iter()
            .any(|item| item["type"] == "function_call" && item["call_id"] == "c1"),
        "the function call must be in the tail: {next:?}"
    );
    assert!(
        !next.iter().any(|item| item_text(item) == "edited-b"),
        "the request must not carry what the newest edit removed: {next:?}"
    );

    let edits: Vec<Value> = journal(dir.path())
        .into_iter()
        .filter(|record| record["kind"] == "transcript_edit")
        .collect();
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0]["when"], "before the call");
    assert_eq!(edits[1]["when"], "mid-turn");

    // `flush_notes()` runs before the status line, so the mid-turn edit warning is a separate item *in front of*
    // the first turn's status line (not after it).
    let note_index = store
        .items
        .iter()
        .rposition(|item| item_text(item).contains("loaded your edited transcript.json"))
        .expect("the edit warning was flushed");
    let status_index = store
        .items
        .iter()
        .position(|item| item_text(item).starts_with("[harness] turn 1 |"))
        .expect("the first turn's status line");
    assert!(
        note_index < status_index,
        "flush_notes must precede append_note(status_line): {:?}",
        store.items
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. A-M3-08: a 400 after an edit rolls back to last_good and surfaces the error

#[tokio::test]
async fn http_400_rolls_back_to_last_good_and_shows_the_error() {
    let (dir, mut store, mut meta, cfg) = init("rollback", vec![user("task")]);
    let last_good = read(&dir.path().join(".state").join("transcript.last_good.json"));

    // The person (or a buggy tool) appends an orphan output. `good = false` because the API has not accepted it.
    store.items = vec![
        user("task"),
        json!({"type": "function_call_output", "call_id": "orphan", "output": "invalid edit"}),
    ];
    store.edited_pending = true;
    save_transcript(&mut store, dir.path(), &mut meta, false).unwrap();
    assert_eq!(
        read(&dir.path().join(".state").join("transcript.last_good.json")),
        last_good,
        "a good=false save must never overwrite last_good"
    );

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
    assert_eq!(client.calls(), 2);
    assert!(
        !store.items.iter().any(|item| item["call_id"] == "orphan"),
        "the rejected edit is gone: {:?}",
        store.items
    );
    assert!(
        store
            .items
            .iter()
            .any(|item| item_text(item).contains("last accepted transcript was restored")),
        "the model must be told the transcript was restored"
    );
    // The rollback itself re-saves with the upstream default `good=True` (`agent.Agent.run_turn`), which is safe because it
    // writes back exactly what it read; test 14 pins that byte-level behaviour. What must never happen is the orphan
    // edit becoming the last accepted context.
    let restored: Value =
        serde_json::from_slice(&read(&dir.path().join(".state").join("transcript.last_good.json"))).unwrap();
    assert!(
        !restored["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["call_id"] == "orphan"),
        "last_good must not contain the rejected edit: {restored}"
    );
    assert_eq!(item_text(&restored["items"][0]), "task");
    assert!(
        client
            .request(1)
            .iter()
            .any(|item| item_text(item).contains("No matching tool call for orphan")),
        "the error text must reach the model"
    );
    assert_eq!(meta["model_calls"], 1, "the failed call is not accounted");
    assert!(kinds(&journal(dir.path())).iter().any(|k| k == "transcript_revert"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 7. cancellation: Cancelled and no result.md

#[tokio::test]
async fn cancel_returns_cancelled_and_writes_no_result_md() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("cancel", vec![user("task")]);
    let client = ScriptedClient::new(vec![Ok(calls_reply(vec![bash_call("c1", "echo hi")]))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let cancel = CancellationToken::new();
    let observer = {
        let cancel = cancel.clone();
        move |kind: &str, _data: Value| {
            if kind == "tool_start" {
                cancel.cancel();
            }
        }
    };

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        ctx.io.cancel = Some(cancel.clone());
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Cancelled);
    assert!(!dir.path().join("log").join("result.md").exists());
    assert!(
        !store.items.iter().any(|item| item["type"] == "function_call_output"),
        "a cancelled command gives the model no output"
    );
    assert_eq!(meta["bash_calls"], 0, "a cancelled command is not counted");
}

// ---------------------------------------------------------------------------------------------------------------------
// 8. save_transcript before save_meta: the persisted sha matches the persisted bytes

#[tokio::test]
async fn meta_transcript_sha_matches_the_bytes_on_disk() {
    let (dir, mut store, mut meta, cfg) = init("sha", vec![user("task")]);
    let client = ScriptedClient::new(vec![Ok(text_reply("sha check"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    let transcript = read(&dir.path().join("transcript.json"));
    let meta_on_disk: Value = serde_json::from_slice(&read(&dir.path().join(".state").join("meta.json"))).unwrap();
    assert_eq!(
        meta_on_disk["transcript_sha"].as_str().unwrap(),
        sha(&transcript),
        "save_meta must run after save_transcript, or it persists the previous turn's hash"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 9. A-M3-11: one retry budget, reset for every model call

#[tokio::test]
async fn retry_budget_is_shared_and_reset_per_model_call() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, mut cfg) = init("retry", vec![user("task")]);
    cfg["retry_budget_s"] = json!(0.25);
    let stream_failure = || {
        Err(ModelFailure {
            message: "stream interrupted".to_string(),
            status: 0,
            body: String::new(),
            code: None,
            layer: "stream".to_string(),
            retry_after: None,
            retried_s: 0.0,
        })
    };
    // One retry costs 0.2 s, the second 0.4 s: with a 0.25 s budget, each call may retry exactly once. If the
    // accumulator were shared *across* calls, the second call's first retry would be refused and the turn would
    // fail instead of reaching the final reply.
    let client = ScriptedClient::new(vec![
        stream_failure(),
        Ok(calls_reply(vec![bash_call("c1", "echo hi")])),
        stream_failure(),
        Ok(text_reply("done")),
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
    assert_eq!(client.calls(), 4, "two model calls, each retried once");
    assert_eq!(meta["model_calls"], 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 10. the primitive behind A-M3-08: good=false never becomes last_good

#[test]
fn good_false_save_does_not_overwrite_last_good() {
    let dir = TempDir::new("good-false");
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items: vec![user("accepted")],
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let accepted = read(&dir.path().join(".state").join("transcript.last_good.json"));

    store.items = vec![user("unaccepted")];
    save_transcript(&mut store, dir.path(), &mut meta, false).unwrap();

    assert_eq!(
        read(&dir.path().join(".state").join("transcript.last_good.json")),
        accepted
    );
    let disk: Value = serde_json::from_slice(&read(&dir.path().join("transcript.json"))).unwrap();
    assert_eq!(disk["items"][0]["content"][0]["text"], "unaccepted");
}

// ---------------------------------------------------------------------------------------------------------------------
// 11. every journal line carries the turn it happened on (`agent.Agent.journal`)

#[tokio::test]
async fn every_journal_line_carries_the_turn_it_happened_on() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("turn-field", vec![user("task")]);
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![bash_call("c1", "echo one")])),
        Ok(calls_reply(vec![bash_call("c2", "echo two")])),
        Ok(text_reply("done")),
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

    let records = journal(dir.path());
    // The loop owns `meta["turn"]`; the journal signature only takes plain fields, so the loop must pass the turn
    // through on every event. A constant 0 (the old default) is exactly the bug this pins.
    for record in &records {
        let turn = record["turn"].as_u64().unwrap_or_else(|| {
            panic!("journal line has no numeric turn: {record}");
        });
        assert!((1..=3).contains(&turn), "turn out of range: {record}");
    }
    let tool_results: Vec<u64> = records
        .iter()
        .filter(|record| record["kind"] == "tool_result")
        .map(|record| record["turn"].as_u64().unwrap())
        .collect();
    assert_eq!(tool_results, vec![1, 2], "each result belongs to its own turn");
    let calls: Vec<u64> = records
        .iter()
        .filter(|record| record["kind"] == "tool_call")
        .map(|record| record["turn"].as_u64().unwrap())
        .collect();
    assert_eq!(calls, vec![1, 2]);
    let assistant = records
        .iter()
        .find(|record| record["kind"] == "assistant")
        .expect("an assistant line");
    assert_eq!(assistant["turn"], 3, "the final reply happened on turn 3");
    // `tool_result`'s two numbers are measurements, not constants (`agent.Agent.tool_bash`).
    let result = records.iter().find(|record| record["kind"] == "tool_result").unwrap();
    assert!(result["duration_s"].as_f64().unwrap() > 0.0, "{result}");
    assert_eq!(
        result["chars"],
        "one\n".len(),
        "chars excludes the [exit …] tail: {result}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 12. `tool_output_max_chars` comes from the config (`agent.Agent.tool_bash`)

#[tokio::test]
async fn the_tool_output_budget_comes_from_the_config() {
    let _gate = bash_gate();
    let (dir, mut store, mut meta, mut cfg) = init("output-budget", vec![user("task")]);
    cfg["tool_output_max_chars"] = json!(50);
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![bash_call("c1", r#"printf 'y%.0s' {1..200}; echo"#)])),
        Ok(text_reply("done")),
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

    let output = store
        .items
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .and_then(|item| item["output"].as_str())
        .expect("a tool result item");
    assert!(
        output.contains("chars truncated"),
        "the config budget must cut the output: {output}"
    );
    assert!(output.chars().count() < 300, "a 50-character budget: {output}");

    // The journal still reports the untruncated body length, like `agent.Agent.journal`.
    let result = journal(dir.path())
        .into_iter()
        .find(|record| record["kind"] == "tool_result")
        .expect("a tool_result line");
    assert_eq!(result["chars"], 201);
}

// ---------------------------------------------------------------------------------------------------------------------
// 13. a command that cannot be prepared is `tool_error`, not a normal result (`agent.Agent.run_turn`)

#[tokio::test]
async fn a_command_that_cannot_be_prepared_is_a_tool_error() {
    let (dir, mut store, mut meta, mut cfg) = init("tool-error", vec![user("task")]);
    // A regular file where the workdir should be: `create_dir_all` fails before anything can run.
    let blocker = dir.path().join("work-is-a-file");
    std::fs::write(&blocker, "not a directory").unwrap();
    cfg["workdir"] = json!(blocker.display().to_string());

    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![bash_call("c1", "echo hi")])),
        Ok(text_reply("done")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };
    // The turn continues: a tool error is the model's to see, not a crash.
    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2);

    let kinds = kinds(&journal(dir.path()));
    assert!(kinds.iter().any(|kind| kind == "tool_error"), "kinds={kinds:?}");
    assert!(
        !kinds.iter().any(|kind| kind == "tool_result"),
        "a failed launch has no exit code to report: {kinds:?}"
    );
    let entries: Vec<Value> = journal(dir.path())
        .into_iter()
        .filter(|record| record["kind"] == "tool_error")
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["tool"], "bash");

    let output = store
        .items
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .and_then(|item| item["output"].as_str())
        .expect("a tool result item");
    assert!(
        output.starts_with("bash: the tool call failed ("),
        "the model sees the failure text: {output}"
    );
    assert!(!output.contains("[exit 127"), "no fake exit tail: {output}");
    assert_eq!(meta["bash_calls"], 0, "a command that never ran is not counted");
}

// ---------------------------------------------------------------------------------------------------------------------
// 14. A-M3-08: the rollback saves with the default `good=True` (`agent.Agent.run_turn`), so `last_good` is re-serialised

#[tokio::test]
async fn http_400_rollback_resaves_last_good_like_upstream() {
    let (dir, mut store, mut meta, cfg) = init("rollback-good", vec![user("task")]);
    let last_good_path = dir.path().join(".state").join("transcript.last_good.json");

    // The edit the API will reject: a user item plus an orphan output, saved without blessing it.
    store.items = vec![
        user("task"),
        json!({"type": "function_call_output", "call_id": "orphan", "output": "invalid edit"}),
    ];
    store.edited_pending = true;
    save_transcript(&mut store, dir.path(), &mut meta, false).unwrap();

    // A `last_good` copy in a byte form `write_json` would never produce (compact, no indent). The upstream rollback
    // re-saves with `good=True`, which copies the restored `transcript.json` over this file; `good=False` leaves the
    // compact bytes untouched, so the two implementations are distinguishable by exactly one assertion.
    let compact = serde_json::to_vec(&json!({"items": [user("task")]})).unwrap();
    std::fs::write(&last_good_path, &compact).unwrap();

    // The first call rejects the edit; the second is an effort 400, which no recovery branch rewrites, so
    // `run_turn` returns before its end-of-turn `save_transcript` could promote anything.
    let client = ScriptedClient::new(vec![
        Err(ModelFailure::http(
            400,
            "{\"error\":{\"message\":\"No matching tool call for orphan\"}}",
        )),
        Err(ModelFailure::http(
            400,
            "{\"error\":{\"message\":\"invalid reasoning_effort\"}}",
        )),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };
    assert!(result.is_err(), "the second failure ends the turn");

    let restored = read(&last_good_path);
    assert_eq!(
        restored,
        read(&dir.path().join("transcript.json")),
        "the rollback must re-save last_good from what it restored"
    );
    assert_ne!(restored, compact, "good=true rewrites the last_good file");
    let parsed: Value = serde_json::from_slice(&restored).unwrap();
    assert!(
        !parsed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["call_id"] == "orphan"),
        "last_good must never contain the rejected edit: {parsed}"
    );
    assert!(kinds(&journal(dir.path()))
        .iter()
        .any(|kind| kind == "transcript_revert"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 15. R-09: `max_turns` is the budget of one run, not of the session (`agent.Agent.submit`)

#[tokio::test]
async fn max_turns_budgets_this_run_instead_of_the_session() {
    // A resumed session: `meta["turn"]` is already 7 when the run starts. With `max_turns = 2` this run still gets
    // its own two turns; the old session-wide check (`meta["turn"] >= max_turns`) returned `TurnsExhausted` before
    // the first call. `meta["turn"]` keeps accumulating across runs: it reaches 9, not 2.
    let (dir, mut store, mut meta, cfg) = init("max-turns-run", vec![user("task")]);
    meta["turn"] = json!(7);
    let mut cfg = cfg;
    cfg["max_turns"] = json!(2);

    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![json!({
            "type": "function_call", "call_id": "c1", "name": "no_such_tool", "arguments": "{}",
        })])),
        Ok(text_reply("done")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied, "the resumed run must get a fresh budget");
    assert_eq!(meta["turn"], 9, "the session-wide counter keeps accumulating");
    assert_eq!(client.calls(), 2);
}

#[tokio::test]
async fn max_turns_still_exhausts_after_that_many_turns_of_the_run() {
    let (dir, mut store, mut meta, cfg) = init("max-turns-exhaust", vec![user("task")]);
    meta["turn"] = json!(5);
    let mut cfg = cfg;
    cfg["max_turns"] = json!(2);

    // Two tool-call replies: both iterations run, the third is over the run's budget.
    let tool_call = || {
        Ok(calls_reply(vec![json!({
            "type": "function_call", "call_id": "c1", "name": "no_such_tool", "arguments": "{}",
        })]))
    };
    let client = ScriptedClient::new(vec![tool_call(), tool_call()]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::TurnsExhausted);
    assert_eq!(meta["turn"], 7, "5 + the run's 2 turns");
    assert_eq!(client.calls(), 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 16. R-10: a rejected edit is recognised by status *and* text, and the note names the reason

/// A failure as `ModelClient` reports it. A 200 is a stream failure, so it belongs to the stream retry layer.
fn model_failure(status: u16, body: &str, code: Option<&str>) -> ModelFailure {
    ModelFailure {
        message: format!("HTTP {status}: {body}"),
        status,
        body: body.to_string(),
        code: code.map(str::to_string),
        layer: if status == 200 { "stream" } else { "request" }.to_string(),
        retry_after: None,
        retried_s: 0.0,
    }
}

/// The A-M3-08 setup: an edited transcript that has not been accepted, with the previous `last_good` intact.
fn edited_transcript(tag: &str) -> (TempDir, TranscriptStore, Value, Value) {
    let (dir, mut store, mut meta, cfg) = init(tag, vec![user("task")]);
    store.items = vec![
        user("task"),
        json!({"type": "function_call_output", "call_id": "orphan", "output": "invalid edit"}),
    ];
    store.edited_pending = true;
    save_transcript(&mut store, dir.path(), &mut meta, false).unwrap();
    (dir, store, meta, cfg)
}

#[tokio::test]
async fn http_422_rolls_back_when_the_body_names_the_content_and_a_schema_error() {
    let (dir, mut store, mut meta, cfg) = edited_transcript("rollback-422");
    let body = "{\"error\":{\"message\":\"Invalid body for input[0].content: invalid type: string, \
                expected an array of content parts\"}}";
    let client = ScriptedClient::new(vec![Err(model_failure(422, body, None)), Ok(text_reply("recovered"))]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2, "the rollback continues instead of ending the turn");
    let restored: Value =
        serde_json::from_slice(&read(&dir.path().join(".state").join("transcript.last_good.json"))).unwrap();
    assert!(!restored["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["call_id"] == "orphan"));
    let note = store
        .items
        .iter()
        .find(|item| item_text(item).contains("rejected your edited transcript"))
        .expect("the model must be told the transcript was restored");
    assert_eq!(
        item_text(note),
        format!(
            "[harness] the API rejected your edited transcript (HTTP 422); the last accepted transcript was \
             restored. Error: {body}"
        )
    );
    assert!(kinds(&journal(dir.path()))
        .iter()
        .any(|kind| kind == "transcript_revert"));
}

#[tokio::test]
async fn http_422_with_only_one_of_the_two_signals_does_not_roll_back() {
    // "input[0].content" without a schema error: names a field but not a fault an edit could have caused.
    for body in [
        "{\"error\":{\"message\":\"input[0].content is not accepted by this model\"}}",
        // A schema error without a content path: a tool definition or a model setting, not the history.
        "{\"error\":{\"message\":\"tools[0]: missing field `name`\"}}",
    ] {
        let (dir, mut store, mut meta, cfg) = edited_transcript("rollback-422-no");
        let client = ScriptedClient::new(vec![Err(model_failure(422, body, None))]);
        let mut notes = Vec::new();
        let clock = || T0 + 90.0;

        let result = {
            let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
            let clock_fn: &dyn Fn() -> f64 = &clock;
            ctx.io.clock = Some(clock_fn);
            run_turn(&mut ctx).await
        };

        let failure = result.expect_err("a 422 without both signals is a plain failure");
        assert_eq!(failure.status, 422);
        assert_eq!(client.calls(), 1);
        assert!(
            !store
                .items
                .iter()
                .any(|item| item_text(item).contains("rejected your edited transcript")),
            "no rollback note: {body}"
        );
        assert!(!kinds(&journal_or_empty(dir.path()))
            .iter()
            .any(|kind| kind == "transcript_revert"));
    }
}

#[tokio::test]
async fn stream_validation_of_the_edit_rolls_back_with_the_stream_reason() {
    let (dir, mut store, mut meta, cfg) = edited_transcript("rollback-stream");
    let body = "{\"error\":{\"message\":\"No tool call found for function call output with call_id call_1\"}}";
    // `validation_error` on a 200 is retryable under the stream rule, so this also proves the loop does not burn
    // the retry budget before the recovery branch can run: a retry would consume the next reply and never revert.
    let client = ScriptedClient::new(vec![
        Err(model_failure(200, body, Some("validation_error"))),
        Ok(text_reply("recovered")),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let observed = Arc::new(Mutex::new(Vec::new()));

    let end = {
        let observer = {
            let observed = Arc::clone(&observed);
            move |kind: &str, _data: Value| observed.lock().unwrap().push(kind.to_string())
        };
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2);
    assert!(
        !observed.lock().unwrap().iter().any(|kind| kind == "retry"),
        "a stream validation rejection of the edit must not be retried"
    );
    let note = store
        .items
        .iter()
        .find(|item| item_text(item).contains("rejected your edited transcript"))
        .expect("the model must be told the transcript was restored");
    assert_eq!(
        item_text(note),
        format!(
            "[harness] the API rejected your edited transcript (stream validation); the last accepted \
             transcript was restored. Error: {body}"
        )
    );
    assert!(kinds(&journal(dir.path()))
        .iter()
        .any(|kind| kind == "transcript_revert"));
}

#[tokio::test]
async fn a_200_stream_failure_with_another_code_is_not_a_rejected_edit() {
    let (dir, mut store, mut meta, cfg) = edited_transcript("rollback-stream-code");
    let unpaired = "{\"error\":{\"message\":\"No tool call found for function call output with call_id c1\"}}";
    let client = ScriptedClient::new(vec![
        Err(model_failure(200, unpaired, Some("server_error"))),
        // The retry (a capacity code is retryable) gets an effort 400, which ends the turn.
        Err(model_failure(
            400,
            "{\"error\":{\"message\":\"invalid reasoning_effort\"}}",
            None,
        )),
    ]);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };

    assert!(result.is_err());
    assert_eq!(
        client.calls(),
        2,
        "the 200 failure itself is retried, it is not a rejected edit"
    );
    assert!(
        !store
            .items
            .iter()
            .any(|item| item_text(item).contains("rejected your edited transcript")),
        "the code gate must keep the rollback closed"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 17. R-11: a rejected image is stripped from the transcript, and the note names the real status

/// A scripted model that also strips image parts, the way `SendClient` delegates to
/// `freehand_providers::cleanup::Cleanup`. `strip` false reports "nothing removed", which is what the loop must treat
/// as "no recovery possible".
struct ImageClient {
    inner: ScriptedClient,
    strip: bool,
}

impl ImageClient {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>, strip: bool) -> Self {
        Self {
            inner: ScriptedClient::new(script),
            strip,
        }
    }

    fn calls(&self) -> usize {
        self.inner.calls()
    }

    #[allow(dead_code)] // only the image cases read the recorded request
    fn request(&self, index: usize) -> Vec<Value> {
        self.inner.request(index)
    }
}

impl ModelClient for ImageClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.inner.call(items, cfg)
    }

    fn strip_images(&self, items: &mut [Value]) -> usize {
        if !self.strip {
            return 0;
        }
        let mut removed = 0;
        for item in items.iter_mut() {
            let Some(content) = item.get("content").and_then(Value::as_array).cloned() else {
                continue;
            };
            let mut kept = Vec::with_capacity(content.len());
            for part in content {
                if matches!(
                    part.get("type").and_then(Value::as_str),
                    Some("input_image") | Some("image_url") | Some("image")
                ) {
                    removed += 1;
                    kept.push(json!({"type": "input_text", "text": IMAGE_REMOVED_MARKER}));
                } else {
                    kept.push(part);
                }
            }
            if let Some(map) = item.as_object_mut() {
                map.insert("content".into(), Value::Array(kept));
            }
        }
        removed
    }
}

fn user_with_image(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_text", "text": text},
            {"type": "input_image", "image_url": "data:image/png;base64,AAAA", "detail": "auto"},
        ],
    })
}

#[tokio::test]
async fn http_400_image_rejection_strips_every_image_and_names_the_status() {
    let (dir, mut store, mut meta, cfg) = init("image-400", vec![user_with_image("look at this")]);
    let body = "{\"error\":{\"message\":\"invalid image data: the image could not be decoded\"}}";
    let client = ImageClient::new(
        vec![Err(model_failure(400, body, None)), Ok(text_reply("recovered"))],
        true,
    );
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(
        client.calls(),
        2,
        "the stripped transcript is sent again, not returned as an error"
    );
    assert!(
        !store.items.iter().any(|item| item["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == "input_image"))),
        "every image part must be gone: {:?}",
        store.items
    );
    let note = store
        .items
        .iter()
        .find(|item| item_text(item).contains("rejected an attached image"))
        .expect("the model must be told the images were removed");
    assert_eq!(
        item_text(note),
        format!(
            "[harness] the API rejected an attached image (HTTP 400), so every image attached so far was \
             removed from your transcript. Inspect such files with bash before viewing them. Error: {body}"
        )
    );
    // The marker the provider's strip leaves behind is what the next request carries.
    assert!(store.items.iter().any(|item| item["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|part| part["text"] == IMAGE_REMOVED_MARKER))));
    let strip = journal(dir.path())
        .into_iter()
        .find(|record| record["kind"] == "image_strip")
        .expect("an image_strip journal line");
    assert_eq!(strip["error"], body);
    assert!(dir.path().join("transcript.json").exists());
    assert!(!disk_items(dir.path()).iter().any(|item| item["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|part| part["type"] == "input_image"))));
}

#[tokio::test]
async fn http_422_image_rejection_names_422() {
    let (dir, mut store, mut meta, cfg) = init("image-422", vec![user_with_image("look")]);
    let body = "{\"error\":{\"message\":\"vision is not supported by this model\"}}";
    let client = ImageClient::new(vec![Err(model_failure(422, body, None)), Ok(text_reply("ok"))], true);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    let note = store
        .items
        .iter()
        .find(|item| item_text(item).contains("rejected an attached image"))
        .expect("the note names the actual status");
    assert!(
        item_text(note).starts_with(
            "[harness] the API rejected an attached image (HTTP 422), so every image attached so far was removed"
        ),
        "{}",
        item_text(note)
    );
}

#[tokio::test]
async fn a_200_stream_image_rejection_strips_without_a_status_note() {
    let (dir, mut store, mut meta, cfg) = init("image-200", vec![user_with_image("look")]);
    let body = "{\"error\":{\"message\":\"input_image image_url normalization error\"}}";
    // `invalid_request_error` is not retryable by code, but the image branch must still be reached rather than
    // reported: `image_input_error` suppresses the stream retry and `run_turn` strips.
    let client = ImageClient::new(
        vec![
            Err(model_failure(200, body, Some("invalid_request_error"))),
            Ok(text_reply("ok")),
        ],
        true,
    );
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await.unwrap()
    };

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2);
    assert!(
        !store
            .items
            .iter()
            .any(|item| item_text(item).contains("rejected an attached image")),
        "a 200 stream rejection writes no status note (agent.Agent.run_turn)"
    );
    assert!(!store.items.iter().any(|item| item["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|part| part["type"] == "input_image"))));
    assert!(kinds(&journal(dir.path())).iter().any(|kind| kind == "image_strip"));
}

#[tokio::test]
async fn an_image_rejection_with_nothing_removed_is_a_plain_error() {
    let (dir, mut store, mut meta, cfg) = init("image-none", vec![user_with_image("look")]);
    let body = "{\"error\":{\"message\":\"invalid image data\"}}";
    let client = ImageClient::new(vec![Err(model_failure(400, body, None))], false);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;

    let result = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        run_turn(&mut ctx).await
    };

    let failure = result.expect_err("removing nothing cannot recover the turn");
    assert_eq!(failure.status, 400);
    assert_eq!(client.calls(), 1, "the turn does not continue");
    assert!(!kinds(&journal_or_empty(dir.path()))
        .iter()
        .any(|kind| kind == "image_strip"));
}
