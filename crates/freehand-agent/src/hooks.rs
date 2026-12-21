//! Human-side lifecycle hooks, configured only in `~/.freehand/config.json` (`hooks.py`).
//!
//! Hooks let the person wire notifications, audit logs or policy checks without changing the model's tools or
//! prompt. Four events: `on_session_start`, `pre_bash`, `post_bash`, `post_turn`. A non-zero `pre_bash` **blocks the
//! command** and its stderr (else stdout, else the exit status) becomes the reason the model sees; the other three
//! are observational and never fail a turn.
//!
//! Two details are contract, not style:
//!
//! * the event body is one JSON object on **stdin**, terminated by `\n`;
//! * stdin/stdout/stderr are **temporary files**, not pipes. Upstream's comment explains why: a hook that starts a
//!   background process keeps a pipe open after the hook exits, so `run()` would wait for EOF until the timeout.
//!
//! Rust's `Command` has no timeout of its own, so the wait is a poll loop and a timeout kills the process tree
//! (`bash::kill_tree`), which is the same shape as `subprocess.run(timeout=…)` on Windows.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::bash::kill_tree;

/// `hooks.DEFAULT_TIMEOUT_S`.
pub const DEFAULT_TIMEOUT_S: f64 = 15.0;
/// `hooks.DEFAULT_FOOTER_TIMEOUT_S`.
pub const DEFAULT_FOOTER_TIMEOUT_S: f64 = 5.0;
/// `hooks.MAX_TIMEOUT_S`.
pub const MAX_TIMEOUT_S: f64 = 120.0;
/// `hooks._hook_reason`'s read cap per stream.
const REASON_READ_LIMIT: u64 = 64 * 1024;
/// `hooks._hook_reason`'s returned length.
const REASON_LIMIT: usize = 1000;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// One configured hook (`{"command": …, "timeout_s": …}` after `configured`).
#[derive(Debug, Clone, PartialEq)]
pub struct HookSpec {
    pub command: String,
    pub timeout_s: f64,
}

/// The hooks of one open session: where settings are read, and the identity every event carries.
#[derive(Debug)]
pub struct Hooks {
    settings_path: PathBuf,
    session: String,
    cwd: PathBuf,
}

impl Hooks {
    /// Wire the hooks of `session` working in `cwd`, reading `settings_path` afresh for every event (upstream
    /// `configured` calls `session.load_settings()` per event, so editing `config.json` takes effect immediately).
    ///
    /// `on_session_start` fires here, exactly once per attach (`hooks.attach`, `ui.Interactive.__init__`/`3196`, `control.Controller.__init__`).
    pub fn attach(settings_path: PathBuf, session: String, cwd: PathBuf) -> Arc<Self> {
        let hooks = Arc::new(Self {
            settings_path,
            session,
            cwd,
        });
        hooks.on_session_start();
        hooks
    }

    /// `configured(event)` (`hooks.configured`): the specs, with `str`/`dict` accepted where a list is expected.
    ///
    /// A settings file that cannot be read yields no hooks rather than failing a turn: the runtime's one rule for
    /// hooks is that only `pre_bash` may refuse anything.
    pub fn configured(&self, event: &str) -> Vec<HookSpec> {
        let raw = std::fs::read(&self.settings_path)
            .ok()
            .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
            .unwrap_or(Value::Null);
        let Some(entries) = raw.get("hooks").and_then(|hooks| hooks.get(event)) else {
            return Vec::new();
        };
        let items: Vec<&Value> = match entries {
            Value::Array(items) => items.iter().collect(),
            Value::String(_) | Value::Object(_) => vec![entries],
            _ => return Vec::new(),
        };
        let mut specs = Vec::new();
        for item in items {
            match item {
                Value::String(text) if !text.trim().is_empty() => specs.push(HookSpec {
                    command: text.trim().to_string(),
                    timeout_s: DEFAULT_TIMEOUT_S,
                }),
                Value::Object(map) => {
                    let Some(command) = map.get("command").and_then(Value::as_str) else {
                        continue;
                    };
                    if command.trim().is_empty() {
                        continue;
                    }
                    specs.push(HookSpec {
                        command: command.trim().to_string(),
                        timeout_s: timeout_of(map.get("timeout_s")),
                    });
                }
                _ => {}
            }
        }
        specs
    }

    /// `run_event(event, payload, blocking=False)`: run every spec in order; with `blocking`, the first non-zero
    /// exit returns its reason and stops the chain.
    pub fn run_event(&self, event: &str, payload: Map<String, Value>, blocking: bool) -> Option<String> {
        let specs = self.configured(event);
        if specs.is_empty() {
            return None;
        }
        let mut body = Map::new();
        body.insert("event".to_string(), Value::String(event.to_string()));
        body.insert("session".to_string(), Value::String(self.session.clone()));
        body.insert(
            "cwd".to_string(),
            Value::String(self.cwd.to_string_lossy().into_owned()),
        );
        for (key, value) in payload {
            body.insert(key, value);
        }
        let body =
            (serde_json::to_string(&Value::Object(body)).unwrap_or_else(|_| "{}".to_string()) + "\n").into_bytes();
        for spec in specs {
            match run_one(&spec, &body, &self.cwd) {
                Ok(outcome) => {
                    if !blocking || outcome.code == 0 {
                        continue;
                    }
                    return Some(
                        outcome
                            .reason
                            .unwrap_or_else(|| format!("hook exited with status {}", outcome.code)),
                    );
                }
                Err(HookError::TimedOut) => {
                    if blocking {
                        return Some(format!("hook timed out after {}s", spec.timeout_s));
                    }
                }
                Err(HookError::Io(error)) => {
                    if blocking {
                        return Some(format!("hook could not run ({error})"));
                    }
                }
            }
        }
        None
    }

    /// `pre_bash`: the refusal reason, or `None` to let the command run.
    pub fn pre_bash(&self, command: &str) -> Option<String> {
        let mut payload = Map::new();
        payload.insert("command".to_string(), Value::String(command.to_string()));
        self.run_event("pre_bash", payload, true)
    }

    /// `post_bash`: observational; every failure is swallowed (`agent.Agent.tool_bash`).
    pub fn post_bash(&self, command: &str, exit_code: i64, duration_s: f64) {
        let mut payload = Map::new();
        payload.insert("command".to_string(), Value::String(command.to_string()));
        payload.insert("exit_code".to_string(), json!(exit_code));
        payload.insert("duration_s".to_string(), json!(duration_s));
        let _ = self.run_event("post_bash", payload, false);
    }

    /// `post_turn`: observational, after `turn_end` (`control.Controller.turn`, `ui.Interactive.send.record`).
    pub fn post_turn(&self, status: &str, elapsed_s: f64) {
        let mut payload = Map::new();
        payload.insert("status".to_string(), Value::String(status.to_string()));
        payload.insert("elapsed_s".to_string(), json!(elapsed_s));
        let _ = self.run_event("post_turn", payload, false);
    }

    /// `on_session_start`: observational, once at attach.
    pub fn on_session_start(&self) {
        let _ = self.run_event("on_session_start", Map::new(), false);
    }
}

fn timeout_of(raw: Option<&Value>) -> f64 {
    clamp_timeout(raw, DEFAULT_TIMEOUT_S, 1.0)
}

/// `hooks._clamp_timeout`: a number or numeric string, clamped between *minimum* and `MAX_TIMEOUT_S`; anything else
/// gives *default*.
fn clamp_timeout(raw: Option<&Value>, default: f64, minimum: f64) -> f64 {
    let parsed = match raw {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    match parsed {
        Some(seconds) if seconds.is_finite() => seconds.clamp(minimum, MAX_TIMEOUT_S),
        _ => default,
    }
}

/// One user status-line command (`hooks._command_spec`): `{"command", "timeout_s", "refresh_s"}`.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusLineSpec {
    pub command: String,
    pub timeout_s: f64,
    /// Seconds between idle refreshes; `None` means only triggered runs. Always at least 1.0.
    pub refresh_s: Option<f64>,
}

/// `hooks._command_spec`: a string or an object with a non-empty `command`; the older boolean meaning of
/// `status_line` names no command and yields `None`.
pub fn status_line_spec(raw: &Value) -> Option<StatusLineSpec> {
    match raw {
        Value::String(text) if !text.trim().is_empty() => Some(StatusLineSpec {
            command: text.trim().to_string(),
            timeout_s: DEFAULT_FOOTER_TIMEOUT_S,
            refresh_s: None,
        }),
        Value::Object(map) => {
            let command = map.get("command").and_then(Value::as_str)?;
            if command.trim().is_empty() {
                return None;
            }
            let timeout_s = clamp_timeout(map.get("timeout_s"), DEFAULT_FOOTER_TIMEOUT_S, 0.1);
            let refresh_s = match map.get("refresh_s") {
                None | Some(Value::Null) => None,
                Some(raw) => {
                    let parsed = match raw {
                        Value::Number(number) => number.as_f64(),
                        Value::String(text) => text.trim().parse::<f64>().ok(),
                        _ => None,
                    };
                    parsed
                        .filter(|value| value.is_finite() && *value > 0.0)
                        .map(|value| value.max(1.0))
                }
            };
            Some(StatusLineSpec {
                command: command.trim().to_string(),
                timeout_s,
                refresh_s,
            })
        }
        _ => None,
    }
}

/// `hooks.status_line_command` over already parsed settings: the `status_line` command, else `footer_command`.
pub fn status_line_spec_from_settings(settings: &Value) -> Option<StatusLineSpec> {
    status_line_spec(settings.get("status_line").unwrap_or(&Value::Null))
        .or_else(|| status_line_spec(settings.get("footer_command").unwrap_or(&Value::Null)))
}

/// `hooks.status_line_command`: read `config.json` and pick the user's status-line command.
pub fn status_line_command(settings_path: &Path) -> Option<StatusLineSpec> {
    let raw = std::fs::read(settings_path)
        .ok()
        .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
        .unwrap_or(Value::Null);
    status_line_spec_from_settings(&raw)
}

/// `hooks.run_status_line_command`: run the command once; its first stdout line on exit 0, else `None`.
///
/// A non-zero exit, a timeout or empty output shows nothing and never fails a turn.
pub fn run_status_line_command(spec: &StatusLineSpec, payload: &Map<String, Value>, cwd: &Path) -> Option<String> {
    let body = serde_json::to_string(&Value::Object(payload.clone())).unwrap_or_else(|_| "{}".to_string()) + "\n";
    let outcome = run_shell_json(&spec.command, body.as_bytes(), spec.timeout_s, cwd).ok()?;
    if outcome.code != 0 {
        return None;
    }
    // The first line only, as Claude Code and Copilot CLI status-line commands show it.
    let first = outcome.stdout.replace('\r', "");
    let first = first.split('\n').next().unwrap_or("");
    if first.trim().is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

struct LineState {
    line: Option<String>,
    pending: bool,
    closed: bool,
    running: bool,
}

struct StatusInner {
    settings_path: PathBuf,
    cwd: PathBuf,
    payload: Box<dyn Fn() -> Map<String, Value> + Send + Sync>,
    on_update: Box<dyn Fn() + Send + Sync>,
    idle: Box<dyn Fn() -> bool + Send + Sync>,
    state: Mutex<LineState>,
    cond: Condvar,
}

/// `hooks.StatusLineCommand`: runs the user's status-line command asynchronously, never blocking typing, clearing on
/// failure, and refreshing while idle when `refresh_s` is configured.
#[derive(Clone)]
pub struct StatusLineCommand {
    inner: Arc<StatusInner>,
}

impl StatusLineCommand {
    pub fn new(
        settings_path: PathBuf,
        cwd: PathBuf,
        payload: Box<dyn Fn() -> Map<String, Value> + Send + Sync>,
        on_update: Box<dyn Fn() + Send + Sync>,
        idle: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            inner: Arc::new(StatusInner {
                settings_path,
                cwd,
                payload,
                on_update,
                idle,
                state: Mutex::new(LineState {
                    line: None,
                    pending: false,
                    closed: false,
                    running: false,
                }),
                cond: Condvar::new(),
            }),
        }
    }

    /// Latest line produced by the command (safe to call while drawing).
    pub fn line(&self) -> Option<String> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .line
            .clone()
    }

    /// Schedule a background run (or wake the refresh worker) if a status-line command is configured.
    pub fn trigger(&self) {
        let spec = status_line_command(&self.inner.settings_path);
        if spec.is_none() {
            set_line(&self.inner, None);
            return;
        }
        let mut state = self.inner.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            return;
        }
        state.pending = true;
        if state.running {
            self.inner.cond.notify_all();
            return;
        }
        state.running = true;
        drop(state);
        let inner = Arc::clone(&self.inner);
        let _ = std::thread::Builder::new()
            .name("freehand-status-line".to_string())
            .spawn(move || run_worker(inner));
    }

    /// Stop any background refresh loop.
    pub fn close(&self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|error| error.into_inner());
        state.closed = true;
        self.inner.cond.notify_all();
    }
}

fn set_line(inner: &StatusInner, line: Option<String>) {
    let changed = {
        let mut state = inner.state.lock().unwrap_or_else(|error| error.into_inner());
        let changed = state.line != line;
        state.line = line;
        changed
    };
    if changed {
        (inner.on_update)();
    }
}

fn run_worker(inner: Arc<StatusInner>) {
    loop {
        {
            let mut state = inner.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.closed {
                state.running = false;
                return;
            }
            state.pending = false;
        }
        let Some(spec) = status_line_command(&inner.settings_path) else {
            set_line(&inner, None);
            let mut state = inner.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.pending && !state.closed {
                continue;
            }
            state.running = false;
            return;
        };
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (inner.payload)())).unwrap_or_default();
        let line = run_status_line_command(&spec, &payload, &inner.cwd);
        set_line(&inner, line);
        if !wait_next(&inner, &spec) {
            return;
        }
    }
}

/// Wait for the next trigger or refresh tick; `true` when a run should follow, `false` to stop the worker.
fn wait_next(inner: &StatusInner, spec: &StatusLineSpec) -> bool {
    let mut deadline: Option<Instant> = None;
    loop {
        let mut state = inner.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.closed {
            state.running = false;
            return false;
        }
        if state.pending {
            return true;
        }
        let Some(refresh_s) = spec.refresh_s else {
            let guard = inner.cond.wait(state).unwrap_or_else(|error| error.into_inner());
            drop(guard);
            continue;
        };
        let now = Instant::now();
        let due = *deadline.get_or_insert_with(|| now + Duration::from_secs_f64(refresh_s));
        if now >= due {
            drop(state);
            if (inner.idle)() {
                return true;
            }
            // A turn is running: the refresh tick waits for the session to be idle again.
            let state = inner.state.lock().unwrap_or_else(|error| error.into_inner());
            let guard = inner
                .cond
                .wait_timeout(state, Duration::from_millis(500))
                .unwrap_or_else(|error| error.into_inner());
            drop(guard);
            continue;
        }
        let wait = (due - now).min(Duration::from_millis(500));
        let guard = inner
            .cond
            .wait_timeout(state, wait)
            .unwrap_or_else(|error| error.into_inner());
        drop(guard);
    }
}

struct Outcome {
    code: i64,
    reason: Option<String>,
}

/// What `_run_shell_json` reports: the exit status and both captured streams (stdout raw up to 64 KiB, stderr
/// trimmed of surrounding whitespace like `_read_stream(strip=True)`).
struct ShellOutcome {
    code: i64,
    stdout: String,
    stderr: String,
}

enum HookError {
    TimedOut,
    Io(std::io::Error),
}

impl From<std::io::Error> for HookError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for HookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut => f.write_str("timed out"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

/// `hooks._run_shell_json`: run *command* with *body* JSON on stdin through temporary files with a timeout.
fn run_shell_json(command: &str, body: &[u8], timeout_s: f64, cwd: &Path) -> Result<ShellOutcome, HookError> {
    let mut stdin = TempFile::new()?;
    stdin.write_all(body)?;
    stdin.rewind()?;
    let stdout = TempFile::new()?;
    let stderr = TempFile::new()?;

    let mut process = shell_command(command);
    process
        .stdin(Stdio::from(stdin.file.try_clone()?))
        .stdout(Stdio::from(stdout.file.try_clone()?))
        .stderr(Stdio::from(stderr.file.try_clone()?));
    if cwd.is_dir() {
        process.current_dir(cwd);
    }
    freehand_core::win::hide_console(&mut process);
    let mut child = process.spawn()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HookError::Io(error));
            }
        }
        if started.elapsed() >= Duration::from_secs_f64(timeout_s) {
            kill_tree(child.id());
            // The tree kill is best effort: never wait without a bound for a process that refused to die (F22).
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            return Err(HookError::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let code = status.code().map(i64::from).unwrap_or(-1);
    let stdout_text = stdout.read_text();
    let stderr_text = stderr.read_text();
    Ok(ShellOutcome {
        code,
        stdout: stdout_text,
        stderr: stderr_text.trim().to_string(),
    })
}

/// `hooks._hook_reason`: stderr when it has anything, else stdout, trimmed, at most 1000 characters.
fn hook_reason(outcome: &ShellOutcome) -> Option<String> {
    let reason = if !outcome.stderr.is_empty() {
        outcome.stderr.as_str()
    } else {
        outcome.stdout.trim()
    };
    (!reason.is_empty()).then(|| reason.chars().take(REASON_LIMIT).collect())
}

/// Run one hook with the event body on stdin and temporary files for the three streams.
fn run_one(spec: &HookSpec, body: &[u8], cwd: &Path) -> Result<Outcome, HookError> {
    let outcome = run_shell_json(&spec.command, body, spec.timeout_s, cwd)?;
    let reason = if outcome.code != 0 { hook_reason(&outcome) } else { None };
    Ok(Outcome {
        code: outcome.code,
        reason,
    })
}

/// `shell=True`: `cmd /C` on Windows, `sh -c` elsewhere.
fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(command);
        // `selfcheck`'s console-window rule reads the 20 lines after `Command::new`; the hook command must not flash
        // a console over the application either.
        freehand_core::win::hide_console(&mut cmd);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd
    }
}

/// A named temporary file that deletes itself on drop.
struct TempFile {
    path: PathBuf,
    file: File,
}

impl TempFile {
    fn new() -> Result<Self, HookError> {
        let n = NEXT_TEMP.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("freehand-hook-{}-{n}.tmp", std::process::id()));
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
        Ok(Self { path, file })
    }

    fn write_all(&mut self, body: &[u8]) -> Result<(), HookError> {
        self.file.write_all(body)?;
        Ok(())
    }

    fn rewind(&mut self) -> Result<(), HookError> {
        self.file.seek(SeekFrom::Start(0))?;
        Ok(())
    }

    /// Read at most `REASON_READ_LIMIT` bytes from the start, decoded like Python's `"replace"`.
    fn read_text(&self) -> String {
        let Ok(mut file) = File::open(&self.path) else {
            return String::new();
        };
        let mut buffer = Vec::new();
        let _ = std::io::Read::by_ref(&mut file)
            .take(REASON_READ_LIMIT)
            .read_to_end(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(dir: &Path, hooks: Value) -> PathBuf {
        let path = dir.join("config.json");
        std::fs::write(&path, serde_json::to_vec(&json!({ "hooks": hooks })).unwrap()).unwrap();
        path
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "freehand-hooks-{tag}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn configured_accepts_a_string_an_object_and_a_list() {
        let dir = temp_dir("configured");
        let path = settings(
            &dir,
            json!({
                "pre_bash": "echo one",
                "post_bash": {"command": " echo two ", "timeout_s": 0.1},
                "post_turn": [{"command": "echo three", "timeout_s": 500}, {"nope": 1}],
            }),
        );
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        assert_eq!(
            hooks.configured("pre_bash"),
            vec![HookSpec {
                command: "echo one".into(),
                timeout_s: 15.0
            }]
        );
        assert_eq!(
            hooks.configured("post_bash"),
            vec![HookSpec {
                command: "echo two".into(),
                timeout_s: 1.0
            }]
        );
        assert_eq!(
            hooks.configured("post_turn"),
            vec![HookSpec {
                command: "echo three".into(),
                timeout_s: 120.0
            }]
        );
        assert!(hooks.configured("on_session_start").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_blocking_hook_refuses_with_its_stderr_and_stops_the_chain() {
        let dir = temp_dir("pre");
        let path = settings(&dir, json!({ "pre_bash": ["echo no 1>&2 & exit /b 3", "echo second"] }));
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        assert_eq!(hooks.pre_bash("rm -rf /").as_deref(), Some("no"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn an_observational_hook_cannot_refuse_and_still_runs() {
        let dir = temp_dir("post");
        let marker = dir.join("seen.txt");
        let command = "type nul > seen.txt & exit /b 3".to_string();
        let path = settings(&dir, json!({ "post_bash": [command] }));
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        hooks.post_bash("echo hi", 7, 0.25);
        assert!(marker.is_file(), "the observation ran even though it exits 3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_large_event_does_not_block_a_hook_that_never_reads_stdin() {
        let dir = temp_dir("large");
        let path = settings(&dir, json!({ "pre_bash": [{"command": "exit /b 0", "timeout_s": 5}] }));
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        let started = std::time::Instant::now();
        assert_eq!(hooks.pre_bash(&"x".repeat(1_000_000)), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_background_process_does_not_keep_a_hook_waiting() {
        let dir = temp_dir("background");
        let path = settings(
            &dir,
            json!({ "pre_bash": [{"command": "start /b ping -n 6 127.0.0.1 >nul & exit /b 0", "timeout_s": 6}] }),
        );
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        let started = std::time::Instant::now();
        assert_eq!(hooks.pre_bash("echo hi"), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_timeout_is_the_source_text_for_a_blocking_hook() {
        let dir = temp_dir("timeout");
        let path = settings(
            &dir,
            json!({
                "pre_bash": {"command": "ping -n 6 127.0.0.1 >nul", "timeout_s": 1}
            }),
        );
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        assert_eq!(hooks.pre_bash("x").as_deref(), Some("hook timed out after 1s"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_line_spec_parses_strings_objects_and_falls_back_to_footer_command() {
        assert_eq!(
            status_line_spec(&json!("  echo hi  ")),
            Some(StatusLineSpec {
                command: "echo hi".into(),
                timeout_s: DEFAULT_FOOTER_TIMEOUT_S,
                refresh_s: None,
            })
        );
        assert_eq!(
            status_line_spec(&json!({"command": "python3 line.py", "timeout_s": 2.5, "refresh_s": 30})),
            Some(StatusLineSpec {
                command: "python3 line.py".into(),
                timeout_s: 2.5,
                refresh_s: Some(30.0),
            })
        );
        assert_eq!(status_line_spec(&json!({"command": "   "})), None);
        assert_eq!(
            status_line_spec(&json!({"command": "echo ok", "timeout_s": "bad", "refresh_s": -5})),
            Some(StatusLineSpec {
                command: "echo ok".into(),
                timeout_s: DEFAULT_FOOTER_TIMEOUT_S,
                refresh_s: None,
            })
        );
        // The boolean status_line of a session's own config is not a command.
        assert_eq!(status_line_spec(&json!(true)), None);
        let settings = json!({"status_line": null, "footer_command": {"command": "echo legacy", "timeout_s": 1.0}});
        assert_eq!(
            status_line_spec_from_settings(&settings),
            Some(StatusLineSpec {
                command: "echo legacy".into(),
                timeout_s: 1.0,
                refresh_s: None,
            })
        );
        // timeout clamps between 0.1 and 120 seconds.
        assert_eq!(
            status_line_spec(&json!({"command": "x", "timeout_s": 0}))
                .unwrap()
                .timeout_s,
            0.1
        );
        assert_eq!(
            status_line_spec(&json!({"command": "x", "timeout_s": 500}))
                .unwrap()
                .timeout_s,
            120.0
        );
    }

    #[test]
    fn periodic_status_refresh_has_a_one_second_floor() {
        for (raw, expected) in [(0.001, Some(1.0)), (0.0, None), (-1.0, None), (2.5, Some(2.5))] {
            for key in ["footer_command", "status_line"] {
                let settings = json!({ key: {"command": "echo ok", "refresh_s": raw} });
                assert_eq!(
                    status_line_spec_from_settings(&settings).unwrap().refresh_s,
                    expected,
                    "{key} with refresh_s={raw}"
                );
            }
        }
    }

    #[test]
    fn status_line_settings_do_not_change_existing_hook_timeouts() {
        let dir = temp_dir("hook-timeouts");
        let path = dir.join("config.json");
        let timeouts: Vec<Value> = [json!(0), json!(-5), json!(0.2), json!(10), json!(300), json!("invalid")]
            .into_iter()
            .map(|t| json!({"command": "echo ok", "timeout_s": t}))
            .collect();
        std::fs::write(
            &path,
            serde_json::to_vec(&json!({"hooks": {"post_turn": timeouts}})).unwrap(),
        )
        .unwrap();
        let hooks = Hooks {
            settings_path: path,
            session: "sid".into(),
            cwd: dir.clone(),
        };
        let got: Vec<f64> = hooks
            .configured("post_turn")
            .into_iter()
            .map(|spec| spec.timeout_s)
            .collect();
        assert_eq!(got, vec![1.0, 1.0, 1.0, 10.0, 120.0, 15.0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn status_line_takes_the_first_line_and_clears_on_error_timeout_or_empty() {
        let dir = temp_dir("status-run");
        let script = dir.join("line.cmd");
        let state = dir.join("state.txt");
        std::fs::write(
            &script,
            "@echo off\r\nset /p data=\r\necho got %data%\r\necho ignored-second-line\r\n",
        )
        .unwrap();
        let spec = StatusLineSpec {
            command: script.display().to_string(),
            timeout_s: 5.0,
            refresh_s: None,
        };
        let mut payload = Map::new();
        payload.insert("model".into(), json!("gpt-6.1-sol"));
        let line = run_status_line_command(&spec, &payload, &dir).expect("exit 0 prints a line");
        assert!(line.starts_with("got {"), "payload reached stdin: {line}");
        assert!(line.contains("\"model\":\"gpt-6.1-sol\""), "payload JSON: {line}");
        assert!(!line.contains("ignored-second-line"));

        // Non-zero exit shows nothing.
        std::fs::write(&script, "@echo off\r\necho ignored error output\r\nexit /b 2\r\n").unwrap();
        assert_eq!(run_status_line_command(&spec, &payload, &dir), None);

        // Empty output shows nothing.
        std::fs::write(&script, "@echo off\r\necho.\r\n").unwrap();
        assert_eq!(run_status_line_command(&spec, &payload, &dir), None);

        // A timeout shows nothing.
        let slow = StatusLineSpec {
            command: "ping -n 6 127.0.0.1 >nul".into(),
            timeout_s: 0.2,
            refresh_s: None,
        };
        let started = Instant::now();
        assert_eq!(run_status_line_command(&slow, &payload, &dir), None);
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = state;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn status_line_manager_runs_asynchronously_and_clears_on_failure() {
        let dir = temp_dir("status-manager");
        let script = dir.join("line.cmd");
        std::fs::write(&script, "@echo off\r\necho m=gpt tok=12\r\n").unwrap();
        let settings_path = dir.join("config.json");
        let config = json!({
            "status_line": {"command": script.display().to_string(), "timeout_s": 5.0}
        });
        std::fs::write(&settings_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let updates = Arc::new(AtomicU64::new(0));
        let updates_cb = Arc::clone(&updates);
        let manager = StatusLineCommand::new(
            settings_path.clone(),
            dir.clone(),
            Box::new(|| {
                let mut map = Map::new();
                map.insert("model".into(), json!("gpt"));
                map
            }),
            Box::new(move || {
                updates_cb.fetch_add(1, Ordering::SeqCst);
            }),
            Box::new(|| true),
        );
        let started = Instant::now();
        manager.trigger();
        assert!(started.elapsed() < Duration::from_millis(500), "trigger never blocks");
        let deadline = Instant::now() + Duration::from_secs(5);
        while manager.line().as_deref() != Some("m=gpt tok=12") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(manager.line().as_deref(), Some("m=gpt tok=12"));
        assert!(updates.load(Ordering::SeqCst) >= 1);

        // A failing command clears the line.
        std::fs::write(&script, "@echo off\r\nexit /b 1\r\n").unwrap();
        manager.trigger();
        let deadline = Instant::now() + Duration::from_secs(5);
        while manager.line().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(manager.line(), None);
        manager.close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
