//! Test fixture: a scripted `freehand-rs -p - --json` look-alike.
//!
//! The task text arrives on stdin (`-p -`, like the real CLI) and carries one `FAKE:{...}` line (put it in a
//! localfile trigger's `body`). It controls how the fake Worker behaves: `sleep_ms`, `tick_ms`, `sidecar`/`block`,
//! report `status`/`summary`/`question`/`handback`, sidecar-vs-block conflict values, `result_status`,
//! `exit_code`, `no_result`. `argv_echo` makes it report the arguments it received (the runner must not put the
//! task text there, review R2).
//! Never installed; tests point `RuntimeOptions::worker_bin` (or `FREEHAND_SUPERAGENT_BIN`) at this binary.

use std::io::{Read, Write};
use std::time::Duration;

use serde_json::{json, Value};

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|at| args.get(at + 1).cloned())
}

/// `--resume=<id>` (the runner also accepts the older two-token form for robustness in tests).
fn resume_value(args: &[String]) -> Option<String> {
    if let Some(value) = args.iter().find_map(|arg| arg.strip_prefix("--resume=")) {
        return Some(value.to_string());
    }
    flag_value(args, "--resume")
}

/// The `-p` value, reading stdin when it is `-` (same contract as `freehand-cli/src/headless.rs`).
fn task_text(args: &[String]) -> String {
    let value = flag_value(args, "-p").unwrap_or_default();
    if value.trim() != "-" {
        return value;
    }
    let mut text = String::new();
    let _ = std::io::stdin().read_to_string(&mut text);
    text
}

fn emit(value: &Value) {
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{value}");
    let _ = stdout.flush();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = task_text(&args);
    let resume = resume_value(&args);
    let config: Value = task
        .lines()
        .filter_map(|line| line.trim().strip_prefix("FAKE:"))
        .next_back()
        .and_then(|text| serde_json::from_str::<Value>(text.trim()).ok())
        .unwrap_or_else(|| json!({}));
    let get_str = |key: &str, default: &str| config.get(key).and_then(Value::as_str).unwrap_or(default).to_string();
    let get_bool = |key: &str, default: bool| config.get(key).and_then(Value::as_bool).unwrap_or(default);
    let get_u64 = |key: &str, default: u64| config.get(key).and_then(Value::as_u64).unwrap_or(default);
    let session_id = resume
        .clone()
        .unwrap_or_else(|| format!("fake-{}-{}", std::process::id(), get_u64("nonce", 1)));
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    emit(&json!({
        "type": "session", "schema": 1, "id": session_id, "path": cwd, "version": "fake-worker", "resumed": resume.is_some()
    }));
    if get_bool("echo_task", false) {
        emit(&json!({"type": "text", "delta": task}));
    }
    if get_bool("argv_echo", false) {
        emit(&json!({"type": "text", "delta": args.join(" ")}));
    }
    // Flood knobs (review R3): one unterminated stdout line far above any sane per-line cap, and a stderr
    // stream far above the tail the runner keeps. The runner must survive both and still finish the report.
    let huge_line = get_u64("huge_line_bytes", 0);
    if huge_line > 0 {
        let mut stdout = std::io::stdout();
        let chunk = vec![b'x'; 8192];
        let mut left = huge_line;
        while left > 0 {
            let take = left.min(chunk.len() as u64) as usize;
            let _ = stdout.write_all(&chunk[..take]);
            left -= take as u64;
        }
        let _ = stdout.write_all(b"\n");
        let _ = stdout.flush();
    }
    let stderr_bytes = get_u64("stderr_bytes", 0);
    if stderr_bytes > 0 {
        let mut stderr = std::io::stderr();
        let chunk = vec![b'e'; 8192];
        let mut left = stderr_bytes;
        while left > 0 {
            let take = left.min(chunk.len() as u64) as usize;
            let _ = stderr.write_all(&chunk[..take]);
            left -= take as u64;
        }
        let _ = stderr.write_all(b"STDERR-TAIL-MARK");
        let _ = stderr.flush();
    }
    let sleep_ms = get_u64("sleep_ms", 0);
    let tick_ms = get_u64("tick_ms", 0);
    let mut remaining = sleep_ms;
    while remaining > 0 {
        let step = if tick_ms > 0 { remaining.min(tick_ms) } else { remaining };
        std::thread::sleep(Duration::from_millis(step));
        remaining -= step;
        if tick_ms > 0 {
            emit(&json!({"type": "text", "delta": "working..."}));
        }
    }
    let status = get_str("status", "ready");
    let summary = get_str("summary", "done");
    let question = config.get("question").and_then(Value::as_str).map(str::to_string);
    let handback = get_bool("handback", false);
    let report = |status: &str, summary: &str| -> String {
        json!({"status": status, "summary": summary, "question": question, "handback": handback}).to_string()
    };
    let sidecar_status = get_str("sidecar_status", &status);
    let sidecar_summary = get_str("sidecar_summary", &summary);
    let block_status = get_str("block_status", &status);
    let block_summary = get_str("block_summary", &summary);
    if get_bool("sidecar", true) {
        if let Ok(path) = std::env::var("FREEHAND_SUPERAGENT_REPORT_FILE") {
            let path = std::path::PathBuf::from(path);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, report(&sidecar_status, &sidecar_summary));
        }
    }
    let result_status = get_str("result_status", "done");
    let summary_value = if get_bool("block", true) {
        Value::String(format!(
            "{summary}\n```superagent-report\n{}\n```\n",
            report(&block_status, &block_summary)
        ))
    } else {
        Value::String(summary.clone())
    };
    emit(&json!({
        "type": "result", "status": result_status,
        "summary": if get_bool("no_result", false) { Value::Null } else { summary_value },
        "session": cwd, "model": "fake-worker", "usage": {"model_calls": 1, "tool_calls": 0}
    }));
    let exit_code = match config.get("exit_code").and_then(Value::as_i64) {
        Some(code) => code as i32,
        None => {
            if result_status == "error" {
                1
            } else {
                0
            }
        }
    };
    std::process::exit(exit_code);
}
