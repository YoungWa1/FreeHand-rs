//! 正在运行的 `!command` shell（`control.Controller.interrupt` 用来停止它们），以及给 `run_shell` 的输出捕获。
//!
//! 从 `freehand-server::http::routes_terminal` 搬来：`freehand-cli` 的 `!command` 与控制层的 `stop_shell`
//! 共用它，而两者都不应依赖 HTTP 路由模块。行为与搬迁前逐行一致。

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::json;

/// One running `!command` per session: the source's `shell_proc` guard (`control.Controller._wait_snapshot`).
fn shells() -> &'static Mutex<HashSet<String>> {
    static SHELLS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SHELLS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub struct ShellGuard(String);

impl Drop for ShellGuard {
    fn drop(&mut self) {
        shells().lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
        // L-1（2026-12-24）：guard 生命周期覆盖 shell 运行；结束时清除任何早到/残留的 stopped 标记。
        shell_stopped()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Whether a `!command` shell is running for *owner* (the controller folder path, the key `claim` registers under).
/// Delete, undo and rewind check this so they do not move or restore files under a running command.
pub fn is_running(owner: &str) -> bool {
    shells().lock().unwrap_or_else(PoisonError::into_inner).contains(owner)
}

pub fn claim(sid: &str) -> Option<ShellGuard> {
    let mut running = shells().lock().unwrap_or_else(PoisonError::into_inner);
    if running.contains(sid) {
        return None;
    }
    running.insert(sid.to_string());
    Some(ShellGuard(sid.to_string()))
}

fn shell_pids() -> &'static Mutex<HashMap<String, u32>> {
    static PIDS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    PIDS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The live child itself, so Stop can call `kill()` (TerminateProcess) when `taskkill` races the shell's start.
fn shell_children() -> &'static Mutex<HashMap<String, Arc<Mutex<std::process::Child>>>> {
    static CHILDREN: OnceLock<Mutex<HashMap<String, Arc<Mutex<std::process::Child>>>>> = OnceLock::new();
    CHILDREN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shell_stopped() -> &'static Mutex<HashSet<String>> {
    static STOPPED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    STOPPED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Stop the `!command` running for *sid* (`control.Controller.branch`): the upstream `shell_proc.terminate()` branch.
pub fn stop_shell(sid: &str) -> bool {
    // A shell that is still starting has a `claim` but no pid yet. Marking it stopped first closes that window:
    // the wait loop below sees the flag as soon as the child exists and terminates it.
    let running = shells().lock().unwrap_or_else(PoisonError::into_inner).contains(sid);
    if !running {
        return false;
    }
    shell_stopped()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(sid.to_string());
    let pid = shell_pids()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(sid)
        .copied();

    let Some(pid) = pid else {
        return true;
    };
    // The direct child first: this is a `TerminateProcess` and does not depend on `taskkill` having started yet.
    if let Some(child) = shell_children()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(sid)
        .cloned()
    {
        // `run_shell_for` holds this lock across `wait()`, so only a try-lock can reach the child while it waits;
        // the `taskkill` below is the path that still runs then.
        if let Ok(mut child) = child.try_lock() {
            let _ = child.kill();
        }
    }
    // Walk the whole tree on both platforms: Windows taskkill /F /T, Unix kill(-pid) on the process group the
    // child leads via process_group(0) (X D1; previously Unix only sent TERM to the direct pid).
    freehand_agent::bash::kill_tree(pid);
    true
}

/// `inputs.run_shell`: `bash -lc`, in that folder, stdout and stderr together, the middle of
/// the output truncated to `tool_output_max_chars` characters (40 000 is the config default).
pub fn run_shell(command: &str, cwd: &Path) -> std::io::Result<(i64, String)> {
    run_shell_for(command, cwd, None, None)
}

/// [`run_shell`] with the session that owns it, so `interrupt` can terminate the process and the output can say so.
pub fn run_shell_for(
    command: &str,
    cwd: &Path,
    sid: Option<&str>,
    announce: Option<&crate::control::Controller>,
) -> std::io::Result<(i64, String)> {
    let shell = freehand_agent::bash::locate_shell(|name| std::env::var_os(name), |path| path.is_file());
    // `freehand_core::win::command`: `bash` is a console program, and a GUI-started one would open a console
    // window for every `!command` (the defect fixed in `871e32d`).
    let mut builder = freehand_core::win::command(&shell);
    builder
        .arg("-lc")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group: the Stop path kills -pid and reaches every grandchild (X D1).
        builder.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // creation_flags assigns: both flags in one call or CREATE_NO_WINDOW is dropped.
        builder.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = builder.spawn()?;
    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));
    if let Some(sid) = sid {
        shell_pids().lock().unwrap_or_else(PoisonError::into_inner).insert(
            sid.to_string(),
            child.lock().unwrap_or_else(PoisonError::into_inner).id(),
        );
        shell_children()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(sid.to_string(), Arc::clone(&child));
    }
    // The event is emitted only once the child exists, so a Stop that follows it always has a pid to signal.
    if let Some(controller) = announce {
        controller.emit(json!({ "type": "shell_start", "command": command }));
    }
    // `stderr=STDOUT` upstream: both pipes feed one buffer as the bytes arrive, so a compiler's diagnostics land
    // where the command's own output would.
    let gathered: Arc<Mutex<Captured>> = Arc::new(Mutex::new(Captured::default()));
    let mut readers = Vec::new();
    let (reader_done_tx, reader_done_rx) = std::sync::mpsc::channel::<()>();
    for source in [
        stdout.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        stderr.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let gathered = Arc::clone(&gathered);
        let done = reader_done_tx.clone();
        readers.push(std::thread::spawn(move || {
            collect(source, &gathered);
            let _ = done.send(());
        }));
    }
    drop(reader_done_tx);
    // Poll rather than hold the lock across `wait()`: `stop_shell` must be able to take the same lock and call
    // `kill()` from the request thread, and a blocking `wait()` would keep it out for the command's whole lifetime.

    let status = loop {
        {
            let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(status) = child.try_wait()? {
                break status;
            }
            // A Stop that arrived before the child existed only set the flag; act on it here, under the same lock.
            if let Some(sid) = sid {
                let stopped = shell_stopped()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(sid);
                if stopped {
                    // A Stop that arrived before the pid was published only set the flag; act on it here, under
                    // the same child lock (X D1). Kill the whole process tree so a background descendant holding
                    // stdout/stderr cannot keep the pipe-reader threads alive forever (F79/F33).
                    freehand_agent::bash::kill_tree(child_pid);
                    let _ = child.kill();
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let stopped = sid.is_some_and(|sid| {
        shell_pids().lock().unwrap_or_else(PoisonError::into_inner).remove(sid);
        shell_children()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sid);
        shell_stopped()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sid)
    });
    // Wait for both pipe readers, but only for a bounded time: a descendant that escaped the process tree can keep
    // a pipe open, and a handler thread must not hang on it forever (F79). The reader threads exit on their own
    // once the pipes close.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut done = 0usize;
    while done < readers.len() {
        let Some(wait) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        match reader_done_rx.recv_timeout(wait) {
            Ok(()) => done += 1,
            Err(_) => break,
        }
    }
    drop(readers);
    let bytes = {
        let mut captured = gathered.lock().unwrap_or_else(PoisonError::into_inner);
        captured.finish()
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let rc = match status.code() {
        Some(code) => i64::from(code),
        // A signal-terminated command: Python's `returncode` is the negative signal number.
        None => -1,
    };
    let mut text = freehand_core::text::truncate_middle(&text, 40_000, None);
    if stopped {
        text = format!(
            "{}
[stopped]",
            text.trim_end()
        );
    }
    Ok((rc, text))
}

fn collect(mut source: Box<dyn Read + Send>, into: &Arc<Mutex<Captured>>) {
    let mut chunk = [0u8; 65_536];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => into.lock().unwrap_or_else(PoisonError::into_inner).push(&chunk[..read]),
            Err(_) => break,
        }
    }
}

/// Head + tail capture for `!command` output (X D2): the final text is clipped to 40 000 characters anyway, so
/// keeping every byte in between only lets a chatty command exhaust memory. Once the cap is reached the middle is
/// dropped and counted.
#[derive(Default)]
struct Captured {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    omitted: usize,
}

impl Captured {
    const HEAD_CAP: usize = 512 * 1024;
    const TAIL_CAP: usize = 512 * 1024;

    fn push(&mut self, mut chunk: &[u8]) {
        if self.head.len() < Self::HEAD_CAP {
            let take = (Self::HEAD_CAP - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            chunk = &chunk[take..];
        }
        if chunk.is_empty() {
            return;
        }
        self.tail.extend(chunk);
        if self.tail.len() > Self::TAIL_CAP {
            let cut = self.tail.len() - Self::TAIL_CAP;
            self.tail.drain(..cut);
            self.omitted += cut;
        }
    }

    fn finish(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.head);
        if self.omitted > 0 {
            out.extend_from_slice(
                format!(
                    "
…[{} bytes omitted]…
",
                    self.omitted
                )
                .as_bytes(),
            );
        }
        out.extend(self.tail.drain(..));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A claimed owner reads as running until its guard drops; a different owner is unaffected.
    #[test]
    fn claim_marks_the_owner_running_until_the_guard_drops() {
        let owner = format!("shell-test-{}", std::process::id());
        assert!(!is_running(&owner));
        let guard = claim(&owner).expect("first claim wins");
        assert!(is_running(&owner));
        assert!(claim(&owner).is_none(), "a second claim for the same owner is refused");
        drop(guard);
        assert!(!is_running(&owner));
        assert!(
            claim(&owner).is_some(),
            "the owner can be claimed again after the shell ended"
        );
    }
}
