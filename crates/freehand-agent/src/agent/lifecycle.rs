//! The run loop and the control surface of one session.
//!
//! Moved out of `agent.rs` unchanged.

use super::*;

impl Agent {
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
    pub(super) fn push_user_item(&mut self, item: Value) {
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
    pub(super) fn observe(&self, kind: &str, data: Value) {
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
}
