//! Worker process contract (§6.1–§6.3): one `freehand-rs -p - --json` child per Assignment (or
//! `--resume=<session> -p - --json` for follow-ups), explicit environment, sidecar Report path, prepare.
//!
//! The task text never travels in argv: it is written to the child's stdin (`-p -`, `freehand-cli/src/headless.rs`),
//! because a GitHub issue with a code block is easily longer than the 32,767-character Windows command line
//! (review R2). The session id is passed as `--resume=<id>` so it can never be re-parsed as a separate switch
//! (review R7).
//!
//! The process template follows `freehand_agent::subtask` (current_dir, piped stdio, kill_on_drop, Unix
//! process group, `kill_tree`, NDJSON reading); it is copied rather than importing `subtask.rs` because that file
//! is part of the upstream-equivalence core and must not change (`docs/SuperAgent … §2.4`).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::config::SuperAgentConfig;
use crate::model::*;

pub const BIN_ENV: &str = "FREEHAND_SUPERAGENT_BIN";
pub const REPORT_FILE_ENV: &str = "FREEHAND_SUPERAGENT_REPORT_FILE";
pub const TICKET_ENV: &str = "FREEHAND_SUPERAGENT_TICKET";
pub const ASSIGNMENT_ENV: &str = "FREEHAND_SUPERAGENT_ASSIGNMENT";
pub const DIR_ENV: &str = "FREEHAND_SUPERAGENT_DIR";
pub const NAME_ENV: &str = "FREEHAND_SUPERAGENT_NAME";
pub const BLOCKED_ENV: &str = "FREEHAND_SUPERAGENT_BLOCKED_COMMANDS";
pub const GITHUB_REPOSITORY_ENV: &str = "FREEHAND_SUPERAGENT_GITHUB_REPOSITORY";
pub const GITHUB_ACCOUNT_ENV: &str = "FREEHAND_SUPERAGENT_GITHUB_ACCOUNT";
pub const GITHUB_NUMBER_ENV: &str = "FREEHAND_SUPERAGENT_GITHUB_NUMBER";
pub const GITHUB_PR_HEAD_ENV: &str = "FREEHAND_SUPERAGENT_GITHUB_PR_HEAD";
/// Removed from Worker environments so a nested child never picks the routing pool twice (same as `subtask`)
/// and so a wrapper switch set in the daemon's own shell cannot silently turn the gate off for the Worker
/// (`FREEHAND_EXTRAS_YOLO`, review S-5).
const REMOVED_ENV: &[&str] = &[
    "FREEHAND_EXTRAS_ROUTING",
    "FREEHAND_EXTRAS_PRIMARY",
    "FREEHAND_EXTRAS_ROUTE_FORCED",
    "FREEHAND_EXTRAS_YOLO",
    "FREEHAND_BASH",
    "FREEHAND_REAL_BASH",
    "FREEHAND_ALLOW_UNSIGNED_UPDATE",
    "FREEHAND_SUBTASK_CHILD",
];

/// Largest sidecar Report file that is read back (`$FREEHAND_SUPERAGENT_REPORT_FILE`, review R3).
pub const SIDECAR_MAX_BYTES: u64 = 256 * 1024;

/// Longest accepted session id; the longest form is `[A-Za-z0-9_-]{1,64}` (review R7).
pub const SESSION_ID_MAX: usize = 64;

/// `FREEHAND_SUPERAGENT_BIN` if set, else this executable when it is `freehand-rs`/`freehand`, else a sibling
/// unified runtime (`subtask.rs::resolve_binary` logic, copied).
pub fn resolve_worker_binary(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = override_path.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    if let Some(value) = std::env::var_os(BIN_ENV) {
        let path = PathBuf::from(value);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_string_lossy().to_ascii_lowercase();
    if matches!(stem.as_str(), "freehand-rs" | "freehand") {
        return Some(exe);
    }
    let dir = exe.parent()?;
    let names: &[&str] = if cfg!(windows) {
        &["freehand-rs.exe", "freehand.exe", "freehand"]
    } else {
        &["freehand-rs", "freehand", "freehand.exe"]
    };
    names
        .iter()
        .map(|name| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// `--resume=<sid>` for follow-ups, `-p -` (task on stdin) in both cases, `--yolo` only when configured (§5.5).
///
/// The task text is deliberately not an argument: Windows caps a command line at 32,767 characters, so a long
/// issue could never start a Worker (review R2). `=` in `--resume=<sid>` keeps the session id inside a single
/// token, where clap cannot read it as a separate switch (review R7).
pub fn worker_args(session_id: Option<&str>, yolo: bool) -> Vec<String> {
    let mut args = Vec::new();
    if yolo {
        args.push("--yolo".to_string());
    }
    if let Some(session) = session_id.filter(|session| valid_session_id(session)) {
        args.push(format!("--resume={session}"));
    }
    args.push("-p".to_string());
    args.push(STDIN_TASK.to_string());
    args.push("--json".to_string());
    args
}

/// The `-p` value that tells the CLI to read the task text from stdin (`headless.rs`).
pub const STDIN_TASK: &str = "-";

/// Whether a session id reported by a Worker may travel back into the next launch's argv (review R7).
/// Only `[A-Za-z0-9_-]`, at most [`SESSION_ID_MAX`] characters, and never starting with `-` (a leading dash
/// would look like a switch to the CLI's argument parser).
pub fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= SESSION_ID_MAX
        && !session_id.starts_with('-')
        && session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Explicit environment passed to the Worker (§6.1; no credential values).
pub fn worker_env(
    state_dir: &Path,
    freehand_home: &Path,
    report_file: &Path,
    ticket: &Ticket,
    assignment_id: &str,
    cfg: &SuperAgentConfig,
) -> Vec<(String, String)> {
    let mut env = vec![
        (
            "FREEHAND_HOME".to_string(),
            freehand_home.to_string_lossy().into_owned(),
        ),
        (
            "FREEHAND_SUPERAGENT_STATE_DIR".to_string(),
            state_dir.to_string_lossy().into_owned(),
        ),
        (REPORT_FILE_ENV.to_string(), report_file.to_string_lossy().into_owned()),
        (TICKET_ENV.to_string(), ticket.id.clone()),
        (ASSIGNMENT_ENV.to_string(), assignment_id.to_string()),
        (DIR_ENV.to_string(), ticket.workdir.clone()),
        (NAME_ENV.to_string(), ticket.short_name.clone()),
        (BLOCKED_ENV.to_string(), cfg.executor.blocked_commands.join(";")),
    ];
    if let Some((repo, number)) = github_thread(&ticket.follows) {
        env.push((GITHUB_REPOSITORY_ENV.to_string(), repo));
        env.push((GITHUB_NUMBER_ENV.to_string(), number));
    }
    env
}

/// Removed variables for the Worker child (also testable).
pub fn removed_env() -> &'static [&'static str] {
    REMOVED_ENV
}

/// Parse `github:<owner/repo>#<number>` from Ticket follows (for execution variables and prepare).
pub fn github_thread(thread_keys: &[String]) -> Option<(String, String)> {
    for key in thread_keys {
        let Some(rest) = key.strip_prefix("github:") else {
            continue;
        };
        let Some((repo, number)) = rest.rsplit_once('#') else {
            continue;
        };
        if number.chars().all(|ch| ch.is_ascii_digit()) && !number.is_empty() {
            return Some((repo.to_string(), number.to_string()));
        }
    }
    None
}

/// Extra environment for the prepare command (`$FREEHAND_SUPERAGENT_GITHUB_*`, §6.3).
pub fn prepare_env(ticket: &Ticket, assignment_id: &str) -> Vec<(String, String)> {
    let mut env = vec![
        (TICKET_ENV.to_string(), ticket.id.clone()),
        (ASSIGNMENT_ENV.to_string(), assignment_id.to_string()),
        (DIR_ENV.to_string(), ticket.workdir.clone()),
        (NAME_ENV.to_string(), ticket.short_name.clone()),
    ];
    if let Some((repo, number)) = github_thread(&ticket.follows) {
        env.push((GITHUB_REPOSITORY_ENV.to_string(), repo));
        env.push((GITHUB_NUMBER_ENV.to_string(), number));
        env.push((GITHUB_PR_HEAD_ENV.to_string(), "HEAD".to_string()));
    }
    env
}

/// The report contract appended to every Worker task text (verbatim §6.2 template, plus blocked commands).
pub fn report_prompt(blocked_commands: &[String]) -> String {
    let mut text = String::from(
        "## 汇报（两件事都做，内容相同）\n\
1. 把下面这一行 JSON 覆盖写进文件 \"$FREEHAND_SUPERAGENT_REPORT_FILE\"（变量带双引号，Windows 路径可能含空格/反斜杠；UTF-8，不加代码围栏、不加注释）：\n   {\"status\":\"progress|waiting|ready|blocked|failed|dropped\",\"summary\":\"…\",\"question\":null,\"handback\":false}\n\
2. 在你的最终回复的最后，再输出一个 ```superagent-report 代码块，里面是同一行 JSON。\n\
status 只能是上面六个之一；question 只在 blocked / waiting 时填；handback=true 表示这条人消息该交回评估、不属于本单。\n\
写文件失败就只输出块：SuperAgent 会以块为准并记一条 health 提示。\n",
    );
    if !blocked_commands.is_empty() {
        text.push_str("\n## 不要运行这些命令（blockedCommands）\n");
        for command in blocked_commands {
            text.push_str(&format!("- {command}\n"));
        }
    }
    text
}

fn input_heading(kind: &str) -> &'static str {
    match kind {
        "trigger" => "请求",
        "recovery" => "恢复注记",
        "policy_changed" => "策略变化",
        "retry" => "重试",
        "continue" => "继续",
        _ => "输入",
    }
}

/// Build the `-p` task text: Ticket header, Mandate rules, every delivered Input, then the report contract.
pub fn task_text(ticket: &Ticket, cfg: &SuperAgentConfig, inputs: &[Input]) -> String {
    let mut text = format!("# SuperAgent 工单 {}：{}\n\n", ticket.id, ticket.title);
    text.push_str(&format!(
        "- 工作目录：{}\n- 分支/短名：agent/{}\n- 工单目录变量：$FREEHAND_SUPERAGENT_DIR\n\n",
        ticket.workdir, ticket.short_name
    ));
    if ticket.mandate.rules.is_empty() {
        text.push_str(
            "## 规则\n没有绑定规则；按下面输入的原始请求完成，范围之外的请求在报告里用 blocked 或 handback=true。\n\n",
        );
    } else {
        text.push_str("## 规则（Mandate 记录的命中规则）\n");
        for id in &ticket.mandate.rules {
            match cfg.policy.rule(id) {
                Some(rule) => text.push_str(&format!(
                    "### 规则 {} — {}\n- 何时：{}\n- 说明：{}\n\n",
                    rule.id, rule.title, rule.when, rule.instructions
                )),
                None => text.push_str(&format!("### 规则 {id}\n（当前配置里已不存在该规则）\n\n")),
            }
        }
    }
    text.push_str("## 输入\n");
    for input in inputs {
        text.push_str(&format!(
            "### {}（{}，{}）\n{}\n\n",
            input_heading(&input.kind),
            input.kind,
            if input.human { "人" } else { "自动" },
            input.body
        ));
    }
    text.push_str("只处理本工单范围内的请求；工作目录与分支隔离，不要影响其它工单。\n\n");
    let extra = cfg.prompts.worker_extra.trim();
    if !extra.is_empty() {
        text.push_str("## 附加执行要求（来自提示词设置）\n");
        text.push_str(extra);
        text.push_str("\n\n");
    }
    text.push_str(&report_prompt(&cfg.executor.blocked_commands));
    text
}

/// One NDJSON event line summary (session / result / everything else).
#[derive(Debug, Clone, PartialEq)]
pub enum WorkerEvent {
    Session { id: String, path: String, resumed: bool },
    Result { status: String, summary: Option<String> },
    Other,
}

/// Parse one `--json` line (the events documented in `freehand-cli/src/headless.rs:636-760`).
pub fn parse_worker_event(line: &str) -> Option<WorkerEvent> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    match value.get("type").and_then(Value::as_str)? {
        "session" => Some(WorkerEvent::Session {
            id: value.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
            path: value
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            resumed: value.get("resumed").and_then(Value::as_bool).unwrap_or(false),
        }),
        "result" => Some(WorkerEvent::Result {
            status: value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            summary: value.get("summary").and_then(Value::as_str).map(str::to_string),
        }),
        _ => Some(WorkerEvent::Other),
    }
}

/// `result.status` `done`/`replied` counts as success (same rule as `subtask::parse_outcome`).
pub fn result_is_success(status: &str) -> bool {
    matches!(status, "done" | "replied")
}

/// The tail of stderr kept in a failed Report (2 KiB, §6.1).
pub fn stderr_tail(stderr: &str) -> String {
    let limit = 2048usize;
    if stderr.len() <= limit {
        return stderr.trim().to_string();
    }
    let mut start = stderr.len() - limit;
    while start < stderr.len() && !stderr.is_char_boundary(start) {
        start += 1;
    }
    stderr[start..].trim().to_string()
}

/// Read the sidecar report file from disk (missing / invalid become diagnostics, never a crash). A file larger
/// than [`SIDECAR_MAX_BYTES`] is refused before it is read into memory (review R3).
pub fn read_sidecar(path: &Path) -> Option<Result<ReportPayload, String>> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > SIDECAR_MAX_BYTES => {
            return Some(Err(format!(
                "sidecar too large: {} bytes (limit {SIDECAR_MAX_BYTES})",
                meta.len()
            )))
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => return Some(Err(format!("sidecar unreadable: {error}"))),
    }
    match std::fs::read_to_string(path) {
        Ok(text) => Some(parse_report_text(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(Err(format!("sidecar unreadable: {error}"))),
    }
}

/// `superagent-report` block from a `result.summary` text (§6.2).
pub fn block_report(summary: &str) -> Option<Result<ReportPayload, String>> {
    extract_summary_block(summary)
}

/// JSON summary for the audit trail (no raw prompt text stored in the database).
pub fn event_kind_summary(event: &WorkerEvent) -> Value {
    match event {
        WorkerEvent::Session { id, resumed, .. } => json!({"kind": "session", "id": id, "resumed": resumed}),
        WorkerEvent::Result { status, .. } => json!({"kind": "result", "status": status}),
        WorkerEvent::Other => json!({"kind": "event"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_args_never_carry_the_task_text() {
        let args = worker_args(None, false);
        assert_eq!(args, vec!["-p", "-", "--json"]);
        assert!(args.iter().all(|arg| arg.len() < 64), "{args:?}");
        // The task text is streamed on stdin, so its length cannot reach the 32,767-character Windows limit.
        let long_task = "x".repeat(40_000);
        assert!(!args.iter().any(|arg| arg.contains(&long_task)));
        assert_eq!(worker_args(None, true), vec!["--yolo", "-p", "-", "--json"]);
    }

    #[test]
    fn resume_is_a_single_token_and_rejects_switch_lookalikes() {
        assert_eq!(
            worker_args(Some("sess-1_2"), false),
            vec!["--resume=sess-1_2", "-p", "-", "--json"]
        );
        // `--yolo` as a session id used to be re-parsed as a separate switch by clap (review R7).
        assert_eq!(worker_args(Some("--yolo"), false), vec!["-p", "-", "--json"]);
        assert_eq!(worker_args(Some(""), false), vec!["-p", "-", "--json"]);
        assert_eq!(worker_args(Some("abc def;rm -rf /"), false), vec!["-p", "-", "--json"]);
    }

    #[test]
    fn session_ids_are_restricted_to_identifier_characters() {
        assert!(valid_session_id("sess-1_2"));
        assert!(valid_session_id(&"a".repeat(SESSION_ID_MAX)));
        assert!(!valid_session_id(""));
        assert!(!valid_session_id("--yolo"));
        assert!(!valid_session_id("-c"));
        assert!(!valid_session_id("has space"));
        assert!(!valid_session_id("semi;colon"));
        assert!(!valid_session_id("new\nline"));
        assert!(!valid_session_id(&"a".repeat(SESSION_ID_MAX + 1)));
        assert!(!valid_session_id("é"));
    }

    #[test]
    fn an_oversized_sidecar_is_refused_before_it_is_read() {
        let dir = std::env::temp_dir().join(format!("fh-sa-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.json");
        std::fs::write(&small, r#"{"status":"ready","summary":"ok"}"#).unwrap();
        assert!(matches!(read_sidecar(&small), Some(Ok(payload)) if payload.summary == "ok"));
        let big = dir.join("big.json");
        std::fs::write(&big, vec![b' '; (SIDECAR_MAX_BYTES + 1) as usize]).unwrap();
        match read_sidecar(&big) {
            Some(Err(message)) => assert!(message.contains("sidecar too large"), "{message}"),
            other => panic!("expected a size diagnostic, got {other:?}"),
        }
        assert!(read_sidecar(&dir.join("missing.json")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_worker_environment_drops_wrapper_switches() {
        let removed = removed_env();
        for key in ["FREEHAND_EXTRAS_YOLO", "FREEHAND_EXTRAS_ROUTING", "FREEHAND_BASH"] {
            assert!(
                removed.contains(&key),
                "{key} must be removed from the Worker environment"
            );
        }
    }
}
