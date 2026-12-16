//! `A-M9-03` / `A-M9-02` on Windows: the process tree, the shell lookup order, and the decoder.
//!
//! Everything here runs the real `bash` from Git for Windows. The point of the module is the process plumbing, and
//! a mock cannot tell us whether `taskkill /F /T` reached the grandchild — so the tests start a grandchild on
//! purpose, read its *Windows* pid (`/proc/<msys pid>/winpid`, the mapping MSYS2 provides) and then ask `tasklist`
//! whether it is gone.
//!
//! A note on why the pids are read from `/proc`: `$!` is an MSYS pid, which `tasklist` does not know, and the two
//! numbers are unrelated. Reading `winpid` is the only way to make "the grandchild is gone" an assertion instead of
//! a guess.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose
#![cfg(windows)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use freehand_agent::bash::{self, BashFailure};
use tokio_util::sync::CancellationToken;

/// MSYS2 occasionally cannot create its shared-memory section when several Git Bash processes start at once (ledger
/// #80 ⑥). Serialising this file's shell startups keeps the failures attributable to the code under test.
static BASH_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    BASH_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sandbox(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("windows-bash").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create sandbox");
    dir
}

/// Is a *Windows* pid still running? `tasklist` is used rather than a hand-rolled `OpenProcess` so a zombie that
/// the kernel still reports is visible too — the same check `A-M9-03` names.
fn pid_alive(pid: u32) -> bool {
    let output = freehand_core::win::command("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("tasklist");
    // A live process is `"bash.exe","48172",…`; the localized "no tasks" line never contains the pid in quotes.
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

/// The shell's pid and one long-running grandchild's pid, both as Windows pids, then `wait` so the tree stays alive.
///
/// `ping -n 120` is a native Windows process, so `taskkill /T` can reach it; a shell builtin would not be a separate
/// process at all and the test would pass vacuously.
fn tree_command() -> &'static str {
    concat!(
        r#"echo "$$ $(cat /proc/$$/winpid)" > pids.txt; "#,
        r#"ping -n 120 127.0.0.1 & p=$!; sleep 0.2; "#,
        r#"echo "$p $(cat /proc/$p/winpid)" >> pids.txt; wait"#
    )
}

fn read_pids(path: &Path) -> Option<[u32; 2]> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut pids = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let _msys = fields.next()?;
        pids.push(fields.next()?.parse::<u32>().ok()?);
    }
    match pids.as_slice() {
        [shell, grandchild] => Some([*shell, *grandchild]),
        _ => None,
    }
}

async fn wait_for_pids(path: &Path) -> [u32; 2] {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(pids) = read_pids(path) {
            return pids;
        }
        assert!(Instant::now() < deadline, "the command never wrote pids.txt");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `A-M9-03`: after a timeout neither the shell nor the process it started may survive.
#[tokio::test]
async fn a_timeout_kills_the_grandchild_too() {
    let _guard = serial();
    let dir = sandbox("timeout-grandchild");
    let outfile = dir.join("t001_c1.txt");
    let pids_file = dir.join("pids.txt");
    let cwd = dir.clone();

    let task = tokio::spawn(async move {
        let options = bash::BashOptions::new(&cwd);
        bash::run(
            tree_command(),
            &cwd,
            &outfile,
            Duration::from_secs(2),
            CancellationToken::new(),
            &options,
        )
        .await
    });

    // Both processes exist before the timeout fires; otherwise "it is gone afterwards" would prove nothing.
    let pids = wait_for_pids(&pids_file).await;
    assert!(
        pid_alive(pids[0]) && pid_alive(pids[1]),
        "the tree must be alive before the kill: {pids:?}"
    );

    let outcome = task.await.expect("the run task did not panic").expect("not cancelled");
    assert!(outcome.killed, "the 2s timeout must have fired");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if pids.iter().all(|pid| !pid_alive(*pid)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "a process survived the timeout kill: {:?}",
            pids.iter().filter(|pid| pid_alive(**pid)).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The timeout path reports itself, and reports the *whole* number of seconds the caller asked for (`agent.Agent.tool_bash`,
/// `1556`): nothing about the command's output is handed over as if it were complete.
#[tokio::test]
async fn a_timeout_is_reported_as_killed_with_the_requested_second_count() {
    let _guard = serial();
    let dir = sandbox("timeout-tail");
    let outfile = dir.join("t001_c1.txt");
    let started = Instant::now();

    let outcome = bash::run(
        "sleep 30; echo late",
        &dir,
        &outfile,
        Duration::from_secs(3),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert!(outcome.killed);
    assert_eq!(outcome.text, "[killed after 3s timeout]");
    // The exit code is deliberately not asserted: `taskkill /F` leaves `1` (or, through the non-Unix path, `-1`),
    // and upstream records the same non-portable number for a Windows kill (ledger #76).
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "the timeout did not fire in time: {:?}",
        started.elapsed()
    );
}

/// Timeout boundary, inside: a command that finishes before the limit is an ordinary result, not a kill.
#[tokio::test]
async fn a_command_that_finishes_before_the_limit_is_not_killed() {
    let _guard = serial();
    let dir = sandbox("timeout-inside");
    let outfile = dir.join("t001_c1.txt");

    let outcome = bash::run(
        "sleep 0.2; echo done",
        &dir,
        &outfile,
        Duration::from_secs(5),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert!(!outcome.killed);
    assert_eq!(outcome.rc, 0);
    assert!(outcome.text.starts_with("done\n[exit 0, "), "got {:?}", outcome.text);
}

/// Timeout boundary, outside: a command still running one second past a one-second limit is killed.
#[tokio::test]
async fn a_command_past_the_limit_is_killed_at_the_limit() {
    let _guard = serial();
    let dir = sandbox("timeout-outside");
    let outfile = dir.join("t001_c1.txt");
    let started = Instant::now();

    let outcome = bash::run(
        "echo started; sleep 20; echo too-late",
        &dir,
        &outfile,
        Duration::from_secs(1),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert!(outcome.killed, "a 20s command under a 1s limit must be killed");
    assert!(started.elapsed() < Duration::from_secs(15), "kill took too long");
    // What ran before the kill is still shown; the tail says why it stopped (`agent.Agent.tool_bash`).
    assert!(outcome.text.starts_with("started\n"), "got {:?}", outcome.text);
    assert!(
        outcome.text.ends_with("[killed after 1s timeout]"),
        "got {:?}",
        outcome.text
    );
}

/// `A-M9-09`-adjacent: cancellation kills the tree as a timeout does, and returns no text at all (`agent.Agent.tool_bash`).
#[tokio::test]
async fn cancelling_kills_the_grandchild_and_returns_no_text() {
    let _guard = serial();
    let dir = sandbox("cancel-grandchild");
    let outfile = dir.join("t001_c1.txt");
    let pids_file = dir.join("pids.txt");
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let cwd = dir.clone();

    let task = tokio::spawn(async move {
        let options = bash::BashOptions::new(&cwd);
        bash::run(
            tree_command(),
            &cwd,
            &outfile,
            Duration::from_secs(120),
            token,
            &options,
        )
        .await
    });

    let pids = wait_for_pids(&pids_file).await;
    assert!(
        pid_alive(pids[0]) && pid_alive(pids[1]),
        "the tree must be alive before the cancel: {pids:?}"
    );

    cancel.cancel();
    let result = task.await.expect("the run task did not panic");
    assert!(matches!(result, Err(BashFailure::Cancelled)), "got {result:?}");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if pids.iter().all(|pid| !pid_alive(*pid)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "a process survived the cancel: {:?}",
            pids.iter().filter(|pid| pid_alive(**pid)).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The output file is decoded as UTF-8 with replacement, exactly like `errors="replace"` (`agent.Agent.tool_bash`): three
/// illegal bytes become three U+FFFD and nothing panics.
#[tokio::test]
async fn illegal_utf8_is_replaced_and_never_panics() {
    let _guard = serial();
    let dir = sandbox("illegal-utf8");
    let outfile = dir.join("t001_c1.txt");

    let outcome = bash::run(
        r#"printf '\377\376\303'"#,
        &dir,
        &outfile,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");

    assert_eq!(outcome.rc, 0);
    assert_eq!(
        outcome.text.matches('\u{FFFD}').count(),
        3,
        "every illegal byte must be replaced: {:?}",
        outcome.text
    );
    // The same reader is used for the file the model is pointed at, and must not panic there either.
    let read = bash::read_output(&outfile, 1_000_000);
    assert_eq!(
        read.matches('\u{FFFD}').count(),
        3,
        "read_output panicked or lost the replacement: {read:?}"
    );

    // A valid multi-byte sequence in the middle is decoded as itself, not replaced.
    let clean = dir.join("t001_c2.txt");
    let outcome = bash::run(
        r#"printf '中文\xff'"#,
        &dir,
        &clean,
        Duration::from_secs(30),
        CancellationToken::new(),
        &bash::BashOptions::new(&dir),
    )
    .await
    .expect("not cancelled");
    assert!(outcome.text.starts_with("中文\u{FFFD}\n"), "got {:?}", outcome.text);
}

// ---------------------------------------------------------------------------------------------------------------------
// `find_bash()` order: `FREEHAND_BASH` → Git for Windows → `PATH`, then the upstream `sh`/`bash` fallback.

fn env_map(pairs: Vec<(&'static str, OsString)>) -> impl Fn(&str) -> Option<OsString> {
    move |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    }
}

fn existing(paths: Vec<PathBuf>) -> impl Fn(&Path) -> bool {
    move |candidate: &Path| paths.iter().any(|path| path.as_path() == candidate)
}

/// 1. `FREEHAND_BASH` wins, even when Git for Windows is installed and on `PATH`.
#[test]
fn freehand_bash_overrides_every_other_location() {
    let explicit = PathBuf::from(r"C:\custom\bash.exe");
    let getenv = env_map(vec![
        ("FREEHAND_BASH", OsString::from(r"C:\custom\bash.exe")),
        ("PATH", OsString::from(r"C:\path-bin")),
    ]);
    let is_file = existing(vec![
        explicit.clone(),
        PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
        PathBuf::from(r"C:\path-bin\bash.exe"),
    ]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(explicit));
}

/// A verbatim `FREEHAND_BASH` (`\\?\C:\…`) is still that program, not a different string that fails `is_file`.
#[test]
fn freehand_bash_may_be_spelled_with_the_verbatim_prefix() {
    let plain = PathBuf::from(r"C:\custom\bash.exe");
    let getenv = env_map(vec![("FREEHAND_BASH", OsString::from(r"\\?\C:\custom\bash.exe"))]);
    let is_file = existing(vec![plain.clone()]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(plain));
}

/// A `FREEHAND_BASH` that does not exist does not shadow a working install.
#[test]
fn a_stale_freehand_bash_falls_through_to_git() {
    let git = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
    let getenv = env_map(vec![("FREEHAND_BASH", OsString::from(r"C:\gone\bash.exe"))]);
    let is_file = existing(vec![git.clone()]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(git));
}

/// 2. With no override and no `PATH` entry, Git for Windows' install directory is the answer.
#[test]
fn the_git_install_location_is_used_when_bash_is_not_on_path() {
    let git = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
    let getenv = env_map(vec![("PATH", OsString::from(r"C:\empty-bin"))]);
    let is_file = existing(vec![git.clone()]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(git));

    // The per-user install (`%LOCALAPPDATA%\Programs\Git\…`) is searched too.
    let local = PathBuf::from(r"C:\Users\Ada\AppData\Local\Programs\Git\bin\bash.exe");
    let getenv = env_map(vec![
        ("PATH", OsString::from(r"C:\empty-bin")),
        ("LOCALAPPDATA", OsString::from(r"C:\Users\Ada\AppData\Local")),
    ]);
    let is_file = existing(vec![local.clone()]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(local));
}

/// 3. `PATH` is the last source, and the Windows extensions are tried.
#[test]
fn path_is_the_last_resort() {
    let from_path = PathBuf::from(r"C:\tools\bin\bash.exe");
    let getenv = env_map(vec![("PATH", OsString::from(r"C:\first;C:\tools\bin"))]);
    let is_file = existing(vec![from_path.clone()]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(from_path));
}

/// 4. Nothing anywhere: the literal `bash` is used, as `agent.Agent.out_path` falls back, and the spawn error carries the
///
/// same `bash: the tool call failed (...)` form. No invented "bash not found" sentence.
#[test]
fn with_no_bash_at_all_the_literal_name_is_used() {
    let getenv = env_map(Vec::new());
    let is_file = existing(Vec::new());
    assert_eq!(bash::locate_bash(&getenv, &is_file), None);
    assert_eq!(bash::locate_shell(&getenv, &is_file), PathBuf::from("bash"));
}

/// `sh` is the middle step: bash missing but `sh` on `PATH` yields the `sh` path, and only then `bash`.
#[test]
fn sh_is_tried_between_bash_and_the_literal_fallback() {
    let sh = PathBuf::from(r"C:\tools\bin\sh.exe");
    let getenv = env_map(vec![("PATH", OsString::from(r"C:\tools\bin"))]);
    let is_file = existing(vec![sh.clone()]);
    assert_eq!(bash::locate_shell(&getenv, &is_file), sh);
}

/// The environment variable upstream does not have is documented as the first thing checked, not as a hidden one.
#[test]
fn the_override_variable_is_named_freehand_bash() {
    assert_eq!(bash::BASH_ENV, "FREEHAND_BASH");
}

/// An empty override counts as unset, like every other `or` in this port.
#[test]
fn an_empty_override_is_ignored() {
    let git = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
    let getenv = env_map(vec![("FREEHAND_BASH", OsString::new())]);
    let is_file = existing(vec![git.clone()]);
    assert_eq!(bash::locate_bash(&getenv, &is_file), Some(git));
}
