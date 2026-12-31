//! `A-M9-04` — the session lock across *two processes*, not two handles in one process.
//!
//! `lock.rs`'s unit test holds two guards in one process. That proves the primitive refuses a second handle, but the
//! criterion is about "two ends at once", and the Windows implementation is `LockFileEx` — a mandatory, per-handle
//! lock. Whether it really excludes a *second process* is exactly what must be measured, not inferred.
//!
//! The two processes here are real `freehand-session` test binaries: the test binary re-executes itself
//! (`std::env::current_exe`) with `--exact <helper> --include-ignored`, so the second process runs the same `lock::acquire`
//! code path and holds the lock on the same session directory. The helper reports readiness through a file because
//! "it acquired the lock" is not observable from outside; the parent then probes the lock three ways:
//!
//! 1. `lock::busy` — an independent shared probe must report "held";
//! 2. `lock::try_acquire` — must be refused with `WouldBlock`;
//! 3. `lock::acquire(…, timeout)` — must time out with `TimedOut` after the deadline.
//!
//! When the helper exits, the lock must become takeable again. That is the whole semantic: one writer at a time, and
//! the lock dies with its holder.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use freehand_session::lock;
use freehand_session::paths::session_lock_in;

/// The helper test name. `--exact` needs the full name; it is a top-level `#[test]`, so the name is the function.
const HELD_HELPER: &str = "session_lock_helper_holds_the_lock";
const PROBE_HELPER: &str = "session_lock_helper_tries_once";

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("session-lock").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

fn self_exe() -> PathBuf {
    std::env::current_exe().expect("current exe")
}

/// Start this binary as the named helper test, with the helper's variables in the child environment. The helper
/// tests carry `#[ignore]`, so a plain `cargo test` run does not execute them; the child re-enables them with
/// `--include-ignored` and is selected by `--exact` alone.
fn helper(name: &str, session: &Path, home: &Path, files: &[(&str, &Path)]) -> Child {
    let mut command = Command::new(self_exe());
    command
        .args(["--exact", name, "--include-ignored", "--nocapture"])
        .env("FH_LOCK_SESSION", session)
        .env("FH_LOCK_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in files {
        command.env(key, value);
    }
    command.spawn().expect("spawn the helper process")
}

fn wait_for_file(path: &Path, deadline: Instant, what: &str) {
    loop {
        if path.is_file() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the helper never signalled {what} ({})",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_exit(mut child: Child, deadline: Instant, what: &str) {
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            assert!(status.success(), "the helper ({what}) exited with {status}");
            return;
        }
        assert!(Instant::now() < deadline, "the helper ({what}) did not exit in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Let a helper that is waiting for its stop file finish, so no test leaves a process holding the lock.
fn stop_helper(mut child: Child, stop: &Path) {
    let _ = std::fs::write(stop, b"stop");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(_status) = child.try_wait().expect("try_wait") {
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Process 1 holds the lock; process 2 is refused three ways; when process 1 exits, the lock is free again.
#[test]
fn a_second_process_is_refused_while_the_first_holds_the_session_lock() {
    let dir = scratch("refused");
    let session = dir.join("session");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).expect("create home");
    let ready = dir.join("ready.txt");
    let stop = dir.join("stop.txt");

    let child = helper(
        HELD_HELPER,
        &session,
        &home,
        &[("FH_LOCK_READY", &ready), ("FH_LOCK_STOP", &stop)],
    );
    wait_for_file(&ready, Instant::now() + Duration::from_secs(60), "it holds the lock");

    // The lock file really exists where the session contract says it does.
    let lock_file = session_lock_in(&session, &home);
    assert!(
        lock_file.is_file(),
        "the lock file must be created: {}",
        lock_file.display()
    );

    // 1. Independent probe: a shared lock attempt sees the exclusive holder.
    assert!(
        lock::busy(&lock_file).expect("busy"),
        "busy() must see the other process's exclusive lock"
    );

    // 2. Non-blocking acquire: refused, and the refusal names the right kind of failure.
    let refused = lock::try_acquire_in(&session, &home).expect_err("a second process must not acquire the session");
    assert_eq!(refused.kind(), io::ErrorKind::WouldBlock, "got {refused:?}");

    // 3. Bounded acquire: waits the whole deadline, then reports a timeout — never a spurious success.
    let started = Instant::now();
    let timed_out = lock::acquire_in(&session, &home, 200).expect_err("the waiting acquire must time out");
    assert_eq!(timed_out.kind(), io::ErrorKind::TimedOut, "got {timed_out:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "the deadline was not honoured"
    );

    // The holder is still alive after all three refusals (a refused probe must not disturb it).
    assert!(ready.is_file());

    // Hold ends with the process: once it exits, the same session is takeable.
    stop_helper(child, &stop);
    let and_then = lock::acquire_in(&session, &home, 1_000).expect("the lock must be free after its holder exits");
    assert!(
        lock::busy(&lock_file).expect("busy"),
        "the parent now holds it, so busy() must report held"
    );
    drop(and_then);
    assert!(
        !lock::busy(&lock_file).expect("busy"),
        "the lock must be free again after the guard is dropped"
    );
}

/// The mirror image: the parent holds the lock *first* and a freshly started process is refused. This rules out a
/// test where "refused" came from the ordering of the two helpers rather than from the lock.
#[test]
fn a_freshly_started_process_is_refused_while_the_parent_holds_the_lock() {
    let dir = scratch("mirror");
    let session = dir.join("session");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).expect("create home");
    let result = dir.join("result.txt");

    let held = lock::acquire_in(&session, &home, 0).expect("the parent acquires the lock");

    let child = helper(PROBE_HELPER, &session, &home, &[("FH_LOCK_RESULT", &result)]);
    wait_for_exit(child, Instant::now() + Duration::from_secs(60), "probe");

    let reported = std::fs::read_to_string(&result).expect("the probe must report its result");
    assert_eq!(
        reported.trim(),
        "would-block",
        "a second process opening the same session must be refused, got {reported:?}"
    );

    // The parent's hold is untouched by the refused child.
    assert!(lock::busy(&session_lock_in(&session, &home)).expect("busy"));
    drop(held);
}

// ---------------------------------------------------------------------------------------------------------------------
// Helpers: started by the tests above with `--exact <name> --include-ignored`. They are not tests of the lock, they
// *are* the second process, so they stay ignored in a plain `cargo test` run.

/// Hold the session lock until the stop file appears, after writing the ready file.
#[test]
#[ignore = "re-exec helper: driven by the session_lock tests with --exact --include-ignored"]
fn session_lock_helper_holds_the_lock() {
    let session = PathBuf::from(std::env::var("FH_LOCK_SESSION").expect("FH_LOCK_SESSION"));
    let home = PathBuf::from(std::env::var("FH_LOCK_HOME").expect("FH_LOCK_HOME"));
    let ready = PathBuf::from(std::env::var("FH_LOCK_READY").expect("FH_LOCK_READY"));
    let stop = PathBuf::from(std::env::var("FH_LOCK_STOP").expect("FH_LOCK_STOP"));

    let guard = lock::acquire_in(&session, &home, 0).expect("the first process must acquire the session lock");
    std::fs::write(&ready, std::process::id().to_string()).expect("write ready");

    let deadline = Instant::now() + Duration::from_secs(120);
    while !stop.is_file() {
        assert!(Instant::now() < deadline, "helper waited too long for the stop file");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(guard);
}

/// Try once, never wait: report `would-block` / `acquired` / `error: <kind>` to the result file.
#[test]
#[ignore = "re-exec helper: driven by the session_lock tests with --exact --include-ignored"]
fn session_lock_helper_tries_once() {
    let session = PathBuf::from(std::env::var("FH_LOCK_SESSION").expect("FH_LOCK_SESSION"));
    let home = PathBuf::from(std::env::var("FH_LOCK_HOME").expect("FH_LOCK_HOME"));
    let result = PathBuf::from(std::env::var("FH_LOCK_RESULT").expect("FH_LOCK_RESULT"));

    let report = match lock::try_acquire_in(&session, &home) {
        Ok(guard) => {
            drop(guard);
            "acquired".to_string()
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => "would-block".to_string(),
        Err(error) => format!("error: {:?}", error.kind()),
    };
    std::fs::write(&result, report).expect("write result");
}
