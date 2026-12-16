//! Acceptance tests for the `bash` tool (M3, `A-M3-09`): process tree, two-level truncation, timeout vs cancel.
//!
//! Everything here goes through a real shell on purpose — the whole point of the module is the file descriptor
//! plumbing and the process group, and a mock would not tell us whether `taskkill /F /T` reached the grandchildren.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use freehand_agent::bash::{self, BashFailure, DEFAULT_OUTPUT_MAX_CHARS, FILE_READ_LIMIT};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn sandbox(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create sandbox");
    dir
}

/// `tasklist`/`kill -0`: is this pid still a running process?
fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("tasklist");
        let text = String::from_utf8_lossy(&output.stdout);
        // A live process shows up as `"bash.exe","48172",...`; the localized "no tasks" text never has the pid.
        text.contains(&format!("\"{pid}\""))
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        false
    }
}

/// `$$` plus the Windows PID behind it, then a long-running grandchild, then `wait` so the shell stays alive.
fn long_running_command() -> &'static str {
    if cfg!(windows) {
        // `ping -n 120` is a native Windows process: a dream for checking that `taskkill /T` took the whole tree.
        concat!(
            r#"echo "$$ $(cat /proc/$$/winpid)" > pids.txt; "#,
            r#"ping -n 120 127.0.0.1 & p=$!; "#,
            r#"echo "$p $(cat /proc/$p/winpid)" >> pids.txt; wait"#
        )
    } else {
        r#"echo "$$ $$" > pids.txt; sleep 60 & p=$!; echo "$p $p" >> pids.txt; wait"#
    }
}

fn read_pids(path: &Path) -> Option<Vec<u32>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut pids = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let _msys = fields.next()?;
        let win = fields.next()?.parse::<u32>().ok()?;
        pids.push(win);
    }
    if pids.len() == 2 {
        Some(pids)
    } else {
        None
    }
}

#[tokio::test]
async fn success_writes_the_header_and_returns_the_body() {
    let dir = sandbox("success");
    let outfile = dir.join("t001_c1.txt");
    let outcome = bash::run(
        "echo hello-bash",
        &dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert_eq!(outcome.rc, 0);
    assert!(!outcome.killed);
    // The file the model can be pointed at keeps the header, followed by the child's own output.
    let file = std::fs::read_to_string(&outfile).expect("output file");
    assert_eq!(file, "$ echo hello-bash\nhello-bash\n");
    // The model's slice has the header stripped and the exit tail appended (agent.Agent.tool_bash).
    assert!(
        outcome.text.starts_with("hello-bash\n[exit 0, "),
        "got {:?}",
        outcome.text
    );
    assert!(outcome.text.ends_with("s]"), "got {:?}", outcome.text);
    assert!(!outcome.text.contains("$ echo hello-bash"));
}

#[tokio::test]
async fn a_nonzero_exit_code_is_reported_verbatim() {
    let dir = sandbox("nonzero");
    let outfile = dir.join("t001_c1.txt");
    let outcome = bash::run(
        "echo before-failure; exit 7",
        &dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert_eq!(outcome.rc, 7);
    assert!(!outcome.killed);
    assert!(
        outcome.text.starts_with("before-failure\n[exit 7, "),
        "got {:?}",
        outcome.text
    );
}

#[tokio::test]
async fn output_longer_than_the_character_budget_is_cut_in_the_middle() {
    let dir = sandbox("truncate-model");
    let outfile = dir.join("t001_c1.txt");
    // 43000 CJK characters + "TAILMARK" + its newline = 43009 characters; a byte slice would corrupt the text and
    // report the wrong `removed` count.
    let outcome = bash::run(
        r#"printf '中%.0s' {1..43000}; echo TAILMARK"#,
        &dir,
        &outfile,
        Duration::from_secs(60),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    let marker = format!("…[3009 chars truncated; full output: {}]…", outfile.display());
    assert!(outcome.text.starts_with('中'), "head lost");
    assert!(outcome.text.contains("TAILMARK"), "tail lost");
    assert!(outcome.text.contains(&marker), "got {:?}", outcome.text);
    let chars = outcome.text.chars().count();
    let expected = DEFAULT_OUTPUT_MAX_CHARS + marker.chars().count() + 1;
    assert!(
        chars >= expected && chars <= expected + 40,
        "chars={chars} expected~{expected}"
    );
}

#[tokio::test]
async fn a_timeout_kills_the_command_and_says_so() {
    let dir = sandbox("timeout");
    let outfile = dir.join("t001_c1.txt");
    let started = Instant::now();
    let outcome = bash::run(
        "sleep 30; echo late",
        &dir,
        &outfile,
        Duration::from_secs(1),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert!(outcome.killed, "timeout must set killed");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the timeout did not fire in time"
    );
    // Nothing was printed before the kill, so the tail stands alone (agent.Agent.tool_bash).
    assert_eq!(outcome.text, "[killed after 1s timeout]");
    let file = std::fs::read_to_string(&outfile).expect("output file");
    // The file holds the header and nothing else: the command never reached its `echo late`.
    assert_eq!(file, "$ sleep 30; echo late\n");
}

#[tokio::test]
async fn cancelling_kills_the_whole_tree_and_returns_no_text() {
    let dir = sandbox("cancel");
    let outfile = dir.join("t001_c1.txt");
    let pids_file = dir.join("pids.txt");
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let cwd = dir.clone();

    let task = tokio::spawn(async move {
        let options = bash::BashOptions::new(&cwd);
        bash::run(
            long_running_command(),
            &cwd,
            &outfile,
            Duration::from_secs(120),
            token,
            &options,
        )
        .await
    });

    // Wait until the command recorded the shell pid and the long-running grandchild's pid.
    let deadline = Instant::now() + Duration::from_secs(30);
    let pids = loop {
        if let Some(pids) = read_pids(&pids_file) {
            break pids;
        }
        assert!(Instant::now() < deadline, "the command never wrote pids.txt");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    for pid in &pids {
        assert!(pid_alive(*pid), "pid {pid} should be running before the cancel");
    }

    cancel.cancel();
    let result = task.await.expect("the run task did not panic");
    assert!(
        matches!(result, Err(BashFailure::Cancelled)),
        "a cancel must return Err(Cancelled)"
    );

    // Both the shell and its grandchild must be gone; `taskkill /T` is the only thing that reaches the tree here.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if pids.iter().all(|pid| !pid_alive(*pid)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "a pid survived the cancel: {:?}",
            pids.iter().filter(|pid| pid_alive(**pid)).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_file_over_four_megabytes_is_read_in_two_pieces() {
    let dir = sandbox("truncate-file");
    let outfile = dir.join("t001_c1.txt");
    let command = r#"printf 'START\n'; head -c 4200000 /dev/zero | tr '\0' 'a'; printf '\nEND\n'"#;
    let outcome = bash::run(
        command,
        &dir,
        &outfile,
        Duration::from_secs(120),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");
    assert_eq!(outcome.rc, 0);

    // The model's copy is bounded by the character budget...
    assert!(outcome.text.contains("chars truncated"), "model-level cut missing");
    assert!(outcome.text.chars().count() < DEFAULT_OUTPUT_MAX_CHARS + 500);

    // ...while the reader itself keeps 2 MB + marker + 2 MB, measured in bytes (agent.Agent.tool_bash).
    let size = std::fs::metadata(&outfile).expect("stat").len();
    assert!(
        size > FILE_READ_LIMIT,
        "the fixture must exceed {FILE_READ_LIMIT} bytes, got {size}"
    );
    let read = bash::read_output(&outfile, 100_000_000);
    let omitted = size - FILE_READ_LIMIT;
    assert!(
        read.contains(&format!("…[{omitted} bytes omitted here; full output: ")),
        "marker missing"
    );
    assert!(read.contains("START\n"), "head missing");
    assert!(read.ends_with("END\n"), "tail missing");
    let bytes_kept = read.len() as u64;
    assert!(bytes_kept < size, "the middle was not dropped");
    assert!(
        bytes_kept > FILE_READ_LIMIT - 1_000_000,
        "more than a little of the file was dropped"
    );
}

#[tokio::test]
async fn a_missing_cwd_is_created_like_the_python_version() {
    let dir = sandbox("cwd");
    let cwd = dir.join("deep").join("nested").join("work");
    assert!(!cwd.exists());
    let outfile = dir.join("t001_c1.txt");
    let outcome = bash::run(
        "echo ok > made.txt",
        &cwd,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert_eq!(outcome.rc, 0);
    assert!(cwd.is_dir(), "mkdir -p must have created the workdir");
    assert_eq!(std::fs::read_to_string(cwd.join("made.txt")).expect("made.txt"), "ok\n");
}

#[tokio::test]
async fn stdout_and_stderr_interleave_in_the_one_shared_file() {
    let dir = sandbox("interleave");
    let outfile = dir.join("t001_c1.txt");
    let command = "printf 'line1\\n'; printf 'line2\\n' >&2; printf 'line3\\n'; printf 'line4\\n' >&2";
    let outcome = bash::run(
        command,
        &dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert_eq!(outcome.rc, 0);
    // One file offset shared by both descriptors: the order is the order the child wrote.
    assert_eq!(
        std::fs::read_to_string(&outfile).expect("output file"),
        format!("$ {command}\nline1\nline2\nline3\nline4\n")
    );
    assert!(
        outcome.text.starts_with("line1\nline2\nline3\nline4\n[exit 0, "),
        "got {:?}",
        outcome.text
    );
    assert!(outcome.text.ends_with("s]"), "got {:?}", outcome.text);
}

#[tokio::test]
async fn read_output_honours_a_smaller_character_budget() {
    let dir = sandbox("read-budget");
    let outfile = dir.join("manual.txt");
    let mut body = String::from("$ manual\n");
    body.push_str(&"中".repeat(45_000));
    std::fs::write(&outfile, &body).expect("write fixture");

    let shown = bash::read_output(&outfile, 40_000);
    assert!(shown.starts_with("$ manual\n中"), "header kept, body from the start");
    assert!(shown.contains(&format!("…[5009 chars truncated; full output: {}]…", outfile.display())));
    // 40000 kept characters plus the marker — never a byte count.
    let chars = shown.chars().count();
    let marker = format!("…[5009 chars truncated; full output: {}]…", outfile.display());
    assert_eq!(chars, 40_000 + marker.chars().count() + 2);
}

#[test]
fn kill_tree_tolerates_a_pid_that_is_gone() {
    // `taskkill`/`kill` report ESRCH-style failures; upstream ignores them, so must we.
    bash::kill_tree(u32::MAX / 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// `shell_environment_policy`: `filter_env` (`shellenv.filter_env`) plus `FREEHAND_SESSION` after the filter
// (`agent.Agent.compact_context`).

/// `CARGO_MANIFEST_DIR` is set by cargo for every test process and inherited by the child, which makes it a stable
/// probe for "was this variable passed through?" — no `set_var` and no dependency on the host's real environment.
fn probe_command() -> &'static str {
    r#"printf '%s|%s|%s\n' "${CARGO_MANIFEST_DIR:-unset}" "${PATH:-unset}" "${FREEHAND_SESSION:-unset}""#
}

async fn probe(dir: &Path, name: &str, policy: Option<&serde_json::Value>, session: &Path) -> String {
    let outfile = dir.join(name);
    let options = bash::BashOptions {
        env_policy: policy,
        session,
        max_chars: DEFAULT_OUTPUT_MAX_CHARS,
    };
    let outcome = bash::run(
        probe_command(),
        dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &options,
    )
    .await
    .expect("not cancelled");
    // The body, without the `[exit …]` tail.
    outcome.text.lines().next().unwrap_or_default().to_string()
}

#[tokio::test]
async fn the_environment_policy_filters_the_child_and_then_the_session_is_injected() {
    let dir = sandbox("env-policy");
    let session = dir.join("session");

    // No policy: everything inherited, as `filter_env` returns early (`shellenv.filter_env`).
    let inherited = probe(&dir, "p0.txt", None, &session).await;
    assert!(
        !inherited.starts_with("unset|"),
        "the default must inherit: {inherited}"
    );
    assert!(
        inherited.ends_with(&format!("|{}", session.display())),
        "got {inherited}"
    );

    // `inherit: none` drops every inherited variable — but `FREEHAND_SESSION` is added afterwards, so it survives.
    let none = json!({"inherit": "none"});
    let empty = probe(&dir, "p1.txt", Some(&none), &session).await;
    assert!(
        empty.starts_with("unset|"),
        "inherit=none must drop CARGO_MANIFEST_DIR: {empty}"
    );
    assert!(
        empty.ends_with(&format!("|{}", session.display())),
        "FREEHAND_SESSION must be injected: {empty}"
    );

    // `inherit: core` keeps `PATH` (in `CORE_ENV`) and drops the rest.
    let core = json!({"inherit": "core"});
    let kept = probe(&dir, "p2.txt", Some(&core), &session).await;
    assert!(kept.starts_with("unset|"), "core must drop CARGO_MANIFEST_DIR: {kept}");
    assert!(!kept.contains("|unset|"), "core must keep PATH: {kept}");

    // An `exclude` pattern drops matching names (`fnmatch.fnmatchcase`, case-insensitive here).
    let excluded = json!({"exclude": ["cargo_*"]});
    let dropped = probe(&dir, "p3.txt", Some(&excluded), &session).await;
    assert!(
        dropped.starts_with("unset|"),
        "exclude must drop CARGO_MANIFEST_DIR: {dropped}"
    );
    assert!(dropped.ends_with(&format!("|{}", session.display())), "got {dropped}");

    // `include_only` keeps just the listed names, and the session is still injected after it.
    let only_path = json!({"include_only": ["PATH"]});
    let filtered = probe(&dir, "p4.txt", Some(&only_path), &session).await;
    assert!(
        filtered.starts_with("unset|"),
        "include_only must drop CARGO_MANIFEST_DIR: {filtered}"
    );
    assert!(filtered.ends_with(&format!("|{}", session.display())), "got {filtered}");
}

// ---------------------------------------------------------------------------------------------------------------------
// `tool_result`'s two numbers: the real duration, and the body length before the tail (`agent.Agent.tool_bash`).

#[tokio::test]
async fn duration_and_chars_describe_the_body_not_the_tail() {
    let dir = sandbox("duration-chars");
    let outfile = dir.join("t001_c1.txt");
    let outcome = bash::run(
        r#"printf 'abc\n中文'"#,
        &dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    // The model's slice is the body plus the tail...
    assert!(
        outcome.text.starts_with("abc\n中文\n[exit 0, "),
        "got {:?}",
        outcome.text
    );
    // ...while `chars` counts the body alone: `a b c \n 中 文` is six characters, and the tail adds none.
    assert_eq!(outcome.chars, 6, "chars must exclude the [exit …] tail");
    assert!(
        outcome.text.chars().count() > outcome.chars,
        "the tail is not part of chars: {:?}",
        outcome.text
    );
    // A real measurement, not a constant: the shell needs some wall-clock time but nowhere near the timeout.
    assert!(
        outcome.duration_s > 0.0 && outcome.duration_s < 30.0,
        "duration_s={}",
        outcome.duration_s
    );
    // The tail uses the same measurement, so the two never disagree: `[exit 0, {dur:.1}s]`.
    assert!(outcome.text.ends_with("s]"), "got {:?}", outcome.text);
}

// ---------------------------------------------------------------------------------------------------------------------
// A command that cannot be prepared is `tool_error` territory, not a normal `[exit 127]` result.

#[tokio::test]
async fn a_command_that_cannot_be_prepared_is_a_tool_failure() {
    let dir = sandbox("cannot-prepare");
    // A regular file where the workdir should be: `create_dir_all` fails exactly like Python's `mkdir`.
    let blocker = dir.join("not-a-dir");
    std::fs::write(&blocker, "x").expect("write the blocker");
    let outfile = dir.join("t001_c1.txt");

    let result = bash::run(
        "echo hi",
        &blocker,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await;

    match result {
        Err(BashFailure::Tool(message)) => {
            assert!(
                message.starts_with("bash: the tool call failed ("),
                "the error text is the tool-error form: {message}"
            );
            assert!(!message.contains("[exit 127"), "no fake exit tail: {message}");
        }
        other => panic!("a command that never started must be a tool failure, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// `tool_output_max_chars` comes from the caller (the config), not from a constant in this module.

#[tokio::test]
async fn the_character_budget_comes_from_the_caller() {
    let dir = sandbox("budget-from-caller");
    let outfile = dir.join("t001_c1.txt");
    let options = bash::BashOptions {
        env_policy: None,
        session: &dir,
        max_chars: 100,
    };
    let outcome = bash::run(
        r#"printf 'x%.0s' {1..500}; echo TAILMARK"#,
        &dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &options,
    )
    .await
    .expect("not cancelled");

    // 509 body characters, cut to the caller's 100: the marker is the only thing past that budget.
    let marker = format!("…[409 chars truncated; full output: {}]…", outfile.display());
    assert!(outcome.text.contains(&marker), "got {:?}", outcome.text);
    assert!(outcome.text.contains("TAILMARK"), "the tail of the budget must be kept");
    // A 100-character budget keeps 100 body characters; everything else is the (bounded) marker, so the result is
    // far smaller than the 509-character body it came from.
    assert!(
        outcome.text.chars().count() < outcome.chars,
        "the caller's budget must actually shrink the output"
    );
    assert!(
        outcome.text.chars().count() < 300,
        "a 100-character budget cannot produce {} characters",
        outcome.text.chars().count()
    );
    // `chars` stays the pre-truncation body length, like `agent.Agent.tool_bash`.
    assert_eq!(outcome.chars, 509);
}
