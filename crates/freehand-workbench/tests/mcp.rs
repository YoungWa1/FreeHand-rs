//! `A-M8-05`: the MCP client against local fake servers — handshake, pagination, `-32601`, and both transports.
//!
//! No test reaches the network. The stdio servers are a Python script driven from stdin; the HTTP servers are a
//! `TcpListener` serving hand-written HTTP/1.1 here, so a test can hold an event stream open and prove the client
//! stops reading as soon as it has its reply.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use freehand_workbench::mcp::{self, Client, McpError, Server, PROTOCOL};
use serde_json::{json, Value};

// ---- the fake stdio server -------------------------------------------- //

/// One script, several behaviours: `FH_FAKE_MODE` picks the one a test wants. Every message it receives is
/// appended to `FH_FAKE_LOG` as one JSON line, which is what the assertions read.
const FAKE_SERVER: &str = r#"
import json, os, subprocess, sys, time

MODE = os.environ.get("FH_FAKE_MODE", "basic")
LOG = os.environ.get("FH_FAKE_LOG")
pages = 0


def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def log(entry):
    if LOG:
        with open(LOG, "a", encoding="utf-8") as handle:
            handle.write(json.dumps(entry) + "\n")


def reply(mid, result):
    send({"jsonrpc": "2.0", "id": mid, "result": result})


sys.stderr.write("starting up\n")
sys.stderr.flush()

if os.environ.get("FH_FAKE_GRANDCHILD"):
    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(3600)"])
    log({"grandchild": child.pid})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    message = json.loads(line)
    log(message)
    method = message.get("method")
    params = message.get("params") or {}
    mid = message.get("id")
    if MODE == "die":
        sys.stderr.write("missing API key\n")
        sys.stderr.flush()
        sys.exit(3)
    if MODE == "timeout":
        continue
    if MODE == "nonobject-timeout":
        # Valid JSON that is not an object is not a message (`mcp.Stdio._read`): it belongs to the errors, not the inbox.
        sys.stdout.write("42\n\"text\"\n")
        sys.stdout.flush()
        continue
    if MODE == "close-stdout":
        # The pipe closes while the process lives: not the same failure as an exited server (`mcp.Stdio.send`).
        os.close(1)
        time.sleep(3600)
    if method == "initialize":
        reply(mid, {"protocolVersion": params.get("protocolVersion"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake", "version": "1"}})
    elif method == "notifications/initialized":
        if MODE == "sleep":
            time.sleep(3600)
    elif MODE == "timeout":
        pass
    elif method == "tools/list":
        if MODE == "pagination":
            if not params.get("cursor"):
                reply(mid, {"nextCursor": "page-2", "tools": [
                    {"name": "echo", "description": "Say it back.\nSecond line."},
                    {"description": "no name, so the client drops it"}]})
            else:
                reply(mid, {"tools": [{"name": "fail", "description": "Always fails."}]})
        elif MODE == "endless" or MODE == "repeated":
            reply(mid, {"nextCursor": "again", "tools": [{"name": "t"}]})
        elif MODE == "invalid-cursor":
            reply(mid, {"nextCursor": 5, "tools": [{"name": "t"}]})
        elif MODE in ("fifty-pages-closed", "fifty-pages-open"):
            pages += 1
            if MODE == "fifty-pages-open" or pages < 50:
                reply(mid, {"nextCursor": "page-" + str(pages), "tools": [{"name": "t" + str(pages)}]})
            else:
                reply(mid, {"tools": [{"name": "t" + str(pages)}]})
        else:
            reply(mid, {"tools": [{"name": "echo", "description": "Say it back."}]})
    elif method == "tools/call":
        if MODE == "serverrequest":
            send({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "working"}})
            send({"jsonrpc": "2.0", "id": "srv-1", "method": "roots/list"})
            log({"answer": json.loads(sys.stdin.readline())})
        arguments = params.get("arguments") or {}
        reply(mid, {"content": [{"type": "text", "text": str(arguments.get("text", ""))}]})
    elif MODE == "unknown":
        send({"jsonrpc": "2.0", "id": mid,
              "error": {"code": -32601, "message": "Method not found: " + str(method)}})
    else:
        send({"jsonrpc": "2.0", "id": mid,
              "error": {"code": -32601, "message": "Method not found: " + str(method)}})
"#;

fn python() -> &'static PathBuf {
    static FOUND: OnceLock<PathBuf> = OnceLock::new();
    FOUND.get_or_init(|| {
        // `FREEHAND_TEST_PYTHON` may name either a virtualenv directory (the usual shape) or the interpreter itself,
        // and it comes first: on a machine whose workspace `.venv` inherited a low-integrity label it cannot write
        // `%TEMP%`, and the override is then the only usable interpreter (`docs/07-reconciliation.md` 第 170 条).
        let mut interpreters: Vec<PathBuf> = Vec::new();
        let mut venvs: Vec<PathBuf> = Vec::new();
        if let Ok(path) = std::env::var("FREEHAND_TEST_PYTHON") {
            let path = PathBuf::from(path);
            if path.is_file() {
                interpreters.push(path);
            } else {
                venvs.push(path);
            }
        }
        // The workspace and the upstream checkout are siblings; a `.venv` next to either is the usual one.
        let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        if let Some(workspace) = crate_dir.parent().and_then(Path::parent) {
            venvs.push(workspace.join(".venv"));
            if let Some(sibling) = workspace.parent() {
                venvs.push(sibling.join("FreeHand").join(".venv"));
            }
        }
        let interpreters: Vec<PathBuf> = interpreters
            .into_iter()
            .chain(
                venvs
                    .into_iter()
                    .flat_map(|venv| [venv.join("Scripts").join("python.exe"), venv.join("bin").join("python")]),
            )
            .chain([PathBuf::from("python"), PathBuf::from("python3"), PathBuf::from("py")])
            .collect();
        for candidate in interpreters {
            let mut probe = Command::new(&candidate);
            probe.args(["-c", "print(1)"]);
            if let Ok(output) = probe.output() {
                if output.status.success() {
                    return candidate;
                }
            }
        }
        panic!("no python interpreter for the fake MCP server; set FREEHAND_TEST_PYTHON");
    })
}

fn temp_dir(label: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("freehand-mcp-{}-{label}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn write_fake_server(dir: &Path) {
    std::fs::write(dir.join("fake_mcp.py"), FAKE_SERVER).expect("write fake server");
}

fn fake_stdio(dir: &Path, mode: &str) -> Server {
    let log = dir.join("log.jsonl");
    let mut server = Server::stdio(
        "fake",
        vec![
            python().to_string_lossy().to_string(),
            dir.join("fake_mcp.py").to_string_lossy().to_string(),
        ],
    );
    server.env.insert("FH_FAKE_MODE".to_string(), mode.to_string());
    server
        .env
        .insert("FH_FAKE_LOG".to_string(), log.to_string_lossy().to_string());
    server.timeout = Some(Duration::from_secs(10));
    server
}

fn read_log(dir: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(dir.join("log.jsonl")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn wait_for<T>(mut check: impl FnMut() -> Option<T>, limit: Duration) -> Option<T> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(found) = check() {
            return Some(found);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        match Command::new("tasklist").args(["/FI", &filter, "/NH"]).output() {
            Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
            Err(_) => false,
        }
    }
    #[cfg(unix)]
    {
        Command::new("sh")
            .arg("-c")
            .arg(format!("kill -0 {pid} 2>/dev/null"))
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

// ---- stdio tests ------------------------------------------------------ //

#[test]
fn stdio_handshake_sends_initialize_then_initialized() {
    let dir = temp_dir("handshake");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "basic");

    let handshake = mcp::handshake(&server).expect("handshake over stdio");

    assert_eq!(handshake.protocol_version, PROTOCOL);
    assert_eq!(handshake.server_info["name"], "fake");
    assert_eq!(handshake.server_info["version"], "1");
    let log = read_log(&dir);
    assert_eq!(log[0]["method"], "initialize");
    assert_eq!(log[0]["params"]["protocolVersion"], PROTOCOL);
    assert_eq!(log[0]["params"]["clientInfo"]["name"], "freehand");
    assert_eq!(log[1]["method"], "notifications/initialized");
    assert!(log[1].get("id").is_none(), "initialized must be a notification");
}

#[test]
fn stdio_pagination_follows_next_cursor() {
    let dir = temp_dir("pagination");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "pagination");

    let tools = mcp::list_tools(&server).expect("tools/list over stdio");

    let names: Vec<&str> = tools.iter().filter_map(|tool| tool["name"].as_str()).collect();
    assert_eq!(names, ["echo", "fail"], "both pages, and the nameless tool dropped");
    let log = read_log(&dir);
    let pages: Vec<&Value> = log.iter().filter(|entry| entry["method"] == "tools/list").collect();
    assert_eq!(pages.len(), 2);
    assert!(pages[0].get("params").is_none(), "the first page carries no cursor");
    assert_eq!(pages[1]["params"]["cursor"], "page-2");
}

/// `mcp.Client.tools`: a cursor that repeats is an error, not a reason to follow it forever.
#[test]
fn stdio_repeated_cursor_is_a_protocol_error() {
    let dir = temp_dir("endless");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "endless");

    let error = mcp::list_tools(&server).expect_err("a repeated cursor is refused");

    assert_eq!(
        error.to_string(),
        "the server returned an invalid or repeated tools/list cursor"
    );
    let requests = read_log(&dir)
        .iter()
        .filter(|entry| entry["method"] == "tools/list")
        .count();
    assert_eq!(
        requests, 2,
        "the second page answers the same cursor and the client stops"
    );
}

/// `mcp.Client.tools`: a truthy cursor that is not a string is invalid.
#[test]
fn stdio_non_string_cursor_is_a_protocol_error() {
    let dir = temp_dir("invalid-cursor");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "invalid-cursor");

    let error = mcp::list_tools(&server).expect_err("a number is not a cursor");
    assert_eq!(
        error.to_string(),
        "the server returned an invalid or repeated tools/list cursor"
    );
}

/// `for … else` (`mcp.Client.tools`): 50 pages that end on the 50th are a complete list.
#[test]
fn stdio_fifty_pages_ending_on_the_last_one_succeeds() {
    let dir = temp_dir("fifty-closed");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "fifty-pages-closed");

    let tools = mcp::list_tools(&server).expect("50 pages, the last one without a cursor");
    assert_eq!(tools.len(), 50);
    let requests = read_log(&dir)
        .iter()
        .filter(|entry| entry["method"] == "tools/list")
        .count();
    assert_eq!(requests, mcp::MAX_PAGES);
}

/// `for … else` (`mcp.Client.tools`): a cursor *on* the 50th page means the list is incomplete, and that is an error
/// rather than the silently truncated list this port used to return.
#[test]
fn stdio_fifty_pages_still_open_is_an_incomplete_list_error() {
    let dir = temp_dir("fifty-open");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "fifty-pages-open");

    let error = mcp::list_tools(&server).expect_err("the cap was reached with a cursor left");
    assert_eq!(
        error.to_string(),
        "the server's tool list exceeded 50 pages; the list is incomplete"
    );
    let requests = read_log(&dir)
        .iter()
        .filter(|entry| entry["method"] == "tools/list")
        .count();
    assert_eq!(requests, mcp::MAX_PAGES);
}

/// `mcp.Client.request`: stdout lines that parse to a non-object are errors, not messages, so they do not satisfy a
/// request — and they are quoted when the request then times out.
#[test]
fn stdio_non_object_stdout_is_not_a_message() {
    let dir = temp_dir("nonobject");
    write_fake_server(&dir);
    let mut server = fake_stdio(&dir, "nonobject-timeout");
    server.timeout = Some(Duration::from_millis(200));

    let error = mcp::handshake(&server).expect_err("nothing answers the initialize request");

    let text = error.to_string();
    assert!(text.contains("no answer from the server in 0.2 seconds"), "got: {text}");
    assert!(text.contains("it said:"), "the non-object lines are errors: {text}");
    assert!(text.contains("42") && text.contains("text"), "got: {text}");
}

/// `mcp.Stdio.send`: stdout closing while the process lives is `the server closed its output before replying`,
/// decided within `min(timeout, 0.1)` seconds, not after a five-second reap.
#[test]
fn stdio_closed_output_while_alive_is_reported_quickly() {
    let dir = temp_dir("close-stdout");
    write_fake_server(&dir);
    let mut server = fake_stdio(&dir, "close-stdout");
    server.timeout = Some(Duration::from_secs(10));

    let mut client = Client::open(&server).expect("spawn");
    let started = Instant::now();
    let error = client.initialize().expect_err("stdout closes");
    let elapsed = started.elapsed();
    // Closing the client waits for the sleeping process tree, which is a separate, bounded step; it stays open
    // for the second call below.

    // `said()` appends the stderr tail when there is one (`mcp.PersistentClient.call`); the sentence itself is the contract.
    let text = error.to_string();
    assert!(
        text.starts_with("the server closed its output before replying"),
        "got: {text}"
    );
    assert!(text.contains("starting up"), "the stderr tail is quoted: {text}");
    assert!(elapsed < Duration::from_secs(1), "bounded by 0.1 s, took {elapsed:?}");

    // `mcp.PersistentClient.call`: the end-of-stream marker is put back, so the *next* call fails at once too instead of
    // waiting out its ten-second timeout on an empty channel.
    let again = Instant::now();
    let error = client.initialize().expect_err("still closed");
    let again = again.elapsed();
    drop(client);
    assert!(
        error
            .to_string()
            .starts_with("the server closed its output before replying"),
        "got: {error}"
    );
    assert!(again < Duration::from_secs(1), "the marker is put back, took {again:?}");
}

#[test]
fn stdio_unknown_method_keeps_the_minus_32601_code() {
    let dir = temp_dir("unknown");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "unknown");

    let mut client = Client::open(&server).expect("spawn");
    client.initialize().expect("handshake");
    let error = client
        .request("resources/list", None)
        .expect_err("must be an error reply");

    assert!(matches!(error, McpError::Rpc { .. }));
    assert_eq!(error.rpc_code(), Some(-32601), "the code reaches the caller unchanged");
    assert!(error.to_string().contains("Method not found: resources/list"));
}

#[test]
fn stdio_server_requests_are_refused_with_minus_32601_and_the_wait_continues() {
    let dir = temp_dir("server-request");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "serverrequest");

    let mut client = Client::open(&server).expect("spawn");
    client.initialize().expect("handshake");
    let result = client.call_tool("echo", json!({"text": "hi"})).expect("call");

    assert_eq!(result["content"][0]["text"], "hi");
    let answer = read_log(&dir)
        .into_iter()
        .find(|entry| entry.get("answer").is_some())
        .expect("the server's own request was answered");
    assert_eq!(answer["answer"]["id"], "srv-1");
    assert_eq!(answer["answer"]["error"]["code"], -32601);
}

#[test]
fn stdio_drop_kills_the_whole_process_tree() {
    let dir = temp_dir("kill");
    write_fake_server(&dir);
    let mut server = fake_stdio(&dir, "sleep");
    server.env.insert("FH_FAKE_GRANDCHILD".to_string(), "1".to_string());

    let mut client = Client::open(&server).expect("spawn");
    client.initialize().expect("handshake");
    let pid = client.process_id().expect("a stdio server has a pid");
    let grandchild = wait_for(
        || {
            read_log(&dir)
                .into_iter()
                .find_map(|entry| entry["grandchild"].as_u64())
                .map(|found| found as u32)
        },
        Duration::from_secs(5),
    )
    .expect("the fake server reports its own child");
    assert!(process_alive(pid));
    assert!(process_alive(grandchild));

    let started = Instant::now();
    drop(client);
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "close must be bounded, not wait on a sleeping server"
    );

    let gone = wait_for(|| (!process_alive(pid)).then_some(()), Duration::from_secs(5));
    assert!(gone.is_some(), "the server process {pid} survived the client");
    let gone = wait_for(|| (!process_alive(grandchild)).then_some(()), Duration::from_secs(5));
    assert!(
        gone.is_some(),
        "the grandchild process {grandchild} survived: the process group was not killed"
    );
}

#[test]
fn stdio_spawn_failure_is_reported() {
    let dir = temp_dir("spawn");
    let missing = dir.join("no-such-command");
    let server = Server::stdio("gone", vec![missing.to_string_lossy().to_string()]);

    let error = match Client::open(&server) {
        Ok(_) => panic!("a missing program cannot start"),
        Err(error) => error,
    };

    assert!(matches!(error, McpError::Start { .. }));
    assert!(error.to_string().contains("could not start"));
}

#[test]
fn stdio_a_dead_server_reports_its_exit_status_and_stderr() {
    let dir = temp_dir("die");
    write_fake_server(&dir);
    let server = fake_stdio(&dir, "die");

    let error = mcp::handshake(&server).expect_err("the server exits");

    let text = error.to_string();
    assert!(text.contains("the server stopped (exit status 3)"), "got: {text}");
    assert!(text.contains("missing API key"), "got: {text}");
}

#[test]
fn stdio_timeout_is_bounded() {
    let dir = temp_dir("timeout");
    write_fake_server(&dir);
    let mut server = fake_stdio(&dir, "timeout");
    server.timeout = Some(Duration::from_millis(150));

    let error = mcp::handshake(&server).expect_err("the server never answers");

    let text = error.to_string();
    assert!(
        text.contains("no answer from the server in 0.15 seconds"),
        "got: {text}"
    );
}

// ---- the fake Streamable HTTP server ---------------------------------- //

#[derive(Clone)]
struct HttpResponse {
    status: u16,
    content_type: String,
    session: Option<String>,
    extra: Vec<(String, String)>,
    body: Vec<u8>,
    hold: Option<Duration>,
}

impl HttpResponse {
    fn json(body: Value) -> HttpResponse {
        HttpResponse {
            status: 200,
            content_type: "application/json".to_string(),
            session: None,
            extra: Vec::new(),
            body: body.to_string().into_bytes(),
            hold: None,
        }
    }

    fn sse(events: &[Value]) -> HttpResponse {
        let body: String = events
            .iter()
            .map(|event| format!("event: message\ndata: {event}\n\n"))
            .collect();
        HttpResponse {
            status: 200,
            content_type: "text/event-stream".to_string(),
            session: None,
            extra: Vec::new(),
            body: body.into_bytes(),
            hold: None,
        }
    }

    fn empty(status: u16) -> HttpResponse {
        HttpResponse {
            status,
            content_type: "application/json".to_string(),
            session: None,
            extra: Vec::new(),
            body: Vec::new(),
            hold: None,
        }
    }

    fn with_session(mut self, session: &str) -> HttpResponse {
        self.session = Some(session.to_string());
        self
    }

    fn with_content_type(mut self, kind: &str) -> HttpResponse {
        self.content_type = kind.to_string();
        self
    }

    fn holding(mut self, hold: Duration) -> HttpResponse {
        self.hold = Some(hold);
        self
    }
}

#[derive(Clone, Debug)]
struct HttpRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
}

struct FakeHttp {
    url: String,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl FakeHttp {
    fn start<F>(handler: F) -> FakeHttp
    where
        F: Fn(&HttpRequest) -> HttpResponse + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a fake server");
        let address = listener.local_addr().expect("local address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let handler = Arc::new(handler);
        // Detached: the listener dies with the test process. Each connection is one request (`Connection: close`).
        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(mut stream) = incoming else { break };
                let seen = Arc::clone(&seen);
                let handler = Arc::clone(&handler);
                thread::spawn(move || serve(&mut stream, &seen, &*handler));
            }
        });
        FakeHttp {
            url: format!("http://{address}/mcp"),
            requests,
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().map(|guard| guard.clone()).unwrap_or_default()
    }
}

fn serve(stream: &mut TcpStream, seen: &Arc<Mutex<Vec<HttpRequest>>>, handler: &dyn Fn(&HttpRequest) -> HttpResponse) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some(request) = read_request(stream) else {
        return;
    };
    let response = handler(&request);
    // Record before answering, so a test that polls `requests` never depends on the client's read finishing.
    if let Ok(mut guard) = seen.lock() {
        guard.push(request);
    }
    write_response(stream, &response);
}

fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    if line.trim().is_empty() {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = BTreeMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let trimmed = header.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(HttpRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}

fn write_chunk(stream: &mut TcpStream, data: &[u8]) {
    let _ = write!(stream, "{:x}\r\n", data.len());
    let _ = stream.write_all(data);
    let _ = stream.write_all(b"\r\n");
}

fn write_response(stream: &mut TcpStream, response: &HttpResponse) {
    let reason = match response.status {
        200 => "OK",
        202 => "Accepted",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\n",
        response.status, reason, response.content_type
    );
    if let Some(session) = &response.session {
        head.push_str(&format!("Mcp-Session-Id: {session}\r\n"));
    }
    for (name, value) in &response.extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(hold) = response.hold {
        // Chunked on purpose: the body has no end until the terminal chunk, which is exactly the "server keeps the
        // stream open" case the audit complained about.
        head.push_str("Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(head.as_bytes());
        write_chunk(stream, &response.body);
        let _ = stream.flush();
        thread::sleep(hold);
        let _ = stream.write_all(b"0\r\n\r\n");
        let _ = stream.flush();
    } else {
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            response.body.len()
        ));
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&response.body);
        let _ = stream.flush();
    }
}

fn basic_http_handler(request: &HttpRequest) -> HttpResponse {
    let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    match body["method"].as_str().unwrap_or("") {
        // A mixed-case media type: the client has to compare it case-insensitively to find the events.
        "initialize" => HttpResponse::sse(&[json!({"jsonrpc": "2.0", "id": id, "result": {
            "protocolVersion": "2024-11-05", "capabilities": {}, "serverInfo": {"name": "http-fake", "version": "2"},
        }})])
        .with_session("s-1")
        .with_content_type("Text/Event-Stream; charset=utf-8"),
        "notifications/initialized" => HttpResponse::empty(202),
        "tools/list" => HttpResponse::json(json!({"jsonrpc": "2.0", "id": id,
            "result": {"tools": [{"name": "search", "description": "Search the docs."}]}})),
        _ => HttpResponse::empty(404),
    }
}

fn http_server(fake: &FakeHttp, timeout: Duration) -> Server {
    let mut server = Server::http("fake", fake.url.clone());
    server.timeout = Some(timeout);
    server
}

// ---- HTTP tests ------------------------------------------------------- //

#[test]
fn http_handshake_is_case_insensitive_and_keeps_session_and_version_headers() {
    let fake = FakeHttp::start(basic_http_handler);
    let server = http_server(&fake, Duration::from_secs(5));

    let mut client = Client::open(&server).expect("open");
    let handshake = client.initialize().expect("handshake over HTTP");
    assert_eq!(handshake.protocol_version, "2024-11-05");
    assert_eq!(handshake.server_info["name"], "http-fake");

    let tools = client.list_tools().expect("tools/list over HTTP");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "search");
    client.close();

    let requests = fake.requests();
    let list = requests
        .iter()
        .find(|request| request.body.contains("\"tools/list\""))
        .expect("the tools/list POST was seen");
    assert_eq!(list.headers.get("mcp-session-id").map(String::as_str), Some("s-1"));
    assert_eq!(
        list.headers.get("mcp-protocol-version").map(String::as_str),
        Some("2024-11-05")
    );
}

#[test]
fn http_stops_reading_as_soon_as_the_matching_reply_arrives() {
    let fake = FakeHttp::start(|request| {
        let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        match body["method"].as_str().unwrap_or("") {
            "initialize" => HttpResponse::json(json!({"jsonrpc": "2.0", "id": id,
                "result": {"protocolVersion": PROTOCOL, "capabilities": {}}})),
            "notifications/initialized" => HttpResponse::empty(202),
            "tools/call" => HttpResponse::sse(&[
                json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}}),
                json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "early"}]}}),
            ])
            .holding(Duration::from_secs(5)),
            _ => HttpResponse::empty(404),
        }
    });
    let server = http_server(&fake, Duration::from_secs(4));
    let mut client = Client::open(&server).expect("open");
    client.initialize().expect("handshake");

    let started = Instant::now();
    let result = client
        .call_tool("slow", json!({}))
        .expect("the reply is there before the stream ends");
    let elapsed = started.elapsed();
    client.close();

    assert_eq!(result["content"][0]["text"], "early");
    assert!(
        elapsed < Duration::from_millis(1500),
        "waited {elapsed:?}: the client read the event stream to its end instead of stopping at the reply"
    );
}

#[test]
fn http_close_sends_delete_with_the_session_id() {
    let fake = FakeHttp::start(basic_http_handler);
    let server = http_server(&fake, Duration::from_secs(5));

    let mut client = Client::open(&server).expect("open");
    client.initialize().expect("handshake");
    client.close();

    let seen = wait_for(
        || {
            fake.requests()
                .into_iter()
                .find(|request| request.method == "DELETE" && request.path == "/mcp")
                .map(|request| request.headers.get("mcp-session-id").cloned())
        },
        Duration::from_secs(3),
    )
    .expect("closing must DELETE the session");
    assert_eq!(seen.as_deref(), Some("s-1"));
}

#[test]
fn http_error_status_carries_the_detail() {
    let fake = FakeHttp::start(|_| HttpResponse {
        status: 500,
        content_type: "application/json".to_string(),
        session: None,
        extra: Vec::new(),
        body: b"boom".to_vec(),
        hold: None,
    });
    let server = http_server(&fake, Duration::from_secs(5));

    let error = mcp::handshake(&server).expect_err("a 500 is not a handshake");

    assert!(
        error.to_string().contains("the server answered HTTP 500: boom"),
        "got: {error}"
    );
}

#[test]
fn http_unreachable_server_is_reported() {
    let mut server = Server::http("dead", "http://127.0.0.1:1/mcp");
    // A refused connection on Windows can take a couple of seconds to surface; keep the bound above that.
    server.timeout = Some(Duration::from_secs(6));

    let error = mcp::handshake(&server).expect_err("nothing listens there");

    assert!(
        error.to_string().contains("could not reach http://127.0.0.1:1/mcp"),
        "got: {error}"
    );
}
