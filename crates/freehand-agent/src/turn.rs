//! One turn of the loop: call the model, run the tool calls it asks for, persist, repeat.
//!
//! Ported from `Agent.run_turn` (`agent.Agent.run_turn`). The ordering at the end of a turn is the part that must not
//! be "tidied": `docs/06-impl-agentloop.md` §2.2 shows each swap producing a specific corruption, so the sequence
//! below exists exactly as written:
//!
//! ```text
//! tool calls (serial, in order)  ->  load_transcript_if_edited("mid-turn")  ->  flush_notes()
//!     ->  append_note(status_line())  ->  save_transcript()  ->  save_meta()  ->  log(...)
//! ```
//!
//! Two decisions are visible in the types:
//!
//! * [`ModelClient`] owns the three provider-shaped operations the loop needs (`digest`, `tool_result`, `note`) as
//!   **defaulted** methods. A scripted test double only implements `call`; the real provider crate overrides them
//!   for the Chat/Anthropic transcript formats. That keeps this loop free of a provider enum while leaving the
//!   `call` signature untouched.
//! * Cancellation is a [`TurnEnd`], not an `Err`: a cancelled turn is a normal end state for the caller, and the
//!   `Result` channel is reserved for a model call that could not be answered (`docs/06-impl-agentloop.md` §1.3).

use freehand_core::keys as k;
use freehand_core::Settings as CfgSettings;

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use freehand_core::pricing::{cost_at, Rates, Usage};
use freehand_core::{base_model, invalid_arguments, lookup_pricing, tokens, LONG_CONTEXT_ABOVE};
use freehand_providers::cleanup::{Cleanup, Digest as CleanupDigest};
use freehand_providers::convert::Api;
use freehand_providers::send::SendReply;
use freehand_providers::{jsonpy, retry as provider_retry};
use serde_json::{json, Map, Value};
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;

use crate::agent::PendingMessage;
use crate::transcript::{self, Edited, TranscriptEdit, TranscriptStore};
use crate::{
    bash, compaction,
    item::{key as ik, ItemKind},
    journal, meta, progress, statusline,
};
use freehand_core::py::truthy as py_truthy;

mod accounting;
use accounting::*;
mod tool_bash;
use tool_bash::*;
mod call;
use call::*;
mod compaction_ops;
use compaction_ops::*;
mod edits;
use edits::*;
pub(crate) use edits::{adopt_edits, edit_tail, flush_notes, set_edit_tail, sync_edit_tail};
mod model;
pub use model::*;
mod recovery;
use recovery::*;
mod retry;
use retry::*;
mod tools;
use tools::*;
mod util;
use util::*;

/// The interval `tool_bash` polls an unopened snapshot gate at (`gate.wait(0.2)`, `agent.Agent.tool_bash`).
pub const TOOLS_GATE_POLL: Duration = Duration::from_millis(200);

/// What a turn ended as.
///
/// An `Incomplete` variant used to sit here, but no code path ever constructed it: a reply cut short is not an end
/// state, it is a reason to call the model again (`agent.Agent.run_turn`), which is what `run_turn` does inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    /// No tool calls were requested: the reply is the answer.
    Replied,
    /// The turn limit was reached.
    TurnsExhausted,
    /// The cost limit was reached. Separate from [`TurnEnd::TurnsExhausted`] so the caller can report which limit
    /// fired (`agent.Agent.submit`/`1688` says `stopped_max_cost`, `agent.Agent.submit` says `stopped_max_turns`).
    MaxCost(String),
    /// `context_full` (`agent.Agent.submit`/`1751`): the conversation no longer fits the model's window and compaction
    /// either was not enabled or could not make it smaller. The text is the person-facing summary upstream returns.
    ContextFull(String),
    /// `stopped_usage_limit` (`agent.Agent.submit`): the ChatGPT plan (or Freehand's share of it) is exhausted.
    StoppedUsageLimit,
    /// `stopped_refusal` (`agent.Agent.submit`): the model's safety classifier declined the turn. The text is what the
    /// person is told.
    StoppedRefusal(String),
    /// The person cancelled.
    Cancelled,
}

/// The read-only inputs and the injected seams of a turn: the person's stop button, the observer, the clocks, the
/// hooks and the tool gate.
///
/// Every `Option` seam lives here on purpose. Nothing in this group is written once a turn is running, so a function
/// may hold a shared borrow of it (`&TurnIo`) while it mutates the turn's state: that split is what lets the retry
/// skeleton read the stop button and the observer without owning the whole context.
pub struct TurnIo<'a> {
    /// The person's stop button (`agent.Agent.__init__`). A fresh token per turn; a cancelled token is never revived.
    pub cancel: Option<CancellationToken>,
    /// `agent.observer`: `fn(kind, data)`, swallowing panics like `agent.Agent.__init__`.
    ///
    /// An `Arc` rather than a borrow because the provider layer runs the call on a thread of its own: the stream
    /// events of `_on_stream` (`agent.Agent.__init__`) have to travel there, which needs a `Send + Sync` handle.
    pub observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    /// `time.monotonic` for [`progress::Reminder`] (`agent.Agent.__init__`); `None` reads the real monotonic clock.
    pub monotonic: Option<progress::Clock>,
    /// `time.time` for the status line and `save_meta`'s `elapsed_s`; fixed clocks keep transcripts byte-stable.
    pub clock: Option<&'a dyn Fn() -> f64>,
    /// `random.uniform(0.9, 1.1)` (`agent.Agent.__init__`), the multiplier on every exponential wait. Left `None` the loop
    /// samples the clock; a test installs a fixed-seed sampler so a backoff sequence can be asserted exactly
    /// (A-M3-11) without depending on randomness.
    pub jitter: Option<&'a dyn Fn() -> f64>,
    /// `agent.tools_gate` (`agent.Agent.__init__`): the files' snapshot, opened by the interface that started the turn.
    ///
    /// A **bash** call waits for it before the command runs (`agent.Agent.__init__`); nothing else in the loop does,
    /// which is the whole point — the model gets its first call while the snapshot is still being taken. `None`
    /// (headless, CLI, a session with no workbench) is upstream's `gate is None`: no wait at all.
    pub tools_gate: Option<Arc<crate::agent::ToolsGate>>,
    /// `self.pre_bash_hook`/`post_bash_hook` (`agent.Agent.__init__`): the session's hooks, when an interface attached
    /// them. `None` runs no hook at all — the default for fixtures and temporary agents.
    pub hooks: Option<Arc<crate::hooks::Hooks>>,
    /// `agent.Agent._interactive` (0.2.0): a session can move between an interactive interface and a headless script,
    /// and `request_user_input` is an interactive host's tool only. [`run_turn`] reads it to decide whether a
    /// `request_user_input` call runs or comes back as `unknown tool`.
    pub interactive: bool,
    /// `self.user_input` (`agent.Agent.__init__`, 0.2.0): only interfaces that can collect answers install this
    /// tool. `None` — a headless run, a fixture, a host that cannot ask — leaves the call unanswered.
    pub user_input: Option<Arc<crate::questions::Questions>>,
}

/// The state a turn accumulates and rewrites: the transcript, its counters, the queued notes and the request
/// bookkeeping.
///
/// This is the only group the loop mutates, which is why the borrowed transcript lives here rather than with the
/// environment: a function that needs to rewrite an item list takes `&mut TurnCtx` and reads `state.store` in place
/// instead of moving the list out and putting it back.
pub struct TurnState<'a> {
    pub store: &'a mut TranscriptStore,
    pub meta: &'a mut Value,
    /// The outstanding notes and alerts, flushed into one message before the status line.
    pub notes: &'a mut Vec<String>,
    /// `agent._req`'s source: the number of the last request the session's call trace recorded (`calltrace.Trace.request`,
    /// `:93-108`), i.e. a **whole-session** counter that starts at `0` and is resumed from `requests.jsonl`
    /// (`calltrace.Trace.request`), never a per-turn one. The session driver passes its own counter here; left `None`, a
    /// bare [`run_turn`] counts in `request_seq` so the journal still gets a number, not `null`.
    pub requests: Option<&'a mut u64>,
    /// The number this state has handed out when `requests` is `None`.
    pub request_seq: u64,
    /// The number the most recent model call was sent as (`agent.Agent.run_turn`): `account()` journals it as `request`.
    pub last_request: Option<u64>,
    /// `resp["_latency_s"]` of the last successful call (`agent.Agent.run_turn`), for `latency_s` and `model_latency_s`.
    pub last_latency_s: f64,
    /// `self._compacting`: true while a summary request runs. It suppresses stream events (`agent.Agent.run_turn`) and
    /// marks the `model_call` journal line with `purpose: "compaction"` (`agent.Agent.run_turn`).
    pub compacting: bool,
    /// `self.context_est` (`agent.Agent`): the estimate after an edit until the next request reports usage (F93).
    pub context_est: Option<u64>,
    /// 0.1.6 cache keep-alive state: when the last request began, its wire body and cached prefix size.
    pub request_started: Option<f64>,
    pub cache_tokens: u64,
    pub keepalive_wire: Option<Value>,
    pub keepalive_t0: Option<f64>,
    pub keepalive_tokens: u64,
    /// `self._summary_key` (`agent.Agent.__init__`, 0.2.0): the fingerprint of the summary request that produced the
    /// compaction in effect. A service that rejects the compacted history gets it written to
    /// `meta["rejected_compaction"]`, so the same summary is never paid for twice.
    pub summary_key: String,
}

/// Where a turn runs: its directory, the config it obeys, the model client it asks, and the queue of messages typed
/// while it runs.
///
/// The values are read-only once the turn starts, so this group is borrowed shared by nearly every helper — which
/// is exactly why it is separate from [`TurnState`]: reading `env.cfg` cannot conflict with mutating `state.meta`.
pub struct TurnEnv<'a> {
    /// Where `transcript.json`, `meta.json` and `log/` live.
    pub dir: &'a Path,
    pub cfg: &'a Value,
    pub client: &'a dyn ModelClient,
    /// `agent._inbox` (`agent.Agent.__init__`): messages typed while a turn runs, with their image parts, in delivery
    /// order. The loop drains it at the top of every iteration (`agent.Agent.__init__`), before `turn += 1`.
    pub inbox: Option<&'a Mutex<Vec<PendingMessage>>>,
    /// Where the turn loop publishes its live context snapshot for the web controller (F92).
    pub live: Option<&'a Arc<Mutex<Value>>>,
}

/// Everything a turn needs that is not the model.
///
/// The three groups exist so a borrow can cover one without the other two: the loop reads the transcript through
/// `state.store` while it still mutates `state.meta`, and the injected seams sit in `io` where nothing writes them.
/// [`TurnCtx::new`] fills every field, so callers never enumerate them.
pub struct TurnCtx<'a> {
    pub state: TurnState<'a>,
    pub env: TurnEnv<'a>,
    pub io: TurnIo<'a>,
}

impl<'a> TurnCtx<'a> {
    pub fn new(
        store: &'a mut TranscriptStore,
        meta: &'a mut Value,
        cfg: &'a Value,
        dir: &'a Path,
        notes: &'a mut Vec<String>,
        client: &'a dyn ModelClient,
    ) -> Self {
        Self {
            state: TurnState {
                store,
                meta,
                notes,
                requests: None,
                request_seq: 0,
                last_request: None,
                last_latency_s: 0.0,
                compacting: false,
                context_est: None,
                request_started: None,
                cache_tokens: 0,
                keepalive_wire: None,
                keepalive_t0: None,
                keepalive_tokens: 0,
                summary_key: String::new(),
            },
            env: TurnEnv {
                dir,
                cfg,
                client,
                inbox: None,
                live: None,
            },
            io: TurnIo {
                cancel: None,
                observer: None,
                monotonic: None,
                clock: None,
                jitter: None,
                tools_gate: None,
                hooks: None,
                interactive: true,
                user_input: None,
            },
        }
    }
}

impl<'a> TurnState<'a> {
    /// The number the next request goes out as, and the one `account()` will journal.
    ///
    /// Upstream gets this from `provider.send` → `Agent.sending` → `Trace.request` (`agent.Agent.sending`), which
    /// bumps `self.n` *before* returning it (`calltrace.Trace.request`/`108`) and starts at `0`, so the
    /// first request of a session is `1` and every attempt — a retry included — takes the next number. That is why
    /// the bump lives here, at the one place an attempt is really sent, and not in `account()`: a retried attempt
    /// that fails still consumed a trace number upstream.
    fn next_request(&mut self) -> u64 {
        let number = match self.requests.as_deref_mut() {
            Some(counter) => {
                *counter += 1;
                *counter
            }
            None => {
                self.request_seq += 1;
                self.request_seq
            }
        };
        self.last_request = Some(number);
        number
    }
}

/// How one model call failed, as the loop sees it: the person stopped it, or the call could not be answered.
enum RunErr {
    Cancelled,
    Failed(ModelFailure),
}

impl From<ModelFailure> for RunErr {
    fn from(failure: ModelFailure) -> Self {
        RunErr::Failed(failure)
    }
}

/// Publish what `GET /api/sessions/{sid}/context` shows while a turn runs (F92): the live items, the last
/// reported context size and the configured window.
pub fn publish_live(ctx: &TurnCtx<'_>) {
    let Some(sink) = ctx.env.live else { return };
    let snapshot = json!({
        "items": ctx.state.store.items,
        "last_context_tokens": meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS),
        "context_window": ctx.env.cfg.get(k::CONTEXT_WINDOW).cloned().unwrap_or(Value::Null),
    });
    if let Ok(mut slot) = sink.lock() {
        *slot = snapshot;
    }
}

/// Run one turn. The caller loops until this returns something other than [`TurnEnd::Replied`].
pub async fn run_turn(ctx: &mut TurnCtx<'_>) -> Result<TurnEnd, ModelFailure> {
    ensure_meta(ctx);
    // 0.2.2.3: `meta.json` is model-writable (`bash`). Before any limit reads a counter, reconcile the in-memory
    // meta with the journal's lower bound (a session loaded from disk may carry rolled-back turn/cost counters).
    let floor_report = crate::meta_guard::enforce_floor(ctx.state.meta, &crate::meta_guard::journal_floor(ctx.env.dir));
    if !floor_report.is_empty() {
        journal_event(ctx, "meta_reverted", floor_report.fields("run_turn"));
    }
    publish_live(ctx);
    // `agent.Agent.journal`: "Keep session-wide turn numbers while giving each run its own loop budget." `meta["turn"]`
    // keeps accumulating across runs (the status line, `meta.json` and the journal name the session-wide number);
    // only the stop condition below is a difference. A resumed session therefore gets a fresh budget, which is the
    // #37 fix: `-c/--resume` used to start already over the limit.
    let start_turn = meta_u64(ctx.state.meta, meta::TURN);
    let mut empty_replies = 0u32;
    // `agent.Agent.start`: the reminder exists only when `progress_updates` is exactly `True`.
    let mut progress = progress_enabled(ctx.env.cfg).then(|| progress::Reminder::new(ctx.io.monotonic.clone()));
    // `agent.Agent.start`: after an overflow retry, that turn must not try to compact a second time.
    let mut overflow_compacted = false;
    // `rollback` (0.1.6): the pre-compaction items and edit flag while a summary is in effect.
    let mut rollback: Option<(Vec<Value>, bool)> = None;
    // `agent.Agent.run_turn` (0.2.0): Persistent reasoning keeps a deadline item in the transcript. A *headless* run
    // pins the one it started with — there is nobody to restore it if an edit dropped it — while an interactive run
    // re-reads it after every response, because the service may hand out a new one.
    let persistent = crate::agent::persistent_requested(ctx.env.cfg);
    let mut deadline = if persistent && !ctx.io.interactive {
        crate::agent::latest_deadline(&ctx.state.store.items)
    } else {
        None
    };
    'turn: loop {
        // `agent.Agent.start` — the stop conditions are checked *before* the turn counter moves, and the turn
        // limit compares against this run's first turn, not the session's.
        if meta_u64(ctx.state.meta, meta::TURN).saturating_sub(start_turn) >= max_turns(ctx.env.cfg) {
            return Ok(TurnEnd::TurnsExhausted);
        }
        if let Some(reason) = budget_stop(ctx.state.meta, ctx.env.cfg) {
            return Ok(TurnEnd::MaxCost(reason));
        }
        if is_cancelled(ctx) {
            return Ok(TurnEnd::Cancelled);
        }
        // `agent.Agent.run_turn` — another process or the person may have edited the transcript between turns.
        adopt_edits(ctx, "before the call")?;
        // `agent.Agent.run_turn` (0.2.0): the Persistent clock rides in the transcript, so an edit that dropped it
        // (or replaced it) would make every later request fail at the service. Stop instead of paying for that.
        if deadline.is_some() && crate::agent::latest_deadline(&ctx.state.store.items) != deadline {
            return Err(ModelFailure::new(
                "The edited transcript changed the Persistent deadline. Restore it to continue.",
            ));
        }
        // Older histories and offline edits may still refer to local files. Freeze them before the first send.
        if let Some(frozen) =
            crate::agent::capture_transcript_images_if_needed(ctx.env.cfg, ctx.env.dir, &ctx.state.store.items)
        {
            ctx.state.store.items = frozen;
            save_transcript_now(ctx, true)?;
        }
        // `agent.Agent.run_turn`: notes belong *before* the coming request, never after it.
        flush_notes(ctx);
        // `agent.Agent.run_turn`: queued/steered messages enter the transcript here, before the counter moves.
        consume_pending(ctx, rollback.as_mut().map(|(items, _)| items))?;
        bump(ctx.state.meta, meta::TURN, 1);
        publish_live(ctx);

        // `agent.Agent.run_turn`: threshold compaction, unless this turn already compacted for an overflow.
        // 0.1.6: remember the list before a summary; a service rejecting the compacted history restores it.
        if rollback.is_none() {
            // The pre-compaction snapshot is taken lazily, inside `compact_context`, only when a summary is really
            // applied; an ordinary turn that does not compact no longer clones the whole transcript.
            match compact_context(ctx, false, &mut rollback).await {
                Ok(true) | Ok(false) => {}
                Err(RunErr::Cancelled) => return Ok(TurnEnd::Cancelled),
                Err(RunErr::Failed(failure)) => return Err(failure),
            }
        }
        // `agent.Agent.run_turn`: the summary call may have spent money, so the limit is checked a second time.
        if let Some(reason) = budget_stop(ctx.state.meta, ctx.env.cfg) {
            return Ok(TurnEnd::MaxCost(reason));
        }
        // `agent.Agent.run_turn`: the reminder is appended straight to the provider, not through `notes`, then
        // journaled and saved so the transcript on disk is what the next request sends.
        if let Some(reminder) = progress.as_mut() {
            if let Some(note) = reminder.note() {
                append_note(ctx, note);
                journal_event(ctx, "progress_reminder", json!({"count": reminder.sent()}));
                save_transcript_now(ctx, true)?;
            }
        }

        observe(ctx, "model_call", json!({"turn": meta_u64(ctx.state.meta, meta::TURN)}));
        ctx.state.store.step_len = Some(ctx.state.store.saved_len); // 0.2.2: a mid-turn edit keeps the items added from here on
        ctx.state.request_started = Some(now(ctx));
        // `agent.Agent.run_turn`: with compaction enabled, remember what this request is made of. After the call the
        // service's reported `input_tokens` become the anchor `context_tokens` reuses.
        let provider = compaction::provider_name(ctx.env.cfg);
        let checkpoint = compaction::settings(ctx.env.cfg)
            .enabled
            .then(|| compaction::usage_checkpoint(&ctx.state.store.items, ctx.env.cfg, &provider));
        let reply = match call_model(ctx).await {
            Ok(reply) => reply,
            Err(RunErr::Cancelled) => return Ok(TurnEnd::Cancelled),
            Err(RunErr::Failed(failure)) => {
                match recover_call_failure(ctx, failure, persistent, &mut rollback, &mut overflow_compacted).await {
                    Ok(RepairOutcome::Continue) => continue 'turn,
                    Ok(RepairOutcome::End(end)) => return Ok(end),
                    Err(failure) => return Err(failure),
                }
            }
        };

        accept_model_reply(ctx, &reply, checkpoint);

        // `agent.Agent.run_turn`: a classifier refusal ends the turn before any output is digested, saved or run.
        if let Some(details) = refusal_details(&reply) {
            let discarded = reply.items.len();
            let category = details.get("category").cloned().unwrap_or(Value::Null);
            journal_event(
                ctx,
                "refusal",
                json!({"details": details, "discarded_blocks": discarded}),
            );
            let mut fields = Map::new();
            fields.insert("category".to_string(), category.clone());
            fields.insert("discarded_blocks".to_string(), json!(discarded));
            ctx.env.client.trace_note("refusal", fields);
            log(
                ctx,
                &format!(
                    "classifier refusal [{}] on {}: stopped",
                    category.as_str().unwrap_or("unknown"),
                    crate::agent::py_str(ctx.env.cfg.get(k::MODEL))
                ),
            );
            let suffix = category
                .as_str()
                .filter(|category| !category.is_empty())
                .map(|category| format!(" ({category})"))
                .unwrap_or_default();
            return Ok(TurnEnd::StoppedRefusal(format!(
                "the model's safety classifier declined this turn{suffix}; nothing from that response was kept or run"
            )));
        }

        // `agent.Agent.run_turn` (0.2.0): an expired Persistent clock ends the run before the response is digested —
        // nothing from it can be sent back.
        if persistent
            && reply
                .incomplete_details
                .as_ref()
                .and_then(|details| details.get("reason"))
                .and_then(Value::as_str)
                == Some("reasoning_deadline_exceeded")
        {
            return Err(ModelFailure::new(crate::agent::DEADLINE_EXPIRED));
        }
        // `keep_reasoning = persistent or bool(cfg.get("keep_reasoning_items", True))`: the encrypted reasoning *is*
        // the Persistent conversation, so it is never dropped for a persistent session.
        let keep_reasoning = persistent || py_bool(ctx.env.cfg.get(k::KEEP_REASONING_ITEMS), true);
        let Digest {
            items: new_items,
            calls,
            reply: text,
        } = ctx.env.client.digest(&reply, keep_reasoning);
        // 0.2.1 (`agent.Agent.run_turn`): reasoning/thinking blocks the service says it dropped from the
        // request. Journal them, and prune the transcript of the same items (Responses only).
        let transformations = reply.input_transformations.clone().filter(py_truthy);
        if let Some(entries) = &transformations {
            journal_event(ctx, "input_transformations", json!({"entries": entries}));
        }
        let prune = transformations
            .as_ref()
            .filter(|value| value.as_array().is_some_and(|list| !list.is_empty()));
        if persistent {
            // `latest_deadline(new_items) or deadline`: the service may hand out a new clock on any response.
            deadline = crate::agent::latest_deadline(&new_items).or(deadline);
            if deadline.is_none() {
                return Err(ModelFailure::new(
                    "No Persistent deadline returned. Check whether this connection supports it.",
                ));
            }
        }
        if context_exhausted(&reply) {
            // 0.2.2 (`agent.Agent.run_turn`): a paid, accepted input, but no usable assistant output. Never replay or
            // run a partial call; keep only the user items (and a Persistent deadline) from the response.
            ctx.state.store.items.extend(
                new_items
                    .iter()
                    .filter(|item| {
                        item.get(ik::ROLE).and_then(Value::as_str) == Some("user")
                            || (persistent && item.get("type").and_then(Value::as_str) == Some("reasoning_deadline"))
                    })
                    .cloned(),
            );
            if let Some(entries) = prune {
                let entries = entries.as_array().map(Vec::as_slice).unwrap_or(&[]);
                ctx.env
                    .client
                    .prune_transformations(&mut ctx.state.store.items, entries, &[]);
            }
            save_transcript_now(ctx, true)?;
            save_meta_now(ctx)?;
            if rollback.is_none() {
                // Roll back a rejected summary to the accepted input, including mid-turn messages. The snapshot is
                // filled lazily by `compact_context` right before it replaces the items.
                match compact_context(ctx, true, &mut rollback).await {
                    Ok(true) => {
                        overflow_compacted = true;
                        continue 'turn;
                    }
                    Ok(false) => {}
                    Err(RunErr::Cancelled) => return Ok(TurnEnd::Cancelled),
                    Err(RunErr::Failed(failure)) => return Err(failure),
                }
            }
            return Ok(TurnEnd::ContextFull(context_full_message(ctx)));
        }
        // 0.2.2 (`agent.Agent.run_turn`): the request was accepted, so the previous compaction no longer needs to be
        // rolled back, and a later overflow may compact again.
        rollback = None;
        overflow_compacted = false;

        if calls.is_empty() && text.trim().is_empty() && reply.status != "incomplete" {
            if let Some(end) = retry_empty_reply(ctx, &new_items, persistent, &mut empty_replies, prune).await? {
                return Ok(end);
            }
            continue;
        }
        empty_replies = 0;
        // `agent.Agent.run_turn`: only a reply with text counts as progress, and only after the empty-reply branch
        // has decided it is not a retry.
        if let Some(reminder) = progress.as_mut() {
            reminder.observe(&text);
        }

        let response_start = ctx.state.store.items.len();
        let new_reasoning_ids: Vec<String> = if prune.is_some() {
            new_items
                .iter()
                .filter(|item| item.get("type").and_then(Value::as_str) == Some("reasoning"))
                .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        } else {
            Vec::new()
        };
        ctx.state.store.items.extend(new_items);
        publish_live(ctx);
        if reply.status == "incomplete" {
            // `agent.now`: `json.dumps(resp.get("incomplete_details"))`. The value now travels from the client
            // (it used to be absent, so this line always wrote `null`); a client that genuinely had none still
            // prints `null`, which is what upstream prints then too.
            ctx.state.notes.push(format!(
                "[harness] the model response was cut off: {}",
                jsonpy::dumps(reply.incomplete_details.as_ref().unwrap_or(&Value::Null))
            ));
        }
        if !text.is_empty() {
            journal_event(ctx, "assistant", json!({"text": text}));
        }
        if !calls.is_empty() {
            save_mid_turn(ctx)?; // 0.2.2: the calls are on disk before any of them runs
        }

        match run_tool_calls(ctx, &calls).await? {
            ToolPhase::Done => {}
            ToolPhase::Cancelled => return Ok(TurnEnd::Cancelled),
        }

        persist_turn_end(ctx, &calls, response_start, prune, &new_reasoning_ids)?;

        // `agent.Agent.run_turn`: the turn ends only when there were no tool calls **and** the reply was not cut
        // short. An incomplete reply means the model ran out of room, so the loop calls it again rather than
        // ending the turn — the turn limit above is what keeps that from running forever.
        if calls.is_empty() && reply.status != "incomplete" {
            return Ok(TurnEnd::Replied);
        }
    }
}

#[cfg(test)]
mod tests;

/// Owns the subtasks of one model reply.
///
/// Earlier this guard called `JoinHandle::abort()` on early return. That dropped `subtask::run` before its
/// `select!` could enter the cancel branch and call `kill_tree`, so only the direct child was killed by
/// `kill_on_drop`; its shell and tool descendants kept running. Now the guard cancels a dedicated child token and
/// the turn **awaits** every task, so each run performs its own process-tree cleanup. `Drop` still cancels the token
/// as a last-resort signal on panic/unwind, but never aborts a task that still has cleanup to do.
struct SubtaskGuard {
    handles: HashMap<usize, tokio::task::JoinHandle<Result<String, String>>>,
    cancel: CancellationToken,
}

impl Default for SubtaskGuard {
    fn default() -> Self {
        Self {
            handles: HashMap::new(),
            cancel: CancellationToken::new(),
        }
    }
}

impl SubtaskGuard {
    async fn cancel_and_wait(&mut self) {
        self.cancel.cancel();
        let handles: Vec<_> = self.handles.drain().map(|(_, handle)| handle).collect();
        for handle in handles {
            // A task that panicked still cannot be left behind; awaiting every handle is what gives its `run`
            // future time to finish `kill_tree` and close its pipes.
            let _ = handle.await;
        }
    }
}

impl Drop for SubtaskGuard {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod subtask_guard_tests;
