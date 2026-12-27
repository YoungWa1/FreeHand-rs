//! How much of a plan is left, for the services that can say.
//!
//! Ported one-to-one from `src/freehand/limits.py` (FreeHand 0.1.3, 190 lines). One reader per service, keyed by the
//! row ID of `Hub.credentials()`; a reader returns the same shape whatever is behind it, so the page draws every
//! service the same way and a new one is added here only:
//!
//! ```json
//! {"state": "ok", "plan": "plus", "source": "Codex CLI",
//!  "windows": [{"id": "primary", "minutes": 300, "used_percent": 4.0, "resets_at": 1796487151.0}]}
//! ```
//!
//! or a state that says why there is nothing: `"missing"` (the program that knows is not installed), `"signed_out"`
//! or `"error"`, each with a `detail` the page can show. **Nothing is estimated**: a service without a reader has no
//! row.
//!
//! ChatGPT: the sign-in's own token cannot read the plan's limits, but the Codex CLI can, through its app server
//! (`account/rateLimits/read`). So that is asked, when it is installed and signed in; its numbers are those of the
//! account Codex is signed in to.
//!
//! # Test seams and honest degradation
//!
//! These functions touch the machine (PATH, `codex app-server`, `npm`), so the branch decision is separated from the
//! side effect: [`chatgpt_with`] takes the probe results and the RPC runner, [`install_codex_with`] takes the npm
//! process result, and [`read_with`] takes the clock and the reader. The tests drive every branch — including the
//! "no codex on this computer" one — without installing anything or reaching a network. The ordinary entry points
//! ([`read`], [`chatgpt`], [`install`]) are the same code with the real probes filled in; when this machine has no
//! `codex`, they return the upstream `missing` shape rather than a made-up success.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use crate::workbench::which_path;

/// `CODEX_TIMEOUT_S` (`limits.CODEX_TIMEOUT_S`): the watchdog over one whole app-server session.
pub const CODEX_TIMEOUT_S: u64 = 15;
/// `INSTALL_TIMEOUT_S` (`limits.INSTALL_TIMEOUT_S`): how long the npm install may take.
pub const INSTALL_TIMEOUT_S: u64 = 300;
/// `CACHE_S` (`limits.INSTALL_TIMEOUT_S`): the page may be opened often; the service is asked at most this often.
pub const CACHE_S: f64 = 60.0;
/// `CODEX_INSTALL` (`limits.INSTALL_TIMEOUT_S`): the fixed command the page shows; nothing the page sends becomes part of it.
pub const CODEX_INSTALL: &str = "npm install -g @openai/codex";
/// `CODEX_LOGIN` (`limits.INSTALL_TIMEOUT_S`).
pub const CODEX_LOGIN: &str = "codex login";
/// `auth.USAGE_URL`, the page's "Manage usage" link.
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
/// The one service a reader exists for (`limits.INSTALL_TIMEOUT_S`).
pub const READER_SERVICES: &[&str] = &["chatgpt"];
/// The one service an installer exists for (`limits.INSTALL_TIMEOUT_S`).
pub const INSTALLER_SERVICES: &[&str] = &["chatgpt"];

type Cache = Mutex<BTreeMap<String, (f64, Value)>>;

/// `_cache` + `_lock` (`limits._cache`): a timestamp and the value returned last, per service.
fn cache() -> &'static Cache {
    static CACHE: Mutex<BTreeMap<String, (f64, Value)>> = Mutex::new(BTreeMap::new());
    &CACHE
}

/// `limits._cache.clear()`: a test hook, and the way a caller that knows better than the 60s window starts over.
pub fn clear_cache() {
    cache().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
}

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

// ----------------------------------------------------------------------------------------------------------------------
// Finding the programs (`limits.find_codex`)

/// `os.access(path, os.X_OK)`: on Unix the executable bit, on Windows any regular file (`os.access` checks only the
/// extension there).
fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && path
                .metadata()
                .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The person's home (`Path.home()`), not `$FREEHAND_HOME`.
fn user_home() -> Option<PathBuf> {
    // On Windows USERPROFILE is the native home; HOME may hold an MSYS-style path (X E17).
    let names: &[&str] = if cfg!(windows) {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME", "USERPROFILE"]
    };
    names.iter().find_map(|name| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    })
}

/// `os.path.realpath` for a program `which` found: symlinked launchers (`/usr/local/bin/node` -> the versioned
/// binary) must contribute the directory the real program sits in.
fn py_realpath(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `_program` (`limits._program`, 0.2.0): the file npm installs for a command — a `.cmd` on Windows (the file
/// without a suffix beside it is a shell script that Windows cannot start).
fn program(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.cmd")
    } else {
        name.to_string()
    }
}

/// `find_codex` (`limits.find_codex`): `PATH`, then the directory `node` lives in (npm's global programs, which a
/// desktop-launched server's short `PATH` misses), then `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin` —
/// or `%APPDATA%/npm` on Windows, where npm installs its `.cmd` shims.
pub fn find_codex() -> Option<PathBuf> {
    if let Some(found) = which_path("codex") {
        return Some(found);
    }
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let appdata = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| user_home().map(|home| home.join("AppData").join("Roaming")))
            .unwrap_or_default();
        places.push(appdata.join("npm"));
    } else {
        if let Some(home) = user_home() {
            places.push(home.join(".local").join("bin"));
        }
        places.push(PathBuf::from("/opt/homebrew/bin"));
        places.push(PathBuf::from("/usr/local/bin"));
    }
    if let Some(node) = which_path("node") {
        if let Some(parent) = py_realpath(&node).parent() {
            places.insert(0, parent.to_path_buf());
        }
    }
    for place in places {
        let candidate = place.join(program("codex"));
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// `find_npm` (`limits.find_npm`): `PATH`, then `npm` beside the real `node`.
pub fn find_npm() -> Option<PathBuf> {
    if let Some(found) = which_path("npm") {
        return Some(found);
    }
    let node = which_path("node")?;
    let beside = py_realpath(&node).parent()?.join(program("npm"));
    is_executable(&beside).then_some(beside)
}

// ----------------------------------------------------------------------------------------------------------------------
// Installing Codex (`limits.find_npm`)

/// What one npm run produced, for the test seam: the real path fills it from the child process.
#[derive(Debug, Clone, Default)]
pub struct InstallRun {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// One installer outcome (`limits.install_codex`): a finished run, or the 5-minute watchdog firing.
#[derive(Debug, Clone)]
pub enum InstallOutcome {
    Done(InstallRun),
    TimedOut,
}

impl InstallRun {
    /// `(done.stderr or done.stdout or "").strip()`: npm writes notices to stderr, so that wins when non-empty.
    fn output(&self) -> &str {
        let preferred = if self.stderr.is_empty() {
            &self.stdout
        } else {
            &self.stderr
        };
        preferred.trim()
    }

    /// `"\n".join(...splitlines()[-6:])[:600]` (`limits.install_codex`).
    fn tail(&self) -> String {
        let lines = py_splitlines(self.output());
        let start = lines.len().saturating_sub(6);
        let tail = lines[start..].join("\n");
        tail.chars().take(600).collect()
    }
}

/// `install_codex` (`limits.install_codex`): the fixed argv, because nothing the page sends may become part of it.
pub fn install_codex() -> Value {
    let Some(npm) = find_npm() else {
        return json!({"ok": false, "detail": "npm was not found. Install Node.js first, then try again."});
    };
    install_codex_with(Some(&npm), &mut run_npm_install)
}

/// [`install_codex`] with the probe and the process replaced, so the failure branches are testable without npm.
pub fn install_codex_with(
    npm: Option<&Path>,
    run: &mut dyn FnMut(&Path, &[&str]) -> Result<InstallOutcome, String>,
) -> Value {
    let Some(npm) = npm else {
        return json!({"ok": false, "detail": "npm was not found. Install Node.js first, then try again."});
    };
    // `CODEX_INSTALL.split()[1:]`: `["install", "-g", "@openai/codex"]`.
    let arguments: Vec<&str> = CODEX_INSTALL.split_whitespace().skip(1).collect();
    let done = match run(npm, &arguments) {
        Ok(InstallOutcome::Done(done)) => done,
        Ok(InstallOutcome::TimedOut) => {
            return json!({"ok": false, "detail": "The installation did not finish in time."});
        }
        // `except OSError as exc: str(exc)[:300]`
        Err(detail) => return json!({"ok": false, "detail": truncate_chars(&detail, 300)}),
    };
    let tail = done.tail();
    json!({"ok": done.code == 0 && find_codex().is_some(), "detail": tail})
}

/// The real npm run: `subprocess.run(..., timeout=300, stdin=DEVNULL)`.
fn run_npm_install(npm: &Path, arguments: &[&str]) -> Result<InstallOutcome, String> {
    let mut command = Command::new(npm);
    freehand_core::win::hide_console(&mut command);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // Both pipes are drained on their own threads: npm can write more than a pipe buffer before it exits, and a
    // `wait` that is not reading would deadlock.
    let stdout_reader = stdout.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let stderr_reader = stderr.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if start.elapsed() >= Duration::from_secs(INSTALL_TIMEOUT_S) {
                    // npm install can leave child processes (node scripts, postinstall shells): kill the tree.
                    freehand_agent::bash::kill_tree(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                freehand_agent::bash::kill_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        }
    };
    // `proc.kill(); proc.wait()` runs in every branch, including the timeout; the readers then see EOF.
    let _ = child.kill();
    let _ = child.wait();
    let collect = |reader: Option<std::thread::JoinHandle<Vec<u8>>>| {
        reader
            .and_then(|handle| handle.join().ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    };
    let stdout = collect(stdout_reader);
    let stderr = collect(stderr_reader);
    let Some(status) = status else {
        return Ok(InstallOutcome::TimedOut);
    };
    Ok(InstallOutcome::Done(InstallRun {
        code: status.code().unwrap_or(-1),
        stdout,
        stderr,
    }))
}

// ----------------------------------------------------------------------------------------------------------------------
// The Codex app server (`limits._rpc`)

/// One JSON object per line over the child's stdio; the reply to each call, in call order (`_rpc`, `limits._rpc`).
fn rpc(command: &[String], calls: &[(&str, Option<Value>)], timeout: Duration) -> Result<Vec<Value>, String> {
    let mut process = Command::new(&command[0]);
    freehand_core::win::hide_console(&mut process);
    let mut child = process
        .args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let (sender, receiver) = mpsc::channel::<Option<String>>();
    if let Some(stdout) = stdout {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) => {
                        let _ = sender.send(None);
                        break;
                    }
                    Ok(_) => {
                        if sender.send(Some(String::from_utf8_lossy(&line).into_owned())).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = sender.send(None);
                        break;
                    }
                }
            }
        });
    }
    let outcome = rpc_session(stdin, &receiver, calls, Instant::now() + timeout);
    // `finally: timer.cancel(); proc.kill(); proc.wait()`.
    let _ = child.kill();
    let _ = child.wait();
    outcome
}

/// The write/read half of [`rpc`], split out so the child is killed on every return path.
fn rpc_session(
    stdin: Option<std::process::ChildStdin>,
    receiver: &mpsc::Receiver<Option<String>>,
    calls: &[(&str, Option<Value>)],
    deadline: Instant,
) -> Result<Vec<Value>, String> {
    let Some(mut stdin) = stdin else {
        return Err("the app server closed before it answered".to_string());
    };
    let send = |stdin: &mut std::process::ChildStdin, value: &Value| -> Result<(), String> {
        let mut text = serde_json::to_string(value).unwrap_or_default();
        text.push('\n');
        stdin
            .write_all(text.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|error| error.to_string())
    };
    let reply = |want: i64| -> Result<Value, String> {
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err("the app server closed before it answered".to_string());
            }
            let remaining = deadline - now;
            let Ok(message) = receiver.recv_timeout(remaining) else {
                return Err("the app server closed before it answered".to_string());
            };
            let Some(line) = message else {
                return Err("the app server closed before it answered".to_string());
            };
            // `try: data = json.loads(line) except ValueError: continue` and non-dict lines are skipped.
            let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if data.get("id").and_then(Value::as_i64) == Some(want) {
                return Ok(Value::Object(data));
            }
        }
    };
    send(
        &mut stdin,
        &json!({"id": 0, "method": "initialize", "params": {"clientInfo": {
            "name": "freehand", "title": "Freehand", "version": freehand_core::PRODUCT_VERSION}}}),
    )?;
    reply(0)?;
    send(&mut stdin, &json!({"method": "initialized"}))?;
    let mut out = Vec::with_capacity(calls.len());
    for (index, (method, params)) in calls.iter().enumerate() {
        let id = index as i64 + 1;
        let mut request = Map::new();
        request.insert("id".into(), Value::from(id));
        request.insert("method".into(), Value::String((*method).to_string()));
        if let Some(params) = params {
            request.insert("params".into(), params.clone());
        }
        send(&mut stdin, &Value::Object(request))?;
        out.push(reply(id)?);
    }
    Ok(out)
}

// ----------------------------------------------------------------------------------------------------------------------
// The ChatGPT plan (`limits._codex_windows`)

/// `_codex_windows` (`limits._codex_windows`): only `primary`/`secondary` with a numeric `usedPercent`, clamped to
/// `[0, 100]`; `minutes`/`resets_at` are `null` unless positive.
pub fn codex_windows(snapshot: &Map<String, Value>) -> Vec<Value> {
    let mut windows = Vec::new();
    for key in ["primary", "secondary"] {
        let Some(Value::Object(window)) = snapshot.get(key) else {
            continue;
        };
        let Some(used) = window.get("usedPercent").and_then(py_number) else {
            continue;
        };
        let minutes = window
            .get("windowDurationMins")
            .and_then(py_number)
            .filter(|value| *value > 0.0)
            .map(|value| json!(value as i64))
            .unwrap_or(Value::Null);
        let resets_at = window
            .get("resetsAt")
            .and_then(py_number)
            .filter(|value| *value > 0.0)
            .map(|value| json!(value))
            .unwrap_or(Value::Null);
        windows.push(json!({
            "id": key,
            "used_percent": used.clamp(0.0, 100.0),
            "minutes": minutes,
            "resets_at": resets_at,
        }));
    }
    windows
}

/// `isinstance(value, (int, float))` for a JSON number. Python's `bool` is an `int`, so `true` counts; JSON booleans
/// never appear in this part of the response, but the original would accept them, so this does too.
fn py_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// The three fixed keys of every reply (`limits._rpc.reply`), in their insertion order.
fn chatgpt_base() -> Map<String, Value> {
    let mut base = Map::new();
    base.insert("source".into(), Value::String("Codex CLI".to_string()));
    base.insert("manage".into(), Value::String(USAGE_URL.to_string()));
    base.insert("service".into(), Value::String("ChatGPT plan".to_string()));
    base
}

/// `chatgpt` (`limits.chatgpt`): the ChatGPT plan's limits as the Codex CLI reports them.
pub fn chatgpt() -> Value {
    let codex = find_codex();
    let npm = find_npm();
    chatgpt_with(codex.as_deref(), npm.as_deref(), &mut |codex| {
        let command = vec![codex.to_string_lossy().into_owned(), "app-server".to_string()];
        let calls = [
            ("account/read", Some(json!({"refreshToken": true}))),
            ("account/rateLimits/read", None),
        ];
        rpc(&command, &calls, Duration::from_secs(CODEX_TIMEOUT_S))
    })
}

/// [`chatgpt`] with the probes and the RPC session replaced, so every branch is testable without a CLI.
pub fn chatgpt_with(
    codex: Option<&Path>,
    npm: Option<&Path>,
    rpc: &mut dyn FnMut(&Path) -> Result<Vec<Value>, String>,
) -> Value {
    let mut report = chatgpt_base();
    let Some(codex) = codex else {
        report.insert("state".into(), Value::String("missing".into()));
        report.insert("install".into(), Value::String(CODEX_INSTALL.into()));
        report.insert("login".into(), Value::String(CODEX_LOGIN.into()));
        report.insert("can_install".into(), Value::Bool(npm.is_some()));
        return Value::Object(report);
    };
    let replies = match rpc(codex) {
        Ok(replies) => replies,
        // `except (OSError, ValueError) as exc: detail = str(exc)[:200]`
        Err(detail) => {
            report.insert("state".into(), Value::String("error".into()));
            report.insert("detail".into(), Value::String(truncate_chars(&detail, 200)));
            return Value::Object(report);
        }
    };
    let limits = replies.get(1).cloned().unwrap_or_else(|| Value::Object(Map::new()));
    reply_limits(report, &limits)
}

/// The part of `chatgpt` that reads one `account/rateLimits/read` reply, separated for the table tests.
fn reply_limits(mut report: Map<String, Value>, limits: &Value) -> Value {
    let limits = limits.as_object().cloned().unwrap_or_default();
    if let Some(error) = limits.get("error") {
        let message = error
            .as_object()
            .and_then(|error| error.get("message"))
            .map(python_str)
            .unwrap_or_default();
        let lowered = message.to_lowercase();
        let signed_out = ["401", "unauthorized", "not logged in", "auth"]
            .iter()
            .any(|word| lowered.contains(word));
        report.insert(
            "state".into(),
            Value::String(if signed_out { "signed_out" } else { "error" }.to_string()),
        );
        report.insert("login".into(), Value::String(CODEX_LOGIN.into()));
        report.insert(
            "detail".into(),
            Value::String(truncate_chars(header_line(&message), 200)),
        );
        return Value::Object(report);
    }
    let result = limits.get("result").and_then(Value::as_object);
    let by_id = result
        .and_then(|result| result.get("rateLimitsByLimitId"))
        .and_then(Value::as_object)
        .and_then(|by_id| by_id.get("codex"))
        .and_then(Value::as_object);
    let snapshot = by_id
        .or_else(|| {
            result
                .and_then(|result| result.get("rateLimits"))
                .and_then(Value::as_object)
        })
        .cloned()
        .unwrap_or_default();
    let windows = codex_windows(&snapshot);
    if windows.is_empty() {
        report.insert("state".into(), Value::String("error".into()));
        report.insert(
            "detail".into(),
            Value::String("Codex returned no limits for this account.".into()),
        );
        return Value::Object(report);
    }
    report.insert("state".into(), Value::String("ok".into()));
    report.insert(
        "plan".into(),
        Value::String(snapshot.get("planType").map(python_str).unwrap_or_default()),
    );
    report.insert("windows".into(), Value::Array(windows));
    Value::Object(report)
}

// ----------------------------------------------------------------------------------------------------------------------
// The reader table and the cache (`limits.READERS`)

/// `READERS`/`INSTALLERS` (`limits.INSTALLERS`): one entry each, and a service without one has no row.
pub fn has_reader(service: &str) -> bool {
    READER_SERVICES.contains(&service)
}

/// `install` (`limits.install`): run the installer for *service*, then forget what was read before it was there.
pub fn install(service: &str) -> Value {
    install_with(service, &mut || match service {
        "chatgpt" => install_codex(),
        _ => unreachable!("install_with refuses services without an installer"),
    })
}

/// [`install`] with the installer replaced; the cache is cleared on every path, as upstream does.
pub fn install_with(service: &str, installer: &mut dyn FnMut() -> Value) -> Value {
    if !INSTALLER_SERVICES.contains(&service) {
        return json!({"ok": false, "detail": "Nothing to install for this service."});
    }
    let result = installer();
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(service);
    result
}

/// `read` (`limits.read`): the limits of one service, or `None` when nothing can report them. Cached for a
/// minute unless *fresh*.
pub fn read(service: &str, fresh: bool) -> Option<Value> {
    read_with(service, fresh, now_seconds(), &mut chatgpt)
}

/// [`read`] with the clock and the reader injected (`limits.read` keeps both inside the function; they are
/// parameters here so the 60-second window can be tested without sleeping and the network branches without a CLI).
#[doc(hidden)]
pub fn read_with(service: &str, fresh: bool, now: f64, reader: &mut dyn FnMut() -> Value) -> Option<Value> {
    if !has_reader(service) {
        return None;
    }
    {
        let cache = cache().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((at, value)) = cache.get(service) {
            if !fresh && now - at < CACHE_S {
                return Some(value.clone());
            }
        }
    }
    let mut value = reader();
    if let Value::Object(object) = &mut value {
        // `{**reader(), "checked": now}`: `checked` is written last.
        object.insert("checked".into(), json!(now));
    }
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(service.to_string(), (now, value.clone()));
    Some(value)
}

// ----------------------------------------------------------------------------------------------------------------------
// Python spelling helpers

/// `str(value)` for the scalars the Codex reply carries, after the source's `or ""`: a falsy value becomes `""`.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(false) => String::new(),
        Value::Bool(true) => "True".to_string(),
        Value::String(text) => text.clone(),
        // `str(0 or "")` is `""`, not `"0"`; only a non-zero number survives the truthiness test.
        Value::Number(number) if number.as_f64() == Some(0.0) => String::new(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// `message.splitlines()[0] if message else ""`.
fn header_line(message: &str) -> &str {
    if message.is_empty() {
        return "";
    }
    let bytes = message.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let character = message[index..].chars().next().unwrap_or('\u{0}');
        if py_is_line_break(character) {
            return &message[..index];
        }
        index += character.len_utf8();
    }
    message
}

/// `str.splitlines()`: `\n`, `\r`, `\r\n`, `\v`, `\f`, `\x1c`-`\x1e`, `\x85`, `\u2028`, `\u2029`.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        let character = text[index..].chars().next().unwrap_or('\u{0}');
        if py_is_line_break(character) {
            lines.push(&text[start..index]);
            let mut next = index + character.len_utf8();
            // `\r\n` is one break, not two.
            if character == '\r' && text[next..].starts_with('\n') {
                next += 1;
            }
            start = next;
            index = next;
            continue;
        }
        index += character.len_utf8();
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn py_is_line_break(character: char) -> bool {
    matches!(
        character,
        '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// Python's `text[:limit]` in code points, not bytes.
fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_matches_python() {
        assert_eq!(py_splitlines("a\nb\r\nc\rd"), vec!["a", "b", "c", "d"]);
        assert_eq!(py_splitlines("\n"), vec![""]);
        assert_eq!(py_splitlines(""), Vec::<&str>::new());
        assert_eq!(py_splitlines("one\n"), vec!["one"]);
        assert_eq!(header_line("first\r\nsecond"), "first");
        assert_eq!(header_line("only"), "only");
        assert_eq!(header_line(""), "");
    }

    #[test]
    fn truncation_counts_code_points() {
        assert_eq!(truncate_chars("中文abc", 2), "中文");
        assert_eq!(truncate_chars("abc", 200), "abc");
    }
}
