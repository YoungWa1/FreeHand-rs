//! M4 acceptance for the last two CLI commands: `skills` and `mcp`.
//!
//! Every test drives the real binary against its own `$FREEHAND_HOME` and its own `HOME`, exactly as `diagnostics.rs`
//! does, so nothing here reads or writes the developer's `~/.freehand`. The MCP tests that need a live server start
//! one from this same test binary: a test named `fake_stdio_server` re-executed with `--exact` speaks JSON-RPC on
//! stdin/stdout. That keeps the suite offline (no network, no installed package) while still exercising the real
//! transport, `tools/list` ordering and a `tools/call` round trip.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

mod common;

use common::*;

static CRASH_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// ----------------------------------------------------------------------------------------------------------------------
// The sandbox: one Freehand home, one user home, one working directory, one binary

struct Sandbox {
    home: PathBuf,
    user: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("freehand-m4-extras-{name}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let user = base.join("user");
        let work = base.join("work");
        for dir in [&home, &user, &work] {
            fs::create_dir_all(dir).unwrap();
        }
        Sandbox { home, user, work }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            .env("HOME", &self.user)
            .env("USERPROFILE", &self.user)
            .args(args)
            .current_dir(&self.work);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// `mcp call` with `-`: the JSON arrives on standard input.
    fn run_with_stdin(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(stdin.as_bytes()).unwrap();
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    }

    fn write_config(&self, value: Value) {
        fs::write(self.home.join("config.json"), value.to_string()).unwrap();
    }

    fn read_config(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.home.join("config.json")).unwrap()).unwrap()
    }

    /// Mark the working folder (or the repository it is in) trusted, the way `projects` records it.
    fn trust_work(&self) {
        let mut projects = serde_json::Map::new();
        for key in trust_keys(&self.work) {
            projects.insert(key, json!("trusted"));
        }
        self.write_config(json!({ "projects": projects }));
    }

    /// A skill under the person's own `skills/`, which every session is told about.
    fn user_skill(&self, dir: &str, name: &str, description: &str) -> PathBuf {
        let path = self.home.join("skills").join(dir).join("SKILL.md");
        write_skill(&path, name, description);
        path
    }
}

fn write_skill(path: &Path, name: &str, description: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        format!("---\nname: {name}\ndescription: >\n  {description}\n---\n\nbody\n"),
    )
    .unwrap();
}

/// The keys `session.project_key` could produce for this folder: the repository root (as git reports it) and the
/// resolved folder itself. Both are written so a test does not depend on whether the temp tree sits in a repository.
fn trust_keys(work: &Path) -> Vec<String> {
    let mut keys = Vec::new();
    if let Ok(out) = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(work)
        .output()
    {
        if out.status.success() {
            let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !root.is_empty() {
                keys.push(root.replace('/', "\\"));
            }
        }
    }
    let resolved = fs::canonicalize(work).unwrap_or_else(|_| work.to_path_buf());
    let text = resolved.to_string_lossy().replace('/', "\\");
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
    keys.push(text);
    keys
}

// ----------------------------------------------------------------------------------------------------------------------
// `skills` (`cli.first_message`)

/// An untrusted folder with nothing installed: the header, the one directory that is still searched, and the sentence
/// that explains the omission.
#[test]
fn skills_empty_and_untrusted_is_the_header_the_own_directory_and_the_note() {
    let sandbox = Sandbox::new("skills-empty");
    let output = sandbox.run(&["skills"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let expected = format!(
        "No skills. A skill is a directory with a SKILL.md that opens with `name:` and `description:`, in:\n  \
         {}\nThis folder is not trusted, so its own skills are left out.\n",
        sandbox.home.join("skills").display()
    );
    assert_eq!(stdout(&output), expected);
}

/// Installed skills print `name  description` and the path on the next line, indented four spaces; a trusted folder
/// drops the note and adds the project's directories.
#[test]
fn skills_lists_name_description_and_path_and_drops_the_note_when_trusted() {
    let sandbox = Sandbox::new("skills-listed");
    let review = sandbox.user_skill("review", "review", "a careful read");
    let zeta = sandbox.user_skill("zeta", "zeta", "the last one");
    sandbox.trust_work();
    let output = sandbox.run(&["skills"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.starts_with(&format!("review  a careful read\n    {}\n", review.display())),
        "{text}"
    );
    assert!(
        text.contains(&format!("zeta  the last one\n    {}\n", zeta.display())),
        "{text}"
    );
    assert!(!text.contains("This folder is not trusted"), "{text}");
    assert!(!text.contains("No skills."), "{text}");
}

/// A later directory (the project's) replaces an earlier one (the person's) by name but keeps its position, which is
/// what `found[name] = …` does in Python.
#[test]
fn skills_let_the_project_replace_a_skill_of_the_same_name_in_place() {
    let sandbox = Sandbox::new("skills-project");
    sandbox.user_skill("review", "review", "the person's version");
    sandbox.user_skill("alpha", "alpha", "first");
    sandbox.user_skill("zeta", "zeta", "last");
    let project = sandbox
        .work
        .join(".agents")
        .join("skills")
        .join("review")
        .join("SKILL.md");
    write_skill(&project, "review", "the project's version");
    sandbox.trust_work();
    let output = sandbox.run(&["skills"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    // `sorted(root.glob("*/SKILL.md"))` orders by path, so the list is alphabetical per directory. Each entry is two
    // lines: `name  description`, then the path indented four spaces.
    assert_eq!(lines[0], "alpha  first");
    assert_eq!(lines[2], "review  the project's version");
    assert_eq!(lines[3], format!("    {}", project.display()));
    // The project's copy replaced the person's without moving it: `zeta` still comes last.
    assert_eq!(lines[4], "zeta  last");
    assert_eq!(text.matches("review  ").count(), 1, "{text}");
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp list` (`cli.pick_session`)

#[test]
fn mcp_list_with_nothing_configured_prints_the_upstream_sentence() {
    let sandbox = Sandbox::new("mcp-list-empty");
    let output = sandbox.run(&["mcp", "list"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "No MCP servers. Add one with `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME --url \
         URL`.\n"
    );
}

#[test]
fn mcp_list_shows_the_command_or_url_and_marks_persistent_servers() {
    let sandbox = Sandbox::new("mcp-list");
    sandbox.write_config(json!({
        "mcp_servers": {
            "local": {"command": "npx", "args": ["-y", "server"], "persistent": true},
            "remote": {"url": "https://example.test/mcp"},
            "broken": {"env": {}},
        }
    }));
    let output = sandbox.run(&["mcp", "list"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    // `broken` has neither a command nor a url, so `mcp.servers` drops it; the order is the settings order.
    assert_eq!(
        stdout(&output),
        "local  npx -y server (persistent)\nremote  https://example.test/mcp\n"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp add` (`cli.pick_session`)

#[test]
fn mcp_add_takes_a_multi_argument_command_after_the_double_dash() {
    let sandbox = Sandbox::new("mcp-add-argv");
    let output = sandbox.run(&["mcp", "add", "local", "--", "npx", "-y", "server", "--port", "7"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "Added local: npx -y server --port 7\nNew sessions are told about it; `freehand mcp tools local` checks that \
         it answers.\n"
    );
    let config = sandbox.read_config();
    assert_eq!(
        config["mcp_servers"]["local"],
        json!({"command": "npx", "args": ["-y", "server", "--port", "7"]})
    );
}

#[test]
fn mcp_add_stores_a_url_with_its_repeated_headers() {
    let sandbox = Sandbox::new("mcp-add-url");
    let output = sandbox.run(&[
        "mcp",
        "add",
        "remote",
        "--url",
        "https://example.test/mcp",
        "--header",
        "Authorization=Bearer one",
        "--header",
        "X-Trace=two",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output).lines().next(),
        Some("Added remote: https://example.test/mcp")
    );
    let config = sandbox.read_config();
    assert_eq!(
        config["mcp_servers"]["remote"],
        json!({
            "url": "https://example.test/mcp",
            "headers": {"Authorization": "Bearer one", "X-Trace": "two"},
        })
    );
}

#[test]
fn mcp_add_rejects_a_name_that_is_not_letters_digits_underscore_dot_or_dash() {
    let sandbox = Sandbox::new("mcp-add-name");
    for name in ["_start", "a/b", "a b", ""] {
        let mut args = vec!["mcp", "add", name, "--", "cmd"];
        if name.is_empty() {
            args = vec!["mcp", "add", "", "--", "cmd"];
        }
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "name {name:?}: {}", stderr(&output));
        assert_eq!(
            stderr(&output),
            "A server's name is letters, digits, `_`, `.` and `-`.\n"
        );
    }
}

#[test]
fn mcp_add_wants_exactly_one_way_to_start_the_server() {
    let sandbox = Sandbox::new("mcp-add-both");
    let both = sandbox.run(&["mcp", "add", "s", "--url", "https://x", "--", "cmd"]);
    assert_eq!(both.status.code(), Some(2));
    assert_eq!(
        stderr(&both),
        "Give either --url URL or, after `--`, the command that starts the server.\n"
    );
    let neither = sandbox.run(&["mcp", "add", "s"]);
    assert_eq!(neither.status.code(), Some(2));
    assert_eq!(
        stderr(&neither),
        "Give either --url URL or, after `--`, the command that starts the server.\n"
    );
}

#[test]
fn mcp_add_rejects_a_pair_without_an_equals_sign() {
    let sandbox = Sandbox::new("mcp-add-pair");
    let bad_env = sandbox.run(&["mcp", "add", "s", "--env", "NOEQUALS", "--", "cmd"]);
    assert_eq!(bad_env.status.code(), Some(2));
    assert_eq!(stderr(&bad_env), "'NOEQUALS' is not NAME=VALUE.\n");
    // `env` is checked before `header`, so that is the pair named when both are wrong.
    let both = sandbox.run(&["mcp", "add", "s", "--header", "H", "--env", "E", "--", "cmd"]);
    assert_eq!(both.status.code(), Some(2));
    assert_eq!(stderr(&both), "'E' is not NAME=VALUE.\n");
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp remove` (`cli.cmd_gc.remove`)

#[test]
fn mcp_remove_is_one_for_a_missing_server_and_zero_for_a_present_one() {
    let sandbox = Sandbox::new("mcp-remove");
    sandbox.write_config(json!({"mcp_servers": {"keep": {"command": "a"}, "drop": {"command": "b"}}}));
    let missing = sandbox.run(&["mcp", "remove", "ghost"]);
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(stderr(&missing), "No MCP server is called 'ghost'.\n");

    let present = sandbox.run(&["mcp", "remove", "drop"]);
    assert_eq!(present.status.code(), Some(0), "stderr: {}", stderr(&present));
    assert_eq!(stdout(&present), "Removed drop.\n");
    let config = sandbox.read_config();
    assert_eq!(config["mcp_servers"], json!({"keep": {"command": "a"}}));
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp tools` and `mcp call`: the replies that need no server at all

#[test]
fn mcp_tools_names_the_servers_that_are_set_up_instead() {
    let sandbox = Sandbox::new("mcp-tools-unknown");
    let none = sandbox.run(&["mcp", "tools", "ghost"]);
    assert_eq!(none.status.code(), Some(2));
    assert_eq!(
        stderr(&none),
        "No MCP server is called 'ghost'; none is set up (`freehand mcp add`).\n"
    );

    sandbox.write_config(json!({"mcp_servers": {"alpha": {"command": "a"}, "beta": {"command": "b"}}}));
    let some = sandbox.run(&["mcp", "tools", "ghost"]);
    assert_eq!(some.status.code(), Some(2));
    assert_eq!(
        stderr(&some),
        "No MCP server is called 'ghost'; there are: alpha, beta.\n"
    );
}

#[test]
fn mcp_call_rejects_bad_json_and_a_non_object_before_it_connects() {
    let sandbox = Sandbox::new("mcp-call-json");
    sandbox.write_config(json!({"mcp_servers": {"s": {"command": "no-such-program-freehand"}}}));

    let bad = sandbox.run(&["mcp", "call", "s", "t", "{not json"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(
        stderr(&bad).starts_with("The arguments are not valid JSON (") && stderr(&bad).ends_with(").\n"),
        "{}",
        stderr(&bad)
    );

    let list = sandbox.run(&["mcp", "call", "s", "t", "[1, 2]"]);
    assert_eq!(list.status.code(), Some(2));
    assert_eq!(
        stderr(&list),
        "The arguments must be a JSON object, e.g. '{\"path\": \"README.md\"}'.\n"
    );

    // A known server is required first: an unknown one is exit 2 whatever the arguments say (`cli.run_interactive`).
    let unknown = sandbox.run(&["mcp", "call", "ghost", "t", "{}"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert_eq!(stderr(&unknown), "No MCP server is called 'ghost'; there are: s.\n");
}

#[test]
fn mcp_call_reads_standard_input_when_the_arguments_are_a_dash() {
    let sandbox = Sandbox::new("mcp-call-stdin");
    sandbox.write_config(json!({"mcp_servers": {"s": {"command": "no-such-program-freehand"}}}));

    let invalid = sandbox.run_with_stdin(&["mcp", "call", "s", "t", "-"], "nope");
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        stderr(&invalid).starts_with("The arguments are not valid JSON ("),
        "{}",
        stderr(&invalid)
    );

    // Valid JSON gets past parsing and reaches the transport, which cannot start the configured program: exit 1.
    let valid = sandbox.run_with_stdin(&["mcp", "call", "s", "t", "-"], "{\"path\": \"README.md\"}");
    assert_eq!(valid.status.code(), Some(1), "stderr: {}", stderr(&valid));
    assert!(stderr(&valid).starts_with("s: could not start"), "{}", stderr(&valid));
}

// ----------------------------------------------------------------------------------------------------------------------
// A real stdio server, re-executed from this test binary

/// The server half of [`mcp_tools_sorts_by_name_and_json_is_parseable`] and
/// [`mcp_call_uses_args_over_the_positional`]. Ignored in a normal run; the tests start it by re-executing this binary
/// with `--exact fake_stdio_server --include-ignored --nocapture`.
#[test]
fn fake_stdio_server() {
    use std::io::{BufRead, BufReader, Write};

    // The helper is this binary re-executed with `--exact`; a plain `cargo test` run (no `--exact` on the command
    // line) must not sit here waiting on the test harness's stdin, so it returns at once and counts as a pass.
    if !std::env::args().any(|arg| arg == "--exact") {
        return;
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    // The harness writes `test fake_stdio_server ... ` without a newline before the body runs; end that line so the
    // first reply is a line of its own (`Stdio` speaks one JSON message per line).
    writeln!(out).unwrap();
    out.flush().unwrap();
    for line in BufReader::new(stdin.lock()).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            continue; // notifications/initialized and friends are not answered
        };
        let reply = match message.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"protocolVersion": "2025-06-18", "serverInfo": {"name": "fake", "version": "1"}}
            }),
            Some("tools/list") => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"tools": [
                    {"name": "zeta", "description": "the last tool\nsecond line", "inputSchema": {"type": "object"}},
                    {"name": "alpha", "description": "  the first tool  ", "inputSchema": {}},
                ]}
            }),
            Some("tools/call") => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {
                        "content": [{"type": "text",
                                     "text": format!("called {} with {}",
                                                     params.get("name").and_then(Value::as_str).unwrap_or(""),
                                                     params.get("arguments").cloned().unwrap_or(Value::Null))}],
                        "isError": false,
                    }
                })
            }
            _ => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}}),
        };
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

/// A persistent server that can exit abruptly; re-executed exactly like `fake_stdio_server`.
#[test]
fn fake_crash_server() {
    use std::io::{BufRead, BufReader, Write};
    if !std::env::args().any(|arg| arg == "--exact") {
        return;
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    writeln!(out).unwrap();
    out.flush().unwrap();
    for line in BufReader::new(stdin.lock()).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id").cloned() else { continue };
        let reply = match message.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"protocolVersion": "2025-06-18", "serverInfo": {"name": "crashy", "version": "1"}}
            }),
            Some("tools/list") => json!({
                "jsonrpc": "2.0", "id": id,
                "result": {"tools": [
                    {"name": "crash", "description": "Exit abruptly."},
                    {"name": "ping_pid", "description": "Return pid and call count."},
                ]}
            }),
            Some("tools/call") => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                match params.get("name").and_then(Value::as_str).unwrap_or("") {
                    "crash" => std::process::exit(1),
                    "ping_pid" => {
                        let n = CRASH_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        json!({
                            "jsonrpc": "2.0", "id": id,
                            "result": {"content": [{"type": "text",
                                "text": format!("pid={} n={n}", std::process::id())}]}
                        })
                    }
                    other => json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32602, "message": format!("Unknown tool: {other}")}
                    }),
                }
            }
            _ => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}}),
        };
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

fn fake_crash_server_argv() -> Vec<String> {
    let exe = std::env::current_exe().unwrap();
    vec![
        exe.to_string_lossy().into_owned(),
        "--exact".to_string(),
        "fake_crash_server".to_string(),
        "--nocapture".to_string(),
        "--test-threads=1".to_string(),
    ]
}

fn configure_crash_server(sandbox: &Sandbox) {
    let argv = fake_crash_server_argv();
    let add = sandbox.run(&{
        let mut args = vec!["mcp", "add", "crashy", "--persistent", "--"];
        args.extend(argv.iter().map(String::as_str));
        args
    });
    assert_eq!(add.status.code(), Some(0), "stderr: {}", stderr(&add));
}

fn pid_and_count(text: &str) -> (u32, usize) {
    let mut pid = 0;
    let mut count = 0;
    for part in text.split_whitespace() {
        if let Some(value) = part.strip_prefix("pid=") {
            pid = value.parse().expect("pid");
        }
        if let Some(value) = part.strip_prefix("n=") {
            count = value.parse().expect("count");
        }
    }
    (pid, count)
}

/// How the sandbox starts the fake server: this very test binary, restricted to the one ignored test.
fn fake_server_argv() -> Vec<String> {
    let exe = std::env::current_exe().unwrap();
    vec![
        exe.to_string_lossy().into_owned(),
        "--exact".to_string(),
        "fake_stdio_server".to_string(),
        "--nocapture".to_string(),
        "--test-threads=1".to_string(),
    ]
}

fn configure_fake_server(sandbox: &Sandbox) {
    let argv = fake_server_argv();
    sandbox.write_config(json!({
        "mcp_servers": {"fake": {"command": argv[0], "args": argv[1..]}}
    }));
}

/// `tools` prints one line per tool, in name order, and `--json` hands back the same array as valid JSON. The fake
/// server lists `zeta` before `alpha` on purpose.
#[test]
fn mcp_tools_sorts_by_name_and_json_is_parseable() {
    let sandbox = Sandbox::new("mcp-tools-live");
    configure_fake_server(&sandbox);

    let plain = sandbox.run(&["mcp", "tools", "fake", "--timeout", "30"]);
    assert_eq!(plain.status.code(), Some(0), "stderr: {}", stderr(&plain));
    assert_eq!(stdout(&plain), "alpha  the first tool\nzeta  the last tool\n");

    let parsed = sandbox.run(&["mcp", "tools", "fake", "--json", "--timeout", "30"]);
    assert_eq!(parsed.status.code(), Some(0), "stderr: {}", stderr(&parsed));
    let tools: Value = serde_json::from_str(&stdout(&parsed)).expect("--json must be JSON");
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "zeta"]);

    let one = sandbox.run(&["mcp", "tools", "fake", "zeta", "--timeout", "30"]);
    assert_eq!(one.status.code(), Some(0), "stderr: {}", stderr(&one));
    let text = stdout(&one);
    assert!(
        text.starts_with("zeta\nthe last tool\nsecond line\n\nInput schema:\n{"),
        "{text}"
    );
}

/// `--args` wins over the positional, so the prompt-friendly form cannot be overridden by a stray argument.
#[test]
fn mcp_call_uses_args_over_the_positional() {
    let sandbox = Sandbox::new("mcp-call-live");
    configure_fake_server(&sandbox);

    let from_positional = sandbox.run(&[
        "mcp",
        "call",
        "fake",
        "alpha",
        "{\"path\": \"README.md\"}",
        "--timeout",
        "30",
    ]);
    assert_eq!(
        from_positional.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&from_positional)
    );
    let text = stdout(&from_positional);
    assert!(text.starts_with("called alpha with "), "{text}");
    assert!(text.contains("\"path\":\"README.md\""), "{text}");

    let from_flag = sandbox.run(&[
        "mcp",
        "call",
        "fake",
        "alpha",
        "{\"ignored\": true}",
        "--args",
        "{\"chosen\": 1}",
        "--timeout",
        "30",
    ]);
    assert_eq!(from_flag.status.code(), Some(0), "stderr: {}", stderr(&from_flag));
    let text = stdout(&from_flag);
    assert!(text.contains("\"chosen\":1"), "--args must win: {text}");
    assert!(!text.contains("ignored"), "--args must win: {text}");
}

/// A tool the server does not have is exit 1 and names what it does have, in the sorted order.
#[test]
fn mcp_tools_reports_a_missing_tool_with_the_ones_it_has() {
    let sandbox = Sandbox::new("mcp-tools-missing");
    configure_fake_server(&sandbox);
    let output = sandbox.run(&["mcp", "tools", "fake", "nope", "--timeout", "30"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr(&output), "fake has no tool 'nope'; it has: alpha, zeta.\n");
}

#[test]
fn persistent_server_restarts_after_crashing_during_a_call() {
    let sandbox = Sandbox::new("mcp-persistent-crash");
    configure_crash_server(&sandbox);
    let first = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    assert_eq!(first.status.code(), Some(0), "stderr: {}", stderr(&first));
    let (pid1, n1) = pid_and_count(&stdout(&first));
    assert_eq!(n1, 1);

    let second = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    let (pid_again, n2) = pid_and_count(&stdout(&second));
    assert_eq!((pid_again, n2), (pid1, 2), "the same child served both calls");
    let (_, daemon1) = persistent_state_file(&sandbox).expect("daemon state");
    let mut guard = DaemonGuard::new(daemon1 as u32, pid1);

    let crash = sandbox.run(&["mcp", "call", "crashy", "crash", "{}", "--timeout", "10"]);
    assert_eq!(crash.status.code(), Some(1));
    assert!(stderr(&crash).contains("stopped"), "stderr: {}", stderr(&crash));

    let third = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    assert_eq!(third.status.code(), Some(0), "stderr: {}", stderr(&third));
    let (pid2, n3) = pid_and_count(&stdout(&third));
    assert_ne!(pid2, pid1, "the crashed server was not replaced");
    assert_eq!(n3, 1, "a new child starts its own counter");
    guard.child = pid2;
}

#[test]
fn normal_tool_error_keeps_the_persistent_server_alive() {
    let sandbox = Sandbox::new("mcp-persistent-error");
    configure_crash_server(&sandbox);
    let first = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    let (pid1, n1) = pid_and_count(&stdout(&first));
    assert_eq!(n1, 1);
    let (_, daemon1) = persistent_state_file(&sandbox).expect("daemon state");
    let _guard = DaemonGuard::new(daemon1 as u32, pid1);
    let error = sandbox.run(&["mcp", "call", "crashy", "no_such_tool", "{}", "--timeout", "10"]);
    assert_eq!(error.status.code(), Some(1));
    assert!(
        stderr(&error).contains("Unknown tool: no_such_tool"),
        "stderr: {}",
        stderr(&error)
    );
    let second = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    let (pid2, n2) = pid_and_count(&stdout(&second));
    assert_eq!((pid2, n2), (pid1, 2), "a tool error is not a crash");
}

fn kill_pid(pid: u32) {
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
    }
}

/// Stops both halves of a persistent MCP pair when a test leaves scope, including on an assertion panic. Killing the
/// daemon alone used to leave three `freehand mcp _daemon` processes behind after the full suite.
struct DaemonGuard {
    daemon: u32,
    child: u32,
}

impl DaemonGuard {
    fn new(daemon: u32, child: u32) -> Self {
        Self { daemon, child }
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        kill_pid(self.child);
        // Give the supervisor its idle-exit path a moment, then make sure the daemon itself is gone even if it is
        // still inside its grace period.
        std::thread::sleep(std::time::Duration::from_millis(150));
        kill_pid(self.daemon);
    }
}

fn persistent_state_file(sandbox: &Sandbox) -> Option<(PathBuf, u64)> {
    let dir = sandbox.home.join("mcp");
    let entry = fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))?;
    let text = fs::read_to_string(entry.path()).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    Some((entry.path(), value.get("pid").and_then(Value::as_u64)?))
}

#[test]
fn persistent_server_restarts_after_child_exits_while_idle() {
    let sandbox = Sandbox::new("mcp-persistent-idle-kill");
    configure_crash_server(&sandbox);
    let first = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    let (pid1, n1) = pid_and_count(&stdout(&first));
    assert_eq!(n1, 1);
    kill_pid(pid1);
    std::thread::sleep(std::time::Duration::from_millis(500));

    let second = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    assert_eq!(second.status.code(), Some(0), "stderr: {}", stderr(&second));
    let (pid2, n2) = pid_and_count(&stdout(&second));
    assert_ne!(pid2, pid1, "the idle-killed child was not replaced");
    assert_eq!(n2, 1);
    let (_, daemon) = persistent_state_file(&sandbox).expect("daemon state");
    let _guard = DaemonGuard::new(daemon as u32, pid2);
}

#[test]
fn persistent_daemon_exits_promptly_when_child_dies_while_idle() {
    let sandbox = Sandbox::new("mcp-persistent-idle-exit");
    configure_crash_server(&sandbox);
    let first = sandbox.run(&["mcp", "call", "crashy", "ping_pid", "{}", "--timeout", "10"]);
    let (child, n1) = pid_and_count(&stdout(&first));
    assert_eq!(n1, 1);
    let (state, daemon) = persistent_state_file(&sandbox).expect("daemon state");
    assert_ne!(daemon, 0);
    kill_pid(child);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the daemon kept its state after the child died"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    kill_pid(daemon as u32);
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp login` / `mcp logout` (`cli.cmd_mcp`, `mcp_oauth.py`, 0.2.0)

#[test]
fn mcp_login_refuses_a_server_that_is_not_reached_over_http() {
    let sandbox = Sandbox::new("mcp-login-stdio");
    sandbox.write_config(json!({"mcp_servers": {"local": {"command": "npx", "args": ["-y", "server"]}}}));
    let output = sandbox.run(&["mcp", "login", "local"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    assert_eq!(
        stderr(&output),
        "local is not reached over HTTP, so there is nothing to sign in to.\n"
    );
}

#[test]
fn mcp_login_defers_to_a_configured_authorization_header() {
    let sandbox = Sandbox::new("mcp-login-header");
    sandbox.write_config(json!({
        "mcp_servers": {"docs": {"url": "https://docs.example/mcp", "headers": {"Authorization": "Bearer x"}}}
    }));
    let output = sandbox.run(&["mcp", "login", "docs"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    assert_eq!(
        stderr(&output),
        "docs has an Authorization header in config.json, which is used instead of a sign-in.\n"
    );
}

#[test]
fn mcp_login_and_logout_name_an_unknown_server() {
    let sandbox = Sandbox::new("mcp-login-unknown");
    let output = sandbox.run(&["mcp", "login", "nope"]);
    assert_eq!(output.status.code(), Some(2), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).starts_with("No MCP server is called 'nope'"),
        "{}",
        stderr(&output)
    );
    // Signing out needs no server entry: a server that was removed can still have a token.
    let output = sandbox.run(&["mcp", "logout", "nope"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "Not signed in to nope.\n");
}

/// `mcp_oauth.entry`: a saved sign-in makes `mcp list` say ` (signed in)` for the server whose URL it was made for,
/// and `mcp logout` forgets it — leaving the server itself in `config.json`.
#[test]
fn mcp_list_marks_a_signed_in_server_and_logout_forgets_it() {
    let sandbox = Sandbox::new("mcp-list-signed-in");
    sandbox.write_config(json!({
        "mcp_servers": {
            "docs": {"url": "https://docs.example/mcp"},
            "other": {"url": "https://other.example/mcp"},
        }
    }));
    // The token file `freehand mcp login` writes, as `mcp_oauth._save` leaves it.
    let store = sandbox.home.join("mcp-oauth.json");
    let mut tokens = serde_json::Map::new();
    tokens.insert(
        "docs".to_string(),
        json!({
            "url": "https://docs.example/mcp",
            "client_id": "cid",
            "token_endpoint": "https://docs.example/token",
            "scope": "mcp",
            "access_token": "access-1",
            "refresh_token": null,
            "expires_at": null,
        }),
    );
    // A sign-in made for an address the server no longer has: `other` moved, so its token is not offered.
    tokens.insert(
        "other".to_string(),
        json!({"url": "https://old.example/mcp", "access_token": "stale"}),
    );
    fs::write(&store, serde_json::to_string(&Value::Object(tokens.clone())).unwrap()).unwrap();

    let output = sandbox.run(&["mcp", "list"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "docs  https://docs.example/mcp (signed in)\nother  https://other.example/mcp\n"
    );

    let output = sandbox.run(&["mcp", "logout", "docs"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "Signed out of docs.\n");
    let output = sandbox.run(&["mcp", "logout", "docs"]);
    assert_eq!(stdout(&output), "Not signed in to docs.\n");
    let output = sandbox.run(&["mcp", "list"]);
    assert_eq!(
        stdout(&output),
        "docs  https://docs.example/mcp\nother  https://other.example/mcp\n"
    );

    // Removing a server takes its token with it.
    fs::write(&store, serde_json::to_string(&Value::Object(tokens)).unwrap()).unwrap();
    let output = sandbox.run(&["mcp", "remove", "docs"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let left: Value = serde_json::from_str(&fs::read_to_string(&store).unwrap()).unwrap();
    assert!(left.get("docs").is_none(), "the token went with the server: {left}");
}
