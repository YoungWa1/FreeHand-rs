//! M2 reconciliation for `calltrace.rs` (`A-M2-10`).
//!
//! `tests/fixtures/calltrace_sample.jsonl` is produced by the real Python runtime, not written by hand —
//! `tests/fixtures/gen_calltrace_sample.py` builds it with `freehand.runtime.calltrace` and concatenates the trace's
//! `blobs.jsonl` (every line starts with `{"h":"`, the same prefix `Trace.__init__` scans for) followed by its
//! `requests.jsonl`. That is the point of the cross-check: the fixture's `sha` values are what Python's
//! `json.dumps(sent)` hashed, so the Rust reader only passes if it re-spells the body exactly the same way.
//!
//! The two serialisations are on trial here: blobs are hashed over **compact** JSON with non-ASCII kept, while a
//! request's `sha` is over the **default-separator, `ensure_ascii`** spelling of the same body.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use freehand_providers::calltrace::{
    check, check_trace, mark_cache_points, trace_dir, Reader, Trace, BLOBS_FILE, HOLE, REQUESTS_FILE,
};
use serde_json::{json, Map, Value};

// ---- scratch directories ------------------------------------------------------------------------------------ //

/// A temp directory that removes itself, so a failing assertion does not leave traces behind.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        // Cargo runs tests in parallel: the name alone would let two tests share (and delete) one directory.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        // `CARGO_TARGET_TMPDIR` is the directory cargo provides for integration tests; `%TEMP%` may be locked down.
        let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("calltrace-scratch")
            .join(format!("{name}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch dir");
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---- fixtures built the way the runtime builds them --------------------------------------------------------- //

fn user_item(text: &str) -> Value {
    json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]})
}

fn assistant_item(text: &str) -> Value {
    json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})
}

/// A Responses-shaped body. Key order is part of the contract, so it is built field by field.
fn request_body(items: &[Value]) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("model".to_string(), json!("gpt-5"));
    body.insert("instructions".to_string(), json!("保持简洁：不要解释工具。"));
    body.insert(
        "tools".to_string(),
        json!([{"type": "function", "name": "bash", "parameters": {"type": "object"}}]),
    );
    body.insert("input".to_string(), Value::Array(items.to_vec()));
    body.insert("temperature".to_string(), json!(0.7));
    body.insert("max_output_tokens".to_string(), json!(128000));
    body.insert("stream".to_string(), json!(true));
    body
}

fn key_order(value: &Value) -> Vec<String> {
    value.as_object().expect("an object").keys().cloned().collect()
}

fn blob_of<'a>(reader: &'a Reader, hash: &str) -> &'a Value {
    reader
        .blobs
        .get(hash)
        .unwrap_or_else(|| panic!("blob {hash} is in the trace"))
}

fn frame_of(reader: &Reader, n: u64) -> &Map<String, Value> {
    let record = &reader.requests[&n].record;
    let hash = record["frame"].as_str().expect("frame is a hash");
    blob_of(reader, hash).as_object().expect("the frame is an object")
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .expect("read lines")
        .lines()
        .map(str::to_string)
        .collect()
}

fn write_lines(path: &Path, lines: &[String]) {
    let mut text = lines.join("\n");
    text.push('\n');
    fs::write(path, text).expect("write lines");
}

/// 1-based line holding request `n`.
fn request_line(lines: &[String], n: u64) -> usize {
    lines
        .iter()
        .position(|line| {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                return false;
            };
            value["kind"] == "request" && value["n"] == n
        })
        .map(|index| index + 1)
        .unwrap_or_else(|| panic!("request {n} is in the file"))
}

/// Change the last hex character of a line's recorded `sha`.
fn tamper_sha(line: &str) -> String {
    let marker = "\"sha\":\"";
    let start = line.find(marker).expect("a request line records sha") + marker.len();
    let hex = &line[start..start + 64];
    let first = if hex.starts_with('0') { '1' } else { '0' };
    let mut out = String::with_capacity(line.len());
    out.push_str(&line[..start]);
    out.push(first);
    out.push_str(&hex[1..]);
    out.push_str(&line[start + 64..]);
    out
}

/// Point the first item hash of a request line at some other blob that exists, leaving the body rebuildable.
fn tamper_item(line: &str, other: &str) -> String {
    let marker = "\"add\":[\"";
    let start = line.find(marker).expect("a request line records add") + marker.len();
    let mut out = String::with_capacity(line.len());
    out.push_str(&line[..start]);
    out.push_str(other);
    out.push_str(&line[start + 64..]);
    out
}

// ---- 1. the shape of a stored frame ------------------------------------------------------------------------- //

#[test]
fn trace_dir_puts_the_trace_beside_the_session() {
    assert_eq!(
        trace_dir(Path::new("/home/u/.freehand/sessions/job")),
        PathBuf::from("/home/u/.freehand/trace/job")
    );
    assert_eq!(trace_dir(Path::new("/tmp/work")), PathBuf::from("/tmp/.work.trace"));
}

#[test]
fn the_frame_holds_a_placeholder_in_the_lists_place() {
    let scratch = Scratch::new("frame");
    let items = vec![user_item("列文件"), assistant_item("好的")];
    let body = request_body(&items);
    let mut trace = Trace::new(scratch.path()).expect("open trace");
    let n = trace.request(&body, "input", 1, None).expect("record request");

    let reader = Reader::new(scratch.path()).expect("read trace");
    let frame = frame_of(&reader, n);
    // The list's value is a placeholder; the key is still where the body had it — that position is what the `sha`
    // check depends on (`docs/06-impl-providers.md` §4.5).
    assert_eq!(frame["input"], json!(HOLE));
    assert_eq!(
        frame.keys().cloned().collect::<Vec<_>>(),
        key_order(&Value::Object(body.clone()))
    );
    assert_eq!(reader.requests[&n].list.len(), 2);
}

// ---- 2. write, then check ----------------------------------------------------------------------------------- //

#[test]
fn a_written_trace_rebuilds_every_request() {
    let scratch = Scratch::new("write");
    let items = vec![user_item("列文件"), assistant_item("好的")];
    let body = request_body(&items);

    let mut trace = Trace::new(scratch.path()).expect("open trace");
    let first = trace.request(&body, "input", 1, None).expect("record request");
    assert_eq!(first, 1);

    let mut fields = Map::new();
    fields.insert("latency_s".to_string(), json!(1.25));
    fields.insert("output".to_string(), json!([assistant_item("完成")]));
    fields.insert("usage".to_string(), json!({"input_tokens": 42, "output_tokens": 7}));
    trace.response(first, true, fields).expect("record response");

    let mut note = Map::new();
    note.insert("text".to_string(), json!("**Checking** 两个文件\n第二行"));
    trace.note(Some(first), "summary", note).expect("record note");

    // Append-only growth: the same items plus one, so `keep` is the old length and `add` is the new tail.
    let grown = request_body(&[items.clone(), vec![user_item("再跑一次")]].concat());
    let second = trace.request(&grown, "input", 1, None).expect("record request");
    assert_eq!(second, 2);
    trace.edit(2, "compaction", &items, &items[..1]).expect("record edit");

    let reader = Reader::new(scratch.path()).expect("read trace");
    assert_eq!(reader.requests.len(), 2);
    check(&reader).expect("every request rebuilds");
    check_trace(scratch.path()).expect("the directory verifies");
    assert!(reader.check(first) && reader.check(second));

    // `body` is the request exactly as it was sent, in the original key order.
    let rebuilt = reader.body(first).expect("rebuild request");
    assert_eq!(rebuilt, Value::Object(body.clone()));
    assert_eq!(key_order(&rebuilt), key_order(&Value::Object(body.clone())));

    let record = &reader.requests[&second].record;
    assert_eq!(record["keep"], json!(2));
    assert_eq!(record["add"].as_array().expect("add is a list").len(), 1);
    assert_eq!(record["items"], json!(3));

    assert_eq!(reader.output(first).expect("output"), vec![assistant_item("完成")]);
    assert_eq!(reader.responses[&first].len(), 1);
    assert_eq!(reader.edits.len(), 1);
    assert_eq!(reader.edits[0]["when"], json!("compaction"));
    assert_eq!(reader.notes.len(), 1);
    assert_eq!(reader.notes[0]["text"], json!("**Checking** 两个文件\n第二行"));
}

#[test]
fn reopening_a_trace_continues_its_numbering() {
    let scratch = Scratch::new("resume");
    let items = vec![user_item("第一次")];
    let body = request_body(&items);
    {
        let mut trace = Trace::new(scratch.path()).expect("open trace");
        trace.request(&body, "input", 1, None).expect("record request");
    }
    let mut trace = Trace::new(scratch.path()).expect("reopen trace");
    assert_eq!(trace.n(), 1);
    assert_eq!(trace.last().len(), 1);
    let n = trace
        .request(&request_body(&[user_item("第二次")]), "input", 2, None)
        .expect("record request");
    assert_eq!(n, 2);

    let reader = Reader::new(scratch.path()).expect("read trace");
    check(&reader).expect("every request rebuilds");
    assert_eq!(reader.requests.len(), 2);
}

// ---- 3. tampering is caught at the right line ---------------------------------------------------------------- //

#[test]
fn a_tampered_sha_names_its_line() {
    let scratch = Scratch::new("tamper-sha");
    let items = vec![user_item("列文件")];
    let body = request_body(&items);
    let mut trace = Trace::new(scratch.path()).expect("open trace");
    let first = trace.request(&body, "input", 1, None).expect("record request");
    trace.response(first, true, Map::new()).expect("record response");
    let second = trace
        .request(
            &request_body(&[items.clone(), vec![user_item("下一步")]].concat()),
            "input",
            1,
            None,
        )
        .expect("record request");

    let path = scratch.path().join(REQUESTS_FILE);
    let mut lines = read_lines(&path);
    let line = request_line(&lines, second);
    lines[line - 1] = tamper_sha(&lines[line - 1]);
    write_lines(&path, &lines);

    let reader = Reader::new(scratch.path()).expect("read trace");
    let err = check(&reader).expect_err("the altered sha must not match");
    assert!(
        err.contains(&format!("{REQUESTS_FILE} line {line}:")),
        "the error names the first bad line, got: {err}"
    );
    assert!(err.contains("hashes to"), "the error says what differed, got: {err}");
    // The untouched request still checks; only the tampered line fails.
    assert!(reader.check(first));
    assert!(!reader.check(second));
}

#[test]
fn a_tampered_item_hash_is_caught() {
    let scratch = Scratch::new("tamper-item");
    let items = vec![user_item("列文件")];
    let mut trace = Trace::new(scratch.path()).expect("open trace");
    let n = trace
        .request(&request_body(&items), "input", 1, None)
        .expect("record request");

    let reader = Reader::new(scratch.path()).expect("read trace");
    let original = reader.requests[&n].list[0].clone();
    // Point the recorded item at a different blob that exists: the body rebuilds but hashes differently.
    let other = reader
        .blobs
        .keys()
        .find(|hash| hash.as_str() != original)
        .cloned()
        .expect("the trace stores another value");

    let path = scratch.path().join(REQUESTS_FILE);
    let mut lines = read_lines(&path);
    lines[0] = tamper_item(&lines[0], &other);
    write_lines(&path, &lines);

    let reader = Reader::new(scratch.path()).expect("read trace");
    let err = check(&reader).expect_err("a different item means a different body");
    assert!(err.contains(&format!("{REQUESTS_FILE} line 1:")), "got: {err}");
    assert!(err.contains("hashes to"), "got: {err}");
    assert!(!reader.check(n));
}

// ---- 4. A-M2-10: the placeholder rebuilds and then checks ----------------------------------------------------- //

#[test]
fn a_placeholder_frame_rebuilds_and_checks() {
    let scratch = Scratch::new("rebuild");
    let items = vec![user_item("列文件"), assistant_item("好的")];
    let body = request_body(&items);
    let mut trace = Trace::new(scratch.path()).expect("open trace");
    let first = trace.request(&body, "input", 1, None).expect("record request");
    let second = trace
        .request(
            &request_body(&[items.clone(), vec![user_item("再跑一次")]].concat()),
            "input",
            1,
            None,
        )
        .expect("record request");
    // A Claude request: the breakpoint is recorded beside the unmarked item, so `sha` is over the marked body.
    let mut claude = Map::new();
    claude.insert("model".to_string(), json!("claude-x"));
    claude.insert("max_tokens".to_string(), json!(64000));
    claude.insert(
        "messages".to_string(),
        json!([{"role": "user", "content": [{"type": "text", "text": "hi"}]}]),
    );
    let third = trace
        .request(&claude, "messages", 3, Some(&[0]))
        .expect("record request");
    trace.note(None, "refusal", Map::new()).expect("record note");

    let reader = Reader::new(scratch.path()).expect("read trace");
    check(&reader).expect("the trace with placeholders rebuilds exactly");

    // The placeholder is what is on disk; the list itself lives only in the blobs.
    let frame = frame_of(&reader, first);
    assert_eq!(frame["input"], json!(HOLE));
    let item_hash = reader.requests[&first].list[0].clone();
    assert_eq!(blob_of(&reader, &item_hash), &items[0]);

    let out = scratch.path().join("rebuilt");
    reader.rebuild(&out).expect("rebuild the trace");
    let rebuilt = Reader::new(&out).expect("read the rebuilt trace");

    // The rebuilt trace passes the same check, and its frame now holds the list instead of the placeholder.
    check(&rebuilt).expect("the rebuilt trace checks");
    assert!(rebuilt.check(first) && rebuilt.check(second) && rebuilt.check(third));
    assert_eq!(rebuilt.requests.len(), 3);
    assert_eq!(frame_of(&rebuilt, first)["input"], Value::Array(items.clone()));
    assert_eq!(
        key_order(&Value::Object(frame_of(&rebuilt, first).clone())),
        key_order(&Value::Object(body.clone()))
    );

    // `cache_points` survives the rebuild: the body still carries the breakpoint on the last content block.
    let marked = rebuilt.body(third).expect("rebuild the Claude request");
    assert_eq!(
        marked["messages"][0]["content"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );
    // …while what was stored for the item is the unmarked block, so a breakpoint that moves cannot look like an edit.
    let unmarked = blob_of(&rebuilt, &rebuilt.requests[&third].list[0]);
    assert!(unmarked["content"][0].get("cache_control").is_none());

    // Rebuilding over the source would destroy the placeholders the rebuild is derived from.
    assert!(
        reader.rebuild(scratch.path()).is_err(),
        "must refuse to rebuild in place"
    );
    assert!(Reader::new(&out).expect("still readable").requests.len() == 3);
}

#[test]
fn mark_cache_points_leaves_its_input_alone() {
    let items = vec![json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})];
    let marked = mark_cache_points(&items, &[0]);
    assert_eq!(marked[0]["content"][0]["cache_control"], json!({"type": "ephemeral"}));
    assert!(
        items[0]["content"][0].get("cache_control").is_none(),
        "the input list is not changed"
    );
    assert_eq!(mark_cache_points(&items, &[]), items, "no points, no marks");
    // An index past the end is ignored rather than losing the rest of the trace.
    assert_eq!(mark_cache_points(&items, &[7]), items);
}

// ---- 5. empty traces and broken lines ----------------------------------------------------------------------- //

#[test]
fn an_empty_or_missing_trace_has_nothing_to_check() {
    let scratch = Scratch::new("empty");
    let reader = Reader::new(scratch.path()).expect("an empty directory reads as an empty trace");
    assert!(reader.requests.is_empty() && reader.blobs.is_empty());
    check(&reader).expect("nothing to verify");
    assert!(!reader.check(1));
    assert!(reader.body(1).is_err());
    assert!(reader.output(1).is_none());

    let missing = scratch.path().join("never-written");
    let reader = Reader::new(&missing).expect("a missing directory is an empty trace, as in Python");
    check(&reader).expect("nothing to verify");

    // A trace directory with both files present but empty behaves the same.
    let trace = Trace::new(scratch.path().join("files")).expect("open trace");
    drop(trace);
    fs::write(scratch.path().join("files").join(REQUESTS_FILE), "").expect("empty requests");
    fs::write(scratch.path().join("files").join(BLOBS_FILE), "").expect("empty blobs");
    check_trace(scratch.path().join("files")).expect("nothing to verify");
}

#[test]
fn a_line_cut_by_a_crash_is_skipped_and_still_counts_for_line_numbers() {
    let scratch = Scratch::new("bad-line");
    let items = vec![user_item("列文件")];
    let body = request_body(&items);
    let mut trace = Trace::new(scratch.path()).expect("open trace");
    let _first = trace.request(&body, "input", 1, None).expect("record request");
    let second = trace.request(&body, "input", 1, None).expect("record request");

    let path = scratch.path().join(REQUESTS_FILE);
    let mut lines = read_lines(&path);
    // A crash mid-write leaves half a line between the two requests.
    lines.insert(1, "{\"n\":2,\"kind\":\"resp".to_string());
    write_lines(&path, &lines);

    let reader = Reader::new(scratch.path()).expect("a broken line does not stop the reader");
    assert_eq!(reader.requests.len(), 2, "the two intact requests are still there");
    assert_eq!(reader.requests[&second].line, 3, "line numbers count the skipped line");
    check(&reader).expect("the intact requests still check");

    // Tamper the second request: the reported line is its physical line, not its index among valid records.
    let mut lines = read_lines(&path);
    let line = request_line(&lines, second);
    assert_eq!(line, 3);
    lines[line - 1] = tamper_sha(&lines[line - 1]);
    write_lines(&path, &lines);
    let reader = Reader::new(scratch.path()).expect("read trace");
    let err = check(&reader).expect_err("the altered sha must not match");
    assert!(err.starts_with(&format!("{REQUESTS_FILE} line 3:")), "got: {err}");
}

// ---- 6. cross-check against the Python runtime's own trace --------------------------------------------------- //

/// The fixture is one file: every blob line (`{"h":…`) first, then the request/response/note/edit lines.
fn split_bundle(text: &str) -> (Vec<String>, Vec<String>) {
    let mut blobs = Vec::new();
    let mut requests = Vec::new();
    for line in text.lines() {
        if line.starts_with("{\"h\":\"") {
            assert!(requests.is_empty(), "every blob line precedes the request lines");
            blobs.push(line.to_string());
        } else {
            requests.push(line.to_string());
        }
    }
    (blobs, requests)
}

/// Materialise the fixture as a real trace directory and read it back.
fn python_trace() -> (Scratch, Reader) {
    const SAMPLE: &str = include_str!("fixtures/calltrace_sample.jsonl");
    let scratch = Scratch::new("python");
    let (blobs, requests) = split_bundle(SAMPLE);
    assert!(
        !blobs.is_empty() && !requests.is_empty(),
        "the fixture holds both files"
    );
    write_lines(&scratch.path().join(BLOBS_FILE), &blobs);
    write_lines(&scratch.path().join(REQUESTS_FILE), &requests);
    let reader = Reader::new(scratch.path()).expect("read the Python trace");
    (scratch, reader)
}

#[test]
fn a_trace_written_by_python_checks_byte_for_byte() {
    let (_scratch, reader) = python_trace();
    assert_eq!(reader.requests.len(), 3, "the fixture records three requests");
    check(&reader).expect("every sha recorded by Python reproduces here");

    // `body` is what Python sent: non-ASCII kept in the values, key order as inserted.
    let first = reader.body(1).expect("rebuild request 1");
    assert_eq!(
        first["instructions"],
        json!("你是 Freehand。\n保持简洁，不要解释工具。")
    );
    assert_eq!(first["tools"][0]["name"], json!("bash"));
    assert_eq!(first["temperature"], json!(0.7));
    assert_eq!(
        key_order(&first),
        vec![
            "model",
            "instructions",
            "tools",
            "input",
            "temperature",
            "max_output_tokens",
            "stream"
        ]
    );

    // Append-only growth survived the round trip.
    assert_eq!(reader.requests[&2].record["keep"], json!(2));
    assert_eq!(reader.requests[&2].record["add"].as_array().expect("add").len(), 1);

    // The Claude request's breakpoint is put back by `body`, not by what was stored for the item.
    let third = reader.body(3).expect("rebuild request 3");
    assert_eq!(
        third["messages"][0]["content"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );
    let stored = blob_of(&reader, &reader.requests[&3].list[0]);
    assert!(stored["content"][0].get("cache_control").is_none());

    // Responses, notes and edits are separated the way `Reader.__init__` separates them.
    assert_eq!(reader.responses[&1].len(), 1);
    assert_eq!(reader.responses[&1][0]["ok"], json!(true));
    assert_eq!(reader.responses[&2][0]["status"], json!(429));
    assert_eq!(reader.notes.len(), 1);
    assert_eq!(reader.notes[0]["kind"], json!("summary"));
    assert_eq!(reader.edits.len(), 1);
    assert_eq!(reader.edits[0]["removed"].as_array().expect("removed").len(), 1);
    assert_eq!(
        reader.output(1).expect("output 1"),
        vec![json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "已完成"}]})]
    );
    assert!(reader.output(2).is_none(), "request 2 failed, so it has no output");
}

#[test]
fn blob_hashes_match_pythons_compact_spelling() {
    let (scratch, reader) = python_trace();
    // Re-hash every stored value with our compact writer. A spelling difference (a float, an escape, a separator)
    // shows up here as a different `h`, which is exactly the bug that would break dedup and `frame` reconstruction.
    let mut rebuilt = Trace::new(scratch.path().join("rehash")).expect("open trace");
    let mut same: HashSet<String> = HashSet::new();
    for (hash, value) in &reader.blobs {
        let ours = rebuilt.put(value).expect("hash the value");
        assert_eq!(&ours, hash, "compact JSON for {value} hashes differently");
        same.insert(ours);
    }
    assert_eq!(same.len(), reader.blobs.len());
    assert_eq!(same.len(), 8, "the fixture stores eight distinct values");
}
