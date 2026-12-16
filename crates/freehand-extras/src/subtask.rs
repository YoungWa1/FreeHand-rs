//! `--subtask TASK [--subtask TASK …] [--jobs N]`: parallel independent sub-runs of the core CLI.
//!
//! Each subtask runs `freehand -p <task> --json` as its own process (own fresh session, same working directory and
//! `$FREEHAND_HOME`), with the optional layer's route selection, request-level failover environment, approval gate
//! and `--yolo` applied exactly as for a normal `freehand-rs -p` run. Up to `--jobs N` (default: all) run at once.
//! The core's one-tool, model-decides design is untouched: this is an external helper callable from the bash tool
//! (`freehand-rs --subtask "…" --subtask "…" --jobs 2`) rather than a new model tool. Subtasks share the working
//! directory, so give them disjoint files or read-only tasks.

use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct Outcome {
    pub index: usize,
    pub task: String,
    pub status: String,
    pub summary: String,
    pub exit_code: Option<i32>,
    pub ok: bool,
}

/// The `status` and `summary` of the last `{"type":"result"}` line in `freehand -p --json` output; when no result
/// line exists (startup failure, crash), the last non-empty line is kept as the summary and the status is `unknown`.
pub fn summarize_output(stdout: &str, stderr: &str) -> (String, String) {
    let mut status = None;
    let mut summary = None;
    for line in stdout.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            if value.get("type").and_then(Value::as_str) == Some("result") {
                status = value.get("status").and_then(Value::as_str).map(str::to_string);
                summary = value.get("summary").and_then(Value::as_str).map(str::to_string);
            }
        }
    }
    if let Some(status) = status {
        return (status, summary.unwrap_or_default());
    }
    let tail = stderr
        .lines()
        .chain(stdout.lines())
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(400)
        .collect::<String>();
    ("unknown".to_string(), tail)
}

/// A run counts as ok when the core exited 0 and its result status is not `error`.
pub fn is_ok(exit_code: Option<i32>, status: &str) -> bool {
    exit_code == Some(0) && status != "error" && status != "unknown"
}

/// Human output: one block per subtask and a final tally.
pub fn render_text(outcomes: &[Outcome]) -> String {
    let mut out = String::new();
    for outcome in outcomes {
        let first = outcome.task.lines().next().unwrap_or("").chars().take(100).collect::<String>();
        out.push_str(&format!(
            "==== 子任务 {}/{}: {first} ====\nstatus: {} · exit: {}\n{}\n",
            outcome.index + 1,
            outcomes.len(),
            outcome.status,
            outcome.exit_code.map(|code| code.to_string()).unwrap_or_else(|| "?".to_string()),
            outcome.summary.trim()
        ));
    }
    let ok = outcomes.iter().filter(|outcome| outcome.ok).count();
    out.push_str(&format!("子任务：{ok}/{} 成功\n", outcomes.len()));
    out
}

/// JSON output (`--subtask … --json`): an array of `{index, task, status, summary, exit_code, ok}`.
pub fn render_json(outcomes: &[Outcome]) -> Value {
    Value::Array(
        outcomes
            .iter()
            .map(|outcome| {
                json!({
                    "index": outcome.index,
                    "task": outcome.task,
                    "status": outcome.status,
                    "summary": outcome.summary,
                    "exit_code": outcome.exit_code,
                    "ok": outcome.ok,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_reads_the_last_result_event_and_ignores_other_lines() {
        let stdout = "{\"type\":\"session\",\"id\":\"s\"}\n{\"type\":\"text\",\"delta\":\"hi\"}\n\
                      {\"type\":\"result\",\"status\":\"done\",\"summary\":\"all good\"}\n";
        assert_eq!(summarize_output(stdout, ""), ("done".to_string(), "all good".to_string()));
    }

    #[test]
    fn summarize_falls_back_to_the_last_non_empty_line_of_stderr_or_stdout() {
        assert_eq!(summarize_output("", "boom\nlast line\n").1, "last line");
        assert_eq!(summarize_output("not json output\n", "").0, "unknown");
    }

    #[test]
    fn ok_requires_exit_zero_and_a_non_error_status() {
        assert!(is_ok(Some(0), "done"));
        assert!(is_ok(Some(0), "replied"));
        assert!(!is_ok(Some(1), "done"));
        assert!(!is_ok(Some(0), "error"));
        assert!(!is_ok(None, "done"));
    }

    #[test]
    fn render_text_lists_every_subtask_and_the_tally() {
        let outcomes = vec![
            Outcome { index: 0, task: "first\nextra".into(), status: "done".into(), summary: "a".into(), exit_code: Some(0), ok: true },
            Outcome { index: 1, task: "second".into(), status: "error".into(), summary: "bad".into(), exit_code: Some(1), ok: false },
        ];
        let text = render_text(&outcomes);
        assert!(text.contains("子任务 1/2: first"), "{text}");
        assert!(text.contains("子任务 2/2: second"), "{text}");
        assert!(text.contains("子任务：1/2 成功"), "{text}");
        let json = render_json(&outcomes);
        assert_eq!(json.as_array().unwrap().len(), 2);
        assert_eq!(json[0]["ok"], true);
        assert_eq!(json[1]["exit_code"], 1);
    }
}
