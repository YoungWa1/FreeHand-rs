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
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::bash::kill_tree;

/// `hooks.DEFAULT_TIMEOUT_S`.
pub const DEFAULT_TIMEOUT_S: f64 = 15.0;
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
    let parsed = match raw {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    match parsed {
        Some(seconds) if seconds.is_finite() => seconds.clamp(1.0, MAX_TIMEOUT_S),
        _ => DEFAULT_TIMEOUT_S,
    }
}

struct Outcome {
    code: i64,
    reason: Option<String>,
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

/// Run one hook with the event body on stdin and temporary files for the three streams.
fn run_one(spec: &HookSpec, body: &[u8], cwd: &Path) -> Result<Outcome, HookError> {
    let mut stdin = TempFile::new()?;
    stdin.write_all(body)?;
    stdin.rewind()?;
    let stdout = TempFile::new()?;
    let stderr = TempFile::new()?;

    let mut command = shell_command(&spec.command);
    command
        .stdin(Stdio::from(stdin.file.try_clone()?))
        .stdout(Stdio::from(stdout.file.try_clone()?))
        .stderr(Stdio::from(stderr.file.try_clone()?));
    if cwd.is_dir() {
        command.current_dir(cwd);
    }
    freehand_core::win::hide_console(&mut command);
    let mut child = command.spawn()?;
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
        if started.elapsed() >= Duration::from_secs_f64(spec.timeout_s) {
            kill_tree(child.id());
            let _ = child.wait();
            return Err(HookError::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let code = status.code().map(i64::from).unwrap_or(-1);
    let stdout_text = stdout.read_text();
    let stderr_text = stderr.read_text();
    let reason = if code != 0 {
        let first = if !stderr_text.trim().is_empty() {
            stderr_text.trim()
        } else {
            stdout_text.trim()
        };
        (!first.is_empty()).then(|| first.chars().take(REASON_LIMIT).collect())
    } else {
        None
    };
    Ok(Outcome { code, reason })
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
}
