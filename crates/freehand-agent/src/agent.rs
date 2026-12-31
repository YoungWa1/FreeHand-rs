//! The object that owns a session: config, counters, transcript, and the control surface.
//!
//! Ported from `Agent` (`agent.Agent`). `run_turn` in [`crate::turn`] is one step; this is the loop around it
//! and the end-of-run bookkeeping: what `finish()` writes, what a crash writes, and what the caller's exit code
//! should be. Those three are separate in the runtime and must stay separate here — a cancelled run is not a crash.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_core::{hash::sha256_hex, keys as k, Settings as CfgSettings, VERSION};
use freehand_providers::calltrace;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::item::{key as ik, ItemKind};
use crate::journal::{journal_event, write_result};
use crate::meta;
use crate::transcript::{save_meta, save_meta_at, save_transcript, TranscriptStore};
use crate::turn::{self, ModelClient, TurnCtx, TurnEnd};
pub(crate) use freehand_core::py::py_str_opt as py_str;

/// `agent.Agent.interrupted`: what a tool call that the person interrupted is answered with, so the transcript stays valid.
const INTERRUPTED_TOOL_RESULT: &str = "[interrupted by the user before this finished]";

/// `NO_RESULT` (`agent.Agent.interrupted`): the result a tool call gets when a crash left it unanswered.
const NO_RESULT: &str = "[harness] this tool call has no result: the agent process stopped before it returned";

/// `agent.Agent.interrupted`: the person-facing text when the ChatGPT plan's usage is exhausted.
fn usage_limit_text() -> String {
    "Usage limit reached on your ChatGPT plan (or on Freehand's share of it). Manage usage: https://chatgpt.com/settings/usage".to_string()
}

/// `providers.Responses.PERSISTENT_MODELS` (0.2.0): the models that accept `reasoning_effort: "persistent"`.
///
/// The list lives on the provider class upstream; the agent is the only reader, so it is spelled here rather than
/// adding a provider-layer surface nothing else would use.
pub const PERSISTENT_MODELS: [&str; 1] = ["gpt-6.3-astra"];

/// `agent.PERSISTENT_UNAVAILABLE` (0.2.0): the sentence for a session that asks for `persistent` where it cannot work.
pub const PERSISTENT_UNAVAILABLE: &str = "Persistent requires a supported model and an OpenAI Responses API key.";

/// `agent.DEADLINE_EXPIRED` (0.2.0): the sentence for a reasoning deadline the service reports as exceeded.
pub const DEADLINE_EXPIRED: &str = "The Persistent reasoning deadline expired.";

/// `agent.supports_persistent(cfg)` (0.2.0): whether this config can select `reasoning_effort: "persistent"`.
///
/// The model name alone does not establish hosted clock support on a gateway or a ChatGPT plan: the request must go
/// to OpenAI's own Responses endpoint with an API key, not through a `gateway`, not to another base address, and not
/// signed by the ChatGPT login.
pub fn supports_persistent(cfg: &Value) -> bool {
    let provider = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES);
    if provider != freehand_providers::RESPONSES {
        return false;
    }
    if !cfg
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|model| PERSISTENT_MODELS.contains(&model))
    {
        return false;
    }
    if CfgSettings::new(cfg).gateway() {
        return false;
    }
    let own = freehand_providers::provider::Provider::Responses.api_base();
    let base = cfg
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|base| !base.is_empty())
        .unwrap_or(own);
    if base.trim_end_matches('/') != own.trim_end_matches('/') {
        return false;
    }
    let auth = cfg
        .get("auth")
        .and_then(Value::as_str)
        .filter(|mode| !mode.is_empty())
        .unwrap_or("auto");
    if !matches!(auth, "auto" | "api_key") {
        return false;
    }
    !crate::send_client::plan_signs_for(cfg)
}

/// `agent.latest_deadline(items)` (0.2.0): the newest `reasoning_deadline` item that carries a deadline.
///
/// The transcript's Persistent clock is one item the service wrote; every later request must still show it, which is
/// why compaction re-inserts it and an edit that removes it stops the run.
pub fn latest_deadline(items: &[Value]) -> Option<Value> {
    items
        .iter()
        .rev()
        .find(|item| {
            ItemKind::of(item) == ItemKind::ReasoningDeadline
                && item.get("deadline").is_some_and(freehand_core::py::truthy)
        })
        .cloned()
}

/// `agent.Agent.__init__`'s `self.cfg.get(k::REASONING_EFFORT) == "persistent"` (0.2.0).
pub fn persistent_requested(cfg: &Value) -> bool {
    CfgSettings::new(cfg).reasoning_effort() == Some("persistent")
}

/// The control surface: what a second thread (the TUI, the web server, a signal handler) is allowed to do to a
/// running agent. Deliberately small — cancel, and a queue of messages typed while the model was working.
///
/// The token lives behind a `Mutex` because `CancellationToken` can never be un-cancelled, and upstream's
/// `reset_cancel()` (`agent.Agent.reset_cancel`) has to hand the next turn a fresh one. `cancel()` is called from a
/// synchronous context (a UI click), so the lock is a `std::sync::Mutex` and the critical section never awaits.
#[derive(Debug, Clone, Default)]
pub struct Control {
    cancel: Arc<Mutex<CancellationToken>>,
}
impl Control {
    pub fn new() -> Self {
        Self::default()
    }
    /// Ask the running turn to stop. Idempotent, and it never panics (upstream swallows every error here,
    /// `agent.Agent._set_abort`).
    pub fn cancel(&self) {
        if let Ok(token) = self.cancel.lock() {
            token.cancel();
        }
    }
    pub fn token(&self) -> CancellationToken {
        self.cancel.lock().map(|token| token.clone()).unwrap_or_default()
    }
    pub fn is_cancelled(&self) -> bool {
        self.token().is_cancelled()
    }

    /// `reset_cancel()` (`agent.Agent.reset_cancel`): the next turn gets a token that has not been cancelled.
    pub fn reset(&self) {
        if let Ok(mut token) = self.cancel.lock() {
            *token = CancellationToken::new();
        }
    }
}

/// One message typed while a turn was running (`agent._inbox`'s `(text, images)` pair, `agent.Agent.__init__`).
///
/// The images are the provider parts as the interface captured them (`provider.user`'s list, `agent.Agent.__init__`);
/// an empty list is a plain text message, which is the only kind the live-steer transport can carry.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingMessage {
    pub text: String,
    pub images: Vec<Value>,
}

/// A handle the interface can keep after the `Agent` itself has moved to the turn's worker thread.
///
/// Upstream's `control.send` calls `self.agent.queue_message` while `work()` is running the same `Agent` on another
/// thread; Python has no borrow checker, Rust cannot hand out `&Agent` once it is owned by the worker. The two pieces
/// steering needs are independent of the rest of the agent — the inbox and the client that owns the live socket — so
/// they are shared here and the worker publishes the client into the slot when it builds one.
#[derive(Clone)]
pub struct SteerHandle {
    inbox: Arc<Mutex<Vec<PendingMessage>>>,
    client: Arc<Mutex<Option<Arc<dyn ModelClient>>>>,
    live: Arc<Mutex<Value>>,
}

impl SteerHandle {
    /// `queue_message(text)` (`agent.Agent.queue_message`).
    pub fn queue_message(&self, text: &str) {
        self.queue_message_with_images(text, Vec::new());
    }

    /// `queue_message(text, images)` with the provider's image parts.
    pub fn queue_message_with_images(&self, text: &str, images: Vec<Value>) {
        queue_into(&self.inbox, &self.client, text, images);
    }

    /// The running Agent's latest live context snapshot (F92), published by the turn loop.
    pub fn live_context(&self) -> Value {
        self.live.lock().unwrap_or_else(|error| error.into_inner()).clone()
    }

    /// `Agent.unqueue` for a message that went to the live-turn handle: take the newest exact text back.
    pub fn unqueue(&self, text: &str) -> bool {
        self.withdraw_pending(text).is_some()
    }

    /// `withdraw_pending` (`agent.Agent.withdraw_pending`, 0.2.0): take the newest exact text back and hand its
    /// image parts to the caller, so a withdrawn message can be put back in the composer complete.
    pub fn withdraw_pending(&self, text: &str) -> Option<Vec<Value>> {
        withdraw_from(&self.inbox, text)
    }
}

/// The body both `unqueue`/`withdraw_pending` share: the newest exact match, with its images.
fn withdraw_from(inbox: &Mutex<Vec<PendingMessage>>, text: &str) -> Option<Vec<Value>> {
    let mut inbox = inbox.lock().unwrap_or_else(|error| error.into_inner());
    for index in (0..inbox.len()).rev() {
        if inbox[index].text == text {
            return Some(inbox.remove(index).images);
        }
    }
    None
}

/// `Agent.queue_message`'s body, shared by the agent and a [`SteerHandle`] so both see one inbox.
fn queue_into(
    inbox: &Arc<Mutex<Vec<PendingMessage>>>,
    client: &Arc<Mutex<Option<Arc<dyn ModelClient>>>>,
    text: &str,
    images: Vec<Value>,
) {
    let mut inbox = inbox.lock().unwrap_or_else(|error| error.into_inner());
    inbox.push(PendingMessage {
        text: text.to_string(),
        images,
    });
    // `agent.Agent.queue_message`: a text-only message may steer the live response only while **no** message in the inbox
    // carries images — otherwise a later text would overtake an image waiting for the next call.
    let steerable = inbox.iter().all(|message| message.images.is_empty());
    drop(inbox);
    // A text-only message can be steered into a live WebSocket response (`providers.Anthropic.materialize_images.image`). It stays in the
    // inbox too: if the call is not on a socket, the next turn delivers it as usual.
    if steerable {
        let client = client.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(client) = client.as_ref() {
            client.steer(text);
        }
    }
}

/// `self.tools_gate` (`agent.Agent.__init__`): "an Event set once the files' snapshot is taken".
///
/// The two operations `tool_bash` relies on (`agent.Agent.__init__`) are `threading.Event`'s, with the same names and
/// the same semantics: [`ToolsGate::set`] is `Event.set`, and [`ToolsGate::wait`] is `Event.wait(timeout)` — `true`
/// when the event is set (immediately, when it already was) and `false` when the timeout ran out first.
///
/// The gate deliberately does not know *what* it guards. The controller starts the snapshot on a thread of its own
/// (`control.Controller.turn`, `snapshots.Snapshots._git`) and hands the gate to the agent; the loop only waits on it. That is
/// why a run with no workbench (`None`, upstream's `gate is None`) behaves exactly as before.
#[derive(Debug)]
pub struct ToolsGate {
    /// The event's flag, under the mutex a `Condvar` needs.
    open: Mutex<bool>,
    /// Wakes every waiter when [`ToolsGate::set`] runs. A timed wait is the timeout half of `Event.wait`.
    ready: Condvar,
    /// How many blocking [`ToolsGate::wait`] calls have been made. Diagnostics for the ordering tests: one wait that
    /// the condition variable parks is not the same as a spin loop of them.
    waits: AtomicU64,
    /// Why the snapshot failed, when it did. The gate is still opened in that case (`snapshots.Snapshots._git` puts
    /// `done.set()` in the innermost `finally`), so this is the only trace the failure leaves.
    failure: Mutex<Option<String>>,
}

impl ToolsGate {
    /// A closed gate: commands wait, the model does not.
    pub fn new() -> Self {
        Self {
            open: Mutex::new(false),
            ready: Condvar::new(),
            waits: AtomicU64::new(0),
            failure: Mutex::new(None),
        }
    }

    /// `Event.set()`: open the gate for every waiter, now and later.
    pub fn set(&self) {
        *self.open.lock().unwrap_or_else(|error| error.into_inner()) = true;
        self.ready.notify_all();
    }

    /// Whether the gate is open. Non-blocking, and it does not count as a wait.
    pub fn is_open(&self) -> bool {
        *self.open.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// `Event.wait(timeout)`: `true` if the gate was already open or opened within `timeout`, `false` on timeout.
    ///
    /// A zero timeout is a poll. The wait parks on a condition variable rather than spinning, so an unopened gate
    /// costs no CPU while it is waited on.
    pub fn wait(&self, timeout: Duration) -> bool {
        self.waits.fetch_add(1, Ordering::SeqCst);
        let mut open = self.open.lock().unwrap_or_else(|error| error.into_inner());
        if *open {
            return true;
        }
        if timeout.is_zero() {
            return false;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return *open;
            }
            let (guard, _) = self
                .ready
                .wait_timeout(open, left)
                .unwrap_or_else(|error| error.into_inner());
            open = guard;
            if *open {
                return true;
            }
        }
    }

    /// How many blocking waits have been attempted (diagnostics, and how a test tells a park from a spin).
    pub fn waits(&self) -> u64 {
        self.waits.load(Ordering::SeqCst)
    }

    /// Why the snapshot failed, if it did.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap_or_else(|error| error.into_inner()).clone()
    }

    /// Remember why the snapshot failed. The gate still opens — a failure must not deadlock every command.
    pub fn record_failure(&self, reason: &str) {
        *self.failure.lock().unwrap_or_else(|error| error.into_inner()) = Some(reason.to_string());
    }
}

impl Default for ToolsGate {
    fn default() -> Self {
        Self::new()
    }
}

/// `checkpoint_async` (`snapshots.Snapshots.checkpoint_async`) minus the store: run `work` on a thread of its own and open the gate
/// in a `finally`.
///
/// The failure rule is copied from upstream verbatim. There, `checkpoint_async`'s worker is
/// `try: commit = checkpoint(...) finally: try: then(commit) finally: done.set()` — so **every** exit opens the
/// event: a `SnapshotError` (which `checkpoint` turns into `disabled` and a `None` commit, `snapshots.SnapshotError`),
/// any other exception, even an exception thrown by `then`. Only a permanent gate would be a bug: `tool_bash` waits
/// with no other bound (`agent.Agent.tool_bash`), so a gate that never opens hangs the turn forever. `work`'s error text is
/// kept on the gate (`ToolsGate::failure`) instead of being raised into the caller's thread, which has no one to
/// raise it to.
pub fn tools_gate_after<F>(work: F) -> Arc<ToolsGate>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let gate = Arc::new(ToolsGate::new());
    let opener = Arc::clone(&gate);
    let spawned = std::thread::Builder::new()
        .name("freehand-snapshot".to_string())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(reason)) => opener.record_failure(&reason),
                Err(_) => opener.record_failure("the snapshot panicked"),
            }
            // `finally: … done.set()` (`snapshots.Snapshots._git`): every path above still opens the gate.
            opener.set();
        });
    if spawned.is_err() {
        gate.record_failure("the snapshot thread could not be started");
        gate.set();
    }
    gate
}

/// How a run ended, which is also what the process exit code is derived from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// `done`: the model replied and nothing was left to do.
    Done,
    /// `replied` in interactive mode: one answer and out.
    Replied,
    /// `stopped_max_turns`: the turn limit fired.
    StoppedMaxTurns,
    /// `stopped_max_cost`: the cost limit fired.
    StoppedMaxCost,
    /// `stopped_refusal`: the model's classifier refused the request (`agent.Agent.run_turn`).
    StoppedRefusal,
    /// `stopped_usage_limit`: the plan's usage limit is exhausted (`agent.Agent.run_turn`).
    StoppedUsageLimit,
    /// `context_full`: the conversation no longer fits the model's window (`agent.Agent.run_turn`/`1751`).
    ContextFull,
    /// `error`: a model call failed for good.
    Error,
    /// The person cancelled. Its exit code is 130, not 1 — this is not a crash.
    Cancelled,
    /// The person pressed ^C during a headless run. Reported as `interrupted` with exit code 130, and **not** a
    /// crash even though it arrives through [`RunOutcome::Cancelled`]'s token: A-M4-09 only makes the difference
    /// visible when the CLI's watcher set [`Agent::user_interrupt`] first (`ui.Renderer.interrupted`).
    Interrupted,
}

impl RunOutcome {
    /// The `status` string written to `result.md` and the journal (`agent.Agent.journal`).
    pub fn status(&self) -> &'static str {
        match self {
            RunOutcome::Done => "done",
            RunOutcome::Replied => "replied",
            RunOutcome::StoppedMaxTurns => "stopped_max_turns",
            RunOutcome::StoppedMaxCost => "stopped_max_cost",
            RunOutcome::StoppedRefusal => "stopped_refusal",
            RunOutcome::StoppedUsageLimit => "stopped_usage_limit",
            RunOutcome::ContextFull => "context_full",
            RunOutcome::Error => "error",
            RunOutcome::Cancelled => "cancelled",
            RunOutcome::Interrupted => "interrupted",
        }
    }

    /// The process exit code: `0` clean, `1` failure, `2` usage, `130` cancelled.
    ///
    /// Upstream's `run()` returns `1 if status in ("error", "stopped_usage_limit") else 0`
    /// (`agent.Agent.start`, repeated by `ui.clean`), so the stop conditions are *not* failures. Cancellation is
    /// `130` because the CLI treats a keyboard interrupt as one, not as a crash.
    pub fn exit_code(&self) -> i32 {
        match self {
            RunOutcome::Done
            | RunOutcome::Replied
            | RunOutcome::StoppedMaxTurns
            | RunOutcome::StoppedMaxCost
            | RunOutcome::StoppedRefusal
            | RunOutcome::ContextFull => 0,
            RunOutcome::Error | RunOutcome::StoppedUsageLimit => 1,
            RunOutcome::Cancelled | RunOutcome::Interrupted => 130,
        }
    }
}

/// `agent.Agent.headless_checkpoint` (0.2.1): wraps one headless turn with the host's file checkpoint.
///
/// It is called with the message text and the item count before that message, and returns a guard dropped when the
/// turn ends (upstream's `with checkpoint(text, at):` context manager). `None` is a host with no checkpoints.
pub type HeadlessCheckpoint = Arc<dyn Fn(&str, usize) -> Box<dyn std::any::Any + Send> + Send + Sync>;

/// One session's state, and the operations that end it.
pub struct Agent {
    pub cfg: Value,
    pub meta: Value,
    pub store: TranscriptStore,
    pub dir: PathBuf,
    pub control: Control,
    /// `self.notes` (`agent.Agent`): alerts queued for the next request.
    pub notes: Vec<String>,
    /// `self.context_est` (`agent.Agent`): the estimate after an edit, until the service reports usage.
    pub context_est: Option<u64>,
    /// The model client, set by [`Agent::run`]; `submit()` needs it for `provider.user()` and the note shape.
    pub client: Option<Arc<dyn ModelClient>>,
    /// The same client in a slot a [`SteerHandle`] can read after this `Agent` moved to another thread. Keeping the
    /// `Arc` here is not a cycle: a `SendClient` knows nothing about the `Agent`.
    pub active_client: Arc<Mutex<Option<Arc<dyn ModelClient>>>>,
    /// Whether `meta.json` already described an earlier run (`load_state()` returned `True`).
    pub resumed: bool,
    /// `-p` mode: a cancelled run is then a crash (exit 1), not an interactive stop (exit 130). See A-M3-10.
    pub headless: bool,
    /// Set by the `-p` entry point's ^C watcher (before it cancels [`Agent::control`]) so [`Agent::run`] can tell
    /// the person's interrupt (A-M4-09: `interrupted()`, `finish`, exit 130) from a programmatic cancel (A-M3-10:
    /// crash, exit 1). `submit()` clears it together with the token; the interactive path never sets it.
    pub user_interrupt: Arc<AtomicBool>,
    /// The last `run_turn` summary (`run()` has no other way to hand it to `finish()`).
    pub last_summary: String,
    /// How the interface says to sign in again (`agent.Agent.run_turn`): the CLI sentence by default, `/login` in the TUI.
    pub login_hint: String,
    /// `time.time`, behind an injection point: `crate::turn::TurnCtx::io.clock` already freezes the status line's
    /// `min elapsed` for tests, but `run()` is the only way to drive a whole headless run, so the seam has to reach
    /// this loop. `None` reads the wall clock, exactly like leaving `TurnCtx::io.clock` unset.
    pub clock: Option<Arc<dyn Fn() -> f64 + Send + Sync>>,
    /// The call trace's request counter (`calltrace.Trace`), `agent._req`'s source: a whole-session number that
    /// starts at `0` and survives a restart because `Trace` re-reads it from `requests.jsonl` (`calltrace.Trace`).
    /// [`Agent::run`] hands it to the turn loop, which bumps it once per attempt actually sent.
    pub requests: u64,
    /// `agent.observer` (`agent.Agent`): what the interface does with a turn's events. The turn loop already
    /// has the seam (`TurnCtx::io.observer`); this field is what lets a caller that only holds the `Agent` — the web
    /// server's controller — install it before `run()`. `None` is the headless default: nothing to display.
    pub observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    /// `agent.headless_checkpoint` (`agent.Agent`, 0.2.1): the CLI's file checkpoint for headless turns.
    pub headless_checkpoint: Option<HeadlessCheckpoint>,
    /// The checkpoint a non-interactive `submit(text)` (`agent.headless` is the port's `interactive=False`) will
    /// enter around the next turn: the text and the item count before it.
    pending_headless_checkpoint: Option<(String, usize)>,
    /// `agent._inbox` (`agent.Agent`): messages typed while a turn was working, with their image parts, in
    /// delivery order. The turn loop drains it into the transcript (`crate::turn::TurnCtx::env.inbox`); the AGUI
    /// controller and the terminal can both add to it from another thread, which is why it is behind a `Mutex`.
    pub inbox: Arc<Mutex<Vec<PendingMessage>>>,
    /// Live context snapshot for `GET /api/sessions/{sid}/context` while a worker owns this Agent (F92).
    pub live_context: Arc<Mutex<Value>>,
    /// `agent.tools_gate` (`agent.Agent`, `control.Controller.messages`): the snapshot gate the controller sets at the start
    /// of a turn and clears in its `finally` (`control.Controller.messages`). Commands wait for it; the model's first call never
    /// does. `None` — a headless run, the CLI, a session with nothing to snapshot — is upstream's `gate is None`,
    /// and then no command waits at all.
    pub tools_gate: Option<Arc<ToolsGate>>,
    /// `agent.pre_bash_hook`/`post_bash_hook` (`agent.Agent`) and the three observational events: the session's
    /// lifecycle hooks (`hooks.py`). `None` means "never attached" — a headless fixture, a suggestion call, or an
    /// interface that does not offer hooks. Only [`Agent::attach_hooks`] sets it, so a temporary agent built for a
    /// title or a suggestion can never fire a user's notification hooks.
    pub hooks: Option<Arc<crate::hooks::Hooks>>,
    /// `providers.Copilot._ceiling` / `_applied` (0.1.6): the configured window ceiling and the last applied state.
    copilot_ceiling: Option<u64>,
    copilot_applied: Option<(String, Option<u64>)>,
    /// `self.user_input` (`agent.Agent.__init__`, 0.2.0): only interfaces that can collect answers install this
    /// tool. `None` keeps the session exactly as it was before the tool existed.
    pub user_input: Option<Arc<crate::questions::Questions>>,
    /// `self._interactive` (`agent.Agent.__init__`, 0.2.0): interactive until a run says otherwise. Moving between
    /// the two re-reads `prompt.md`, because the prompt names the tools the session actually offers.
    pub interactive: bool,
    /// The session's transport resources (H1): the call trace, the WebSocket state, the Copilot adapter, the HTTP
    /// carrier. Created once here and borrowed by every [`crate::send_client::SendClient`] the session builds, so
    /// the exclusive `calltrace.lock` is taken once per session instead of blocking 3 s on every later turn.
    pub shared: Arc<crate::send_client::SessionShared>,
    /// `self._lock_held` (`agent.Agent.__init__`, 0.2.2): this process holds the session lock right now. Shared with
    /// the [`SessionLock`] guards [`Agent::lock_session`] hands out so `locked_elsewhere` can tell our own lock from
    /// another process's.
    lock_held: Arc<AtomicBool>,
}

/// The per-session advisory lock returned by [`Agent::lock_session`] (0.2.2 tracks whether this process holds it).
///
/// Dropping it releases the file lock and clears the agent's `_lock_held` flag, in that order's upstream sense:
/// `agent.Agent._session_lock`'s `finally` clears the flag and unlocks.
#[derive(Debug)]
pub struct SessionLock {
    _guard: freehand_core::lock::LockGuard,
    held: Arc<AtomicBool>,
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        self.held.store(false, Ordering::SeqCst);
    }
}

mod resume;
mod submit;

impl Agent {
    /// Load a session from `dir`, creating the state files a first run expects.
    ///
    /// Mirrors `__init__` (`agent.ModelError.__init__`): the three directories, the exact `meta` defaults, then
    /// `load_state()`'s shallow merge and transcript load. `resumed` records what `load_state()` returned.
    ///
    /// `prompt.md` is read into the in-memory config here (`agent.Agent.start` re-reads it every run), so every
    /// entry point — headless `-p`, the TUI, ACP and the web server — sends the system prompt. Without this the
    /// callers that forgot to invoke [`load_prompt`] sent `instructions: null` (K-3).
    pub fn open(dir: &Path, mut cfg: Value) -> io::Result<Self> {
        for part in ["log", "log/outputs", ".state"] {
            std::fs::create_dir_all(dir.join(part))?;
        }
        load_prompt(dir, &mut cfg);
        let mut meta = initial_meta();
        let disk_meta = read_json(&crate::meta_path(dir));
        let has_meta = disk_meta
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|map| !map.is_empty());
        let store = TranscriptStore::load_with_meta(dir, &mut meta);
        // `agent.Agent.load_state` (0.2.0): `self._edit_tail = list(meta.get("transcript_edit_tail", ())) if
        // self.edited_pending else []` — without a pending edit the tail means nothing, so it is dropped here
        // rather than carried into the next save.
        if !store.edited_pending {
            turn::set_edit_tail(&mut meta, None);
        }
        // `agent.Agent.load_state`: True when a previous state existed (meta dict or transcript items).
        let resumed = has_meta || !store.items.is_empty();
        Ok(Self {
            cfg,
            meta,
            store,
            dir: dir.to_path_buf(),
            control: Control::new(),
            notes: Vec::new(),
            context_est: None,
            client: None,
            active_client: Arc::new(Mutex::new(None)),
            resumed,
            headless: false,
            user_interrupt: Arc::new(AtomicBool::new(false)),
            last_summary: String::new(),
            login_hint: crate::failure_text::LOGIN_HINT.to_string(),
            clock: None,
            requests: resumed_requests(dir),
            inbox: Arc::new(Mutex::new(Vec::new())),
            live_context: Arc::new(Mutex::new(Value::Null)),
            observer: None,
            headless_checkpoint: None,
            pending_headless_checkpoint: None,
            tools_gate: None,
            hooks: None,
            copilot_ceiling: None,
            copilot_applied: None,
            user_input: None,
            interactive: true,
            shared: crate::send_client::shared_for_session(dir),
            lock_held: Arc::new(AtomicBool::new(false)),
        })
    }

    /// `agent.Agent.start()` (0.2.2) for a resumed session: repair open tool calls a crash left unanswered.
    ///
    /// `Agent::open` already loaded state, config, prompt and transcript; what upstream does at the end of `start()`
    /// is this repair, and it must happen **before** any `submit()` appends the person's message: upstream journals
    /// `tool_result_repair` first and flushes the harness note in front of the new user item. The transcript format
    /// comes from the session's configured provider, not from a transport wrapper (so a wrapper that does not
    /// delegate `pair_calls` cannot silently make the repair a no-op).
    ///
    /// Locking matches `locked_elsewhere()`: another process running the session is left alone; this process's own
    /// [`SessionLock`] allows the repair. Repeating the call is idempotent — paired calls have results, so
    /// `pair_calls` adds nothing and no journal/note/save is repeated.
    pub fn start(&mut self) -> bool {
        if self.resumed && !self.locked_elsewhere() {
            self.repair_tool_pairs();
        }
        self.resumed
    }

    /// The transcript API the configured provider speaks (`Provider::transcript_api`).
    fn provider_api(&self) -> freehand_providers::convert::Api {
        freehand_providers::provider::Provider::get(self.cfg.get(k::PROVIDER).and_then(Value::as_str))
            .unwrap_or(freehand_providers::provider::Provider::Responses)
            .transcript_api()
    }

    /// `repair_tool_pairs()` (`agent.Agent.repair_tool_pairs`, 0.2.2): give every call left without a result an
    /// error result, note it for the model, journal `tool_result_repair`, and save transcript + meta.
    fn repair_tool_pairs(&mut self) -> usize {
        let api = self.provider_api();
        let added = freehand_providers::cleanup::Cleanup::new(api).pair_calls(&mut self.store.items, NO_RESULT);
        if added > 0 {
            self.notes.push(format!(
                "[harness] {added} tool call(s) had no result because the agent process stopped before they returned; each got an error result. Re-run them if still needed."
            ));
            let turn = self.meta_u64(meta::TURN);
            if journal_event(&self.dir, "tool_result_repair", json!({"added": added, "turn": turn})).is_ok() {
                let _ = self.save_transcript_with_images(true);
                let t0 = self.t0();
                let _ = save_meta(&self.dir, &mut self.meta, t0);
            }
        }
        added
    }

    /// Flush queued notes into the transcript without a [`ModelClient`] (the client-less `submit` paths, where
    /// the session's configured provider still decides the note item's shape).
    pub(super) fn flush_notes_for_provider(&mut self) {
        if self.notes.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.notes).join("\n");
        let note = match self.provider_api() {
            freehand_providers::convert::Api::Responses => freehand_core::tokens::dev_message(&text),
            freehand_providers::convert::Api::Chat => json!({"role": "user", "content": text}),
            freehand_providers::convert::Api::Anthropic => {
                json!({"role": "user", "content": [{"type": "text", "text": text}]})
            }
        };
        self.store.items.push(note);
    }

    /// The headless loop: `run_turn` until it stops being a reply, honouring `max_turns` and `max_cost`.
    ///
    /// The two limits are reported separately (`stopped_max_turns` / `stopped_max_cost`), because the caller shows
    /// the person which one fired. A cancelled run returns [`RunOutcome::Cancelled`] and does **not** go through
    /// [`Agent::crash`]: the stop button is not a crash. A cancelled run whose [`Agent::user_interrupt`] flag is set
    /// returns [`RunOutcome::Interrupted`] instead — the caller then records it with [`Agent::interrupted`] and
    /// `finish` (`ui.Renderer.interrupted`).
    pub async fn run(&mut self, client: Arc<dyn ModelClient>) -> RunOutcome {
        let lock = match self.lock_session() {
            Ok(lock) => lock,
            Err(error) => {
                self.last_summary = error.to_string();
                return RunOutcome::Error;
            }
        };
        let outcome = self.run_holding_session_lock(client).await;
        drop(lock);
        outcome
    }

    /// Run the headless loop while the caller already holds [`Agent::lock_session`].
    ///
    /// Production callers use this entry when the guard must also cover `finish`, matching upstream's `run()` where
    /// `_session_lock` surrounds start, the turn loop and finish. Calling [`Agent::run`] while already holding the
    /// guard would try to lock the same session a second time.
    pub async fn run_holding_session_lock(&mut self, client: Arc<dyn ModelClient>) -> RunOutcome {
        self.run_loop(client, false).await
    }

    /// Hold the per-session advisory lock across submit plus an interactive turn.
    ///
    /// Upstream keeps `_session_lock` around the whole of `submit()` (`agent.Agent._session_lock`). The Rust loop is split
    /// between the UI thread and an async worker, so the production callers hold this guard from before
    /// [`Agent::submit_keeping_cancel_with_images`] until after [`Agent::run_interactive`] returns.
    ///
    /// The probe is the ordered non-blocking one: `session.lock` is `LockKind::Session`, so the debug order stack
    /// sees the same nesting the blocking acquisitions do, and a held session is refused at once (`WouldBlock`).
    pub fn lock_session(&self) -> io::Result<SessionLock> {
        let path = freehand_session::paths::session_lock(&self.dir);
        let guard = freehand_core::lock::try_acquire_ordered(freehand_core::lock::LockKind::Session, &path).map_err(
            |error| {
                if error.kind() == io::ErrorKind::WouldBlock {
                    let name = self
                        .dir
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| self.dir.display().to_string());
                    io::Error::new(
                        io::ErrorKind::WouldBlock,
                        format!("session {name} is already running in another Freehand process"),
                    )
                } else {
                    error
                }
            },
        )?;
        self.lock_held.store(true, Ordering::SeqCst);
        Ok(SessionLock {
            _guard: guard,
            held: Arc::clone(&self.lock_held),
        })
    }

    /// `locked_elsewhere()` (`agent.Agent.locked_elsewhere`, 0.2.2): whether another Freehand process holds the
    /// session's lock — a turn runs there now (not in this process).
    ///
    /// A resume repairs open tool calls only when this is false, so a second window opening a session that is still
    /// running elsewhere does not append synthetic results to the live turn's transcript.
    pub fn locked_elsewhere(&self) -> bool {
        if self.lock_held.load(Ordering::SeqCst) {
            return false;
        }
        let path = freehand_session::paths::session_lock(&self.dir);
        freehand_core::lock::busy(&path).unwrap_or(false)
    }

    /// The interactive loop: [`Agent::run`] without the headless `task.md` first message, and with a plain reply
    /// reported as [`RunOutcome::Replied`] (`agent.Agent`, `run_turn(interactive=True)`).
    ///
    /// The caller has already appended the person's message with [`Agent::submit_keeping_cancel`]; the end-of-turn
    /// bookkeeping is [`Agent::settle_interactive`], not `finish()`. Starting from `task.md` is the one thing that
    /// differs: an interactive session's first message is the person's, already in the transcript.
    pub async fn run_interactive(&mut self, client: Arc<dyn ModelClient>) -> RunOutcome {
        self.run_loop(client, true).await
    }

    /// Install the client in both places: the agent's own field (used by `submit`) and the slot a [`SteerHandle`]
    /// reads. A caller that sets [`Agent::client`] directly still works, but mid-turn steering cannot see it until
    /// [`Agent::run`] starts; production paths use this method.
    /// `providers.Copilot.apply_window` (0.1.6): use the active prompt window the runtime reported, capped by the
    /// configured `context_window` ceiling. A previous measurement is not a permanent ceiling.
    fn apply_copilot_window(&mut self) {
        if CfgSettings::new(&self.cfg).provider() != Some(freehand_providers::COPILOT) {
            return;
        }
        let Some(sample) = self.meta.get(crate::meta::COPILOT_WINDOW).and_then(Value::as_object) else {
            return;
        };
        let model = CfgSettings::new(&self.cfg).model().unwrap_or("").to_string();
        if sample.get("model").and_then(Value::as_str) != Some(model.as_str()) {
            return;
        }
        let limit = sample
            .get("limit")
            .and_then(freehand_core::jsonnum::to_u64)
            .filter(|limit| *limit > 0);
        let Some(limit) = limit else { return };
        let current = CfgSettings::new(&self.cfg).context_window();
        if self.copilot_applied.as_ref() != Some(&(model.clone(), current)) {
            self.copilot_ceiling = current;
        }
        let window = match self.copilot_ceiling {
            Some(ceiling) if ceiling > 0 => limit.min(ceiling),
            _ => limit,
        };
        if let Some(map) = self.cfg.as_object_mut() {
            map.insert("context_window".to_string(), Value::from(window));
        }
        self.copilot_applied = Some((model, Some(window)));
    }

    pub fn set_client(&mut self, client: Arc<dyn ModelClient>) {
        self.client = Some(Arc::clone(&client));
        *self.active_client.lock().unwrap_or_else(|error| error.into_inner()) = Some(client);
    }

    /// A handle for a controller that will hand this `Agent` to a worker thread.
    pub fn steer_handle(&self) -> SteerHandle {
        SteerHandle {
            inbox: Arc::clone(&self.inbox),
            client: Arc::clone(&self.active_client),
            live: Arc::clone(&self.live_context),
        }
    }

    async fn run_loop(&mut self, client: Arc<dyn ModelClient>, interactive: bool) -> RunOutcome {
        self.set_client(Arc::clone(&client));
        self.apply_copilot_window();
        // `agent.Agent.run_turn`: a session can move between an interactive interface and a headless script, and
        // 0.2.0 re-reads the prompt on the way: the question tool is offered by interactive runs only.
        if self.interactive != interactive {
            self.interactive = interactive;
            if self.user_input.is_some() {
                self.reload_prompt();
            }
        }
        client.set_interactive(interactive);
        // `Agent.tools` (`agent.Agent.tools`, 0.2.0): the schema follows the host, so the client carries it too.
        self.apply_user_input_tool();
        client.set_user_input(
            self.user_input
                .as_ref()
                .filter(|_| crate::user_input::enabled(self))
                .map(|_| crate::questions::spec()),
        );
        // `Agent.start()` (`agent.Agent.start`): a resumed session repairs calls a crash left unanswered before
        // the first request. Without it the request is invalid (400) and every later turn repeats the failure.
        // 0.2.2: another process may still be running the turn that owns those open calls; leave it alone then.
        // Callers that submit first have already run `start()`; pairing is idempotent, so a second call adds nothing.
        let _ = self.start();
        let mut headless_task: Option<String> = None;
        if interactive {
            // `submit()` + `run_turn(interactive=True)` (`agent.Agent.run_turn`): no `task.md` read and no start/resume log.
        } else if !self.resumed {
            // `agent.Agent.run_turn`: the first message of a headless run is `task.md`, and saving it gives the
            // 401/400 rollback a `transcript.last_good.json` baseline.
            let task = freehand_core::fsutil::read_text(self.dir.join("task.md"))
                .unwrap_or_else(|_| "No task given.".to_string());
            self.store.items = vec![client.user(&task)];
            // 0.2.1 (`agent.Agent`): the task is journaled like any other user message.
            let turn = self.meta_u64(meta::TURN);
            let _ = journal_event(&self.dir, "user", json!({"text": task, "turn": turn}));
            headless_task = Some(task);
            if self.save_transcript_with_images(true).is_err() {
                self.last_summary = "the first transcript could not be written".to_string();
                return RunOutcome::Error;
            }
            log_line(
                &self.dir,
                &format!(
                    "start: model={} effort={} api={}",
                    py_str(self.cfg.get(k::MODEL)),
                    py_str(self.cfg.get(k::REASONING_EFFORT)),
                    py_str(self.cfg.get(k::API_BASE))
                ),
            );
        } else {
            log_line(
                &self.dir,
                &format!(
                    "resumed at turn {} ({} items)",
                    self.meta_u64(meta::TURN),
                    self.store.items.len()
                ),
            );
        }
        // 0.2.1 (`agent.Agent.start`/`submit`): a headless first run wraps `run_turn` with the task at item 0; a
        // non-interactive submit wraps the turn with its message and the item count before it; a resumed start
        // never takes a checkpoint.
        let start_checkpoint: Option<(String, usize)> = if interactive {
            self.pending_headless_checkpoint.take()
        } else if !self.resumed {
            self.pending_headless_checkpoint = None;
            headless_task.map(|task| (task, 0))
        } else {
            self.pending_headless_checkpoint = None;
            None
        };

        // One iteration: `run_turn` already drains every turn up to the stop condition. The loop stays because it is
        // the contract `Agent.run` has upstream (`agent.Agent.run`), and a future `run_turn` that signals "another
        // round" would return here instead of at the caller.
        #[allow(clippy::never_loop)]
        loop {
            let cancel = self.control.token();
            let clock = self.clock.clone();
            let observer = self.observer.clone();
            let tools_gate = self.tools_gate.clone();
            let checkpoint = start_checkpoint.as_ref().and_then(|(text, at)| {
                self.headless_checkpoint
                    .as_ref()
                    .map(|make| (Arc::clone(make), text.clone(), *at))
            });
            let (end, context_est) = {
                // The guard lives for the turn only, exactly upstream's `with checkpoint(text, at):`.
                let _headless_guard = checkpoint.as_ref().map(|(make, text, at)| make(text, *at));
                let mut ctx = TurnCtx::new(
                    &mut self.store,
                    &mut self.meta,
                    &self.cfg,
                    &self.dir,
                    &mut self.notes,
                    &*client,
                );
                ctx.io.cancel = Some(cancel);
                ctx.state.requests = Some(&mut self.requests);
                ctx.state.context_est = self.context_est;
                // `agent.tools_gate` (`agent.Agent.__init__`): the controller's snapshot gate. `None` is a run with nothing
                // to wait for, which is why the loop itself never creates one.
                ctx.io.tools_gate = tools_gate;
                // `agent._inbox` (`agent.Agent.__init__`): messages queued while the model worked are consumed by the loop
                // itself (`agent.Agent.__init__`), not by the caller.
                ctx.env.inbox = Some(&self.inbox);
                ctx.env.live = Some(&self.live_context);
                // `agent.Agent.__init__`: the interface's observer. A turn must not fail because a display did.
                ctx.io.observer = observer;
                ctx.io.hooks = self.hooks.clone();
                // `agent.Agent.run_turn` (0.2.0): the question tool runs only for an interactive host that installed
                // one; every other mode answers `unknown tool request_user_input`.
                ctx.io.interactive = interactive;
                ctx.io.user_input = self.user_input.clone();
                if let Some(clock) = clock.as_ref() {
                    ctx.io.clock = Some(&**clock);
                }
                let end = turn::run_turn(&mut ctx).await;
                (end, ctx.state.context_est)
            };
            self.context_est = context_est;
            let outcome = match end {
                Ok(TurnEnd::Replied) => {
                    self.last_summary = last_assistant_text(&self.store.items);
                    // `agent.Agent.run_turn`: the same reply is `done` headless and `replied` interactive.
                    if interactive {
                        RunOutcome::Replied
                    } else {
                        RunOutcome::Done
                    }
                }
                Ok(TurnEnd::TurnsExhausted) => {
                    self.last_summary = format!("max_turns={} reached", py_str(self.cfg.get(k::MAX_TURNS)));
                    RunOutcome::StoppedMaxTurns
                }
                Ok(TurnEnd::MaxCost(reason)) => {
                    self.last_summary = reason;
                    RunOutcome::StoppedMaxCost
                }
                Ok(TurnEnd::ContextFull(summary)) => {
                    // `agent.Agent.finish`/`1751`: the turn's own message is what `finish()` records and the person sees.
                    self.last_summary = summary;
                    RunOutcome::ContextFull
                }
                Ok(TurnEnd::StoppedUsageLimit) => {
                    self.last_summary = usage_limit_text();
                    RunOutcome::StoppedUsageLimit
                }
                Ok(TurnEnd::StoppedRefusal(summary)) => {
                    self.last_summary = summary;
                    RunOutcome::StoppedRefusal
                }
                Ok(TurnEnd::Cancelled) => {
                    // `A-M3-10`: a cancelled headless run is a crash in the runtime's eyes — `crashes += 1`,
                    // `last_error.txt`, exit 1 — while an interactive stop is a normal outcome (exit 130). The
                    // difference is the mode, not the intent.
                    if self.headless {
                        if self.user_interrupt.load(Ordering::SeqCst) {
                            // `A-M4-09`: a ^C is the person stopping the run, not a crash. The caller writes
                            // `interrupted()` and `finish()` in that order, because `run_headless` does.
                            self.last_summary.clear();
                            return RunOutcome::Interrupted;
                        }
                        self.last_summary = "interrupted".to_string();
                        if self.crash("interrupted").is_err() {
                            return RunOutcome::Error;
                        }
                        return RunOutcome::Error;
                    }
                    self.last_summary.clear();
                    RunOutcome::Cancelled
                }
                Err(failure) => {
                    // `agent.Agent.failure_text`: the `error` status carries `failure_text`, not the raw exception.
                    let provider = self
                        .cfg
                        .get("provider")
                        .and_then(Value::as_str)
                        .unwrap_or(freehand_providers::RESPONSES);
                    let auth = self.meta.get(meta::AUTH).and_then(Value::as_str);
                    let hint = if self.headless { &self.login_hint } else { "/login" };
                    self.last_summary = crate::failure_text::failure_text(&failure, &self.cfg, provider, auth, hint);
                    RunOutcome::Error
                }
            };
            // `run_turn` drains every turn up to the stop condition, so this loop normally returns on the first
            // iteration; it stays a loop because that is the contract `run()` has upstream.
            return outcome;
        }
    }

    /// `_append_user`'s `self._edit_tail.append(item)` half (`agent.Agent._append_user`, 0.2.0), for the paths that
    /// append a user message outside the turn loop (`submit`, `add_user_context`).
    fn push_user_item(&mut self, item: Value) {
        self.store.items.push(item.clone());
        if self.store.edited_pending {
            let mut tail = turn::edit_tail(&self.meta);
            tail.push(item);
            turn::set_edit_tail(&mut self.meta, Some(&tail));
        }
    }

    /// `cut_items(cut)` (`agent.Agent.cut_items`, 0.2.0): drop the items from `cut` on — and the same items from what
    /// a rejected edit would put back.
    ///
    /// The tail is a suffix of the transcript, so the two are popped together: an item that is no longer in the
    /// conversation must not come back through a rollback (`session.rewind`/`/undo` use this).
    pub fn cut_items(&mut self, cut: usize) {
        let cut = cut.min(self.store.items.len());
        let mut tail = turn::edit_tail(&self.meta);
        for item in self.store.items[cut..].iter().rev() {
            if tail.last() == Some(item) {
                tail.pop();
            }
        }
        turn::set_edit_tail(&mut self.meta, Some(&tail));
        self.store.items.truncate(cut);
    }

    /// `agent.observe(kind, **data)` (`agent.Agent.observe`): a display problem must never stop the agent.
    fn observe(&self, kind: &str, data: Value) {
        if let Some(observer) = &self.observer {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observer(kind, data)));
        }
    }

    /// `queue_message(text, images=None)` (`agent.Agent.queue_message`): keep a whole message for the next call.
    ///
    /// A text-only message may be delivered into the *running* response when the interface opted into mid-turn
    /// steering; otherwise it waits in the inbox and the turn loop drains it at `agent.Agent.queue_message`.
    pub fn queue_message(&self, text: &str) {
        self.queue_message_with_images(text, Vec::new());
    }

    /// [`Agent::queue_message`] with image parts, so a screenshot can wait for the next call like any text.
    pub fn queue_message_with_images(&self, text: &str, images: Vec<Value>) {
        queue_into(&self.inbox, &self.active_client, text, images);
    }

    /// `hooks.attach(agent, session_dir, cwd)` (`ui.Interactive.__init__`/ui.diff_view, `control.Controller.__init__`): wire the person's lifecycle
    /// hooks onto this agent, firing `on_session_start` once.
    ///
    /// `settings_path` is the `config.json` the interface actually reads (`Hub::settings_path` for the server, the
    /// home's config for the CLI), so an injected test home keeps the machine's hooks out.
    pub fn attach_hooks(&mut self, settings_path: &std::path::Path, cwd: &std::path::Path) {
        let session = self
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.hooks = Some(crate::hooks::Hooks::attach(
            settings_path.to_path_buf(),
            session,
            cwd.to_path_buf(),
        ));
    }

    /// `agent.user_input` (`agent.Agent.__init__`, 0.2.0): install the host's question collector and offer the
    /// `request_user_input` tool with it.
    ///
    /// Only an interface that can actually collect answers calls this — the terminal, the browser and the desktop
    /// app. A headless run, a fixture, ACP or a benchmark never does, and their prompt and tool list stay exactly
    /// as they were.
    pub fn install_user_input(&mut self, questions: Arc<crate::questions::Questions>) {
        self.user_input = Some(questions);
        self.apply_user_input_tool();
    }

    /// `agent.Agent.load_prompt`'s 0.2.0 half: the prompt names the question tool and `cfg["tools"]` carries its
    /// schema, but only while the session is interactive **and** a host installed one.
    ///
    /// `cfg["tools"]` is memory only (see [`load_prompt`]): the estimator and the usage fingerprint read it, the
    /// request builders build their own list from the same `tool_specs`, and the session layer never writes it out.
    fn apply_user_input_tool(&mut self) {
        if !crate::user_input::enabled(self) {
            return;
        }
        let Some(map) = self.cfg.as_object_mut() else { return };
        if let Some(Value::String(prompt)) = map.get_mut("prompt") {
            // `self.prompt.replace("Tool: bash.", "Tools: bash, request_user_input.", 1)`: the first occurrence
            // only, and only when the template really says that.
            if prompt.contains("Tool: bash.") {
                *prompt = prompt.replacen("Tool: bash.", "Tools: bash, request_user_input.", 1);
            }
        }
        let spec = crate::questions::spec();
        let name = spec.get(ik::NAME).cloned().unwrap_or(Value::Null);
        // `load_prompt` normally runs first (`Agent::open`); a config without a `tools` list gets none, exactly
        // like a caller that never called `load_prompt` at all.
        if let Some(Value::Array(tools)) = map.get_mut("tools") {
            if !tools.iter().any(|tool| tool.get(ik::NAME) == Some(&name)) {
                tools.push(spec);
            }
        }
    }

    /// `agent.Agent.start`/`run_turn` (0.2.0): re-read `prompt.md` for the mode this run is in.
    ///
    /// Upstream reloads the prompt when `run_turn`'s `interactive` differs from `self._interactive`, which is what
    /// removes `Tools: bash, request_user_input.` again when an interactive session becomes a headless script (and
    /// puts it back the other way). It is public for the same reason upstream's `load_prompt` is: an interface that
    /// changed a setting the prompt names calls it (`agent.Agent.load_prompt`).
    pub fn reload_prompt(&mut self) {
        load_prompt(&self.dir, &mut self.cfg);
        self.apply_user_input_tool();
    }

    /// `take_pending(limit=None)` (`agent.Agent.take_pending`): take queued messages with their images, in delivery order.
    pub fn take_pending(&self) -> Vec<PendingMessage> {
        let mut inbox = self.inbox.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut *inbox)
    }

    /// `take_inbox()` (`agent.Agent.take_inbox`): the text-only form, for an interface that has no place for images.
    pub fn take_inbox(&self) -> Vec<String> {
        self.take_pending().into_iter().map(|message| message.text).collect()
    }

    /// `unqueue(text)` (`agent.Agent.unqueue`): take back the latest matching message.
    ///
    /// Upstream refuses when the live transport may already have swallowed the message; with no steering socket
    /// every queued message is still here, so the latest exact match is always removable.
    pub fn unqueue(&self, text: &str) -> bool {
        self.withdraw_pending(text).is_some()
    }

    /// `withdraw_pending(text)` (`agent.Agent.withdraw_pending`, 0.2.0): take the latest matching message back and
    /// return its image parts. `Some(vec![])` is a text-only message; `None` is "nothing matched".
    ///
    /// Upstream's extra refusal (`if self._steer is not None and not images: return None`) is the steering caveat
    /// above: this port keeps no per-message record of what the live transport already took, so the newest exact
    /// match is always withdrawable.
    pub fn withdraw_pending(&self, text: &str) -> Option<Vec<Value>> {
        withdraw_from(&self.inbox, text)
    }

    /// `steered(texts)` (`agent.Agent.steered`): messages a *running* response took in mid-turn.
    ///
    /// Called by the transport's owner once the reply reports them (`agent.Agent.steered`). Each text is removed from
    /// the inbox at most once — a repeat with the same words is a different message and stays queued — and then
    /// journaled and observed as delivered, which is what puts it on the page.
    pub fn steered(&mut self, texts: &[String]) -> io::Result<()> {
        {
            let mut inbox = self.inbox.lock().unwrap_or_else(|error| error.into_inner());
            for text in texts {
                if let Some(index) = inbox
                    .iter()
                    .position(|message| message.text == *text && message.images.is_empty())
                {
                    inbox.remove(index);
                }
            }
        }
        let turn = self.meta_u64(meta::TURN);
        for text in texts {
            journal_event(
                &self.dir,
                "user",
                json!({"text": text, "queued": true, "steered": true, "turn": turn}),
            )?;
            self.observe("delivered", json!({"text": text, "steered": true}));
        }
        Ok(())
    }

    /// Freeze local image references, then save the transcript the way `Agent.save_transcript` does (0.1.6).
    fn save_transcript_with_images(&mut self, good: bool) -> io::Result<()> {
        let captured = capture_transcript_images(&self.cfg, &self.dir, &self.store.items);
        if captured != self.store.items {
            self.store.items = captured;
        }
        let edited_pending = self.store.edited_pending;
        save_transcript(&mut self.store, &self.dir, &mut self.meta, good)?;
        // `Agent.save_transcript` (0.2.0): `transcript_edit_tail` follows `transcript_edit_pending` in `meta`.
        turn::sync_edit_tail(&mut self.meta, edited_pending);
        Ok(())
    }

    /// `finish()`: the journal's `finish` event, `result.md`, and the final `save_transcript` + `save_meta`.
    ///
    /// The order is `agent.Agent.save_transcript` and it is not interchangeable: `result.md` first, so a failure there
    /// crashes while `meta.json` still says the run was in progress; then `save_transcript` (which moves
    /// `transcript_sha`), then `save_meta` (which persists that sha). Reversing the last two persists a stale hash
    /// and makes the next start treat the runtime's own transcript as a person's edit (`docs §2.2` fault 2).
    pub fn finish(&mut self, outcome: &RunOutcome, summary: &str) -> io::Result<()> {
        let status = outcome.status();
        set(&mut self.meta, meta::STATUS, json!(status));
        set(&mut self.meta, meta::FINISH_SUMMARY, json!(summary));
        write_result(&self.dir, status, summary)?;
        // `summary[:2000]` is a Python character slice, not a byte slice.
        let journal_summary: String = summary.chars().take(2000).collect();
        let turn = self.meta_u64(meta::TURN);
        journal_event(
            &self.dir,
            "finish",
            json!({"status": status, "summary": journal_summary, "turn": turn}),
        )?;
        self.save_transcript_with_images(true)?;
        let t0 = self.t0();
        save_meta(&self.dir, &mut self.meta, t0)?;
        log_line(
            &self.dir,
            &format!("finished: {status} after {turn} turns, {}", cost_text(&self.meta)),
        );
        Ok(())
    }

    /// `interrupted()` (`agent.Agent.interrupted`): the person stopped the turn.
    ///
    /// A tool call that was asked for and never answered would poison the next request, so every open call gets a
    /// `tool_result`; then the note the model has to see, the journal event, the idle status, and the reset of the
    /// stop button. The TUI's Esc and the headless ^C path share this — which is also why it is not folded into
    /// [`Agent::crash`]: an interruption is not a crash, and `crashes` must not move.
    pub fn interrupted(&mut self) -> io::Result<()> {
        let provider = self
            .cfg
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(freehand_providers::RESPONSES)
            .to_string();
        for call_id in open_calls(&self.store.items, &provider) {
            let item = match self.client.as_ref() {
                Some(client) => client.tool_result(call_id.as_deref(), INTERRUPTED_TOOL_RESULT),
                // `submit()` before the first `run()` has no client yet; the Responses result is this crate's default
                // shape, exactly the one the trait's default method would produce.
                None => json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": INTERRUPTED_TOOL_RESULT,
                }),
            };
            self.store.items.push(item);
        }
        self.notes
            .push("[harness] the user interrupted your previous turn.".to_string());
        let turn = self.meta_u64(meta::TURN);
        journal_event(&self.dir, "interrupt", json!({ "turn": turn }))?;
        set(&mut self.meta, meta::STATUS, json!("idle"));
        self.control.reset();
        self.save_transcript_with_images(true)?;
        let t0 = self.t0();
        save_meta(&self.dir, &mut self.meta, t0).map(|_| ())
    }

    /// `submit()`'s bookkeeping after the turn (`agent.Agent.submit`).
    ///
    /// A reply leaves the session `idle` and clears the summary; a stop condition keeps its own status and the
    /// summary as `finish_summary`; an `error` is also journaled as `turn_end` (the terminal shows it, `finish()`
    /// does not run for an interactive turn). No `result.md` here: only [`Agent::finish`] writes that, and it belongs
    /// to a headless run whose session is over.
    pub fn settle_interactive(&mut self, outcome: &RunOutcome, summary: &str) -> io::Result<()> {
        let status = outcome.status();
        let quiet = matches!(outcome, RunOutcome::Replied | RunOutcome::Done);
        set(&mut self.meta, meta::STATUS, json!(if quiet { "idle" } else { status }));
        set(
            &mut self.meta,
            meta::FINISH_SUMMARY,
            if quiet { Value::Null } else { json!(summary) },
        );
        if status == "error" {
            let turn = self.meta_u64(meta::TURN);
            journal_event(
                &self.dir,
                "turn_end",
                json!({ "status": status, "summary": summary, "turn": turn }),
            )?;
        }
        let t0 = self.t0();
        save_meta(&self.dir, &mut self.meta, t0).map(|_| ())
    }

    /// The crash path: `crashes += 1`, `last_error.txt`, journal `interrupt`, and a `good=false` save.
    ///
    /// `good=false` is the only place that flag is used (`agent.Agent.journal`): a crashed transcript must never become
    /// `transcript.last_good.json`. The save is wrapped in a swallow because `last_error.txt` is the one artefact
    /// that must survive, so it is written last (`agent.Agent.journal`).
    pub fn crash(&mut self, message: &str) -> io::Result<()> {
        log_line(&self.dir, &format!("crash:\n{message}"));
        set(&mut self.meta, meta::STATUS, json!("error"));
        bump(&mut self.meta, meta::CRASHES, 1);
        set(
            &mut self.meta,
            meta::FINISH_SUMMARY,
            json!("harness process crashed; see .state/last_error.txt"),
        );
        let turn = self.meta_u64(meta::TURN);
        let _ = journal_event(&self.dir, "interrupt", json!({"turn": turn}));
        let t0 = self.t0();
        let _ = save_transcript(&mut self.store, &self.dir, &mut self.meta, false)
            .and_then(|()| save_meta(&self.dir, &mut self.meta, t0));
        // Upstream keeps this in `state_dir/last_error.txt`. This crate's `dir` is the session root *and* the state
        // directory (see `transcript.rs`: `meta.json` sits beside `transcript.json`), so the report goes beside them.
        std::fs::write(crate::last_error_path(&self.dir), message)?;
        Ok(())
    }

    /// `sync()` (`agent.Agent.sync`): take up what another Freehand process saved since this one last did.
    pub fn sync(&mut self) -> io::Result<bool> {
        let Some(disk) = read_json(&crate::meta_path(&self.dir)) else {
            return Ok(false);
        };
        let Some(theirs) = disk.get(meta::TRANSCRIPT_SHA).and_then(Value::as_str) else {
            return Ok(false);
        };
        if theirs.is_empty() || theirs == self.store.transcript_sha {
            return Ok(false);
        }
        let Ok(raw) = std::fs::read(self.dir.join(crate::TRANSCRIPT)) else {
            return Ok(false);
        };
        if sha256_hex(&raw) != theirs {
            return Ok(false);
        }
        self.store = TranscriptStore::load_with_meta(&self.dir, &mut self.meta);
        // `load_state` again: the tail belongs to a pending edit, and this store may not have one.
        if !self.store.edited_pending {
            turn::set_edit_tail(&mut self.meta, None);
        }
        self.context_est = None;
        Ok(true)
    }

    fn meta_u64(&self, key: &str) -> u64 {
        self.meta
            .get(key)
            .and_then(Value::as_u64)
            .or_else(|| {
                self.meta
                    .get(key)
                    .and_then(Value::as_f64)
                    .map(|value| value.max(0.0) as u64)
            })
            .unwrap_or(0)
    }

    fn t0(&self) -> f64 {
        self.meta.get(meta::T0).and_then(Value::as_f64).unwrap_or_else(now_secs)
    }

    /// `Agent.switch_api` (`agent.Agent.switch_api`): move the session to another transcript API between turns.
    ///
    /// `transcript.json` is converted to the new format, earlier reasoning is left out (it only verifies for the model
    /// that wrote it), the model is told in a harness note, and `api_switch` is journaled. `None` means the two
    /// providers share a format and nothing changed.
    pub fn switch_api(
        &mut self,
        model: &str,
        provider: &str,
        settings: Map<String, Value>,
    ) -> Result<Option<String>, String> {
        // `load_transcript_if_edited(when="between turns")`: an edit on disk wins, exactly as it does before a submit.
        let _ = self
            .store
            .load_transcript_if_edited(&self.dir, &mut self.meta, &mut self.notes, "between turns");
        // `self._edit_tail.clear()` (`agent.Agent.switch_api`, 0.2.0): the transcript is about to be converted to
        // another API's format, so any tail a rejected edit would have put back no longer applies.
        turn::set_edit_tail(&mut self.meta, None);
        switch_api_state(
            &self.dir,
            &mut self.cfg,
            &mut self.store,
            &mut self.meta,
            Some(&mut self.notes),
            model,
            provider,
            settings,
        )
    }
}

/// Where a run ended, for callers that only have the `TurnEnd`.
pub fn outcome_of(end: TurnEnd) -> RunOutcome {
    match end {
        TurnEnd::Replied => RunOutcome::Done,
        TurnEnd::TurnsExhausted => RunOutcome::StoppedMaxTurns,
        TurnEnd::MaxCost(_) => RunOutcome::StoppedMaxCost,
        TurnEnd::ContextFull(_) => RunOutcome::ContextFull,
        TurnEnd::StoppedUsageLimit => RunOutcome::StoppedUsageLimit,
        TurnEnd::StoppedRefusal(_) => RunOutcome::StoppedRefusal,
        TurnEnd::Cancelled => RunOutcome::Cancelled,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// meta

/// The `meta` dictionary of `agent.Agent.__init__`, in insertion order so `meta.json` keeps upstream's key order.
pub(crate) fn initial_meta() -> Value {
    let entries: [(&str, Value); 30] = [
        (meta::TURN, json!(0)),
        (meta::T0, json!(now_secs())),
        (meta::STATUS, json!("running")),
        (meta::FINISH_SUMMARY, Value::Null),
        (meta::MODEL_CALLS, json!(0)),
        (meta::INPUT_TOKENS, json!(0)),
        (meta::CACHED_TOKENS, json!(0)),
        (meta::CACHE_WRITE_TOKENS, json!(0)),
        (meta::OUTPUT_TOKENS, json!(0)),
        (meta::REASONING_TOKENS, json!(0)),
        (meta::COST_USD, json!(0.0)),
        (meta::LAST_CONTEXT_TOKENS, json!(0)),
        (meta::MODEL_LATENCY_S, json!(0.0)),
        (meta::THROTTLE_WAITS, json!(0)),
        (meta::THROTTLE_WAIT_S, json!(0.0)),
        (meta::TOOL_CALLS, json!(0)),
        (meta::BASH_CALLS, json!(0)),
        (meta::PATCHES, json!(0)),
        (meta::IMAGES, json!(0)),
        (meta::RESTARTS, json!(0)),
        (meta::CRASHES, json!(0)),
        (meta::TRANSCRIPT_EDITS, json!(0)),
        (meta::CONFIG_RELOADS, json!(0)),
        (meta::PROMPT_RELOADS, json!(0)),
        (meta::SRC_HASH, json!("")),
        (meta::TRANSCRIPT_SHA, json!("")),
        (meta::VERSION, json!(VERSION)),
        (meta::COST_KNOWN, Value::Bool(true)),
        (meta::SESSION_ID, json!(session_id())),
        (meta::AUTH, Value::Null),
    ];
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

/// `uuid.uuid4().hex`: 32 lowercase hex characters. No `uuid` dependency, so the 128 bits come from SHA-256 over
/// the nanos clock, the pid and a process-local counter — the format is what `meta.json` promises, not the origin.
pub fn session_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let seed = format!("{nanos}-{}-{n}", std::process::id());
    sha256_hex(seed.as_bytes())[..32].to_string()
}

fn set(meta: &mut Value, key: &str, value: Value) {
    if let Some(map) = meta.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

fn bump(meta: &mut Value, key: &str, delta: i64) {
    let next = meta.get(key).and_then(Value::as_i64).unwrap_or(0).saturating_add(delta);
    set(meta, key, json!(next));
}

// ---------------------------------------------------------------------------------------------------------------------
// open tool calls, per transcript format

/// `provider.open_calls(items)` (`providers.Anthropic.open_calls`, providers._chat_effort, providers.Chat.read_stream): the call ids that were asked for
/// and never answered, so [`Agent::interrupted`] can close them.
///
/// The three transcript formats put the call and its result in different places, so the shape has to follow the
/// session's API rather than guessing from the items: a Responses `function_call` would look like nothing to the
/// Chat format and vice versa. `None` stands for a call whose id is missing, exactly as `item.get(ik::CALL_ID)` would.
fn open_calls(items: &[Value], provider: &str) -> Vec<Option<String>> {
    let answered: Vec<&str> = match provider {
        // Copilot's editable history is Chat-shaped (`Provider::transcript_api`, `providers.Responses`), so its calls
        // and results live where a Chat transcript's do.
        freehand_providers::CHAT | freehand_providers::COPILOT => items
            .iter()
            .filter(|item| item.get(ik::ROLE).and_then(Value::as_str) == Some("tool"))
            .filter_map(|item| item.get("tool_call_id").and_then(Value::as_str))
            .collect(),
        freehand_providers::ANTHROPIC => items
            .iter()
            .filter(|item| item.get(ik::ROLE).and_then(Value::as_str) == Some("user"))
            .filter_map(|item| item.get(ik::CONTENT).and_then(Value::as_array))
            .flatten()
            .filter(|part| ItemKind::of(part) == ItemKind::ToolResult)
            .filter_map(|part| part.get(ik::TOOL_USE_ID).and_then(Value::as_str))
            .collect(),
        _ => items
            .iter()
            .filter(|item| ItemKind::of(item) == ItemKind::FunctionCallOutput)
            .filter_map(|item| item.get(ik::CALL_ID).and_then(Value::as_str))
            .collect(),
    };
    let mut open = Vec::new();
    for item in items {
        match provider {
            freehand_providers::CHAT | freehand_providers::COPILOT => {
                if item.get(ik::ROLE).and_then(Value::as_str) != Some("assistant") {
                    continue;
                }
                for call in item.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let id = call.get("id").and_then(Value::as_str);
                    if !id.is_some_and(|id| answered.contains(&id)) {
                        open.push(id.map(str::to_string));
                    }
                }
            }
            freehand_providers::ANTHROPIC => {
                if item.get(ik::ROLE).and_then(Value::as_str) != Some("assistant") {
                    continue;
                }
                for part in item.get(ik::CONTENT).and_then(Value::as_array).into_iter().flatten() {
                    if ItemKind::of(part) != ItemKind::ToolUse {
                        continue;
                    }
                    let id = part.get("id").and_then(Value::as_str);
                    if !id.is_some_and(|id| answered.contains(&id)) {
                        open.push(id.map(str::to_string));
                    }
                }
            }
            _ => {
                if ItemKind::of(item) != ItemKind::FunctionCall {
                    continue;
                }
                let id = item.get(ik::CALL_ID).and_then(Value::as_str);
                if !id.is_some_and(|id| answered.contains(&id)) {
                    open.push(id.map(str::to_string));
                }
            }
        }
    }
    open
}

// ---------------------------------------------------------------------------------------------------------------------
// files and small helpers

fn read_json(path: &Path) -> Option<Value> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// The request number a previous run in this session stopped at (`calltrace.Trace.request`, calltrace.Trace.__init__).
///
/// `Trace.__init__` replays `requests.jsonl` and keeps the last `request` line's `n`, which is what makes the number
/// a *session* counter rather than a per-process one. This port does not write the trace yet (the send layer owns
/// that half), so it only reads it: a session with no trace starts at `0`, and one that already has one — written by
/// the runtime itself, or by a future trace-enabled port — continues where it left off instead of restarting at `1`.
fn resumed_requests(dir: &Path) -> u64 {
    let path = calltrace::trace_dir(dir).join(calltrace::REQUESTS_FILE);
    let Ok(text) = freehand_core::fsutil::read_text(path) else {
        return 0;
    };
    let mut last = 0;
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record.get("kind").and_then(Value::as_str) != Some("request") {
            continue;
        }
        if let Some(n) = record.get("n").and_then(Value::as_u64) {
            last = n;
        }
    }
    last
}

/// [`Agent::switch_api`] over a session directory instead of a live `Agent`: the server changes a setting while no
/// turn holds the agent (`control.apply_setting`), so it loads the transcript's state itself.
pub fn switch_api_in_dir(
    dir: &Path,
    cfg: &mut Value,
    model: &str,
    provider: &str,
    settings: Map<String, Value>,
) -> Result<Option<String>, String> {
    let mut meta = read_json(&crate::meta_path(dir)).unwrap_or_else(|| json!({}));
    let mut store = TranscriptStore::load_with_meta(dir, &mut meta);
    let changed = switch_api_state(dir, cfg, &mut store, &mut meta, None, model, provider, settings)?;
    Ok(changed)
}

/// The shared body of [`Agent::switch_api`] and [`switch_api_in_dir`].
fn switch_api_state(
    dir: &Path,
    cfg: &mut Value,
    store: &mut TranscriptStore,
    meta: &mut Value,
    notes: Option<&mut Vec<String>>,
    model: &str,
    provider: &str,
    settings: Map<String, Value>,
) -> Result<Option<String>, String> {
    let old_provider = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let old_api = freehand_providers::convert::Api::from_provider_name(&old_provider)
        .ok_or_else(|| format!("a session cannot move from {old_provider} to {provider}; start a new one with /new"))?;
    let new_api = freehand_providers::convert::Api::from_provider_name(provider)
        .ok_or_else(|| format!("a session cannot move from {old_provider} to {provider}; start a new one with /new"))?;
    // `imagefiles.capture(self)` before a format change (0.1.6): local file references become session snapshots.
    let captured = capture_transcript_images(cfg, dir, &store.items);
    if captured != store.items {
        store.items = captured;
    }
    let Some(items) = freehand_providers::convert::convert(&store.items, old_api, new_api) else {
        return Err(format!(
            "a session cannot move from {old_provider} to {provider}; start a new one with /new"
        ));
    };
    let before = store.items.len();
    store.items = items;
    if let Some(object) = cfg.as_object_mut() {
        object.insert("model".to_string(), Value::String(model.to_string()));
        object.insert("provider".to_string(), Value::String(provider.to_string()));
        for (key, value) in settings {
            object.insert(key, value);
        }
    }
    load_prompt(dir, cfg);
    if before > 0 {
        let format = freehand_providers::provider::format_names()
            .get(provider)
            .copied()
            .unwrap_or(provider);
        let note = format!(
            "[harness] the person switched the model from {old_provider} to {model}. {} was converted to the              {format} API format; earlier reasoning could not be carried over.",
            dir.join(crate::TRANSCRIPT).display()
        );
        match notes {
            // A live `Agent` queues it; `flush_notes` shapes it for the provider on the next turn.
            Some(notes) => notes.push(note),
            // A file-only switch has no live agent: write the note into the converted transcript, shaped for the new
            // format, so the model is told on its next request (`agent.Agent`).
            None => store.items.push(match provider {
                freehand_providers::CHAT | freehand_providers::COPILOT => {
                    json!({"role": "user", "content": note})
                }
                freehand_providers::ANTHROPIC => {
                    json!({"role": "user", "content": [{"type": "text", "text": note}]})
                }
                _ => freehand_core::tokens::dev_message(&note),
            }),
        }
        let _ = journal_event(
            dir,
            "api_switch",
            json!({
                "model": model,
                "before": old_provider,
                "after": provider,
                "items_before": before,
                "items_after": store.items.len(),
            }),
        );
    }
    save_transcript(store, dir, meta, true).map_err(|error| error.to_string())?;
    let t0 = meta
        .get(crate::meta::T0)
        .and_then(Value::as_f64)
        .unwrap_or_else(now_secs);
    save_meta_at(dir, meta, now_secs(), t0).map_err(|error| error.to_string())?;
    Ok(Some(
        freehand_providers::provider::format_names()
            .get(provider)
            .copied()
            .unwrap_or(provider)
            .to_string(),
    ))
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// The reply text of the last assistant item, which is what `run_turn` returns as `summary` upstream
/// (`agent.Agent.run_turn`). The loop only carries `TurnEnd`, so the text is recovered from the transcript it just wrote.
fn last_assistant_text(items: &[Value]) -> String {
    for item in items.iter().rev() {
        if item.get(ik::ROLE).and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        match item.get(ik::CONTENT) {
            Some(Value::String(text)) => return text.clone(),
            Some(Value::Array(parts)) => {
                return parts
                    .iter()
                    .filter_map(|part| part.get(ik::TEXT).and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .concat()
            }
            _ => continue,
        }
    }
    String::new()
}

/// `imagefiles.capture(self)` (0.1.6): freeze local file references in the transcript into `<session>/image-blobs`.
pub(crate) fn capture_transcript_images(cfg: &Value, dir: &Path, items: &[Value]) -> Vec<Value> {
    let provider = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES);
    let workdir = match cfg
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        Some(text) => PathBuf::from(text),
        None => PathBuf::from("/app"),
    };
    let limit = cfg
        .get("image_max_bytes")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .map(|value| (value as usize).min(freehand_core::imagefiles::MAX_BYTES))
        .unwrap_or(freehand_core::imagefiles::MAX_BYTES);
    freehand_core::imagefiles::capture_items(items, provider, &workdir, dir, limit)
}

/// `log()`'s file half (`agent.Agent.__init__`); the observer half belongs to the UI, which this crate does not carry.
pub(crate) fn log_line(dir: &Path, message: &str) {
    let log_dir = dir.join("log");
    let _ = std::fs::create_dir_all(&log_dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("harness.log"))
    {
        let _ = writeln!(file, "{} {message}", clock_hms());
    }
}

/// `time.strftime("%H:%M:%S")` for the log line. UTC is deliberate, as in `turn.rs`: a diagnostic aid does not
/// justify a timezone database.
pub(crate) fn clock_hms() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
        % 86_400;
    format!("{:02}:{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60, seconds % 60)
}

/// The cost segment of the `finished:` log line (`agent.Agent._session_lock`).
fn cost_text(meta: &Value) -> String {
    let snapshot = crate::meta::snapshot(meta);
    if !snapshot.cost_known {
        return "cost unknown".to_string();
    }
    format!("${:.2}", snapshot.cost_usd)
}

/// `Agent.start()` re-reads `prompt.md` for every run (`agent.Agent.start`): the file, not `config.json`, is the
/// prompt's home. The transcript path and the image wording are substituted in, because the same text is shown to
/// three APIs whose image blocks differ.
///
/// Shared by `freehand -p` and the web server: the server that forgot to call this sent `content: null` as the
/// system message and the gateway answered 422 "Input should be a valid string".
pub fn load_prompt(dir: &std::path::Path, cfg: &mut Value) {
    let provider_name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES);
    let image_part = match freehand_providers::provider::Provider::get(Some(provider_name)) {
        Ok(freehand_providers::provider::Provider::Chat) => "an image_url part",
        Ok(freehand_providers::provider::Provider::Anthropic) => "an image block",
        _ => "an input_image part",
    };
    let transcript = dir.join(crate::TRANSCRIPT);
    let text = freehand_core::fsutil::read_text(dir.join("prompt.md"))
        .unwrap_or_else(|_| "You are a coding agent.\n".to_string())
        .replace(freehand_core::prompt::TRANSCRIPT_PATH, &transcript.to_string_lossy())
        .replace(freehand_core::prompt::IMAGE_PART, image_part);
    // `agent.Agent.load_prompt`: `if cfg.get(k::PROGRESS_UPDATES) is True: self.prompt += _progress.PROMPT`. Appended after
    // the substitutions so a placeholder-looking string in the addendum can never be rewritten.
    let mut text = text;
    if CfgSettings::new(cfg).progress_updates() {
        text.push_str(crate::progress::PROMPT);
    }
    if let Some(map) = cfg.as_object_mut() {
        map.insert("prompt".to_string(), Value::String(text));
        // `Agent.tools` (`agent.Agent.tools`) is a property, not a config key; `compaction.context_tokens` reads it to
        // size the request. Keeping it in `cfg` is what lets the estimate and the usage fingerprint see it, and
        // `compaction::request_cfg` removes it before a summary request is built.
        //
        // **Memory only.** `tools` must never be written to `session/config.json` or any request body: it exists in
        // this in-memory map for the estimator and the fingerprint. Config writes go through the session layer and
        // the provider request builders strip it; a future "serialise cfg" path must strip it too.
        let mut tools = freehand_core::tools::tool_specs(&freehand_core::tools::current_user());
        if crate::subtask::enabled() {
            tools.push(crate::subtask::tool_spec());
        }
        map.insert("tools".to_string(), Value::Array(tools));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `providers.Copilot.close/813-816/1184-1188`: only calls without a result are open, and each API stores the pair
    /// in its own shape. An item another format would call a result does not close anything.
    #[test]
    fn open_calls_are_read_in_the_sessions_own_transcript_format() {
        let responses = vec![
            json!({"type": "function_call", "call_id": "a", "name": "bash"}),
            json!({"type": "function_call_output", "call_id": "a", "output": "ok"}),
            json!({"type": "function_call", "call_id": "b", "name": "bash"}),
            json!({"role": "tool", "tool_call_id": "b", "content": "ok"}),
        ];
        assert_eq!(
            open_calls(&responses, freehand_providers::RESPONSES),
            vec![Some("b".to_string())],
            "a Chat-shaped result does not answer a Responses call"
        );

        let chat = vec![
            json!({"role": "assistant", "tool_calls": [{"id": "a"}, {"id": "b"}]}),
            json!({"role": "tool", "tool_call_id": "a", "content": "ok"}),
            json!({"type": "function_call", "call_id": "x"}),
        ];
        assert_eq!(open_calls(&chat, freehand_providers::CHAT), vec![Some("b".to_string())]);
        // `providers.Copilot` extends Chat, so a Copilot transcript is read the same way.
        assert_eq!(
            open_calls(&chat, freehand_providers::COPILOT),
            vec![Some("b".to_string())],
            "Copilot keeps Chat-shaped calls and results"
        );

        let anthropic = vec![
            json!({"role": "assistant", "content": [
                {"type": "text", "text": "one moment"},
                {"type": "tool_use", "id": "a", "name": "bash"},
                {"type": "tool_use", "id": "b", "name": "bash"},
            ]}),
            json!({"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "a", "content": "ok"},
            ]}),
            json!({"role": "assistant", "tool_calls": [{"id": "c"}]}),
        ];
        assert_eq!(
            open_calls(&anthropic, freehand_providers::ANTHROPIC),
            vec![Some("b".to_string())]
        );
    }

    #[test]
    fn switch_api_converts_the_transcript_and_journals_the_change() {
        let dir = std::env::temp_dir().join(format!("fh-switch-api-{}-{}", std::process::id(), session_id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("log")).unwrap();
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        let items = json!([{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello"}]}]);
        std::fs::write(
            dir.join(crate::TRANSCRIPT),
            crate::transcript::py_dumps_indent(&json!({"items": items})),
        )
        .unwrap();
        std::fs::write(dir.join("prompt.md"), "You are a coding agent. {image_part}").unwrap();
        std::fs::write(dir.join(".state").join("meta.json"), "{\"t0\": 0, \"turn\": 0}").unwrap();
        let mut cfg = json!({"provider": "openai-responses", "model": "gpt-6.1-sol", "api_base": "https://gw/v1"});
        let mut settings = Map::new();
        settings.insert("api_base".into(), json!("https://gw/anthropic"));
        let format = switch_api_in_dir(&dir, &mut cfg, "claude-opus-5-5", "anthropic", settings)
            .expect("the transcript converts");
        assert_eq!(format.as_deref(), Some("Anthropic Messages"));
        assert_eq!(cfg["provider"], "anthropic");
        assert_eq!(cfg["model"], "claude-opus-5-5");
        let saved: Value =
            serde_json::from_str(&freehand_core::fsutil::read_text(dir.join(crate::TRANSCRIPT)).unwrap()).unwrap();
        assert_eq!(saved["items"][0]["role"], "user");
        assert_eq!(saved["items"][0]["content"][0]["type"], "text");
        let journal = freehand_core::fsutil::read_text(dir.join("log").join("journal.jsonl")).unwrap();
        assert!(journal.contains("\"kind\": \"api_switch\""), "{journal}");
        assert!(journal.contains("\"items_before\": 1"), "{journal}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 0.1.5 `_session_lock`: a second holder in the same directory is refused with the upstream sentence.
    #[test]
    fn a_session_can_only_be_running_once() {
        let dir = std::env::temp_dir().join(format!("fh-agent-session-lock-{}-{}", std::process::id(), session_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let agent = Agent::open(&dir, json!({})).expect("open");
        let first = agent.lock_session().expect("first lock");
        let error = agent.lock_session().expect_err("second lock is refused");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(error
            .to_string()
            .contains("is already running in another Freehand process"));
        drop(first);
        agent.lock_session().expect("the lock is released");
        drop(agent);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `agent.Agent.add_user_context`: a call without an id still gets a result, with the id left null the way the transcript has it.
    #[test]
    fn an_open_call_without_an_id_is_still_closed() {
        let items = vec![json!({"type": "function_call", "name": "bash"})];
        assert_eq!(open_calls(&items, freehand_providers::RESPONSES), vec![None]);
    }
}
