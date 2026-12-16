//! The data path REVIEW-2 §2.2/§3.2 flagged as silently dropped: `incomplete_details`, `refusal`, `stop_reason`
//! and `model` used to be computed by the provider layer and thrown away before the loop saw them.
//!
//! These are the loop-side assertions. They drive one turn with a scripted reply that carries the fields and then
//! read the journal, which is where `Agent.account` (`agent.Agent.account`) actually records them.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::transcript::{save_transcript, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use serde_json::{json, Value};

const T0: f64 = 1_800_000_000.0;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-review2-{tag}-{}-{nanos}", std::process::id()));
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

struct ScriptedClient {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
}

impl ScriptedClient {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
        }
    }
}

impl ModelClient for ScriptedClient {
    fn call<'a>(
        &'a self,
        _items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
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

fn user(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    })
}

fn base_meta() -> Value {
    json!({
        "turn": 0, "model_calls": 0, "input_tokens": 0, "cached_tokens": 0,
        "cache_write_tokens": 0, "output_tokens": 0, "reasoning_tokens": 0,
        "cost_usd": 0.0, "last_context_tokens": 0, "throttle_waits": 0,
        "tool_calls": 0, "bash_calls": 0, "patches": 0, "images": 0,
        "restarts": 0, "crashes": 0, "transcript_edits": 0, "config_reloads": 0,
        "prompt_reloads": 0, "cost_known": true, "t0": T0, "status": "running",
    })
}

fn base_cfg() -> Value {
    json!({
        "model": "requested-model",
        "provider": "openai-responses",
        "bash_timeout_s": 20,
        "status_line": true,
        "max_turns": 1000,
        "keep_reasoning_items": true,
        "pricing_per_token": {"input": 1e-5, "cached_input": 1e-6, "output": 5e-5},
    })
}

fn init(tag: &str) -> (TempDir, TranscriptStore, Value, Value) {
    let dir = TempDir::new(tag);
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items: vec![user("task")],
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    (dir, store, meta, base_cfg())
}

fn journal(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

// 1. `incomplete_details` reaches the journal as the reason (not `null`), and the reply's own `model` wins.
#[tokio::test]
async fn model_call_journal_carries_incomplete_reason_and_answered_model() {
    let (dir, mut store, mut meta, cfg) = init("fields");
    let client = ScriptedClient::new(vec![
        Ok(ModelReply {
            items: vec![json!({
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "partial"}],
            })],
            usage: usage(),
            status: "incomplete".to_string(),
            incomplete_details: Some(json!({"reason": "length"})),
            model: Some("served-model".to_string()),
            ..ModelReply::default()
        }),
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
    let calls: Vec<&Value> = records.iter().filter(|record| record["kind"] == "model_call").collect();
    assert_eq!(calls.len(), 2, "one journal line per model call");

    // `agent.Agent.account`: `incomplete=resp.get("incomplete_details")` — the reason object, not a boolean.
    assert_eq!(
        calls[0]["incomplete"],
        json!({"reason": "length"}),
        "the cut-off reason must survive into the journal: {:?}",
        calls[0]
    );
    // `agent.Agent.journal`: the journal names the model the service answered with ...
    assert_eq!(calls[0]["model"], "served-model");
    // ... while `request_model` remains the name this call priced.
    assert_eq!(calls[0]["request_model"], "requested-model");

    // The cut-off note carries the real content too, not `null`.
    let note = store
        .items
        .iter()
        .filter_map(|item| item["content"][0]["text"].as_str())
        .find(|text| text.contains("the model response was cut off"))
        .expect("the cut-off note must be in the transcript");
    assert!(note.contains("length"), "the note must name the reason: {note:?}");

    // `agent.Agent.account`: `model=resp.get("model")` with no fallback — a reply that reports none is journaled as `null`,
    // exactly as the Python runtime does (the `request_model` above still names what was asked for).
    assert_eq!(calls[1]["model"], Value::Null);
    assert_eq!(calls[1]["incomplete"], Value::Null);
}
