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

mod lifecycle;
mod resume;
mod session;
mod submit;

#[allow(unused_imports)]
pub(crate) use session::initial_meta;
#[cfg(test)]
use session::open_calls;
pub(crate) use session::{capture_transcript_images, capture_transcript_images_if_needed, clock_hms, log_line};
use session::{last_assistant_text, set};
pub use session::{load_prompt, session_id, switch_api_in_dir};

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

#[cfg(test)]
mod tests;
