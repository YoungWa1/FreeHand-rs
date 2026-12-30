//! The 0.2.2 agent-side behaviours:
//!
//! * tool calls are saved to `transcript.json` before any of them runs and each result is saved as it finishes
//!   (`save_mid_turn`, `good=False` keeps `transcript.last_good.json` out of it, `meta.props.transcript_sha` stays
//!   fresh);
//! * a mid-turn edit's tail starts at the model call's `step_len`, and the live view drops tail items the edited file
//!   already contains while a rejected edit restores the whole raw tail;
//! * `context_exhausted` responses keep only user input (and a Persistent deadline), never replay or run partial output,
//!   and may force one compaction from the accepted input;
//! * `byok_cost_usd` pricing, the dotted-Claude BYOK table fallback, and configured prices overriding reported costs;
//! * `credit_balance_exhausted` is non-retryable and gets the no-credit sentence;
//! * opening a session locked by another process does not repair its open tool calls;
//! * HTTP 5xx context overflow is not retried even with `Retry-After`.
#![allow(clippy::await_holding_lock)]

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::failure_text::failure_text;
use freehand_agent::transcript::{save_meta, save_transcript, write_json, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use freehand_providers::convert::Api;
use freehand_providers::jsonpy;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

const T0: f64 = 1_800_000_000.0;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-022-{tag}-{}-{nanos}", std::process::id()));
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
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.seen.lock().unwrap().push(items.to_vec());
        let _ = cfg;
        let next = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("the model script ran out of replies");
        Box::pin(async move { next })
    }

    fn retry_after(&self, failure: &ModelFailure) -> Option<f64> {
        failure.retry_after.map(f64::from)
    }

    fn pair_calls(&self, items: &mut Vec<Value>, text: &str) -> usize {
        freehand_providers::cleanup::Cleanup::new(Api::Responses).pair_calls(items, text)
    }

    fn prune_transformations(&self, items: &mut Vec<Value>, entries: &[Value], keep_ids: &[String]) -> usize {
        freehand_providers::cleanup::Cleanup::new(Api::Responses).prune_transformations(items, entries, keep_ids)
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

fn call(name: &str, call_id: &str) -> Value {
    json!({
        "type": "function_call",
        "call_id": call_id,
        "name": name,
        "arguments": "{}",
    })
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

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap_or_default()).unwrap_or(Value::Null)
}

fn transcript_items(dir: &Path) -> Vec<Value> {
    read_json(&dir.join("transcript.json"))
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn sha_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn call_ids(items: &[Value], kind: &str) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some(kind))
        .map(|item| item.get("call_id").and_then(Value::as_str).unwrap_or("").to_string())
        .collect()
}

fn init_turn(tag: &str, items: Vec<Value>) -> (TempDir, TranscriptStore, Value, Value) {
    let dir = TempDir::new(tag);
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items,
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    save_meta(dir.path(), &mut meta, T0).unwrap();
    let cfg = base_cfg(dir.path());
    (dir, store, meta, cfg)
}

// ---------------------------------------------------------------------------------------------------------------------
// save_mid_turn: calls before any run, each result immediately

struct MidSnapshot {
    kind: String,
    name: String,
    items: Vec<Value>,
    meta: Value,
    last_good: Vec<Value>,
    raw_sha: String,
}

#[tokio::test]
async fn mid_turn_saves_calls_first_and_each_result_before_the_next_step() {
    let (dir, mut store, mut meta, cfg) = init_turn("mid-turn-order", vec![user("task")]);
    let snapshots: Arc<Mutex<Vec<MidSnapshot>>> = Arc::new(Mutex::new(Vec::new()));
    let observer_dir = dir.path().to_path_buf();
    let observer_sink = Arc::clone(&snapshots);
    let observer = Arc::new(move |kind: &str, data: Value| {
        if kind != "tool_start" && kind != "tool_end" {
            return;
        }
        let name = data.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        let raw = std::fs::read(observer_dir.join("transcript.json")).unwrap_or_default();
        let items = serde_json::from_slice::<Value>(&raw)
            .ok()
            .and_then(|value| value.get("items").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        let meta = read_json(&observer_dir.join(".state").join("meta.json"));
        let last_good = read_json(&observer_dir.join(".state").join("transcript.last_good.json"))
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        observer_sink.lock().unwrap().push(MidSnapshot {
            kind: kind.to_string(),
            name,
            items,
            meta,
            last_good,
            raw_sha: sha_hex(&raw),
        });
    });
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![call("unknown_one", "c1"), call("unknown_two", "c2")])),
        Ok(text_reply("done")),
    ]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.observer = Some(observer);
        run_turn(&mut ctx).await
    };
    assert_eq!(end.unwrap(), TurnEnd::Replied);

    let snaps = snapshots.lock().unwrap();
    assert_eq!(
        snaps.len(),
        4,
        "two tool_start and two tool_end events: {:?}",
        snaps
            .iter()
            .map(|snap| (snap.kind.as_str(), snap.name.as_str()))
            .collect::<Vec<_>>()
    );
    // Before either call runs, both calls are on disk and no result is.
    let first = &snaps[0];
    assert_eq!(
        (first.kind.as_str(), first.name.as_str()),
        ("tool_start", "unknown_one")
    );
    assert_eq!(call_ids(&first.items, "function_call"), vec!["c1", "c2"]);
    assert!(
        call_ids(&first.items, "function_call_output").is_empty(),
        "{:?}",
        first.items
    );
    assert_eq!(first.last_good.len(), 1, "a mid-turn save must not overwrite last_good");
    assert_eq!(
        first.meta.get("transcript_sha").and_then(Value::as_str),
        Some(first.raw_sha.as_str()),
        "meta.json carries the fresh hash of the mid-turn checkpoint"
    );
    assert_eq!(first.meta.get("transcript_edit_pending"), Some(&json!(false)));

    // The first result is saved before the second call runs.
    let second = &snaps[1];
    assert_eq!(call_ids(&second.items, "function_call_output"), vec!["c1"]);
    assert_eq!(second.last_good.len(), 1);
    let third = &snaps[2];
    assert_eq!(
        (third.kind.as_str(), third.name.as_str()),
        ("tool_start", "unknown_two")
    );
    assert_eq!(
        call_ids(&third.items, "function_call_output"),
        vec!["c1"],
        "c2's result is not there yet"
    );

    let fourth = &snaps[3];
    assert_eq!(call_ids(&fourth.items, "function_call_output"), vec!["c1", "c2"]);
    assert_eq!(fourth.last_good.len(), 1);

    // The accepted turn end promotes the final transcript to last_good.
    let final_items = transcript_items(dir.path());
    assert_eq!(call_ids(&final_items, "function_call_output"), vec!["c1", "c2"]);
    let last_good = read_json(&dir.path().join(".state").join("transcript.last_good.json"));
    assert_eq!(last_good["items"], Value::Array(final_items));
}

// ---------------------------------------------------------------------------------------------------------------------
// step_len and deduplication on a mid-turn edit, and the raw tail restored on rejection

async fn mid_turn_edit_case(mode: &str) {
    let (dir, mut store, mut meta, cfg) = init_turn(&format!("mid-turn-edit-{mode}"), vec![user("first")]);
    let meta_seen: Arc<Mutex<Vec<(String, Value, Vec<Value>)>>> = Arc::new(Mutex::new(Vec::new()));
    let observer_dir = dir.path().to_path_buf();
    let mode = mode.to_string();
    let observer_mode = mode.clone();
    let sink = Arc::clone(&meta_seen);
    let observer = Arc::new(move |kind: &str, data: Value| {
        if kind == "tool_start" && data.get("name").and_then(Value::as_str) == Some("unknown_two") {
            let path = observer_dir.join("transcript.json");
            let mut items = transcript_items(&observer_dir);
            let orphan = json!({
                "type": "function_call_output",
                "call_id": "orphan",
                "output": "invalid edit",
            });
            if observer_mode == "append" {
                items.push(orphan);
            } else {
                items.truncate(1);
                items.push(orphan);
            }
            write_json(&path, &json!({"items": items})).unwrap();
        }
        if kind == "tool_end" && data.get("name").and_then(Value::as_str) == Some("unknown_two") {
            let items = transcript_items(&observer_dir);
            let meta = read_json(&observer_dir.join(".state").join("meta.json"));
            sink.lock().unwrap().push((kind.to_string(), meta, items));
        }
    });
    let rejected = ModelFailure {
        message: "HTTP 400: invalid_request_error".to_string(),
        status: 400,
        body: "messages.1: invalid type".to_string(),
        code: Some("invalid_request_error".to_string()),
        layer: "request".to_string(),
        retry_after: None,
        retried_s: 0.0,
    };
    let client = ScriptedClient::new(vec![
        Ok(calls_reply(vec![call("unknown_one", "c1"), call("unknown_two", "c2")])),
        Err(rejected),
        Ok(text_reply("recovered")),
    ]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.observer = Some(observer);
        run_turn(&mut ctx).await
    };
    assert_eq!(end.unwrap(), TurnEnd::Replied, "{mode}");
    assert_eq!(client.calls(), 3, "{mode}");

    // While the second tool runs, the raw tail starts at step_len (1), so it includes the assistant calls and the
    // first result even though save_mid_turn has moved saved_len past them; the live transcript has no duplicates.
    let recorded = meta_seen.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    let (_, meta, live) = &recorded[0];
    let tail = meta
        .get("transcript_edit_tail")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        tail.len(),
        4,
        "{mode}: raw edit tail should hold c1, c2 and both results: {tail:?}"
    );
    assert_eq!(call_ids(&tail, "function_call"), vec!["c1", "c2"], "{mode}");
    assert_eq!(call_ids(&tail, "function_call_output"), vec!["c1", "c2"], "{mode}");
    if mode == "append" {
        assert_eq!(call_ids(live, "function_call"), vec!["c1", "c2"], "{mode}: {live:?}");
        assert_eq!(
            call_ids(live, "function_call_output"),
            vec!["c1", "orphan", "c2"],
            "{mode}: {live:?}"
        );
        assert_eq!(
            live.len(),
            6,
            "{mode}: no duplicate assistant items or results: {live:?}"
        );
    } else {
        assert_eq!(call_ids(live, "function_call"), vec!["c1", "c2"], "{mode}: {live:?}");
        assert_eq!(
            call_ids(live, "function_call_output"),
            vec!["orphan", "c1", "c2"],
            "{mode}: {live:?}"
        );
    }

    // The 400 rejects the edit: last_good (the initial user item) plus the whole raw tail is restored, the orphan is
    // not part of the conversation, and the turn recovers.
    let journal: Vec<Value> = std::fs::read_to_string(dir.path().join("log").join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        journal
            .iter()
            .filter(|record| record["kind"] == "transcript_revert")
            .count(),
        1,
        "{mode}"
    );
    assert_eq!(
        call_ids(&store.items, "function_call"),
        vec!["c1", "c2"],
        "{mode}: {:?}",
        store.items
    );
    assert_eq!(
        call_ids(&store.items, "function_call_output"),
        vec!["c1", "c2"],
        "{mode}: the orphan edit is gone and both real results remain: {:?}",
        store.items
    );
    assert!(
        !store
            .items
            .iter()
            .any(|item| item.get("call_id").and_then(Value::as_str) == Some("orphan")),
        "{mode}"
    );
    assert_eq!(
        store
            .items
            .iter()
            .filter(|item| item.get("call_id").and_then(Value::as_str) == Some("c1"))
            .count(),
        2,
        "the call and its result appear once each"
    );
    assert!(
        store.items.iter().any(|item| item
            .get("content")
            .is_some_and(|content| content.to_string().contains("recovered"))),
        "{mode}"
    );
    assert!(
        store
            .items
            .iter()
            .any(|item| item.to_string().contains("last accepted transcript was restored")),
        "{mode}"
    );
}

#[tokio::test]
async fn mid_turn_append_edit_dedupes_the_live_view_and_restores_the_raw_tail_on_rejection() {
    mid_turn_edit_case("append").await;
}

#[tokio::test]
async fn mid_turn_rewrite_edit_keeps_the_unsaved_tail_and_restores_it_on_rejection() {
    mid_turn_edit_case("rewrite").await;
}

// ---------------------------------------------------------------------------------------------------------------------
// context_exhausted: partial output is never replayed or run; user input is kept

#[tokio::test]
async fn context_exhausted_keeps_only_user_input_and_runs_no_partial_call() {
    for reason in [
        "context_window_exceeded",
        "context_length_exceeded",
        "model_context_window_exceeded",
    ] {
        let (dir, mut store, mut meta, cfg) = init_turn(&format!("context-stop-{reason}"), vec![user("first")]);
        let reply = ModelReply {
            items: vec![
                user("also this"),
                json!({
                    "type": "function_call",
                    "call_id": "c_partial",
                    "name": "bash",
                    "arguments": jsonpy::dumps(&json!({"command": "printf x > should_not_exist.txt"})),
                }),
                json!({
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "unfinished"}],
                }),
            ],
            usage: usage(),
            status: "incomplete".to_string(),
            incomplete_details: Some(json!({"reason": reason})),
            ..ModelReply::default()
        };
        let client = ScriptedClient::new(vec![Ok(reply)]);
        let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let event_sink = Arc::clone(&events);
        let observer = Arc::new(move |kind: &str, _data: Value| {
            event_sink.lock().unwrap().push(kind.to_string());
        });
        let mut notes = Vec::new();
        let end = {
            let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
            ctx.io.observer = Some(observer);
            run_turn(&mut ctx).await
        };
        match end.unwrap() {
            TurnEnd::ContextFull(summary) => {
                assert!(summary.contains("context no longer fits"), "{reason}: {summary}")
            }
            other => panic!("{reason}: expected context_full, got {other:?}"),
        }
        assert_eq!(client.calls(), 1, "{reason}: the request is never replayed");
        assert_eq!(
            store.items,
            vec![user("first"), user("also this")],
            "{reason}: partial assistant output and the tool call are discarded"
        );
        assert_eq!(meta["model_calls"], 1, "{reason}");
        assert_eq!(meta["tool_calls"], 0, "{reason}");
        assert!(
            !dir.path().join("work").join("should_not_exist.txt").exists(),
            "{reason}"
        );
        assert!(
            !events.lock().unwrap().iter().any(|kind| kind == "tool_start"),
            "{reason}"
        );
        let disk = transcript_items(dir.path());
        assert_eq!(disk, store.items, "{reason}: the accepted input is on disk");
        assert!(
            !disk.iter().any(|item| item.to_string().contains("unfinished")),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn context_exhausted_prunes_reasoning_the_service_removed() {
    let old_reasoning = json!({"type": "reasoning", "id": "r_old", "summary": []});
    let (dir, mut store, mut meta, mut cfg) =
        init_turn("context-stop-prune", vec![user("first"), old_reasoning.clone()]);
    cfg["input_transformations"] = json!([]);
    let reply = ModelReply {
        items: vec![user("also this")],
        usage: usage(),
        status: "incomplete".to_string(),
        incomplete_details: Some(json!({"reason": "context_window_exceeded"})),
        input_transformations: Some(json!([
            {"type": "reasoning", "action": "removed", "id": "r_old"}
        ])),
        ..ModelReply::default()
    };
    let client = ScriptedClient::new(vec![Ok(reply)]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        run_turn(&mut ctx).await
    };
    assert!(matches!(end.unwrap(), TurnEnd::ContextFull(_)));
    assert!(store.items.iter().any(|item| item == &user("also this")));
    assert!(
        !store
            .items
            .iter()
            .any(|item| item.get("id").and_then(Value::as_str) == Some("r_old")),
        "the removed reasoning item is pruned: {:?}",
        store.items
    );
}

#[tokio::test]
async fn context_stop_recovers_from_the_accepted_input() {
    for last in ["ok", "full", "bad_summary", "rejected"] {
        let dir = TempDir::new(&format!("context-recover-{last}"));
        let mut meta = base_meta();
        let history = vec![
            user(&format!("old user request\n{}", "x".repeat(12_000))),
            json!({
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": format!("old progress\n{}", "y".repeat(6_000))}],
            }),
            user(&format!("recent request\n{}", "z".repeat(1_200))),
        ];
        let mut store = TranscriptStore {
            items: history.clone(),
            ..Default::default()
        };
        save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
        save_meta(dir.path(), &mut meta, T0).unwrap();
        let later = json!({"role": "user", "content": [{"type": "input_text", "text": "later input"}]});
        let mut edited = history.clone();
        edited.push(later.clone());
        write_json(&dir.path().join("transcript.json"), &json!({"items": edited})).unwrap();

        let mut cfg = base_cfg(dir.path());
        cfg["max_turns"] = json!(4);
        cfg["compaction"] = json!({"enabled": false, "threshold_tokens": 2000, "keep_recent_tokens": 200});

        let full = || ModelReply {
            items: vec![json!({
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "discard me"}],
            })],
            usage: usage(),
            status: "incomplete".to_string(),
            incomplete_details: Some(json!({"reason": "model_context_window_exceeded"})),
            ..ModelReply::default()
        };
        let rejected = ModelFailure {
            message: "HTTP 400: invalid_request_error".to_string(),
            status: 400,
            body: "{\"error\":{\"type\":\"invalid_request_error\",\"message\":\"messages.1: invalid type\"}}"
                .to_string(),
            code: Some("invalid_request_error".to_string()),
            layer: "request".to_string(),
            retry_after: None,
            retried_s: 0.0,
        };
        let script = match last {
            "bad_summary" => vec![Ok(full()), Ok(full())],
            "ok" => vec![Ok(full()), Ok(text_reply("summary")), Ok(text_reply("ok"))],
            "full" => vec![Ok(full()), Ok(text_reply("summary")), Ok(full())],
            "rejected" => vec![Ok(full()), Ok(text_reply("summary")), Err(rejected)],
            _ => unreachable!(),
        };
        let script_len = script.len();
        let client = ScriptedClient::new(script);
        let mut notes = Vec::new();
        let end = {
            let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
            run_turn(&mut ctx).await
        };
        match last {
            "ok" => assert_eq!(end.unwrap(), TurnEnd::Replied, "{last}"),
            "full" | "bad_summary" => {
                assert!(matches!(end.unwrap(), TurnEnd::ContextFull(_)), "{last}")
            }
            "rejected" => {
                let failure = end.expect_err("the rejected summary is reported");
                assert!(
                    failure
                        .message
                        .contains("The service rejected the compacted conversation"),
                    "{last}: {failure:?}"
                );
            }
            _ => unreachable!(),
        }
        assert_eq!(client.calls(), script_len, "{last}");
        for request in 1..script_len {
            let sent = serde_json::to_string(&client.request(request)).unwrap();
            assert!(
                !sent.contains("discard me"),
                "{last}: request {request} replayed partial output: {sent}"
            );
        }
        let disk_text = std::fs::read_to_string(dir.path().join("transcript.json")).unwrap();
        assert!(
            !disk_text.contains("discard me"),
            "{last}: partial output reached the transcript"
        );
        let expected_calls = if last == "rejected" { 2 } else { script_len };
        assert_eq!(meta["model_calls"], json!(expected_calls), "{last}");

        if last == "rejected" || last == "bad_summary" {
            // The accepted input (the edited history plus the later user message and the loaded note) is what stays.
            assert_eq!(store.items.len(), 5, "{last}: {:?}", store.items);
            assert_eq!(&store.items[..3], history.as_slice(), "{last}");
            assert_eq!(store.items[3], later, "{last}");
            assert!(
                store.items[4]
                    .to_string()
                    .contains("loaded your edited transcript.json (3 -> 4 items)"),
                "{last}: {:?}",
                store.items[4]
            );
            let on_disk = transcript_items(dir.path());
            assert_eq!(on_disk, store.items, "{last}");
            let resumed = Agent::open(dir.path(), base_cfg(dir.path())).unwrap();
            assert!(resumed.resumed, "{last}");
            assert_eq!(resumed.store.items, store.items, "{last}");
            assert!(!resumed.store.edited_pending, "{last}");
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// BYOK pricing and the dotted Claude slug

struct EnvGuard {
    key: String,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &str, value: &Path) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self {
            key: key.to_string(),
            previous,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(&self.key, value),
            None => std::env::remove_var(&self.key),
        }
    }
}

static PRICING_LOCK: Mutex<()> = Mutex::new(());

async fn charge(tag: &str, model: &str, usage: Value, pricing: Option<Value>) -> Value {
    let (dir, mut store, mut meta, mut cfg) = init_turn(tag, vec![user("task")]);
    cfg["model"] = json!(model);
    cfg["pricing_per_token"] = pricing.unwrap_or(Value::Null);
    let reply = ModelReply {
        items: text_reply("ok").items,
        usage,
        status: "completed".to_string(),
        ..ModelReply::default()
    };
    let client = ScriptedClient::new(vec![Ok(reply)]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        run_turn(&mut ctx).await
    };
    assert_eq!(end.unwrap(), TurnEnd::Replied, "{tag}");
    meta
}

#[tokio::test]
async fn byok_pricing_uses_reported_totals_when_no_price_is_configured() {
    let _serial = PRICING_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let empty_home = TempDir::new("pricing-home");
    let _env = EnvGuard::set("FREEHAND_HOME", empty_home.path());

    // A dotted Claude slug finds the hyphenated table entry on a BYOK call with no usable reported upstream cost.
    for cost_details in [Value::Null, json!({"upstream_inference_cost": "unavailable"})] {
        let usage = json!({
            "input_tokens": 10,
            "output_tokens": 2,
            "cost_usd": 0.0,
            "byok_cost_usd": null,
            "cost_details": cost_details,
        });
        let meta = charge("byok-dotted", "anthropic/claude-sonnet-5.5", usage, None).await;
        let expected = 10.0 * 2e-6 + 2.0 * 10e-6;
        let cost = meta["cost_usd"].as_f64().unwrap();
        assert!((cost - expected).abs() < 1e-9, "{cost} != {expected}");
        assert_eq!(meta["cost_known"], json!(true));
    }

    // The router fee alone is not a known total for a model with no price.
    let meta = charge(
        "byok-unknown",
        "unpriced-model-0-2-2",
        json!({"input_tokens": 10, "output_tokens": 2, "cost_usd": 0.00001, "byok_cost_usd": null}),
        None,
    )
    .await;
    assert_eq!(meta["cost_known"], json!(false));
    assert_eq!(meta["cost_usd"], json!(0.0));

    // A reported BYOK zero is a known cost, and beats the built-in table.
    let meta = charge(
        "byok-zero",
        "claude-sonnet-5-5",
        json!({"input_tokens": 10, "output_tokens": 2, "cost_usd": 0.0, "byok_cost_usd": 0.0}),
        None,
    )
    .await;
    assert_eq!(meta["cost_known"], json!(true));
    assert_eq!(meta["cost_usd"], json!(0.0));

    // A non-BYOK dotted Claude slug keeps the cost the service reported (no hyphen fallback without byok).
    for cost in [0.0, 0.00005] {
        let meta = charge(
            "non-byok-dotted",
            "anthropic/claude-sonnet-5.5",
            json!({
                "input_tokens": 10,
                "output_tokens": 2,
                "cost_usd": cost,
                "cost_details": {"upstream_inference_cost": 0.00007},
            }),
            None,
        )
        .await;
        let got = meta["cost_usd"].as_f64().unwrap();
        assert!((got - cost).abs() < 1e-12, "{got} != {cost}");
        assert_eq!(meta["cost_known"], json!(true));
    }

    // An explicit pricing_per_token overrides the router's BYOK total.
    let meta = charge(
        "byok-explicit",
        "anthropic/claude-sonnet-5.5",
        json!({
            "input_tokens": 10,
            "output_tokens": 2,
            "cost_usd": 0.0,
            "byok_cost_usd": 0.00007,
            "cost_details": {"upstream_inference_cost": 0.00007},
        }),
        Some(json!({"output": 0.0001})),
    )
    .await;
    let got = meta["cost_usd"].as_f64().unwrap();
    assert!((got - 0.0002).abs() < 1e-9, "{got} != 0.0002");
}

// ---------------------------------------------------------------------------------------------------------------------
// credit_balance_exhausted and retry policy

#[tokio::test]
async fn empty_credit_balance_in_the_stream_is_not_retried() {
    let (dir, mut store, mut meta, cfg) = init_turn("credit-stream", vec![user("task")]);
    let failure = ModelFailure {
        message: "{\"error\":{\"message\":\"You have no credits remaining.\",\"type\":\"insufficient_quota\",\"code\":\"credit_balance_exhausted\"}}".to_string(),
        status: 200,
        body: "{\"error\":{\"message\":\"You have no credits remaining.\",\"type\":\"insufficient_quota\",\"code\":\"credit_balance_exhausted\"}}".to_string(),
        code: Some("credit_balance_exhausted".to_string()),
        layer: "stream".to_string(),
        retry_after: None,
        retried_s: 0.0,
    };
    let client = ScriptedClient::new(vec![Err(failure)]);
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        run_turn(&mut ctx).await
    };
    let failed = end.expect_err("credit_balance_exhausted is terminal");
    assert_eq!(client.calls(), 1, "one send, no retry");
    let text = failure_text(&failed, &cfg, "openai-responses", None, "/login");
    assert!(text.contains("no credit or quota left"), "{text}");
    assert!(!text.contains("could not be read"), "{text}");
}

#[tokio::test]
async fn http_5xx_context_overflow_is_not_retried_even_with_retry_after() {
    let (dir, mut store, mut meta, mut cfg) = init_turn("overflow-5xx", vec![user("task")]);
    cfg["request_max_retries"] = json!(0);
    cfg["stream_max_retries"] = json!(2);
    let body = r#"{"error":{"message":"maximum context length exceeded"}}"#.to_string();
    let failure = ModelFailure {
        message: format!("HTTP 500: {body}"),
        status: 500,
        body,
        code: None,
        layer: "request".to_string(),
        retry_after: Some(10.0),
        retried_s: 0.0,
    };
    let client = ScriptedClient::new(vec![Err(failure)]);
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let observer = Arc::new(move |kind: &str, _data: Value| sink.lock().unwrap().push(kind.to_string()));
    let mut notes = Vec::new();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.observer = Some(observer);
        run_turn(&mut ctx).await
    };
    assert!(matches!(end.unwrap(), TurnEnd::ContextFull(_)));
    assert_eq!(
        client.calls(),
        1,
        "a context overflow 5xx is never retried, even with Retry-After"
    );
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|kind| kind.as_str() == "retry")
            .count(),
        0
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// locked_elsewhere: a second window does not repair a session that is running elsewhere

fn session_with_open_call(dir: &Path, cfg: &Value) {
    let mut agent = Agent::open(dir, cfg.clone()).unwrap();
    agent.store.items = vec![user("task"), call("unknown_one", "c1")];
    agent.meta = base_meta();
    save_transcript(&mut agent.store, dir, &mut agent.meta, true).unwrap();
    save_meta(dir, &mut agent.meta, T0).unwrap();
}

#[tokio::test]
async fn opening_a_session_running_elsewhere_leaves_its_transcript_alone() {
    let dir = TempDir::new("locked-elsewhere");
    let cfg = base_cfg(dir.path());
    session_with_open_call(dir.path(), &cfg);
    let before = std::fs::read(dir.path().join("transcript.json")).unwrap();

    let holder_agent = Agent::open(dir.path(), cfg.clone()).unwrap();
    let holder = holder_agent.lock_session().expect("holder takes the session lock");
    let mut viewer = Agent::open(dir.path(), cfg.clone()).unwrap();
    assert!(viewer.locked_elsewhere(), "another process holds the session lock");
    let client = Arc::new(ScriptedClient::new(vec![Err(ModelFailure {
        message: "HTTP 400: invalid_request_error".to_string(),
        status: 400,
        body: "invalid_request_error".to_string(),
        code: Some("invalid_request_error".to_string()),
        layer: "request".to_string(),
        retry_after: None,
        retried_s: 0.0,
    })]));
    assert_eq!(
        viewer
            .run_holding_session_lock(Arc::clone(&client) as Arc<dyn ModelClient>)
            .await,
        RunOutcome::Error
    );
    let sent = client.request(0);
    assert_eq!(call_ids(&sent, "function_call"), vec!["c1"]);
    assert!(call_ids(&sent, "function_call_output").is_empty(), "{sent:?}");
    assert_eq!(std::fs::read(dir.path().join("transcript.json")).unwrap(), before);
    drop(holder);

    // Without another holder the same resume repairs the open call before the first request.
    let mut owner = Agent::open(dir.path(), cfg.clone()).unwrap();
    assert!(!owner.locked_elsewhere());
    let client = Arc::new(ScriptedClient::new(vec![Err(ModelFailure {
        message: "HTTP 400: invalid_request_error".to_string(),
        status: 400,
        body: "invalid_request_error".to_string(),
        code: Some("invalid_request_error".to_string()),
        layer: "request".to_string(),
        retry_after: None,
        retried_s: 0.0,
    })]));
    assert_eq!(
        owner
            .run_holding_session_lock(Arc::clone(&client) as Arc<dyn ModelClient>)
            .await,
        RunOutcome::Error
    );
    let sent = client.request(0);
    assert_eq!(call_ids(&sent, "function_call_output"), vec!["c1"], "{sent:?}");
    let output = sent
        .iter()
        .find(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
        .and_then(|item| item.get("output"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(output.starts_with("[harness] this tool call has no result"), "{output}");
    let after = transcript_items(dir.path());
    assert_eq!(call_ids(&after, "function_call_output"), vec!["c1"]);
}

// ---------------------------------------------------------------------------------------------------------------------
// resume repair happens before submit appends the person's message

struct PlainClient;

impl ModelClient for PlainClient {
    fn call<'a>(
        &'a self,
        _items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        Box::pin(async { Err(ModelFailure::new("not called")) })
    }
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

fn assert_resume_repair_then_user(agent: &Agent, dir: &Path, message: &str) {
    let items = &agent.store.items;
    assert_eq!(items.len(), 5, "{items:?}");
    assert_eq!(call_ids(items, "function_call"), vec!["c1"]);
    assert_eq!(call_ids(items, "function_call_output"), vec!["c1"]);
    let output = items
        .iter()
        .find(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
        .and_then(|item| item.get("output"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        output.starts_with("[harness] this tool call has no result: the agent process stopped before it returned"),
        "{output}"
    );
    assert!(
        items[3].to_string().contains("[harness] 1 tool call(s) had no result"),
        "the harness note must precede the user message: {items:?}"
    );
    assert_eq!(items[4].get("role").and_then(Value::as_str), Some("user"));
    assert_eq!(item_text(&items[4]), message);
    assert_eq!(transcript_items(dir), *items, "the transcript on disk matches");
    let journal: Vec<Value> = std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let repair = journal
        .iter()
        .position(|record| record["kind"] == "tool_result_repair")
        .expect("the repair is journaled");
    let user = journal
        .iter()
        .position(|record| record["kind"] == "user" && record["text"] == message)
        .expect("the user message is journaled");
    assert!(repair < user, "tool_result_repair must precede user: {journal:?}");
    assert_eq!(
        journal
            .iter()
            .filter(|record| record["kind"] == "tool_result_repair")
            .count(),
        1
    );
    // Calling start (or submit/run_loop) again repairs nothing twice.
    let before = agent.store.items.clone();
    let before_len = journal.len();
    let mut repeated = Agent::open(dir, base_cfg(dir)).unwrap();
    assert!(repeated.start());
    assert_eq!(repeated.store.items, before);
    let after_journal: Vec<Value> = std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(after_journal.len(), before_len, "the repair is idempotent");
}

#[test]
fn resumed_submit_repairs_open_calls_before_the_person_message() {
    let dir = TempDir::new("repair-submit-client");
    let cfg = base_cfg(dir.path());
    session_with_open_call(dir.path(), &cfg);
    let mut agent = Agent::open(dir.path(), cfg).unwrap();
    assert!(agent.resumed);
    // A wrapper whose client does not override `pair_calls` (like the CLI's HeadlessSpecClient): the repair must
    // still use the session's configured provider transcript format.
    agent.client = Some(Arc::new(PlainClient));
    agent.submit("recover after interrupted bash").unwrap();
    assert_resume_repair_then_user(&agent, dir.path(), "recover after interrupted bash");
}

#[test]
fn client_less_submit_repairs_and_flushes_the_note_before_the_person_message() {
    let dir = TempDir::new("repair-submit-live");
    let cfg = base_cfg(dir.path());
    session_with_open_call(dir.path(), &cfg);
    let mut agent = Agent::open(dir.path(), cfg).unwrap();
    assert!(agent.resumed);
    // The terminal's live path holds the lock and submits before it builds the client.
    let _lock = agent.lock_session().expect("session lock");
    agent
        .submit_keeping_cancel_with_images("recover live", Vec::new())
        .unwrap();
    assert_resume_repair_then_user(&agent, dir.path(), "recover live");
}
