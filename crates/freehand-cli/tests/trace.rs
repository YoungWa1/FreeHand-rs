//! M4 acceptance for `freehand trace` (`cli.run_print` over `runtime/calltrace.py`).
//!
//! Each test drives the real binary against its own `$FREEHAND_HOME` and working directory and builds its trace with
//! `freehand_providers::calltrace::Trace` — the writer the runtime itself uses, so the hashes are the real ones.
//! Nothing here reads or writes the developer's `~/.freehand`, and no test reaches a model.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_providers::calltrace::Trace;
use freehand_session::store;
use serde_json::{json, Map, Value};

mod common;

use common::*;

struct Sandbox {
    base: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("freehand-m4-trace-{name}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        Sandbox { base, home, work }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_freehand"))
            .env("FREEHAND_HOME", &self.home)
            .current_dir(&self.work)
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("FREEHAND_API_KEY")
            .args(args)
            .output()
            .expect("the freehand binary runs")
    }

    /// A session as an earlier run would have left it, so `for_cwd` finds it.
    fn make_session(&self, id: &str, asked: f64) -> PathBuf {
        let dir = self.home.join("sessions").join(id);
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let cwd = store::normalize_cwd(&self.work);
        let body = json!({
            "id": id,
            "cwd": cwd,
            "project": cwd,
            "created": "2026-01-01T00:00:00+0800",
            "interactive": false,
            "title": "Trace test",
        });
        std::fs::write(dir.join("session.json"), serde_json::to_string_pretty(&body).unwrap()).unwrap();
        let meta = json!({"turn": 1, "model_calls": 2, "tool_calls": 0, "input_tokens": 10, "output_tokens": 2});
        std::fs::write(
            dir.join(".state").join("meta.json"),
            serde_json::to_string(&meta).unwrap(),
        )
        .unwrap();
        let messages = json!([{"time": asked}]);
        std::fs::write(dir.join("messages.json"), serde_json::to_string(&messages).unwrap()).unwrap();
        dir
    }

    fn trace_dir(&self, id: &str) -> PathBuf {
        self.home.join("trace").join(id)
    }

    /// Two recorded calls: request 1 answers, request 2 is the follow-up that carries both items.
    fn write_trace(&self, id: &str, model: &str) {
        let mut trace = Trace::new(self.trace_dir(id)).unwrap();
        let first = json!({"role": "user", "content": "你好"});
        let second = json!({"role": "assistant", "content": "hi"});
        let mut body = Map::new();
        body.insert("model".to_string(), json!(model));
        body.insert("input".to_string(), json!([first]));
        let n = trace.request(&body, "input", 1, None).unwrap();
        let mut fields = Map::new();
        fields.insert("usage".to_string(), json!({"input_tokens": 12, "output_tokens": 3}));
        fields.insert("output".to_string(), json!([{"role": "assistant", "content": "hi"}]));
        trace.response(n, true, fields).unwrap();

        let mut body = Map::new();
        body.insert("model".to_string(), json!(model));
        body.insert("input".to_string(), json!([first, second]));
        let n = trace.request(&body, "input", 2, None).unwrap();
        let mut fields = Map::new();
        fields.insert("usage".to_string(), json!({"input_tokens": 20, "output_tokens": 4}));
        trace.response(n, true, fields).unwrap();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// The line in `requests.jsonl` holding request `n`, 1-based.
fn request_line(dir: &Path, n: u64) -> usize {
    let text = std::fs::read_to_string(dir.join("requests.jsonl")).unwrap();
    text.lines()
        .position(|line| {
            let record: Value = serde_json::from_str(line).unwrap();
            record.get("kind").and_then(Value::as_str) == Some("request")
                && record.get("n").and_then(Value::as_u64) == Some(n)
        })
        .expect("the request line is there")
        + 1
}

// ----------------------------------------------------------------------------------------------------------------------
// `--request N`

#[test]
fn request_prints_the_recorded_body_as_indent_one_json() {
    let sandbox = Sandbox::new("request-body");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let output = sandbox.run(&["trace", "--request", "1"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "{\n \"model\": \"gpt-test\",\n \"input\": [\n  {\n   \"role\": \"user\",\n   \"content\": \"你好\"\n  }\n ]\n}\n"
    );
    assert!(stderr(&output).is_empty());
}

#[test]
fn request_out_of_range_reports_the_range_and_exits_1() {
    let sandbox = Sandbox::new("request-range");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let output = sandbox.run(&["trace", "--request", "5"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "No request 5; this session has 1 to 2.\n");
    assert!(stdout(&output).is_empty());
}

#[test]
fn request_below_one_is_out_of_range_instead_of_wrapping() {
    let sandbox = Sandbox::new("request-zero");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let output = sandbox.run(&["trace", "--request", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "No request 0; this session has 1 to 2.\n");
}

#[test]
fn request_that_is_not_an_integer_is_the_usage_error() {
    let sandbox = Sandbox::new("request-usage");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let output = sandbox.run(&["trace", "--request", "abc"]);
    assert_eq!(output.status.code(), Some(2), "argparse's exit code for a bad int");
    assert_eq!(
        stderr(&output),
        "freehand: error: argument --request: invalid int value: 'abc'\n"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// `--verify`

#[test]
fn verify_passes_on_an_untouched_trace() {
    let sandbox = Sandbox::new("verify-ok");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let output = sandbox.run(&["trace", "--verify"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "2 of 2 requests rebuild exactly as sent\n");
    assert!(stderr(&output).is_empty());
}

#[test]
fn verify_names_the_first_line_that_no_longer_matches() {
    let sandbox = Sandbox::new("verify-bad");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let dir = sandbox.trace_dir("20260101-000000-aaaaaa");
    let line = request_line(&dir, 2);
    let path = dir.join("requests.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let record = lines[line - 1].clone();
    let start = record.find("\"sha\":\"").expect("the request line records a sha") + 7;
    let mut bytes = record.into_bytes();
    bytes[start..start + 64].iter_mut().for_each(|byte| *byte = b'0');
    lines[line - 1] = String::from_utf8(bytes).unwrap();
    std::fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();

    let output = sandbox.run(&["trace", "--verify"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        "1 of 2 requests rebuild exactly as sent; these do not: 2\n"
    );
    let reason = stderr(&output);
    assert!(
        reason.starts_with(&format!("requests.jsonl line {line}: request 2: ")),
        "the first broken line and its number: {reason}"
    );
    assert!(reason.contains("hashes to"), "the reason: {reason}");
}

// ----------------------------------------------------------------------------------------------------------------------
// Empty traces and lines cut by a crash

#[test]
fn a_session_without_a_trace_says_so_and_exits_1() {
    let sandbox = Sandbox::new("no-trace");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    let output = sandbox.run(&["trace", "--verify"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stderr(&output),
        "20260101-000000-aaaaaa has no call trace: sessions record one from this version of Freehand on.\n"
    );
    assert!(stdout(&output).is_empty());
}

#[test]
fn a_line_cut_by_a_crash_is_skipped_by_both_modes() {
    let sandbox = Sandbox::new("bad-json");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let path = sandbox.trace_dir("20260101-000000-aaaaaa").join("requests.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{\"kind\":\"response\",\"n\":2,\"ok\":tr");
    std::fs::write(&path, text).unwrap();

    // The reader skips it, so the hash check still covers exactly the two request lines.
    let output = sandbox.run(&["trace", "--verify"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "2 of 2 requests rebuild exactly as sent\n");

    // And the request before it still prints.
    let output = sandbox.run(&["trace", "--request", "2"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("\"assistant\""));
}

// ----------------------------------------------------------------------------------------------------------------------
// Which session

#[test]
fn the_newest_session_in_this_directory_is_the_one_read() {
    let sandbox = Sandbox::new("latest");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.make_session("20260102-000000-bbbbbb", 2_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "old-model");
    sandbox.write_trace("20260102-000000-bbbbbb", "new-model");

    let output = sandbox.run(&["trace", "--request", "1"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("\"new-model\""),
        "the newer session: {}",
        stdout(&output)
    );
    assert!(!stdout(&output).contains("old-model"));

    let output = sandbox.run(&["trace", "--verify"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "2 of 2 requests rebuild exactly as sent\n");
}

#[test]
fn with_no_session_here_it_asks_for_one() {
    let sandbox = Sandbox::new("none");
    let output = sandbox.run(&["trace"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "No session here yet (pass a session ID).\n");
}

// ----------------------------------------------------------------------------------------------------------------------
// The default summary

#[test]
fn the_default_summary_lists_each_request_with_its_outcome() {
    let sandbox = Sandbox::new("summary");
    sandbox.make_session("20260101-000000-aaaaaa", 1_000.0);
    sandbox.write_trace("20260101-000000-aaaaaa", "gpt-test");
    let output = sandbox.run(&["trace"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("20260101-000000-aaaaaa · 2 requests (0 failed) · 0 context edits · trace "),
        "the header: {}",
        lines[0]
    );
    assert!(lines[0].ends_with(" MB"), "the trace size: {}", lines[0]);
    assert_eq!(lines[1], "   #  turn  items   new  outcome");
    assert_eq!(lines[2], "   1     1      1     1  ok · 12 in, 3 out");
    assert_eq!(lines[3], "   2     2      2     1  ok · 20 in, 4 out");
    assert_eq!(
        lines[4],
        "freehand trace ID --request N prints a request exactly as sent; --verify checks them all."
    );
    assert_eq!(lines.len(), 5);
}
