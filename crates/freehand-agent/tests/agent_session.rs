//! M3: the session object — `Agent::open`, `run()`, `submit()`, `finish()` and the crash path.
//!
//! Every assertion here is a statement from `docs/06-impl-agentloop.md` §1.1, §1.4, §2.3, §2.4 and §2.6, or from
//! the upstream code they describe (`agent.Agent`, `1585-1621`, `1630-1660`, `1834-1852`):
//!
//! * the two stop conditions report *different* statuses (`stopped_max_turns` / `stopped_max_cost`), because the
//!   caller shows the person which limit fired;
//! * a cancelled run is not a crash: it exits 130 and writes no `last_error.txt`;
//! * `finish()` writes `result.md` first, then `save_transcript`, then `save_meta` — so the sha on disk is the sha
//!   of the bytes on disk;
//! * `crash()` is the only `good=false` save, and it never overwrites `transcript.last_good.json`.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, Control, RunOutcome};
use freehand_agent::turn::{ModelClient, ModelFailure, ModelReply};
use freehand_core::tokens::dev_message;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-agent-{tag}-{}-{nanos}", std::process::id()));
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

fn text_reply(text: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn unknown_call(call_id: &str) -> Value {
    json!({
        "type": "function_call",
        "call_id": call_id,
        "name": "no_such_tool",
        "arguments": "{}",
    })
}

fn calls_reply(calls: Vec<Value>) -> ModelReply {
    ModelReply {
        items: calls,
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn priced_calls_reply(calls: Vec<Value>, cost_usd: f64) -> ModelReply {
    ModelReply {
        items: calls,
        usage: json!({"input_tokens": 10, "output_tokens": 2, "cost_usd": cost_usd}),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn user(text: &str) -> Value {
    json!({"role": "user", "content": [{"type": "input_text", "text": text}]})
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn sha(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn disk_items(dir: &Path) -> Vec<Value> {
    let data: Value = serde_json::from_slice(&read(&dir.join("transcript.json"))).unwrap();
    data["items"].as_array().unwrap().clone()
}

fn disk_meta(dir: &Path) -> Value {
    serde_json::from_slice(&read(&dir.join(".state").join("meta.json"))).unwrap()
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

fn open(dir: &Path) -> Agent {
    Agent::open(dir, cfg(dir)).unwrap()
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. the meta defaults of `__init__` (agent.ModelError.__init__)

#[test]
fn open_initialises_the_meta_defaults_like_upstream() {
    let dir = TempDir::new("meta");
    let agent = open(dir.path());

    let meta = agent.meta.as_object().expect("meta is an object");
    // The keys in insertion order; a missing one changes what `meta.json` looks like.
    let expected = [
        "turn",
        "t0",
        "status",
        "finish_summary",
        "model_calls",
        "input_tokens",
        "cached_tokens",
        "cache_write_tokens",
        "output_tokens",
        "reasoning_tokens",
        "cost_usd",
        "last_context_tokens",
        "model_latency_s",
        "throttle_waits",
        "throttle_wait_s",
        "tool_calls",
        "bash_calls",
        "patches",
        "images",
        "restarts",
        "crashes",
        "transcript_edits",
        "config_reloads",
        "prompt_reloads",
        "src_hash",
        "transcript_sha",
        "version",
        "cost_known",
        "session_id",
        "auth",
    ];
    let actual: Vec<&str> = meta.keys().map(String::as_str).collect();
    assert_eq!(actual, expected);

    assert_eq!(agent.meta["turn"], 0);
    assert_eq!(agent.meta["status"], "running");
    assert_eq!(agent.meta["finish_summary"], Value::Null);
    assert_eq!(agent.meta["model_calls"], 0);
    assert_eq!(agent.meta["bash_calls"], 0);
    assert_eq!(agent.meta["cost_usd"], json!(0.0));
    assert_eq!(agent.meta["cost_known"], true);
    assert_eq!(agent.meta["src_hash"], "");
    assert_eq!(agent.meta["transcript_sha"], "");
    assert_eq!(agent.meta["version"], freehand_core::VERSION);
    assert_eq!(agent.meta["auth"], Value::Null);
    assert!(agent.meta["t0"].as_f64().unwrap() > 0.0);
    // `uuid.uuid4().hex`: 32 lowercase hex characters.
    let session = agent.meta["session_id"].as_str().unwrap();
    assert_eq!(session.len(), 32);
    assert!(session
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    // A first run is not a resume, has no items, and has created the three directories.
    assert!(!agent.resumed);
    assert!(agent.store.items.is_empty());
    assert!(dir.path().join("log").is_dir());
    assert!(dir.path().join("log").join("outputs").is_dir());
    assert!(dir.path().join(".state").is_dir());
    // `__init__` writes no state file; only the first `save_transcript` does.
    assert!(!dir.path().join(".state").join("meta.json").exists());
    assert!(!dir.path().join("transcript.json").exists());
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. a normal turn: done, and the result.md bytes

#[tokio::test]
async fn normal_turn_returns_done_and_writes_the_result_bytes() {
    let dir = TempDir::new("done");
    std::fs::write(dir.path().join("task.md"), "do it").unwrap();
    let mut agent = open(dir.path());
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("all done"))]));

    let outcome = agent.run(client.clone()).await;
    assert_eq!(outcome, RunOutcome::Done);
    assert_eq!(outcome.status(), "done");
    assert_eq!(outcome.exit_code(), 0);
    assert_eq!(agent.last_summary, "all done");
    // The first request carried `task.md` as the person message.
    assert_eq!(client.request(0)[0], user("do it"));

    let summary = agent.last_summary.clone();
    agent.finish(&outcome, &summary).unwrap();

    // `# {status}\n\n{summary}\n`, byte for byte (`agent.Agent._session_lock`).
    assert_eq!(
        String::from_utf8(read(&dir.path().join("log").join("result.md"))).unwrap(),
        "# done\n\nall done\n"
    );
    assert_eq!(agent.meta["status"], "done");
    assert_eq!(agent.meta["finish_summary"], "all done");
    assert_eq!(disk_meta(dir.path())["status"], "done");
    assert!(dir.path().join(".state").join("transcript.last_good.json").exists());
    let finish = journal(dir.path())
        .into_iter()
        .find(|record| record["kind"] == "finish")
        .expect("a finish journal event");
    assert_eq!(finish["status"], "done");
    assert_eq!(finish["summary"], "all done");
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. the two limits are told apart

#[tokio::test]
async fn max_turns_reports_stopped_max_turns() {
    let dir = TempDir::new("max-turns");
    std::fs::write(dir.path().join("task.md"), "loop").unwrap();
    let mut config = cfg(dir.path());
    config["max_turns"] = json!(1);
    let mut agent = Agent::open(dir.path(), config).unwrap();
    // One tool call keeps the turn going; the next iteration is over the limit.
    let client = Arc::new(ScriptedClient::new(vec![Ok(calls_reply(vec![unknown_call("c1")]))]));

    let outcome = agent.run(client.clone()).await;
    assert_eq!(outcome, RunOutcome::StoppedMaxTurns);
    assert_eq!(outcome.status(), "stopped_max_turns");
    assert_eq!(outcome.exit_code(), 0);
    assert_eq!(agent.last_summary, "max_turns=1 reached");
    assert_eq!(agent.meta["turn"], 1);
    assert_eq!(client.calls(), 1, "the limit is checked before another call");
}

// R-09: `max_turns` is the budget of one run (`agent.Agent.submit`), so resuming a session that already used its
// turns gets a fresh budget. With the old session-wide check the resumed run stopped before its first model call.
#[tokio::test]
async fn a_resumed_session_gets_a_fresh_max_turns_budget() {
    let dir = TempDir::new("max-turns-resume");
    std::fs::write(dir.path().join("task.md"), "loop").unwrap();
    let mut config = cfg(dir.path());
    config["max_turns"] = json!(1);

    // First run: one tool call spends the whole budget; the loop stops before the second call.
    let mut agent = Agent::open(dir.path(), config.clone()).unwrap();
    let client = Arc::new(ScriptedClient::new(vec![Ok(calls_reply(vec![unknown_call("c1")]))]));
    let outcome = agent.run(client.clone()).await;
    assert_eq!(outcome, RunOutcome::StoppedMaxTurns);
    assert_eq!(agent.meta["turn"], 1);
    agent
        .finish(&outcome, "max_turns=1 reached")
        .expect("finish persists the session");

    // Resume (`-c`): `meta["turn"]` is still 1, and this run still gets its own turn.
    let mut resumed = Agent::open(dir.path(), config).unwrap();
    assert!(resumed.resumed, "the session must be loaded, not started over");
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("done"))]));
    let outcome = resumed.run(client.clone()).await;

    assert_eq!(
        outcome,
        RunOutcome::Done,
        "the resumed run is not already over the limit"
    );
    assert_eq!(client.calls(), 1);
    assert_eq!(resumed.meta["turn"], 2, "the session-wide counter keeps accumulating");
    assert_eq!(resumed.last_summary, "done");
}

#[tokio::test]
async fn max_cost_reports_stopped_max_cost() {
    let dir = TempDir::new("max-cost");
    std::fs::write(dir.path().join("task.md"), "loop").unwrap();
    let mut config = cfg(dir.path());
    config["max_cost_usd"] = json!(0.5);
    let mut agent = Agent::open(dir.path(), config).unwrap();
    let client = Arc::new(ScriptedClient::new(vec![Ok(priced_calls_reply(
        vec![unknown_call("c1")],
        1.0,
    ))]));

    let outcome = agent.run(client.clone()).await;
    assert_eq!(outcome, RunOutcome::StoppedMaxCost);
    assert_eq!(outcome.status(), "stopped_max_cost");
    assert_eq!(outcome.exit_code(), 0);
    assert_eq!(agent.last_summary, "max_cost_usd=0.5 reached");
    assert_eq!(agent.meta["cost_usd"], json!(1.0));
    assert_eq!(client.calls(), 1);
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. cancel is not a crash

#[tokio::test]
async fn cancel_returns_130_without_writing_a_crash_report() {
    let dir = TempDir::new("cancel");
    std::fs::write(dir.path().join("task.md"), "long job").unwrap();
    let mut agent = open(dir.path());
    agent.control.cancel();
    let client = Arc::new(ScriptedClient::new(vec![]));

    let outcome = agent.run(client.clone()).await;
    assert_eq!(outcome, RunOutcome::Cancelled);
    assert_eq!(outcome.status(), "cancelled");
    assert_eq!(outcome.exit_code(), 130);
    assert_eq!(client.calls(), 0, "a cancelled turn never calls the model");
    assert_eq!(agent.meta["crashes"], 0);
    // The crash path would have written these; a cancelled run must not.
    assert!(!dir.path().join(".state").join("last_error.txt").exists());
    assert_eq!(agent.meta["status"], "running");
}

// ---------------------------------------------------------------------------------------------------------------------
// 4b. A-M3-10: the same cancel in headless mode is a crash (crashes+1, last_error.txt, exit 1)

#[tokio::test]
async fn a_cancelled_headless_run_is_a_crash() {
    let dir = TempDir::new("cancel-headless");
    std::fs::write(dir.path().join("task.md"), "long job").unwrap();
    let mut agent = open(dir.path());
    agent.headless = true;
    agent.control.cancel();
    let client = Arc::new(ScriptedClient::new(vec![]));

    let outcome = agent.run(client.clone()).await;

    assert_eq!(outcome.exit_code(), 1, "A-M3-10: headless cancel exits 1, not 130");
    assert_eq!(agent.meta["crashes"], 1);
    assert!(dir.path().join(".state").join("last_error.txt").exists());
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. the crash path

#[tokio::test]
async fn crash_bumps_the_counter_and_never_overwrites_last_good() {
    let dir = TempDir::new("crash");
    std::fs::write(dir.path().join("task.md"), "work").unwrap();
    let mut agent = open(dir.path());
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("ok"))]));
    let outcome = agent.run(client).await;
    let summary = agent.last_summary.clone();
    agent.finish(&outcome, &summary).unwrap();

    let good_before = read(&dir.path().join(".state").join("transcript.last_good.json"));

    agent.crash("Traceback (most recent call last):\n  boom").unwrap();

    assert_eq!(agent.meta["crashes"], 1);
    assert_eq!(agent.meta["status"], "error");
    assert_eq!(
        agent.meta["finish_summary"],
        "harness process crashed; see .state/last_error.txt"
    );
    // The file is the traceback text, not a JSON wrapper (`agent.Agent.run_turn`).
    assert_eq!(
        String::from_utf8(read(&dir.path().join(".state").join("last_error.txt"))).unwrap(),
        "Traceback (most recent call last):\n  boom"
    );
    // `good=false` means the crashed transcript must not become the rollback baseline.
    assert_eq!(
        read(&dir.path().join(".state").join("transcript.last_good.json")),
        good_before
    );
    // The disk meta records the crash, and its sha matches the transcript it saved.
    let meta = disk_meta(dir.path());
    assert_eq!(meta["crashes"], 1);
    assert_eq!(meta["status"], "error");
    let transcript = read(&dir.path().join("transcript.json"));
    assert_eq!(meta["transcript_sha"].as_str().unwrap(), sha(&transcript));
    assert!(kinds(&journal(dir.path())).contains(&"interrupt".to_string()));
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. submit

#[test]
fn submit_appends_the_person_message_and_saves_the_transcript() {
    let dir = TempDir::new("submit");
    let mut agent = open(dir.path());

    agent.submit("hello").unwrap();

    assert_eq!(agent.store.items, vec![user("hello")]);
    assert_eq!(disk_items(dir.path()), vec![user("hello")]);
    let event = journal(dir.path())
        .into_iter()
        .find(|record| record["kind"] == "user")
        .expect("a user journal event");
    assert_eq!(event["text"], "hello");
    assert_eq!(event["images"], 0);
    // `status = "running"` is an in-memory write; only `save_meta` persists it (`agent.Agent.save_meta`).
    assert_eq!(agent.meta["status"], "running");
    assert!(!dir.path().join(".state").join("meta.json").exists());
}

#[test]
fn submit_flushes_notes_before_the_person_message() {
    let dir = TempDir::new("submit-notes");
    let mut agent = open(dir.path());
    agent.client = Some(Arc::new(ScriptedClient::new(vec![])));
    agent.notes.push("[harness] an earlier alert".to_string());

    agent.submit("second").unwrap();

    // The note becomes one provider message *in front of* the person's message (`agent.Agent.run`).
    assert_eq!(
        agent.store.items,
        vec![dev_message("[harness] an earlier alert"), user("second")]
    );
    assert!(agent.notes.is_empty());
    assert_eq!(disk_items(dir.path()), agent.store.items);
}

// ---------------------------------------------------------------------------------------------------------------------
// 7. finish's write order

#[tokio::test]
async fn finish_persists_the_sha_of_the_bytes_it_wrote() {
    let dir = TempDir::new("finish-sha");
    std::fs::write(dir.path().join("task.md"), "x").unwrap();
    let mut agent = open(dir.path());
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("answer"))]));
    let outcome = agent.run(client).await;
    // A final item saved only by `finish()` moves the sha; if `save_meta` ran before `save_transcript`, the meta on
    // disk would still hold the previous sha and this comparison would fail.
    agent.store.items.push(dev_message("late note"));
    let summary = agent.last_summary.clone();

    agent.finish(&outcome, &summary).unwrap();

    let transcript = read(&dir.path().join("transcript.json"));
    let expected = sha(&transcript);
    assert_eq!(agent.meta["transcript_sha"].as_str().unwrap(), expected);
    assert_eq!(disk_meta(dir.path())["transcript_sha"].as_str().unwrap(), expected);
    assert!(disk_items(dir.path())
        .iter()
        .any(|item| item["content"][0]["text"] == "late note"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 8. the empty session's first run

#[tokio::test]
async fn empty_session_first_run_sends_task_md() {
    let dir = TempDir::new("first");
    std::fs::write(dir.path().join("task.md"), "solve the thing\nsecond line").unwrap();
    let mut agent = open(dir.path());
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("done"))]));

    let outcome = agent.run(client.clone()).await;
    assert_eq!(outcome, RunOutcome::Done);
    assert_eq!(client.request(0)[0], user("solve the thing\nsecond line"));
    assert_eq!(disk_items(dir.path())[0], user("solve the thing\nsecond line"));
    // The first save is what gives a later 400 rollback a baseline (`agent.Agent.finish`).
    assert!(dir.path().join(".state").join("transcript.last_good.json").exists());
}

#[tokio::test]
async fn empty_session_without_task_md_sends_the_fallback() {
    let dir = TempDir::new("first-fallback");
    let mut agent = open(dir.path());
    let client = Arc::new(ScriptedClient::new(vec![Ok(text_reply("nothing to do"))]));

    agent.run(client.clone()).await;

    assert_eq!(client.request(0)[0], user("No task given."));
}

// ---------------------------------------------------------------------------------------------------------------------
// 9. a model failure that retrying cannot fix

#[tokio::test]
async fn a_permanent_model_failure_returns_error_and_exit_code_1() {
    let dir = TempDir::new("error");
    std::fs::write(dir.path().join("task.md"), "x").unwrap();
    let mut agent = open(dir.path());
    let client = Arc::new(ScriptedClient::new(vec![Err(ModelFailure::http(401, "unauthorized"))]));

    let outcome = agent.run(client).await;

    assert_eq!(outcome, RunOutcome::Error);
    assert_eq!(outcome.status(), "error");
    assert_eq!(outcome.exit_code(), 1);
    // `agent.Agent.failure_text`: the summary is `failure_text`, not the raw exception.
    assert!(
        agent
            .last_summary
            .contains("did not accept the API key (HTTP 401): unauthorized."),
        "got: {}",
        agent.last_summary
    );
    assert!(agent.last_summary.contains("freehand login") || agent.last_summary.contains("/login"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 10. the status/exit-code table of `agent.Agent.start` and `ui.Interactive.status`

#[test]
fn status_and_exit_codes_match_upstream() {
    let cases = [
        (RunOutcome::Done, "done", 0),
        (RunOutcome::Replied, "replied", 0),
        (RunOutcome::StoppedMaxTurns, "stopped_max_turns", 0),
        (RunOutcome::StoppedMaxCost, "stopped_max_cost", 0),
        (RunOutcome::StoppedRefusal, "stopped_refusal", 0),
        (RunOutcome::ContextFull, "context_full", 0),
        (RunOutcome::StoppedUsageLimit, "stopped_usage_limit", 1),
        (RunOutcome::Error, "error", 1),
        (RunOutcome::Cancelled, "cancelled", 130),
    ];
    for (outcome, status, code) in cases {
        assert_eq!(outcome.status(), status);
        assert_eq!(outcome.exit_code(), code, "exit code for {status}");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 11. the stop button can be reset for the next turn (`reset_cancel`, agent.Agent.reset_cancel)

#[test]
fn control_reset_hands_out_a_fresh_token() {
    let control = Control::new();
    let first = control.token();
    control.cancel();
    assert!(control.is_cancelled());
    assert!(first.is_cancelled());

    control.reset();
    assert!(!control.is_cancelled());
    assert!(!control.token().is_cancelled());
    assert!(first.is_cancelled(), "the old token stays cancelled");
}
