//! M4 acceptance for the CLI core: `freehand -p` (headless) and the `sessions` subcommands.
//!
//! Every test drives the real binary against its own `$FREEHAND_HOME` and working directory, so nothing here reads
//! or writes the developer's `~/.freehand`. A headless run that would call a model talks to a loopback HTTP server
//! the shared `common` module starts (`mock`), because a test must never reach a real API.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_session::store;
use serde_json::{json, Value};

mod common;

use common::*;

// ----------------------------------------------------------------------------------------------------------------------
// The sandbox: one home, one working directory, one binary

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
        let base = std::env::temp_dir().join(format!("freehand-m4-{name}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        Sandbox { base, home, work }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            .current_dir(&self.work)
            // A developer's own key must not change what these tests see.
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("FREEHAND_API_KEY");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        // A pipe, not `Command::output()`'s implicit NUL: `sys.stdin.isatty()` is true for NUL on Windows (a
        // character device), so the bare-interactive path would take the recorded exit 1 instead of the pipe's 2.
        use std::process::Stdio;
        self.command()
            .args(args)
            .stdin(Stdio::piped())
            .output()
            .expect("the freehand binary runs")
    }

    /// The same with a standard input: `sessions rm` without `-y` reads its `[y/N]` answer from there.
    fn run_with_stdin(&self, args: &[&str], stdin: &str) -> Output {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = self
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the freehand binary runs");
        child
            .stdin
            .as_mut()
            .expect("stdin is piped")
            .write_all(stdin.as_bytes())
            .expect("standard input is writable");
        child.wait_with_output().expect("the freehand binary finishes")
    }

    fn sessions(&self) -> PathBuf {
        self.home.join("sessions")
    }

    fn session_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.sessions())
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        dirs
    }

    /// A session as an earlier run would have left it: `session.json` in the folder, the counters in `.state`.
    fn make_session(&self, id: &str, cwd: &Path, asked: f64, title: &str) -> PathBuf {
        let dir = self.sessions().join(id);
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let cwd_text = store::normalize_cwd(cwd);
        let body = json!({
            "id": id,
            "cwd": cwd_text,
            "project": cwd_text,
            "created": "2026-01-01T00:00:00+0800",
            "interactive": false,
            "title": title,
        });
        std::fs::write(dir.join("session.json"), serde_json::to_string_pretty(&body).unwrap()).unwrap();
        let meta = json!({"turn": 1, "model_calls": 2, "tool_calls": 0, "input_tokens": 1_500_000, "output_tokens": 9});
        std::fs::write(
            dir.join(".state").join("meta.json"),
            serde_json::to_string(&meta).unwrap(),
        )
        .unwrap();
        let messages = json!([{"time": asked}]);
        std::fs::write(dir.join("messages.json"), serde_json::to_string(&messages).unwrap()).unwrap();
        dir
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// `sessions list`

#[test]
fn sessions_list_with_an_empty_home_says_no_sessions_here_yet() {
    let sandbox = Sandbox::new("list-empty");
    let output = sandbox.run(&["sessions", "list"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "No sessions here yet.\n");
}

#[test]
fn sessions_list_prints_this_directory_newest_first() {
    let sandbox = Sandbox::new("list-rows");
    sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "Alpha");
    sandbox.make_session("20260102-000000-bbbbbb", &sandbox.work, 2_000.0, "Beta");
    sandbox.make_session("20260103-000000-cccccc", Path::new("C:\\elsewhere"), 3_000.0, "Other");
    let output = sandbox.run(&["sessions", "list"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "one line per session in this directory: {lines:?}");
    assert!(
        lines[0].starts_with("20260102-000000-bbbbbb"),
        "newest first: {}",
        lines[0]
    );
    assert!(lines[0].contains("   2 calls"), "the counter column: {}", lines[0]);
    assert!(lines[0].contains("  1.50M in"), "the input-token column: {}", lines[0]);
    assert!(lines[0].ends_with("  Beta"), "the title column: {}", lines[0]);
    assert!(!stdout(&output).contains("cccccc"), "another directory is left out");
}

// ----------------------------------------------------------------------------------------------------------------------
// `sessions rm`

#[test]
fn sessions_rm_deletes_the_directory_permanently_with_yes() {
    let sandbox = Sandbox::new("rm-permanent");
    let dir = sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "Alpha");
    let trace = sandbox.home.join("trace").join("20260101-000000-aaaaaa");
    std::fs::create_dir_all(&trace).unwrap();
    let output = sandbox.run(&["sessions", "rm", "20260101-000000", "-y"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "Deleted 20260101-000000-aaaaaa\n");
    assert!(!dir.exists(), "the session is gone from sessions/, not moved to trash/");
    assert!(!sandbox.home.join("trash").exists(), "rm is not the interactive trash");
    assert!(!trace.exists(), "its call trace is removed with it");
}

#[test]
fn sessions_rm_asks_and_a_no_deletes_nothing() {
    let sandbox = Sandbox::new("rm-asks");
    let dir = sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "Alpha");
    // `input()` lower-cases the answer and only `y` agrees (`cli.cmd_sessions`).
    let output = sandbox.run_with_stdin(&["sessions", "rm", "20260101-000000"], "n\n");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "Delete session 20260101-000000-aaaaaa (Alpha)? [y/N] ");
    assert!(dir.is_dir(), "a no leaves the session alone");
    let output = sandbox.run_with_stdin(&["sessions", "rm", "20260101-000000"], "Y\n");
    assert_eq!(output.status.code(), Some(0));
    assert!(!dir.exists(), "an uppercase Y agrees too");
}

#[test]
fn sessions_rm_with_an_unknown_id_reports_and_exits_1() {
    let sandbox = Sandbox::new("rm-unknown");
    let output = sandbox.run(&["sessions", "rm", "nope"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stderr(&output),
        "No single session matches 'nope' (see `freehand sessions`).\n"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// `sessions export`

#[test]
fn sessions_export_writes_the_journal_as_markdown_bytes() {
    let sandbox = Sandbox::new("export-bytes");
    let dir = sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "Fix it");
    let config = json!({"provider": "openai-responses", "model": "gpt-x"});
    std::fs::write(dir.join("config.json"), serde_json::to_string(&config).unwrap()).unwrap();
    let meta = json!({
        "turn": 1, "model_calls": 1, "tool_calls": 0,
        "input_tokens": 1234, "cached_tokens": 0, "output_tokens": 56,
        "cost_usd": 0.5, "cost_known": true,
    });
    std::fs::write(
        dir.join(".state").join("meta.json"),
        serde_json::to_string(&meta).unwrap(),
    )
    .unwrap();
    let journal = [
        json!({"ts": 1.0, "turn": 0, "kind": "user", "text": "fix it"}),
        json!({"ts": 2.0, "turn": 1, "kind": "assistant", "text": "done"}),
        json!({"ts": 3.0, "turn": 1, "kind": "interrupt"}),
    ]
    .iter()
    .map(|event| event.to_string())
    .collect::<Vec<_>>()
    .join("\n");
    std::fs::write(dir.join("log").join("journal.jsonl"), format!("{journal}\n")).unwrap();

    let output = sandbox.run(&["sessions", "export", "20260101-000000"]);
    assert_eq!(output.status.code(), Some(0));
    let cwd = store::normalize_cwd(&sandbox.work);
    let expected = format!(
        "# Fix it\n\
         \n\
         Freehand session `20260101-000000-aaaaaa` · {cwd} · openai-responses gpt-x · started \
         2026-01-01T00:00:00+0800\n\
         \n\
         ## You\n\
         \n\
         fix it\n\
         \n\
         ## Model\n\
         \n\
         done\n\
         \n\
         > ⏹ interrupted\n\
         \n\
         ---\n\
         \n\
         1 model calls · 0 tool calls · input 1,234 tokens (0% cached) · output 56 · $0.50 at API prices\n\
         \n"
    );
    assert_eq!(stdout(&output), expected);
}

// ----------------------------------------------------------------------------------------------------------------------
// `-p`: the task, the answer and the exit code

#[test]
fn headless_writes_task_md_result_md_and_prints_the_answer() {
    let sandbox = Sandbox::new("print-ok");
    let server = mock("200 OK", "application/json", completed_reply("hello from mock"));
    let output = sandbox.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "hello from mock\n");

    let dirs = sandbox.session_dirs();
    assert_eq!(dirs.len(), 1, "one session was created");
    let dir = &dirs[0];
    let task = std::fs::read_to_string(dir.join("task.md")).unwrap();
    assert!(task.starts_with("<context>\n"), "task.md opens with the context block");
    assert!(task.contains("<environment>\ncwd: "), "the environment line is there");
    assert!(task.ends_with("say hello\n"), "the task is the tail, with one newline");
    assert_eq!(task.matches("<context>").count(), 1);
    assert_eq!(
        std::fs::read_to_string(dir.join("log").join("result.md")).unwrap(),
        "# done\n\nhello from mock\n"
    );
    assert!(dir.join("config.json").is_file());
    assert!(dir.join("prompt.md").is_file());
}

#[test]
fn headless_without_credentials_exits_2_and_leaves_no_session() {
    let sandbox = Sandbox::new("print-no-key");
    let output = sandbox.run(&["-p", "say hello"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).starts_with("Not signed in."),
        "stderr: {}",
        stderr(&output)
    );
    assert!(
        sandbox.session_dirs().is_empty(),
        "the session is removed again before a request that could only be a 401"
    );
}

#[test]
fn headless_model_failure_exits_1_and_keeps_the_run_on_disk() {
    let sandbox = Sandbox::new("print-400");
    let server = mock(
        "400 Bad Request",
        "application/json",
        json!({"error": {"message": "bad request"}}).to_string(),
    );
    let output = sandbox.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    let dir = sandbox.session_dirs().into_iter().next().expect("the session stays");
    assert_eq!(
        std::fs::read_to_string(dir.join("log").join("result.md")).unwrap(),
        "# error\n\n127.0.0.1 answered HTTP 400: bad request.\n"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// `--json`: schema v1

#[test]
fn json_events_carry_the_v1_field_set() {
    let sandbox = Sandbox::new("json-schema");
    let server = mock("200 OK", "application/json", completed_reply("hello from mock"));
    let output = sandbox.run(&["-p", "say hello", "--json", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));

    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() >= 2, "a session line and a result line: {lines:?}");
    let events: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("not JSON: {line} ({error})")))
        .collect();

    let first = &events[0];
    assert_eq!(
        key_set(first),
        set(&["type", "schema", "id", "path", "version", "resumed"]),
        "the session event keeps every field"
    );
    assert_eq!(first["type"], "session");
    assert_eq!(first["schema"], 1);
    assert_eq!(first["resumed"], false);
    let id = first["id"].as_str().unwrap();
    assert!(first["path"].as_str().unwrap().ends_with(id));
    assert!(!first["path"].as_str().unwrap().contains(r"\\?\"), "no verbatim prefix");

    let last = events.last().unwrap();
    assert_eq!(
        key_set(last),
        set(&["type", "status", "summary", "session", "model", "usage"]),
        "the result event keeps every field"
    );
    assert_eq!(last["type"], "result");
    assert_eq!(last["status"], "done");
    assert_eq!(last["summary"], "hello from mock");
    assert_eq!(last["model"], "gpt-6.1-sol");
    assert_eq!(
        key_set(&last["usage"]),
        set(&[
            "model_calls",
            "tool_calls",
            "input_tokens",
            "cached_tokens",
            "cache_write_tokens",
            "output_tokens",
            "cost_usd",
        ]),
        "usage keeps all seven keys"
    );
    assert_eq!(last["usage"]["model_calls"], 1);
}

// ----------------------------------------------------------------------------------------------------------------------
// `-c` and `--resume`

#[test]
fn continue_picks_the_most_recent_session_in_this_directory() {
    let sandbox = Sandbox::new("continue-latest");
    // No config.json: the defaults, which need a credential this sandbox does not have — that is what makes the run
    // stop at `2` after the first JSON line instead of calling a model.
    sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "Older");
    sandbox.make_session("20260102-000000-bbbbbb", &sandbox.work, 2_000.0, "Newer");
    let output = sandbox.run(&["-p", "next message", "--json", "-c"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    let first: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first["id"], "20260102-000000-bbbbbb");
    assert_eq!(first["resumed"], true);
    let last: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last["type"], "result");
    assert_eq!(last["status"], "error");
    assert!(last["session"].as_str().unwrap().ends_with("20260102-000000-bbbbbb"));
}

#[test]
fn resume_with_an_unknown_id_reports_and_exits_2() {
    let sandbox = Sandbox::new("resume-unknown");
    let output = sandbox.run(&["-p", "hello", "--resume", "zzzz"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        stderr(&output),
        "No single session matches 'zzzz' (see `freehand sessions --all`).\n"
    );
    assert!(stdout(&output).is_empty(), "an unknown id creates nothing");
}

// ----------------------------------------------------------------------------------------------------------------------
// no arguments

#[test]
fn no_task_and_no_terminal_exits_2() {
    let sandbox = Sandbox::new("no-args");
    let output = sandbox.run(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        stderr(&output),
        "The interactive session needs a terminal; use `freehand -p \"<task>\"` for scripts.\n"
    );
    assert!(sandbox.session_dirs().is_empty());
}

#[test]
fn an_empty_task_after_print_is_the_usage_error() {
    let sandbox = Sandbox::new("empty-task");
    let output = sandbox.run(&["-p", "   "]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        stderr(&output),
        "No task: give it after -p, or use `-p -` and write it to standard input.\n"
    );
}

#[test]
fn headless_session_dir_uses_the_existing_directory_without_creating_a_home_session() {
    let sandbox = Sandbox::new("session-dir");
    let server = mock("200 OK", "application/json", completed_reply("harbor reply"));
    let root = sandbox.base.join("harbor");
    std::fs::create_dir_all(root.join(".state")).unwrap();
    std::fs::write(
        root.join("config.json"),
        serde_json::to_vec(&json!({
            "provider": "openai-responses",
            "model": "gpt-6.1-sol",
            "api_base": server.url,
            "auth": "none",
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(root.join("prompt.md"), "You are Freehand.\n").unwrap();

    let output = sandbox.run(&["-p", "say hello", "--harbor-root", root.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "harbor reply\n");
    assert!(sandbox.session_dirs().is_empty(), "no HOME session was created");
    assert!(root.join("transcript.json").is_file());
    assert!(root.join(".state").join("meta.json").is_file());
    // The Harbor harness polls `.state/meta.json`; the resumed path intentionally writes no `result.md`.
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join(".state").join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["status"], "idle");
    assert!(meta["input_tokens"].as_u64().unwrap_or(0) > 0);
}

// ----------------------------------------------------------------------------------------------------------------------
// Start-up refusals: `-p --json` names the kind of problem in `error_code` (`cli.startup_error`, 0.2.0)

/// The one `result` line a refused `-p --json` run prints: `type`, `status`, `error_code` and the sentence.
fn startup_error_line(output: &Output) -> Value {
    let text = stdout(output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "exactly one line on stdout: {lines:?}");
    let value: Value = serde_json::from_str(lines[0]).expect("a JSON object");
    assert_eq!(value["type"], "result");
    assert_eq!(value["status"], "error");
    assert_eq!(
        key_set(&value),
        set(&["type", "status", "error_code", "summary"]),
        "the CLI's start-up line: no `schema`, no `session`"
    );
    assert_eq!(
        value["summary"].as_str(),
        Some(stderr(output).trim()),
        "the summary is the sentence stderr carries"
    );
    value
}

#[test]
fn an_empty_task_is_refused_with_empty_task() {
    let sandbox = Sandbox::new("startup-empty-task");
    let output = sandbox.run(&["-p", "   ", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let event = startup_error_line(&output);
    assert_eq!(event["error_code"], "empty_task");
    assert_eq!(
        event["summary"],
        "No task: give it after -p, or use `-p -` and write it to standard input."
    );
    assert!(sandbox.session_dirs().is_empty(), "nothing was created");
}

#[test]
fn a_resume_id_that_matches_nothing_names_its_code() {
    let sandbox = Sandbox::new("startup-no-session");
    let output = sandbox.run(&["-p", "next", "--resume", "zzzz", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let event = startup_error_line(&output);
    assert_eq!(event["error_code"], "session_not_found");
    assert_eq!(
        event["summary"],
        "No single session matches 'zzzz' (see `freehand sessions --all`)."
    );
}

/// Two sessions share the prefix: upstream tells "several matched" from "none matched" (`session.matching_sessions`).
#[test]
fn a_resume_id_that_matches_several_names_its_code() {
    let sandbox = Sandbox::new("startup-two-sessions");
    sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "One");
    sandbox.make_session("20260101-000001-bbbbbb", &sandbox.work, 2_000.0, "Two");
    let output = sandbox.run(&["-p", "next", "--resume", "20260101", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let event = startup_error_line(&output);
    assert_eq!(event["error_code"], "session_not_unique");
    assert_eq!(
        event["summary"],
        "No single session matches '20260101' (see `freehand sessions --all`)."
    );
}

#[test]
fn an_unusable_config_json_is_refused_with_invalid_settings() {
    let sandbox = Sandbox::new("startup-bad-settings");
    std::fs::write(sandbox.home.join("config.json"), "[1, 2]").unwrap();
    let output = sandbox.run(&["-p", "hello", "--json"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    let event = startup_error_line(&output);
    assert_eq!(event["error_code"], "invalid_settings");
    assert!(
        stderr(&output).contains("must hold a JSON object"),
        "{}",
        stderr(&output)
    );
    assert!(sandbox.session_dirs().is_empty(), "nothing was created");
}

#[test]
fn a_chat_provider_without_a_base_is_refused_with_invalid_request() {
    let sandbox = Sandbox::new("startup-chat-needs-base");
    let output = sandbox.run(&["-p", "hello", "--json", "--provider", "openai-chat"]);
    assert_eq!(output.status.code(), Some(2));
    let event = startup_error_line(&output);
    assert_eq!(event["error_code"], "invalid_request");
    assert!(
        stderr(&output).starts_with("--provider openai-chat needs --api-base and --model"),
        "{}",
        stderr(&output)
    );
}

/// `--effort` the model does not take is also a request problem, and it is refused before a session is created.
/// `gpt-5-pro` takes `high` only in the bundled table, so `max` is refused whatever else this machine has cached.
#[test]
fn an_effort_the_model_does_not_take_is_refused_with_invalid_request() {
    let sandbox = Sandbox::new("startup-effort");
    std::fs::write(
        sandbox.home.join("config.json"),
        serde_json::to_vec(&json!({"model": "gpt-5-pro"})).unwrap(),
    )
    .unwrap();
    let output = sandbox.run(&["-p", "hello", "--json", "--effort", "max"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    let event = startup_error_line(&output);
    assert_eq!(event["error_code"], "invalid_request");
    assert_eq!(
        event["summary"], "gpt-5-pro takes the reasoning effort high.",
        "the sentence names the levels the model takes"
    );
    assert!(sandbox.session_dirs().is_empty(), "nothing was created");
}

// ----------------------------------------------------------------------------------------------------------------------
// `-p --fork`: the copy is what goes on (`cli.run_print`, 0.2.0)

#[test]
fn fork_in_a_headless_run_copies_the_session_and_goes_on_in_the_copy() {
    let sandbox = Sandbox::new("print-fork");
    let original = sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, 1_000.0, "Alpha");
    // No credential in the sandbox: the run forks, then stops at the credential check with `credentials`.
    let output = sandbox.run(&["-p", "next message", "--resume", "20260101-000000", "--fork", "--json"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    let err = stderr(&output);
    let fork_line = err.lines().next().unwrap_or("");
    assert!(fork_line.starts_with("Forked 20260101-000000-aaaaaa into "), "{err}");
    assert!(err.contains("Not signed in"), "the credential sentence follows: {err}");
    assert!(original.is_dir(), "the session that was picked stays as it was");
    let dirs = sandbox.session_dirs();
    assert_eq!(dirs.len(), 2, "the original and the copy: {dirs:?}");
    // The resumed line carries the copy's path and its own code (`ui.run_headless`'s startup_error, 0.2.0).
    let text = stdout(&output);
    let events: Vec<&str> = text.lines().collect();
    let result: Value = serde_json::from_str(events.last().unwrap()).unwrap();
    assert_eq!(
        key_set(&result),
        set(&["type", "status", "summary", "session", "error_code"]),
        "the resumed start-up line names the session"
    );
    assert_eq!(result["error_code"], "credentials");
    let session = result["session"].as_str().unwrap().to_string();
    let copy = fork_line.rsplit(" into ").next().unwrap_or("").trim_end_matches('.');
    assert!(
        session.ends_with(copy),
        "the run went on in the copy ({copy}): {session}"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// 0.2.1: a headless turn takes a file checkpoint and writes the message record rewind reads

#[test]
fn a_headless_turn_records_a_snapshot_checkpoint_and_its_message() {
    let sandbox = Sandbox::new("checkpoint");
    let server = mock("200 OK", "application/json", completed_reply("done"));
    let output = sandbox.run(&["-p", "do the thing", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let dir = sandbox.session_dirs().into_iter().next().expect("one session");
    let records_text = std::fs::read_to_string(dir.join("messages.json")).expect("messages.json is written");
    let records: Vec<Value> = serde_json::from_str(&records_text).unwrap();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["items"], 0);
    let commit = records[0]["commit"].as_str().expect("a checkpoint commit was recorded");
    assert_eq!(commit.len(), 40);
    assert!(records[0]["text"].as_str().unwrap().contains("do the thing"));
    assert!(records[0]["time"].as_f64().is_some());

    let snapshots = dir.join("snapshots.json");
    let entries: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(&snapshots).expect("snapshots.json")).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["commit"], commit);
    assert!(
        entries[0].get("end").and_then(Value::as_str).is_some(),
        "the turn closed its checkpoint: {entries:?}"
    );
    assert!(
        sandbox.home.join("snapshots").is_dir(),
        "the shared snapshot store lives under FreeHand's home"
    );
}
