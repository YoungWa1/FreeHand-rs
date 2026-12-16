//! M3: `log/journal.jsonl`, `log/result.md` and the `meta.json` counters (`docs/11-acceptance.md` A-M3-03/04/05).
//!
//! Every expected byte comes from Python: `tests/fixtures/journal_events.json` holds lines produced by calling
//! `freehand.runtime.agent.Agent.journal` itself with a patched clock (see the `generator` field), plus the four
//! `result.md` payloads of `agent.Agent.journal` and a `meta.json` sample for the counters.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::journal::{counters, journal_event, write_result, COUNTERS, JOURNAL, RESULT, TIME_DEPENDENT};
use serde_json::{json, Map, Value};

// ---------------------------------------------------------------------------------------------------------------------
// helpers

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        Self::at(tag, true)
    }

    /// `create`: false leaves `dir` itself absent, to prove the writers create it.
    fn at(tag: &str, create: bool) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-journal-{tag}-{}-{nanos}", std::process::id()));
        if create {
            std::fs::create_dir_all(&path).unwrap();
            // State files live under .state/; Agent::open creates it, a test harness has to as well.
            std::fs::create_dir_all(path.join(".state")).unwrap();
        }
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn result(&self) -> PathBuf {
        self.path.join("log").join(RESULT)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/journal_events.json")).unwrap()
}

fn fixture_events() -> Vec<Value> {
    fixture()["events"].as_array().unwrap().clone()
}

fn fixture_ts() -> Value {
    fixture()["ts"].clone()
}

fn fixture_turn() -> Value {
    fixture()["turn"].clone()
}

/// `Agent.journal` always writes `ts`, `turn`, `kind` first; the Rust caller supplies the first two through
/// `fields` (the signature has no clock and no meta). This builds that object the way the turn loop will.
fn with_clock(ts: &Value, turn: &Value, fields: &Value) -> Value {
    let mut map = Map::new();
    map.insert("ts".to_string(), ts.clone());
    map.insert("turn".to_string(), turn.clone());
    for (key, value) in fields.as_object().unwrap() {
        map.insert(key.clone(), value.clone());
    }
    Value::Object(map)
}

fn lines(text: &str) -> Vec<&str> {
    // `split('\n')` on text ending in `\n` yields one empty trailing piece; keep every *line* and let the tests
    // assert the terminator separately.
    let mut out: Vec<&str> = text.split('\n').collect();
    if out.last().is_some_and(|last| last.is_empty()) {
        out.pop();
    }
    out
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join("log").join(name)).unwrap()
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. per-event key set and key order, byte for byte against the upstream lines

#[test]
fn journal_lines_match_upstream_byte_for_byte() {
    let ts = fixture_ts();
    let turn = fixture_turn();
    let events = fixture_events();
    assert_eq!(events.len(), 27, "fixture should cover every call site");

    for event in &events {
        let source = event["source"].as_str().unwrap();
        let kind = event["kind"].as_str().unwrap();
        let fields = &event["fields"];
        let expected_line = event["line"].as_str().unwrap();
        let expected_keys: Vec<&str> = event["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| key.as_str().unwrap())
            .collect();

        let dir = TempDir::new("bytes");
        journal_event(dir.path(), kind, with_clock(&ts, &turn, fields)).unwrap();
        let raw = read(dir.path(), JOURNAL);
        let got_lines = lines(&raw);
        assert_eq!(got_lines.len(), 1, "{source}: one event, one line");

        // Whole line, including separators and float spelling.
        assert_eq!(got_lines[0], expected_line, "{source}: line bytes");

        // And the structure the acceptance compares: every key, in order.
        let parsed: Value = serde_json::from_str(got_lines[0]).unwrap();
        let keys: Vec<&str> = parsed.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, expected_keys, "{source}: key set/order");
        assert_eq!(parsed["kind"], json!(kind));
        assert_eq!(parsed["ts"], ts);
        assert_eq!(parsed["turn"], turn);
    }
}

#[test]
fn key_order_is_canonical_not_input_order() {
    // The journal is compared per key set and per order; building the same object in reverse must not change a byte.
    let ts = fixture_ts();
    let turn = fixture_turn();
    for event in fixture_events() {
        let kind = event["kind"].as_str().unwrap();
        let fields = event["fields"].as_object().unwrap();
        let reversed: Map<String, Value> = fields.iter().rev().map(|(k, v)| (k.clone(), v.clone())).collect();
        // Put the clock at the end as well: it is lifted out, not positional.
        let mut map = reversed;
        map.insert("ts".to_string(), ts.clone());
        map.insert("turn".to_string(), turn.clone());

        let dir = TempDir::new("order");
        journal_event(dir.path(), kind, Value::Object(map)).unwrap();
        assert_eq!(
            read(dir.path(), JOURNAL).trim_end_matches('\n'),
            event["line"].as_str().unwrap(),
            "{}: reversed input",
            event["source"].as_str().unwrap()
        );
    }
}

#[test]
fn the_clock_and_turn_have_upstream_defaults() {
    // The turn loop supplies `turn`; without it a line must still carry the prefix, with 0 like a fresh meta.
    let dir = TempDir::new("defaults");
    journal_event(dir.path(), "assistant", json!({"text": "hi"})).unwrap();
    let line = read(dir.path(), JOURNAL);
    assert!(line.ends_with('\n'));
    let parsed: Value = serde_json::from_str(line.trim_end_matches('\n')).unwrap();
    let keys: Vec<&str> = parsed.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["ts", "turn", "kind", "text"]);
    assert_eq!(parsed["turn"], json!(0));
    // `round(now(), 3)`: a float close to the wall clock, not a string and not an integer.
    let ts = parsed["ts"].as_f64().expect("ts is a JSON number");
    assert!(ts > 1_600_000_000.0, "ts should be an epoch second: {ts}");
    let literal = parsed["ts"].to_string();
    assert!(literal.contains('.'), "round(now(), 3) keeps a decimal: {literal}");
}

#[test]
fn unknown_kind_and_unknown_field_are_not_dropped() {
    let dir = TempDir::new("unknown");
    journal_event(
        dir.path(),
        "brand_new_event",
        json!({"ts": 1790000000.123, "turn": 2, "b": 1, "a": "中文"}),
    )
    .unwrap();
    let line = read(dir.path(), JOURNAL);
    let parsed: Value = serde_json::from_str(line.trim_end_matches('\n')).unwrap();
    let keys: Vec<&str> = parsed.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["ts", "turn", "kind", "b", "a"]);
    assert_eq!(parsed["a"], json!("中文"));
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. append semantics: no overwrite, one trailing newline, UTF-8 untouched

#[test]
fn appends_keep_previous_lines_and_non_ascii() {
    let dir = TempDir::new("append");
    journal_event(
        dir.path(),
        "user",
        with_clock(&fixture_ts(), &fixture_turn(), &json!({"text": "第一行"})),
    )
    .unwrap();
    journal_event(
        dir.path(),
        "assistant",
        with_clock(
            &fixture_ts(),
            &fixture_turn(),
            &json!({"text": "第二行：中文与 emoji 🚀"}),
        ),
    )
    .unwrap();
    journal_event(
        dir.path(),
        "interrupt",
        with_clock(&fixture_ts(), &fixture_turn(), &json!({})),
    )
    .unwrap();

    let raw = read(dir.path(), JOURNAL);
    assert!(raw.ends_with('\n'), "every line ends in \\n, including the last");
    assert!(!raw.ends_with("\n\n"), "no blank line after the last one");
    assert_eq!(lines(&raw).len(), 3, "append, never overwrite");

    // `ensure_ascii=False`: the characters are on disk as UTF-8, not as \uXXXX escapes.
    assert!(raw.contains("第二行：中文与 emoji 🚀"));
    assert!(!raw.contains("\\u7b2c"), "non-ASCII must not be escaped");
    assert!(!raw.contains("\\u4e2d"));

    let first: Value = serde_json::from_str(lines(&raw)[0]).unwrap();
    let last: Value = serde_json::from_str(lines(&raw)[2]).unwrap();
    assert_eq!(first["text"], json!("第一行"));
    assert_eq!(last["kind"], json!("interrupt"));
    assert_eq!(last.as_object().unwrap().len(), 3, "ts, turn, kind only");
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. result.md is exactly `# {status}\n\n{summary}\n`

#[test]
fn result_md_is_exact_for_each_status() {
    let cases = fixture()["result_md"].as_array().unwrap().clone();
    assert_eq!(cases.len(), 4);
    for case in &cases {
        let status = case["status"].as_str().unwrap();
        let summary = case["summary"].as_str().unwrap();
        let expected = case["bytes"].as_str().unwrap().as_bytes();

        let dir = TempDir::new("result");
        write_result(dir.path(), status, summary).unwrap();
        let got = std::fs::read(dir.result()).unwrap();
        assert_eq!(got, expected, "status {status}");

        // Truncate, not append: a second, shorter result replaces the first one.
        write_result(dir.path(), "ok", "Done.").unwrap();
        assert_eq!(std::fs::read(dir.result()).unwrap(), b"# ok\n\nDone.\n");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. counters: the deterministic subset of meta.json

#[test]
fn counters_keep_only_counters_and_drop_time() {
    let fixture = fixture();
    let meta = &fixture["meta_sample"];
    let expected = &fixture["counters"]["expected"];
    let expected_keys: Vec<&str> = fixture["counters"]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key.as_str().unwrap())
        .collect();
    assert_eq!(expected_keys, COUNTERS.to_vec());

    let got = counters(meta);
    let keys: Vec<&str> = got.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, expected_keys, "counters: key set and order");
    for key in &expected_keys {
        assert_eq!(&got[*key], &expected[*key], "counter {key}");
        // Numbers stay numbers (the acceptance normalises text only).
        assert!(got[*key].is_number(), "counter {key} must stay a number");
    }

    // The spec's N2/N3 fields, and the non-counters, are gone.
    for key in TIME_DEPENDENT {
        assert!(!got.as_object().unwrap().contains_key(*key), "{key} is time dependent");
    }
    for key in [
        "status",
        "finish_summary",
        "src_hash",
        "transcript_sha",
        "version",
        "cost_known",
        "session_id",
        "auth",
        "transcript_edit_pending",
    ] {
        assert!(!got.as_object().unwrap().contains_key(key), "{key} is not a counter");
    }

    // Moving the clock changes nothing: that is the whole point of the subset.
    let mut shifted = meta.clone();
    let object = shifted.as_object_mut().unwrap();
    object.insert("t0".to_string(), json!(123.0));
    object.insert("elapsed_s".to_string(), json!(987.6));
    object.insert("model_latency_s".to_string(), json!(0.0));
    object.insert("throttle_wait_s".to_string(), json!(0.0));
    assert_eq!(counters(&shifted), got, "counters must not see the clock");

    // A partial meta still yields the full, comparable set with the upstream initial values.
    let partial = counters(&json!({"turn": 3, "cost_usd": 1}));
    assert_eq!(partial.as_object().unwrap().len(), COUNTERS.len());
    assert_eq!(partial["turn"], json!(3));
    assert_eq!(partial["cost_usd"], json!(1));
    assert_eq!(partial["bash_calls"], json!(0));
    assert_eq!(partial["last_context_tokens"], json!(0));
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. the log directory is created when the session directory is empty (or absent entirely)

#[test]
fn writers_create_the_log_directory() {
    let dir = TempDir::at("create", false);
    assert!(!dir.path().exists());
    write_result(dir.path(), "done", "Done.").unwrap();
    journal_event(
        dir.path(),
        "finish",
        with_clock(
            &fixture_ts(),
            &fixture_turn(),
            &json!({"status": "done", "summary": "Done."}),
        ),
    )
    .unwrap();
    assert!(dir.path().join("log").is_dir());
    assert!(dir.result().is_file());
    assert_eq!(std::fs::read(dir.result()).unwrap(), b"# done\n\nDone.\n");
    assert_eq!(lines(&read(dir.path(), JOURNAL)).len(), 1);
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. concurrent appends: 100 lines, no interleaved (unparsable) line
//
// Upstream takes no lock (`docs/02-runtime-session.md` §1.7: "追加写、无锁"): it relies on one `O_APPEND` write per
// line. This port serialises appends inside the process (see `journal_event`); across processes only the OS append
// guarantee remains, exactly like upstream. The test measures the in-process behaviour.

#[test]
fn concurrent_appends_do_not_interleave() {
    const THREADS: usize = 100;
    let dir = TempDir::new("concurrent");
    let path = dir.path().to_path_buf();
    let mut handles = Vec::new();
    for i in 0..THREADS {
        let path = path.clone();
        handles.push(std::thread::spawn(move || {
            let text = format!("并发写入-{i:03}-{}", "中".repeat(120));
            journal_event(
                &path,
                "assistant",
                with_clock(&fixture_ts(), &fixture_turn(), &json!({ "text": text })),
            )
            .unwrap();
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    let raw = read(dir.path(), JOURNAL);
    let got = lines(&raw);
    assert_eq!(got.len(), THREADS, "one line per append");
    let mut ids = BTreeSet::new();
    for line in &got {
        let parsed: Value = serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("interleaved/corrupt journal line ({error}): {line}"));
        let keys: Vec<&str> = parsed.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["ts", "turn", "kind", "text"], "key set survived");
        assert_eq!(parsed["kind"], json!("assistant"));
        let text = parsed["text"].as_str().unwrap();
        assert_eq!(text.len(), "并发写入-000-".len() + 120 * "中".len());
        ids.insert(text.to_string());
    }
    assert_eq!(ids.len(), THREADS, "every writer's payload is present exactly once");
}
