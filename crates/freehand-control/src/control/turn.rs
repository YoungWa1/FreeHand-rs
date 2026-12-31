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
mod events;
pub use events::*;
mod queue;
pub use queue::*;
mod record;
pub use record::*;
mod resume;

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
            } else if let Some(agent) = runtime.agent.take() {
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
                    None => Decision::Started(Box::new(self.arm_started_agent(&mut runtime, agent))),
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
                let worker = tokio::task::spawn_blocking(move || work(this, WorkStart::Message(text), images, *agent));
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
        if crate::shells::stop_shell(&self.dir.to_string_lossy()) {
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
        // `control.Controller.unqueue` (0.2.1): an answer taken back goes back to its question, not to the input.
        if let Some(questions) = self.questions.get() {
            questions.reopen(&removed);
        }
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

/// Runs on `spawn_blocking`: `Agent::submit` and the model call are blocking, and `Agent::run` is `async` only
/// because the loop's `call_model` is. A current-thread runtime of its own is what lets one blocking thread drive it
/// (`docs/06-impl-server.md` §4.2).
/// The first turn a `work` worker runs (0.2.1): a message from the person, or `Try again` for the failed call.
pub enum WorkStart {
    Message(String),
    Resume(u64),
}

pub fn work(this: Arc<Controller>, start: WorkStart, images: Vec<(String, Vec<u8>)>, mut agent: Agent) {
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
    apply_conversation_settings(&mut agent.cfg, &live_settings);
    // `Agent.reload_prompt` (0.2.1): prompt.md *and* the `request_user_input` tool follow the preferences.
    agent.reload_prompt();
    let mut next = Some((start, images, Vec::<Value>::new()));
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
        // 0.2.1 (`control.Controller.turn`): a `Try again` retry is displayed as "Try again" and records no message.
        let resuming = matches!(message, WorkStart::Resume(_));
        let asked = match &message {
            WorkStart::Message(text) => text.clone(),
            WorkStart::Resume(_) => "Try again".to_string(),
        };
        let record = TurnRecord::new(
            json!({
                "items": agent.store.items.len(),
                "commit": Value::Null,
                "text": asked.chars().take(4000).collect::<String>(),
                "time": now_secs(),
            }),
            resuming,
        );
        let previous_gate = lock_or_recover(&this.snapshot)
            .as_ref()
            .map(|(gate, _)| Arc::clone(gate));
        // `control.Controller.turn.record`: `ready = self.snaps.checkpoint_async(asked.splitlines()[0][:80], record)`
        // and then `self.agent.tools_gate = ready`. It goes before `submit` because upstream's gate is installed
        // before the message is even appended; nothing in `submit` runs a command, so only the first `bash` call
        // ever waits.
        let (snapshot_gate, snapshot_commit) =
            start_turn_gate(&this, &snapshot_label(&asked), Arc::clone(&record), previous_gate);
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
        let message = match message {
            WorkStart::Message(text) => WorkStart::Message(this.prepared_message(&agent, text)),
            resume => resume,
        };
        let turn_started = now_secs();
        let submitted = match &message {
            WorkStart::Message(text) => agent.submit_keeping_cancel_with_images(text, parts),
            WorkStart::Resume(turn) => agent.submit_resume(*turn),
        };
        if let Err(error) = submitted {
            if agent.control.is_cancelled() {
                // The person stopped it before the message was even appended: the same receipt, from the same place.
                finish_text_message(&this, &record);
                let (dropped, returned_images) = pending_payload(&agent, &this);
                let receipt = interrupted_receipt(&this, dropped, returned_images);
                this.lock_runtime().interrupted = Some(receipt);
            } else {
                this.emit(json!({
                    "type": "turn_end",
                    "status": "error",
                    "summary": format!("the message could not be saved: {error}"),
                }));
            }
            // `control.Controller.turn` finally (0.2.1): the turn did not reply, so open drafts expire.
            this.finish_question_turn(false);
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
                this.finish_question_turn(false);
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
            // `control.Controller.turn` finally (0.2.1): unanswered requests without a draft expire after the turn.
            this.finish_question_turn(false);
            break;
        }

        // `control.Controller.work`: `replied` keeps the summary empty — the text is already on the page.
        let (status, summary) = turn_status(&outcome, &agent.last_summary);
        // `control.Controller.turn` finally (0.2.1): a successful turn lets unanswered requests nobody drafted expire.
        this.finish_question_turn(matches!(status, "replied" | "done"));
        let turn = agent.meta.get("turn").cloned().unwrap_or_else(|| json!(0));
        // `control.Controller.turn`: wait for the snapshot and report changes only when a command ran; otherwise the
        // reply closes its own placeholder record and its checkpoint with `end = commit`.
        if tool_calls_now > tools_before {
            let snapshot_commit = this.wait_snapshot(true);
            this.report_changes(snapshot_commit, turn.as_u64().unwrap_or(0));
        } else {
            finish_text_message(&this, &record);
        }
        let elapsed_s = round1(now_secs() - turn_started);
        this.emit(json!({
            "type": "turn_end",
            "status": status,
            "turn": turn,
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
        // `control.Controller.work` (0.2.1): a stop that came while the finished turn's files were compared ends work.
        if this.lock_runtime().stopping {
            break;
        }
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
            next = Some((WorkStart::Message(text), images, parts));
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

impl Controller {
    /// `apply_pending` (`control.Controller.apply_pending`): the model or effort chosen while the turn ran, set now that it is
    /// over. The first refusal stops the rest and is reported as `idle`'s `problem`, exactly as the source.
    fn apply_pending(&self) -> Option<String> {
        // `control.Controller.apply_pending` (0.2.1): preferences changed between turns land before the pending model.
        self.overlay_conversation_settings();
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

#[cfg(test)]
mod tests;
