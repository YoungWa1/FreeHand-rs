//! Parent-process transport to the optional, out-of-process official Copilot SDK.
//!
//! One-to-one port of upstream `src/freehand/runtime/copilot.py` (v0.1.3, 200 lines). The Python adapter that does
//! the SDK work (`src/freehand/copilot_bridge.py`) is **not** ported: it is a frozen wire contract, documented in
//! [`wire`]. This module only starts it, speaks the protocol to it, and translates failures into [`CopilotError`].
//!
//! # Deliberate differences from the Python original
//!
//! * `available()` — Python falls back to `sys.executable` plus `importlib.util.find_spec("copilot")`; a Rust process
//!   has no `sys.executable` and ships no `freehand.copilot_bridge`, so the Rust rule (spec §7.2) is: the interpreter
//!   named by `FREEHAND_COPILOT_PYTHON` must exist **and** be able to run `-c "import copilot,
//!   freehand.copilot_bridge"` (5 s), with the answer cached once per process. There is no `python3` guess: that
//!   would produce a convincing-looking success that always fails later. `login` re-probes, because the user may have
//!   just installed the extra.
//! * `Bridge::identity` uses `(mtime_nanos, len)` and, on Unix, also `st_ino`; Windows has no stable inode that maps
//!   to Python's `st_ino`.
//! * `remember` ignores I/O errors instead of raising `OSError` (the signature in the spec is infallible). It writes
//!   compact JSON (`json.dump` in Python writes `{"authenticated": true, "login": ""}`), and the temporary suffix is
//!   `pid.sequence` rather than `pid.thread_ident`; the atomic rename and the "only two keys" rule are the same.
//! * `close()` kills the process tree through the system tools (`taskkill /T` on Windows, `kill -KILL -<pgid>` on Unix);
//!   the child is spawned as a process-group leader so the negative-pid kill reaches the Copilot CLI it started.
//!   finish the job; on Windows `Child::kill` is exactly `proc.kill()`.
//! * There is no `atexit` hook. `Bridge` closes in `Drop`, and [`invoke`] closes in every path, which covers the same
//!   lifetime; a process that leaks a `Bridge` past all callers still gets its child reaped by `Drop`.
//! * `int(message["status"])` failures in Python raise `ValueError`; here they fall back to `400`, because every
//!   transport failure this crate reports is a [`CopilotError`].
//! * `str()` of a non-string JSON error payload matches Python for strings/numbers/booleans/null; arrays and objects
//!   are rendered as JSON instead of Python's `repr` (they are never produced by the frozen adapter, which always
//!   sends a string).
//! * JSON spelling differs: `serde_json` writes compact, raw-UTF-8 JSON while Python's `json.dumps` uses `", "`/`": "`
//!   separators and `ensure_ascii=True`. The frozen contract is the decoded JSON value, not its whitespace: the
//!   adapter parses with `json.loads`, so both spellings are the same request.
//!
//! Everything else — environment scrubbing list, argv, stdio, the two fixed read-thread errors, the writer thread,
//! `min(remaining, 100 ms)` polling with `check` before the timeout test, the `call` deadline reset, the default
//! `status` of 400, the idle timer after a result, and "any error closes the child" — follows the original line by
//! line.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::py::truthy;
use crate::win;

/// `60`: a successful response buys the child this long before it is killed.
pub const IDLE_SECONDS: u64 = 60;

/// The exact sentence every "Copilot is not installed here" path prints.
pub const INSTALL: &str =
    "Install Copilot support with Python 3.11+: uv tool install --python 3.12 \"freehand-ai[copilot]\".";

/// The only interpreter the Rust side will use; there is no `sys.executable` fallback.
pub const ENV_PYTHON: &str = "FREEHAND_COPILOT_PYTHON";

/// Time budget for the `import` probe of `available()`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// What the interpreter must be able to import for `available()` to be true.
pub const PROBE_CODE: &str = "import copilot, freehand.copilot_bridge";

/// Name of the display-metadata file below the FreeHand home directory.
pub const STATUS_FILE: &str = "copilot-status.json";

/// Fixed transport error messages (upstream `runtime/copilot.py`).
const INVALID_RESPONSE: &str = "The Copilot adapter sent an invalid response.";
const ADAPTER_STOPPED: &str = "The Copilot adapter stopped. Check its installation. ";
const WRITE_FAILED: &str = "Could not send the request to the Copilot adapter.";
const TIMEOUT: &str = "Copilot timed out; retry or check your connection.";
const START_FAILED: &str = "Could not start the Copilot SDK adapter. ";

/// A Copilot transport failure. `status` becomes the HTTP status at the server boundary; the default is 400.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopilotError {
    pub message: String,
    pub status: u16,
}

impl CopilotError {
    /// Create an error with Python's default status (`400`).
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: 400,
        }
    }

    /// Create an error with an explicit status, matching `CopilotError(message, status)`.
    pub fn with_status(message: impl Into<String>, status: u16) -> Self {
        Self {
            message: message.into(),
            status,
        }
    }
}

impl std::fmt::Display for CopilotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CopilotError {}

/// Wire protocol of the unported `freehand.copilot_bridge` adapter, frozen by v0.1.3.
///
/// The adapter is an external Python process. Rust never imports it, so the contract is spelled out here as constants
/// and a classifier so that changes to either side are visible in one place.
///
/// **Requests** are one JSON object per line on stdin:
/// `{"operation": "login"|"logout"|"status"|"models"|"call", ...}`. `call` adds
/// `{"model": str, "prompt": str, "items": [item...], "tools": [{"name","description","parameters"}...],
/// "effort": str|null}`. **Responses** are one JSON object per line on stdout: `{"result": <obj>}` or
/// `{"error": str, "status": int}`. During `call`, stream events are `{"event": str, "data": {...}}` without
/// `result`/`error` (the parent forwards them through `notify`); during `login` the device code arrives as
/// `{"login": {"url": str, "code": str}}`. A `call` result may carry `_provider_context_window` and
/// `_provider_context_tokens` (0.1.6, positive integers: the active prompt window and imported context size reported
/// by the runtime). Everything else the adapter prints goes to stderr or `/dev/null`.
pub mod wire {
    use serde_json::{Map, Value};

    pub const OPERATION: &str = "operation";
    pub const LOGIN: &str = "login";
    pub const LOGOUT: &str = "logout";
    pub const STATUS: &str = "status";
    pub const MODELS: &str = "models";
    pub const CALL: &str = "call";

    /// The five operations the adapter accepts; anything else is `ERROR_UNKNOWN_OPERATION`.
    pub const OPERATIONS: [&str; 5] = [LOGIN, LOGOUT, STATUS, MODELS, CALL];

    pub const MODEL: &str = "model";
    pub const PROMPT: &str = "prompt";
    pub const ITEMS: &str = "items";
    pub const TOOLS: &str = "tools";
    pub const EFFORT: &str = "effort";
    pub const NAME: &str = "name";
    pub const DESCRIPTION: &str = "description";
    pub const PARAMETERS: &str = "parameters";

    pub const RESULT: &str = "result";
    pub const ERROR: &str = "error";
    pub const STATUS_CODE: &str = "status";
    pub const EVENT: &str = "event";
    pub const DATA: &str = "data";
    pub const LOGIN_EVENT: &str = "login";
    pub const URL: &str = "url";
    pub const CODE: &str = "code";
    pub const AUTHENTICATED: &str = "authenticated";
    pub const SLUG: &str = "slug";

    /// Adapter-side fixed errors that cross the wire. The adapter never forwards SDK text/URLs/headers.
    pub const ERROR_NOT_SIGNED_IN: &str = "Not signed in with GitHub Copilot. Run `freehand login copilot`.";
    pub const ERROR_UNKNOWN_OPERATION: &str = "Unknown Copilot adapter operation.";
    pub const ERROR_SDK_FAILURE: &str = "The Copilot SDK could not complete this operation. Check its runtime \
        installation, sign-in, model access and network; see docs/copilot.md.";
    pub const ERROR_INVALID_IMAGE: &str = "Copilot image inputs must be inline data URLs, not remote URLs or paths.";
    pub const ERROR_UNSUPPORTED_CONTENT: &str = "Unsupported Copilot message content; use text or inline images.";
    pub const ERROR_UNSUPPORTED_ROLE: &str = "Unsupported Copilot transcript role; expected user, assistant or tool.";
    pub const ERROR_POLICY: &str = "This Copilot connection has managed settings or unresolved policy. \
        Freehand's external tool loop cannot enforce those controls; use an approved Copilot client instead.";
    pub const ERROR_NO_RESPONSE: &str = "Copilot ended the request without an assistant response.";
    pub const ERROR_DEVICE_URL: &str = "Copilot returned an unexpected GitHub verification address.";
    pub const ERROR_LOGIN_FAILED: &str = "GitHub authorization failed or expired. Run `freehand login copilot` again.";
    pub const ERROR_LOGIN_DECISION: &str = "Copilot login requires an account or secure-storage decision. Check your \
        system keychain, or use a supported environment token; see docs/copilot.md.";
    pub const ERROR_REQUEST: &str = "Copilot could not complete the request. Check the selected model, subscription, \
        organization policies and network.";

    /// One decoded protocol message. The parent's request loop only needs these four shapes.
    #[derive(Debug, Clone, PartialEq)]
    pub enum Message<'a> {
        Result(&'a Value),
        Error {
            message: String,
            status: u16,
        },
        Event {
            event: &'a str,
            data: Option<&'a Value>,
        },
        Login(&'a Value),
        /// A JSON object that is none of the above; still forwarded to `notify` like any non-terminal message.
        Other,
    }

    /// Classify one decoded stdout line. `error` wins over `result`, exactly as the parent checks them.
    pub fn classify(value: &Value) -> Message<'_> {
        let Some(object) = value.as_object() else {
            return Message::Other;
        };
        if let Some(error) = object.get(ERROR) {
            return Message::Error {
                message: super::python_str(error),
                status: super::status_code(object.get(STATUS_CODE)),
            };
        }
        if let Some(result) = object.get(RESULT) {
            return Message::Result(result);
        }
        if let Some(event) = object.get(EVENT).and_then(Value::as_str) {
            return Message::Event {
                event,
                data: object.get(DATA),
            };
        }
        if let Some(login) = object.get(LOGIN_EVENT) {
            return Message::Login(login);
        }
        Message::Other
    }

    /// Build the request line for `operation` with `data` merged after it, matching `json.dumps({"operation": o,
    /// **data}) + "\n"`. A `data` key named `operation` overrides the value but keeps the first position, just like a
    /// Python dict.
    pub fn request_line(operation: &str, data: Option<&Map<String, Value>>) -> String {
        let mut object = Map::new();
        object.insert(OPERATION.to_string(), Value::String(operation.to_string()));
        if let Some(data) = data {
            for (key, value) in data {
                object.insert(key.clone(), value.clone());
            }
        }
        let mut line = serde_json::to_string(&Value::Object(object)).unwrap_or_else(|_| "{}".to_string());
        line.push('\n');
        line
    }
}

/// Python `str()` for the JSON values the adapter can put in an error payload.
fn python_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `int(message.get("status") or 400)` with Python's truthiness; an unconvertible value is 400 here (the original
/// raises `ValueError`, which the spec's `Result<_, CopilotError>` surface cannot express).
fn status_code(value: Option<&Value>) -> u16 {
    let Some(value) = value.filter(|value| truthy(value)) else {
        return 400;
    };
    let parsed = match value {
        Value::Number(_) => crate::jsonnum::as_f64(value).map(|float| float.trunc() as i64),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Bool(boolean) => Some(i64::from(*boolean)),
        _ => None,
    };
    match parsed {
        Some(number) if (0..=i64::from(u16::MAX)).contains(&number) => number as u16,
        _ => 400,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Authentication metadata (`cached_status` / `remember` / `ready`)
// ---------------------------------------------------------------------------------------------------------------------

/// Read `$FREEHAND_HOME/copilot-status.json`; anything other than a JSON object (or any I/O error) is `{}`.
///
/// Through [`crate::fsutil::read_text`] (`copilot.cached_status` → `osutil.read_text`, 0.2.0): a read that a Windows
/// replacement window refuses for a moment is retried rather than read as "no saved sign-in".
pub fn cached_status(home: &Path) -> Map<String, Value> {
    let Ok(text) = crate::fsutil::read_text(&home.join(STATUS_FILE)) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Write only display metadata — `authenticated` and `login` — replacing the file atomically.
///
/// Credentials stay in the official runtime's credential store, so no token can ever land here. The temporary file
/// is removed on every path, as in the original's `finally`.
pub fn remember(home: &Path, status: &Map<String, Value>) {
    let authenticated = status.get("authenticated").map(truthy).unwrap_or(false);
    let login = match status.get("login") {
        Some(value) if truthy(value) => python_str(value),
        _ => String::new(),
    };
    let mut data = Map::new();
    data.insert("authenticated".to_string(), Value::Bool(authenticated));
    data.insert("login".to_string(), Value::String(login));
    let text = serde_json::to_string(&Value::Object(data)).unwrap_or_else(|_| "{}".to_string());

    let path = home.join(STATUS_FILE);
    let _ = std::fs::create_dir_all(home);
    // The workspace atomic writer (X A12): unique temp name, fsync, rename, with no window where the file is absent.
    let _ = crate::fsutil::write_atomic_unique(&path, text.as_bytes());
}

/// `available() and (cached authenticated or a GitHub token in the environment)`.
pub fn ready(home: &Path) -> bool {
    let metadata = cached_status(home);
    let authenticated = metadata.get("authenticated").map(truthy).unwrap_or(false);
    let token = ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .any(|key| std::env::var_os(key).map(|value| !value.is_empty()).unwrap_or(false));
    available() && (authenticated || token)
}

// ---------------------------------------------------------------------------------------------------------------------
// Interpreter discovery and the real `available()` probe (spec §7.2)
// ---------------------------------------------------------------------------------------------------------------------

static AVAILABLE_CACHE: Mutex<Option<bool>> = Mutex::new(None);

/// The interpreter named by `FREEHAND_COPILOT_PYTHON`, if the variable is set and non-empty.
fn env_interpreter() -> Option<String> {
    std::env::var(ENV_PYTHON).ok().filter(|value| !value.is_empty())
}

/// Resolve the interpreter to an existing file: an explicit path must exist; a bare program name is looked up on
/// `PATH` (with `PATHEXT` on Windows). No version check: the import probe is the honest test.
fn resolve_interpreter(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.components().count() > 1 || path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    find_on_path(name)
}

#[cfg(windows)]
fn find_on_path(name: &str) -> Option<PathBuf> {
    let mut candidates: Vec<String> = Vec::new();
    if Path::new(name).extension().is_none() {
        let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        for extension in extensions.split(';').filter(|extension| !extension.is_empty()) {
            candidates.push(format!("{name}{extension}"));
        }
    }
    candidates.push(name.to_string());
    for directory in std::env::split_paths(&std::env::var_os("PATH")?) {
        for candidate in &candidates {
            let path = directory.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn find_on_path(name: &str) -> Option<PathBuf> {
    for directory in std::env::split_paths(&std::env::var_os("PATH")?) {
        let path = directory.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Unconditionally probe the configured interpreter: does it run `import copilot, freehand.copilot_bridge`?
///
/// This is the honest test the spec requires. It never returns true because a wheel was installed somewhere; it
/// returns true only when the exact interpreter this process would spawn can import both modules right now.
/// The native Rust Copilot adapter (`freehand-copilot-bridge`, built by `cargo build -p freehand-extras`): an
/// optional `FREEHAND_COPILOT_BIN` override, else a binary beside this executable or in one of its ancestor
/// directories (cargo keeps binaries in `target/<profile>/` and test executables under
/// `target/<profile>/build/<crate>/<hash>/out/`).
pub fn bridge_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("FREEHAND_COPILOT_BIN") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let mut dir = exe.parent().map(Path::to_path_buf);
    while let Some(current) = dir {
        for name in ["freehand-copilot-bridge.exe", "freehand-copilot-bridge"] {
            let candidate = current.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    None
}

/// Run `<program> -c <PROBE_CODE>`: an adapter or interpreter is available when this exits 0.
fn probe_program(program: &Path) -> bool {
    let mut command = win::command(program);
    command
        .args(["-c", PROBE_CODE])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    wait_timeout(&mut child, PROBE_TIMEOUT)
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn probe_available() -> bool {
    if let Some(interpreter) = env_interpreter() {
        let Some(program) = resolve_interpreter(&interpreter) else {
            return false;
        };
        return probe_program(&program);
    }
    if let Some(bridge) = bridge_path() {
        return probe_program(&bridge);
    }
    false
}

/// Cached [`probe_available`]: the probe runs once per process.
pub fn available() -> bool {
    let mut cache = lock(&AVAILABLE_CACHE);
    if let Some(cached) = *cache {
        return cached;
    }
    let probed = probe_available();
    *cache = Some(probed);
    probed
}

/// Drop the cached probe and run it again; `login` uses this because the user may have just installed the extra.
pub fn available_refresh() -> bool {
    let probed = probe_available();
    *lock(&AVAILABLE_CACHE) = Some(probed);
    probed
}

/// For tests that need a known cache state without spawning an interpreter.
#[doc(hidden)]
pub fn set_available_cache(value: Option<bool>) {
    *lock(&AVAILABLE_CACHE) = value;
}

// ---------------------------------------------------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------------------------------------------------

struct ProcessState {
    child: Option<Child>,
}

/// Identity of the status file: Python's `(st_ino, st_mtime_ns)`, adapted where Windows has no inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    modified_nanos: i128,
    length: u64,
    inode: Option<u64>,
}

fn file_identity(path: &Path) -> Option<Identity> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified_nanos = metadata
        .modified()
        .ok()
        .map(|modified| match modified.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        })?;
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        Some(metadata.ino())
    };
    #[cfg(not(unix))]
    let inode = None;
    Some(Identity {
        modified_nanos,
        length: metadata.len(),
        inode,
    })
}

struct IdleTimer {
    cancelled: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// Reusable transport to one external `freehand.copilot_bridge` process.
///
/// Mirrors upstream `class Bridge`: `request` reuses the child while it is alive and the status file is unchanged,
/// kills it after [`IDLE_SECONDS`] without a request, and closes it after any failure.
pub struct Bridge {
    home: PathBuf,
    /// Test-only replacement for `[FREEHAND_COPILOT_PYTHON, "-u", "-m", "freehand.copilot_bridge"]`.
    injected: Option<(PathBuf, Vec<String>)>,
    process: Option<Arc<Mutex<ProcessState>>>,
    /// Kept apart from the child handle so a write that blocks on a full pipe cannot delay killing the child.
    stdin: Option<Arc<Mutex<Option<ChildStdin>>>>,
    events: Option<Receiver<Value>>,
    events_sender: Option<Sender<Value>>,
    identity: Option<Identity>,
    idle: Option<IdleTimer>,
    idle_seconds: u64,
    /// Stands in for the original's `self.lock`: the idle timer must never close a child while a request owns it.
    busy: Arc<AtomicBool>,
}

impl Bridge {
    /// A bridge that will spawn the interpreter named by `FREEHAND_COPILOT_PYTHON`.
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            injected: None,
            process: None,
            stdin: None,
            events: None,
            events_sender: None,
            identity: None,
            idle: None,
            idle_seconds: IDLE_SECONDS,
            busy: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Test-only: spawn `program args...` instead of the configured interpreter, and skip the `available()` gate.
    ///
    /// This exists so the protocol can be exercised on a machine without Python; it must never be used in
    /// production, where `available()` being true is what guarantees `import copilot` works.
    pub fn with_command_for_test(home: PathBuf, program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        let mut bridge = Self::new(home);
        bridge.injected = Some((program.into(), args));
        bridge
    }

    /// Test-only: shorten the idle timer so a test need not wait [`IDLE_SECONDS`].
    pub fn set_idle_seconds_for_test(&mut self, seconds: u64) {
        self.idle_seconds = seconds;
    }

    /// Is the child process still running? A diagnostic; the original exposes only `process.poll()`.
    pub fn is_running(&mut self) -> bool {
        let Some(state) = self.process.as_ref() else {
            return false;
        };
        let mut guard = lock(state);
        guard
            .child
            .as_mut()
            .map(|child| matches!(child.try_wait(), Ok(None)))
            .unwrap_or(false)
    }

    fn start(&mut self) -> Result<(), CopilotError> {
        let identity = file_identity(&self.home.join(STATUS_FILE));
        if let Some(state) = self.process.as_ref() {
            let alive = {
                let mut guard = lock(state);
                guard
                    .child
                    .as_mut()
                    .map(|child| matches!(child.try_wait(), Ok(None)))
                    .unwrap_or(false)
            };
            if alive && self.identity == identity {
                return Ok(());
            }
            self.close();
        }
        self.identity = identity;

        let (program, args) = match &self.injected {
            Some((program, args)) => (program.clone(), args.clone()),
            None => {
                if !available() {
                    return Err(CopilotError::new(INSTALL));
                }
                if let Some(interpreter) = env_interpreter() {
                    (
                        PathBuf::from(interpreter),
                        vec![
                            "-u".to_string(),
                            "-m".to_string(),
                            "freehand.copilot_bridge".to_string(),
                        ],
                    )
                } else if let Some(bridge) = bridge_path() {
                    // The native Rust adapter (`freehand-copilot-bridge`): it talks JSON-RPC to the official
                    // Copilot CLI runtime itself, so no interpreter arguments are needed.
                    (bridge, Vec::new())
                } else {
                    return Err(CopilotError::new(INSTALL));
                }
            }
        };

        let mut command = win::command(&program);
        // The protocol is one JSON object per line; Python on a Windows console defaults to the legacy code page
        // (gbk here) for stdin, so a line that carries non-ASCII (the real tool specs contain →/–) would arrive as
        // surrogate-escaped mojibake and the adapter would die. Pin the child's text encoding to UTF-8.
        command
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // A Copilot connection must not silently become BYOK or a private HTTP proxy through ambient settings.
        for (key, _) in std::env::vars_os() {
            let text = key.to_string_lossy();
            if text.starts_with("COPILOT_PROVIDER") || text == "GITHUB_COPILOT_API_TOKEN" || text == "COPILOT_API_URL" {
                command.env_remove(&key);
            }
        }
        // `start_new_session=(os.name != "nt")`; the child becomes its own process-group leader on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }

        let mut child = command
            .spawn()
            .map_err(|_| CopilotError::new(format!("{START_FAILED}{INSTALL}")))?;
        let stdout = child.stdout.take();
        let stdin = child.stdin.take();
        let state = Arc::new(Mutex::new(ProcessState { child: Some(child) }));
        let (sender, receiver) = mpsc::channel();
        if let Some(stdout) = stdout {
            let events = sender.clone();
            let failed = sender.clone();
            if std::thread::Builder::new()
                .name("freehand-copilot".to_string())
                .spawn(move || read_loop(stdout, events))
                .is_err()
            {
                let _ = failed.send(error_value(&format!("{ADAPTER_STOPPED}{INSTALL}")));
            }
        }
        self.process = Some(state);
        self.stdin = Some(Arc::new(Mutex::new(stdin)));
        self.events = Some(receiver);
        self.events_sender = Some(sender);
        Ok(())
    }

    /// Send one operation and wait for its terminal message.
    ///
    /// `notify` sees every non-terminal message (stream events, device codes); `check` is the caller's cancel hook and
    /// runs once per `min(remaining, 100 ms)` poll, before the timeout test, exactly like the original.
    pub fn request(
        &mut self,
        operation: &str,
        data: Option<&Map<String, Value>>,
        timeout: Duration,
        notify: Option<&mut dyn FnMut(&Value)>,
        check: Option<&mut dyn FnMut() -> Result<(), CopilotError>>,
    ) -> Result<Value, CopilotError> {
        // `self.lock` in the original: while this flag is set the idle timer refuses to close the child.
        self.busy.store(true, Ordering::SeqCst);
        self.cancel_idle();
        // `start()` sits outside the original's try block: failing to find an interpreter does not close anything.
        let outcome = match self.start() {
            Ok(()) => self.request_loop(operation, data, timeout, notify, check),
            Err(error) => Err(error),
        };
        self.busy.store(false, Ordering::SeqCst);
        if outcome.is_err() {
            self.close();
        }
        outcome
    }

    fn request_loop(
        &mut self,
        operation: &str,
        data: Option<&Map<String, Value>>,
        timeout: Duration,
        mut notify: Option<&mut dyn FnMut(&Value)>,
        mut check: Option<&mut dyn FnMut() -> Result<(), CopilotError>>,
    ) -> Result<Value, CopilotError> {
        let state = Arc::clone(
            self.process
                .as_ref()
                .ok_or_else(|| CopilotError::new(INVALID_RESPONSE))?,
        );
        let sender = self
            .events_sender
            .as_ref()
            .ok_or_else(|| CopilotError::new(INVALID_RESPONSE))?
            .clone();
        let receiver = self
            .events
            .as_mut()
            .ok_or_else(|| CopilotError::new(INVALID_RESPONSE))?;
        let payload = wire::request_line(operation, data);

        // Large editable transcripts must remain cancellable while the SDK is starting or busy.
        {
            let stdin = self
                .stdin
                .as_ref()
                .ok_or_else(|| CopilotError::new(INVALID_RESPONSE))?
                .clone();
            let sender = sender.clone();
            let failed = sender.clone();
            let spawned = std::thread::Builder::new()
                .name("freehand-copilot-write".to_string())
                .spawn(move || {
                    let written = {
                        let mut slot = lock(&stdin);
                        match slot.as_mut() {
                            Some(stdin) => stdin.write_all(payload.as_bytes()).and_then(|()| stdin.flush()),
                            None => Err(std::io::Error::new(
                                std::io::ErrorKind::BrokenPipe,
                                "the Copilot adapter is not accepting requests",
                            )),
                        }
                    };
                    if written.is_err() {
                        let _ = sender.send(Value::String(WRITE_FAILED.to_string()));
                    }
                });
            if spawned.is_err() {
                let _ = failed.send(Value::String(WRITE_FAILED.to_string()));
            }
        }

        let mut deadline = Instant::now() + timeout;
        loop {
            if let Some(check) = check.as_mut() {
                check()?;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(CopilotError::with_status(TIMEOUT, 408));
            }
            let message = match receiver.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                // The reader thread always posts one final fixed error before it exits, so a disconnect without a
                // message can only mean the channel was replaced; keep polling until the deadline like a Python
                // `queue.Queue` would.
                Err(RecvTimeoutError::Disconnected) => continue,
            };
            // The write thread posts a plain string for "could not send"; normalise it to the error shape.
            let message = match message {
                Value::String(text) if text == WRITE_FAILED => {
                    return Err(CopilotError::new(WRITE_FAILED));
                }
                other => other,
            };
            let Some(object) = message.as_object() else {
                return Err(CopilotError::new(INVALID_RESPONSE));
            };
            if let Some(error) = object.get(wire::ERROR) {
                return Err(CopilotError::with_status(
                    python_str(error),
                    status_code(object.get(wire::STATUS_CODE)),
                ));
            }
            if let Some(result) = object.get(wire::RESULT) {
                let idle = Arc::clone(&state);
                let seconds = self.idle_seconds;
                let busy = Arc::clone(&self.busy);
                self.idle = Some(start_idle_timer(idle, seconds, busy));
                return Ok(result.clone());
            }
            // Streaming turns may run for longer than the whole timeout; every non-terminal message buys a new one.
            if operation == wire::CALL {
                deadline = Instant::now() + timeout;
            }
            if let Some(notify) = notify.as_mut() {
                notify(&message);
            }
        }
    }

    fn cancel_idle(&mut self) {
        if let Some(mut timer) = self.idle.take() {
            timer.cancelled.store(true, Ordering::SeqCst);
            if let Some(handle) = timer.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// Cancel the idle timer and kill the child, if any. Idempotent.
    pub fn close(&mut self) {
        self.cancel_idle();
        if let Some(state) = self.process.take() {
            let mut guard = lock(&state);
            close_process(&mut guard);
        }
        // Dropped after the kill: a writer blocked on a full pipe cannot hold this handle against the child kill.
        self.stdin = None;
        self.events = None;
        self.events_sender = None;
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_loop(stdout: std::process::ChildStdout, events: Sender<Value>) {
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        match line {
            Ok(line) => match serde_json::from_str::<Value>(&line) {
                Ok(message) => {
                    if events.send(message).is_err() {
                        return;
                    }
                }
                Err(_) => {
                    let _ = events.send(error_value(INVALID_RESPONSE));
                    break;
                }
            },
            Err(_) => break,
        }
    }
    // The original's `finally` posts the stopped line even after the invalid-JSON `return`.
    let _ = events.send(error_value(&format!("{ADAPTER_STOPPED}{INSTALL}")));
}

fn error_value(message: &str) -> Value {
    let mut object = Map::new();
    object.insert("error".to_string(), Value::String(message.to_string()));
    Value::Object(object)
}

fn start_idle_timer(state: Arc<Mutex<ProcessState>>, seconds: u64, busy: Arc<AtomicBool>) -> IdleTimer {
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancelled);
    let handle = std::thread::Builder::new()
        .name("freehand-copilot-idle".to_string())
        .spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(seconds);
            while Instant::now() < deadline {
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if flag.load(Ordering::SeqCst) {
                return;
            }
            // `_idle_close` uses a non-blocking acquire: a request in flight wins, and the timer just gives up.
            if let Ok(mut guard) = state.try_lock() {
                if busy.load(Ordering::SeqCst) {
                    return;
                }
                close_process(&mut guard);
            }
        })
        .ok();
    IdleTimer { cancelled, handle }
}

fn close_process(state: &mut ProcessState) {
    let Some(mut child) = state.child.take() else {
        return;
    };
    if matches!(child.try_wait(), Ok(None)) {
        // Kill the whole tree (F81): the bridge starts the Copilot CLI as its own child, and on Windows a
        // TerminateProcess of the bridge alone leaves the CLI behind because its Drop never runs.
        let pid = child.id();
        #[cfg(windows)]
        {
            let _ = crate::win::command("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(unix)]
        {
            // The bridge is a process-group leader (`process_group(0)`), so a negative pid reaches its children.
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.kill();
    }
    wait_timeout(&mut child, Duration::from_secs(5));
}

/// `proc.wait(timeout=5)`; returns `None` on timeout (the child was killed first when asked to).
fn wait_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------------------------------------------------
// invoke
// ---------------------------------------------------------------------------------------------------------------------

/// One-shot operation: build a bridge, request, remember login/status/logout display metadata, close on every path.
pub fn invoke(
    home: &Path,
    operation: &str,
    notify: Option<&mut dyn FnMut(&Value)>,
    timeout: Duration,
) -> Result<Value, CopilotError> {
    invoke_with(home, operation, None, notify, timeout)
}

/// [`invoke`] with the 0.1.4 private request data (the Copilot sign-in's plaintext-storage agreement).
pub fn invoke_with(
    home: &Path,
    operation: &str,
    data: Option<&Map<String, Value>>,
    mut notify: Option<&mut dyn FnMut(&Value)>,
    timeout: Duration,
) -> Result<Value, CopilotError> {
    // The user may have installed the extra since the process started probing.
    if operation == wire::LOGIN {
        let _ = available_refresh();
    }
    let mut bridge = Bridge::new(home.to_path_buf());
    let result = bridge.request(operation, data, timeout, notify.take(), None);
    bridge.close();
    let result = result?;
    if matches!(operation, wire::LOGIN | wire::STATUS | wire::LOGOUT) {
        if let Some(status) = result.as_object() {
            remember(home, status);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_truthiness_matches_json_truthiness() {
        assert!(!truthy(&Value::Null));
        assert!(!truthy(&Value::Bool(false)));
        assert!(!truthy(&Value::Number(0.into())));
        assert!(!truthy(&Value::String(String::new())));
        assert!(!truthy(&Value::Array(vec![])));
        assert!(!truthy(&Value::Object(Map::new())));
        assert!(truthy(&Value::Bool(true)));
        assert!(truthy(&Value::String("x".into())));
        assert!(truthy(&Value::Array(vec![Value::Null])));
    }

    #[test]
    fn error_status_follows_int_or_400() {
        assert_eq!(status_code(None), 400);
        assert_eq!(status_code(Some(&Value::Null)), 400);
        assert_eq!(status_code(Some(&Value::Number(0.into()))), 400);
        assert_eq!(status_code(Some(&Value::Number(401.into()))), 401);
        assert_eq!(status_code(Some(&Value::String("403".into()))), 403);
        assert_eq!(status_code(Some(&Value::String(" 403 ".into()))), 403);
        assert_eq!(status_code(Some(&Value::Bool(true))), 1);
        assert_eq!(status_code(Some(&Value::String("nope".into()))), 400);
        assert_eq!(status_code(Some(&Value::Number(70_000.into()))), 400);
    }

    #[test]
    fn python_str_renders_scalars_like_str() {
        assert_eq!(python_str(&Value::String("x".into())), "x");
        assert_eq!(python_str(&Value::Null), "None");
        assert_eq!(python_str(&Value::Bool(true)), "True");
        assert_eq!(python_str(&Value::Number(7.into())), "7");
    }

    #[test]
    fn request_line_puts_operation_first_and_data_after_it() {
        let mut data = Map::new();
        data.insert("model".to_string(), Value::String("gpt".into()));
        let line = wire::request_line("call", Some(&data));
        assert!(line.starts_with("{\"operation\":\"call\",\"model\":\"gpt\"}"), "{line}");
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
    }

    #[test]
    fn request_line_overrides_operation_from_data_like_a_python_dict() {
        let mut data = Map::new();
        data.insert("operation".to_string(), Value::String("status".into()));
        let line = wire::request_line("call", Some(&data));
        assert!(line.starts_with("{\"operation\":\"status\"}"), "{line}");
    }

    #[test]
    fn classify_prefers_error_over_result() {
        let value: Value = serde_json::json!({"error": "boom", "status": 401, "result": 1});
        assert_eq!(
            wire::classify(&value),
            wire::Message::Error {
                message: "boom".to_string(),
                status: 401
            }
        );
        let event: Value = serde_json::json!({"event": "response.output_text.delta", "data": {"delta": "x"}});
        assert_eq!(
            wire::classify(&event),
            wire::Message::Event {
                event: "response.output_text.delta",
                data: event.get("data")
            }
        );
        let login: Value = serde_json::json!({"login": {"url": "https://github.com/login/device", "code": "ABCD"}});
        assert_eq!(
            wire::classify(&login),
            wire::Message::Login(login.get("login").unwrap())
        );
    }

    #[test]
    fn wire_names_are_the_frozen_protocol_names() {
        assert_eq!(wire::OPERATIONS, ["login", "logout", "status", "models", "call"]);
        assert_eq!(wire::EVENT, "event");
        assert_eq!(wire::LOGIN_EVENT, "login");
        assert_eq!(wire::STATUS_CODE, "status");
        assert_eq!(wire::ERROR, "error");
        assert_eq!(wire::RESULT, "result");
        assert_eq!(
            wire::ERROR_NOT_SIGNED_IN,
            "Not signed in with GitHub Copilot. Run `freehand login copilot`."
        );
        assert!(wire::ERROR_POLICY.ends_with("use an approved Copilot client instead."));
    }
}
