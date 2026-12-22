//! A-M8-04: the model runs first, **bash** waits; no command starts before the snapshot is taken.
//!
//! The rule is upstream's `tool_bash` opening (`agent.Agent.tool_bash`):
//!
//! ```text
//! gate = self.tools_gate
//! while gate is not None and not gate.wait(0.2):
//!     self._check_cancel()
//! cmd = str(args.get("command") or "")
//! ```
//!
//! and its control side (`control.Controller.turn`): the interface starts `snapshot.checkpoint_async(...)` on a thread
//! and puts the returned event on `agent.tools_gate`, *before* the message is submitted. So the model's first call
//! never waits, and the first command can never run before the snapshot is complete.
//!
//! These tests assert the **order of events**, not a return value. The snapshot and the command both append a line
//! to the same file — the snapshot from the background closure, the command from a real `bash` — so the file itself
//! records who went first. A test that only checked "the command eventually ran" would pass with no gate at all.
//!
//! What each test pins down:
//!
//! 1. a command waits for the snapshot and runs after it;
//! 2. cancelling during the wait ends the turn as cancelled and **never runs the command**;
//! 3. a snapshot slower than the command's request still completes first — the command does not start at request
//!    time;
//! 4. no gate (`None`, a headless/CLI run) means no wait;
//! 5. a failed snapshot still opens the gate (upstream's `finally: done.set()`) and leaves its reason on the gate;
//! 6. a turn's commands share one gate — the snapshot happens once, and the later command does not wait again;
//! 7. an already-open gate costs no wait at all;
//! 8. the blocking `wait` parks instead of spinning, and honours its timeout.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::collections::VecDeque;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{tools_gate_after, ToolsGate};
use freehand_agent::transcript::{save_transcript, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use freehand_providers::jsonpy;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// Git Bash (MSYS2) intermittently fails to create its shared-memory object when many copies start at once. These
/// tests are about ordering, not concurrent process creation, so the ones that really run bash take turns. The guard
/// is a `std::sync::Mutex` held across an await, which is safe here because each `#[tokio::test]` owns a
/// current-thread runtime on its own test thread (the same device `turn_loop.rs` uses).
static BASH_GATE: Mutex<()> = Mutex::new(());

fn bash_gate() -> std::sync::MutexGuard<'static, ()> {
    BASH_GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

const T0: f64 = 1_800_000_000.0;

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m8-gate-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(path.join(".state")).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn work(&self) -> PathBuf {
        self.path.join("work")
    }

    fn events(&self) -> PathBuf {
        self.work().join("events.log")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Append one line to the ordering log. Both the snapshot closure and the `bash` command write here; missing
/// directories and a directory removed by a dropped fixture are ignored, so a late background thread cannot panic.
fn record(path: &Path, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// A `bash` command that appends `line` to `events` and nothing else — that line *is* the proof the command ran.
fn append_command(events: &Path, line: &str) -> String {
    let path = events.display().to_string().replace('\\', "/");
    format!("printf '{line}\\n' >> \"{path}\"")
}

// ---------------------------------------------------------------------------------------------------------------------
// the scripted model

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

    /// How many times the model was called: a turn that never reaches a command still calls it once.
    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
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

fn text_reply(text: &str) -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

fn bash_call(call_id: &str, command: &str) -> Value {
    json!({
        "type": "function_call",
        "call_id": call_id,
        "name": "bash",
        "arguments": jsonpy::dumps(&json!({"command": command})),
    })
}

fn calls_reply(calls: Vec<Value>) -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: calls,
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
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
        "cached_input_tokens": 0,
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

/// A transcript on disk (`save_transcript` moves `last_good`), so a real `run_turn` can start.
fn init(tag: &str) -> (TempDir, TranscriptStore, Value, Value) {
    let dir = TempDir::new(tag);
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items: vec![user("task")],
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let cfg = base_cfg(dir.path());
    (dir, store, meta, cfg)
}

/// The turn, with the gate installed exactly where the controller installs it (`agent.tools_gate`).
async fn drive(ctx: &mut TurnCtx<'_>, gate: Option<Arc<ToolsGate>>, cancel: Option<CancellationToken>) -> TurnEnd {
    ctx.io.tools_gate = gate;
    ctx.io.cancel = cancel;
    run_turn(ctx).await.expect("the turn must not fail")
}

/// A snapshot that takes `delay`, writes its two lines, and only then lets the gate open.
fn slow_gate(events: PathBuf, delay: Duration) -> Arc<ToolsGate> {
    tools_gate_after(move || {
        record(&events, "snapshot_start");
        std::thread::sleep(delay);
        record(&events, "snapshot_done");
        Ok(())
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. the normal order: snapshot first, then the command

#[tokio::test]
async fn a_command_waits_for_the_snapshot_it_could_be_undone_to() {
    let _bash = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("normal");
    let events = dir.events();
    let command = append_command(&events, "command");
    let client = ScriptedClient::new(vec![calls_reply(vec![bash_call("c1", &command)]), text_reply("done")]);
    let gate = slow_gate(events.clone(), Duration::from_millis(120));
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let started = Instant::now();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, Some(Arc::clone(&gate)), None).await
    };
    let elapsed = started.elapsed();

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(client.calls(), 2, "the model runs, then the tool, then the model again");
    assert!(gate.is_open(), "the snapshot opened the gate");
    assert!(
        elapsed >= Duration::from_millis(120),
        "the command could not have started before the {elapsed:?} snapshot finished"
    );
    assert_eq!(
        lines(&events),
        vec!["snapshot_start", "snapshot_done", "command"],
        "the snapshot must be complete before the command runs"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. cancelling while the gate is shut runs nothing

#[tokio::test]
async fn cancelling_while_the_gate_is_shut_never_runs_the_command() {
    let _bash = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("cancel");
    let events = dir.events();
    let command = append_command(&events, "command");
    let client = ScriptedClient::new(vec![
        calls_reply(vec![bash_call("c1", &command)]),
        text_reply("should never be reached"),
    ]);
    // A gate that is never opened by a snapshot: only the cancel can end the wait.
    let gate = Arc::new(ToolsGate::new());
    let token = CancellationToken::new();
    let stopper = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        stopper.cancel();
    });
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let started = Instant::now();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, Some(Arc::clone(&gate)), Some(token.clone())).await
    };
    let elapsed = started.elapsed();
    canceller.join().expect("the cancelling thread");

    assert_eq!(end, TurnEnd::Cancelled, "a cancel during the wait is a cancelled turn");
    assert!(!gate.is_open(), "nothing opened the gate");
    assert_eq!(client.calls(), 1, "the command never came back to the model");
    assert!(
        lines(&events).is_empty(),
        "the cancelled command must not run: {:?}",
        lines(&events)
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "the wait must notice the cancel, not sit on a 200 ms slice: {elapsed:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. a snapshot slower than the command request still comes first

#[tokio::test]
async fn a_snapshot_slower_than_the_command_request_still_comes_first() {
    let _bash = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("slow");
    let events = dir.events();
    let command = append_command(&events, "command");
    let client = ScriptedClient::new(vec![calls_reply(vec![bash_call("c1", &command)]), text_reply("done")]);
    // 400 ms: far longer than the tens of milliseconds the model needs to ask for the command.
    let opened_at: Arc<Mutex<Option<SystemTime>>> = Arc::new(Mutex::new(None));
    let watch = Arc::clone(&opened_at);
    let gate = {
        let events = events.clone();
        tools_gate_after(move || {
            record(&events, "snapshot_start");
            std::thread::sleep(Duration::from_millis(400));
            record(&events, "snapshot_done");
            // The instant the gate is about to open. The command's own write to the same file comes later.
            *watch.lock().unwrap() = Some(SystemTime::now());
            Ok(())
        })
    };
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;
    let started = Instant::now();

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, Some(Arc::clone(&gate)), None).await
    };
    let elapsed = started.elapsed();

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(
        lines(&events),
        vec!["snapshot_start", "snapshot_done", "command"],
        "a command requested at t=0 must still run after a snapshot that takes 400 ms"
    );
    assert!(
        elapsed >= Duration::from_millis(400),
        "the turn cannot finish before the snapshot it waited for: {elapsed:?}"
    );
    // The command's own write (the file's mtime) must not predate the snapshot's completion. The 100 ms slack covers
    // the two paths to the clock (file system vs `SystemTime::now`), not the ordering being asserted.
    let written = std::fs::metadata(&events).unwrap().modified().unwrap();
    let opened = opened_at.lock().unwrap().expect("the snapshot recorded its completion");
    assert!(
        written + Duration::from_millis(100) >= opened,
        "the command wrote the log before the snapshot finished ({written:?} < {opened:?})"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. no gate: no wait

#[tokio::test]
async fn no_gate_means_no_wait() {
    let _bash = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("nogate");
    let events = dir.events();
    let command = append_command(&events, "command");
    let client = ScriptedClient::new(vec![calls_reply(vec![bash_call("c1", &command)]), text_reply("done")]);
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;
    let started = Instant::now();

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, None, None).await
    };
    let elapsed = started.elapsed();

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(
        lines(&events),
        vec!["command"],
        "the command ran with no snapshot at all"
    );
    // 墙钟上限只是兜底（防轮询/挂起）；并行全量跑时机器负载会把一次真实 bash 调用推到 2 秒以上
    // （2026-12-22 观测到 2.74 秒），所以放宽到 10 秒，不把负载抖动当成产品回归。
    assert!(
        elapsed < Duration::from_secs(10),
        "with no gate there is nothing to wait for: {elapsed:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. a failed snapshot still opens the gate

#[tokio::test]
async fn a_failed_snapshot_still_opens_the_gate() {
    let _bash = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("failed");
    let events = dir.events();
    let command = append_command(&events, "command");
    let client = ScriptedClient::new(vec![calls_reply(vec![bash_call("c1", &command)]), text_reply("done")]);
    let gate = {
        let events = events.clone();
        tools_gate_after(move || {
            record(&events, "snapshot_start");
            std::thread::sleep(Duration::from_millis(80));
            record(&events, "snapshot_failed");
            Err("the file snapshot could not be taken: git is not installed".to_string())
        })
    };
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, Some(Arc::clone(&gate)), None).await
    };

    assert_eq!(end, TurnEnd::Replied);
    assert!(gate.is_open(), "a failed snapshot must not leave the gate shut");
    assert_eq!(
        gate.failure().as_deref(),
        Some("the file snapshot could not be taken: git is not installed"),
        "the reason is recorded on the gate, not lost"
    );
    assert_eq!(
        lines(&events),
        vec!["snapshot_start", "snapshot_failed", "command"],
        "the command is released only after the failure is known (upstream's finally: done.set())"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. one gate for the whole turn

#[tokio::test]
async fn every_command_of_a_turn_waits_on_one_gate() {
    let _bash = bash_gate();
    let dir = TempDir::new("shared");
    let events = dir.events();
    let first = append_command(&events, "command1");
    let second = append_command(&events, "command2");
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items: vec![user("task")],
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let cfg = base_cfg(dir.path());
    let client = ScriptedClient::new(vec![
        calls_reply(vec![bash_call("c1", &first)]),
        calls_reply(vec![bash_call("c2", &second)]),
        text_reply("done"),
    ]);
    let snapshots = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&snapshots);
    let wait_events = events.clone();
    let gate = tools_gate_after(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        record(&wait_events, "snapshot_start");
        std::thread::sleep(Duration::from_millis(200));
        record(&wait_events, "snapshot_done");
        Ok(())
    });
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let started = Instant::now();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, Some(Arc::clone(&gate)), None).await
    };
    let elapsed = started.elapsed();

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(
        snapshots.load(Ordering::SeqCst),
        1,
        "one snapshot per turn, not per command"
    );
    assert_eq!(
        lines(&events),
        vec!["snapshot_start", "snapshot_done", "command1", "command2"],
        "both commands run after the one snapshot, in order"
    );
    // The gate is per turn, not per command: once the single snapshot opened it, the second command finds it open
    // (`is_open`, not a new wait), which is why there is no second `snapshot_start` above and no second gate.
    assert!(gate.is_open(), "the one gate stayed open for the rest of the turn");
    assert!(
        elapsed < Duration::from_secs(5),
        "the second command must not be able to hang on a gate that is already open: {elapsed:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 7. an already-open gate costs nothing

#[tokio::test]
async fn an_already_open_gate_costs_no_wait() {
    let _bash = bash_gate();
    let (dir, mut store, mut meta, cfg) = init("open");
    let events = dir.events();
    let command = append_command(&events, "command");
    let client = ScriptedClient::new(vec![calls_reply(vec![bash_call("c1", &command)]), text_reply("done")]);
    let gate = Arc::new(ToolsGate::new());
    gate.set();
    let mut notes = Vec::new();
    let clock = || T0 + 1.0;
    let clock_fn: &dyn Fn() -> f64 = &clock;

    let started = Instant::now();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        ctx.io.clock = Some(clock_fn);
        drive(&mut ctx, Some(Arc::clone(&gate)), None).await
    };
    let elapsed = started.elapsed();

    assert_eq!(end, TurnEnd::Replied);
    assert_eq!(lines(&events), vec!["command"]);
    // 真正的判据是下面的 `waits() == 0`（不 park、不轮询）；墙钟上限只防挂起。并行全量跑时一次真实
    // bash 调用可能超过 2 秒（2026-12-22 观测到 2.74 秒，单跑 0.32 秒），故放宽到 10 秒。
    assert!(
        elapsed < Duration::from_secs(10),
        "an open gate is a no-op, not a 200 ms poll: {elapsed:?}"
    );
    assert_eq!(
        gate.waits(),
        0,
        "the turn polls `is_open` and never parks on an open gate"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 8. the blocking primitive parks and times out

#[test]
fn the_blocking_wait_parks_instead_of_spinning() {
    // Closed gate, 150 ms timeout: exactly one blocking wait, which returns false when the time is up. A spin loop
    // would show up as many waits in the same window; parking shows up as one.
    let gate = ToolsGate::new();
    let started = Instant::now();
    let opened = gate.wait(Duration::from_millis(150));
    let waited = started.elapsed();
    assert!(!opened, "nothing opened the gate");
    assert_eq!(gate.waits(), 1, "one parked wait is not a spin loop of them");
    assert!(
        waited >= Duration::from_millis(150),
        "the wait must honour its timeout: {waited:?}"
    );
    assert!(waited < Duration::from_secs(2), "and must not overrun it: {waited:?}");

    // A wakeup from another thread returns true as soon as the gate opens, well before the timeout.
    let gate = Arc::new(ToolsGate::new());
    let opener = Arc::clone(&gate);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        opener.set();
    });
    let started = Instant::now();
    assert!(gate.wait(Duration::from_secs(5)), "the set() must wake the parked wait");
    let woke = started.elapsed();
    assert!(
        woke < Duration::from_secs(2),
        "the wait must wake on set(), not wait out its timeout: {woke:?}"
    );

    // Already open: zero wait, and the poll form agrees.
    let gate = ToolsGate::new();
    gate.set();
    assert!(gate.is_open());
    assert!(
        gate.wait(Duration::ZERO),
        "an open gate is true even with a zero timeout"
    );

    // Not open, zero timeout: false, without parking.
    let gate = ToolsGate::new();
    assert!(!gate.wait(Duration::ZERO));
    assert!(gate.failure().is_none());
}
