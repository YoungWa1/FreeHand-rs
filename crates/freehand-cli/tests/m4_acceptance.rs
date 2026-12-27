//! M4 acceptance (`docs/11-acceptance.md` §5.5), driven through the real binary.
//!
//! Each test is named for the criterion it discharges (`a_m4_01_…`), and every one of them runs
//! `env!("CARGO_BIN_EXE_freehand")` in a throwaway `$FREEHAND_HOME` so nothing here reads or writes the
//! developer's `~/.freehand`. A headless run that would call a model talks to a loopback HTTP server started by
//! the test; no test reaches a real API.
//!
//! The remaining criteria are `tools/acceptance.py`'s `M4_MANUAL` entries; the tests below discharge the parts this
//! tree now meets:
//! * `A-M4-03`: `a_m4_03_*` compare the whole `config.json` byte for byte against the upstream samples for the
//!   provider gate, the `model_defaults` fallback, `model_changes`/`context_window` and `gateway_route`. The manual
//!   verdict was written before this; it stays the authority until the acceptance table is changed.
//! * `A-M4-04`: `context_block_with_trusted_project_instructions_is_byte_exact` covers the trusted form whose
//!   `project_instructions` path used to carry `\\?\`.
//! * `A-M4-09`: `a_m4_09_a_person_interrupting_a_headless_run_returns_130` drives a real process to exit 130 in a
//!   debug build (Windows cannot deliver `CTRL_C_EVENT` to a child's process group, so the watcher's test timer fires
//!   the same path); `crates/freehand-agent/tests/interrupt.rs` pins `interrupted()` and the `interrupted` outcome.
//!
//! `A-M4-06`/`A-M4-10` (main.rs) and `A-M4-07` (undefined) remain manual.
//!
//! `settings_merge_sources_are_byte_exact` and `context_block_without_project_instructions_is_byte_exact`
//! narrow the two merge/context checks to the parts that are upstream-identical; they are evidence for the
//! manual reasons above, not a substitute for them.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_session::store::{self, LocalTime};
use serde_json::{json, Value};

mod common;

use common::*;

static COUNTER: AtomicU64 = AtomicU64::new(0);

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
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("freehand-m4-{name}-{}-{serial}-{nanos}", std::process::id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        Sandbox { base, home, work }
    }

    /// The command every test uses. `GIT_CEILING_DIRECTORIES` stops `git rev-parse` in a run from finding the
    /// repository that happens to contain the temporary directory, so the context block's `cwd`/trust key are the
    /// sandbox's own values and nothing outside it leaks in.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            .current_dir(&self.work)
            .env("PROCESSOR_ARCHITECTURE", "AMD64")
            .env("SHELL", "/bin/bash")
            .env("GIT_CEILING_DIRECTORIES", &self.base)
            // A developer's own key must not change what these tests see.
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("FREEHAND_API_KEY");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("the freehand binary runs")
    }

    /// `A-M4-03`: the runs need a credential-shaped environment, but the mock never checks the key.
    fn run_with_key(&self, args: &[&str]) -> Output {
        self.command()
            .env("OPENAI_API_KEY", "m4-test-key")
            .args(args)
            .output()
            .expect("the freehand binary runs")
    }

    fn write(&self, path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    fn write_json(&self, path: &Path, value: &Value) {
        self.write(path, &serde_json::to_string_pretty(value).unwrap());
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
    fn make_session(&self, id: &str, cwd: &Path, asked: Option<f64>, title: &str) -> PathBuf {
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
        self.write_json(&dir.join("session.json"), &body);
        let meta = match asked {
            Some(_) => {
                json!({"turn": 1, "model_calls": 2, "tool_calls": 0, "input_tokens": 1_500_000, "output_tokens": 9})
            }
            None => json!({"turn": 0, "model_calls": 0, "tool_calls": 0, "input_tokens": 0, "output_tokens": 0}),
        };
        self.write_json(&dir.join(".state").join("meta.json"), &meta);
        if let Some(asked) = asked {
            self.write_json(&dir.join("messages.json"), &json!([{ "time": asked }]));
        }
        dir
    }

    /// The single session directory a headless run leaves behind.
    fn only_session(&self) -> PathBuf {
        let dirs = self.session_dirs();
        assert_eq!(dirs.len(), 1, "one session was created: {dirs:?}");
        dirs.into_iter().next().unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// `headless::path_text`: no `\\?\` prefix, forward slashes turned back on Windows.
fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    text.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(text)
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> &'a str {
    let (_, rest) = text
        .split_once(open)
        .unwrap_or_else(|| panic!("missing {open:?} in {text:?}"));
    rest.split_once(close)
        .unwrap_or_else(|| panic!("missing {close:?} in {text:?}"))
        .0
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-01: only sessions that sent a message are listed, newest last-message first

#[test]
fn a_m4_01_sessions_list_shows_only_sessions_with_messages_newest_first() {
    let sandbox = Sandbox::new("01");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    // A real run: the session this creates has messages and its `asked` is now.
    let created = sandbox.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(created.status.code(), Some(0), "stderr: {}", stderr(&created));
    let real = sandbox.only_session();
    let real_id = real.file_name().unwrap().to_string_lossy().into_owned();

    // Two sessions with messages (one older, one newer than "now") and one that never sent a message.
    let past = sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, Some(1_000.0), "Past");
    let future = sandbox.make_session("20960101-000000-bbbbbb", &sandbox.work, Some(4_000_000_000.0), "Future");
    let silent = sandbox.make_session("20260102-000000-cccccc", &sandbox.work, None, "Silent");
    assert!(
        !silent.join("messages.json").exists(),
        "the silent fixture never sent a message"
    );

    let output = sandbox.run(&["sessions", "list"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stderr(&output), "");
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "the silent session is not listed: {lines:?}");
    assert!(
        lines[0].starts_with("20960101-000000-bbbbbb"),
        "newest last message first: {}",
        lines[0]
    );
    assert!(
        lines[1].starts_with(&real_id),
        "the real run is in the middle (now): {}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("20260101-000000-aaaaaa"),
        "oldest last: {}",
        lines[2]
    );
    assert!(
        !text.contains("cccccc"),
        "a session with no messages is left out: {text}"
    );
    assert!(!text.contains("Silent"), "its title is not listed either: {text}");
    assert!(
        past.is_dir() && future.is_dir() && silent.is_dir(),
        "the fixtures are on disk"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-02: `sessions rm` moves the directory into trash/ and keeps every file

#[test]
fn a_m4_02_sessions_rm_deletes_the_session_and_its_trace_permanently() {
    let sandbox = Sandbox::new("02");
    let dir = sandbox.make_session("20260101-000000-aaaaaa", &sandbox.work, Some(1_000.0), "Alpha");
    sandbox.write(&dir.join("log").join("journal.jsonl"), "{}\n");
    let trace = sandbox.home.join("trace").join("20260101-000000-aaaaaa");
    std::fs::create_dir_all(&trace).unwrap();
    sandbox.write(&trace.join("requests.jsonl"), "{}\n");

    // `cli.cmd_sessions`: `-y` skips the question; the delete is `shutil.rmtree`, not a move to trash/.
    let output = sandbox.run(&["sessions", "rm", "20260101-000000", "-y"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "Deleted 20260101-000000-aaaaaa\n");
    assert_eq!(stderr(&output), "");

    assert!(!dir.exists(), "the session is gone from sessions/: {}", dir.display());
    assert!(!sandbox.home.join("trash").exists(), "rm does not use trash/");
    assert!(!trace.exists(), "the call trace is removed with the session");
    let after = sandbox.run(&["sessions", "list"]);
    assert_eq!(stdout(&after), "No sessions here yet.\n");
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-03 (partial evidence): the three settings sources (defaults, settings.json, overrides), byte for byte
// against upstream samples.
//
// The expected texts are `session.py::new_config` samples captured from the upstream checkout
// (`E:\Agent\FreeHand\src\freehand\session.py`, whose tree hash is pinned by UPSTREAM.lock) and then serialised
// with the same `indent=1, ensure_ascii=False` + trailing newline that `session.create` writes. The three
// scenarios are: settings update the defaults (same provider); a provider-level setting is skipped when the
// provider changed; overrides win over settings.
//
// This is not the whole criterion: the upstream 13 steps also gate `auth` on the same-provider test and run
// `model_changes` (context_window), and this build does neither for every input. Those divergences are why
// A-M4-03 stays manual in `tools/acceptance.py`; the cases below are the ones where the two agree.

#[test]
fn settings_merge_sources_are_byte_exact() {
    let server = mock("200 OK", "application/json", completed_reply("hello"));

    // 1. Defaults + settings (same provider): every whitelisted key lands in place, order preserved.
    let same = Sandbox::new("03-same");
    same.write(
        &same.home.join("config.json"),
        "{\"model\":\"m1\",\"api_base\":\"MOCK\",\"api_key_env\":\"OPENAI_API_KEY\",\"bash_timeout_s\":42,\"progress_updates\":false}"
            .replace("MOCK", &server.url)
            .as_str(),
    );
    let output = same.run_with_key(&["-p", "say hello", "--effort", "high"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let workdir = path_text(&same.work);
    let expected = json!({
        "provider": "openai-responses",
        "model": "m1",
        "reasoning_effort": "high",
        "workdir": workdir,
        "auth": "auto",
        "api_key_env": "OPENAI_API_KEY",
        "retry_budget_s": null,
        "api_base": server.url,
        "bash_timeout_s": 42,
        "progress_updates": false,
        "gateway": null,
        "connection_id": "current",
        "model_defaults": {
            "reasoning_effort": "high",
            "context_window": null,
            "max_output_tokens": null,
            "image_max_bytes": null,
            "request_extra": null,
            "service_tier": null
        },
        "context_window": null,
        "project_instructions": false
    });
    let written = std::fs::read_to_string(same.only_session().join("config.json")).unwrap();
    assert_eq!(
        written,
        store::py_dumps_indent_ascii(&expected),
        "settings layer, byte for byte"
    );

    // 2. A provider-level setting is skipped when the session's provider changed.
    let different = Sandbox::new("03-different");
    different.write(
        &different.home.join("config.json"),
        "{\"provider\":\"openai-chat\",\"bash_timeout_s\":42,\"context_window\":999,\"request_max_retries\":7}",
    );
    let output = different.run_with_key(&[
        "-p",
        "say hello",
        "--provider",
        "openai-responses",
        "--model",
        "m1",
        "--effort",
        "high",
        "--api-base",
        &server.url,
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let workdir = path_text(&different.work);
    let expected = json!({
        "provider": "openai-responses",
        "model": "m1",
        "reasoning_effort": "high",
        "workdir": workdir,
        "auth": "auto",
        "api_key_env": null,
        "retry_budget_s": null,
        "api_base": server.url,
        "bash_timeout_s": 42,
        "request_max_retries": 7,
        "gateway": null,
        "connection_id": "current",
        "model_defaults": {
            "reasoning_effort": "high",
            "context_window": null,
            "max_output_tokens": null,
            "image_max_bytes": null,
            "request_extra": null,
            "service_tier": null
        },
        "context_window": null,
        "project_instructions": false
    });
    let written = std::fs::read_to_string(different.only_session().join("config.json")).unwrap();
    assert_eq!(
        written,
        store::py_dumps_indent_ascii(&expected),
        "provider gate, byte for byte"
    );
    assert!(
        !written.contains("\"context_window\": 999"),
        "a provider setting from the old provider is skipped"
    );

    // 3. Overrides beat settings and defaults.
    let overrides = Sandbox::new("03-overrides");
    overrides.write(
        &overrides.home.join("config.json"),
        "{\"model\":\"m1\",\"reasoning_effort\":\"low\",\"api_base\":\"MOCK\",\"api_key_env\":\"OPENAI_API_KEY\"}"
            .replace("MOCK", &server.url)
            .as_str(),
    );
    let output = overrides.run_with_key(&["-p", "say hello", "--model", "m2", "--effort", "high"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let workdir = path_text(&overrides.work);
    let expected = json!({
        "provider": "openai-responses",
        "model": "m2",
        "reasoning_effort": "high",
        "workdir": workdir,
        "auth": "auto",
        "api_key_env": "OPENAI_API_KEY",
        "retry_budget_s": null,
        "api_base": server.url,
        "gateway": null,
        "connection_id": "current",
        "model_defaults": {
            "reasoning_effort": "high",
            "context_window": null,
            "max_output_tokens": null,
            "image_max_bytes": null,
            "request_extra": null,
            "service_tier": null
        },
        "context_window": null,
        "project_instructions": false
    });
    let written = std::fs::read_to_string(overrides.only_session().join("config.json")).unwrap();
    assert_eq!(
        written,
        store::py_dumps_indent_ascii(&expected),
        "overrides, byte for byte"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-04 (partial evidence): the untrusted `<context>` block is byte exact and ends with `\n</context>\n\n`.
//
// The trusted form is not asserted byte for byte: `context_block` prints the path `project_files` returns, and
// that function canonicalises the working directory, so on Windows the tag reads
// `path="\\?\E:\…\AGENTS.md"` where upstream writes `path="E:\…\AGENTS.md"`. That is a real divergence and the
// reason A-M4-04 stays manual; this test covers the environment and user-instruction part that does match and
// proves a present but untrusted project file is left out.

#[test]
fn context_block_without_project_instructions_is_byte_exact() {
    let sandbox = Sandbox::new("04");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    sandbox.write(&sandbox.home.join("AGENTS.md"), "user rules\n");
    sandbox.write(&sandbox.work.join("AGENTS.md"), "project rules\n");
    // No `projects` entry: the folder is not trusted, so its AGENTS.md is left out.

    let output = sandbox.run(&["-p", "do the thing", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let task = std::fs::read_to_string(sandbox.only_session().join("task.md")).unwrap();

    let now = LocalTime::now();
    let cwd = path_text(&sandbox.work);
    let home = path_text(&sandbox.home);
    let expected = format!(
        "<context>\n\
         <environment>\n\
         cwd: {cwd}\n\
         os: Windows 10 (AMD64)\n\
         shell: bash (commands run in bash -lc)\n\
         date: {year:04}-{month:02}-{day:02}\n\
         </environment>\n\
         <user_instructions path=\"{home}\\AGENTS.md\">\n\
         user rules\n\
         </user_instructions>\n\
         </context>\n\
         \n\
         do the thing\n",
        year = now.year,
        month = now.month,
        day = now.day,
    );
    assert_eq!(task, expected, "task.md is the context block plus the trimmed task");
    assert!(
        task.contains("</context>\n\ndo the thing\n"),
        "the block ends with a blank line"
    );
    assert_eq!(task.matches("<context>").count(), 1);
    assert_eq!(task.matches("</context>").count(), 1);
    assert!(
        !task.contains("project_instructions"),
        "an untrusted folder's AGENTS.md is left out"
    );
    assert!(!task.contains("project rules"), "its text is left out too");
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-05: the 40000 cut counts characters, not bytes

#[test]
fn a_m4_05_the_40000_cut_counts_characters_not_bytes() {
    // 40001 ASCII characters: 40000 are kept, then the truncation note.
    let ascii = Sandbox::new("05-ascii");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    let ascii_text = "a".repeat(40_001);
    ascii.write(&ascii.home.join("AGENTS.md"), &ascii_text);
    let output = ascii.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let task = std::fs::read_to_string(ascii.only_session().join("task.md")).unwrap();
    let open = format!("<user_instructions path=\"{}\\AGENTS.md\">\n", path_text(&ascii.home));
    let body = between(&task, &open, "\n</user_instructions>");
    let suffix = format!(
        "\n…[truncated; full file: {}]",
        path_text(&ascii.home.join("AGENTS.md"))
    );
    assert_eq!(
        body,
        format!("{}{suffix}", "a".repeat(40_000)),
        "exactly 40000 a's plus the note"
    );
    assert_eq!(body.chars().count(), 40_000 + suffix.chars().count());
    assert!(
        task.ends_with("</context>\n\nsay hello\n"),
        "the task follows the block, unchanged"
    );

    // 20001 two-byte characters are below 40000 *characters*, so nothing is cut.
    let chinese = Sandbox::new("05-chinese");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    let chinese_text = "中".repeat(20_001);
    chinese.write(&chinese.home.join("AGENTS.md"), &chinese_text);
    let output = chinese.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let task = std::fs::read_to_string(chinese.only_session().join("task.md")).unwrap();
    let open = format!("<user_instructions path=\"{}\\AGENTS.md\">\n", path_text(&chinese.home));
    let body = between(&task, &open, "\n</user_instructions>");
    assert_eq!(body, chinese_text, "20001 characters is below the limit: no cut at all");
    assert_eq!(body.chars().count(), 20_001);
    assert!(!task.contains("truncated"), "nothing was truncated");
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-08: `--json` is one NDJSON object per line, `session` (schema 1) first and `result` last

#[test]
fn a_m4_08_json_event_stream_is_ndjson_with_session_then_result() {
    let sandbox = Sandbox::new("08");
    let server = mock("200 OK", "application/json", completed_reply("hello from mock"));
    let output = sandbox.run(&["-p", "say hello", "--json", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));

    let text = stdout(&output);
    assert!(text.ends_with('\n'), "stdout ends with a newline: {text:?}");
    let lines: Vec<&str> = text.lines().collect();
    // `docs/03-interfaces-cli.md` §3.7: the session line first, one event object per line after it, `result` last.
    // Between the two there may be streamed/model events; the plain summary is the thing that must not appear.
    assert!(lines.len() >= 2, "a session line and a result line: {lines:?}");
    let events: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).expect("every stdout line is a JSON object"))
        .collect();
    let allowed = set(&[
        "session",
        "text",
        "reasoning",
        "model_call",
        "tool_start",
        "tool_end",
        "context_edit",
        "retry",
        "transport_fallback",
        "compaction_start",
        "compaction",
        "compaction_failed",
        "result",
    ]);
    for event in &events[1..events.len() - 1] {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        assert!(
            allowed.contains(kind),
            "an event line is one of §3.7's kinds, got {kind}: {event}"
        );
    }
    assert_eq!(
        lines.len(),
        events.len(),
        "every stdout line is a JSON object (no plain summary)"
    );

    let session = &events[0];
    assert_eq!(session.get("type").and_then(Value::as_str), Some("session"));
    assert_eq!(session.get("schema").and_then(Value::as_u64), Some(1));
    assert_eq!(
        key_set(session),
        set(&["type", "schema", "id", "path", "resumed", "version"]),
        "the session event's field set"
    );
    assert_eq!(session.get("resumed").and_then(Value::as_bool), Some(false));
    let dir = sandbox.only_session();
    let id = dir.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(session.get("id").and_then(Value::as_str), Some(id.as_str()));
    let path = path_text(&dir);
    assert_eq!(session.get("path").and_then(Value::as_str), Some(path.as_str()));
    assert_eq!(
        session.get("version").and_then(Value::as_str),
        Some(freehand_core::PRODUCT_VERSION)
    );

    let result = events.last().expect("the result line is last");
    assert_eq!(result.get("type").and_then(Value::as_str), Some("result"));
    assert_eq!(
        key_set(result),
        set(&["type", "status", "summary", "session", "model", "usage"]),
        "the result event's field set"
    );
    assert_eq!(result.get("status").and_then(Value::as_str), Some("done"));
    assert_eq!(result.get("summary").and_then(Value::as_str), Some("hello from mock"));
    assert_eq!(result.get("session").and_then(Value::as_str), Some(path.as_str()));
    assert_eq!(result.get("model").and_then(Value::as_str), Some("gpt-6.1-sol"));
    let usage = result.get("usage").and_then(Value::as_object).expect("usage object");
    assert_eq!(
        usage.keys().cloned().collect::<BTreeSet<_>>(),
        set(&[
            "model_calls",
            "tool_calls",
            "input_tokens",
            "cached_tokens",
            "cache_write_tokens",
            "output_tokens",
            "cost_usd",
        ]),
        "the seven usage keys stay even when null"
    );
    assert_eq!(usage.get("model_calls").and_then(Value::as_u64), Some(1));
    assert!(
        result.get("summary").is_some(),
        "the summary lives in the result event, not a bare line"
    );

    // The failure path is still one JSON object on stdout, and the session is removed again.
    let failed = Sandbox::new("08-no-key");
    let output = failed.run(&["-p", "say hello", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!stderr(&output).is_empty(), "the credential sentence is on stderr");
    let failed_stdout = stdout(&output);
    let lines: Vec<&str> = failed_stdout.lines().collect();
    assert_eq!(lines.len(), 1, "the CLI's fallback result line: {lines:?}");
    let event: Value = serde_json::from_str(lines[0]).expect("a JSON object");
    assert_eq!(
        key_set(&event),
        set(&["type", "status", "summary", "error_code"]),
        "the fallback result line: three fields plus its code, no schema"
    );
    assert_eq!(event.get("type").and_then(Value::as_str), Some("result"));
    assert_eq!(event.get("status").and_then(Value::as_str), Some("error"));
    assert_eq!(
        event.get("error_code").and_then(Value::as_str),
        Some("credentials"),
        "`cli.startup_error(problem, \"credentials\", as_json)` (0.2.0)"
    );
    assert_eq!(
        event.get("summary").and_then(Value::as_str),
        Some(stderr(&output).trim()),
        "the summary is the sentence stderr carries"
    );
    assert!(failed.session_dirs().is_empty(), "the session is removed again");
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-03 (the rest of the 13-step merge): the provider gate, `model_defaults`, `model_changes` and `gateway_route`
// together are what `tools/acceptance.py`'s manual reason lists as missing. The expected texts are the upstream
// samples of `docs/06-impl-session.md` appendix A.2, serialised with the same `indent=1, ensure_ascii=False` and
// trailing newline `session.create` writes.

/// The `config.json` of the session a headless run left behind, as the file's bytes.
fn written_config(sandbox: &Sandbox) -> String {
    std::fs::read_to_string(sandbox.only_session().join("config.json")).unwrap()
}

#[test]
fn a_m4_03_changed_provider_keeps_the_settings_gate_and_the_defaults_fall_back() {
    let sandbox = Sandbox::new("03-gate");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    sandbox.write_json(
        &sandbox.home.join("config.json"),
        &json!({
            "provider": "openai-chat",
            "auth": "chatgpt",
            "reasoning_effort": "low",
            "bash_timeout_s": 42,
            "context_window": 999,
        }),
    );
    let output = sandbox.run_with_key(&[
        "-p",
        "say hello",
        "--provider",
        "openai-responses",
        "--model",
        "m1",
        "--api-base",
        &server.url,
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));

    let expected = json!({
        "provider": "openai-responses",
        "model": "m1",
        "reasoning_effort": "low",
        "workdir": path_text(&sandbox.work),
        // The settings' `auth` is a PROVIDER_SETTING and the provider changed, so the default survives.
        "auth": "auto",
        // `reasoning_effort` is not a provider setting, and `model_defaults` falls back to the config's value.
        "api_key_env": null,
        "retry_budget_s": null,
        "api_base": server.url,
        "bash_timeout_s": 42,
        "gateway": null,
        "connection_id": "current",
        "model_defaults": {
            "reasoning_effort": "low",
            "context_window": null,
            "max_output_tokens": null,
            "image_max_bytes": null,
            "request_extra": null,
            "service_tier": null
        },
        // `m1` is not in CONTEXT_WINDOWS, and the skipped settings' 999 must not leak in.
        "context_window": null,
        "project_instructions": false
    });
    assert_eq!(
        written_config(&sandbox),
        store::py_dumps_indent_ascii(&expected),
        "provider gate and defaults, byte for byte"
    );
}

#[test]
fn a_m4_03_the_default_context_window_comes_from_the_table_then_the_cache() {
    // No settings: the default `gpt-6.1-sol` window is the table's 500000, not null.
    let table = Sandbox::new("03-window-table");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    let output = table.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let expected = json!({
        "provider": "openai-responses",
        "model": "gpt-6.1-sol",
        "reasoning_effort": "high",
        "workdir": path_text(&table.work),
        "auth": "auto",
        "api_key_env": null,
        "retry_budget_s": null,
        "api_base": server.url,
        "gateway": null,
        "connection_id": "current",
        "model_defaults": {
            "reasoning_effort": "high",
            "context_window": null,
            "max_output_tokens": null,
            "image_max_bytes": null,
            "request_extra": null,
            "service_tier": null
        },
        "context_window": 500000,
        "project_instructions": false
    });
    assert_eq!(
        written_config(&table),
        store::py_dumps_indent_ascii(&expected),
        "the built-in window table, byte for byte"
    );

    // A `models.json` entry wins over the table (`session.credentials_problem`).
    let cached = Sandbox::new("03-window-cache");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    cached.write_json(
        &cached.home.join("models.json"),
        &json!({"models": {"gpt-6.1-sol": {"context_window": 777}}}),
    );
    let output = cached.run(&["-p", "say hello", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let written: Value = serde_json::from_str(&written_config(&cached)).expect("a JSON object");
    assert_eq!(written["context_window"], 777, "the cache is preferred over the table");
}

#[test]
fn a_m4_03_gateway_route_names_the_api_and_the_address_in_config_json() {
    // The Responses branch: the gateway base is used as it is, and the run reaches the mock.
    let responses = Sandbox::new("03-gateway-responses");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    responses.write_json(
        &responses.home.join("config.json"),
        &json!({"gateway": {"api_base": server.url, "api_key_env": "GW_KEY"}}),
    );
    let output = responses.run(&["-p", "say hello"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let written: Value = serde_json::from_str(&written_config(&responses)).expect("a JSON object");
    assert_eq!(written["provider"], "openai-responses");
    assert_eq!(written["model"], "gpt-6.1-sol");
    assert_eq!(written["auth"], "api_key");
    assert_eq!(written["api_key_env"], "GW_KEY");
    assert_eq!(written["api_base"], server.url.as_str());
    assert_eq!(written["accounts"], Value::Null);
    assert_eq!(
        written["gateway"],
        json!({"api_base": server.url, "api_key_env": "GW_KEY"})
    );
    assert_eq!(written["context_window"], 500000);

    // The Claude branch: Anthropic at the gateway base without `/v1` (the SDK adds it). The mock answers with a
    // Responses body, so the run itself fails after writing the config — which is all this test is about.
    let claude = Sandbox::new("03-gateway-claude");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    let bare = server.url.trim_end_matches("/v1").to_string();
    claude.write_json(
        &claude.home.join("config.json"),
        &json!({"gateway": {"api_base": server.url, "api_key_env": "GW_KEY"}}),
    );
    let output = claude.run(&["-p", "say hello", "--model", "vendor/claude-opus-5-5"]);
    let written: Value = serde_json::from_str(&written_config(&claude))
        .unwrap_or_else(|error| panic!("no readable config (exit {:?}): {error}", output.status.code()));
    assert_eq!(written["provider"], "anthropic");
    assert_eq!(written["model"], "vendor/claude-opus-5-5");
    assert_eq!(written["api_base"], bare.as_str(), "the Messages API base drops /v1");
    assert_eq!(written["auth"], "api_key");
    assert_eq!(written["context_window"], 1000000);

    // The Gemini branch: Chat Completions at the gateway base.
    let gemini = Sandbox::new("03-gateway-gemini");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    gemini.write_json(
        &gemini.home.join("config.json"),
        &json!({"gateway": {"api_base": server.url, "api_key_env": "GW_KEY"}}),
    );
    let output = gemini.run(&["-p", "say hello", "--model", "gemini-4-neon"]);
    let written: Value = serde_json::from_str(&written_config(&gemini))
        .unwrap_or_else(|error| panic!("no readable config (exit {:?}): {error}", output.status.code()));
    assert_eq!(written["provider"], "openai-chat");
    assert_eq!(written["api_base"], server.url.as_str());
    assert_eq!(written["context_window"], 1048576);
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-04 (the rest): a trusted project's `<project_instructions>` path is the plain path `Path.resolve()` prints,
// with no `\\?\` verbatim prefix, so the whole block is byte-identical to upstream's.

#[test]
fn a_m4_04_context_block_with_trusted_project_instructions_is_byte_exact() {
    let sandbox = Sandbox::new("04-trusted");
    let server = mock("200 OK", "application/json", completed_reply("hello"));
    sandbox.write(&sandbox.home.join("AGENTS.md"), "user rules\n");
    sandbox.write(&sandbox.work.join("AGENTS.md"), "project rules\n");
    // `trust()` keys on the resolved project path (`session.trust`); the sandbox's `GIT_CEILING_DIRECTORIES`
    // keeps `git rev-parse` from finding the real repository above the temporary directory.
    let resolved = std::fs::canonicalize(&sandbox.work).unwrap();
    sandbox.write_json(
        &sandbox.home.join("config.json"),
        &json!({"projects": {path_text(&resolved): "trusted"}}),
    );

    let output = sandbox.run(&["-p", "do the thing", "--api-base", &server.url]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let task = std::fs::read_to_string(sandbox.only_session().join("task.md")).unwrap();

    let now = LocalTime::now();
    let cwd = path_text(&sandbox.work);
    let home = path_text(&sandbox.home);
    let project = path_text(&resolved.join("AGENTS.md"));
    let expected = format!(
        "<context>\n\
         <environment>\n\
         cwd: {cwd}\n\
         os: Windows 10 (AMD64)\n\
         shell: bash (commands run in bash -lc)\n\
         date: {year:04}-{month:02}-{day:02}\n\
         </environment>\n\
         <user_instructions path=\"{home}\\AGENTS.md\">\n\
         user rules\n\
         </user_instructions>\n\
         <project_instructions path=\"{project}\">\n\
         project rules\n\
         </project_instructions>\n\
         </context>\n\
         \n\
         do the thing\n",
        year = now.year,
        month = now.month,
        day = now.day,
    );
    assert_eq!(task, expected, "the trusted context block, byte for byte");
    assert!(!task.contains(r"\\?\"), "no Windows verbatim prefix in the tag");
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M4-09: a ^C during `-p` is an interruption (`agent.interrupted()`, `finish("interrupted", …)`, exit 130), not a
// crash. Windows cannot deliver `CTRL_C_EVENT` to another process' group, so the debug build's watcher timer fires
// the same code path a real console signal does; `crates/freehand-agent/tests/interrupt.rs` covers the agent half.

/// A model endpoint that reads the request and then holds the connection: the run is waiting on the model when the
/// interruption lands. The connection is closed after two seconds so the child's blocking request task ends promptly.
#[allow(dead_code)] // one of the two lock fakes; cases pick the one their timing needs
fn holding_mock() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                thread::sleep(Duration::from_millis(2000));
                let _ = stream.write_all(b"");
            });
        }
    });
    format!("http://127.0.0.1:{port}/v1")
}

#[cfg(debug_assertions)]
#[test]
fn a_m4_09_a_person_interrupting_a_headless_run_returns_130() {
    let sandbox = Sandbox::new("09-interrupt");
    let server = holding_mock();
    let mut child = sandbox
        .command()
        .env("FREEHAND_TEST_INTERRUPT_AFTER_MS", "500")
        .args(["-p", "long job", "--api-base", &server])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the freehand binary starts");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match child.try_wait().expect("the child can be polled") {
            Some(_) => break,
            None if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            None => {
                let _ = child.kill();
                panic!("the interruption did not end the run within 60s");
            }
        }
    }
    let output = child.wait_with_output().expect("the child's output");
    assert_eq!(output.status.code(), Some(130), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "", "upstream returns before printing anything");
    assert_eq!(stderr(&output), "", "the interrupted path prints no status line");
    assert!(
        !sandbox.session_dirs().is_empty(),
        "the session stays, with its result on disk"
    );

    let dir = sandbox.only_session();
    assert_eq!(
        std::fs::read_to_string(dir.join("log").join("result.md")).unwrap(),
        "# interrupted\n\ninterrupted by the user\n"
    );
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(".state").join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["status"], "interrupted");
    assert_eq!(meta["finish_summary"], "interrupted by the user");
    assert_eq!(meta["crashes"], 0, "A-M4-09: an interruption is not a crash");
    assert!(
        !dir.join(".state").join("last_error.txt").exists(),
        "the crash report belongs to crashes only"
    );
    let journal = std::fs::read_to_string(dir.join("log").join("journal.jsonl")).unwrap_or_default();
    assert!(
        journal.contains("\"kind\": \"interrupt\""),
        "the interrupt event: {journal}"
    );
    assert!(
        journal.contains("\"kind\": \"finish\"") && journal.contains("\"status\": \"interrupted\""),
        "the finish event: {journal}"
    );
}
