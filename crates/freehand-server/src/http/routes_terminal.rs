//! The two terminal routes that used to answer 501: `POST /api/sessions/{sid}/shell` (`!command`, `server.Handler.events`)
//! and the workbench `terminal` action family (`workbench.Workbench._post`, `GET terminals` at `411-413`).
//!
//! Three contracts are the source's, not a REST style:
//!
//! * **`terminal` is one action with four sub-operations** (`start`/`input`/`resize`/`close`); its errors are the
//!   workbench envelope (`code:"workbench"`), never the router's `code:"error"`;
//! * **terminal output is polled, not pushed**: the drawer calls `GET /api/workbench/terminals?after=<cursor>` and
//!   gets `{output, reset, cursor, exit}` back (`panels.js:453`). `read()` counts in characters and `reset` means
//!   the cursor fell out of the scrollback (`terminals.Terminal.resize`). The **event stream** carries the other half of
//!   this slice: `shell_start` and `shell` (`control.Controller.follow_output.read`, `827`), which `app.js:1555-1564` renders as the
//!   `!command` box;
//! * **`shell` shares its result with the model** unless `share` is `false` (`server.Handler.events`): the text becomes an
//!   `I ran this command myself: …` user-context item (`control.Controller.follow_output.read`, `Agent::add_user_context`).
//!
//! [`register`] adds the three paths to the router `server.rs` builds. `matchit` prefers a static segment over
//! `:action`, so `/api/workbench/terminal` and `/api/workbench/terminals` reach these handlers while the generic
//! `/api/workbench/:action` route stays for every other action.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};

use freehand_workbench::workbench::ActionError;

use crate::control::RouteError;
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::hub::Hub;
use crate::pty;
use freehand_routing::config::Approval;

/// `$FREEHAND_HOME/extras.json`'s approval policy. A missing file is the disabled default; a broken file is a
/// refusal (fail closed, like the gate itself), and an unknown mode is refused rather than silently ignored.
pub(crate) fn approval_policy(home: &Path) -> Result<Approval, String> {
    let extras = freehand_routing::config::load(home)?;
    let approval = extras.approval;
    if approval.enabled && !freehand_core::gate::mode_is_known(&approval.mode) {
        return Err(format!(
            "extras.json has an unknown approval.mode `{}`; refusing to run commands without a known gate mode",
            approval.mode
        ));
    }
    Ok(approval)
}

/// The gate decision for a command the page asks to run (`!command` and terminal lines): the same danger rules
/// the model's bash tool gets, with no interactive terminal to ask on (`ask` therefore refuses, as in a headless
/// run). `--yolo` (`FREEHAND_EXTRAS_YOLO=1`) is the same per-run override the wrapper sets.
pub(crate) fn gate_refusal(approval: &Approval, command: &str, yolo: bool) -> Option<String> {
    freehand_core::gate::refusal_without_confirm(
        approval.enabled,
        &approval.mode,
        &approval.extra_patterns,
        command,
        yolo,
    )
}

pub(crate) fn page_yolo() -> bool {
    std::env::var("FREEHAND_EXTRAS_YOLO")
        .map(|value| value == "1")
        .unwrap_or(false)
}

/// Fold one terminal input chunk into the not-yet-submitted line: returns the new pending text and every line
/// the chunk completed. Backspace edits the pending line, Ctrl-C / Ctrl-U cancel it, and any other control
/// character (arrow keys, escape sequences, tab completion) makes the tracked line unreliable and clears it —
/// the person is typing interactively, not the model.
fn fold_input(pending: &str, text: &str) -> (String, Vec<String>) {
    let mut current: Vec<char> = pending.chars().collect();
    let mut done = Vec::new();
    for ch in text.chars() {
        match ch {
            '\r' | '\n' => {
                done.push(current.iter().collect::<String>());
                current.clear();
            }
            '\u{7f}' | '\u{8}' => {
                current.pop();
            }
            '\u{3}' | '\u{15}' => current.clear(),
            ch if ch.is_control() => current.clear(),
            ch => current.push(ch),
        }
    }
    (current.into_iter().collect(), done)
}

/// Pending input per terminal id, so a command split over several `input` requests (`rm -rf ` then `/\n`) is
/// checked as the whole line rather than two harmless halves.
fn pending_input() -> &'static Mutex<HashMap<String, String>> {
    static PENDING: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Check every line this input chunk submits through the gate. Returns the refusal reason and leaves the pending
/// buffer empty (the caller cancels the shell line with Ctrl-C).
fn check_terminal_input(approval: &Approval, yolo: bool, id: &str, text: &str) -> Option<String> {
    let mut pending = pending_input().lock().unwrap_or_else(PoisonError::into_inner);
    let previous = pending.remove(id).unwrap_or_default();
    let (rest, lines) = fold_input(&previous, text);
    let mut refusal = None;
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(reason) = gate_refusal(approval, line, yolo) {
            refusal = Some(reason);
            break;
        }
    }
    if refusal.is_none() && !rest.is_empty() {
        pending.insert(id.to_string(), rest);
    }
    refusal
}

use freehand_core::py::py_str;

/// The two routes, plus the poll. The caller owns the rest of the table (`server.rs`).
pub fn register(router: Router<Arc<Hub>>) -> Router<Arc<Hub>> {
    router
        .route("/api/sessions/:sid/shell", post(p_shell))
        .route("/api/workbench/terminal", post(p_terminal))
        .route("/api/workbench/terminals", get(g_terminals))
}

/// `POST /api/workbench/terminal` (`workbench.Workbench.close`): start, type, resize or close one terminal.
///
/// The action itself is `freehand-workbench`'s; [`pty::TerminalHost`] is the port it expects. The size check is the
/// one thing added on the way in: `resize` with a non-positive or absurd size is a 400 rather than a silent clamp,
/// because a page that computes `Math.floor(height / cellHeight)` can produce `0` before the drawer has a layout.
pub(crate) async fn p_terminal(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let action = data.get("action").and_then(Value::as_str).unwrap_or_default();
    // Starting a terminal with a `command` runs it directly; it must pass the same approval gate as the model's
    // bash tool and typed terminal lines (IT-1).
    if action == "start" {
        if let Some(command) = data.get("command").and_then(Value::as_str) {
            let approval = approval_policy(&hub.freehand_home()).map_err(|error| RouteError::Api {
                status: StatusCode::CONFLICT,
                payload: json!({ "error": error, "code": "workbench" }),
            })?;
            if let Some(reason) = gate_refusal(&approval, command, page_yolo()) {
                return Err(RouteError::Api {
                    status: StatusCode::FORBIDDEN,
                    payload: json!({
                        "error": format!(
                            "The approval gate refused this command ({reason}); rerun with `freehand-rs --yolo ...` if it is intended."
                        ),
                        "code": "workbench",
                    }),
                });
            }
        }
    }
    if action == "resize" {
        for key in ["rows", "cols"] {
            if let Some(number) = data.get(key).and_then(Value::as_f64) {
                let limit = if key == "rows" { 1000.0 } else { 2000.0 };
                if number <= 0.0 || number > limit {
                    return Err(RouteError::Api {
                        status: StatusCode::BAD_REQUEST,
                        payload: json!({ "error": "Invalid terminal size.", "code": "workbench" }),
                    });
                }
            }
        }
    }
    if action == "input" {
        if let Some(terminal) = data.get("id").and_then(Value::as_str) {
            // `terminals.Terminal.write`: two refusals happen before anything is written. They are checked here because
            // the port's `terminal_input` has no error channel; an unknown id still falls through to the action's
            // owner check and its 404.
            if data
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.len() > pty::MAX_INPUT_BYTES)
            {
                return Err(RouteError::Api {
                    status: StatusCode::BAD_REQUEST,
                    payload: json!({ "error": "Terminal input is limited to 64 KB.", "code": "workbench" }),
                });
            }
            if pty::exited(terminal).is_some_and(|exit| exit.is_some()) {
                return Err(RouteError::Api {
                    status: StatusCode::BAD_REQUEST,
                    payload: json!({
                        "error": "This terminal has exited. Start a new terminal.",
                        "code": "workbench",
                    }),
                });
            }
            // The approval gate covers what the page types into the terminal too: lines are folded until Enter
            // and checked as whole lines with the same rules as the model's bash tool. A refused line is never
            // forwarded; Ctrl-C cancels what the shell already had on its prompt so a second Enter cannot run it.
            if let Some(text) = data.get("text").and_then(Value::as_str) {
                let approval = approval_policy(&hub.freehand_home()).map_err(|error| RouteError::Api {
                    status: StatusCode::CONFLICT,
                    payload: json!({ "error": error, "code": "workbench" }),
                })?;
                if let Some(reason) = check_terminal_input(&approval, page_yolo(), terminal, text) {
                    let _ = pty::input(terminal, "\u{3}");
                    return Err(RouteError::Api {
                        status: StatusCode::FORBIDDEN,
                        payload: json!({
                            "error": format!(
                                "The approval gate refused this command ({reason}); it was not sent to the terminal."
                            ),
                            "code": "workbench",
                        }),
                    });
                }
            }
        }
    }
    let body = Value::Object(data);
    match pty::dispatch_post(Arc::clone(&hub), "terminal".to_string(), body).await {
        Ok(value) => Ok(reply::json(StatusCode::OK, value)),
        Err(error) => Err(action_response(error)),
    }
}

/// `GET /api/workbench/terminals` (`workbench.Workbench.get`): `{items: [read(after), …]}`, owner-filtered by the
/// action itself.
pub(crate) async fn g_terminals(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query: Vec<(String, String)> = crate::server::query_first(&uri).into_iter().collect();
    match pty::dispatch_get(Arc::clone(&hub), "terminals".to_string(), query).await {
        Ok(value) => Ok(reply::json(StatusCode::OK, value)),
        Err(error) => Err(action_response(error)),
    }
}

fn action_response(error: ActionError) -> RouteError {
    let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    RouteError::Api {
        status,
        payload: json!({ "error": error.message, "code": error.code }),
    }
}

/// `POST /api/sessions/{sid}/shell` (`server.Hub.folder`, `control.Controller.shell`): run one command in the person's
/// own shell, in the session's working folder, and emit `shell_start` / `shell` so an open page shows it.
///
/// Upstream does **not** run this through a PTY: `inputs.run_shell` is `bash -lc <command>` with
/// `stdin=DEVNULL`, `stderr=STDOUT`, output read to the end. That is the semantic kept here, which is also why a
/// command with a prompt of its own gets no terminal: `!command` is one line, not an interactive session.
pub(crate) async fn p_shell(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    // `c = hub.controller(sid)` first: an unknown session is a 404 before the body's command is looked at.
    let controller = hub.controller_async(&sid).await?;
    let raw = match data.get("command") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => py_str(other),
        None => String::new(),
    };
    let command = raw.trim().to_string();
    if command.is_empty() {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "There is no command."));
    }
    // The approval gate covers the page's own `!command`, not only the model's bash tool. There is no interactive
    // terminal here, so `ask` refuses like a headless gate run; `--yolo` is the same per-run override.
    let approval =
        approval_policy(&hub.freehand_home()).map_err(|error| RouteError::api(StatusCode::CONFLICT, error))?;
    if let Some(reason) = gate_refusal(&approval, &command, page_yolo()) {
        return Err(RouteError::api(
            StatusCode::FORBIDDEN,
            format!(
                "The approval gate refused this command ({reason}); rerun with `freehand-rs --yolo ...` if it is intended."
            ),
        ));
    }
    // `share=data.get("share") is not False` (`server.Handler.events`): only a literal `false` turns it off.
    let share = data.get("share") != Some(&Value::Bool(false));
    // Two servers may each own a session with the same directory name (a copied home); the folder disambiguates.
    let owner = controller.dir().to_string_lossy().into_owned();
    let Some(guard) = claim(&owner) else {
        return Err(RouteError::Settings {
            message: "A shell command is already running. Stop it before starting another.".to_string(),
        });
    };
    let cwd = crate::control::session_workdir(controller.dir(), controller.cwd());
    let asked = command.clone();
    let announced = Arc::clone(&controller);
    let (rc, output) = blocking::run(move || {
        let _guard = guard;
        run_shell_for(&asked, &cwd, Some(&owner), Some(&announced))
            .map_err(|error| reply::unexpected_error(format!("Could not start the shell: {error}")))
    })
    .await?;
    // `control.Controller.context`: before the event is emitted, a shared command becomes a user-context item.
    let mut shared = share;
    if share {
        let shared_text = format!(
            "I ran this command myself:
$ {command}
{}
[exit {rc}]",
            output.trim_end()
        );
        match controller.share_with_model(&shared_text) {
            Ok(true) => {}
            Ok(false) => shared = false,
            Err(error) => return Err(error),
        }
    }
    let event = json!({
        "type": "shell",
        "command": command,
        "rc": rc,
        "output": clip(output.trim_end_matches('\n')),
        "shared": shared,
    });
    controller.emit(event.clone());
    Ok(reply::json(StatusCode::OK, event))
}

/// One running `!command` per session: the source's `shell_proc` guard (`control.Controller._wait_snapshot`).
fn shells() -> &'static Mutex<HashSet<String>> {
    static SHELLS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SHELLS.get_or_init(|| Mutex::new(HashSet::new()))
}

struct ShellGuard(String);

impl Drop for ShellGuard {
    fn drop(&mut self) {
        shells().lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
        // L-1（2026-12-24）：guard 生命周期覆盖 shell 运行；结束时清除任何早到/残留的 stopped 标记。
        shell_stopped()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

fn claim(sid: &str) -> Option<ShellGuard> {
    let mut running = shells().lock().unwrap_or_else(PoisonError::into_inner);
    if running.contains(sid) {
        return None;
    }
    running.insert(sid.to_string());
    Some(ShellGuard(sid.to_string()))
}

fn shell_pids() -> &'static Mutex<HashMap<String, u32>> {
    static PIDS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    PIDS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The live child itself, so Stop can call `kill()` (TerminateProcess) when `taskkill` races the shell's start.
fn shell_children() -> &'static Mutex<HashMap<String, Arc<Mutex<std::process::Child>>>> {
    static CHILDREN: OnceLock<Mutex<HashMap<String, Arc<Mutex<std::process::Child>>>>> = OnceLock::new();
    CHILDREN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shell_stopped() -> &'static Mutex<HashSet<String>> {
    static STOPPED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    STOPPED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Stop the `!command` running for *sid* (`control.Controller.branch`): the upstream `shell_proc.terminate()` branch.
pub(crate) fn stop_shell(sid: &str) -> bool {
    // A shell that is still starting has a `claim` but no pid yet. Marking it stopped first closes that window:
    // the wait loop below sees the flag as soon as the child exists and terminates it.
    let running = shells().lock().unwrap_or_else(PoisonError::into_inner).contains(sid);
    if !running {
        return false;
    }
    shell_stopped()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(sid.to_string());
    let pid = shell_pids()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(sid)
        .copied();

    let Some(pid) = pid else {
        return true;
    };
    // The direct child first: this is a `TerminateProcess` and does not depend on `taskkill` having started yet.
    if let Some(child) = shell_children()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(sid)
        .cloned()
    {
        // `run_shell_for` holds this lock across `wait()`, so only a try-lock can reach the child while it waits;
        // the `taskkill` below is the path that still runs then.
        if let Ok(mut child) = child.try_lock() {
            let _ = child.kill();
        }
    }
    // Walk the whole tree on both platforms: Windows taskkill /F /T, Unix kill(-pid) on the process group the
    // child leads via process_group(0) (X D1; previously Unix only sent TERM to the direct pid).
    freehand_agent::bash::kill_tree(pid);
    true
}

/// `inputs.run_shell`: `bash -lc`, in that folder, stdout and stderr together, the middle of
/// the output truncated to `tool_output_max_chars` characters (40 000 is the config default).
pub fn run_shell(command: &str, cwd: &Path) -> std::io::Result<(i64, String)> {
    run_shell_for(command, cwd, None, None)
}

/// [`run_shell`] with the session that owns it, so `interrupt` can terminate the process and the output can say so.
fn run_shell_for(
    command: &str,
    cwd: &Path,
    sid: Option<&str>,
    announce: Option<&crate::control::Controller>,
) -> std::io::Result<(i64, String)> {
    let shell = freehand_agent::bash::locate_shell(|name| std::env::var_os(name), |path| path.is_file());
    // `freehand_core::win::command`: `bash` is a console program, and a GUI-started one would open a console
    // window for every `!command` (the defect fixed in `871e32d`).
    let mut builder = freehand_core::win::command(&shell);
    builder
        .arg("-lc")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group: the Stop path kills -pid and reaches every grandchild (X D1).
        builder.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // creation_flags assigns: both flags in one call or CREATE_NO_WINDOW is dropped.
        builder.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = builder.spawn()?;
    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));
    if let Some(sid) = sid {
        shell_pids().lock().unwrap_or_else(PoisonError::into_inner).insert(
            sid.to_string(),
            child.lock().unwrap_or_else(PoisonError::into_inner).id(),
        );
        shell_children()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(sid.to_string(), Arc::clone(&child));
    }
    // The event is emitted only once the child exists, so a Stop that follows it always has a pid to signal.
    if let Some(controller) = announce {
        controller.emit(json!({ "type": "shell_start", "command": command }));
    }
    // `stderr=STDOUT` upstream: both pipes feed one buffer as the bytes arrive, so a compiler's diagnostics land
    // where the command's own output would.
    let gathered: Arc<Mutex<Captured>> = Arc::new(Mutex::new(Captured::default()));
    let mut readers = Vec::new();
    let (reader_done_tx, reader_done_rx) = std::sync::mpsc::channel::<()>();
    for source in [
        stdout.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        stderr.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let gathered = Arc::clone(&gathered);
        let done = reader_done_tx.clone();
        readers.push(std::thread::spawn(move || {
            collect(source, &gathered);
            let _ = done.send(());
        }));
    }
    drop(reader_done_tx);
    // Poll rather than hold the lock across `wait()`: `stop_shell` must be able to take the same lock and call
    // `kill()` from the request thread, and a blocking `wait()` would keep it out for the command's whole lifetime.

    let status = loop {
        {
            let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(status) = child.try_wait()? {
                break status;
            }
            // A Stop that arrived before the child existed only set the flag; act on it here, under the same lock.
            if let Some(sid) = sid {
                let stopped = shell_stopped()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(sid);
                if stopped {
                    // A Stop that arrived before the pid was published only set the flag; act on it here, under
                    // the same child lock (X D1). Kill the whole process tree so a background descendant holding
                    // stdout/stderr cannot keep the pipe-reader threads alive forever (F79/F33).
                    freehand_agent::bash::kill_tree(child_pid);
                    let _ = child.kill();
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let stopped = sid.is_some_and(|sid| {
        shell_pids().lock().unwrap_or_else(PoisonError::into_inner).remove(sid);
        shell_children()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sid);
        shell_stopped()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sid)
    });
    // Wait for both pipe readers, but only for a bounded time: a descendant that escaped the process tree can keep
    // a pipe open, and a handler thread must not hang on it forever (F79). The reader threads exit on their own
    // once the pipes close.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut done = 0usize;
    while done < readers.len() {
        let Some(wait) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        match reader_done_rx.recv_timeout(wait) {
            Ok(()) => done += 1,
            Err(_) => break,
        }
    }
    drop(readers);
    let bytes = {
        let mut captured = gathered.lock().unwrap_or_else(PoisonError::into_inner);
        captured.finish()
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let rc = match status.code() {
        Some(code) => i64::from(code),
        // A signal-terminated command: Python's `returncode` is the negative signal number.
        None => -1,
    };
    let mut text = freehand_core::text::truncate_middle(&text, 40_000, None);
    if stopped {
        text = format!(
            "{}
[stopped]",
            text.trim_end()
        );
    }
    Ok((rc, text))
}

fn collect(mut source: Box<dyn Read + Send>, into: &Arc<Mutex<Captured>>) {
    let mut chunk = [0u8; 65_536];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => into.lock().unwrap_or_else(PoisonError::into_inner).push(&chunk[..read]),
            Err(_) => break,
        }
    }
}

/// Head + tail capture for `!command` output (X D2): the final text is clipped to 40 000 characters anyway, so
/// keeping every byte in between only lets a chatty command exhaust memory. Once the cap is reached the middle is
/// dropped and counted.
#[derive(Default)]
struct Captured {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    omitted: usize,
}

impl Captured {
    const HEAD_CAP: usize = 512 * 1024;
    const TAIL_CAP: usize = 512 * 1024;

    fn push(&mut self, mut chunk: &[u8]) {
        if self.head.len() < Self::HEAD_CAP {
            let take = (Self::HEAD_CAP - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            chunk = &chunk[take..];
        }
        if chunk.is_empty() {
            return;
        }
        self.tail.extend(chunk);
        if self.tail.len() > Self::TAIL_CAP {
            let cut = self.tail.len() - Self::TAIL_CAP;
            self.tail.drain(..cut);
            self.omitted += cut;
        }
    }

    fn finish(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.head);
        if self.omitted > 0 {
            out.extend_from_slice(
                format!(
                    "
…[{} bytes omitted]…
",
                    self.omitted
                )
                .as_bytes(),
            );
        }
        out.extend(self.tail.drain(..));
        out
    }
}

/// `control.clip`: 20 000 characters, the middle replaced by an ellipsis with a count. The
/// comma grouping is `{:,}` in the source's f-string and is part of what a person reads.
fn clip(text: &str) -> String {
    const LIMIT: usize = 20_000;
    let length = text.chars().count();
    if length <= LIMIT {
        return text.to_string();
    }
    let head: String = text.chars().take(LIMIT / 2).collect();
    let tail: String = text.chars().skip(length - LIMIT / 2).collect();
    format!("{head}\n… {} characters …\n{tail}", grouped(length - LIMIT))
}

/// `f"{n:,}"`.
fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_both_ends_and_counts_with_commas() {
        let text = "a".repeat(20_001);
        let clipped = clip(&text);
        assert!(clipped.starts_with(&"a".repeat(10_000)));
        assert!(clipped.ends_with(&"a".repeat(10_000)));
        assert!(clipped.contains("… 1 characters …"), "{clipped}");
    }

    #[test]
    fn group_digits_like_python() {
        assert_eq!(grouped(1), "1");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(12_345_678), "12,345,678");
    }

    #[test]
    fn a_short_text_is_not_touched() {
        assert_eq!(clip("hello\n"), "hello\n");
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    fn deny(extra: Vec<String>) -> Approval {
        Approval {
            enabled: true,
            mode: "deny".into(),
            extra_patterns: extra,
        }
    }

    #[test]
    fn the_page_command_gate_refuses_dangerous_commands_and_honours_yolo() {
        let policy = deny(vec!["--production".into()]);
        assert_eq!(
            gate_refusal(&policy, "rm -rf /tmp/x", false).as_deref(),
            Some("recursive forced delete")
        );
        assert_eq!(
            gate_refusal(&policy, "deploy --production now", false).as_deref(),
            Some("custom rule `--production`")
        );
        assert!(gate_refusal(&policy, "cargo test", false).is_none());
        assert!(gate_refusal(&policy, "rm -rf /tmp/x", true).is_none(), "--yolo allows");
        let ask = Approval {
            enabled: true,
            mode: "ask".into(),
            extra_patterns: Vec::new(),
        };
        assert!(
            gate_refusal(&ask, "rm -rf /tmp/x", false).is_some(),
            "no terminal: ask refuses"
        );
        // The default is an enabled deny gate: a fresh install refuses it too.
        assert!(gate_refusal(&Approval::default(), "rm -rf /tmp/x", false).is_some());
    }

    #[test]
    fn terminal_input_is_folded_into_lines_before_the_gate_sees_it() {
        assert_eq!(
            fold_input("", "echo hi\n"),
            (String::new(), vec!["echo hi".to_string()])
        );
        assert_eq!(
            fold_input("rm -rf /tm", "p\r\nnext"),
            ("next".to_string(), vec!["rm -rf /tmp".to_string(), String::new()])
        );
        assert_eq!(
            fold_input("rm -rf XXX", "\u{7f}\u{7f}\u{7f}/"),
            ("rm -rf /".to_string(), vec![])
        );
        assert_eq!(fold_input("rm -rf ", "\u{3}"), (String::new(), vec![]));
    }

    #[test]
    fn a_command_split_over_chunks_is_still_refused_when_enter_arrives() {
        let policy = deny(Vec::new());
        // First chunk types the command without Enter: nothing is refused yet.
        assert!(check_terminal_input(&policy, false, "gate-t-split", "rm -rf /tm").is_none());
        // The Enter arrives in a later chunk: the folded whole line is checked and refused.
        assert!(check_terminal_input(&policy, false, "gate-t-split", "p\n").is_some());
        // The refused line was dropped: a second bare Enter is harmless.
        assert!(check_terminal_input(&policy, false, "gate-t-split", "\n").is_none());
        // Backspace edits the pending line before submission.
        assert!(check_terminal_input(&policy, false, "gate-t-edit", "rm -rf XXX\u{7f}\u{7f}\u{7f}/\n").is_some());
        // Ctrl-C clears the pending line, so the next harmless command is allowed.
        assert!(check_terminal_input(&policy, false, "gate-t-cancel", "rm -rf \u{3}").is_none());
        assert!(check_terminal_input(&policy, false, "gate-t-cancel", "echo ok\n").is_none());
        // A harmless line passes and is not refused.
        assert!(check_terminal_input(&policy, false, "gate-t-ok", "cargo test\n").is_none());
        // --yolo allows the same dangerous line.
        assert!(check_terminal_input(&policy, true, "gate-t-yolo", "rm -rf /tmp/x\n").is_none());
        // Disabled gate allows it.
        let off = Approval {
            enabled: false,
            mode: "deny".into(),
            extra_patterns: Vec::new(),
        };
        assert!(check_terminal_input(&off, false, "gate-t-off", "rm -rf /tmp/x\n").is_none());
        // The default (enabled, deny) refuses.
        assert!(check_terminal_input(&Approval::default(), false, "gate-t-default", "rm -rf /tmp/x\n").is_some());
    }
}
