//! Child processes of the updater with a deadline (`managed.py` `timeout=600`/`30`, `tool_updates.py` `timeout=15`).
//!
//! Upstream runs `uv tool install` for at most 600 s, the staged launcher's `--version` for 30 s and a manager's
//! probe for 15 s, killing the child on overrun. Blocking `status()`/`output()` here would hang an update thread
//! forever on a stuck installer or wrapper, so every such call goes through [`output`], which kills the child at
//! the deadline and returns `ErrorKind::TimedOut`.

use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Output kept from either pipe; enough for an installer's or probe's text, while still draining the rest so the
/// child never blocks on a full pipe.
const OUTPUT_MAX: usize = 8 * 1024 * 1024;

/// Run `command` (stdin closed, stdout/stderr captured) and return its output, killing it if it outlives *timeout*.
pub(super) fn output(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    let program = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut out_pipe = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("child stdout was not piped"))?;
    let mut err_pipe = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("child stderr was not piped"))?;
    let out_reader = std::thread::spawn(move || read_bounded(&mut out_pipe));
    let err_reader = std::thread::spawn(move || read_bounded(&mut err_pipe));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // The readers are detached: a grandchild holding the pipe open must not turn the timeout
                    // into a hang. They finish when the pipe closes and are dropped either way.
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("{program} timed out after {}s", timeout.as_secs_f64()),
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(Output { status, stdout, stderr })
}

/// Read a pipe to EOF, keeping at most [`OUTPUT_MAX`] bytes and discarding the rest.
fn read_bounded(pipe: &mut dyn Read) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let room = OUTPUT_MAX.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..count.min(room)]);
            }
            Err(_) => break,
        }
    }
    kept
}

/// Run `command` like [`output`] and report only success, with the same timeout and kill rule.
pub(super) fn succeeded(command: &mut Command, timeout: Duration) -> bool {
    matches!(output(command, timeout), Ok(out) if out.status.success())
}
