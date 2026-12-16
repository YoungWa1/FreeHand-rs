//! M3 end-to-end: a **real local fake provider** (a TCP server on 127.0.0.1) drives the **real `Agent` loop**.
//!
//! This file exists because the M3 criteria are runtime facts, and a `ModelClient` stub that returns a value does not
//! prove them. Here the only thing replaced is the remote service: the request is built by the production Chat send
//! layer, encoded by the production JSON writer, sent over a real socket to a scripted SSE server, parsed by the
//! production stream reader, and the resulting reply is digested and appended by the production turn loop.
//!
//! * `A-M3-01/02/03/04/05` — one fixed headless run against the fake provider, compared with the fixture the *Python*
//!   runtime wrote (`tools/m3_parity/make_golden.py`): `transcript.json` byte for byte, `transcript_sha` against those
//!   bytes, `log/result.md` as `# {status}\n\n{summary}\n`, the journal line by line (key set + normalised values),
//!   and the meta counters.
//! * `A-M3-09/10` — a command that is really running is cancelled from *outside* the loop: the test waits until the
//!   shell and its grandchild are visible to `tasklist`, cancels, and then proves the whole tree is gone, the turn
//!   ended as cancelled (or as a crash in headless mode), `bash_calls` was not incremented, and no output reached the
//!   model. The wall-clock check (`returned - started` far below the command's own sleep) is the second half of the
//!   proof: the turn did not wait for the command to finish by itself.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::turn::{digest_with, Digest, ModelClient, ModelFailure, ModelReply};
use freehand_providers::convert::Api;
use freehand_providers::provider::Provider;
use freehand_providers::send::{send, ReqwestHttp, SendConfig};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

// ---------------------------------------------------------------------------------------------------------------------
// scratch directories

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-e2e-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("headless")
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture_dir().join(name)).unwrap_or_else(|error| {
        panic!("fixture {name} is missing ({error}); regenerate it with tools/m3_parity/make_golden.py")
    })
}

fn fixture_text(name: &str) -> String {
    String::from_utf8(fixture_bytes(name)).unwrap_or_else(|error| panic!("fixture {name} is not UTF-8: {error}"))
}

fn fixture_json(name: &str) -> Value {
    serde_json::from_slice(&fixture_bytes(name)).unwrap_or_else(|error| panic!("fixture {name} is not JSON: {error}"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn assert_bytes_equal(what: &str, expected: &[u8], actual: &[u8]) {
    if expected == actual {
        return;
    }
    let at = expected
        .iter()
        .zip(actual.iter())
        .position(|(left, right)| left != right)
        .unwrap_or(expected.len().min(actual.len()));
    let start = at.saturating_sub(120);
    panic!(
        "{what} differs at byte {at} (expected {} bytes, got {}).\n--- expected ---\n{}\n--- actual ---\n{}",
        expected.len(),
        actual.len(),
        String::from_utf8_lossy(&expected[start..expected.len().min(at + 160)]),
        String::from_utf8_lossy(&actual[start..actual.len().min(at + 160)]),
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// the fake provider: a real TCP server, one scripted SSE body per request

struct FakeProvider {
    addr: SocketAddr,
    bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeProvider {
    /// Serve `scenes` in order, one per HTTP request. A request beyond the script is answered 500 so a test that
    /// accidentally asks for a third model call fails loudly instead of silently replaying an empty stream.
    fn start(scenes: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        listener.set_nonblocking(true).expect("non-blocking listener");
        let addr = listener.local_addr().expect("local addr");
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_bodies = Arc::clone(&bodies);
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut served = 0usize;
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).ok();
                        stream.set_read_timeout(Some(Duration::from_secs(20))).ok();
                        let body = read_http_body(&mut stream);
                        thread_bodies.lock().unwrap().push(body);
                        let scene = scenes.get(served).cloned();
                        served += 1;
                        match scene {
                            Some(scene) => write_sse(&mut stream, &scene),
                            None => write_error(&mut stream, 500, b"the fake provider script ran out"),
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            bodies,
            stop,
            thread: Some(thread),
        }
    }

    fn api_base(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    fn request_bodies(&self) -> Vec<Vec<u8>> {
        self.bodies.lock().unwrap().clone()
    }
}

impl Drop for FakeProvider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Read one HTTP request from `stream` and return its body. The Chat send layer closes the connection, so one
/// request per connection is all this server has to understand.
fn read_http_body(stream: &mut TcpStream) -> Vec<u8> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let read = stream.read(&mut chunk).expect("read the request");
        assert!(read > 0, "the client closed before finishing its headers");
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_lowercase();
    let length: usize = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map(|value| value.trim().parse().expect("a numeric content-length"))
        .unwrap_or(0);
    while buffer.len() < header_end + length {
        let read = stream.read(&mut chunk).expect("read the request body");
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    buffer[header_end..header_end + length].to_vec()
}

fn write_sse(stream: &mut TcpStream, body: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    stream.flush().unwrap();
}

fn write_error(stream: &mut TcpStream, status: u16, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    stream.flush().unwrap();
}

// ---------------------------------------------------------------------------------------------------------------------
// the live Chat client: production request building + production SSE parsing, over a real socket

struct LiveChat {
    tools: Vec<Value>,
}

impl ModelClient for LiveChat {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        let items = items.to_vec();
        let tools = self.tools.clone();
        let cfg = cfg.clone();
        Box::pin(async move {
            // `send` borrows a non-`Send` `&dyn HttpOnce` across the connection, exactly as in a live run; the
            // blocking-thread wrapper is what lets the production path keep its shape instead of being re-plumbed.
            let reply = tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a current-thread runtime");
                runtime.block_on(async move {
                    let send_cfg = SendConfig::new(Provider::Chat, cfg.clone());
                    let http = ReqwestHttp::new(cfg);
                    send(&items, &send_cfg, &tools, &http).await
                })
            })
            .await
            .expect("the request thread did not panic")
            .map_err(ModelFailure::from_model_error)?;
            Ok(reply.into())
        })
    }

    fn digest(&self, reply: &ModelReply, keep_reasoning: bool) -> Digest {
        digest_with(Api::Chat, reply, keep_reasoning)
    }

    fn user(&self, text: &str) -> Value {
        json!({"role": "user", "content": text})
    }

    fn note(&self, text: &str) -> Value {
        json!({"role": "user", "content": text})
    }

    fn tool_result(&self, call_id: Option<&str>, output: &str) -> Value {
        json!({"role": "tool", "tool_call_id": call_id, "content": output})
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-01/02/03/04/05: the fixed headless run, driven through a real socket

/// The fields A-M3-05 compares: every counter/identity field except the time fields (`t0`, `elapsed_s`,
/// `model_latency_s`, `throttle_wait_s`) and the per-run `session_id`. `transcript_sha` belongs with A-M3-02.
const META_FIELDS: [&str; 23] = [
    "turn",
    "status",
    "finish_summary",
    "model_calls",
    "input_tokens",
    "cached_tokens",
    "cache_write_tokens",
    "output_tokens",
    "reasoning_tokens",
    "cost_usd",
    "last_context_tokens",
    "throttle_waits",
    "tool_calls",
    "bash_calls",
    "patches",
    "images",
    "restarts",
    "crashes",
    "transcript_edits",
    "config_reloads",
    "prompt_reloads",
    "cost_known",
    "transcript_edit_pending",
];

fn journal(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .expect("the journal exists")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a journal line is JSON"))
        .collect()
}

/// `A-M3-04`'s normalisation: the fields that cannot be equal across two processes (wall-clock timestamps and
/// durations) and the absolute output path of a session. `latency_s` is deliberately **not** normalised: the loop's
/// clock is frozen at `t0`, so both sides must say `0.0` (the same rule `journal_parity.rs` enforces).
fn normalised(record: &Value) -> Value {
    let mut object = record.as_object().expect("a journal record").clone();
    for key in ["ts", "duration_s"] {
        if object.contains_key(key) {
            object.insert(key.to_string(), json!("<time>"));
        }
    }
    if let Some(Value::String(path)) = object.get("output") {
        if path.ends_with(".txt") {
            object.insert("output".to_string(), json!("<output>"));
        }
    }
    Value::Object(object)
}

fn keys(record: &Value) -> BTreeSet<String> {
    record.as_object().expect("a journal record").keys().cloned().collect()
}

#[tokio::test]
async fn a_local_fake_provider_headless_run_matches_the_golden_bytes() {
    let dir = TempDir::new("parity");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::copy(fixture_dir().join("task.md"), dir.path().join("task.md")).unwrap();

    // The fake provider replays the exact SSE bytes the Python runtime's fake server sent; only the socket differs.
    let provider = FakeProvider::start(vec![
        fixture_text("record/turn-1.response.sse"),
        fixture_text("record/turn-2.response.sse"),
    ]);

    let mut cfg = fixture_json("config.json");
    cfg["workdir"] = Value::String(work.display().to_string());
    cfg["api_base"] = Value::String(provider.api_base());
    cfg["prompt"] = Value::String(fixture_text("prompt.md").replace(
        "{transcript_path}",
        &dir.path().join("transcript.json").display().to_string(),
    ));

    let mut agent = Agent::open(dir.path(), cfg).expect("the session directory opens");
    agent.headless = true;
    let t0 = agent
        .meta
        .get("t0")
        .and_then(Value::as_f64)
        .expect("meta.t0 is a number");
    // `0.0 min elapsed` in the golden status line: freeze the loop's clock at t0 instead of comparing wall clocks.
    agent.clock = Some(Arc::new(move || t0));

    let client: Arc<dyn ModelClient> = Arc::new(LiveChat {
        tools: freehand_core::tool_specs("root"),
    });
    let outcome = agent.run(client).await;
    assert_eq!(outcome, RunOutcome::Done, "the scripted run must end in `done`");
    let summary = agent.last_summary.clone();
    agent
        .finish(&outcome, &summary)
        .expect("finish writes result.md, transcript and meta");

    // The provider really served both calls over the socket: this is not a recorded-bytes shortcut.
    let bodies = provider.request_bodies();
    assert_eq!(bodies.len(), 2, "exactly two requests reached the fake provider");
    let first: Value = serde_json::from_slice(&bodies[0]).expect("the first request body is JSON");
    let second: Value = serde_json::from_slice(&bodies[1]).expect("the second request body is JSON");
    assert_eq!(
        first["messages"].as_array().unwrap().len(),
        2,
        "the first request carries the system prompt and the task"
    );
    assert!(
        second["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["role"] == "tool"),
        "the second request carries the scripted tool result"
    );

    let actual_transcript = std::fs::read(dir.path().join("transcript.json")).unwrap();
    let golden_transcript = fixture_bytes("transcript.json");

    // A-M3-01: transcript.json, byte for byte — including the `1e-05` / `1e+16` spellings in the tool arguments.
    assert_bytes_equal("A-M3-01 transcript.json", &golden_transcript, &actual_transcript);
    let transcript_text = String::from_utf8(actual_transcript.clone()).unwrap();
    for needle in ["probe\\\": 1e-05", "big\\\": 1e+16"] {
        assert!(
            transcript_text.contains(needle),
            "A-M3-01: the float spelling {needle} must survive the socket round trip"
        );
    }

    // A-M3-02: `transcript_sha` is sha256 of exactly the bytes written.
    let actual_meta: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join(".state").join("meta.json")).unwrap())
            .expect("meta.json is JSON");
    assert_eq!(
        actual_meta.get("transcript_sha").and_then(Value::as_str),
        Some(sha256_hex(&actual_transcript).as_str()),
        "A-M3-02: meta.transcript_sha must be the sha256 of transcript.json's bytes"
    );
    assert_eq!(
        actual_meta.get("transcript_sha").and_then(Value::as_str),
        Some(sha256_hex(&golden_transcript).as_str()),
        "A-M3-02: the same run must also reproduce the golden sha"
    );

    // A-M3-03: `log/result.md` is exactly `# {status}\n\n{summary}\n`.
    let result = std::fs::read(dir.path().join("log").join("result.md")).expect("result.md exists");
    let expected_result = format!("# done\n\n{summary}\n");
    assert_eq!(
        String::from_utf8(result.clone()).unwrap(),
        expected_result,
        "A-M3-03: result.md must be `# status` + blank line + summary + newline"
    );
    assert_bytes_equal("A-M3-03 result.md", &fixture_bytes("result.md"), &result);

    // A-M3-04: the journal line for line — same key set per line, same order of events, equal values after
    // normalising only the clock and the session's absolute output path.
    let actual_journal = journal(dir.path());
    let golden_journal: Vec<Value> = fixture_text("journal.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a golden journal line"))
        .collect();
    assert_eq!(
        actual_journal.len(),
        golden_journal.len(),
        "A-M3-04: the journal must have the same number of events"
    );
    let kinds = |records: &[Value]| -> Vec<String> {
        records
            .iter()
            .map(|record| record["kind"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        kinds(&actual_journal),
        kinds(&golden_journal),
        "A-M3-04: journal events must be in the same order"
    );
    for (index, (actual, golden)) in actual_journal.iter().zip(golden_journal.iter()).enumerate() {
        assert_eq!(
            keys(actual),
            keys(golden),
            "A-M3-04: journal line {} has a different key set: {actual} vs {golden}",
            index + 1
        );
        assert_eq!(
            normalised(actual),
            normalised(golden),
            "A-M3-04: journal line {} differs after normalisation",
            index + 1
        );
    }

    // A-M3-05: the counters, minus the time fields.
    let golden_meta = fixture_json("meta.json");
    for key in META_FIELDS {
        assert_eq!(
            actual_meta.get(key),
            golden_meta.get(key),
            "A-M3-05 meta[{key}] differs; golden={:?} rust={:?}",
            golden_meta.get(key),
            actual_meta.get(key)
        );
    }
    assert_eq!(agent.last_summary, golden_meta["finish_summary"].as_str().unwrap());
}

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-09/10: cancel a command that is really running

/// Git Bash (MSYS2) intermittently fails to create its shared-memory object when several copies launch at once, so
/// the tests that really spawn bash take turns inside this file.
static BASH_GATE: Mutex<()> = Mutex::new(());

fn bash_gate() -> std::sync::MutexGuard<'static, ()> {
    BASH_GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A shell process plus one long-running grandchild, both recorded as native Windows pids.
fn long_running_command() -> &'static str {
    if cfg!(windows) {
        concat!(
            r#"echo "$$ $(cat /proc/$$/winpid)" > cancel_pids.txt; "#,
            r#"ping -n 120 127.0.0.1 & p=$!; "#,
            r#"echo "$p $(cat /proc/$p/winpid)" >> cancel_pids.txt; wait"#
        )
    } else {
        r#"echo "$$ $$" > cancel_pids.txt; sleep 60 & p=$!; echo "$p $p" >> cancel_pids.txt; wait"#
    }
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("tasklist");
        String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        false
    }
}

fn read_pids(path: &Path) -> Option<Vec<u32>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut pids = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let _msys = fields.next()?;
        pids.push(fields.next()?.parse::<u32>().ok()?);
    }
    if pids.len() == 2 {
        Some(pids)
    } else {
        None
    }
}

struct ScriptedClient {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    seen: Mutex<Vec<Vec<Value>>>,
}

impl ScriptedClient {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl ModelClient for ScriptedClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.seen.lock().unwrap().push(items.to_vec());
        let next = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(text_reply("the cancelled turn must not ask for another reply")));
        Box::pin(async move { next })
    }
}

fn usage() -> Value {
    json!({"input_tokens": 10, "output_tokens": 2})
}

fn text_reply(text: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn bash_call(command: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": "cancel_1",
            "name": "bash",
            "arguments": serde_json::to_string(&json!({"command": command})).unwrap(),
        })],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

fn cancel_cfg(dir: &Path) -> Value {
    json!({
        "model": "fake-model",
        "provider": "openai-responses",
        "workdir": dir.join("work").display().to_string(),
        "bash_timeout_s": 120,
        "status_line": true,
        "max_turns": 1000,
        "keep_reasoning_items": true,
    })
}

/// Run one turn whose first model reply is a long-running bash command, cancel it from another thread as soon as the
/// shell and its grandchild are visible, and return the facts the criteria assert on.
struct CancelledRun {
    outcome: RunOutcome,
    returned_after: Duration,
    pids: Vec<u32>,
    agent: Agent,
    /// Kept alive so the assertions below still read the session the agent wrote.
    _dir: TempDir,
}

async fn run_and_cancel(tag: &str, headless: bool) -> CancelledRun {
    let dir = TempDir::new(tag);
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(dir.path().join("task.md"), "long job").unwrap();
    let mut agent = Agent::open(dir.path(), cancel_cfg(dir.path())).unwrap();
    agent.headless = headless;

    let token = agent.control.token();
    let pids_path = work.join("cancel_pids.txt");
    let poller = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(pids) = read_pids(&pids_path) {
                // The command must be alive *before* the cancel, or the process-existence check proves nothing.
                assert!(
                    pids.iter().all(|pid| pid_alive(*pid)),
                    "the command should be running before the cancel: {pids:?}"
                );
                token.cancel();
                return pids;
            }
            assert!(
                Instant::now() < deadline,
                "the command never wrote its pids; the cancel test cannot prove a live process"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    let client = ScriptedClient::new(vec![Ok(bash_call(long_running_command()))]);
    let started = Instant::now();
    let outcome = agent.run(Arc::new(client)).await;
    let returned_after = started.elapsed();
    let pids = poller.join().expect("the poller did not panic");

    CancelledRun {
        outcome,
        returned_after,
        pids,
        agent,
        _dir: dir,
    }
}

fn wait_until_dead(pids: &[u32], what: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if pids.iter().all(|pid| !pid_alive(*pid)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: pids survived the cancel: {:?}",
            pids.iter().filter(|pid| pid_alive(**pid)).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test]
async fn cancelling_a_running_bash_kills_the_tree_and_ends_the_turn_cancelled() {
    let _gate = bash_gate();
    let run = run_and_cancel("cancel-turn", false).await;

    assert_eq!(
        run.outcome,
        RunOutcome::Cancelled,
        "A-M3-09: a cancelled turn must end as cancelled"
    );
    assert!(
        run.returned_after < Duration::from_secs(30),
        "A-M3-09: the turn waited {} s, so the command was not actually killed (its own sleep is 120 pings)",
        run.returned_after.as_secs()
    );
    wait_until_dead(&run.pids, "A-M3-09");

    assert_eq!(
        run.agent.meta["bash_calls"], 0,
        "A-M3-09: a cancelled command is not counted"
    );
    assert!(
        !run.agent
            .store
            .items
            .iter()
            .any(|item| item["type"] == "function_call_output"),
        "A-M3-09: a cancelled command gives the model no output: {:?}",
        run.agent.store.items
    );
    assert!(
        !run.agent.dir.join("log").join("result.md").exists(),
        "A-M3-09: a cancelled turn writes no result.md"
    );
}

#[tokio::test]
async fn a_cancelled_headless_run_is_a_crash_and_the_command_is_dead() {
    let _gate = bash_gate();
    let run = run_and_cancel("cancel-headless", true).await;

    assert_eq!(run.outcome.exit_code(), 1, "A-M3-10: headless cancel exits 1, not 130");
    assert!(
        run.returned_after < Duration::from_secs(30),
        "A-M3-10: the headless run waited {} s instead of killing the command",
        run.returned_after.as_secs()
    );
    wait_until_dead(&run.pids, "A-M3-10");

    assert_eq!(run.agent.meta["crashes"], 1, "A-M3-10: crashes+1");
    let last_error = std::fs::read_to_string(run.agent.dir.join(".state").join("last_error.txt"))
        .expect("A-M3-10: last_error.txt exists");
    assert_eq!(
        last_error, "interrupted",
        "A-M3-10: last_error.txt holds the crash reason"
    );
    assert_eq!(run.agent.meta["status"], "error");
    assert_eq!(
        run.agent.meta["bash_calls"], 0,
        "A-M3-10: the cancelled command is not counted"
    );
}
