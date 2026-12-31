//! Session loading, meta merging, switch-api and persistence helpers.
//!
//! Moved out of `agent.rs` unchanged.

use super::*;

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
        let mut store = TranscriptStore::load_with_meta(dir, &mut meta);
        // `agent.Agent.load_state` (0.2.0): `self._edit_tail = list(meta.get("transcript_edit_tail", ())) if
        // self.edited_pending else []`. 0.2.2.3 trust boundary: `meta.json` is model-writable (`bash`), so the
        // `transcript_edit_pending` flag and `transcript_edit_tail` merged from disk are not trusted. Only an edit
        // adopted in this process (`adopt_edits`) may arm the provisional edit whose tail a rejected request puts
        // back; a disk flag/tail is dropped and the counters are reconciled with the journal floor.
        let untrusted_edit = store.edited_pending || meta.get(meta::TRANSCRIPT_EDIT_TAIL).is_some();
        store.edited_pending = false;
        turn::set_edit_tail(&mut meta, None);
        let report = crate::meta_guard::guard_loaded(&mut meta, dir);
        if untrusted_edit || !report.is_empty() {
            let _ = journal_event(
                dir,
                "meta_reverted",
                json!({"source": "open", "keys": report.keys, "cost_known_forced_false": report.cost_unknown, "transcript_edit_discarded": untrusted_edit}),
            );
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

    /// Freeze local image references, then save the transcript the way `Agent.save_transcript` does (0.1.6).
    pub(super) fn save_transcript_with_images(&mut self, good: bool) -> io::Result<()> {
        if let Some(captured) = capture_transcript_images_if_needed(&self.cfg, &self.dir, &self.store.items) {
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
        let previous = self.meta.clone();
        self.store = TranscriptStore::load_with_meta(&self.dir, &mut self.meta);
        // 0.2.2.3 trust boundary: `meta.json` on disk may have been rewritten by the model through `bash`. Drop any
        // disk edit state (only `adopt_edits` in this process may arm it), clamp every monotonic counter back to the
        // in-memory value and raise anything below what the journal proves was already spent.
        let untrusted_edit = self.store.edited_pending || self.meta.get(meta::TRANSCRIPT_EDIT_TAIL).is_some();
        self.store.edited_pending = false;
        turn::set_edit_tail(&mut self.meta, None);
        let mut report = crate::meta_guard::enforce_monotonic(&mut self.meta, &previous);
        let floor = crate::meta_guard::enforce_floor(&mut self.meta, &crate::meta_guard::journal_floor(&self.dir));
        report.keys.extend(floor.keys);
        report.cost_unknown |= floor.cost_unknown;
        if untrusted_edit || !report.is_empty() {
            let _ = journal_event(
                &self.dir,
                "meta_reverted",
                json!({"source": "sync", "keys": report.keys, "cost_known_forced_false": report.cost_unknown, "transcript_edit_discarded": untrusted_edit}),
            );
        }
        self.context_est = None;
        Ok(true)
    }

    pub(super) fn meta_u64(&self, key: &str) -> u64 {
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

    pub(super) fn t0(&self) -> f64 {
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

pub(super) fn set(meta: &mut Value, key: &str, value: Value) {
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
pub(super) fn open_calls(items: &[Value], provider: &str) -> Vec<Option<String>> {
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
    // 0.2.2.3: this path has no live `Agent`; disk edit state is untrusted and counters are bounded by the journal.
    let untrusted_edit = store.edited_pending || meta.get(meta::TRANSCRIPT_EDIT_TAIL).is_some();
    store.edited_pending = false;
    turn::set_edit_tail(&mut meta, None);
    let report = crate::meta_guard::guard_loaded(&mut meta, dir);
    if untrusted_edit || !report.is_empty() {
        let _ = journal_event(
            dir,
            "meta_reverted",
            json!({"source": "switch_api", "keys": report.keys, "cost_known_forced_false": report.cost_unknown, "transcript_edit_discarded": untrusted_edit}),
        );
    }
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
    if let Some(captured) = capture_transcript_images_if_needed(cfg, dir, &store.items) {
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
pub(super) fn last_assistant_text(items: &[Value]) -> String {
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
    capture_with(cfg, |provider, workdir, limit| {
        freehand_core::imagefiles::capture_items(items, provider, &workdir, dir, limit)
    })
}

/// Fast path of [`capture_transcript_images`] for callers that own the item list: `None` when no item needs freezing,
/// so the common no-image turn avoids cloning the whole transcript.
pub(crate) fn capture_transcript_images_if_needed(cfg: &Value, dir: &Path, items: &[Value]) -> Option<Vec<Value>> {
    capture_with(cfg, |provider, workdir, limit| {
        freehand_core::imagefiles::capture_items_if_needed(items, provider, &workdir, dir, limit)
    })
}

fn capture_with<T>(cfg: &Value, run: impl FnOnce(&str, PathBuf, usize) -> T) -> T {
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
    run(provider, workdir, limit)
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
