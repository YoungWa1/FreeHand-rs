//! The turn side of the controller: sending, steering, interrupting and the tool gate.

use {super::*, freehand_core::keys as k};

/// `osutil.NO_BASH`: why a turn cannot start on Windows without Git Bash. Same sentence `cli.windows_problem`
/// prints (`freehand-cli`); duplicated because that crate's copy is private.
pub const NO_BASH: &str = "no bash was found. Install Git for Windows (https://gitforwindows.org), which brings Git \
                           Bash, or set FREEHAND_BASH to the full path of bash.exe";

/// `osutil.find_bash()`: whether the model's commands have a shell to run in. On Windows that is Git Bash
/// (`FREEHAND_BASH`, then Git for Windows' install directories, then `PATH`); elsewhere the bash tool has its own
/// fallbacks and the check is not made at all (`control.Controller.send` only asks on Windows).
fn has_bash() -> bool {
    if !cfg!(windows) {
        return true;
    }
    freehand_agent::bash::locate_bash(&|name| std::env::var_os(name), &|path| path.is_file()).is_some()
}

impl Controller {
    /// `control.Controller.turn`: start a turn, or queue the message behind the running one.
    ///
    /// The order is the source's: mode, empty text, busy → queue, credentials, reset the stop button, emit `user`,
    /// spawn. The busy branch queues both modes; `steer`'s difference — reaching the running request — has no seam in
    /// `Agent` yet, so it waits for the next turn with a `queue` message (see the module comment).
    ///
    /// Errors are the envelopes `server.py` sends: a 400 for the two literals it checks itself, a 409 `refused` for
    /// "nothing to sign a request with" (`server.Hub.busy`), and a 500 for a session whose agent could not open.
    pub fn send(
        self: &Arc<Self>,
        text: &str,
        images: Vec<(String, Vec<u8>)>,
        mode: &str,
    ) -> Result<&'static str, RouteError> {
        if mode != "steer" && mode != "queue" {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Message mode must be steer or queue.",
            ));
        }
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() && images.is_empty() {
            return Err(RouteError::api(StatusCode::BAD_REQUEST, "The message is empty."));
        }
        let text = if trimmed.is_empty() {
            "(see the image)".to_string()
        } else {
            trimmed
        };

        // One critical section decides everything and hands the agent out: queue, refuse, or start. Splitting
        // "is it busy?" from "mark it busy" would let two requests both start a turn.
        enum Decision {
            Queued,
            Started(Box<Agent>),
            Refused(RouteError),
        }
        let decision = {
            let mut runtime = self.lock_runtime();
            if self.closed() {
                // F86: `Hub::remove` closed this controller; an in-flight request must not start a turn in a folder
                // that is being moved to trash.
                Decision::Refused(control_error("This session has been deleted."))
            } else if runtime.busy {
                let attachments = self.store_queue_images(&images);
                runtime.queued.push(text.clone());
                runtime.waiting.push(json!({
                    "id": random_hex(),
                    "text": text,
                    "mode": mode,
                    "images": attachments,
                }));
                if mode == "steer" {
                    if let Some(steer) = runtime.steer.as_ref() {
                        // `control.Controller.work`: a steer reaches the running response; an image or a socket that is
                        // not live leaves it in the inbox, which `work` drains after the turn.
                        let parts: Vec<Value> = images
                            .iter()
                            .filter_map(|(_, data)| freehand_core::tokens::image_part(data))
                            .collect();
                        steer.queue_message_with_images(&text, parts);
                    } else {
                        // Only reachable between "busy was set" and "the worker published its handle"; keep the
                        // message rather than dropping it.
                        runtime.deferred.push((text.clone(), images.clone(), mode.to_string()));
                    }
                } else {
                    runtime.deferred.push((text.clone(), images.clone(), mode.to_string()));
                }
                Decision::Queued
            } else if runtime.idle_ops > 0 {
                // F86: an undo/rewind/remove action is in flight; do not start a turn on the folder it is editing.
                Decision::Refused(control_error("This waits until the current action is done."))
            } else if self.locked_elsewhere() {
                // `control.Controller.send`: another Freehand process owns this session's turn lock right now.
                // Refuse with the source's 409 instead of starting a second turn engine on the same transcript
                // (F43).
                self.elsewhere.store(true, Ordering::SeqCst);
                Decision::Refused(control_error(
                    "The model is working on this session in another Freehand window or terminal. \
                     Your message stays in the input: send it once that turn is done.",
                ))
            } else if cfg!(windows) && !has_bash() {
                // `control.Controller.send` (0.2.0): `if osutil.WINDOWS and not osutil.find_bash(): raise
                // ControlError(f"Freehand needs Git Bash: {osutil.NO_BASH}. Then restart Freehand and send again.")`
                // — the model's commands run in Git Bash, so a turn with no shell would only fail at its first tool.
                Decision::Refused(control_error(format!(
                    "Freehand needs Git Bash: {NO_BASH}. Then restart Freehand and send again."
                )))
            } else if let Some(failure) = runtime.failure.clone() {
                Decision::Refused(agent_error(failure))
            } else if let Some(mut agent) = runtime.agent.take() {
                // `control.Controller.turn`: refuse before starting a turn that could only come back 401.
                let problem = agent
                    .cfg
                    .as_object()
                    .and_then(|cfg| credentials_problem(cfg, &self.auth_json));
                match problem {
                    Some(problem) => {
                        runtime.agent = Some(agent);
                        Decision::Refused(RouteError::Settings { message: problem })
                    }
                    None => {
                        // `control.Controller.send`.
                        agent.control.reset();
                        // An interactive session never seeds from `task.md`: `Agent::run`'s `!resumed` branch is
                        // the headless first turn (`agent.Agent`), and the person's message is already in the
                        // transcript through `submit()`.
                        agent.resumed = true;
                        agent.headless = false;
                        let tail = OutputTail::new(Arc::clone(self), Arc::clone(&self.log), self.dir.clone());
                        let controller = Arc::clone(self);
                        agent.observer = Some(Arc::new(move |kind: &str, data: Value| {
                            // `control.Controller.turn`: a message the running call took from the inbox is shown as a
                            // queued user turn, with the pictures stored and its queue id, not as an internal
                            // `delivered` event the page does not know.
                            if kind == "delivered" {
                                let text = data.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                                let entry = controller.forget_waiting(&text, "steer");
                                let mut pictures: Vec<Value> = Vec::new();
                                for part in data.get("images").and_then(Value::as_array).into_iter().flatten() {
                                    let payload = freehand_core::tokens::image_payload(part);
                                    let data_url = payload.split_once(',').map(|(_, data)| data).unwrap_or(&payload);
                                    use base64::Engine as _;
                                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data_url) {
                                        if let Ok(path) =
                                            freehand_workbench::export::store_image(&controller.dir, &bytes)
                                        {
                                            pictures.push(json!(path
                                                .file_name()
                                                .map(|name| name.to_string_lossy().into_owned())));
                                        }
                                    }
                                }
                                tail.observe(json!({
                                    "type": "user",
                                    "text": text,
                                    "queued": true,
                                    "queue_id": entry.and_then(|entry| entry.get("id").cloned()).unwrap_or(Value::Null),
                                    "images": pictures.len(),
                                    "pictures": pictures,
                                }));
                                return;
                            }
                            controller.prepare_observation(kind);
                            // A display problem must never stop the turn (`agent.Agent.log`).
                            if let Some(event) = observed_event(kind, &data) {
                                tail.observe(event);
                            }
                        }));
                        *self.lock_cancel() = Some(agent.control.clone());
                        runtime.steer = Some(agent.steer_handle());
                        runtime.busy = true;
                        runtime.stopping = false;
                        runtime.asked_at = now_secs();
                        Decision::Started(Box::new(agent))
                    }
                }
            } else {
                // The invariant "not busy implies an agent is here" is broken only by a bug; say so, do not panic.
                Decision::Refused(agent_error("This session's agent is not available.".to_string()))
            }
        };

        match decision {
            Decision::Queued => {
                // `control.Controller.send`: one `queue_changed`, outside the lock.
                let state = self.state();
                self.emit(json!({ "type": "queue_changed", "state": state }));
                Ok(QUEUED)
            }
            Decision::Refused(error) => Err(error),
            Decision::Started(agent) => {
                // `control.Controller.asked`: `n` is `len(self.asked())` *before* this message is journaled, so the first
                // message is 0. History uses the same base (`asked` starts at 0).
                let n = asked_count(&self.dir);
                self.emit(json!({
                    "type": "user",
                    "text": text,
                    "images": images.len(),
                    "n": n,
                }));
                let this = Arc::clone(self);
                // `control.Controller.turn`: the turn runs on a thread of its own; the HTTP reply does not wait for it.
                let worker = tokio::task::spawn_blocking(move || work(this, text, images, *agent));
                // Diagnostic only — no response and no turn behaviour depends on this. The reply has already been
                // decided, so a panic in the turn's thread cannot become an envelope; but dropping the handle would
                // discard the `JoinError` entirely and the only trace would be the default panic hook's line with
                // nothing tying it to this session. Awaiting the handle in a task of its own records it instead.
                tokio::spawn(async move {
                    if let Err(error) = worker.await {
                        eprintln!("freehand: the turn worker ended abnormally: {error}");
                    }
                });
                Ok(STARTED)
            }
        }
    }

    /// `control.Controller.turn`: with `share`, the model gets what the person ran. Busy is upstream's
    /// `agent.queue_message`, but the worker owns the `Agent` here, so the text waits as the next turn's message
    /// instead (the same delivery point, one turn later; recorded in `docs/18` L-21).
    pub fn share_with_model(&self, text: &str) -> Result<bool, RouteError> {
        let mut runtime = self.lock_runtime();
        if runtime.busy {
            runtime.queued.push(text.to_string());
            runtime
                .deferred
                .push((text.to_string(), Vec::new(), "steer".to_string()));
            return Ok(true);
        }
        if let Some(agent) = runtime.agent.as_mut() {
            match agent.add_user_context(text) {
                Ok(()) => return Ok(true),
                // 0.1.5 `SessionBusy`: another window holds the session. The command still ran; it is just not
                // shared. Reporting 500 would hide the output and tell the person nothing useful.
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) => {
                    return Err(RouteError::api_with(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Something went wrong in Freehand's local service. Try again; if it happens again, Service health in Settings has diagnostics to copy.",
                        "error",
                        json!({ "detail": error.to_string() }),
                    ))
                }
            }
        }
        Ok(false)
    }

    /// `control.Controller.turn`: stop the running turn.
    ///
    /// Shell commands are not part of this build, so there is no `!command` branch: an idle session answers nothing,
    /// which is what the source does too (`control.Controller.turn`). `stopping` is only emitted once (`774-777`).
    pub fn interrupt(&self) {
        // `control.Controller.turn`: a running `!command` is stopped before the turn's own stop button is considered.
        if crate::http::routes_terminal::stop_shell(&self.dir.to_string_lossy()) {
            return;
        }
        // Lock order is `runtime` then `cancel`, the same one `send` uses; taking them the other way here would let
        // a `send` and an `interrupt` deadlock each other.
        let first = {
            let mut runtime = self.lock_runtime();
            if !runtime.busy {
                return;
            }
            let first = !runtime.stopping;
            runtime.stopping = true;
            first
        };
        // `control.Controller.interrupt` (0.2.0): stopping drops every open question — an answer to one of them
        // would otherwise queue a message behind a turn that is ending. Done after the runtime lock is released:
        // clearing notifies the page, which re-reads `state()` and so takes that lock again (upstream's `RLock`
        // is reentrant; this one is not).
        if let Some(questions) = self.questions.get() {
            questions.clear();
        }
        if first {
            self.emit(json!({ "type": "stopping" }));
        }
        if let Some(control) = self.lock_cancel().clone() {
            control.cancel();
        }
    }

    pub fn lock_cancel(&self) -> std::sync::MutexGuard<'_, Option<Control>> {
        self.cancel.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `control.Controller.turn`: the files' snapshot runs on a thread of its own while the model's first call goes out,
    /// and the gate it opens is what every `bash` command of the turn waits for (`agent.Agent.compact_context`, `A-M8-04`).
    ///
    /// The snapshot's home is the directory this controller's own `auth.json` lives in: `$FREEHAND_HOME` in a real
    /// run, which is where `snapshots.SnapshotError` keeps `<home>/snapshots/`, and a test's temporary home otherwise.
    /// Deriving it from a document the controller already owns is what keeps a test's snapshots out of the person's
    /// `~/.freehand`, and it needs no second source of truth about where the home is.
    ///
    /// A failure is recorded on the gate and the gate still opens. That is upstream's rule, not a shortcut:
    /// `checkpoint_async`'s worker is `try/finally` with `done.set()` in the innermost `finally`
    /// (`snapshots.SnapshotError`), so a `SnapshotError` — which `checkpoint` itself turns into `disabled` and a `None`
    /// commit (`snapshots.SnapshotError`) — and any other exception both leave the event set. A gate that stayed shut
    /// would hang the turn forever, because `tool_bash` waits with no other bound.
    pub fn start_tools_gate(
        &self,
        label: &str,
        text: &str,
        items: usize,
        sent: f64,
    ) -> (Arc<ToolsGate>, Arc<Mutex<Option<String>>>) {
        let factory = lock_or_recover(&self.tools_gate_factory).clone();
        if let Some(factory) = factory {
            return (factory(&self.cwd, &self.dir, label), Arc::new(Mutex::new(None)));
        }
        let workdir = self.cwd.clone();
        let session = self.dir.clone();
        let home = self
            .auth_json
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(freehand_session::paths::home);
        let user_home = home_dir();
        let label = label.to_string();
        let asked: String = text.chars().take(4000).collect();
        let recorded = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&recorded);
        let gate = tools_gate_after(move || {
            let store = snapshots::open_under(&home, &user_home, &workdir, &session)
                .map_err(|error| format!("the file snapshot could not be opened: {error}"))?;
            let commit = snapshots::checkpoint(&store, &label)
                .map_err(|error| format!("the file snapshot could not be taken: {error}"))?;
            *slot.lock().unwrap_or_else(|error| error.into_inner()) = commit.clone();
            // `control.Controller.messages`: the snapshot's completion is what records this message in `messages.json`, even
            // when the snapshot is off and `commit` is null; rewind can still cut the conversation then.
            let mut records = read_messages(&session);
            records.push(json!({
                "items": items,
                "commit": commit,
                "text": asked,
                "time": sent,
            }));
            let _ = write_messages(&session, &records);
            Ok(())
        });
        (gate, recorded)
    }

    pub fn journal_size(&self) -> u64 {
        std::fs::metadata(self.dir.join("log").join("journal.jsonl"))
            .map(|meta| meta.len())
            .unwrap_or(0)
    }

    pub fn mark_journal(&self) {
        self.journal_seen
            .store(self.journal_size(), std::sync::atomic::Ordering::SeqCst);
    }

    /// `Controller.watch` (`control.Controller.watch`) for one turn of the polling loop: if another process wrote the
    /// journal while this controller is idle, emit the session as it now is (`external`) and take up its transcript.
    pub fn watch_once(&self) {
        if self.busy() || self.closed() {
            self.mark_journal();
            return;
        }
        let size = self.journal_size();
        let was = self.elsewhere.load(std::sync::atomic::Ordering::SeqCst);
        let now = self.locked_elsewhere();
        if size == self.journal_seen.load(std::sync::atomic::Ordering::SeqCst) && now == was {
            return;
        }
        let history = history(&self.dir);
        if !history.is_array() {
            return;
        }
        self.journal_seen.store(size, std::sync::atomic::Ordering::SeqCst);
        self.elsewhere.store(now, std::sync::atomic::Ordering::SeqCst);
        if !now {
            let mut runtime = self.lock_runtime();
            if let Some(agent) = runtime.agent.as_mut() {
                let _ = agent.sync();
            }
        }
        self.emit(json!({
            "type": "external",
            "state": self.state(),
            "history": history,
            "done": was && !now,
        }));
    }

    /// `_wait_snapshot` (`control.Controller._wait_snapshot`): wait for the snapshot a turn started before reading its commit.
    pub fn wait_snapshot(&self, wait: bool) -> Option<String> {
        let (gate, commit) = {
            let snapshot = lock_or_recover(&self.snapshot);
            (
                snapshot.as_ref().map(|(gate, _)| Arc::clone(gate)),
                snapshot.as_ref().map(|(_, c)| Arc::clone(c)),
            )
        };
        let gate = gate?;
        // `control.Controller.turn.stopped`: a stopped turn does not wait for an unfinished snapshot; a normal one does.
        if wait {
            gate.wait(std::time::Duration::from_secs(130));
        } else if !gate.is_open() {
            return None;
        }
        commit.and_then(|cell| lock_or_recover(&cell).clone())
    }

    /// `report_changes` (`control.Controller.report_changes`): finish the turn's checkpoint, journal the files it changed and tell
    /// the page. A missing commit (snapshot failed/undo off) or an empty diff still finishes the entry: `end` is what
    /// makes `/undo` accept it.
    pub fn report_changes(&self, commit: Option<String>, turn: u64) {
        let Some(commit) = commit else { return };
        let home = self
            .auth_json
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(freehand_session::paths::home);
        let user_home = home_dir();
        let workdir = self.cwd.clone();
        let session = self.dir.clone();
        let task_commit = commit.clone();
        let changes = std::thread::spawn(move || {
            let store = snapshots::open_under(&home, &user_home, &workdir, &session).ok()?;
            if store.disabled_reason().is_some() {
                return None;
            }
            let found = snapshots::diff(&store, &task_commit, None, 0, "").ok()?;
            let to = found.get("to").and_then(Value::as_str)?;
            let files = found.get("files").cloned().unwrap_or_else(|| json!([]));
            snapshots::finish(&store, &task_commit, to).ok()?;
            Some((files, to.to_string()))
        })
        .join()
        .ok()
        .flatten();
        let Some((mut files, to)) = changes else { return };
        if let Some(rows) = files.as_array_mut() {
            rows.truncate(200); // `control.Controller.report_changes`: at most 200 files in the journal and the event
        }
        if files.as_array().is_some_and(|rows| !rows.is_empty()) {
            let _ = freehand_agent::journal::journal_event(
                &self.dir,
                "changes",
                json!({
                    "files": files,
                    "commit": commit,
                    "to": to,
                    "turn": turn,
                }),
            );
            self.emit(json!({
                "type": "changes",
                "files": files,
                "commit": commit,
                "to": to,
            }));
        }
    }

    /// Install a gate factory for the next turns (`A-M8-04`'s test seam). Passing `None` restores the real
    /// checkpoint. It is `&self` so a test can call it on the `Arc<Controller>` the hub hands out.
    pub fn set_tools_gate_factory(&self, factory: Option<Arc<ToolsGateFactory>>) {
        *lock_or_recover(&self.tools_gate_factory) = factory;
    }

    /// `unqueue(text, queue_id)` (`control.Controller.unqueue`): withdraw one waiting message by id (or, for an older
    /// caller, the newest steer with this text). The deferred entry and the `queued` text go with it, and the page
    /// hears `unqueued` so its counter and chips update without a second read.
    pub fn unqueue(&self, text: &str, queue_id: &str) -> Result<(), RouteError> {
        let (removed, removed_id) = {
            let mut runtime = self.lock_runtime();
            let position = if !queue_id.is_empty() {
                runtime
                    .waiting
                    .iter()
                    .position(|entry| entry.get("id").and_then(Value::as_str) == Some(queue_id))
            } else {
                // `control.Controller.unqueue`: without an id, find the entry by text. A queue-mode match is removed with
                // its deferred tuple below; a steer match also falls through to the agent's inbox.
                runtime
                    .waiting
                    .iter()
                    .rposition(|entry| entry.get("text").and_then(Value::as_str) == Some(text))
            };
            let Some(position) = position else {
                return Err(RouteError::api_with(
                    StatusCode::CONFLICT,
                    "The model has read it already.",
                    "refused",
                    json!({ "detail": "" }),
                ));
            };
            let entry = runtime.waiting[position].clone();
            let removed_text = entry.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            let removed_mode = entry.get("mode").and_then(Value::as_str).unwrap_or("queue").to_string();
            let removed_id = entry.get("id").cloned().unwrap_or(Value::Null);
            // `deferred` keeps one tuple per waiting message that has not reached the agent yet, in order. Find the
            // occurrence with the same (text, mode) before this waiting entry, then the same occurrence there.
            let ordinal = runtime.waiting[..position]
                .iter()
                .filter(|other| {
                    other.get("text").and_then(Value::as_str) == Some(removed_text.as_str())
                        && other.get("mode").and_then(Value::as_str) == Some(removed_mode.as_str())
                })
                .count();
            let mut took_deferred = false;
            if let Some((index, _)) = runtime
                .deferred
                .iter()
                .enumerate()
                .filter(|(_, (queued_text, _, mode))| queued_text == &removed_text && mode == &removed_mode)
                .nth(ordinal)
            {
                runtime.deferred.remove(index);
                took_deferred = true;
            }
            if !took_deferred && removed_mode == "steer" {
                // The live-turn handle owns the inbox once the worker published it; otherwise the agent still does.
                if let Some(steer) = runtime.steer.as_ref() {
                    steer.unqueue(&removed_text);
                } else if let Some(agent) = runtime.agent.as_mut() {
                    agent.unqueue(&removed_text);
                }
            }
            runtime.waiting.remove(position);
            if let Some(index) = runtime.queued.iter().position(|queued| queued == &removed_text) {
                runtime.queued.remove(index);
            }
            (removed_text, removed_id)
        };
        let state = self.state();
        self.emit(json!({
            "type": "unqueued",
            "text": removed,
            "queue_id": removed_id,
            "state": state,
        }));
        Ok(())
    }

    /// `forget_waiting` (`control.Controller.forget_waiting`): take one entry off `waiting`/`queued` by `(text, mode)`.
    pub fn forget_waiting(&self, text: &str, mode: &str) -> Option<Value> {
        forget_waiting_impl(&mut self.lock_runtime(), text, mode)
    }

    /// `export.store_image(self.dir / ".state" / "queue", data)` (`control.Controller.state`): a queued message's picture is
    /// kept under the queue directory, never mixed with the running turn's `images/`.
    pub fn store_queue_images(&self, images: &[(String, Vec<u8>)]) -> Vec<Value> {
        images
            .iter()
            .map(|(name, data)| {
                json!({
                    "name": name,
                    "picture": store_queue_image(&self.dir, name, data),
                })
            })
            .collect()
    }
}

/// One turn's `messages.json` record, kept in step between the reply finishing and the checkpoint thread finishing.
struct TurnRecord {
    entry: Value,
    state: Mutex<RecordState>,
}

#[derive(Default)]
struct RecordState {
    slot: Option<usize>,
    commit_set: bool,
    commit: Option<String>,
}

impl TurnRecord {
    fn new(entry: Value) -> Arc<Self> {
        Arc::new(Self {
            entry,
            state: Mutex::new(RecordState::default()),
        })
    }
}

/// `control.Controller.turn.record`: the checkpoint finished (possibly before the reply), so record its commit —
/// filling the placeholder when the reply already wrote one — and close the checkpoint with `end = commit`.
fn record_message(this: &Controller, record: &TurnRecord, commit: Option<String>) {
    let finish_commit;
    {
        let _messages = lock_or_recover(&this.messages_lock);
        let mut state = lock_or_recover(&record.state);
        state.commit_set = true;
        state.commit = commit.clone();
        let mut records = read_messages(&this.dir);
        match state.slot {
            None => {
                let mut entry = record.entry.clone();
                entry["commit"] = commit.as_ref().map_or(Value::Null, |value| json!(value));
                records.push(entry);
                let _ = write_messages(&this.dir, &records);
            }
            Some(slot) => {
                if let Some(commit) = commit.as_ref() {
                    if slot < records.len() && records[slot] == record.entry {
                        records[slot]["commit"] = json!(commit);
                        let _ = write_messages(&this.dir, &records);
                    }
                }
            }
        }
        finish_commit = state.commit.clone();
    }
    if let Some(commit) = finish_commit {
        finish_checkpoint(this, &commit);
    }
}

/// `control.Controller.turn.finish_text`: the reply finished without running a tool, so record its message as soon
/// as the turn goes idle (a placeholder when the checkpoint is still running, filled in by [`record_message`]).
fn finish_text_message(this: &Controller, record: &TurnRecord) {
    let finish_commit;
    {
        let _messages = lock_or_recover(&this.messages_lock);
        let mut state = lock_or_recover(&record.state);
        if !state.commit_set {
            let mut records = read_messages(&this.dir);
            state.slot = Some(records.len());
            records.push(record.entry.clone());
            let _ = write_messages(&this.dir, &records);
        }
        finish_commit = state.commit.clone();
    }
    if let Some(commit) = finish_commit {
        finish_checkpoint(this, &commit);
    }
}

/// `self.snaps.finish(commit, commit)`: no command ran after this checkpoint, so its end is its own commit.
fn finish_checkpoint(this: &Controller, commit: &str) {
    let home = this
        .auth_json
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(freehand_session::paths::home);
    let user_home = home_dir();
    let workdir = this.cwd.clone();
    let session = this.dir.clone();
    if let Ok(store) = snapshots::open_under(&home, &user_home, &workdir, &session) {
        let _ = snapshots::finish(&store, commit, commit);
    }
}

/// `self.snaps.checkpoint_async(label, record, after=…)` for the web turn: the gate opens only after the checkpoint
/// callback has recorded its message, and the snapshot starts after the previous turn's gate (if any).
fn start_turn_gate(
    this: &Arc<Controller>,
    label: &str,
    record: Arc<TurnRecord>,
    after: Option<Arc<ToolsGate>>,
) -> (Arc<ToolsGate>, Arc<Mutex<Option<String>>>) {
    let recorded = Arc::new(Mutex::new(None));
    let factory = lock_or_recover(&this.tools_gate_factory).clone();
    if let Some(factory) = factory {
        let gate = factory(&this.cwd, &this.dir, label);
        let gate_for_record = Arc::clone(&gate);
        let controller = Arc::clone(this);
        std::thread::spawn(move || {
            gate_for_record.wait(std::time::Duration::from_secs(300));
            record_message(&controller, &record, None);
        });
        return (gate, recorded);
    }
    let workdir = this.cwd.clone();
    let session = this.dir.clone();
    let home = this
        .auth_json
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(freehand_session::paths::home);
    let user_home = home_dir();
    let label = label.to_string();
    let controller = Arc::clone(this);
    let slot = Arc::clone(&recorded);
    let record_for_thread = record;
    let gate = tools_gate_after(move || {
        if let Some(after) = after {
            after.wait(std::time::Duration::from_secs(300));
        }
        let store = snapshots::open_under(&home, &user_home, &workdir, &session)
            .map_err(|error| format!("the file snapshot could not be opened: {error}"))?;
        let commit = snapshots::checkpoint(&store, &label)
            .map_err(|error| format!("the file snapshot could not be taken: {error}"))?;
        *slot.lock().unwrap_or_else(|error| error.into_inner()) = commit.clone();
        record_message(&controller, &record_for_thread, commit);
        Ok(())
    });
    (gate, recorded)
}

/// `asked.splitlines()[0][:80]` (`control.Controller.asked`): the label a turn's checkpoint carries.
///
/// A Python character slice, not a byte slice: a message whose first line is CJK must not be cut mid-character.
pub fn snapshot_label(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(80).collect()
}

/// `control.Controller.turn`: the turn, and the queue behind it, until nothing is left to start.
///
impl Controller {
    /// The turn engine's [`ModelClient`] (H1): built on the first turn and reused by the later turns.
    ///
    /// Building one per turn meant a fresh call trace on the same session directory every time: `Trace::new` takes
    /// the exclusive `calltrace.lock`, so a client built while the previous one was still alive waited 3 s and then
    /// got no trace at all (swallowed by `.ok()`, F16). The client now borrows the session's shared handles
    /// ([`Controller::shared`]) and is cached; the cache is dropped when something a client is built from changes —
    /// the provider/model/endpoint/credential settings in the config, the session id, or `auth.json` itself, so a
    /// sign-in or a saved key written while the session is open still reaches the next turn.
    fn turn_client(&self, cfg: &Value, session_id: &str) -> Result<Arc<dyn ModelClient>, String> {
        let key = turn_client_key(cfg, session_id, &self.auth_json);
        let mut slot = self.turn_client.lock().unwrap_or_else(|error| error.into_inner());
        if let Some((cached_key, client)) = slot.as_ref() {
            if *cached_key == key {
                return Ok(Arc::clone(client));
            }
        }
        let client = (self.client_factory)(cfg, session_id, Some(&self.shared))?;
        *slot = Some((key, Arc::clone(&client)));
        Ok(client)
    }
}

/// What a [`SendClient`](freehand_agent::send_client::SendClient) bakes in when it is built, as one comparable
/// string: the config keys that pick the provider, the endpoint and the credential, the session id, and the
/// `auth.json` modification time (a `login` during the session changes it).
fn turn_client_key(cfg: &Value, session_id: &str, auth_json: &Path) -> String {
    let mut key = json!({
        "provider": cfg.get(k::PROVIDER),
        "model": cfg.get(k::MODEL),
        "api_base": cfg.get(k::API_BASE),
        "api_key_env": cfg.get(k::API_KEY_ENV),
        "auth": cfg.get(k::AUTH),
        "session_id": session_id,
    })
    .to_string();
    if let Ok(modified) = std::fs::metadata(auth_json).and_then(|meta| meta.modified()) {
        key.push('|');
        key.push_str(&format!("{modified:?}"));
    }
    key
}

/// Runs on `spawn_blocking`: `Agent::submit` and the model call are blocking, and `Agent::run` is `async` only
/// because the loop's `call_model` is. A current-thread runtime of its own is what lets one blocking thread drive it
/// (`docs/06-impl-server.md` §4.2).
pub fn work(this: Arc<Controller>, text: String, images: Vec<(String, Vec<u8>)>, mut agent: Agent) {
    // `Agent.start()`: the system prompt comes from `prompt.md` on every run, never from `config.json`
    // (`agent.Agent.start`). The server used to skip this and sent `content: null`, which the gateway rejected with
    // 422 "Input should be a valid string".
    // Settings → Context prompt is read live from the global settings at every turn start: a session's
    // `config.json` is a snapshot from when it was created, and existing sessions must follow a change made after
    // that — including clearing it, where the key is removed from the settings and the session copy must go too
    // (2026-12-17 review 4.4). It is only a prompt addendum, not part of the connection, so the session copy is
    // never authoritative: the per-turn replay edits the in-memory `agent.cfg` only, and the session's
    // `config.json` file keeps its creation-time copy (2026-12-18 review Z3).
    let live_settings = load_settings(this.settings_path.as_deref());
    apply_live_context_prompt(&mut agent.cfg, &live_settings);
    freehand_agent::agent::load_prompt(&agent.dir.clone(), &mut agent.cfg);
    let mut next = Some((text, images, Vec::<Value>::new()));
    while let Some((message, message_images, pending_parts)) = next.take() {
        // Dropped before `finish_work` on the early-return paths below: `finish_work` makes the controller idle,
        // and a `send` that arrives at that moment must not see the lock still held by this (finished) turn —
        // upstream's lock lives inside `submit()`, so it is released before `work` goes idle (0.2.0).
        let session_lock = match agent.lock_session() {
            Ok(lock) => lock,
            Err(error) => {
                this.emit(json!({
                    "type": "turn_end",
                    "status": "error",
                    "summary": format!("not started: {error}"),
                }));
                break;
            }
        };
        // `control.Controller.turn`: `tools_before = self.agent.meta["tool_calls"]` decides whether this turn ran any
        // command; text-only turns close their checkpoint without waiting for the snapshot thread.
        let tools_before = agent.meta.get("tool_calls").and_then(Value::as_u64).unwrap_or(0);
        let record = TurnRecord::new(json!({
            "items": agent.store.items.len(),
            "commit": Value::Null,
            "text": message.chars().take(4000).collect::<String>(),
            "time": now_secs(),
        }));
        let previous_gate = lock_or_recover(&this.snapshot)
            .as_ref()
            .map(|(gate, _)| Arc::clone(gate));
        // `control.Controller.turn.record`: `ready = self.snaps.checkpoint_async(asked.splitlines()[0][:80], record)`
        // and then `self.agent.tools_gate = ready`. It goes before `submit` because upstream's gate is installed
        // before the message is even appended; nothing in `submit` runs a command, so only the first `bash` call
        // ever waits.
        let (snapshot_gate, snapshot_commit) =
            start_turn_gate(&this, &snapshot_label(&message), Arc::clone(&record), previous_gate);
        *lock_or_recover(&this.snapshot) = Some((Arc::clone(&snapshot_gate), snapshot_commit));
        agent.tools_gate = Some(snapshot_gate);
        let cfg = agent.cfg.clone();
        // `agent.meta["session_id"]`, a 32-hex id the meta initialises (`providers.Responses.name/319`), not the session
        // directory's name. The directory is `20261203-184831-3bc82d`, which is not a UUID: passing it made
        // `str(uuid.UUID(...))` fail before the request left, and the page showed "HTTP 0: badly formed
        // hexadecimal UUID string" for every message.
        let session_id = match agent.meta.get("session_id").and_then(serde_json::Value::as_str) {
            Some(id) if id.len() == 32 && id.chars().all(|ch| ch.is_ascii_hexdigit()) => id.to_string(),
            // A meta without one - or one holding the session directory's name, which is not a UUID - would make
            // `str(uuid.UUID(...))` fail before the request left. Generate the id the meta should have had and keep
            // it, the way `agent.Agent.__init__` initialises it once per session.
            _ => {
                let id = freehand_agent::agent::session_id();
                if let Some(map) = agent.meta.as_object_mut() {
                    map.insert("session_id".to_string(), serde_json::json!(id));
                }
                id
            }
        };
        let client = match this.turn_client(&cfg, &session_id) {
            Ok(client) => client,
            Err(error) => {
                this.emit(json!({ "type": "turn_end", "status": "error", "summary": error }));
                break;
            }
        };
        agent.set_client(Arc::clone(&client));
        // `agent.request_ends` (`agent.Agent`): the session's prompt-cache history outlives each turn's client.
        client.set_request_ends(Arc::clone(&this.request_ends));
        // `control.Controller.send`: `submit(..., clear_cancel=False)`. The stop button was reset by `send` before this worker
        // existed; resetting it here would drop a `cancel()` that arrived in between.
        // `control.Controller.send`: every image a turn is sent is kept in the session's `images/` first, so opening
        // the session later can show it again and the history's `pictures` has a file to name.
        for (_, data) in &message_images {
            let _ = freehand_workbench::export::store_image(&this.dir, data);
        }
        let mut parts = pending_parts;
        parts.extend(
            message_images
                .iter()
                .filter_map(|(_, data)| freehand_core::tokens::image_part(data)),
        );
        // `control.Controller.turn` (F87/F111): the first message of a session carries the `<context>` block.
        let message = this.prepared_message(&agent, message);
        let turn_started = now_secs();
        if let Err(error) = agent.submit_keeping_cancel_with_images(&message, parts) {
            if agent.control.is_cancelled() {
                // The person stopped it before the message was even appended: the same receipt, from the same place.
                finish_text_message(&this, &record);
                let (dropped, returned_images) = pending_payload(&agent, &this);
                let receipt = interrupted_receipt(&this, dropped, returned_images);
                this.lock_runtime().interrupted = Some(receipt);
                break;
            }
            this.emit(json!({
                "type": "turn_end",
                "status": "error",
                "summary": format!("the message could not be saved: {error}"),
            }));
            break;
        }
        let outcome = match crate::runtime::block_on(agent.run_interactive(Arc::clone(&client))) {
            Ok(outcome) => outcome,
            Err(error) => {
                this.emit(json!({
                    "type": "turn_end",
                    "status": "error",
                    "summary": format!("could not start the turn runtime: {error}"),
                }));
                break;
            }
        };
        // `control.Controller.turn`: `finally: self.agent.tools_gate = None`. The next turn installs its own gate; leaving
        // this one set would make that turn's commands wait on a snapshot of the previous one (already open, so
        // harmless — but a gate from a *cancelled* turn that never opened would deadlock it).
        agent.tools_gate = None;
        let tool_calls_now = agent.meta.get("tool_calls").and_then(Value::as_u64).unwrap_or(0);

        // `control.Controller.idle`: a cancelled turn's receipt is emitted in the `finally`, before `idle`, so a visible
        // "Stopped" means the cleanup it protects has already happened.
        if outcome == RunOutcome::Cancelled {
            let ready_open = lock_or_recover(&this.snapshot)
                .as_ref()
                .is_some_and(|(gate, _)| gate.is_open());
            if ready_open && tool_calls_now > tools_before {
                let snapshot_commit = this.wait_snapshot(false);
                let turn = agent.meta.get("turn").and_then(Value::as_u64).unwrap_or(0);
                this.report_changes(snapshot_commit, turn);
            } else {
                finish_text_message(&this, &record);
            }
            // 0.1.5 `on_cancel`: close open tool calls and save the partial turn while the session lock is held,
            // before another process can start a turn on the same transcript.
            let (dropped, returned_images) = pending_payload(&agent, &this);
            let _ = agent.interrupted();
            let receipt = interrupted_receipt(&this, dropped, returned_images);
            this.lock_runtime().interrupted = Some(receipt);
            break;
        }

        // `control.Controller.turn`: wait for the snapshot and report changes only when a command ran; otherwise the
        // reply closes its own placeholder record and its checkpoint with `end = commit`.
        if tool_calls_now > tools_before {
            let snapshot_commit = this.wait_snapshot(true);
            let turn = agent.meta.get("turn").and_then(Value::as_u64).unwrap_or(0);
            this.report_changes(snapshot_commit, turn);
        } else {
            finish_text_message(&this, &record);
        }

        // `control.Controller.work`: `replied` keeps the summary empty — the text is already on the page.
        let (status, summary) = turn_status(&outcome, &agent.last_summary);
        let elapsed_s = round1(now_secs() - turn_started);
        this.emit(json!({
            "type": "turn_end",
            "status": status,
            "summary": summary,
            "elapsed_s": elapsed_s,
            // `control.Controller.turn` (0.2.0): `"snapshot_warning": self.snaps.disabled if gate.expired else
            // None` — the page warns that undo is off for this turn when its command waited out the snapshot's
            // budget. The `expired` flag lives on `snapshots.CheckpointGate` in `freehand-workbench`; the agent's
            // tool gate is `freehand_agent::agent::ToolsGate`, which has none, so this port cannot report an
            // expiry and always answers `null` (recorded as a divergence in the report).
            "snapshot_warning": Value::Null,
        }));
        // `control.Controller.work`: after `turn_end`, observational only.
        if let Some(hooks) = agent.hooks.as_ref() {
            hooks.post_turn(status, elapsed_s);
        }

        // `control.Controller.turn`: a replied or done turn starts one auto-title try in the background, once per opened
        // session. It is an extra model call of its own; the turn itself is finished by now.
        if matches!(status, "replied" | "done") {
            this.try_auto_title();
        }

        // `control.Controller.turn`: a steer the live socket did not take starts the next turn before a deferred `queue`
        // message does. A failed turn starts nothing: its follow-ups are returned to the input instead (`returned`).
        if status == "error" {
            break;
        }
        // `control.Controller.work` (0.2.0): a model or effort chosen while this turn ran is applied **before** the
        // next follow-up is taken, so a switch that cannot be made hands that follow-up back unsent instead of
        // running it under a model the person no longer has.
        let changed = {
            let runtime = this.lock_runtime();
            !runtime.pending.is_empty()
        };
        if changed {
            if let Some(problem) = this.apply_pending() {
                // `finished = True; self._finish_work(problem); return`: the follow-up the person queued stays
                // unsent and goes back to the input with the reason in `idle`'s `problem`.
                drop(session_lock);
                finish_work(&this, agent, Some(problem));
                return;
            }
        }
        if let Some((text, images, mode, parts)) = take_queued_next(&this, &agent) {
            emit_queued_user(&this, &text, &images, &parts, &mode, changed);
            next = Some((text, images, parts));
        } else {
            // `control.Controller.work` (0.2.0): no gap for a reply to queue between the last drain and going idle.
            drop(session_lock);
            finish_work(&this, agent, None);
            return;
        }
    }
    this.mark_journal();
    // `finally: if not finished: with self.lock: self._finish_work()` — the loop only falls out of a `break` here
    // (a failed, cancelled or unsendable turn); every other exit above already finished the work and returned.
    finish_work(&this, agent, None);
}

/// `control.Controller.work`: the next message after a turn ends — a steered message still in the inbox first (the
/// first starts now, the rest wait at the front of `deferred`), then a `queue`-mode message from `deferred`.
fn take_queued_next(
    this: &Arc<Controller>,
    agent: &Agent,
) -> Option<(String, Vec<(String, Vec<u8>)>, String, Vec<Value>)> {
    let mut runtime = this.lock_runtime();
    let mut pending = agent.take_pending();
    if !pending.is_empty() {
        // Every steered message becomes a turn, in order: the first starts now and the rest wait at the front of
        // `deferred`, ahead of queue-mode messages. Previously only the first ran and the rest were dropped by
        // `take_pending().into_iter().next()`.
        let first = pending.remove(0);
        for extra in pending.into_iter().rev() {
            runtime
                .deferred
                .insert(0, (extra.text, parts_to_images(&extra.images), "steer".to_string()));
        }
        Some((
            first.text,
            parts_to_images(&first.images),
            "steer".to_string(),
            Vec::new(),
        ))
    } else if runtime.deferred.is_empty() {
        None
    } else {
        let (text, images, mode) = runtime.deferred.remove(0);
        Some((text, images, mode, Vec::new()))
    }
}

/// The `user` event that starts a turn whose message waited in the queue (`control.Controller.work`).
///
/// `changed` is whether a mid-turn model/effort choice was just applied: the source emits `queue_changed` before the
/// `user` event so the page's chips and its pending choice are redrawn together (`control.Controller.work`, 0.2.0).
fn emit_queued_user(
    this: &Arc<Controller>,
    text: &str,
    images: &[(String, Vec<u8>)],
    parts: &[Value],
    mode: &str,
    changed: bool,
) {
    let entry = this.forget_waiting(text, mode);
    if changed {
        let state = this.state();
        this.emit(json!({ "type": "queue_changed", "state": state }));
    }
    this.emit(json!({
        "type": "user",
        "text": text,
        "queued": false,
        "images": images.len() + parts.len(),
        "queue_id": entry.map(|entry| entry.get("id").cloned().unwrap_or(Value::Null)),
        "n": asked_count(&this.dir),
    }));
}

/// Decode input_image parts back into bytes for the next turn's submit and history (`control.history`).
fn parts_to_images(parts: &[Value]) -> Vec<(String, Vec<u8>)> {
    use base64::Engine as _;
    parts
        .iter()
        .filter_map(|part| {
            let payload = freehand_core::tokens::image_payload(part);
            let data = payload.split_once(',').map(|(_, data)| data).unwrap_or(&payload);
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()
                .map(|bytes| ("image".to_string(), bytes))
        })
        .collect()
}

/// `work`'s `finally` → `_finish_work(problem)` (`control.Controller._finish_work`, 0.2.0). The order is the
/// source's: a stopping turn drops its questions, the agent goes back, the flags and the queues clear, the un-sent
/// messages are returned (read before the clear), then the interrupt receipt, then `idle`.
pub fn finish_work(this: &Arc<Controller>, agent: Agent, problem: Option<String>) {
    // `if self.stopping: self.questions.clear()` — read under the lock, cleared after it is released: clearing
    // notifies the page, whose `state()` reads the runtime again (upstream's `RLock` is reentrant, this one is not).
    if this.lock_runtime().stopping {
        if let Some(questions) = this.questions.get() {
            questions.clear();
        }
    }
    // `self.mine()`: this process's own journal writes are not another process's (`watch_once`).
    this.mark_journal();
    let (returned, interrupted) = {
        let mut runtime = this.lock_runtime();
        // `return_waiting()` runs before the queues are cleared and before the agent goes back. It needs the agent
        // to withdraw the browser's steers from its inbox, so it is handed the one this worker still owns.
        let returned = return_waiting(&mut runtime, &agent);
        // Put the agent back *before* clearing `busy`: a reader that sees `busy == false` then finds it here.
        runtime.agent = Some(agent);
        runtime.steer = None;
        runtime.busy = false;
        runtime.stopping = false;
        runtime.queued.clear();
        runtime.waiting.clear();
        runtime.deferred.clear();
        let interrupted = runtime.interrupted.take();
        (returned, interrupted)
    };
    *this.lock_cancel() = None;
    if let Some(event) = returned {
        this.emit(event);
    }
    // `control.Controller.apply_pending`: what could not be set now that the turn is over is said in `idle`'s
    // `problem`; a problem the caller already has wins (`problem or self.apply_pending()`).
    let problem = problem.or_else(|| this.apply_pending());
    let state = this.state();
    if let Some(event) = interrupted {
        this.emit(with_state(event, state.clone()));
    }
    let mut idle = json!({ "type": "idle", "state": state });
    if let Some(problem) = problem {
        if let Value::Object(map) = &mut idle {
            map.insert("problem".into(), Value::String(problem));
        }
    }
    this.emit(idle);
}

/// `control.Controller.return_waiting` (0.2.0): withdraw the browser's un-sent messages and hand them back to the
/// input as one `returned` event.
///
/// Only the entries still on `waiting` are withdrawn, one per entry: the agent's inbox can also hold the output of a
/// shared `!command`, which is not a message to give back and must survive for the next call. Withdrawal takes the
/// newest match, so the walk goes backwards and the draft gets the messages in their original order.
///
/// This build's `deferred` also carries steer-mode messages the live socket did not take (upstream's holds queue-mode
/// ones only), so the newest *queue* entry is the one popped, never a steer.
fn return_waiting(runtime: &mut Runtime, agent: &Agent) -> Option<Value> {
    let mut unsent: Vec<(String, Vec<Value>)> = Vec::new();
    let waiting: Vec<Value> = runtime.waiting.iter().rev().cloned().collect();
    for entry in waiting {
        let text: String;
        let images: Vec<Value>;
        if entry.get("mode").and_then(Value::as_str) == Some("queue") {
            // `if not self.deferred: continue` — Stop already returned the follow-ups.
            let Some(index) = runtime.deferred.iter().rposition(|(_, _, mode)| mode == "queue") else {
                continue;
            };
            let (queued_text, files, _) = runtime.deferred.remove(index);
            text = queued_text;
            images = files
                .iter()
                .map(|(name, data)| {
                    let url = freehand_core::tokens::image_part(data)
                        .and_then(|part| part.get("image_url").cloned())
                        .unwrap_or(Value::Null);
                    json!({
                        "name": name,
                        "data": base64::engine::general_purpose::STANDARD.encode(data),
                        "url": url,
                    })
                })
                .collect();
        } else {
            text = entry.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            // `self.agent.withdraw_pending(text)`: `None` when the running call already took it.
            let Some(parts) = agent.withdraw_pending(&text) else {
                continue;
            };
            let stored = entry
                .get("images")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            images = stored
                .iter()
                .zip(parts.iter())
                .map(|(image, part)| {
                    let url = part.get("image_url").and_then(Value::as_str).unwrap_or("");
                    json!({
                        "name": image.get("name").cloned().unwrap_or_else(|| json!("image")),
                        "data": url.split_once(',').map(|(_, data)| data).unwrap_or(""),
                        "url": url,
                    })
                })
                .collect();
        }
        unsent.insert(0, (text, images));
    }
    if unsent.is_empty() {
        return None;
    }
    Some(json!({
        "type": "returned",
        "texts": unsent.iter().map(|(text, _)| Value::String(text.clone())).collect::<Vec<_>>(),
        "images": unsent.iter().flat_map(|(_, images)| images.iter().cloned()).collect::<Vec<_>>(),
    }))
}

impl Controller {
    /// `apply_pending` (`control.Controller.apply_pending`): the model or effort chosen while the turn ran, set now that it is
    /// over. The first refusal stops the rest and is reported as `idle`'s `problem`, exactly as the source.
    fn apply_pending(&self) -> Option<String> {
        let pending = {
            let mut runtime = self.lock_runtime();
            std::mem::take(&mut runtime.pending)
        };
        // `control.Controller.apply_pending` (0.2.0): `connection = pending.pop("connection", None)` — the saved
        // connection the model chosen mid-turn belongs to. It is not a setting of its own; it travels with "model".
        let mut pending = pending;
        let connection = pending
            .iter()
            .position(|(key, _)| key == "connection")
            .map(|index| pending.remove(index).1)
            .and_then(|value| value.as_str().map(str::to_string));
        // `control.Controller.apply_pending`: `sorted(pending.items(), key=lambda kv: kv[0] != "model")` — the model goes first because
        // the effort is the model's.
        pending.sort_by_key(|(key, _)| key != "model");
        let settings = self.settings_path.clone();
        for (key, mut value) in pending {
            // `control.Controller.apply_pending`: a level the (possibly just changed) model does not take becomes the nearest one it
            // does; thinking is never turned off in its place.
            if key == "reasoning_effort" {
                let config = config_of(&self.dir);
                let cache = freehand_session::models::models_cache_under(&self.home);
                let offered = freehand_session::models::model_efforts_with(&config, None, &cache);
                value = freehand_session::models::fit_effort(&value, &offered);
            }
            // `self.configure(key, value, connection if key == "model" else None, between_turns=True)`: the value is
            // set now, while the worker still holds `busy`.
            let with_connection = connection.as_deref().filter(|_| key == "model");
            if let Err(error) = self.configure(&key, value, with_connection, true, settings.as_deref()) {
                return Some(match error {
                    RouteError::Api { payload, .. } => {
                        payload.get("error").and_then(Value::as_str).unwrap_or("").to_string()
                    }
                    RouteError::Settings { message } => message,
                });
            }
        }
        None
    }
}

/// `control.Controller.shell.started`: the receipt a stopped turn leaves for `work`'s `finally`. `not_sent` is empty because the
/// message that never started is not in the transcript at all; `give_back` lists the messages still queued, which
/// the page puts back in the input.
pub fn interrupted_receipt(this: &Controller, not_sent: Vec<String>, returned_images: Vec<Value>) -> Value {
    let give_back = this.lock_runtime().queued.clone();
    json!({
        "type": "turn_end",
        "status": "interrupted",
        "summary": "",
        "not_sent": not_sent,
        "give_back": give_back,
        "returned_images": returned_images,
        "kept": false,
    })
}

/// The messages that were already handed to the running turn but never became part of it: a steer reaches the
/// agent's inbox, and a queue-mode message waits in `deferred`. `control.Controller.turn.stopped` returns both as `not_sent`
/// when the turn is stopped; `give_back` separately lists everything still in `queued`.
pub fn pending_payload(agent: &freehand_agent::agent::Agent, this: &Controller) -> (Vec<String>, Vec<Value>) {
    // `waiting` is the page's authoritative list of messages that have not started: a message is removed from it
    // when it is delivered (or withdrawn). At a stop, everything still there is what `not_sent` returns. Pending
    // inbox entries are included too in case a transport put one there outside `send`.
    let mut runtime = this.lock_runtime();
    let mut dropped: Vec<String> = runtime
        .waiting
        .iter()
        .filter_map(|entry| entry.get("text").and_then(Value::as_str).map(str::to_string))
        .collect();
    let mut images: Vec<Value> = runtime
        .deferred
        .iter()
        .flat_map(|(_, pictures, _)| pictures.iter())
        .map(|(_, data)| {
            json!({
                "name": "image",
                "data": base64::engine::general_purpose::STANDARD.encode(data),
                "url": Value::Null,
            })
        })
        .collect();
    for message in agent.take_pending() {
        if !dropped.contains(&message.text) {
            dropped.push(message.text);
        }
        for part in message.images {
            let url = part.get("image_url").and_then(Value::as_str).unwrap_or("");
            let data = url.split_once(',').map(|(_, data)| data).unwrap_or("");
            if !data.is_empty() {
                images.push(json!({ "name": "image", "data": data, "url": url }));
            }
        }
    }
    runtime.deferred.clear();
    (dropped, images)
}

/// `forget_waiting` (`control.Controller.forget_waiting`): delivery and withdrawal must not consume an identical message queued in
/// the other mode, so the match is on `(text, mode)`.
pub(super) fn forget_waiting_impl(runtime: &mut Runtime, text: &str, mode: &str) -> Option<Value> {
    let index = runtime.waiting.iter().position(|entry| {
        entry.get("text").and_then(Value::as_str) == Some(text)
            && entry.get("mode").and_then(Value::as_str) == Some(mode)
    })?;
    let entry = runtime.waiting.remove(index);
    if let Some(position) = runtime.queued.iter().position(|queued| queued == text) {
        runtime.queued.remove(position);
    }
    Some(entry)
}

/// `control.observe` (`control.Controller.observe`) for the kinds the loop actually reports. The streaming kinds (`stream` →
/// `text`/`reasoning`/`block_end`) are produced by the provider layer, which this build does not route through the
/// observer yet; `delivered`, `compaction*` and `transcript_edit` belong to slices not ported here.
/// `control.follow_output` (`control.Controller.observe`): while a bash tool runs, read the newest `log/outputs` file and
/// emit what it grew as `tool_output` deltas. The file is already written incrementally by `bash::run`; this only
/// reads it, so the model loop keeps knowing nothing about the interface.
#[derive(Clone)]
struct OutputTail {
    controller: Arc<Controller>,
    log: Arc<Session>,
    dir: PathBuf,
    stop: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

impl OutputTail {
    fn new(controller: Arc<Controller>, log: Arc<Session>, dir: PathBuf) -> Self {
        Self {
            controller,
            log,
            dir,
            stop: Arc::new(Mutex::new(None)),
        }
    }

    fn observe(&self, event: Value) {
        // Stop following also when the turn is ending or stopping: a cancelled bash tool may never send
        // `tool_end`, and the 200 ms follower thread used to poll for the life of the session (F85).
        let ending = matches!(
            event.get("type").and_then(Value::as_str),
            Some("tool_end" | "stopping" | "turn_end")
        );
        let starting = event.get("type").and_then(Value::as_str) == Some("tool_start");
        if ending {
            if let Some(stop) = lock_or_recover(&self.stop).take() {
                stop.store(true, Ordering::SeqCst);
            }
        }
        let bash = event.get("name").and_then(Value::as_str) == Some("bash");
        self.controller.emit(event);
        if starting && bash {
            let stop = Arc::new(AtomicBool::new(false));
            *lock_or_recover(&self.stop) = Some(Arc::clone(&stop));
            let log = Arc::clone(&self.log);
            let out_dir = self.dir.join("log").join("outputs");
            std::thread::spawn(move || follow(&log, &out_dir, &stop));
        }
    }
}

/// Read one command's output file every 200 ms, skipping its `$ command` first line, until `stop` or 20 000 chars.
pub fn follow(log: &Session, out_dir: &Path, stop: &AtomicBool) {
    const OUTPUT_MAX: usize = 20_000;
    let before: std::collections::HashSet<String> = std::fs::read_dir(out_dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let mut path: Option<PathBuf> = None;
    let mut position = 0u64;
    let mut skipped = false;
    let mut sent = 0usize;
    while !stop.load(Ordering::SeqCst) && sent < OUTPUT_MAX {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if path.is_none() {
            let mut fresh: Vec<String> = std::fs::read_dir(out_dir)
                .map(|entries| {
                    entries
                        .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
                        .filter(|name| !before.contains(name))
                        .collect()
                })
                .unwrap_or_default();
            fresh.sort();
            if let Some(name) = fresh.last() {
                path = Some(out_dir.join(name));
            }
        }
        let Some(file) = path.as_ref() else { continue };
        let mut raw = Vec::new();
        if let Ok(mut handle) = std::fs::File::open(file) {
            use std::io::{Read, Seek, SeekFrom};
            if handle.seek(SeekFrom::Start(position)).is_ok() {
                let _ = handle.read_to_end(&mut raw);
            }
        }
        position += raw.len() as u64;
        let text = String::from_utf8_lossy(&raw);
        if text.is_empty() {
            continue;
        }
        let text = if !skipped {
            match text.find(char::from(10)) {
                Some(at) => {
                    skipped = true;
                    &text[at + 1..]
                }
                None => "",
            }
        } else {
            &text
        };
        if text.is_empty() || stop.load(Ordering::SeqCst) {
            continue;
        }
        sent += text.chars().count();
        log.emit(json!({"type": "tool_output", "delta": text}));
    }
}

pub fn observed_event(kind: &str, data: &Value) -> Option<Value> {
    match kind {
        "model_call" => Some(json!({
            "type": "model_call",
            "turn": data.get("turn").cloned().unwrap_or(Value::Null),
        })),
        // `control.Controller.observe`: the provider's streamed increments the page draws while the reply arrives. The
        // runtime hands them over as `("stream", {"event": <provider event>, "data": <payload>})`
        // (`agent.Agent.observe`, `send_client.rs` wraps them the same way), and the interface only knows the three
        // shapes below. Without this arm every delta was dropped, so a reply appeared only when the turn ended and
        // the page had no sign of work in the meantime (ledger 192).
        "stream" => {
            let event = data.get("event").and_then(Value::as_str)?;
            let inner = data.get("data");
            let delta = |key: &str| inner.and_then(|inner| inner.get(key)).cloned().unwrap_or(Value::Null);
            match event {
                "response.output_text.delta" => Some(json!({ "type": "text", "delta": delta("delta") })),
                "response.reasoning_summary_text.delta" => {
                    Some(json!({ "type": "reasoning", "delta": delta("delta") }))
                }
                "response.output_item.done" | "response.completed" | "response.reasoning_summary_part.done" => {
                    Some(json!({ "type": "block_end" }))
                }
                _ => None,
            }
        }
        // `control.Controller.emit`: `self.emit({"type": kind})` for `compaction_start`.
        "compaction_start" => Some(json!({ "type": "compaction_start" })),
        "tool_start" => Some(json!({
            "type": "tool_start",
            "name": data.get("name").cloned().unwrap_or(Value::Null),
            "args": data.get("args").cloned().unwrap_or(Value::Null),
        })),
        "tool_end" => {
            let name = data.get("name").cloned().unwrap_or(Value::Null);
            let output = match data.get("result") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => serde_json::to_string(other).unwrap_or_default(),
                None => String::new(),
            };
            let mut ok = true;
            let mut status = String::new();
            let mut output = output;
            if name.as_str() == Some("request_user_input") {
                // `control.Controller.observe` (0.2.0): `questions.receipt(output)` — the label and the body the page
                // shows for a `request_user_input` result, and `ok = bool(status)`, so a result with no label (an
                // unknown tool, a validation refusal) is drawn as a failure.
                let (label, body) = freehand_agent::questions::receipt(&output);
                ok = !label.is_empty();
                status = label;
                output = body;
            }
            Some(json!({
                "type": "tool_end",
                "name": name,
                "output": clip(&output),
                "ok": ok,
                "status": status,
            }))
        }
        // A subtask child's streamed activity becomes live output on the running subtask tool call.
        "subtask" => {
            let slot = data.get("slot").cloned().unwrap_or(Value::Null);
            let inner = data.get("data").cloned().unwrap_or(Value::Null);
            let line = match inner.get("kind").and_then(Value::as_str).unwrap_or("") {
                "text" => inner.get("delta").and_then(Value::as_str).map(str::to_string),
                "tool_start" => inner
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|name| format!("→ {name}")),
                "tool_end" => inner
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|name| format!("✓ {name}")),
                _ => None,
            };
            line.map(|text| json!({ "type": "tool_output", "delta": format!("[subtask {slot}] {text}") }))
        }
        // `control.Controller.observe`: `{"type": "retry", **data}`.
        "retry" => {
            let mut event = data.clone();
            if let Value::Object(map) = &mut event {
                map.insert("type".to_string(), json!("retry"));
            }
            Some(event)
        }
        // `control.Controller.observe`: `{"type": kind, **data}` — the page keeps showing the reply over the other transport.
        "transport_fallback" => {
            let mut event = data.clone();
            if let Value::Object(map) = &mut event {
                map.insert("type".to_string(), json!(kind));
            }
            Some(event)
        }
        _ => None,
    }
}

/// `control.OUTPUT_MAX`: at most `OUTPUT_MAX` (20000) characters of a command's output.
pub fn clip(text: &str) -> String {
    text.chars().take(20_000).collect()
}

pub fn with_state(mut event: Value, state: Value) -> Value {
    if let Value::Object(map) = &mut event {
        map.insert("state".to_string(), state);
    }
    event
}

/// `control.Controller.turn`: `replied` reports no summary (the text is on the page), `done` too; every other status keeps the
/// loop's own words.
pub fn turn_status(outcome: &RunOutcome, summary: &str) -> (&'static str, String) {
    match outcome {
        RunOutcome::Done | RunOutcome::Replied => ("replied", String::new()),
        RunOutcome::Cancelled => ("interrupted", String::new()),
        other => (other.status(), summary.to_string()),
    }
}

/// `len(self.asked())` (`control.Controller.messages`): the person's own turns, not the messages delivered mid-turn.
pub fn asked_count(dir: &Path) -> usize {
    freehand_workbench::export::asked_count(dir)
}

/// `export.store_image` for a queued message's picture: the queue directory, a name that cannot escape it, and a
/// random suffix so two messages cannot overwrite each other's picture.
pub fn store_queue_image(dir: &Path, _name: &str, data: &[u8]) -> String {
    // `export.store_image(self.dir / ".state" / "queue", data)`: the shared writer picks `NNNN.ext` from the bytes'
    // sniffed type, so the queued-image route (which accepts only that shape) can serve it back.
    freehand_workbench::export::store_image(&dir.join(".state").join("queue"), data)
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// Apply the global `context_prompt` to a session's config (`docs/18` L-76): the global setting is authoritative on
/// every turn start, so a value set after the session was created takes effect, and clearing it (the key is removed
/// from the settings file, `routes_settings.rs`) also drops the copy the session config was created with.
fn apply_live_context_prompt(cfg: &mut Value, live_settings: &serde_json::Map<String, Value>) {
    let Value::Object(map) = cfg else {
        return;
    };
    match live_settings.get("context_prompt") {
        Some(value) => {
            map.insert("context_prompt".to_string(), value.clone());
        }
        None => {
            map.remove("context_prompt");
        }
    }
}

pub fn agent_error(message: String) -> RouteError {
    RouteError::api_with(
        StatusCode::INTERNAL_SERVER_ERROR,
        message.clone(),
        "error",
        json!({ "detail": message }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_context_prompt_overrides_the_session_copy() {
        let mut cfg = json!({ "context_prompt": "old" });
        let settings: serde_json::Map<String, Value> = json!({ "context_prompt": "new" })
            .as_object()
            .cloned()
            .unwrap_or_default();
        apply_live_context_prompt(&mut cfg, &settings);
        assert_eq!(cfg["context_prompt"], "new");
    }

    #[test]
    fn clearing_the_context_prompt_drops_the_session_copy() {
        // Saving an empty value removes the key from the settings file; the session's snapshot must not survive.
        let mut cfg = json!({ "context_prompt": "old", "model": "m" });
        let settings = serde_json::Map::new();
        apply_live_context_prompt(&mut cfg, &settings);
        assert!(cfg.get(k::CONTEXT_PROMPT).is_none());
        assert_eq!(cfg["model"], "m");
    }

    #[test]
    fn a_non_object_config_is_left_alone() {
        let mut cfg = json!(null);
        let settings: serde_json::Map<String, Value> = json!({ "context_prompt": "new" })
            .as_object()
            .cloned()
            .unwrap_or_default();
        apply_live_context_prompt(&mut cfg, &settings);
        assert_eq!(cfg, Value::Null);
    }

    /// `control.Controller.observe` (0.2.0): a `request_user_input` result is shown through `questions.receipt`,
    /// and `ok` is false when the receipt has no label (an unknown tool, a validation refusal).
    #[test]
    fn a_request_user_input_tool_end_carries_its_receipt() {
        let waiting = observed_event(
            "tool_end",
            &json!({
                "name": "request_user_input",
                "result": "{\"status\":\"pending\",\"request_id\":\"abc123\"}",
            }),
        )
        .expect("tool_end");
        assert_eq!(waiting["type"], "tool_end");
        assert_eq!(waiting["status"], "Asked");
        assert_eq!(waiting["output"], "Sent to the conversation");
        assert_eq!(waiting["ok"], true, "a labelled receipt is a success");

        let answered = observed_event(
            "tool_end",
            &json!({
                "name": "request_user_input",
                "result": "{\"status\":\"answered\",\"answers\":[{\"question\":\"Which?\",\"answer\":\"B\"}]}",
            }),
        )
        .expect("tool_end");
        assert_eq!(answered["status"], "Answered");
        assert_eq!(answered["output"], "Which? → B");

        // `ok = bool(status)`: no label means the call produced no usable result.
        let unknown = observed_event(
            "tool_end",
            &json!({ "name": "request_user_input", "result": "unknown tool request_user_input" }),
        )
        .expect("tool_end");
        assert_eq!(unknown["status"], "");
        assert_eq!(unknown["output"], "unknown tool request_user_input");
        assert_eq!(unknown["ok"], false);

        // Any other tool keeps the plain shape this build always had.
        let bash = observed_event("tool_end", &json!({ "name": "bash", "result": "out" })).expect("tool_end");
        assert_eq!(bash["ok"], true);
        assert_eq!(bash["status"], "");
    }
}
