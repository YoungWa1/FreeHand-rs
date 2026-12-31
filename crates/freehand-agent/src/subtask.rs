//! Optional `subtask` tool (`FREEHAND_SUBTASKS=1`): delegate an independent piece of work to a fresh FreeHand session
//! running as a child `freehand -p <task> --json` process, and hand its final answer back as the tool result.
//!
//! Off by default: with the environment variable unset the tool is not in the model's tool list (exact upstream
//! behavior) and a call named `subtask` is still reported as `unknown tool subtask`. When enabled:
//!
//! * every subtask call in one turn is started **concurrently** (bounded by `FREEHAND_SUBTASK_CONCURRENCY`, default 4),
//!   and the results are recorded in the order the model asked for them;
//! * children run with `FREEHAND_SUBTASK_DEPTH = depth + 1`; at `FREEHAND_SUBTASK_MAX_DEPTH` (default 2) the tool is
//!   no longer offered, so recursion ends;
//! * the child inherits the session's provider/api_base/model/key variable as ordinary CLI flags (and inherits
//!   `FREEHAND_HOME`, the approval-gate environment and the failover plan), works in the same workdir with a fresh
//!   session, and is killed as a process tree on timeout (`FREEHAND_SUBTASK_TIMEOUT_S`, default 600) or cancellation.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub const ENV_ENABLE: &str = "FREEHAND_SUBTASKS";
pub const ENV_DEPTH: &str = "FREEHAND_SUBTASK_DEPTH";
/// Marks the child process of a subtask. The unified runtime (`freehand-rs`) reads it and does not pick the
/// routing pool again: the child already inherits the parent's failover environment, and a pool route would
/// override the connection flags passed below.
pub const ENV_CHILD: &str = "FREEHAND_SUBTASK_CHILD";
pub const ENV_MAX_DEPTH: &str = "FREEHAND_SUBTASK_MAX_DEPTH";
pub const ENV_CONCURRENCY: &str = "FREEHAND_SUBTASK_CONCURRENCY";
pub const ENV_TIMEOUT: &str = "FREEHAND_SUBTASK_TIMEOUT_S";
pub const DEFAULT_MAX_DEPTH: u32 = 2;
pub const DEFAULT_CONCURRENCY: usize = 4;
pub const DEFAULT_TIMEOUT_S: u64 = 600;

/// Whether the tool is offered at this recursion depth.
pub fn enabled_for(flag: Option<&str>, depth: u32, max_depth: u32) -> bool {
    matches!(flag, Some("1") | Some("true")) && depth < max_depth
}

pub fn enabled() -> bool {
    enabled_for(std::env::var(ENV_ENABLE).ok().as_deref(), depth(), max_depth())
}

pub fn depth() -> u32 {
    std::env::var(ENV_DEPTH)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

pub fn max_depth() -> u32 {
    std::env::var(ENV_MAX_DEPTH)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_MAX_DEPTH)
}

pub fn concurrency() -> usize {
    std::env::var(ENV_CONCURRENCY)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .map(|value| value.min(16))
        .unwrap_or(DEFAULT_CONCURRENCY)
}

pub fn default_timeout_s() -> u64 {
    std::env::var(ENV_TIMEOUT)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .map(|value| value.min(3600))
        .unwrap_or(DEFAULT_TIMEOUT_S)
}

/// The `subtask` tool schema, in the same shape as `freehand_core::tools::tool_specs()` entries.
pub fn tool_spec() -> Value {
    json!({
        "type": "function",
        "name": "subtask",
        "description": "Delegate an independent piece of work to a fresh FreeHand session and get its final answer \
    back as the result. The child works in the same working directory with its own transcript and can run commands; \
    it does not see this conversation, so give it a complete, self-contained task. Several subtask calls in one turn run \
    concurrently; this tool is unavailable to sub-agents at the depth limit.",
        "parameters": {
            "type": "object",
            "properties": {
                "task": {"type": "string", "description": "The complete task for the sub-agent."},
                "timeout_s": {"type": "integer", "description": "Seconds before the sub-agent is stopped."}
            },
            "required": ["task"],
            "additionalProperties": false
        }
    })
}

/// The core executable used for children: `FREEHAND_SUBTASK_BIN` / `FREEHAND_BIN`, this executable when it is the
/// `freehand` core binary or the unified runtime (`freehand-rs`), else a sibling `freehand-rs(.exe)` / `freehand(.exe)`
/// (e.g. beside `freehand-desktop.exe`).
pub fn resolve_binary() -> Option<PathBuf> {
    for key in ["FREEHAND_SUBTASK_BIN", "FREEHAND_BIN"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_string_lossy().to_ascii_lowercase();
    if is_core_or_runtime(&stem) {
        return Some(exe);
    }
    let dir = exe.parent()?;
    sibling_names()
        .iter()
        .map(|name| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// `freehand` is the core CLI itself; `freehand-rs` is the unified runtime that links the core in-process, so a
/// subtask can spawn this same executable and still reach the core through it.
fn is_core_or_runtime(stem: &str) -> bool {
    matches!(stem, "freehand" | "freehand-rs")
}

/// Sibling executables searched when this process is neither the core nor the unified runtime (the desktop shell):
/// the unified runtime first, matching the shell's own preference, then the pre-unification core binary.
fn sibling_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["freehand-rs.exe", "freehand.exe", "freehand"]
    } else {
        &["freehand-rs", "freehand", "freehand.exe"]
    }
}

/// The child's argv: a headless JSON run of the task with the session's connection settings as normal flags.
pub fn child_args(cfg: &Value, task: &str) -> Vec<String> {
    // `--print=<task>` is a single argv value: a task starting with `-` (e.g. `--json ...` or `--model x`) must not
    // be mistaken for a flag by the child's clap parser. clap accepts `--print=value` for the `-p/--print`
    // `Option<String>` (`crates/freehand-cli/src/lib.rs`), and the text after `=` is taken verbatim even when it
    // begins with a dash.
    let mut args = vec![format!("--print={task}"), "--json".to_string()];
    for (key, flag) in [
        ("provider", "--provider"),
        ("api_base", "--api-base"),
        ("api_key_env", "--api-key-env"),
        ("model", "--model"),
        ("reasoning_effort", "--effort"),
    ] {
        if let Some(value) = cfg.get(key).and_then(Value::as_str).filter(|value| !value.is_empty()) {
            args.push(flag.to_string());
            args.push(value.to_string());
        }
    }
    args
}

/// Bytes of the child's stdout/stderr kept in memory: the tail, where the `result` event lives.
pub const MAX_CAPTURE_BYTES: usize = 4 * 1024 * 1024;
/// Prepended to a captured stream that was cut down to its tail.
const TRUNCATED_MARKER: &str = "[subtask output truncated: kept the last 4 MiB]\n";
/// The summary length `parse_outcome` keeps when the caller has no config limit (`tool_output_max_chars`).
pub const DEFAULT_SUMMARY_MAX_CHARS: usize = crate::bash::DEFAULT_OUTPUT_MAX_CHARS;

/// Append `bytes` to a tail buffer, dropping from the front once it grows past `limit`. Returns whether it cut.
fn push_tail(buf: &mut Vec<u8>, bytes: &[u8], limit: usize) -> bool {
    buf.extend_from_slice(bytes);
    if buf.len() > limit {
        let cut = buf.len() - limit;
        buf.drain(..cut);
        true
    } else {
        false
    }
}

/// `summary` cut to `limit` characters, keeping the head (the answer starts there) and marking the cut.
pub fn truncate_summary(summary: &str, limit: usize) -> String {
    let limit = limit.max(1);
    let total = summary.chars().count();
    if total <= limit {
        return summary.to_string();
    }
    let head: String = summary.chars().take(limit).collect();
    format!("{head}\n[subtask summary truncated: {total} chars total, showing first {limit}]")
}

/// Read the child's `--json` stdout: the last `result` event is the answer.
pub fn parse_outcome(stdout: &str, stderr: &str) -> Result<String, String> {
    parse_outcome_with_limit(stdout, stderr, DEFAULT_SUMMARY_MAX_CHARS)
}

/// [`parse_outcome`] with the `tool_output_max_chars` budget for the summary (the result is tool output the model
/// reads, so an unbounded child answer must not flood the parent's transcript).
pub fn parse_outcome_with_limit(stdout: &str, stderr: &str, max_chars: usize) -> Result<String, String> {
    let mut result: Option<Value> = None;
    for line in stdout.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            if value.get("type").and_then(Value::as_str) == Some("result") {
                result = Some(value);
            }
        }
    }
    let Some(result) = result else {
        let tail: String = if stderr.trim().is_empty() { stdout } else { stderr }
            .chars()
            .rev()
            .take(500)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("subtask produced no result event: {}", tail.trim()));
    };
    let status = result.get("status").and_then(Value::as_str).unwrap_or("unknown");
    let summary = result.get("summary").and_then(Value::as_str).unwrap_or("");
    if matches!(status, "done" | "replied") {
        Ok(if summary.is_empty() {
            format!("(subtask finished with status {status} and no summary)")
        } else {
            truncate_summary(summary, max_chars)
        })
    } else {
        Err(format!(
            "subtask {status}: {}",
            if summary.is_empty() {
                "(no summary)".to_string()
            } else {
                truncate_summary(summary, max_chars)
            }
        ))
    }
}

/// What the loop calls for a subtask tool call. `cancel` is the turn's stop token; `semaphore` bounds concurrency.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    cfg: &Value,
    task: &str,
    cwd: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    semaphore: Arc<Semaphore>,
    binary: &Path,
    parent_depth: u32,
    slot: usize,
    progress: Option<std::sync::Arc<dyn Fn(&str, Value) + Send + Sync>>,
) -> Result<String, String> {
    // Waiting for a slot is cancellable too: before this select a cancelled turn kept a queued subtask asleep on
    // `acquire()` until an earlier sibling finished or timed out.
    let _permit = tokio::select! {
        permit = semaphore.acquire() => permit.map_err(|_| "subtask concurrency gate closed".to_string())?,
        _ = cancel.cancelled() => return Err("subtask cancelled".to_string()),
    };
    let args = child_args(cfg, task);
    // A configured workdir may not exist yet; `spawn` with `current_dir` would fail on the first subtask otherwise.
    if let Err(error) = std::fs::create_dir_all(cwd) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(format!(
                "subtask could not create working directory {}: {error}",
                cwd.display()
            ));
        }
    }
    let mut command = tokio::process::Command::new(binary);
    command
        .args(&args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env(ENV_DEPTH, (parent_depth + 1).to_string())
        .env(ENV_CHILD, "1")
        // The child already carries the parent's connection flags; inheriting the wrapper's failover plan would
        // make the core wrap it in a second routing pool, which fails when the pool is out of budget (C9).
        .env_remove(crate::failover::ROUTING_ENV)
        .env_remove(crate::failover::PRIMARY_ENV)
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("subtask could not start {}: {error}", binary.display()))?;
    let pid = child.id().unwrap_or(0);
    // Stream the child's `-p --json` NDJSON lines into the parent observer so the page shows the sub-agent's
    // text and tool calls while it runs, not only the final answer.
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let reader_progress = progress.clone();
    let stdout_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        // Bounded in both places: complete lines are forwarded as they arrive and only the last `MAX_CAPTURE_BYTES`
        // are kept; an unterminated line longer than the cap is also cut to its tail.
        let mut collected: Vec<u8> = Vec::new();
        let mut pending: Vec<u8> = Vec::new();
        let mut truncated = false;
        if let Some(mut pipe) = out_pipe.take() {
            let mut chunk = [0u8; 16 * 1024];
            loop {
                let read = match pipe.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                pending.extend_from_slice(&chunk[..read]);
                while let Some(pos) = pending.iter().position(|byte| *byte == b'\n') {
                    let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line_bytes);
                    let line = line.trim_end_matches(['\r', '\n']);
                    if let Ok(event) = serde_json::from_str::<Value>(line) {
                        if let Some(callback) = &reader_progress {
                            forward_progress(callback.as_ref(), &event);
                        }
                    }
                    truncated |= push_tail(&mut collected, line.as_bytes(), MAX_CAPTURE_BYTES);
                    truncated |= push_tail(&mut collected, b"\n", MAX_CAPTURE_BYTES);
                }
                if pending.len() > MAX_CAPTURE_BYTES {
                    let cut = pending.len() - MAX_CAPTURE_BYTES;
                    pending.drain(..cut);
                    truncated = true;
                }
            }
        }
        if !pending.is_empty() {
            let line = String::from_utf8_lossy(&pending);
            let line = line.trim_end_matches(['\r', '\n']);
            if let Ok(event) = serde_json::from_str::<Value>(line) {
                if let Some(callback) = &reader_progress {
                    forward_progress(callback.as_ref(), &event);
                }
            }
            truncated |= push_tail(&mut collected, line.as_bytes(), MAX_CAPTURE_BYTES);
            truncated |= push_tail(&mut collected, b"\n", MAX_CAPTURE_BYTES);
        }
        let mut text = String::from_utf8_lossy(&collected).into_owned();
        if truncated {
            text.insert_str(0, TRUNCATED_MARKER);
        }
        text
    });
    let stderr_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut collected: Vec<u8> = Vec::new();
        let mut truncated = false;
        if let Some(mut pipe) = err_pipe.take() {
            let mut chunk = [0u8; 16 * 1024];
            loop {
                let read = match pipe.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                truncated |= push_tail(&mut collected, &chunk[..read], MAX_CAPTURE_BYTES);
            }
        }
        let mut text = String::from_utf8_lossy(&collected).into_owned();
        if truncated {
            text.insert_str(0, TRUNCATED_MARKER);
        }
        text
    });
    let mut waited = Box::pin(child.wait());
    let outcome = tokio::select! {
        result = &mut waited => Some(result),
        _ = tokio::time::sleep(timeout) => None,
        _ = cancel.cancelled() => None,
    };
    match outcome {
        Some(Ok(_)) => {
            let stdout = stdout_task.await.unwrap_or_default();
            let stderr = stderr_task.await.unwrap_or_default();
            let max_chars = cfg
                .get("tool_output_max_chars")
                .and_then(Value::as_u64)
                .filter(|value| *value > 0)
                .map(|value| value as usize)
                .unwrap_or(DEFAULT_SUMMARY_MAX_CHARS);
            parse_outcome_with_limit(&stdout, &stderr, max_chars)
        }
        Some(Err(error)) => Err(format!("subtask failed to wait for its process: {error}")),
        None => {
            if pid > 0 {
                crate::bash::kill_tree(pid);
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut waited).await;
            // `kill_tree` is expected to close every writer. If a descendant escaped (wrong platform, permission
            // failure, a new session/process group), waiting forever on the inherited pipe would make Stop hang.
            // Bound the reader joins and detach them rather than blocking the parent turn indefinitely.
            let mut stdout_task = stdout_task;
            let mut stderr_task = stderr_task;
            if tokio::time::timeout(Duration::from_secs(2), &mut stdout_task)
                .await
                .is_err()
            {
                stdout_task.abort();
            }
            if tokio::time::timeout(Duration::from_secs(2), &mut stderr_task)
                .await
                .is_err()
            {
                stderr_task.abort();
            }
            if cancel.is_cancelled() {
                Err("subtask cancelled".to_string())
            } else {
                Err(format!("subtask timed out after {}s (slot {slot})", timeout.as_secs()))
            }
        }
    }
}

/// Turn one child NDJSON event into progress for the parent observer.
fn forward_progress(progress: &(dyn Fn(&str, Value) + Send + Sync), event: &Value) {
    let kind = match event.get("type").and_then(Value::as_str) {
        Some("text") | Some("reasoning") => "text",
        Some("tool_start") => "tool_start",
        Some("tool_end") => "tool_end",
        _ => return,
    };
    progress(
        "subtask",
        json!({"kind": kind, "delta": event.get("delta").cloned().unwrap_or(Value::Null), "name": event.get("name").cloned().unwrap_or(Value::Null)}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subtask_spawns_the_unified_runtime_and_accepts_it_as_its_own_binary() {
        assert!(is_core_or_runtime("freehand"));
        assert!(is_core_or_runtime("freehand-rs"));
        assert!(!is_core_or_runtime("freehand-desktop"));
        let expected = if cfg!(windows) {
            "freehand-rs.exe"
        } else {
            "freehand-rs"
        };
        assert_eq!(
            sibling_names()[0],
            expected,
            "the unified runtime is the first sibling looked up"
        );
    }

    #[test]
    fn the_tool_is_only_offered_when_enabled_and_below_the_depth_limit() {
        assert!(!enabled_for(None, 0, 2));
        assert!(!enabled_for(Some("0"), 0, 2));
        assert!(enabled_for(Some("1"), 0, 2));
        assert!(enabled_for(Some("true"), 1, 2));
        assert!(!enabled_for(Some("1"), 2, 2), "the depth limit stops recursion");
    }

    #[test]
    fn the_schema_and_arguments_match_the_bash_tool_shape() {
        let spec = tool_spec();
        assert_eq!(spec["type"], "function");
        assert_eq!(spec["name"], "subtask");
        assert_eq!(spec["parameters"]["required"][0], "task");
        assert!(spec["description"].as_str().unwrap().contains("concurrently"));
        let cfg = json!({"provider": "openai-chat", "api_base": "http://x/v1", "model": "m", "reasoning_effort": "low", "other": 1});
        let args = child_args(&cfg, "do it");
        assert_eq!(
            args,
            vec![
                "--print=do it",
                "--json",
                "--provider",
                "openai-chat",
                "--api-base",
                "http://x/v1",
                "--model",
                "m",
                "--effort",
                "low"
            ]
        );
        let empty = child_args(&json!({}), "t");
        assert_eq!(empty, vec!["--print=t", "--json"]);
    }

    #[test]
    fn a_task_that_looks_like_a_flag_stays_one_option_value() {
        for task in ["--json", "--model x --print y", "-p", "--help"] {
            let args = child_args(&json!({}), task);
            assert_eq!(args.len(), 2, "the task is one argv value: {args:?}");
            assert_eq!(args[0], format!("--print={task}"));
            assert_eq!(args[1], "--json");
        }
    }

    #[test]
    fn an_oversized_summary_is_cut_and_marked() {
        let long = "x".repeat(100);
        let line = json!({"type": "result", "status": "done", "summary": long}).to_string();
        let out = parse_outcome_with_limit(&line, "", 20).unwrap();
        assert!(out.starts_with(&"x".repeat(20)), "{out}");
        assert!(!out.contains(&"x".repeat(21)), "{out}");
        assert!(out.contains("subtask summary truncated: 100 chars total"), "{out}");
        // The default keeps a normal answer intact.
        let normal = json!({"type": "result", "status": "done", "summary": "final answer"}).to_string();
        assert_eq!(parse_outcome(&normal, "").unwrap(), "final answer");
        // The error branch is bounded the same way.
        let failed = json!({"type": "result", "status": "error", "summary": "e".repeat(100)}).to_string();
        let err = parse_outcome_with_limit(&failed, "", 10).unwrap_err();
        assert!(err.contains("subtask error:") && err.contains("truncated"), "{err}");
    }

    #[test]
    fn captured_tails_keep_the_last_bytes_and_report_when_they_cut() {
        let mut buf = Vec::new();
        let mut cut = false;
        for line in ["aaaa\n", "bbbb\n", "cccc\n"] {
            cut |= push_tail(&mut buf, line.as_bytes(), 10);
        }
        assert!(cut);
        assert_eq!(String::from_utf8(buf).unwrap(), "bbbb\ncccc\n");
        let mut small = Vec::new();
        assert!(!push_tail(&mut small, b"ok\n", 10));
        assert_eq!(String::from_utf8(small).unwrap(), "ok\n");
    }

    #[test]
    fn the_last_result_event_is_the_answer_and_failures_become_errors() {
        let stdout = "{\"type\":\"text\",\"delta\":\"hi\"}\n{\"type\":\"result\",\"status\":\"done\",\"summary\":\"final answer\"}\n";
        assert_eq!(parse_outcome(stdout, "").unwrap(), "final answer");
        let replied = "{\"type\":\"result\",\"status\":\"replied\",\"summary\":\"\"}";
        assert!(parse_outcome(replied, "").unwrap().contains("no summary"));
        let failed = "{\"type\":\"result\",\"status\":\"error\",\"summary\":\"HTTP 401: bad key\"}";
        let error = parse_outcome(failed, "").unwrap_err();
        assert!(error.contains("subtask error") && error.contains("HTTP 401"), "{error}");
        let nothing = parse_outcome("not json", "boom");
        assert!(nothing.unwrap_err().contains("no result event"));
    }
}
