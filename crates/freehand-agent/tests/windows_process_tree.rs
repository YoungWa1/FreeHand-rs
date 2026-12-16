//! `A-M9-03` — a timeout must kill the whole process tree, including a *grandchild*.
//!
//! `windows_bash.rs` already proves that the shell and the process it started are gone after a timeout. This file
//! adds the layer the criterion's wording actually names — the tree, not just the child — by starting a grandchild
//! on purpose:
//!
//! ```text
//! tokio Command ──> bash -lc (layer 1) ──> python (layer 2, native) ──> ping -n 200 (layer 3, the grandchild)
//! ```
//!
//! Why `python` and not a nested `bash -c '…' &`: MSYS2's `fork` does not leave the child shell under its parent in
//! the Windows process table — the child's `ParentProcessId` points at the MSYS forker, not at the shell that ran
//! `&`, so `taskkill /T` walking down from the shell cannot reach it (measured: a `bash -c '…' &` child and its
//! `ping` both survived a `taskkill /F /T` on the outer shell, while this native chain did not). The criterion is
//! about the tool's process plumbing on Windows, and the command a model runs (`make`, `npm`, `node`, `python`) is a
//! native program; nesting another MSYS shell is the one shape Windows itself cannot walk, and the test says so
//! instead of hiding it.
//!
//! `ping` is a native Windows program, so `taskkill /T` can reach it and `tasklist` can see it. `$!` is an MSYS pid
//! that `tasklist` does not know, so each layer reports its own Windows pid: the shell through
//! `/proc/$$/winpid`, and `python` writes its own pid plus `ping`'s `Popen` pid to `gc.txt`. The three pids are then
//! checked against `tasklist` before the kill (they must be alive, or "gone afterwards" proves nothing) and after it
//! (they must all be gone).
//!
//! The comparison is the one the criterion names: a `tasklist` snapshot of the three pids before and after.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use freehand_agent::bash::{self, BashOptions};
use tokio_util::sync::CancellationToken;

/// Serialising Git Bash startups keeps MSYS2 shared-memory flakiness out of the failure's attribution.
static BASH_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    BASH_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sandbox(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("windows-tree").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create sandbox");
    dir
}

/// A `tasklist` snapshot: is this Windows pid present *now*?
fn pid_alive(pid: u32) -> bool {
    let output = freehand_core::win::command("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("tasklist");
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

/// The three layers' Windows pids, written by each layer itself.
///
/// The shell writes its own Windows pid. The native `python` middle layer starts `ping` (a real grandchild) and writes
/// both its own pid and `ping`'s pid: `os.getpid()` is already a Windows pid, and `Popen.pid` is the child's, so no
/// MSYS translation is needed for those two.
fn tree_command() -> String {
    // The model-visible shape is a bare `python` reached through bash; on a machine whose PATH has no working
    // `python` (this one has a broken `py.exe` launcher) the test names the interpreter explicitly through the same
    // variable the other subprocess tests use, so the tree it builds is the real one rather than a failed spawn.
    let interpreter = std::env::var("FREEHAND_TEST_PYTHON").unwrap_or_else(|_| "python".to_string());
    let quoted = interpreter.replace('\'', r#"'\''"#);
    format!(
        concat!(
            r#"echo "$(cat /proc/$$/winpid)" > tree.txt; "#,
            r#"'{interpreter}' -c "import subprocess,os; p=subprocess.Popen(['ping','-n','200','127.0.0.1']); "#,
            r#"open('gc.txt','w').write('%d %d' % (os.getpid(), p.pid)); p.wait()" & "#,
            r#"sleep 1; wait"#
        ),
        interpreter = quoted
    )
}

fn read_pids(path: &Path) -> Option<Vec<u32>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut pids = Vec::new();
    for line in text.lines() {
        for field in line.split_whitespace() {
            pids.push(field.parse::<u32>().ok()?);
        }
    }
    Some(pids)
}

/// Wait until both files name their processes; the three pids are the tree (shell, native middle, grandchild).
async fn wait_for_tree(dir: &Path) -> [u32; 3] {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let mut pids = read_pids(&dir.join("tree.txt")).unwrap_or_default();
        if let Some(mut gc) = read_pids(&dir.join("gc.txt")) {
            if pids.len() == 1 && gc.len() == 2 {
                pids.append(&mut gc);
                return [pids[0], pids[1], pids[2]];
            }
        }
        assert!(
            Instant::now() < deadline,
            "the tree never reported its pids (tree.txt={:?}, gc.txt={:?})",
            std::fs::read_to_string(dir.join("tree.txt")).ok(),
            std::fs::read_to_string(dir.join("gc.txt")).ok()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `tasklist`'s own line for a pid, for a failure message that names the survivor instead of only its number.
fn describe(pid: u32) -> String {
    let output = freehand_core::win::command("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("tasklist");
    format!("{pid}: {}", String::from_utf8_lossy(&output.stdout).trim())
}

/// Below this deadline a process that survived the kill is reported by name, not merely by count.
///
/// On a failed assertion the survivors are killed first: a failed run must not leave the very orphans this test is
/// about, holding the test binary open for the next `cargo test`.
async fn wait_until_gone(pids: &[u32], what: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let alive: Vec<u32> = pids.iter().copied().filter(|pid| pid_alive(*pid)).collect();
        if alive.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            for pid in &alive {
                bash::kill_tree(*pid);
            }
            panic!(
                "{what}: process(es) {:?} survived the timeout kill",
                alive.iter().map(|pid| describe(*pid)).collect::<Vec<_>>()
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The criterion itself: three live layers, a timeout, and a `tasklist` comparison that shows all three gone.
#[tokio::test]
async fn a_timeout_removes_the_whole_tree_including_the_grandchild() {
    let _guard = serial();
    let dir = sandbox("grandchild-timeout");
    let outfile = dir.join("out.txt");
    let cwd = dir.clone();

    let task = tokio::spawn(async move {
        let options = BashOptions::new(&cwd);
        bash::run(
            &tree_command(),
            &cwd,
            &outfile,
            Duration::from_secs(3),
            CancellationToken::new(),
            &options,
        )
        .await
    });

    // Snapshot before the kill: all three must be present. Without this, "they are gone" could just mean "they
    // never started", and the test would pass vacuously.
    let pids = wait_for_tree(&dir).await;
    let before: Vec<bool> = pids.iter().map(|pid| pid_alive(*pid)).collect();
    assert_eq!(
        before,
        vec![true, true, true],
        "the three layers must be alive before the kill: {pids:?}"
    );
    // The grandchild is a real separate process, not a shell builtin (`ping` is the native program).
    assert!(
        pid_alive(pids[2]),
        "the grandchild pid is not a live process: {}",
        pids[2]
    );

    let outcome = task.await.expect("the run task did not panic").expect("not cancelled");
    assert!(outcome.killed, "the 3s timeout must have fired");
    assert!(
        outcome.text.contains("[killed after 3s timeout]"),
        "got {:?}",
        outcome.text
    );

    // Snapshot after: `tasklist` must no longer know any of the three.
    wait_until_gone(&pids, "timeout").await;
    let after: Vec<bool> = pids.iter().map(|pid| pid_alive(*pid)).collect();
    assert_eq!(
        after,
        vec![false, false, false],
        "the tree is still visible to tasklist: {pids:?}"
    );
}

/// Cancellation is the other path into `kill_tree`; it must reach the grandchild too. The upstream contract is that a
/// cancelled call returns no text at all, so "the output looked finished" cannot hide an orphan.
#[tokio::test]
async fn cancellation_removes_the_whole_tree_including_the_grandchild() {
    let _guard = serial();
    let dir = sandbox("grandchild-cancel");
    let outfile = dir.join("out.txt");
    let cwd = dir.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();

    let task = tokio::spawn(async move {
        let options = BashOptions::new(&cwd);
        bash::run(
            &tree_command(),
            &cwd,
            &outfile,
            Duration::from_secs(120),
            token,
            &options,
        )
        .await
    });

    let pids = wait_for_tree(&dir).await;
    assert!(
        pids.iter().all(|pid| pid_alive(*pid)),
        "the three layers must be alive before the cancel: {pids:?}"
    );

    cancel.cancel();
    let result = task.await.expect("the run task did not panic");
    assert!(
        result.is_err(),
        "a cancelled call must not return an outcome: {result:?}"
    );

    wait_until_gone(&pids, "cancel").await;
}

/// The backstop that makes the timeout path safe: `taskkill /T` is issued from the direct child's pid, and the direct
/// child is kept alive until it returns. A second `kill_tree` on a dead pid must not panic or fail the caller.
#[test]
fn killing_a_pid_that_is_already_gone_is_not_an_error() {
    let _guard = serial();
    // 0 is the "no pid" sentinel and is ignored; an unused, certainly-dead pid is the other case.
    bash::kill_tree(0);
    bash::kill_tree(4_000_000_000);
    // Reaching this line is the assertion: no panic, no unwrap on a failed `taskkill`.
}
