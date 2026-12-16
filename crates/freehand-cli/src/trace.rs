//! `trace`: what a session's model calls were sent and got back, and whether the log still rebuilds.
//!
//! Ported from `cli.cmd_trace` (`cmd_trace`) on top of `freehand_providers::calltrace`, which owns the trace
//! format. Three modes, in the order upstream tests them: `--request N` prints one request body exactly as it was
//! sent, `--verify` rebuilds every request and compares its sha256, and the default is the per-request summary
//! table. Every message and exit code here is upstream's, because scripts grep them.
//!
//! Two upstream surface points have no home in this build: the positional `ID` (a session id or unique prefix) and
//! `-o/--output` are not in `main.rs`'s `Trace` variant, which this workstream may not change, so the session is
//! always the newest one started in this directory and a request is always printed to stdout. `--request` is
//! `type=int` upstream (`cli.main`): a session id or a prefix is not a request selector, and does not select one
//! here either.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use freehand_core::py::truthy_opt as truthy;
use freehand_providers::calltrace::{self, Reader};
use freehand_providers::jsonpy;
use freehand_session::store;
use serde_json::{Map, Value};

pub fn run(id: Option<String>, request: Option<String>, verify: bool, output: Option<String>) -> Result<i32, String> {
    let dir = match select_session(id.as_deref())? {
        Some(dir) => dir,
        None => {
            if id.as_deref().filter(|wanted| !wanted.is_empty()).is_none() {
                // `cli.run_print`: no id and nothing started here.
                eprintln!("No session here yet (pass a session ID).");
            }
            return Ok(1);
        }
    };
    let name = dir_name(&dir);
    let trace = calltrace::trace_dir(&dir);
    let reader = Reader::new(&trace).map_err(|reason| format!("cannot read {}: {reason}", trace.display()))?;
    if reader.requests.is_empty() {
        // `cli.run_print`.
        eprintln!("{name} has no call trace: sessions record one from this version of Freehand on.");
        return Ok(1);
    }
    if let Some(request) = request {
        // `cli.run_print`: a request wins over `--verify` when both are given.
        return show_request(&reader, &request, output.as_deref());
    }
    if verify {
        return check(&reader);
    }
    summary(&reader, &name);
    Ok(0)
}

/// `cli.run_print`: `--resume`-style `session.find(id)` for the positional ID, else the newest session here.
fn select_session(id: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(wanted) = id.filter(|wanted| !wanted.is_empty()) else {
        return latest_session();
    };
    let root = freehand_session::sessions_dir();
    match store::find(&root, wanted) {
        Ok(Some(session)) => Ok(Some(session.dir)),
        Ok(None) => {
            eprintln!("No single session matches '{wanted}' (see `freehand sessions`).");
            Ok(None)
        }
        Err(error) => Err(format!("could not read the sessions: {error}")),
    }
}

/// The newest session started in this directory (`cli.run_print`), as `sessions list` orders them.
fn latest_session() -> Result<Option<PathBuf>, String> {
    let root = freehand_session::sessions_dir();
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    let found =
        store::for_cwd(&root, &cwd, false).map_err(|error| format!("could not read {}: {error}", root.display()))?;
    Ok(found.into_iter().next().map(|session| session.dir))
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ----------------------------------------------------------------------------------------------------------------------
// `--request N`

/// `cli.run_print`: request `n` as `json.dumps(body, indent=1, ensure_ascii=False) + "\n"`, to stdout or to
/// `-o/--output` with upstream's "written to" sentence.
fn show_request(reader: &Reader, wanted: &str, output: Option<&str>) -> Result<i32, String> {
    let Ok(n) = wanted.trim().parse::<i64>() else {
        eprintln!("freehand: error: argument --request: invalid int value: '{wanted}'");
        return Ok(2);
    };
    let known = if n > 0 {
        reader.requests.contains_key(&(n as u64))
    } else {
        false
    };
    if !known {
        let max = reader.requests.keys().next_back().copied().unwrap_or(0);
        eprintln!("No request {n}; this session has 1 to {max}.");
        return Ok(1);
    }
    let body = reader
        .body(n as u64)
        .map_err(|reason| format!("cannot rebuild request {n}: {reason}"))?;
    let text = indent_one(&body);
    match output {
        Some(path) => {
            std::fs::write(path, &text).map_err(|error| format!("could not write {path}: {error}"))?;
            println!(
                "Request {n} written to {path}{}",
                if reader.check(n as u64) {
                    ""
                } else {
                    " (it does NOT match the recorded hash)"
                }
            );
        }
        None => print!("{text}"),
    }
    Ok(0)
}

/// `--verify`: every request's rebuilt sha256 against the one the line records (`cli.run_print`).
///
/// The sentence and the exit code are upstream's. The line number and reason upstream leaves out come from
/// `Reader::verify`, on stderr, so a person can find the edit that broke the log.
fn check(reader: &Reader) -> Result<i32, String> {
    let bad: Vec<u64> = reader.requests.keys().copied().filter(|n| !reader.check(*n)).collect();
    let total = reader.requests.len();
    let line = format!("{} of {} requests rebuild exactly as sent", total - bad.len(), total);
    if bad.is_empty() {
        println!("{line}");
        return Ok(0);
    }
    let numbers = bad.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
    println!("{line}; these do not: {numbers}");
    if let Err(reason) = reader.verify() {
        eprintln!("{reason}");
    }
    Ok(1)
}

// ----------------------------------------------------------------------------------------------------------------------
// The default summary (`cli.run_print`)

fn summary(reader: &Reader, name: &str) {
    // `edits.setdefault(ev["turn"], []).append(ev)`, then popped by the request whose turn is one past it.
    let mut by_turn: BTreeMap<i64, Vec<&Map<String, Value>>> = BTreeMap::new();
    for edit in &reader.edits {
        let turn = edit.get("turn").and_then(Value::as_i64).unwrap_or(0);
        by_turn.entry(turn).or_default().push(edit);
    }
    let failed = reader
        .responses
        .values()
        .flatten()
        .filter(|record| !truthy(record.get("ok")))
        .count();
    let size = directory_size(reader.dir()) / 1e6;
    println!(
        "{name} · {} requests ({failed} failed) · {} context edits · trace {size:.1} MB",
        reader.requests.len(),
        reader.edits.len()
    );
    println!("{:>4}  {:>4}  {:>5}  {:>4}  outcome", "#", "turn", "items", "new");
    for (n, request) in &reader.requests {
        let turn = request.record.get("turn").and_then(Value::as_i64).unwrap_or(0);
        for event in by_turn.remove(&(turn - 1)).unwrap_or_default() {
            println!(
                "      edit ({}): {} items removed, {} written, {} in the transcript after it",
                text(event.get("when")),
                count(event.get("removed")),
                count(event.get("added")),
                count(event.get("after"))
            );
        }
        let what = outcome(reader.responses.get(n).and_then(|records| records.last()));
        let items = request.record.get("items").and_then(Value::as_u64).unwrap_or(0);
        let new = request.record.get("add").and_then(Value::as_array).map_or(0, Vec::len);
        println!("{n:>4}  {turn:>4}  {items:>5}  {new:>4}  {what}");
    }
    println!("freehand trace ID --request N prints a request exactly as sent; --verify checks them all.");
}

/// The outcome column: upstream's `ok`/`failed`/`no outcome` spelling (`cli.first_message`).
fn outcome(record: Option<&Map<String, Value>>) -> String {
    let Some(record) = record else {
        return "no outcome (cut short)".to_string();
    };
    if record.get("ok").and_then(Value::as_bool) == Some(true) {
        let usage = record.get("usage").and_then(Value::as_object);
        let input = usage
            .and_then(|usage| usage.get("input_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let output = usage
            .and_then(|usage| usage.get("output_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        return format!("ok · {} in, {} out", thousands(input), thousands(output));
    }
    let reason = ["status", "error_type"]
        .iter()
        .filter_map(|field| record.get(*field))
        .find(|value| truthy(Some(value)))
        .map(|value| text(Some(value)));
    let reason = reason
        .filter(|reason| !reason.is_empty())
        .unwrap_or_else(|| "no answer".to_string());
    format!("failed: {reason}")
}

// ----------------------------------------------------------------------------------------------------------------------
// Spellings

/// `json.dumps(value, indent=1, ensure_ascii=False)` plus the trailing newline (`cli.run_print`).
///
/// Python's indented encoder puts one space per level, `": "` after a key and a newline between items; scalars are
/// spelled exactly as the compact encoder spells them, which `jsonpy::dumps` already does.
fn indent_one(value: &Value) -> String {
    let mut out = String::new();
    write_indented(&mut out, value, 0);
    out.push('\n');
    out
}

fn write_indented(out: &mut String, value: &Value, level: usize) {
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(",\n");
                }
                push_spaces(out, level + 1);
                write_indented(out, item, level + 1);
            }
            out.push('\n');
            push_spaces(out, level);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            out.push_str("{\n");
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(",\n");
                }
                push_spaces(out, level + 1);
                out.push_str(&jsonpy::dumps(&Value::String(key.clone())));
                out.push_str(": ");
                write_indented(out, item, level + 1);
            }
            out.push('\n');
            push_spaces(out, level);
            out.push('}');
        }
        // Empty arrays and objects, and every scalar.
        leaf => out.push_str(&jsonpy::dumps(leaf)),
    }
}

fn push_spaces(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push(' ');
    }
}

/// `sum(f.stat().st_size for f in trace_dir.iterdir())`.
fn directory_size(dir: &Path) -> f64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| entry.metadata().ok())
                .map(|metadata| metadata.len() as f64)
                .sum()
        })
        .unwrap_or(0.0)
}

/// `str(value)` for the fields a record carries.
fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn count(value: Option<&Value>) -> usize {
    value.and_then(Value::as_array).map_or(0, Vec::len)
}

/// Python's `f"{n:,}"`.
fn thousands(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    if value < 0 {
        out.push('-');
    }
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `indent=1` puts one space per level and `ensure_ascii=False` keeps CJK as UTF-8 (`cli.run_print`).
    #[test]
    fn indented_output_matches_json_dumps_indent_one() {
        let value = json!({"model": "gpt", "input": [{"role": "user", "content": "中文"}], "x": []});
        assert_eq!(
            indent_one(&value),
            concat!(
                "{\n \"model\": \"gpt\",\n \"input\": [\n  {\n   \"role\": \"user\",\n   \"content\": \"中文\"\n  }\n ],\n",
                " \"x\": []\n}\n"
            )
        );
    }

    /// The outcome column's three spellings (`cli.first_message`).
    #[test]
    fn outcomes_read_like_upstream() {
        assert_eq!(outcome(None), "no outcome (cut short)");
        let ok = json!({"ok": true, "usage": {"input_tokens": 1500, "output_tokens": 7}});
        assert_eq!(outcome(ok.as_object()), "ok · 1,500 in, 7 out");
        let failed = json!({"ok": false});
        assert_eq!(outcome(failed.as_object()), "failed: no answer");
        let typed = json!({"ok": false, "error_type": "rate_limit"});
        assert_eq!(outcome(typed.as_object()), "failed: rate_limit");
    }

    #[test]
    fn thousands_separates_every_three_digits() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
