//! A-M3-01 / A-M3-02 / A-M3-05: one scripted headless run, driven through the Python runtime first (the golden
//! fixture) and then through this crate, compared byte for byte.
//!
//! The fixture under `tests/fixtures/headless/` is produced by `tools/m3_parity/make_golden.py`, which starts
//! `tools/m3_parity/fake_chat.py` (a scripted Chat Completions SSE server), runs
//! `freehand -p <task> --provider openai-chat --api-base <fake>` in the Python virtualenv, and copies what the
//! runtime wrote — never edited by hand.
//!
//! The Rust side replays the *recorded SSE bytes* through the real send layer
//! (`freehand_providers::send::send`), not through a re-rendering of the same scripted reply: the parser, the usage
//! mapping and the reply assembly are the production ones, which is what makes the comparison a real reconciliation
//! rather than a comparison of two hand-built values.
//!
//! One thing the fixture cannot contain: a command that exits normally. Its tool result ends with
//! `[exit {rc}, {dur:.1}s]`, and `dur` is wall-clock time, so two processes (or two runs) cannot produce the same
//! bytes. The only duration-free result upstream can write is the timeout tail, so the scripted tool call is a
//! command the harness kills at its 1 s timeout. That is a property of the specification, not a shortcut; the rest of
//! the transcript (item order, message shapes, usage, status lines, JSON spelling) is unchanged by it.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::turn::{digest_with, Digest, ModelClient, ModelFailure, ModelReply};
use freehand_providers::convert::Api;
use freehand_providers::error::ModelError;
use freehand_providers::provider::Provider;
use freehand_providers::send::{send, HttpOnce, SendConfig};
use freehand_providers::transport::Response;
use http::{HeaderMap, HeaderValue, StatusCode};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("headless")
}

fn fixture_path(name: &str) -> PathBuf {
    fixture_dir().join(name)
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap_or_else(|error| {
        panic!("fixture {name} is missing ({error}); regenerate it with tools/m3_parity/make_golden.py")
    })
}

fn fixture_text(name: &str) -> String {
    String::from_utf8(fixture_bytes(name)).unwrap_or_else(|error| panic!("fixture {name} is not UTF-8: {error}"))
}

fn fixture_json(name: &str) -> Value {
    serde_json::from_slice(&fixture_bytes(name)).unwrap_or_else(|error| panic!("fixture {name} is not JSON: {error}"))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-parity-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        // State files live under .state/; Agent::open creates it, a test harness has to as well.
        std::fs::create_dir_all(path.join(".state")).unwrap();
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

// ---------------------------------------------------------------------------------------------------------------------
// the replayed Chat client

/// A `ModelClient` that sends each call through the real Chat send layer, with the recorded SSE bytes standing in
/// for the socket. The request body is built by `send` from the items the loop hands over, exactly as in a live run;
/// only the transport is replaced.
struct RecordedChat {
    /// One recorded `text/event-stream` body per model call, in call order.
    sse: Vec<String>,
    tools: Vec<Value>,
    /// The item lists the loop sent, kept so a failure can say which request it was.
    sent: Mutex<Vec<Vec<Value>>>,
}

impl ModelClient for RecordedChat {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        let index = {
            let mut sent = self.sent.lock().unwrap();
            sent.push(items.to_vec());
            sent.len() - 1
        };
        let body = self.sse.get(index).cloned().unwrap_or_default();
        let send_cfg = SendConfig::new(Provider::Chat, cfg.clone());
        let tools = self.tools.clone();
        let items = items.to_vec();
        Box::pin(async move {
            // `send` borrows its `&dyn HttpOnce` across an await, and `dyn HttpOnce` is not `Sync`, so the future it
            // returns is not `Send`. `ModelClient::call` requires a `Send` future, so the replay runs on a blocking
            // thread with a current-thread runtime of its own — the same code path, just not on this task's thread.
            let reply = tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("a current-thread runtime");
                runtime.block_on(async move {
                    let http = RecordedHttp { body };
                    send(&items, &send_cfg, &tools, &http).await
                })
            })
            .await
            .expect("the replay thread did not panic")
            .map_err(ModelFailure::from_model_error)?;
            Ok(reply.into())
        })
    }

    /// `Chat.digest` (`providers.Chat.digest`), through the shared cleanup module so the transcript format is the
    /// production one.
    fn digest(&self, reply: &ModelReply, keep_reasoning: bool) -> Digest {
        digest_with(Api::Chat, reply, keep_reasoning)
    }

    /// `Chat.user` (`providers.Chat.user`): a text-only message is a bare string.
    fn user(&self, text: &str) -> Value {
        serde_json::json!({"role": "user", "content": text})
    }

    /// `Chat.note` (`providers.Chat.note`): the harness talks to the model as a user message.
    fn note(&self, text: &str) -> Value {
        serde_json::json!({"role": "user", "content": text})
    }

    /// `Chat.tool_result` (`providers.Chat.tool_result`).
    fn tool_result(&self, call_id: Option<&str>, output: &str) -> Value {
        serde_json::json!({"role": "tool", "tool_call_id": call_id, "content": output})
    }
}

/// [`HttpOnce`] returning one recorded SSE body; nothing touches a socket.
struct RecordedHttp {
    body: String,
}

impl HttpOnce for RecordedHttp {
    fn post<'a>(
        &'a self,
        _url: &'a str,
        _headers: Vec<(String, String)>,
        _body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<Response, ModelError>> + Send + 'a>> {
        Box::pin(async move {
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("text/event-stream"));
            Ok(Response {
                status: StatusCode::OK,
                headers,
                body: self.body.clone(),
            })
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// helpers

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `assert_eq!` for byte strings, reporting the offset of the first difference instead of two 1 KB literals.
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
    let expected_slice = &expected[start..expected.len().min(at + 160)];
    let actual_slice = &actual[start..actual.len().min(at + 160)];
    panic!(
        "{what} differs at byte {at} (expected {} bytes, got {}).\n--- expected[{start}..] ---\n{}\n--- actual[{start}..] ---\n{}",
        expected.len(),
        actual.len(),
        String::from_utf8_lossy(expected_slice),
        String::from_utf8_lossy(actual_slice),
    );
}

/// The fields A-M3-05 compares: every counter/identity field except the four time fields (`t0`, `elapsed_s`,
/// `model_latency_s`, `throttle_wait_s`) and the per-run `session_id` (N4). `transcript_sha` belongs with A-M3-02.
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

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-02 on the fixture itself: the recorded sha is the hash of the recorded bytes.

#[test]
fn the_golden_transcript_sha_is_the_hash_of_the_golden_bytes() {
    let transcript = fixture_bytes("transcript.json");
    let meta = fixture_json("meta.json");
    assert_eq!(
        meta.get("transcript_sha").and_then(Value::as_str),
        Some(sha256_hex(&transcript).as_str()),
        "A-M3-02: the fixture's transcript_sha must be the sha256 of the fixture's own bytes"
    );
    // The fixture must be exactly what the fake server's script promised, or the comparison below proves nothing.
    for (name, needle) in [
        ("transcript.json", "[killed after 1s timeout]"),
        ("transcript.json", r#"\"probe\": 1e-05"#),
        ("transcript.json", r#"\"big\": 1e+16"#),
        ("transcript.json", "[harness] turn 2"),
        ("result.md", "# done"),
    ] {
        assert!(
            fixture_text(name).contains(needle),
            "fixture {name} is missing {needle:?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-01 / A-M3-02 / A-M3-05: the same run, through this crate.

#[tokio::test]
async fn headless_run_matches_the_python_golden_byte_for_byte() {
    let dir = TempDir::new("run");
    std::fs::copy(fixture_path("task.md"), dir.path().join("task.md")).unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    let mut cfg = fixture_json("config.json");
    // The golden's workdir is this machine's scratch directory; the Rust run gets its own empty one. The workdir is
    // not part of the compared output (the scripted command prints nothing).
    cfg["workdir"] = Value::String(work.display().to_string());
    // `Agent.load_config` folds `prompt.md` into the config and substitutes the transcript path; reproduce that so
    // the request body is the shape a live run sends (the fake transport ignores it, but a diff in it would be a bug).
    let prompt = fixture_text("prompt.md").replace(
        "{transcript_path}",
        &dir.path().join("transcript.json").display().to_string(),
    );
    cfg["prompt"] = Value::String(prompt);

    let client = Arc::new(RecordedChat {
        sse: vec![
            fixture_text("record/turn-1.response.sse"),
            fixture_text("record/turn-2.response.sse"),
        ],
        tools: freehand_core::tool_specs("root"),
        sent: Mutex::new(Vec::new()),
    });

    let mut agent = Agent::open(dir.path(), cfg).expect("the session directory opens");
    agent.headless = true;
    // The status line carries `{(now - t0) / 60:.1f} min elapsed`; the golden says `0.0`, so the clock is frozen at
    // `t0`. Without this the assertion would compare two wall-clock readings (and A-M3-05 already excludes
    // `elapsed_s`).
    let t0 = agent
        .meta
        .get("t0")
        .and_then(Value::as_f64)
        .expect("meta.t0 is a number");
    agent.clock = Some(Arc::new(move || t0));

    let client_dyn: Arc<dyn ModelClient> = client.clone();
    let outcome = agent.run(client_dyn).await;
    assert_eq!(outcome, RunOutcome::Done, "the scripted run must end in `done`");
    let summary = agent.last_summary.clone();
    agent
        .finish(&outcome, &summary)
        .expect("finish writes result.md, transcript and meta");

    // A-M3-01: transcript.json, byte for byte.
    let actual_transcript = std::fs::read(dir.path().join("transcript.json")).unwrap();
    let golden_transcript = fixture_bytes("transcript.json");
    assert_bytes_equal("A-M3-01 transcript.json", &golden_transcript, &actual_transcript);

    // A-M3-02: transcript_sha is the sha256 of exactly those bytes.
    let actual_sha = sha256_hex(&actual_transcript);
    let actual_meta: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join(".state").join("meta.json")).unwrap())
            .expect("meta.json is JSON");
    assert_eq!(
        actual_meta.get("transcript_sha").and_then(Value::as_str),
        Some(actual_sha.as_str()),
        "A-M3-02: meta.transcript_sha must be sha256 of the bytes written to transcript.json"
    );

    // A-M3-03's shape (not an M3 gate by itself, but a byte comparison is cheap here).
    assert_bytes_equal(
        "result.md",
        &fixture_bytes("result.md"),
        &std::fs::read(dir.path().join("log/result.md")).unwrap(),
    );

    // A-M3-05: the counter fields, minus the four time fields N2/N3 exclude.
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

    // The replay must have consumed exactly the two recorded replies — a third call would have replayed an empty
    // stream and a second call short of the tool round trip would mean the loop stopped early.
    assert_eq!(
        client.sent.lock().unwrap().len(),
        2,
        "the loop must make exactly two model calls (tool round trip, then the answer)"
    );
    assert_eq!(
        client.sent.lock().unwrap()[0].len(),
        1,
        "the first call sees only the task message"
    );
    assert_eq!(
        agent.last_summary,
        golden_meta
            .get("finish_summary")
            .and_then(Value::as_str)
            .unwrap_or_default()
    );

    if std::env::var_os("M3_PARITY_DUMP").is_some() {
        eprintln!("RUST META:\n{}", serde_json::to_string_pretty(&actual_meta).unwrap());
    }
}

/// The session layout is a contract with the Python runtime: a session it wrote must load here with its counters
/// intact, and its revert copy must be found where the runtime put it. This one test would have caught state files
/// being written to the session root instead of `.state/`.
#[test]
fn a_python_written_session_loads_with_its_counters() {
    let dir = TempDir::new("resume-python-session");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".state")).unwrap();
    // The fixture keeps what the Python runtime wrote: transcript at the root, meta and last_good under .state.
    std::fs::copy(fixture_path("transcript.json"), root.join("transcript.json")).unwrap();
    std::fs::copy(fixture_path("meta.json"), root.join(".state").join("meta.json")).unwrap();
    std::fs::copy(
        fixture_path("transcript.json"),
        root.join(".state").join("transcript.last_good.json"),
    )
    .unwrap();

    let agent = Agent::open(root, fixture_json("config.json")).expect("open the Python session");

    let golden = fixture_json("meta.json");
    assert_eq!(agent.meta["turn"], golden["turn"], "turn counter survived the load");
    assert_eq!(
        agent.meta["model_calls"], golden["model_calls"],
        "counters must come from .state/meta.json, not from a fresh default"
    );
    assert!(agent.resumed, "a session with a meta file is a resumed one");
    assert_eq!(
        agent.store.items.len(),
        fixture_json("transcript.json")["items"].as_array().unwrap().len()
    );
    // The revert copy has to be where the runtime keeps it, or a 400 rollback cannot find it.
    assert!(
        freehand_agent::TranscriptStore::last_good_path(root).exists(),
        "last_good must live in .state/"
    );
}
