//! The MCP client: stdio and Streamable HTTP transports, one JSON-RPC session each.
//!
//! Ported from `mcp.py`. The acceptance case (`A-M8-05`) runs a fake server: the handshake, pagination through
//! `nextCursor`, an unknown method answered with `-32601`, and both transports behaving the same.
//!
//! The upstream client is deliberately synchronous (the CLI and `session.context_block` both call it from blocking
//! code), and this port keeps that shape. The two places it knowingly departs from upstream are the ones an audit
//! named (see `docs/14-upstream-audit-crossref.md`): a stdio server is started in its own process group and torn down
//! through it, and an HTTP event stream is abandoned as soon as the reply we asked for arrives instead of being read
//! until the connection closes. Every departure is listed in the M8 report.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio as ProcStdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ExtrasError;

/// The MCP revision this client speaks in `initialize` (`mcp.TIMEOUT_S`).
pub const PROTOCOL: &str = "2025-06-18";
/// How long a server gets to answer one message (`mcp.TIMEOUT_S`).
pub const TIMEOUT_S: f64 = 120.0;
/// `tools/list` is followed for at most this many pages (`mcp.TIMEOUT_S`).
pub const MAX_PAGES: usize = 50;
/// The stderr/stdout tail kept for an error message (`mcp.TIMEOUT_S`).
pub const ERROR_TAIL_LINES: usize = 40;
/// How much of that tail is quoted (`mcp.TIMEOUT_S`).
pub const ERROR_TAIL_CHARS: usize = 2000;
/// The version reported in `clientInfo`, matching what `freehand --version` prints.
const CLIENT_VERSION: &str = freehand_core::PRODUCT_VERSION;
/// Windows: `CREATE_NEW_PROCESS_GROUP`, so the server leads a group `taskkill /T` can walk.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// A server this process talks to.
///
/// `command` is a whole argv (program first) because `mcp.py` treats the configured `command` plus `args` as one
/// list; a server with a `url` is spoken to over Streamable HTTP instead.
#[derive(Debug, Clone, Default)]
pub struct Server {
    pub name: String,
    pub command: Option<Vec<String>>,
    pub url: Option<String>,
    /// Expanded from `${NAME}` when the transport starts; unset names become empty strings (`mcp.expand`).
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    /// HTTP only, expanded like `env`. These override the three client headers, as upstream does (`mcp.expand`).
    pub headers: BTreeMap<String, String>,
    /// `spec["_literal"]` (0.1.4): env/header values are used verbatim, without `${NAME}` expansion.
    pub literal: bool,
    /// Overrides [`TIMEOUT_S`]; the CLI exposes the same knob as `--timeout`.
    pub timeout: Option<Duration>,
}

impl Server {
    /// A stdio server: `argv[0]` is the program, the rest are its arguments.
    pub fn stdio(name: impl Into<String>, argv: Vec<String>) -> Server {
        Server {
            name: name.into(),
            command: Some(argv),
            ..Server::default()
        }
    }

    /// A Streamable HTTP server.
    pub fn http(name: impl Into<String>, url: impl Into<String>) -> Server {
        Server {
            name: name.into(),
            url: Some(url.into()),
            ..Server::default()
        }
    }
}

/// What the handshake produced: the protocol version and the server's identity.
#[derive(Debug, Clone, Default)]
pub struct Handshake {
    pub protocol_version: String,
    pub server_info: Value,
}

/// What went wrong with a server, in words for whoever ran the command.
#[derive(Debug)]
pub enum McpError {
    /// The process could not be started (`mcp.McpError`).
    Start { argv: String, reason: String },
    /// The server went away; `code` is its exit status when one was reaped.
    Stopped { code: Option<i32>, said: String },
    /// Nothing arrived inside the timeout (`mcp.McpError`).
    Timeout { seconds: String, said: String },
    /// The server closed stdout before answering while its process is still alive (`mcp.McpError`): it may be
    /// waiting for something, so this is not the same failure as an exited server.
    OutputClosed { said: String },
    /// A JSON-RPC error reply. The numeric code is kept rather than folded into the message: `-32601` has to
    /// reach the caller intact (`A-M8-05`).
    Rpc { code: Option<i64>, message: String },
    /// A non-2xx HTTP answer (`mcp.McpError`).
    Http { status: u16, detail: String },
    /// The URL could not be reached (`mcp.McpError`).
    Unreachable { url: String, reason: String },
    /// The response stream never held our reply (`mcp.McpError`).
    NoReply,
    /// A message this client refuses, or a broken configuration.
    Protocol(String),
}

impl McpError {
    /// The JSON-RPC error code, when the server sent one. This is how `-32601` reaches a caller unchanged.
    pub fn rpc_code(&self) -> Option<i64> {
        match self {
            McpError::Rpc { code, .. } => *code,
            _ => None,
        }
    }
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            McpError::Start { argv, reason } => write!(f, "could not start `{argv}` ({reason})"),
            McpError::Stopped { code: Some(code), said } => {
                write!(f, "the server stopped (exit status {code}){said}")
            }
            McpError::Stopped { code: None, said } => write!(f, "the server stopped{said}"),
            McpError::OutputClosed { said } => {
                write!(f, "the server closed its output before replying{said}")
            }
            McpError::Timeout { seconds, said } => {
                write!(f, "no answer from the server in {seconds} seconds{said}")
            }
            McpError::Rpc { message, .. } => write!(f, "{message}"),
            McpError::Http { status, detail } if detail.is_empty() => write!(f, "the server answered HTTP {status}"),
            McpError::Http { status, detail } => write!(f, "the server answered HTTP {status}: {detail}"),
            McpError::Unreachable { url, reason } => write!(f, "could not reach {url} ({reason})"),
            McpError::NoReply => {
                write!(f, "the server's answer did not hold the reply that was asked for")
            }
            McpError::Protocol(text) => write!(f, "{text}"),
        }
    }
}

impl std::error::Error for McpError {}

/// The workbench envelope classifies every module's failure the same way; MCP is a refusal in every case.
impl From<McpError> for ExtrasError {
    fn from(error: McpError) -> ExtrasError {
        ExtrasError::Refused(error.to_string())
    }
}

// ---- helpers ---------------------------------------------------------- //

/// `${NAME}` from the environment; a name that is not set becomes nothing (`mcp.expand`).
pub fn expand(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
            if let Some(close) = chars[index + 2..].iter().position(|c| *c == '}') {
                let name: String = chars[index + 2..index + 2 + close].iter().collect();
                if valid_env_name(&name) {
                    out.push_str(&std::env::var(&name).unwrap_or_default());
                    index += close + 3;
                    continue;
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Python's `{timeout:g}` for the messages `mcp.py` builds, so `120` does not become `120.0`.
fn format_seconds(timeout: Duration) -> String {
    let seconds = timeout.as_secs_f64();
    let text = format!("{seconds}");
    text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
}

/// The last `limit` characters, never splitting a UTF-8 sequence (upstream slices the string's tail).
fn tail_chars(text: &str, limit: usize) -> String {
    let mut chars: Vec<char> = text.chars().rev().take(limit).collect();
    chars.reverse();
    chars.into_iter().collect()
}

fn push_tail(errors: &Arc<Mutex<VecDeque<String>>>, line: String) {
    if let Ok(mut errors) = errors.lock() {
        errors.push_back(line);
        while errors.len() > ERROR_TAIL_LINES {
            errors.pop_front();
        }
    }
}

fn said_of(errors: &Arc<Mutex<VecDeque<String>>>) -> String {
    let tail = match errors.lock() {
        Ok(errors) => errors.iter().cloned().collect::<Vec<_>>().join("\n"),
        Err(_) => String::new(),
    };
    let tail = tail.trim();
    if tail.is_empty() {
        String::new()
    } else {
        format!("; it said:\n{}", tail_chars(tail, ERROR_TAIL_CHARS))
    }
}

fn wait_child(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Kill the whole process group: `taskkill /F /T` on Windows, a negative-`kill` on Unix.
///
/// This is the fix for the leaked-process finding. `Child::kill` only reaches the direct child, so a server that
/// spawned its own worker (or a shell wrapping one) would leave it running.
fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let text = pid.to_string();
        let _ = freehand_core::win::command("taskkill")
            .args(["/F", "/T", "/PID", text.as_str()])
            .stdout(ProcStdio::null())
            .stderr(ProcStdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // `process_group(0)` made the child the leader of a group carrying its pid, so a negative pid is the tree.
        let _ = freehand_core::win::command("sh")
            .arg("-c")
            .arg(format!("kill -KILL -{pid} 2>/dev/null"))
            .stdout(ProcStdio::null())
            .stderr(ProcStdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

fn rpc_message(error: &Value) -> String {
    match error.get("message").and_then(Value::as_str) {
        Some(text) => text.to_string(),
        None if error.is_string() => error.as_str().unwrap_or_default().to_string(),
        None => error.to_string(),
    }
}

// ---- transport -------------------------------------------------------- //

/// One JSON-RPC message pipe. Both transports implement it, so `Client` does not know which one it holds.
pub trait Transport {
    fn send(&mut self, message: &Value) -> Result<(), McpError>;
    fn receive(&mut self, timeout: Duration) -> Result<Value, McpError>;
    fn close(&mut self);
    /// HTTP only: the version the handshake negotiated, sent as `MCP-Protocol-Version` afterwards.
    fn set_version(&mut self, _version: &str) {}
    /// The stdio server's pid, for tests and for diagnostics.
    fn process_id(&self) -> Option<u32> {
        None
    }
    /// Whether a stdio child is still running. HTTP transports are always "alive"; the daemon reconnects per call.
    fn process_alive(&mut self) -> bool {
        true
    }
}

// ---- transport A: stdio ----------------------------------------------- //

/// A server started as a process: one JSON message per line, in and out (`mcp.Stdio`).
pub struct Stdio {
    child: Option<Child>,
    pid: u32,
    stdin: Option<ChildStdin>,
    inbox: Receiver<Option<Value>>,
    /// A clone of the reader's sender, so an end-of-stream marker can be put back for the next caller (`mcp.Stdio`).
    inbox_tx: Sender<Option<Value>>,
    errors: Arc<Mutex<VecDeque<String>>>,
}

impl Stdio {
    fn spawn(server: &Server) -> Result<Stdio, McpError> {
        let argv = server.command.clone().unwrap_or_default();
        if argv.is_empty() {
            return Err(McpError::Protocol("the server has no command to start".to_string()));
        }
        // `freehand_core::win::command` already sets `CREATE_NO_WINDOW`; the process-group flag must be ORed into that
        // same call, because `creation_flags` assigns rather than appends (`std`'s `self.flags = flags`) — setting it
        // separately here dropped `CREATE_NO_WINDOW` and made every MCP server flash a console window.
        let mut command = freehand_core::win::command(&argv[0]);
        command.args(&argv[1..]);
        // `{**os.environ, **expanded}`: inherit, then overlay (`mcp.PersistentClient.call`).
        for (name, value) in &server.env {
            command.env(name, if server.literal { value.clone() } else { expand(value) });
        }
        if let Some(directory) = &server.cwd {
            command.current_dir(directory);
        }
        command
            .stdin(ProcStdio::piped())
            .stdout(ProcStdio::piped())
            .stderr(ProcStdio::piped());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|error| McpError::Start {
            argv: argv.join(" "),
            reason: error.to_string(),
        })?;
        let pid = child.id();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let (sender, inbox) = mpsc::channel();
        // `self.inbox.put(None)` (`mcp.PersistentClient.call`): the marker is put back on every read after the end, so a later
        // call fails at once instead of waiting out its whole timeout on an empty channel.
        let inbox_tx = sender.clone();
        if let Some(stdout) = stdout {
            let errors = Arc::clone(&errors);
            // Detached on purpose: the reader lives until the pipe closes, which the process group kill guarantees.
            let _ = thread::spawn(move || read_messages(stdout, sender, errors));
        }
        if let Some(stderr) = stderr {
            let errors = Arc::clone(&errors);
            let _ = thread::spawn(move || read_stderr(stderr, errors));
        }
        Ok(Stdio {
            child: Some(child),
            pid,
            stdin,
            inbox,
            inbox_tx,
            errors,
        })
    }

    fn said(&self) -> String {
        said_of(&self.errors)
    }
}

fn read_messages(stdout: ChildStdout, sender: Sender<Option<Value>>, errors: Arc<Mutex<VecDeque<String>>>) {
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buffer).trim().to_string();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            // `mcp.Stdio._read`: only a JSON *object* is a message; valid JSON of any other shape goes to the errors,
            // exactly like a line that is not JSON at all.
            Ok(message) if message.is_object() => {
                if sender.send(Some(message)).is_err() {
                    break;
                }
            }
            Ok(_) | Err(_) => push_tail(&errors, line),
        }
    }
    let _ = sender.send(None);
}

fn read_stderr(stderr: ChildStderr, errors: Arc<Mutex<VecDeque<String>>>) {
    let mut reader = BufReader::new(stderr);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        push_tail(&errors, String::from_utf8_lossy(&buffer).trim_end().to_string());
    }
}

impl Transport for Stdio {
    fn process_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), McpError> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(McpError::Stopped {
                code: None,
                said: self.said(),
            });
        };
        let mut body = serde_json::to_vec(message).map_err(|error| McpError::Protocol(error.to_string()))?;
        body.push(b'\n');
        // A broken pipe means the server stopped; say what it last printed (`mcp.Http.send`).
        if stdin.write_all(&body).and_then(|()| stdin.flush()).is_err() {
            return Err(McpError::Stopped {
                code: None,
                said: self.said(),
            });
        }
        Ok(())
    }

    fn receive(&mut self, timeout: Duration) -> Result<Value, McpError> {
        match self.inbox.recv_timeout(timeout) {
            Ok(Some(message)) => Ok(message),
            Ok(None) => {
                // Put the end-of-stream marker back (`mcp.PersistentClient.call`), so the next call does not wait for it.
                let _ = self.inbox_tx.send(None);
                // `mcp.PersistentClient.call`: reap with `min(timeout, 0.1)`; a timeout there means stdout closed while the
                // process lives, and only a reaped process is reported with its exit status.
                let bound = timeout.min(Duration::from_millis(100));
                let status = match self.child.as_mut() {
                    Some(child) => wait_child(child, bound),
                    None => None,
                };
                // The stderr reader may not have been scheduled yet when the pipe closed; give its last lines a
                // moment so `said` is not empty for the one case where it matters.
                thread::sleep(Duration::from_millis(50));
                match status {
                    Some(status) => Err(McpError::Stopped {
                        code: status.code(),
                        said: self.said(),
                    }),
                    None => Err(McpError::OutputClosed { said: self.said() }),
                }
            }
            Err(RecvTimeoutError::Timeout) => Err(McpError::Timeout {
                seconds: format_seconds(timeout),
                said: self.said(),
            }),
            Err(RecvTimeoutError::Disconnected) => Err(McpError::Stopped {
                code: None,
                said: self.said(),
            }),
        }
    }

    fn close(&mut self) {
        // Closing stdin is the polite shutdown (`mcp.Http.close`).
        let _ = self.stdin.take();
        let Some(mut child) = self.child.take() else {
            return;
        };
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        if wait_child(&mut child, Duration::from_secs(3)).is_some() {
            return;
        }
        // Grace expired: kill the group, then the process itself as a last resort, waiting a bound for each.
        kill_tree(self.pid);
        if wait_child(&mut child, Duration::from_secs(2)).is_some() {
            return;
        }
        let _ = child.kill();
        let _ = wait_child(&mut child, Duration::from_secs(2));
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }
}

impl Drop for Stdio {
    /// `Drop` has to be enough: a `Client` dropped on an error path must not leave a process behind.
    fn drop(&mut self) {
        self.close();
    }
}

// ---- transport B: Streamable HTTP ------------------------------------- //

/// What a request worker hands back to the main thread.
enum StreamItem {
    Message(Value),
    Failed(McpError),
    Done,
}

/// A server at a URL: each message is a POST; its answer is one JSON message, or an event stream of them
/// (`mcp.Stdio.receive`).
///
/// The POST runs on its own thread so that the main thread can stop reading the moment the reply we asked for
/// arrives. Upstream reads the event stream to EOF, which hangs whenever the server keeps it open.
pub struct Http {
    url: String,
    headers: BTreeMap<String, String>,
    version: Option<String>,
    session: Arc<Mutex<Option<String>>>,
    timeout: Duration,
    stream: Option<Receiver<StreamItem>>,
    stop: Option<Arc<AtomicBool>>,
}

impl Http {
    fn new(server: &Server, timeout: Duration) -> Http {
        Http {
            url: server.url.clone().unwrap_or_default(),
            headers: server
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), if server.literal { v.clone() } else { expand(v) }))
                .collect(),
            version: None,
            session: Arc::new(Mutex::new(None)),
            timeout,
            stream: None,
            stop: None,
        }
    }

    fn session(&self) -> Option<String> {
        self.session.lock().ok().and_then(|session| session.clone())
    }

    /// The headers for one POST: defaults, then the person's own (which win), then what the handshake learned.
    fn headers(&self) -> reqwest::header::HeaderMap {
        use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
        fn put(map: &mut HeaderMap, name: &str, value: String) {
            if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(&value)) {
                map.insert(name, value);
            }
        }
        let mut map = HeaderMap::new();
        put(&mut map, "Content-Type", "application/json".to_string());
        put(&mut map, "Accept", "application/json, text/event-stream".to_string());
        put(&mut map, "User-Agent", format!("freehand/{CLIENT_VERSION}"));
        for (name, value) in &self.headers {
            put(&mut map, name, value.clone());
        }
        if let Some(session) = self.session() {
            put(&mut map, "Mcp-Session-Id", session);
        }
        if let Some(version) = &self.version {
            put(&mut map, "MCP-Protocol-Version", version.clone());
        }
        map
    }

    /// `DELETE` with the session id: how Streamable HTTP says "this session is over" (`A-M8-05`).
    fn delete_session(&self) {
        let Some(session) = self.session() else {
            return;
        };
        let url = self.url.clone();
        let headers = self.headers();
        let version = self.version.clone();
        let timeout = self.timeout.min(Duration::from_secs(5));
        let _ = run_blocking(move || {
            let client = http_client(timeout)?;
            let mut request = client.delete(&url).headers(headers).header("Mcp-Session-Id", &session);
            if let Some(version) = version {
                request = request.header("MCP-Protocol-Version", version);
            }
            request.send().map(|_| ()).map_err(|error| McpError::Unreachable {
                url,
                reason: error.to_string(),
            })
        });
        // One DELETE per session: the Drop that follows `close` must not send a second one.
        if let Ok(mut cell) = self.session.lock() {
            *cell = None;
        }
    }
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client, McpError> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        // A redirect would re-send the configured headers to whatever address it names: a redirect is an error.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| McpError::Protocol(format!("could not build the HTTP client ({error})")))
}

/// Run blocking HTTP work on a thread of its own: `reqwest::blocking` panics inside an async runtime, and the
/// caller of this module may well be one.
fn run_blocking<T, F>(work: F) -> Result<T, McpError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, McpError> + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
        .recv()
        .map_err(|_| McpError::Protocol("the HTTP worker stopped before answering".to_string()))?
}

impl Transport for Http {
    fn send(&mut self, message: &Value) -> Result<(), McpError> {
        // A previous stream that never produced its reply is abandoned now; only one POST is in flight.
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        let body = serde_json::to_vec(message).map_err(|error| McpError::Protocol(error.to_string()))?;
        let expected = message.get("id").cloned().filter(|id| !id.is_null());
        let headers = self.headers();
        let url = self.url.clone();
        let timeout = self.timeout;
        let session = Arc::clone(&self.session);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let (sender, receiver) = mpsc::channel();
        let _ = thread::spawn(move || {
            if let Err(error) = post_and_stream(&url, headers, body, timeout, expected, &session, &flag, &sender) {
                let _ = sender.send(StreamItem::Failed(error));
            }
            let _ = sender.send(StreamItem::Done);
        });
        self.stop = Some(stop);
        self.stream = Some(receiver);
        Ok(())
    }

    fn receive(&mut self, timeout: Duration) -> Result<Value, McpError> {
        let received = match self.stream.as_ref() {
            Some(stream) => stream.recv_timeout(timeout),
            None => return Err(McpError::NoReply),
        };
        match received {
            Ok(StreamItem::Message(message)) => Ok(message),
            Ok(StreamItem::Failed(error)) => Err(error),
            Ok(StreamItem::Done) | Err(RecvTimeoutError::Disconnected) => {
                self.stream = None;
                Err(McpError::NoReply)
            }
            Err(RecvTimeoutError::Timeout) => Err(McpError::Timeout {
                seconds: format_seconds(timeout),
                said: String::new(),
            }),
        }
    }

    fn close(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        // Dropping the receiver makes the worker stop on its next send; the DELETE below ends the session so a
        // server holding an event stream shut can let go of it as well.
        self.delete_session();
        self.stream = None;
    }

    fn set_version(&mut self, version: &str) {
        self.version = Some(version.to_string());
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        self.close();
    }
}

#[allow(clippy::too_many_arguments)]
fn post_and_stream(
    url: &str,
    headers: reqwest::header::HeaderMap,
    body: Vec<u8>,
    timeout: Duration,
    expected: Option<Value>,
    session: &Arc<Mutex<Option<String>>>,
    stop: &AtomicBool,
    sender: &Sender<StreamItem>,
) -> Result<(), McpError> {
    let client = http_client(timeout)?;
    let response = client
        .post(url)
        .headers(headers)
        .body(body)
        .send()
        .map_err(|error| McpError::Unreachable {
            url: url.to_string(),
            reason: error.to_string(),
        })?;
    if let Some(found) = response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
    {
        if let Ok(mut cell) = session.lock() {
            *cell = Some(found.to_string());
        }
    }
    let status = response.status();
    if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty())
            .unwrap_or("another address");
        return Err(McpError::Protocol(format!(
            "the server redirected (HTTP {code}) to {location}; redirects are not followed, because the configured \
             headers are for this address only. Check the complete endpoint with the service provider before \
             changing the server's url",
            code = status.as_u16()
        )));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    // Case-insensitive on purpose: `Text/Event-Stream` is the same media type (`A-M8-05`).
    let media = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !status.is_success() {
        let mut detail = String::new();
        let _ = response.take(500).read_to_string(&mut detail);
        return Err(McpError::Http {
            status: status.as_u16(),
            detail: detail.trim().to_string(),
        });
    }
    if media == "text/event-stream" {
        stream_events(response, expected.as_ref(), stop, sender);
    } else {
        let mut text = String::new();
        let _ = response.take(8 * 1024 * 1024).read_to_string(&mut text);
        if !text.trim().is_empty() {
            let _ = dispatch(&text, expected.as_ref(), sender);
        }
    }
    Ok(())
}

/// Read `data:` lines until the reply we are waiting for shows up, then stop — do not wait for the stream to close.
fn stream_events(response: impl Read, expected: Option<&Value>, stop: &AtomicBool, sender: &Sender<StreamItem>) {
    let mut reader = BufReader::new(response);
    let mut line = Vec::new();
    let mut data: Vec<String> = Vec::new();
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(&['\r', '\n'][..]);
        if let Some(rest) = text.strip_prefix("data:") {
            data.push(rest.trim_start().to_string());
        } else if text.is_empty() && !data.is_empty() {
            let matched = dispatch(&data.join("\n"), expected, sender);
            data.clear();
            if matched {
                // The reply is in hand: the connection can be dropped mid-stream (`A-M8-05`).
                return;
            }
        }
    }
    if !data.is_empty() {
        let _ = dispatch(&data.join("\n"), expected, sender);
    }
}

/// Parse one SSE payload (a message or a batch) and hand every object over. Returns true when it held our reply.
fn dispatch(text: &str, expected: Option<&Value>, sender: &Sender<StreamItem>) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let messages: Vec<&Value> = match &parsed {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut matched = false;
    for message in messages {
        if !message.is_object() {
            continue;
        }
        matched = matched || is_reply(message, expected);
        if sender.send(StreamItem::Message(message.clone())).is_err() {
            return true;
        }
    }
    matched
}

/// A reply is an object without `method` whose `id` is the one we sent. Server requests/notifications do not count.
fn is_reply(message: &Value, expected: Option<&Value>) -> bool {
    match expected {
        Some(expected) => message.get("method").is_none() && message.get("id") == Some(expected),
        None => false,
    }
}

/// Python truthiness for a `nextCursor` value: `if not cursor: break` (`mcp.Client.request`). A non-string *truthy*
/// cursor is an error, a falsy one (null, "", 0, false, [], {}) ends the list.
fn is_empty_cursor(cursor: &Value) -> bool {
    match cursor {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64().map(|value| value == 0.0).unwrap_or(false),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}

// ---- client ----------------------------------------------------------- //

/// One JSON-RPC session over a transport (`mcp.Http.send`).
pub struct Client {
    name: String,
    timeout: Duration,
    next_id: u64,
    transport: Box<dyn Transport>,
}

impl Client {
    /// Open a transport for `server`. Nothing is spoken yet: the handshake is [`Client::initialize`].
    pub fn open(server: &Server) -> Result<Client, McpError> {
        let timeout = server.timeout.unwrap_or_else(|| Duration::from_secs_f64(TIMEOUT_S));
        let transport: Box<dyn Transport> = match (&server.url, &server.command) {
            (Some(url), _) if !url.is_empty() => Box::new(Http::new(server, timeout)),
            (_, Some(argv)) if !argv.is_empty() => Box::new(Stdio::spawn(server)?),
            _ => {
                return Err(McpError::Protocol(
                    "the server has neither a command nor a url".to_string(),
                ))
            }
        };
        Ok(Client {
            name: server.name.clone(),
            timeout,
            next_id: 0,
            transport,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The stdio server's pid, when there is one.
    pub fn process_id(&self) -> Option<u32> {
        self.transport.process_id()
    }

    /// Whether the stdio child still runs. A persistent daemon uses this to exit when the child dies while idle.
    pub fn process_alive(&mut self) -> bool {
        self.transport.process_alive()
    }

    /// `initialize` then `notifications/initialized` (`mcp.Http._take`).
    pub fn initialize(&mut self) -> Result<Handshake, McpError> {
        let hello = self.request(
            "initialize",
            Some(json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": {"name": "freehand", "version": CLIENT_VERSION},
            })),
        )?;
        let version = hello
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(PROTOCOL)
            .to_string();
        // HTTP then echoes the negotiated version on every later request (`mcp.Client.request`).
        self.transport.set_version(&version);
        self.transport
            .send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(Handshake {
            protocol_version: version,
            server_info: hello.get("serverInfo").cloned().unwrap_or(Value::Null),
        })
    }

    /// Send a request and wait for *its* reply, answering the server's own requests on the way (`mcp.Client.request`).
    pub fn request(&mut self, method: &str, params: Option<Value>) -> Result<Value, McpError> {
        self.next_id += 1;
        let wanted = json!(self.next_id);
        let mut message = json!({"jsonrpc": "2.0", "id": wanted, "method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        self.transport.send(&message)?;
        loop {
            let reply = self.transport.receive(self.timeout)?;
            if reply.get("method").is_some() {
                // The server's own request or notification, not our answer. Answer a request, ignore a
                // notification, and keep waiting (`mcp.Client.request`).
                if let Some(id) = reply.get("id").filter(|id| !id.is_null()).cloned() {
                    let answer = if reply.get("method").and_then(Value::as_str) == Some("ping") {
                        json!({"jsonrpc": "2.0", "id": id, "result": {}})
                    } else {
                        json!({"jsonrpc": "2.0", "id": id,
                               "error": {"code": -32601, "message": "not supported by this client"}})
                    };
                    self.transport.send(&answer)?;
                }
                continue;
            }
            if reply.get("id") != Some(&wanted) {
                continue;
            }
            if let Some(error) = reply.get("error").filter(|error| !error.is_null()) {
                // Keep the code: `-32601` must reach the caller unchanged (`A-M8-05`).
                return Err(McpError::Rpc {
                    code: error.get("code").and_then(Value::as_i64),
                    message: rpc_message(error),
                });
            }
            return Ok(match reply.get("result") {
                Some(result) if result.is_object() => result.clone(),
                _ => json!({}),
            });
        }
    }

    /// `tools/list` (`mcp.PersistentClient.tools`): follow `nextCursor` to the end. A cursor that is not a string, or one that
    /// repeats, is a protocol error; 50 pages without the list ending is an incomplete list, never a truncated one.
    pub fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
        let mut found = Vec::new();
        let mut cursor: Option<Value> = None;
        let mut cursors: HashSet<String> = HashSet::new();
        let mut finished = false;
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map(|cursor| json!({ "cursor": cursor }));
            let page = self.request("tools/list", params)?;
            if let Some(tools) = page.get("tools").and_then(Value::as_array) {
                for tool in tools {
                    if tool.is_object() && tool.get("name").is_some() {
                        found.push(tool.clone());
                    }
                }
            }
            let next = page.get("nextCursor");
            if next.map(is_empty_cursor).unwrap_or(true) {
                finished = true;
                break;
            }
            let Some(next) = next.and_then(Value::as_str) else {
                return Err(McpError::Protocol(
                    "the server returned an invalid or repeated tools/list cursor".to_string(),
                ));
            };
            if !cursors.insert(next.to_string()) {
                return Err(McpError::Protocol(
                    "the server returned an invalid or repeated tools/list cursor".to_string(),
                ));
            }
            cursor = Some(Value::String(next.to_string()));
        }
        // `for … else` (`mcp.Client.tools`): reaching the cap with the list still open is a failure, not a short list.
        if !finished {
            return Err(McpError::Protocol(
                "the server's tool list exceeded 50 pages; the list is incomplete".to_string(),
            ));
        }
        Ok(found)
    }

    /// `tools/call` (`mcp.PersistentClient.tools`).
    pub fn call_tool(&mut self, tool: &str, arguments: Value) -> Result<Value, McpError> {
        self.request("tools/call", Some(json!({ "name": tool, "arguments": arguments })))
    }

    /// Close the transport. Safe to call more than once; `Drop` does it too.
    pub fn close(&mut self) {
        self.transport.close();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.transport.close();
    }
}

// ---- entry points ----------------------------------------------------- //

/// Run the `initialize` / `initialized` handshake.
pub fn handshake(server: &Server) -> Result<Handshake, ExtrasError> {
    let mut client = Client::open(server)?;
    let result = client.initialize();
    client.close();
    result.map_err(ExtrasError::from)
}

/// `tools/list`, following `nextCursor` to the end.
pub fn list_tools(server: &Server) -> Result<Vec<Value>, ExtrasError> {
    let mut client = Client::open(server)?;
    let result = (|| -> Result<Vec<Value>, McpError> {
        client.initialize()?;
        client.list_tools()
    })();
    client.close();
    result.map_err(ExtrasError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dollar_names_expand_and_unset_ones_become_nothing() {
        std::env::set_var("FH_MCP_TEST_NAME", "alice");
        assert_eq!(expand("hi ${FH_MCP_TEST_NAME}!"), "hi alice!");
        assert_eq!(expand("hi ${FH_MCP_TEST_UNSET}!"), "hi !");
        assert_eq!(expand("${1BAD}"), "${1BAD}");
        assert_eq!(expand("plain"), "plain");
    }
}
