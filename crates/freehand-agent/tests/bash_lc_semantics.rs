//! `A-M9-02` — `bash -lc` semantics on the real Windows host.
//!
//! The criterion asks that the same command behave the same way on WSL2 and on Windows. This half of the evidence is
//! the Windows half: the shell really is `bash -lc` (Git for Windows), the command really crosses the Windows command
//! line (`tokio::process::Command` quoting), and the four behaviours the criterion names are asserted, not observed:
//! quoting, pipelines, exit codes and environment variables.
//!
//! The WSL2 half of the comparison needs a WSL2 distribution. This machine has none (`wsl.exe --status` exits 50 and
//! `wsl.exe -l -q` lists nothing), so the cross-runtime equality is *not* claimed here — it stays with `A-M9-06`,
//! which records the missing environment. Nothing below is normalised away: the expected bytes are what bash printed.
//!
//! `bash::run` writes its output to a file and returns the body with the `$ command` header stripped. Reading the
//! returned text is therefore reading the real command output.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use freehand_agent::bash::{self, BashOptions, BashOutcome};
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// Several Git Bash startups at once occasionally trip MSYS2's shared-memory section (the same reason
/// `windows_bash.rs` serialises its shells). Serialising keeps a failure attributable to the code under test.
static BASH_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    BASH_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sandbox(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bash-lc").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create sandbox");
    dir
}

/// Run one command through the production path and return the outcome.
async fn run(dir: &Path, command: &str) -> BashOutcome {
    let outfile = dir.join("out.txt");
    let options = BashOptions::new(dir);
    bash::run(
        command,
        dir,
        &outfile,
        Duration::from_secs(60),
        CancellationToken::new(),
        &options,
    )
    .await
    .expect("the command must not be cancelled")
}

/// The body without the `[exit N, X.Xs]` tail, so an assertion is on the bytes bash printed. A command that printed
/// nothing produces only the tail, and its body is the empty string.
fn body(outcome: &BashOutcome) -> &str {
    let text = outcome.text.as_str();
    if text.starts_with('[') {
        return "";
    }
    text.rsplit_once("\n[").map(|(head, _)| head).unwrap_or(text)
}

// ---------------------------------------------------------------------------------------------------------------------
// Quoting: the command crosses three layers (Rust string → Windows command line → bash -lc), so each layer's escaping
// is checked with the characters that actually differ between them.

#[tokio::test]
async fn quoting_survives_the_windows_command_line_and_the_login_shell() {
    let _guard = serial();
    let dir = sandbox("quoting");

    // Double quotes keep one argument with a space; both quote styles reach bash intact through `Command::arg`.
    let outcome = run(&dir, r#"printf '%s|%s|%s\n' "a b" 'c d' "e'f""#).await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "a b|c d|e'f");

    // A backslash, a Windows-looking path and a dollar sign inside single quotes are literal bytes.
    let outcome = run(&dir, r#"printf '%s\n' 'C:\Program Files' '$HOME'"#).await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "C:\\Program Files\n$HOME");

    // Inside double quotes `\` before an ordinary character stays a backslash (bash only escapes $ ` " \ in "").
    let outcome = run(&dir, r#"printf '%s\n' "a\b""#).await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "a\\b");

    // An argument with unbalanced-looking quotes is only unbalanced to bash, not to the Windows parser.
    let outcome = run(&dir, r#"printf '%s\n' "it's a test""#).await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "it's a test");
}

// ---------------------------------------------------------------------------------------------------------------------
// Pipelines: each stage runs, the last stage's status is the status, and the data really flows.

#[tokio::test]
async fn a_pipeline_runs_every_stage_and_reports_the_last_status() {
    let _guard = serial();
    let dir = sandbox("pipeline");

    let outcome = run(&dir, "printf 'b\\na\\n' | sort | tr a-z A-Z").await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "A\nB");

    // Three stages, one of which filters: two lines survive.
    let outcome = run(&dir, "printf 'x\\ny\\nz\\n' | grep -v y | wc -l | tr -d ' '").await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "2");

    // No `pipefail` in a plain `-lc` shell: the status is the last command's, so both of these are 0 / 1.
    let outcome = run(&dir, "false | true").await;
    assert_eq!(
        outcome.rc, 0,
        "without pipefail the last stage decides: {:?}",
        outcome.text
    );
    let outcome = run(&dir, "true | false").await;
    assert_eq!(outcome.rc, 1, "a failing last stage must fail: {:?}", outcome.text);

    // `set -o pipefail` changes that inside the command, which proves the shell option is live.
    let outcome = run(&dir, "set -o pipefail; false | true").await;
    assert_eq!(
        outcome.rc, 1,
        "pipefail must surface the first failing stage: {:?}",
        outcome.text
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// Exit codes: reported as the process status, including the "command not found" convention.

#[tokio::test]
async fn exit_codes_are_reported_verbatim() {
    let _guard = serial();
    let dir = sandbox("exit-codes");

    let outcome = run(&dir, "exit 7").await;
    assert_eq!(outcome.rc, 7);
    assert!(outcome.text.starts_with("[exit 7, "), "got {:?}", outcome.text);

    let outcome = run(&dir, "command_that_does_not_exist_9f3a").await;
    assert_eq!(outcome.rc, 127, "a missing command must be 127: {:?}", outcome.text);

    let outcome = run(&dir, "exit 0").await;
    assert_eq!(outcome.rc, 0);

    // `-lc` is not `-e`: a failing subshell does not stop the rest of the command.
    let outcome = run(&dir, "(exit 3); printf 'continued\\n'").await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "continued");

    // `&&`/`||` see the real status too.
    let outcome = run(&dir, "false && echo no || echo yes").await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "yes");
}

// ---------------------------------------------------------------------------------------------------------------------
// Environment: what the policy sets reaches the login shell, and the session variable is added after the filter.

#[tokio::test]
async fn policy_environment_reaches_the_login_shell() {
    let _guard = serial();
    let dir = sandbox("environment");
    let outfile = dir.join("out.txt");

    let policy = json!({
        "set": {"FH_LC_VALUE": "hello world", "FH_LC_NUM": 42},
    });
    let options = BashOptions {
        env_policy: Some(&policy),
        session: &dir,
        max_chars: bash::DEFAULT_OUTPUT_MAX_CHARS,
    };
    let outcome = bash::run(
        r#"printf '%s|%s\n' "$FH_LC_VALUE" "$FH_LC_NUM""#,
        &dir,
        &outfile,
        Duration::from_secs(60),
        CancellationToken::new(),
        &options,
    )
    .await
    .expect("not cancelled");
    assert_eq!(outcome.rc, 0);
    // `str(42)` is `"42"` (the Python policy renders numbers through `str()`).
    assert_eq!(body(&outcome), "hello world|42");

    // `FREEHAND_SESSION` is appended after the filter, so a policy that inherits nothing still gets it.
    let narrow = json!({"inherit": "none", "set": {"FH_ONLY": "kept"}});
    let options = BashOptions {
        env_policy: Some(&narrow),
        session: &dir,
        max_chars: bash::DEFAULT_OUTPUT_MAX_CHARS,
    };
    let outcome = bash::run(
        r#"printf '%s|%s|%s\n' "$FH_ONLY" "${FH_LC_VALUE-unset}" "$FREEHAND_SESSION""#,
        &dir,
        &outfile,
        Duration::from_secs(60),
        CancellationToken::new(),
        &options,
    )
    .await
    .expect("not cancelled");
    assert_eq!(outcome.rc, 0);
    let text = body(&outcome).to_string();
    let fields: Vec<&str> = text.split('|').collect();
    assert_eq!(fields.len(), 3, "got {text:?}");
    assert_eq!(fields[0], "kept");
    assert_eq!(fields[1], "unset", "a filtered variable must not leak: {text:?}");
    assert_eq!(
        fields[2],
        dir.to_string_lossy(),
        "FREEHAND_SESSION must be the session directory"
    );

    // stdin is `Stdio::null()`, so a command that reads gets EOF at once instead of hanging on the console.
    let outcome = run(&dir, "cat").await;
    assert_eq!(outcome.rc, 0);
    assert_eq!(body(&outcome), "");
}
