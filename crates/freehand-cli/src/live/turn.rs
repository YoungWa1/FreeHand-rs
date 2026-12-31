//! The turn worker behind the live interface: one thread, one `Agent`, one channel of events.

use super::*;

/// A turn: one worker thread, one [`Agent`], one channel of observer events.
pub struct LiveTurn {
    pub(super) shared: Arc<Mutex<Shared>>,
    pub(super) control: Control,
    pub(super) events: Option<Receiver<Value>>,
    /// The thread of the turn in flight, so a second message cannot start a race with one still stopping.
    pub(super) worker: Option<std::thread::JoinHandle<()>>,
    /// How many images were pasted into this interface, so each `[Image #n]` token is distinct (`ui.Spinner.start`).
    pub(super) pasted: usize,
}

impl LiveTurn {
    /// What the transport reports about a started turn: the half every implementation shares.
    fn begin_turn(&mut self, text: &str, images: Vec<Value>) -> Result<(), String> {
        let (dir, cwd, cfg) = {
            let shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            (shared.dir.clone(), shared.cwd.clone(), shared.cfg.clone())
        };
        let (sender, receiver) = mpsc::channel::<Value>();
        let shared_out = Arc::clone(&self.shared);
        let control = self.control.clone();
        let message = text.to_string();
        let worker = std::thread::spawn(move || {
            // A current-thread runtime, created on the worker: the UI thread must not carry a reactor it never uses,
            // and the agent's futures are not `Send` across runtimes.
            let error_sender = sender.clone();
            let error_shared = Arc::clone(&shared_out);
            if let Err(error) = freehand_control::runtime::block_on(async move {
                run_turn_async(dir, cwd, cfg, message, images, control, sender, shared_out).await
            }) {
                send_error(&error_sender, &format!("the turn runtime could not start: {error}"));
                clear_busy(&error_shared);
            }
        });
        self.worker = Some(worker);
        self.events = Some(receiver);
        Ok(())
    }
}

/// The worker's body, async so it can hold the agent's futures on its own runtime.
#[allow(clippy::too_many_arguments)]
async fn run_turn_async(
    dir: PathBuf,
    cwd: PathBuf,
    cfg: Map<String, Value>,
    text: String,
    images: Vec<Value>,
    control: Control,
    sender: mpsc::Sender<Value>,
    shared: Arc<Mutex<Shared>>,
) {
    let started = Instant::now();
    let questions = shared
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .questions
        .clone();
    let mut questions_turn = question_box::TurnGuard::new(questions.clone());
    let mut agent = match Agent::open(&dir, Value::Object(cfg.clone())) {
        Ok(mut agent) => {
            // `ui.Interactive.open`: a failed sign-in is fixed from this interface, without leaving.
            agent.login_hint = "/login".to_string();
            agent
        }
        Err(error) => {
            send_error(&sender, &format!("the session could not be opened: {error}"));
            clear_busy(&shared);
            return;
        }
    };
    agent.headless = false;
    agent.control = control.clone();
    agent.install_user_input(questions);
    question_box::apply_conversation_settings(&mut agent);
    // `ui.Interactive.__init__`: the interactive session attaches the person's hooks when it opens.
    agent.attach_hooks(&paths::home().join("config.json"), &cwd);
    // The message is submitted below, so this is an interactive turn, not a headless run reading `task.md`.
    agent.resumed = true;
    // The observer's payloads are the turn loop's semantic events; the renderer owns their presentation.
    // `saw_text` remembers whether any streamed text reached the interface, so a transport that ignored `stream`
    // (one buffered JSON answer, `providers.Chat.pair_calls`) still shows the reply once at the end — and one that streamed
    // is not shown twice.
    let saw_text = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let sender = Arc::new(Mutex::new(sender.clone()));
        let saw_text = Arc::clone(&saw_text);
        let tail = Arc::new(Mutex::new(Option::<Arc<std::sync::atomic::AtomicBool>>::None));
        let tail_dir = dir.clone();
        let tail_sender = Arc::clone(&sender);
        agent.observer = Some(Arc::new(move |kind: &str, data: Value| {
            if EventKind::from_str(kind) == Some(EventKind::Stream)
                && data.get("event").and_then(Value::as_str).and_then(EventKind::from_str)
                    == Some(EventKind::ResponseOutputTextDelta)
            {
                saw_text.store(true, Ordering::Relaxed);
            }
            // `control.Controller.observe`: a bash command's output file is followed while it runs.
            if EventKind::from_str(kind) == Some(EventKind::ToolStart)
                && data.get("name").and_then(Value::as_str) == Some("bash")
            {
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                *tail.lock().unwrap_or_else(|error| error.into_inner()) = Some(Arc::clone(&stop));
                let sender = Arc::clone(&tail_sender);
                let out_dir = tail_dir.join("log").join("outputs");
                std::thread::spawn(move || follow_tui(&out_dir, &sender, &stop));
            } else if EventKind::from_str(kind) == Some(EventKind::ToolEnd) {
                if let Some(stop) = tail.lock().unwrap_or_else(|error| error.into_inner()).take() {
                    stop.store(true, Ordering::SeqCst);
                }
            }
            if let Some(event) = observed_event(kind, &data) {
                let _ = sender.lock().unwrap_or_else(|error| error.into_inner()).send(event);
            }
        }));
    }
    // `control.Controller.turn`: the checkpoint is taken off the turn's critical path, and commands wait for it. The gate
    // opens even when the snapshot fails, so a broken repository cannot deadlock the bash tool.
    // `ui.Interactive.wait`: the first message of a session carries the `<context>` block. Checked before the snapshot
    // gate so the gate's label is the person's own text, as upstream's is.
    let text = question_box::first_message(&shared, &cwd, &text);
    let snapshot_items = agent.store.items.len();
    let (snapshot_gate, snapshot_commit) = snapshot_gate(&dir, &text, snapshot_items, wall_secs());
    agent.tools_gate = Some(Arc::clone(&snapshot_gate));
    let session_lock = match agent.lock_session() {
        Ok(lock) => lock,
        Err(error) => {
            send_error(&sender, &format!("{error}"));
            clear_busy(&shared);
            return;
        }
    };
    control.reset();
    if let Err(error) = agent.submit_keeping_cancel_with_images(&text, images) {
        send_error(&sender, &format!("the message could not be added: {error}"));
        clear_busy(&shared);
        return;
    }
    let session_id = agent
        .meta
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let client = match build_client_with_auth(&Value::Object(cfg.clone()), &session_id, Some(&paths::auth_json())) {
        Ok(client) => client,
        Err(reason) => {
            send_error(&sender, &reason);
            clear_busy(&shared);
            return;
        }
    };
    let outcome = agent.run_interactive(client).await;
    agent.tools_gate = None;
    finish_snapshot(&dir, snapshot_gate, snapshot_commit);
    // `ui.Interactive.send.stopped`: the person stopped the turn. `interrupted()` closes the open tool calls and journals the
    // stop; the interface has already drawn its line (the Esc key closed the turn), so nothing is emitted here.
    if matches!(outcome, RunOutcome::Cancelled) {
        let _ = agent.interrupted();
        let trigger = {
            let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
            shared.apply_meta(&agent.meta);
            shared.started = None;
            shared.status = "idle".to_string();
            shared.status_cmd.clone()
        };
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
        return;
    }
    let summary = agent.last_summary.clone();
    // `agent.Agent.submit`: what `submit()` does at the end of an interactive turn (no `result.md`; that is headless).
    let _ = agent.settle_interactive(&outcome, &summary);
    let status = turn_status(&outcome);
    let elapsed = started.elapsed().as_secs_f64();
    // A buffered answer (a service that ignored `stream`) produced no deltas, so the reply is sent in one block; the
    // renderer's stream handler draws it exactly like a completed stream. A streamed answer already reached the
    // interface, so it is not repeated here.
    if !saw_text.load(Ordering::Relaxed) && !summary.is_empty() && matches!(status, "replied" | "done") {
        let _ = sender.send(json!({
            "type": "stream",
            "event": "response.output_text.delta",
            "data": {"delta": summary},
        }));
    }
    {
        let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
        shared.apply_meta(&agent.meta);
        shared.started = None;
    }
    let completed = matches!(status, "replied" | "done");
    if completed {
        questions_turn.succeeded();
    }
    let shown = if completed { String::new() } else { summary };
    notify_turn(elapsed, status);
    let _ = sender.send(json!({
        "type": "turn_end",
        "status": status,
        "summary": shown,
        "elapsed_s": elapsed,
    }));
    let trigger = shared
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .status_cmd
        .clone();
    if let Some(cmd) = trigger {
        cmd.trigger();
    }
    drop(session_lock);
    // `ui.Interactive.send.record`: after the turn is drawn, observational only.
    if let Some(hooks) = agent.hooks.as_ref() {
        hooks.post_turn(status, elapsed);
    }
}

impl Turn for LiveTurn {
    fn start(&mut self, text: &str) -> Result<(), String> {
        self.start_images(text, &[])
    }

    fn shell(&mut self, command: &str, share: bool) -> Result<(), String> {
        let command = command.trim().to_string();
        if command.is_empty() {
            return Err("There is no command.".to_string());
        }
        let (dir, cwd, cfg) = {
            let shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            (shared.dir.clone(), shared.cwd.clone(), shared.cfg.clone())
        };
        let (tx, rx) = mpsc::channel();
        self.events = Some(rx);
        // A fresh token for this command (X C4): an Esc that cancelled an earlier turn left the token cancelled, so
        // the next `!command` was killed on its first poll.
        self.control.reset();
        let control = self.control.clone();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(json!({"type": "tool_start", "name": "bash", "args": {"command": command}}));
            let shell = freehand_agent::bash::locate_shell(|name| std::env::var_os(name), |path| path.is_file());
            let mut shell_command = freehand_core::win::command(&shell);
            shell_command
                .arg("-lc")
                .arg(&command)
                .current_dir(&cwd)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            // Unix: lead a process group so Esc's `kill_tree` reaches the whole tree, exactly like the bash tool
            // (F33); without it kill(-pid) hit nothing and child.wait() blocked behind surviving descendants.
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                shell_command.process_group(0);
            }
            let mut child = match shell_command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    let _ = tx.send(json!({"type": "tool_end", "name": "bash",
                        "args": {"command": command}, "result": format!("Could not start the shell: {error}")}));
                    return;
                }
            };
            let output = Arc::new(Mutex::new(String::new()));
            let mut readers = Vec::new();
            for source in [
                child
                    .stdout
                    .take()
                    .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
                child
                    .stderr
                    .take()
                    .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
            ]
            .into_iter()
            .flatten()
            {
                let output = Arc::clone(&output);
                let tx = tx.clone();
                readers.push(std::thread::spawn(move || {
                    use std::io::Read;
                    let mut source = source;
                    // Bound the captured output of an interactive !command (X C15): keep draining so the child never
                    // blocks on a full pipe, but stop accumulating and forwarding past 2 MiB.
                    const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
                    let mut buffer = [0u8; 8192];
                    while let Ok(read) = source.read(&mut buffer) {
                        if read == 0 {
                            break;
                        }
                        let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                        let mut out = output.lock().unwrap_or_else(|error| error.into_inner());
                        if out.len() >= MAX_OUTPUT_BYTES {
                            continue;
                        }
                        let remaining = MAX_OUTPUT_BYTES - out.len();
                        let piece: String = text.chars().take(remaining).collect();
                        out.push_str(&piece);
                        if out.len() >= MAX_OUTPUT_BYTES {
                            out.push_str(
                                "
…[output truncated]…
",
                            );
                        }
                        drop(out);
                        let _ = tx.send(json!({"type": "tool_output", "delta": piece}));
                    }
                }));
            }
            // `control.Controller.shell`: Esc stops the person's own command; poll so the token is noticed without a
            // blocking wait, then kill the process tree as `inputs.stop_shell` does.
            let mut stopped = false;
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => {}
                    Err(_) => break None,
                }
                if control.is_cancelled() {
                    freehand_agent::bash::kill_tree(child.id());
                    stopped = true;
                    break child.wait().ok();
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            };
            for reader in readers {
                let _ = reader.join();
            }
            let rc = status.map(|status| status.code().unwrap_or(-1)).unwrap_or(-1);
            let _ = stopped;
            let text = output.lock().unwrap_or_else(|error| error.into_inner()).clone();
            if share {
                share_shell(&dir, &cfg, &command, rc, &text);
            }
            let _ = tx.send(json!({"type": "tool_end", "name": "bash",
                "args": {"command": command}, "result": format!("{}
[exit {rc}]", text.trim_end())}));
        });
        self.worker = Some(worker);
        Ok(())
    }

    fn start_images(&mut self, text: &str, images: &[Image]) -> Result<(), String> {
        if let Some(worker) = self.worker.as_ref() {
            if !worker.is_finished() {
                // Esc closes the interface's turn at once; the worker may still be unwinding. A second turn now
                // would run two agents over one session, so it waits for the first to finish instead.
                return Err("the previous turn is still stopping; try again in a moment".to_string());
            }
        }
        // `ui.Interactive.send`: keep each image in the session's `images/` folder, then send its `input_image` part.
        // A payload that is not one of the four image types has no part (upstream drops it the same way).
        let dir = {
            let shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            shared.dir.clone()
        };
        let mut parts = Vec::new();
        for image in images {
            let _ = freehand_workbench::export::store_image(&dir, &image.bytes);
            if let Some(part) = freehand_workbench::export::image_part(&image.bytes) {
                parts.push(part);
            }
        }
        {
            let mut shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            shared.started = Some(Instant::now());
            shared.status = "running".to_string();
        }
        self.begin_turn(text, parts)
    }

    fn next_event(&mut self) -> Option<Value> {
        self.events.as_ref()?.try_recv().ok()
    }

    fn interrupt(&mut self) {
        self.control.cancel();
    }

    fn paste_image(&mut self) -> Option<Image> {
        self.clipboard_image().ok().flatten()
    }

    fn paste_image_result(&mut self, _pasted: bool) -> Result<Option<Image>, String> {
        self.clipboard_image()
    }

    fn copy_text(&mut self, text: &str) {
        question_box::copy_link_text(text);
    }
}
