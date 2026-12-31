//! `freehand-copilot-bridge` — the Rust bridge to the official GitHub Copilot CLI runtime.
//!
//! It speaks FreeHand's frozen adapter wire protocol on stdin/stdout (`{"result": ...}`, `{"event", "data"}`,
//! `{"error", "status"}`, `{"login", ...}`) and does the work **without Python**: it starts the official Copilot CLI
//! runtime (`copilot --headless --no-auto-update --stdio`; the runtime the official `microsoft-copilot-sdk` also
//! downloads: `github/copilot-cli` release asset `github-copilot-<version>-<platform>.tgz`) and talks JSON-RPC 2.0
//! to it over stdio with LSP-style `Content-Length` frames.
//!
//! * probe (`-c ...`): exits 0 when the Copilot CLI runtime can be found (`COPILOT_CLI_PATH` or `copilot` on PATH);
//! * adapter (`-u -m freehand.copilot_bridge`, or a plain script path): the wire loop;
//! * no arguments: usage, exit 2.
//!
//! Protocol notes (from the generated SDK definitions, `microsoft-copilot-sdk` 2.0.15):
//! handshake `connect` → `protocolVersion` (4); `auth.getStatus` → `{isAuthenticated, login}`; `models.list` →
//! `{models: [{id, name}]}`; `session.create`, `session.history.importConversation`, `session.send`, `session.abort`,
//! `session.delete`; streamed events arrive as `session.event` notifications (`params.sessionId`, `params.event`
//! with `type`/`data`), e.g. `assistant.message_delta`, `assistant.usage`, `session.usage_info`, `session.idle`.
//! After importing the transcript the bridge asks the experimental `session.metadata.getContextAttribution` RPC
//! (1 s timeout, failures ignored) for the active prompt window and imported context size; `session.usage_info`
//! `tokenLimit` samples refine the window, keeping the smallest valid positive integer and never letting an invalid
//! sample replace a valid one. Both reach the parent as `_provider_context_window` / `_provider_context_tokens`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

/// The bridge is a helper process for one transport: a panic in a worker thread must not poison every later
/// lock and take the whole bridge down with it. Every other crate recovers the guard the same way.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

const PROTOCOL_VERSION: u64 = 4;
const ERROR_NOT_SIGNED_IN: &str = "Not signed in with GitHub Copilot. Run `freehand login copilot`.";
const ERROR_UNKNOWN_OPERATION: &str = "Unknown Copilot adapter operation.";
const ERROR_NO_RUNTIME: &str =
    "The official Copilot CLI runtime was not found. Install GitHub Copilot CLI or set COPILOT_CLI_PATH.";

fn emit(value: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn wire_error(message: &str, status: u16) {
    emit(&json!({"error": message, "status": status}));
}

/// The official Copilot CLI runtime: `COPILOT_CLI_PATH`, else `copilot(.exe)` on `PATH`.
fn cli_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("COPILOT_CLI_PATH") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in ["copilot.exe", "copilot"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "-c") {
        std::process::exit(if cli_path().is_some() { 0 } else { 1 });
    }
    if args.is_empty() {
        eprintln!("usage: freehand-copilot-bridge (FreeHand adapter wire protocol on stdin/stdout; needs the official Copilot CLI runtime)");
        std::process::exit(2);
    }
    let mut cli: Option<Cli> = None;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let operation = request.get("operation").and_then(Value::as_str).unwrap_or("");
        // 0.2.2.3: if the runtime reader died (crash, broken frame), the old `Cli` kept a dead child around and every
        // later request only wrote into a pipe nobody read. Drop it so the next request starts a fresh runtime.
        if cli.as_ref().is_some_and(Cli::reader_dead) {
            cli = None;
        }
        if cli.is_none() {
            match Cli::start() {
                Ok(started) => cli = Some(started),
                Err(error) => {
                    wire_error(&error, 400);
                    continue;
                }
            }
        }
        let Some(runtime) = cli.as_mut() else { continue };
        match operation {
            "status" => match runtime.auth_status() {
                Ok(status) => emit(&json!({"result": {
                    "authenticated": status.get("isAuthenticated").and_then(Value::as_bool).unwrap_or(false),
                    "login": status.get("login").and_then(Value::as_str).unwrap_or("")
                }})),
                Err(error) => wire_error(&error, 400),
            },
            "models" => match runtime.auth_status() {
                Ok(status) if status.get("isAuthenticated").and_then(Value::as_bool) == Some(true) => {
                    match runtime.request("models.list", json!({}), Duration::from_secs(60)) {
                        Ok(result) => {
                            let rows: Vec<Value> = result
                                .get("models")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default()
                                .iter()
                                .map(|model| {
                                    json!({
                                        "slug": model.get("id").cloned().unwrap_or(Value::Null),
                                        "name": model.get("name").cloned().unwrap_or(Value::Null)
                                    })
                                })
                                .collect();
                            emit(&json!({"result": {"status": {"authenticated": true}, "models": rows}}));
                        }
                        Err(error) => wire_error(&error, 400),
                    }
                }
                Ok(_) => wire_error(ERROR_NOT_SIGNED_IN, 401),
                Err(error) => wire_error(&error, 400),
            },
            "logout" => match runtime.request("account.logoutCurrent", json!({}), Duration::from_secs(30)) {
                Ok(_) => emit(&json!({"result": {"authenticated": false, "login": ""}})),
                Err(error) => wire_error(&error, 400),
            },
            "login" => wire_error(
                "Copilot sign-in from the Rust bridge is not available yet. Use a GitHub token (COPILOT_GITHUB_TOKEN, \
                 GH_TOKEN or GITHUB_TOKEN), or sign in with the official Copilot CLI (`copilot` / the Python SDK).",
                400,
            ),
            "call" => handle_call(runtime, &request),
            _ => wire_error(ERROR_UNKNOWN_OPERATION, 400),
        }
    }
}

struct Cli {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<u64, Sender<Result<Value, String>>>>>,
    events: Mutex<Receiver<Value>>,
    next_id: AtomicU64,
    reader_dead: Arc<std::sync::atomic::AtomicBool>,
}

/// The Copilot SDK home: `$FREEHAND_HOME/copilot-sdk`, else the platform user profile (`USERPROFILE` on Windows,
/// `HOME` elsewhere) — never a bare relative path when the profile variable is missing (0.2.2.3).
fn copilot_home() -> PathBuf {
    if let Some(home) = std::env::var_os("FREEHAND_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(home).join("copilot-sdk");
    }
    let profile = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()))
    } else {
        std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
    };
    match profile {
        Some(profile) => PathBuf::from(profile).join("copilot-sdk"),
        None => std::env::temp_dir().join("freehand-copilot-sdk"),
    }
}

impl Cli {
    fn reader_dead(&self) -> bool {
        self.reader_dead.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn start() -> Result<Cli, String> {
        let cli = cli_path().ok_or_else(|| ERROR_NO_RUNTIME.to_string())?;
        let home = copilot_home();
        let mut command = Command::new(&cli);
        command
            .args(["--headless", "--no-auto-update", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("COPILOT_HOME", &home)
            .env("COPILOT_DISABLE_KEYTAR", "1");
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start the Copilot CLI runtime ({}): {error}", cli.display()))?;
        let stdin = child.stdin.take().ok_or("the Copilot CLI runtime has no stdin")?;
        let stdout = child.stdout.take().ok_or("the Copilot CLI runtime has no stdout")?;
        let stdin = Arc::new(Mutex::new(stdin));
        let pending: Arc<Mutex<HashMap<u64, Sender<Result<Value, String>>>>> = Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, events_rx) = mpsc::channel();
        let reader_dead = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let stdin = Arc::clone(&stdin);
            let pending = Arc::clone(&pending);
            let dead = Arc::clone(&reader_dead);
            thread::spawn(move || reader_loop(stdout, pending, events_tx, stdin, dead));
        }
        let cli = Cli {
            child,
            stdin,
            pending,
            events: Mutex::new(events_rx),
            next_id: AtomicU64::new(1),
            reader_dead,
        };
        cli.handshake()?;
        Ok(cli)
    }

    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = mpsc::channel();
        lock(&self.pending).insert(id, sender);
        let payload = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let write = write_frame(&mut *lock(&self.stdin), &payload);
        if let Err(error) = write {
            lock(&self.pending).remove(&id);
            return Err(format!("could not write to the Copilot CLI runtime: {error}"));
        }
        match receiver.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(format!("the Copilot CLI runtime did not answer `{method}` in time"))
            }
        }
    }

    fn handshake(&self) -> Result<(), String> {
        let result = self.request(
            "connect",
            json!({"supportedTaskKinds": ["agent", "client", "shell"]}),
            Duration::from_secs(30),
        )?;
        match result.get("protocolVersion").and_then(Value::as_u64) {
            Some(version) if version <= PROTOCOL_VERSION => Ok(()),
            Some(version) => Err(format!(
                "the Copilot CLI runtime speaks protocol {version}, this bridge supports up to {PROTOCOL_VERSION}"
            )),
            None => Err("the Copilot CLI runtime did not report a protocolVersion".to_string()),
        }
    }

    fn auth_status(&self) -> Result<Value, String> {
        self.request("auth.getStatus", json!({}), Duration::from_secs(30))
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_frame(writer: &mut impl Write, payload: &Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(payload).unwrap_or_default();
    writer.write_all(format!("Content-Length: {}\r\n\r\n", bytes.len()).as_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<Value>> {
    // Header names are case-insensitive (LSP/vscode-jsonrpc) and every line is bounded so a broken runtime cannot
    // grow memory without a newline. A body that is not valid JSON is skipped and the next frame is read; a frame
    // header with no Content-Length is skipped as well (0.2.2.3).
    const MAX_HEADER_LINE: usize = 16 * 1024;
    const MAX_HEADER_LINES: usize = 64;
    loop {
        let mut content_length: Option<usize> = None;
        let mut header_lines = 0usize;
        let mut saw_any_header = false;
        loop {
            let mut line = Vec::new();
            let read = loop {
                let buf = reader.fill_buf()?;
                if buf.is_empty() {
                    break line.len();
                }
                if let Some(pos) = buf.iter().position(|byte| *byte == b'\n') {
                    line.extend_from_slice(&buf[..=pos]);
                    reader.consume(pos + 1);
                    break line.len();
                }
                let take = buf.len();
                line.extend_from_slice(buf);
                reader.consume(take);
                if line.len() > MAX_HEADER_LINE {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "the Copilot CLI header line is over the 16 KiB limit",
                    ));
                }
            };
            if read == 0 {
                return Ok(None);
            }
            if line.len() > MAX_HEADER_LINE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the Copilot CLI header line is over the 16 KiB limit",
                ));
            }
            let trimmed = String::from_utf8_lossy(&line).trim().to_string();
            if trimmed.is_empty() {
                break;
            }
            header_lines += 1;
            if header_lines > MAX_HEADER_LINES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the Copilot CLI frame has too many header lines",
                ));
            }
            saw_any_header = true;
            if let Some((name, value)) = trimmed.split_once(':') {
                if name.trim().eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse::<usize>().ok();
                }
            }
        }
        let Some(length) = content_length else {
            if saw_any_header {
                // A header block without a length: skip it and try the next frame instead of ending the stream.
                continue;
            }
            return Ok(None);
        };
        // A frame is capped (F50): a hostile or broken runtime cannot make the bridge allocate gigabytes from a
        // header alone.
        const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
        if length > MAX_FRAME_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the Copilot CLI frame is {length} bytes, over the {MAX_FRAME_BYTES} byte limit"),
            ));
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body)?;
        match serde_json::from_slice::<Value>(&body) {
            Ok(value) => return Ok(Some(value)),
            Err(_) => continue,
        }
    }
}

fn reader_loop(
    stdout: std::process::ChildStdout,
    pending: Arc<Mutex<HashMap<u64, Sender<Result<Value, String>>>>>,
    events: Sender<Value>,
    stdin: Arc<Mutex<ChildStdin>>,
    dead: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    while let Ok(Some(message)) = read_frame(&mut reader) {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            (Some(method), Some(id)) => {
                // Server -> client request: answer method-not-found so the runtime never waits on us.
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": format!("the FreeHand bridge does not implement {method}")}
                });
                let _ = write_frame(&mut *lock(&stdin), &reply);
            }
            (Some(_), None) => {
                let _ = events.send(message);
            }
            (None, Some(id)) => {
                let key = id.as_u64().unwrap_or(0);
                if let Some(sender) = lock(&pending).remove(&key) {
                    let result = match message.get("error") {
                        Some(error) => Err(error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("the Copilot CLI runtime returned an error")
                            .to_string()),
                        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = sender.send(result);
                }
            }
            _ => {}
        }
    }
    dead.store(true, std::sync::atomic::Ordering::SeqCst);
    for (_, sender) in lock(&pending).drain() {
        let _ = sender.send(Err("the Copilot CLI runtime stopped".to_string()));
    }
}

/// Python truthiness for the optional `agentId` field: only a truthy agent id marks a sub-agent event to skip.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|float| float != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// A JSON integer greater than zero. Python's `type(value) is int and value > 0`: floats, bools, strings and
/// non-positive values are not measurements.
fn positive_int(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64).filter(|number| *number > 0)
}

/// `session.usage_info`: keep the smallest valid positive `tokenLimit`; invalid samples never overwrite a valid one.
fn record_usage_limit(window: &mut Option<u64>, data: &Value) {
    // This event can precede `assistant.turn_start`, so it is applied before the active check.
    if let Some(limit) = positive_int(data.get("tokenLimit")) {
        *window = Some(match *window {
            Some(existing) => existing.min(limit),
            None => limit,
        });
    }
}

/// The `contextAttribution` fields of `session.metadata.getContextAttribution`: `(prompt_token_limit, total_tokens)`.
///
/// A missing/invalid prompt limit invalidates the sample; a valid prompt limit survives a missing/invalid total.
fn metadata_window(result: &Value) -> (Option<u64>, Option<u64>) {
    let Some(info) = result.get("contextAttribution").and_then(Value::as_object) else {
        return (None, None);
    };
    let Some(limit) = positive_int(info.get("promptTokenLimit")) else {
        return (None, None);
    };
    (Some(limit), positive_int(info.get("totalTokens")))
}

/// Add the 0.1.6 context fields only when the runtime reported them, on every result shape (refusal, incomplete,
/// completed).
fn attach_context(mut result: Value, window: Option<u64>, context: Option<u64>) -> Value {
    if let Some(object) = result.as_object_mut() {
        if let Some(window) = window {
            object.insert("_provider_context_window".to_string(), json!(window));
        }
        if let Some(context) = context {
            object.insert("_provider_context_tokens".to_string(), json!(context));
        }
    }
    result
}

fn run_turn(
    cli: &Cli,
    session_id: &str,
    model: &str,
    mut window: Option<u64>,
    context: Option<u64>,
) -> Result<Value, (String, u16)> {
    cli.request(
        "session.send",
        json!({"sessionId": session_id, "prompt": "", "messages": [], "maxToolTurns": 1}),
        Duration::from_secs(60),
    )
    .map_err(|error| (error, 400))?;

    let mut active = false;
    let mut complete = false;
    let mut messages: Vec<Value> = Vec::new();
    let mut usage: Option<Value> = None;
    let mut finish = String::new();
    let mut refusal = false;
    let mut reasoning = false;
    let deadline = Instant::now() + Duration::from_secs(300);
    let events = lock(&cli.events);
    loop {
        if Instant::now() >= deadline {
            return Err((
                "the Copilot CLI runtime did not finish the turn in time".to_string(),
                408,
            ));
        }
        let message = match events.recv_timeout(Duration::from_millis(500)) {
            Ok(message) => message,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            // The reader thread ended: the CLI runtime exited. Fail now instead of spinning until the 300 s deadline (F50).
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err((
                    "the Copilot CLI runtime stopped before the turn finished".to_string(),
                    502,
                ));
            }
        };
        if message.get("method").and_then(Value::as_str) != Some("session.event") {
            continue;
        }
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        if params.get("sessionId").and_then(Value::as_str) != Some(session_id) {
            continue;
        }
        let event = params.get("event").cloned().unwrap_or(Value::Null);
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        if event.get("agentId").is_some_and(py_truthy) || data.get("agentId").is_some_and(py_truthy) {
            continue;
        }
        if kind == "session.usage_info" {
            record_usage_limit(&mut window, &data);
        }
        if kind == "assistant.turn_start" {
            active = true;
        }
        if !active && kind != "session.error" {
            continue;
        }
        match kind {
            "assistant.message_delta" => emit(&json!({
                "event": "response.output_text.delta",
                "data": {"delta": data.get("deltaContent").cloned().unwrap_or(json!(""))}
            })),
            "assistant.reasoning_delta" => {
                if !reasoning {
                    emit(&json!({"event": "response.reasoning_summary_part.added", "data": {}}));
                    reasoning = true;
                }
                emit(&json!({
                    "event": "response.reasoning_summary_text.delta",
                    "data": {"delta": data.get("deltaContent").cloned().unwrap_or(json!(""))}
                }));
            }
            "assistant.message" => messages.push(data),
            "assistant.usage" => {
                usage = Some(json!({
                    "input_tokens": data.get("inputTokens").and_then(Value::as_u64).unwrap_or(0),
                    "output_tokens": data.get("outputTokens").and_then(Value::as_u64).unwrap_or(0),
                    "input_tokens_details": {
                        "cached_tokens": data.get("cacheReadTokens").and_then(Value::as_u64).unwrap_or(0),
                        "cache_write_tokens": data.get("cacheWriteTokens").and_then(Value::as_u64).unwrap_or(0)
                    }
                }));
                finish = data
                    .get("finishReason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                refusal = data
                    .get("contentFilterTriggered")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || finish == "content_filter";
            }
            "session.error" => {
                if data.get("errorType").and_then(Value::as_str) == Some("max_tool_turns") && complete {
                    continue;
                }
                let status = data
                    .get("statusCode")
                    .and_then(Value::as_u64)
                    .and_then(|code| u16::try_from(code).ok())
                    .unwrap_or(400);
                return Err((
                    "Copilot could not complete the request. Check the selected model, subscription, organization policies and network."
                        .to_string(),
                    status,
                ));
            }
            "session.idle" => break,
            _ => {}
        }
        if let (Some(last), Some(_)) = (messages.last(), usage.as_ref()) {
            let index = last.get("chunkIndex").and_then(Value::as_u64).unwrap_or(0);
            let count = last.get("chunkCount").and_then(Value::as_u64).unwrap_or(1);
            complete = index + 1 >= count;
        }
        if complete {
            break;
        }
    }
    if refusal {
        return Ok(attach_context(
            json!({
                "output": {}, "usage": usage.unwrap_or(json!({})), "status": "completed",
                "model": model, "refusal": {"type": "content_filter"}
            }),
            window,
            context,
        ));
    }
    if messages.is_empty() {
        return Err((
            "Copilot ended the request without an assistant response.".to_string(),
            400,
        ));
    }
    let mut calls: Vec<Value> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for message in &messages {
        if let Some(requests) = message.get("toolRequests").and_then(Value::as_array) {
            for call in requests {
                let id = call.get("toolCallId").and_then(Value::as_str).unwrap_or("").to_string();
                if seen.insert(id.clone()) {
                    let arguments = serde_json::to_string(call.get("arguments").unwrap_or(&json!({})))
                        .unwrap_or_else(|_| "{}".to_string());
                    calls.push(json!({
                        "id": id, "type": "function",
                        "function": {"name": call.get("name").cloned().unwrap_or(Value::Null), "arguments": arguments}
                    }));
                }
            }
        }
    }
    let mut output = Map::new();
    output.insert("role".to_string(), json!("assistant"));
    output.insert(
        "content".to_string(),
        json!(messages
            .iter()
            .filter_map(|m| m.get("content").and_then(Value::as_str))
            .collect::<String>()),
    );
    if !calls.is_empty() {
        output.insert("tool_calls".to_string(), json!(calls));
    }
    if reasoning {
        emit(&json!({"event": "response.reasoning_summary_part.done", "data": {}}));
    }
    emit(&json!({"event": "response.output_item.done", "data": {}}));
    emit(&json!({"event": "response.completed", "data": {}}));
    let incomplete = finish == "length" || finish == "max_tokens";
    Ok(attach_context(
        json!({
            "output": output,
            "usage": usage.unwrap_or(json!({})),
            "model": model,
            "status": if incomplete { "incomplete" } else { "completed" },
            "incomplete_details": if incomplete { json!({"reason": "max_output_tokens"}) } else { Value::Null }
        }),
        window,
        context,
    ))
}

fn handle_call(cli: &Cli, request: &Value) {
    let model = request.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let prompt = request.get("prompt").and_then(Value::as_str).unwrap_or("");
    let items = request.get("items").cloned().unwrap_or(Value::Array(Vec::new()));
    let tools = request.get("tools").cloned().unwrap_or(Value::Array(Vec::new()));
    let effort = request.get("effort").and_then(Value::as_str).unwrap_or("");

    match cli.auth_status() {
        Ok(status) if status.get("isAuthenticated").and_then(Value::as_bool) == Some(true) => {}
        Ok(_) => return wire_error(ERROR_NOT_SIGNED_IN, 401),
        Err(error) => return wire_error(&error, 400),
    }

    let definitions: Vec<Value> = tools
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|tool| {
            json!({
                "name": tool.get("name").cloned().unwrap_or(Value::Null),
                "description": tool.get("description").cloned().unwrap_or(Value::Null),
                "parameters": tool.get("parameters").cloned().unwrap_or(json!({"type": "object"}))
            })
        })
        .collect();
    let available: Vec<String> = definitions
        .iter()
        .filter_map(|definition| {
            definition
                .get("name")
                .and_then(Value::as_str)
                .map(|name| format!("custom:{name}"))
        })
        .collect();
    let mut params = Map::new();
    params.insert("model".to_string(), json!(model));
    params.insert(
        "systemMessage".to_string(),
        json!({"mode": "replace", "content": prompt}),
    );
    params.insert(
        "tools".to_string(),
        json!({"definitions": definitions, "availableTools": available}),
    );
    params.insert("instructions".to_string(), json!({"skipCustomInstructions": true}));
    params.insert("skills".to_string(), json!({"enabled": false}));
    params.insert(
        "execution".to_string(),
        json!({"maxToolTurns": 1, "autopilot": {"continuationEnabled": false, "maxContinues": 0}}),
    );
    params.insert("github".to_string(), json!({"fetchManagedSettings": true}));
    params.insert("events".to_string(), json!({"streaming": true}));
    params.insert("enableConfigDiscovery".to_string(), json!(false));
    params.insert(
        "hooks".to_string(),
        json!({"enableRepositoryHooks": false, "enableHostHooks": false}),
    );
    params.insert(
        "state".to_string(),
        json!({
            "infiniteSessions": {"enabled": false},
            "memory": {"enabled": false},
            "enableCrossSessionStore": false,
            "skipEmbeddingRetrieval": true
        }),
    );
    if !effort.is_empty() {
        params.insert("reasoningEffort".to_string(), json!(effort));
    }
    let created = match cli.request("session.create", Value::Object(params), Duration::from_secs(120)) {
        Ok(created) => created,
        Err(error) => return wire_error(&error, 400),
    };
    let Some(session_id) = created.get("sessionId").and_then(Value::as_str).map(str::to_string) else {
        return wire_error("the Copilot CLI runtime did not return a sessionId", 400);
    };

    let history = history_events(&items);
    if !history.is_empty() {
        if let Err(error) = cli.request(
            "session.history.importConversation",
            json!({"sessionId": session_id, "events": history}),
            Duration::from_secs(60),
        ) {
            let _ = cli.request(
                "session.delete",
                json!({"sessionId": session_id}),
                Duration::from_secs(10),
            );
            return wire_error(&error, 400);
        }
    }

    // Only the imported history reflects what Freehand will send again; usage after SDK compaction describes a
    // shorter, disposable conversation. This experimental RPC may not be available, so failures are ignored.
    let (window, context) = match cli.request(
        "session.metadata.getContextAttribution",
        json!({"sessionId": session_id}),
        Duration::from_secs(1),
    ) {
        Ok(result) => metadata_window(&result),
        Err(_) => (None, None),
    };

    let outcome = run_turn(cli, &session_id, &model, window, context);
    let _ = cli.request(
        "session.delete",
        json!({"sessionId": session_id}),
        Duration::from_secs(10),
    );
    match outcome {
        Ok(result) => emit(&json!({"result": result})),
        Err((message, status)) => wire_error(&message, status),
    }
}

fn history_events(items: &Value) -> Vec<Value> {
    let mut events = Vec::new();
    for (index, item) in items.as_array().cloned().unwrap_or_default().iter().enumerate() {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        let content = item.get("content").cloned().unwrap_or(Value::Null);
        match role {
            "user" => {
                let text = match &content {
                    Value::String(text) => text.clone(),
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(|part| {
                            (part.get("type").and_then(Value::as_str) == Some("text"))
                                .then_some(part.get("text").and_then(Value::as_str).unwrap_or(""))
                        })
                        .collect::<String>(),
                    _ => String::new(),
                };
                events.push(json!({"type": "user.message", "data": {"content": text, "attachments": []}}));
            }
            "assistant" => {
                let text = content.as_str().unwrap_or("").to_string();
                let calls: Vec<Value> = item
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|call| {
                        let function = call.get("function")?;
                        let arguments = function
                            .get("arguments")
                            .and_then(Value::as_str)
                            .and_then(|text| serde_json::from_str::<Value>(text).ok())
                            .unwrap_or(json!({}));
                        Some(json!({
                            "toolCallId": call.get("id").cloned().unwrap_or(Value::Null),
                            "name": function.get("name").cloned().unwrap_or(Value::Null),
                            "arguments": arguments
                        }))
                    })
                    .collect();
                events.push(json!({
                    "type": "assistant.message",
                    "data": {"messageId": format!("freehand-{index}"), "content": text, "toolRequests": calls.clone()}
                }));
                for call in &calls {
                    events.push(json!({
                        "type": "tool.execution_start",
                        "data": {
                            "toolCallId": call.get("toolCallId").cloned().unwrap_or(Value::Null),
                            "toolName": call.get("name").cloned().unwrap_or(Value::Null),
                            "arguments": call.get("arguments").cloned().unwrap_or(json!({}))
                        }
                    }));
                }
            }
            "tool" => {
                let text = content.as_str().unwrap_or("").to_string();
                events.push(json!({
                    "type": "tool.execution_complete",
                    "data": {
                        "toolCallId": item.get("tool_call_id").cloned().unwrap_or(Value::Null),
                        "success": true,
                        "result": {"content": text}
                    }
                }));
            }
            _ => {}
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_round_trip_with_content_length() {
        let payload = json!({"jsonrpc": "2.0", "id": 7, "result": {"ok": true}});
        let mut buffer: Vec<u8> = Vec::new();
        write_frame(&mut buffer, &payload).unwrap();
        assert!(buffer.starts_with(b"Content-Length: "));
        let mut reader = Cursor::new(buffer);
        let decoded = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(decoded, payload);
        assert!(read_frame(&mut reader).unwrap().is_none());
    }

    #[test]
    fn history_turns_transcript_items_into_sdk_events() {
        let arguments = json!({"command": "ls"}).to_string();
        let items = json!([
            {"role": "user", "content": "hello"},
            {"role": "assistant", "content": "running", "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "bash", "arguments": arguments}}]},
            {"role": "tool", "tool_call_id": "call_1", "content": "out"}
        ]);
        let events = history_events(&items);
        assert_eq!(events.len(), 4);
        assert_eq!(events[0]["type"], "user.message");
        assert_eq!(events[1]["type"], "assistant.message");
        assert_eq!(events[1]["data"]["toolRequests"][0]["toolCallId"], "call_1");
        assert_eq!(events[2]["type"], "tool.execution_start");
        assert_eq!(events[2]["data"]["toolName"], "bash");
        assert_eq!(events[3]["type"], "tool.execution_complete");
    }

    #[test]
    fn usage_info_keeps_the_smallest_valid_limit_and_ignores_invalid_samples() {
        let mut window = None;
        // Valid integer before turn_start.
        record_usage_limit(&mut window, &json!({"tokenLimit": 200000}));
        assert_eq!(window, Some(200000));
        // A smaller valid sample lowers it.
        record_usage_limit(&mut window, &json!({"tokenLimit": 128000}));
        assert_eq!(window, Some(128000));
        // Larger valid samples keep the minimum.
        record_usage_limit(&mut window, &json!({"tokenLimit": 256000}));
        assert_eq!(window, Some(128000));
        // Invalid samples must not overwrite a valid measurement: null, 0, negative, bool, float, string, missing.
        for invalid in [
            json!({"tokenLimit": null}),
            json!({"tokenLimit": 0}),
            json!({"tokenLimit": -1}),
            json!({"tokenLimit": true}),
            json!({"tokenLimit": 200000.0}),
            json!({"tokenLimit": "200000"}),
            json!({}),
        ] {
            record_usage_limit(&mut window, &invalid);
            assert_eq!(window, Some(128000), "{invalid}");
        }
        // And invalid samples never create a window.
        let mut empty = None;
        for invalid in [
            json!({"tokenLimit": 0}),
            json!({"tokenLimit": -5}),
            json!({"tokenLimit": false}),
        ] {
            record_usage_limit(&mut empty, &invalid);
            assert_eq!(empty, None, "{invalid}");
        }
    }

    #[test]
    fn context_attribution_fields_need_valid_positive_integers() {
        let result = json!({"contextAttribution": {"promptTokenLimit": 200000, "totalTokens": 198000}});
        assert_eq!(metadata_window(&result), (Some(200000), Some(198000)));
        // Valid prompt limit with unusable total still carries the window.
        let partial = json!({"contextAttribution": {"promptTokenLimit": 200000, "totalTokens": 0}});
        assert_eq!(metadata_window(&partial), (Some(200000), None));
        let missing_total = json!({"contextAttribution": {"promptTokenLimit": 200000}});
        assert_eq!(metadata_window(&missing_total), (Some(200000), None));
        for invalid in [
            json!({}),
            json!({"contextAttribution": null}),
            json!({"contextAttribution": {}}),
            json!({"contextAttribution": {"promptTokenLimit": 0, "totalTokens": 1}}),
            json!({"contextAttribution": {"promptTokenLimit": -1, "totalTokens": 1}}),
            json!({"contextAttribution": {"promptTokenLimit": true, "totalTokens": 1}}),
            json!({"contextAttribution": {"promptTokenLimit": 200000.0, "totalTokens": 1}}),
            json!({"contextAttribution": {"promptTokenLimit": "200000", "totalTokens": 1}}),
        ] {
            assert_eq!(metadata_window(&invalid), (None, None), "{invalid}");
        }
    }

    #[test]
    fn context_fields_reach_completed_incomplete_and_refusal_results() {
        for shape in [
            json!({"output": {}, "status": "completed", "refusal": {"type": "content_filter"}}),
            json!({"output": {}, "status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}}),
            json!({"output": {}, "status": "completed", "incomplete_details": null}),
        ] {
            let attached = attach_context(shape, Some(200000), Some(198000));
            assert_eq!(attached["_provider_context_window"], 200000);
            assert_eq!(attached["_provider_context_tokens"], 198000);
        }
        // Absent measurements leave the result untouched.
        let plain = attach_context(json!({"status": "completed"}), None, None);
        assert_eq!(plain, json!({"status": "completed"}));
        let window_only = attach_context(json!({"status": "completed"}), Some(200000), None);
        assert_eq!(window_only["_provider_context_window"], 200000);
        assert!(window_only.get("_provider_context_tokens").is_none());
    }
}
