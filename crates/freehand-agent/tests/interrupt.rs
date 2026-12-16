//! `A-M4-09`: stopping a turn is an interruption, not a crash — `agent.interrupted()` (`agent.Agent.interrupted`), the
//! `interrupted` outcome, and the interactive end-of-turn bookkeeping (`agent.Agent.interrupted`).
//!
//! The upstream order is what these tests pin: open tool calls are closed first, then the note for the model, the
//! journal event, `status = "idle"`, a transcript save and a meta save — and only then does the headless caller run
//! `finish("interrupted", "interrupted by the user")`, which is the one step that writes `log/result.md`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use serde_json::{json, Value};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m4-interrupt-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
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

fn cfg(dir: &Path) -> Value {
    json!({
        "model": "fake-model",
        "provider": "openai-responses",
        "workdir": dir.join("work").display().to_string(),
        "status_line": true,
    })
}

fn open(dir: &Path) -> Agent {
    std::fs::write(dir.join("task.md"), "long job").unwrap();
    Agent::open(dir, cfg(dir)).unwrap()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn journal(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// `agent.Agent.interrupted`: a `function_call` without its `function_call_output` would make the next request invalid, so
/// `interrupted()` answers every open one — and only those. The note is queued for the next request, the journal says
/// `interrupt`, the session goes `idle` (not `error`), and the stop button is armed for the next turn again.
#[test]
fn interrupted_closes_open_calls_and_marks_the_session_idle() {
    let dir = TempDir::new("close-calls");
    let mut agent = open(dir.path());
    agent.store.items = vec![
        json!({"role": "user", "content": [{"type": "input_text", "text": "go"}]}),
        json!({"type": "function_call", "call_id": "answered", "name": "bash"}),
        json!({"type": "function_call_output", "call_id": "answered", "output": "ok"}),
        json!({"type": "function_call", "call_id": "open", "name": "bash"}),
    ];
    agent.control.cancel();
    assert!(agent.control.is_cancelled(), "the stop button was pressed");

    agent.interrupted().unwrap();

    assert_eq!(agent.store.items.len(), 5, "one result appended for the one open call");
    assert_eq!(
        agent.store.items[4],
        json!({
            "type": "function_call_output",
            "call_id": "open",
            "output": "[interrupted by the user before this finished]",
        })
    );
    assert_eq!(
        agent.notes,
        vec!["[harness] the user interrupted your previous turn.".to_string()]
    );
    let last = journal(dir.path()).pop().expect("an interrupt event");
    assert_eq!(last["kind"], "interrupt");
    assert_eq!(last["turn"], 0);
    assert!(last["ts"].is_number(), "the journal's clock comes first: {last}");
    assert_eq!(agent.meta["status"], "idle");
    assert_eq!(agent.meta["crashes"], 0, "an interruption is not a crash");
    assert!(!agent.control.is_cancelled(), "the next turn needs a fresh token");
    assert_eq!(
        read_json(&dir.path().join(".state").join("meta.json"))["status"],
        "idle"
    );
    let transcript = read_json(&dir.path().join("transcript.json"));
    assert_eq!(
        transcript["items"].as_array().unwrap().last().unwrap()["call_id"],
        "open",
        "the saved transcript carries the closing result"
    );
}

/// `ui.Renderer.interrupted`: after `interrupted()` the headless caller runs `finish("interrupted", "interrupted by the
/// user")` — `result.md` is `# interrupted\n\ninterrupted by the user\n` and the exit code is 130.
#[test]
fn finish_after_an_interrupt_writes_the_upstream_result_md_and_exits_130() {
    let dir = TempDir::new("finish");
    let mut agent = open(dir.path());
    agent.interrupted().unwrap();

    let outcome = RunOutcome::Interrupted;
    assert_eq!(outcome.status(), "interrupted");
    assert_eq!(outcome.exit_code(), 130, "A-M4-09: ^C is 130, not 1");
    agent.finish(&outcome, "interrupted by the user").unwrap();

    assert_eq!(
        std::fs::read_to_string(dir.path().join("log").join("result.md")).unwrap(),
        "# interrupted\n\ninterrupted by the user\n"
    );
    assert_eq!(agent.meta["status"], "interrupted");
    assert_eq!(agent.meta["finish_summary"], "interrupted by the user");
    assert_eq!(agent.meta["crashes"], 0);
    assert!(
        !dir.path().join(".state").join("last_error.txt").exists(),
        "the crash report belongs to crashes only"
    );
    let last = journal(dir.path()).pop().expect("a finish event");
    assert_eq!(last["kind"], "finish");
    assert_eq!(last["status"], "interrupted");
    assert_eq!(last["summary"], "interrupted by the user");
    assert_eq!(
        read_json(&dir.path().join(".state").join("meta.json"))["status"],
        "interrupted"
    );
}

/// `agent.Agent.run`: the interactive end of a turn leaves a reply `idle` with no summary, keeps a stop
/// condition's status and words, journals `turn_end` only for an error, and never writes `result.md`.
#[test]
fn settle_interactive_leaves_a_reply_idle_and_keeps_a_failure_visible() {
    let dir = TempDir::new("settle");
    let mut agent = open(dir.path());

    agent.settle_interactive(&RunOutcome::Replied, "the answer").unwrap();
    assert_eq!(agent.meta["status"], "idle");
    assert_eq!(agent.meta["finish_summary"], Value::Null);
    assert_eq!(agent.meta["crashes"], 0);
    assert!(journal(dir.path()).is_empty(), "a reply is not a journaled error");

    agent.settle_interactive(&RunOutcome::Error, "HTTP 500: boom").unwrap();
    assert_eq!(agent.meta["status"], "error");
    assert_eq!(agent.meta["finish_summary"], "HTTP 500: boom");
    let last = journal(dir.path()).pop().expect("a turn_end event");
    assert_eq!(last["kind"], "turn_end");
    assert_eq!(last["status"], "error");
    assert_eq!(last["summary"], "HTTP 500: boom");
    assert_eq!(
        read_json(&dir.path().join(".state").join("meta.json"))["status"],
        "error"
    );
    assert!(
        !dir.path().join("log").join("result.md").exists(),
        "only a headless finish() writes result.md"
    );
}
