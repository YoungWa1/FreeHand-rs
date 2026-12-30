//! Review #33 follow-up — measure the per-turn transcript write amplification of a typical session.
//!
//! The task is a real headless `Agent` run driven by a scripted model: **one user task, two loop turns, one tool
//! call** (turn 1 asks for a tool, turn 2 gives the final answer), followed by the production `finish()` bookkeeping
//! that `headless.rs` performs. The tool is `no_such_tool` on purpose: the write pattern does not depend on which
//! tool runs, and an unknown tool keeps the measurement independent of Git Bash / the OS sandbox.
//!
//! The counters live in `freehand_session::transcript` at the only place payload bytes reach
//! `freehand_core::fsutil::write_atomic` (`write_json` / `write_items` -> `write_raw`). They count `transcript.json`
//! and `meta.json` (plus a compaction archive if one were written; none is here), not the zero-payload `last_good`
//! hard link. `skipped_write_stats()` counts the `save_transcript` calls whose bytes were already on disk: adding
//! those to `write_stats()` gives exactly what the unconditional writer would have done, i.e. the "before" column.
//!
//! This file is its own integration-test binary so the process-wide counters cannot race other tests.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::transcript::{reset_write_stats, skipped_write_stats, write_stats};
use freehand_agent::turn::{ModelClient, ModelFailure, ModelReply};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

const T0: f64 = 1_800_000_000.0;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-r12-measure-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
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
    dir: PathBuf,
    /// `(transcript_len, meta_len)` as seen from inside each model call, i.e. before that call's end-of-turn save.
    snapshots: Mutex<Vec<(u64, u64)>>,
}

impl ScriptedClient {
    fn new(dir: &Path, script: Vec<Result<ModelReply, ModelFailure>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            dir: dir.to_path_buf(),
            snapshots: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn snapshots(&self) -> Vec<(u64, u64)> {
        self.snapshots.lock().unwrap().clone()
    }
}

impl ModelClient for ScriptedClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.seen.lock().unwrap().push(items.to_vec());
        let len = |path: PathBuf| std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        self.snapshots.lock().unwrap().push((
            len(self.dir.join("transcript.json")),
            len(self.dir.join(".state").join("meta.json")),
        ));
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

fn tool_call_reply() -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": "c1",
            "name": "no_such_tool",
            "arguments": "{}",
        })],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn cfg(dir: &Path) -> Value {
    json!({
        "model": "fake-model",
        "provider": "openai-responses",
        "workdir": dir.join("work").display().to_string(),
        "status_line": true,
        "max_turns": 1000,
        "keep_reasoning_items": true,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn typical_two_turn_headless_session_write_amplification() {
    let dir = TempDir::new("two-turn");
    std::fs::write(dir.path.join("task.md"), "do it").unwrap();
    let mut agent = Agent::open(&dir.path, cfg(&dir.path)).unwrap();
    // Fixed clock and t0 so status-line text and `elapsed_s` are deterministic (sizes are then exact, not ranges).
    let clock: Arc<dyn Fn() -> f64 + Send + Sync> = Arc::new(|| T0 + 90.0);
    agent.clock = Some(clock);
    agent.meta["t0"] = json!(T0);

    let client = Arc::new(ScriptedClient::new(
        &dir.path,
        vec![Ok(tool_call_reply()), Ok(text_reply("all done"))],
    ));

    // Nothing has been written yet (`Agent::open` only loads); start the measured window here.
    reset_write_stats();
    let outcome = agent.run(client.clone()).await;
    let after_run = write_stats();
    let after_run_skipped = skipped_write_stats();
    let meta_after_run = std::fs::metadata(dir.path.join(".state").join("meta.json"))
        .unwrap()
        .len();
    let summary = agent.last_summary.clone();
    agent.finish(&outcome, &summary).unwrap();
    let after_finish = write_stats();
    let after_finish_skipped = skipped_write_stats();

    // ---- the session really is the intended shape ------------------------------------------------------------------
    assert_eq!(outcome, RunOutcome::Done);
    assert_eq!(client.calls(), 2, "two model calls = two loop turns");
    assert_eq!(agent.meta["turn"], json!(2));
    assert_eq!(agent.meta["model_calls"], json!(2));
    assert_eq!(agent.meta["tool_calls"], json!(1));
    assert_eq!(agent.meta["status"], json!("done"));

    // ---- the on-disk contract still holds --------------------------------------------------------------------------
    let transcript_path = dir.path.join("transcript.json");
    let transcript = std::fs::read(&transcript_path).unwrap();
    let last_good_path = dir.path.join(".state").join("transcript.last_good.json");
    let last_good = std::fs::read(&last_good_path).unwrap();
    let meta_bytes = std::fs::read(dir.path.join(".state").join("meta.json")).unwrap();
    let meta: Value = serde_json::from_slice(&meta_bytes).unwrap();
    assert_eq!(
        last_good, transcript,
        "last_good is the accepted transcript, byte for byte"
    );
    assert_eq!(meta["transcript_sha"].as_str().unwrap(), sha256_hex(&transcript));
    let parsed: Value = serde_json::from_slice(&transcript).unwrap();
    let items = parsed["items"].as_array().unwrap();
    assert_eq!(items.len(), 6, "task, call, output, status note, answer, status note");
    assert!(
        items.iter().any(|item| item["call_id"] == "c1"),
        "the tool call is in the transcript"
    );
    assert!(items.iter().any(|item| item["type"] == "function_call_output"));

    // ---- the measurement -------------------------------------------------------------------------------------------
    let transcript_size = transcript.len() as u64;
    let meta_size = meta_bytes.len() as u64;
    // Sizes seen at each boundary: at model call 1 only the start save has happened; at model call 2 turn 1's
    // teardown (and the 0.2.2 mid-turn saves before/after its tool call) has saved; after `run` turn 2's teardown
    // has saved; `finish` adds its own transcript (skipped) + meta.
    let snapshots = client.snapshots();
    assert_eq!(snapshots.len(), 2);
    let (s1, m0) = snapshots[0];
    let (s2, m1) = snapshots[1];
    let s3 = transcript_size;
    let m2 = meta_after_run;
    let m3 = meta_size;
    assert_eq!(m0, 0, "no meta is written before the first end-of-turn save");
    let before_finish_transcript_bytes = s1 + s2 + s3;
    let before_finish_meta_bytes = m1 + m2;
    // 0.2.2 `save_mid_turn`: turn 1 has a tool call, so its calls are saved before they run and its result is saved
    // as it finishes — two more transcript + meta pairs (2,099 bytes for this fixture) beyond the start and
    // end-of-turn saves.
    let mid_turn_bytes = 2_099;
    assert_eq!(
        after_run,
        (
            9,
            before_finish_transcript_bytes + before_finish_meta_bytes + mid_turn_bytes
        ),
        "before finish: start save + two mid-turn saves + two end-of-turn saves (5 transcripts + 4 metas)"
    );
    assert_eq!(after_run_skipped, (0, 0));
    // `finish()` re-saves the identical transcript and then the changed meta. The transcript bytes are already on
    // disk, so only the meta save reaches the disk.
    assert_eq!(
        after_finish,
        (after_run.0 + 1, after_run.1 + m3),
        "finish: transcript rewrite skipped, meta written"
    );
    assert_eq!(
        after_finish_skipped,
        (1, transcript_size),
        "finish's transcript save is the one skipped save"
    );

    let (written_saves, written_bytes) = after_finish;
    let (skipped_saves, skipped_bytes) = after_finish_skipped;
    let turns = 2u64;
    // "Before" = what the unconditional upstream-style writer performs: every `save_transcript` writes.
    let before_saves = written_saves + skipped_saves;
    let before_bytes = written_bytes + skipped_bytes;
    let before_saves_per_turn = before_saves as f64 / turns as f64;
    let before_bytes_per_turn = before_bytes as f64 / turns as f64;
    let after_saves_per_turn = written_saves as f64 / turns as f64;
    let after_bytes_per_turn = written_bytes as f64 / turns as f64;

    // Conditional snapshot: these are the measured numbers for this fixture. A change here means the write pattern
    // (or the transcript format) moved and the report/docs must be updated with it.
    assert_eq!(
        (s1, s2, s3, m1, m2, m3),
        (127, 553, 924, 765, 765, 774),
        "per-save payload sizes of the fixture"
    );
    assert_eq!(
        before_bytes, 6931,
        "before: 5 transcripts + 4 metas + the repeated finish transcript"
    );
    assert_eq!(
        written_bytes, 6007,
        "after: start 127 + turn1 two mid-turn pairs + 553+765 + turn2 924+765 + finish meta 774"
    );
    assert_eq!(
        before_saves, 11,
        "5 transcripts + 4 metas + 1 repeated finish transcript = 11 writes before"
    );
    assert_eq!(after_saves_per_turn, 5.0, "10 writes over 2 turns after no-change skip");

    println!("== transcript write measurement: headless, 2 turns, 1 tool call ==");
    println!("saves: start transcript={s1}B; turn1 transcript={s2}B + meta={m1}B; turn2 transcript={s3}B + meta={m2}B; finish transcript={s3}B (skipped) + meta={m3}B");
    println!("transcript_size (final) = {transcript_size} bytes; meta_size (final) = {m3} bytes");
    println!(
        "before (unconditional writer): saves={before_saves} ({before_saves_per_turn}/turn), bytes={before_bytes} ({before_bytes_per_turn:.0}/turn)"
    );
    println!(
        "after  (no-change skip):       saves={written_saves} ({after_saves_per_turn}/turn), bytes={written_bytes} ({after_bytes_per_turn:.0}/turn), skipped={skipped_saves} save / {skipped_bytes} bytes"
    );
}
