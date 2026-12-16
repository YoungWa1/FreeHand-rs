//! M3: the journal line-for-line against the Python runtime's own run (`docs/11-acceptance.md` A-M3-03/04).
//!
//! Two things are proved here, and they are deliberately separate:
//!
//! * **A-M3-04** — `tests/fixtures/headless/journal.jsonl` is the file the original Python runtime wrote for the
//!   scripted headless run (`tools/m3_parity/make_golden.py`). The same run is driven through this crate with a
//!   scripted [`ModelClient`] and a real `bash`, and the two journals are compared **per line**: the key *set* must
//!   be equal (order need not be, though it is checked separately by the byte-level test in `m3_journal.rs`), and
//!   each shared value must be equal after the fields that cannot be equal across two processes are normalised
//!   (`ts`, the wall-clock durations, and the absolute output path). Anything left over is reported, never excused:
//!   [`KNOWN_VALUE_DIFFS`] is the count of accepted differences and the test asserts the list stays that short.
//! * **A-M3-03** — `log/result.md` is exactly `# {status}\n\n{summary}\n`, for every status, including an empty and
//!   a multi-line summary.
//!
//! The `model_call.request` cases are here too: it is the one journal field that was `null` in this port, and the
//! assertion that it is a **session** number (1, 2, … across turns, resumed from the trace, and consumed by a failed
//! attempt) is what makes A-M3-04's value comparison meaningful.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::journal::write_result;
use freehand_agent::turn::{ModelClient, ModelFailure, ModelReply};
use freehand_providers::jsonpy;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!(
            "freehand-m3-journal-parity-{tag}-{}-{nanos}",
            std::process::id()
        ));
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

/// The golden journal, one parsed line per event.
fn golden_journal() -> Vec<Value> {
    golden_journal_from(&fixture_text("journal.jsonl"))
}

fn golden_journal_from(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        assert!(!line.is_empty(), "the golden journal has a blank line at {}", index + 1);
        out.push(
            serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("golden journal line {} is not JSON: {error}", index + 1)),
        );
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// the scripted model
//
// The fixture was produced by the Chat provider, but the journal does not record the wire shape — only the numbers
// and the tool call. A Responses-shaped scripted client therefore reaches the same journal lines, and it keeps the
// comparison about the journal rather than about re-replaying SSE bytes (that is what `m3_headless_parity.rs` does).

/// Git Bash (MSYS2) intermittently fails to start its shared-memory object when several copies launch at once, so
/// the tests that really run `sleep 5` take turns. A `std::sync::Mutex` is safe across awaits: every `#[tokio::test]`
/// owns a current-thread runtime on its own test thread, so waiting on the mutex blocks only that test.
static BASH_GATE: Mutex<()> = Mutex::new(());

fn bash_gate() -> std::sync::MutexGuard<'static, ()> {
    BASH_GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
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
            .expect("the model script ran out of replies");
        Box::pin(async move { next })
    }
}

/// The usage the fixture's fake server reported (`meta.json`'s numbers after the two calls).
fn golden_usage() -> Value {
    json!({
        "input_tokens": 1234,
        "input_tokens_details": {"cached_tokens": 1000, "cache_write_tokens": 0},
        "output_tokens": 56,
        "output_tokens_details": {"reasoning_tokens": 7},
    })
}

/// The command the golden fixture ran: `sleep 5` under a one-second timeout, which is the only tool result without a
/// wall-clock tail (`record/turn-1.response.sse`).
fn golden_arguments() -> String {
    jsonpy::dumps(&json!({
        "command": "sleep 5",
        "timeout_s": 1,
        "probe": 1e-5,
        "big": 1e16,
    }))
}

/// The first reply: one `bash` call and no text, so the journal gets `tool_call` and `tool_result` only.
fn tool_call_reply(call_id: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": call_id,
            "name": "bash",
            "arguments": golden_arguments(),
        })],
        usage: golden_usage(),
        status: "completed".to_string(),
        model: Some("m3-parity-model".to_string()),
        ..ModelReply::default()
    }
}

/// The second reply: the final text the golden fixture recorded.
fn final_reply(text: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: golden_usage(),
        status: "completed".to_string(),
        model: Some("m3-parity-model".to_string()),
        ..ModelReply::default()
    }
}

const GOLDEN_ANSWER: &str =
    "M3 parity run complete: the scripted command was killed at its 1 s timeout, then the model replied.";

// ---------------------------------------------------------------------------------------------------------------------
// running the same headless task

/// Drive one headless run the way `Agent::run` does upstream: `task.md`, the fixture's config (with this machine's
/// own workdir), a frozen clock, and a scripted model. Returns the session directory and the journal it wrote.
async fn run_headless(tag: &str, script: Vec<Result<ModelReply, ModelFailure>>) -> (TempDir, Vec<Value>) {
    let expected_calls = script.len();
    let dir = TempDir::new(tag);
    std::fs::copy(fixture_dir().join("task.md"), dir.path().join("task.md")).unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    let mut cfg = fixture_json("config.json");
    cfg["workdir"] = Value::String(work.display().to_string());

    let client = Arc::new(ScriptedClient::new(script));
    let mut agent = Agent::open(dir.path(), cfg).expect("the session directory opens");
    agent.headless = true;
    // The status line carries `{(now - t0) / 60:.1f} min elapsed` and `latency_s` is a wall-clock difference; the
    // golden says `0.0` for both, so the clock is frozen at `t0` for the whole run.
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
    assert_eq!(
        client.calls(),
        expected_calls,
        "the run must consume the whole script — one entry per attempt"
    );

    let journal = read_journal(dir.path());
    (dir, journal)
}

fn read_journal(dir: &Path) -> Vec<Value> {
    let text =
        std::fs::read_to_string(dir.join("log").join("journal.jsonl")).expect("the run must write log/journal.jsonl");
    text.lines()
        .map(|line| serde_json::from_str(line).expect("every journal line is JSON"))
        .collect()
}

/// The golden two-call script.
fn golden_script() -> Vec<Result<ModelReply, ModelFailure>> {
    vec![Ok(tool_call_reply("call_0_0")), Ok(final_reply(GOLDEN_ANSWER))]
}

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-04: key sets

/// A-M3-04, first half: the same events, in the same order, with the same key *set* on every line.
#[tokio::test]
async fn every_journal_line_has_the_golden_key_set() {
    let _gate = bash_gate();
    let (dir, rust) = run_headless("keys", golden_script()).await;
    let golden = golden_journal();

    assert_eq!(
        rust.len(),
        golden.len(),
        "A-M3-04: journal line count differs\nrust kinds:   {:?}\ngolden kinds: {:?}",
        kinds(&rust),
        kinds(&golden),
    );
    assert_eq!(kinds(&rust), kinds(&golden), "A-M3-04: the event order differs");

    let mut problems = Vec::new();
    for (index, (actual, expected)) in rust.iter().zip(golden.iter()).enumerate() {
        let actual_keys = keys(actual);
        let expected_keys = keys(expected);
        if actual_keys != expected_keys {
            problems.push(format!(
                "line {} ({}): keys differ: only-rust={:?} only-golden={:?}",
                index + 1,
                kind(actual),
                actual_keys.difference(&expected_keys).collect::<Vec<_>>(),
                expected_keys.difference(&actual_keys).collect::<Vec<_>>(),
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "A-M3-04: journal key sets differ ({} problem(s)):\n{}\nrust journal: {}\n",
        problems.len(),
        problems.join("\n"),
        dir.path().join("log/journal.jsonl").display(),
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-04: values, normalised

/// The number of value differences this port knowingly accepts. It is `0`: the run below matches the golden journal
/// field for field once the three values that cannot survive a process boundary are normalised. Keeping the budget as
/// a constant means a new divergence fails the test instead of being added to a list nobody re-reads.
const KNOWN_VALUE_DIFFS: usize = 0;

/// A-M3-04, second half: every shared value equals the golden one after normalisation.
///
/// Normalised, because they are measurements of *this* process and not of the run's behaviour:
///
/// * `ts` — a wall clock reading;
/// * `duration_s` — how long the command took to be killed here versus there;
/// * `output` — an absolute path under this test's temporary session directory (the file *name* is still compared,
///   which is what proves the `t{turn:03}_c{k}.txt` naming is the same).
///
/// `latency_s` is **not** normalised: the clock is frozen for the whole run, so both sides must say `0.0`. If that
/// ever stops being true, it is a real difference in how the field is computed.
#[tokio::test]
async fn journal_values_match_the_golden_after_normalisation() {
    let _gate = bash_gate();
    let (dir, rust) = run_headless("values", golden_script()).await;
    let golden = golden_journal();

    let diffs = value_diffs(&rust, &golden);
    assert!(
        diffs.len() == KNOWN_VALUE_DIFFS,
        "A-M3-04: {} value difference(s), more than the known {KNOWN_VALUE_DIFFS}:\n{}\nrust journal: {}\n",
        diffs.len(),
        diffs.join("\n"),
        dir.path().join("log/journal.jsonl").display(),
    );
    eprintln!(
        "A-M3-04: {} value difference(s) across {} journal line(s) after normalisation",
        diffs.len(),
        rust.len()
    );
}

fn kinds(events: &[Value]) -> Vec<String> {
    events.iter().map(kind).collect()
}

fn kind(event: &Value) -> String {
    event.get("kind").and_then(Value::as_str).unwrap_or("").to_string()
}

fn keys(event: &Value) -> BTreeSet<String> {
    event
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

/// Per-key differences between two journals, already normalised. One string per differing field so the failure message
/// names exactly what moved.
fn value_diffs(rust: &[Value], golden: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    if rust.len() != golden.len() {
        out.push(format!(
            "line count: rust={} golden={} (kinds {:?} vs {:?})",
            rust.len(),
            golden.len(),
            kinds(rust),
            kinds(golden),
        ));
        return out;
    }
    for (index, (actual, expected)) in rust.iter().zip(golden.iter()).enumerate() {
        let (Some(actual), Some(expected)) = (actual.as_object(), expected.as_object()) else {
            out.push(format!("line {}: not a JSON object", index + 1));
            continue;
        };
        for (key, expected_value) in expected {
            let Some(actual_value) = actual.get(key) else {
                out.push(format!(
                    "line {} ({}): key {key} is missing",
                    index + 1,
                    kind(&Value::Object(expected.clone(),))
                ));
                continue;
            };
            let left = normalise(key, expected_value);
            let right = normalise(key, actual_value);
            if left != right {
                out.push(format!(
                    "line {} ({}) key {key}: golden={left} rust={right}",
                    index + 1,
                    kind(&Value::Object(expected.clone())),
                ));
            }
        }
        for key in actual.keys() {
            if !expected.contains_key(key) {
                out.push(format!(
                    "line {} ({}): key {key} is extra",
                    index + 1,
                    kind(&Value::Object(expected.clone())),
                ));
            }
        }
    }
    out
}

/// The value as it can be compared across two processes. See the test above for why each field is here.
fn normalise(key: &str, value: &Value) -> Value {
    match key {
        "ts" | "duration_s" => Value::String("<time>".to_string()),
        // An absolute path to a file in *this* session's `log/outputs/`; the tail is the part the golden run and this
        // run must agree on.
        "output" => Value::String(value.as_str().map(path_tail).unwrap_or_else(|| jsonpy::dumps(value))),
        _ => value.clone(),
    }
}

fn path_tail(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

// ---------------------------------------------------------------------------------------------------------------------
// A-M3-03: result.md is exactly `# {status}\n\n{summary}\n`

/// A-M3-03, explicitly: the file's bytes are the format, for every status the runtime can write and for a summary that
/// is empty or contains blank lines. The golden `result.md` is compared too, so the assertion is not only about the
/// formatter but about the run that produced the fixture.
#[test]
fn result_md_is_exactly_the_status_line_plus_summary() {
    let cases = [
        ("done", GOLDEN_ANSWER),
        ("replied", "one answer"),
        ("error", ""),
        ("stopped_max_turns", "max_turns=1 reached"),
        ("context_full", "the conversation no longer fits the model's window"),
        ("done", "first paragraph\n\nsecond paragraph\nthird line"),
        ("replied", "中文摘要：命令在 1 秒超时后被终止。"),
    ];
    for (index, (status, summary)) in cases.iter().enumerate() {
        let dir = TempDir::new(&format!("result-{index}"));
        write_result(dir.path(), status, summary).expect("result.md is writable");
        let bytes = std::fs::read(dir.path().join("log").join("result.md")).unwrap();
        let expected = format!("# {status}\n\n{summary}\n");
        assert_eq!(
            String::from_utf8(bytes.clone()).expect("result.md is UTF-8"),
            expected,
            "A-M3-03: result.md for status {status:?} must be exactly `# {{status}}\\n\\n{{summary}}\\n`"
        );
        assert!(
            !bytes.contains(&b'\r'),
            "A-M3-03: result.md must be written with LF only, case {index}"
        );
        // `write_text` truncates: a second write must not leave a tail of the first one behind.
        write_result(dir.path(), status, summary).expect("result.md is writable twice");
        assert_eq!(
            std::fs::read(dir.path().join("log").join("result.md")).unwrap(),
            bytes,
            "A-M3-03: writing the same result twice must produce the same bytes"
        );
    }

    // And the golden run's own file, byte for byte.
    let _gate = bash_gate();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");
    let (dir, _journal) = runtime.block_on(run_headless("result-golden", golden_script()));
    assert_eq!(
        std::fs::read(dir.path().join("log").join("result.md")).unwrap(),
        fixture_bytes("result.md"),
        "A-M3-03: the scripted run's result.md must equal the Python runtime's"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// model_call.request: the session's attempt number, not a per-turn one and not `null`

fn model_calls(journal: &[Value]) -> Vec<&Value> {
    journal.iter().filter(|event| kind(event) == "model_call").collect()
}

fn field<'a>(event: &'a Value, key: &str) -> &'a Value {
    event.get(key).unwrap_or(&Value::Null)
}

/// The fixture's two calls are numbered `1` and `2`: the counter starts at `0` and moves once per request, across
/// turns. A per-turn counter would put `1` on both.
#[tokio::test]
async fn request_counts_across_turns_like_the_session_trace() {
    let _gate = bash_gate();
    let (_dir, rust) = run_headless("request-turns", golden_script()).await;
    let calls = model_calls(&rust);
    assert_eq!(calls.len(), 2, "the run makes two model calls");
    assert_eq!(
        calls
            .iter()
            .map(|event| field(event, "request").clone())
            .collect::<Vec<_>>(),
        vec![json!(1), json!(2)],
        "model_call.request must be the session's request number (1, then 2), never null and never reset per turn"
    );
    // The same values as the golden journal — this is A-M3-04's `request` column, not a locally invented one.
    let golden = golden_journal();
    let golden_calls = model_calls(&golden);
    assert_eq!(
        calls
            .iter()
            .map(|event| field(event, "request").clone())
            .collect::<Vec<_>>(),
        golden_calls
            .iter()
            .map(|event| field(event, "request").clone())
            .collect::<Vec<_>>(),
        "the Rust request numbers must equal the Python runtime's"
    );
}

/// Upstream's `Trace` re-reads `requests.jsonl` on start (`calltrace.Trace`, calltrace.Trace.__init__), so a session that has a trace
/// continues its numbering instead of starting over at `1`.
#[tokio::test]
async fn request_resumes_a_previous_trace() {
    let _gate = bash_gate();
    let dir = TempDir::new("request-resumed");
    std::fs::copy(fixture_dir().join("task.md"), dir.path().join("task.md")).unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    // The trace directory upstream would have written: a sibling `.<name>.trace` for a session that is not under
    // `sessions/` (`calltrace.trace_dir`).
    let trace = freehand_providers::calltrace::trace_dir(dir.path());
    std::fs::create_dir_all(&trace).unwrap();
    std::fs::write(
        trace.join(freehand_providers::calltrace::REQUESTS_FILE),
        concat!(
            r#"{"n": 6, "kind": "request", "ts": 1.0, "turn": 1, "keep": 0, "add": [], "items": 0}"#,
            "\n",
            r#"{"n": 6, "kind": "response", "ts": 1.0, "ok": true}"#,
            "\n",
            r#"{"n": 7, "kind": "request", "ts": 1.5, "turn": 1, "keep": 0, "add": [], "items": 0}"#,
            "\n",
        ),
    )
    .unwrap();

    let mut cfg = fixture_json("config.json");
    cfg["workdir"] = Value::String(work.display().to_string());
    let client = Arc::new(ScriptedClient::new(golden_script()));
    let mut agent = Agent::open(dir.path(), cfg).expect("the session directory opens");
    assert_eq!(
        agent.requests, 7,
        "Agent::open must resume the trace's last request number (calltrace.Trace.request)"
    );
    agent.headless = true;
    let t0 = agent.meta.get("t0").and_then(Value::as_f64).unwrap();
    agent.clock = Some(Arc::new(move || t0));

    let client_dyn: Arc<dyn ModelClient> = client.clone();
    let outcome = agent.run(client_dyn).await;
    assert_eq!(outcome, RunOutcome::Done);
    let summary = agent.last_summary.clone();
    agent.finish(&outcome, &summary).expect("finish");

    let requests: Vec<Value> = model_calls(&read_journal(dir.path()))
        .iter()
        .map(|event| field(event, "request").clone())
        .collect();
    assert_eq!(
        requests,
        vec![json!(8), json!(9)],
        "a resumed session continues at 8, 9 — a counter that restarted at 1 would be per-process, not per-session"
    );
}

/// The number is taken when an attempt is *sent*, so a failed attempt consumes one before the retry's success is
/// journaled. The single `model_call` line therefore says `2`, not `1`.
#[tokio::test]
async fn request_counts_a_failed_attempt_before_the_retry() {
    let _gate = bash_gate();
    let failure = ModelFailure {
        message: "service unavailable".to_string(),
        status: 500,
        body: String::new(),
        code: None,
        layer: "request".to_string(),
        retry_after: None,
        retried_s: 0.0,
    };
    let (_dir, rust) = run_headless(
        "request-retry",
        vec![
            // First attempt fails, second succeeds — the same scripted shape the golden run has otherwise.
            Err(failure),
            Ok(final_reply(GOLDEN_ANSWER)),
        ],
    )
    .await;
    let calls = model_calls(&rust);
    assert_eq!(calls.len(), 1, "a failed attempt writes no model_call line");
    assert_eq!(
        field(calls[0], "request"),
        &json!(2),
        "the failed attempt already took request 1 (agent.Agent.call_model is called by the provider on every attempt)"
    );
}

/// `model` is `resp.get("model")` — the model the service *answered* with — and `request_model` is
/// `str(cfg["model"])`. When the service reports no model, upstream writes `null`; this port used to fall back to the
/// configured name, which is the kind of quiet difference A-M3-04 must catch.
#[tokio::test]
async fn model_is_the_answered_name_and_null_when_the_service_says_nothing() {
    let _gate = bash_gate();
    let mut silent = final_reply(GOLDEN_ANSWER);
    silent.model = None;
    let (_dir, rust) = run_headless("request-model", vec![Ok(silent)]).await;
    let calls = model_calls(&rust);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        field(calls[0], "model"),
        &Value::Null,
        "model must be resp.get(\"model\"): null when the service did not report one, like agent.Agent.account"
    );
    assert_eq!(
        field(calls[0], "request_model"),
        &json!("m3-parity-model"),
        "request_model stays str(cfg[\"model\"])"
    );

    // And when the service answers with a different model than the one requested, that name is what is journaled.
    let mut renamed = final_reply(GOLDEN_ANSWER);
    renamed.model = Some("m3-parity-model-2026-12-04".to_string());
    let (_dir, rust) = run_headless("request-model-answered", vec![Ok(renamed)]).await;
    let calls = model_calls(&rust);
    assert_eq!(field(calls[0], "model"), &json!("m3-parity-model-2026-12-04"));
    assert_eq!(field(calls[0], "request_model"), &json!("m3-parity-model"));
}
