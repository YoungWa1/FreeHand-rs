//! User-operated terminals: one pseudo-terminal per terminal, ConPTY on Windows and `openpty` elsewhere.
//!
//! Ported from `terminals.Terminal` and the `terminal` action of `workbench.Workbench._post`. The user types in the page
//! and reads what the shell printed; none of it reaches the model. Three parts of the source are contract, not
//! style:
//!
//! * **the shape of `read()`** (`terminals.Terminal`): `{id, cwd, owner, started, name, output, reset, cursor,
//!   exit}`, where `after`/`cursor` are counted in **characters**, `reset` means the requested position fell out of
//!   the 1 MB scrollback, and `exit` is `null` while the shell runs;
//! * **the bounds**: at most 12 terminals at once (a 409 from the action), 64 KB of input in one paste (a 400), and
//!   `resize` clamps to 2..=200 rows by 10..=500 columns (`terminals.Terminal`);
//! * **the terminal ids** are `uuid.uuid4().hex`: 32 lowercase hex digits, no dashes. A test keys on that.
//!
//! Windows has no `openpty`, and upstream refuses there outright (`terminals.Terminal`). The platform layer is
//! [`portable-pty`]: ConPTY on Windows, `openpty` with `setsid`/`TIOCSCTTY` on Unix. Three details are load-bearing:
//!
//! * the Windows child is started over a `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` attribute list **without**
//!   `CREATE_NO_WINDOW` (that flag breaks the pseudo console's pipes), and ConPTY's console host opens no window of
//!   its own — the property `CREATE_NO_WINDOW` exists to guarantee for `bash`/`git` (the defect fixed in `871e32d`);
//! * `portable-pty` 0.9 hard-codes `PSEUDOCONSOLE_INHERIT_CURSOR`, so ConPTY opens with a cursor-position query
//!   (`ESC[6n`) and waits for the terminal to answer on the input pipe. The hand-written layer passed flags 0.
//!   [`imp::spawn`] queues the `ESC[1;1R` answer before returning and the reader drops the query from the output,
//!   so the shell starts immediately and neither the scrollback nor the page sees the handshake;
//! * closing the terminal must kill the whole tree (`cmd` → `ping`, `npm` → `node`), and on Unix it must reach
//!   the whole process group, as `terminals.Terminal.close` does with `os.killpg`. `portable-pty` offers only a
//!   per-process `ChildKiller::kill` (Unix: SIGHUP to the shell, ~250 ms grace, SIGKILL; Windows:
//!   `TerminateProcess` on the shell alone) and creates no Job Object, so [`imp::Process::terminate`] restores
//!   the two platform mechanisms around it: on Unix `killpg(SIGHUP)` → wait up to 2 s → `killpg(SIGKILL)`; on
//!   Windows a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object that holds the shell and every descendant it
//!   starts after assignment, terminated with `TerminateJobObject` and then closed. `child.kill()` stays as
//!   the fallback when `killpg` fails. `taskkill /F /T /PID` remains the Windows backstop for when the Job
//!   Object could not be created or assigned (or `TerminateJobObject` failed): `TerminateProcess` alone leaves
//!   grandchildren behind, which is exactly what "the tests leave no residual process" is about.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::http::routes_workbench::HubHost;
use crate::hub::Hub;
use freehand_workbench::workbench::post::PostHost;
use freehand_workbench::workbench::GetHost;

/// `workbench.Workbench._post`: twelve terminals at once.
pub const MAX_TERMINALS: usize = 12;

/// `terminals.Terminal.write`: one paste is at most 64 KB.
pub const MAX_INPUT_BYTES: usize = 65_536;

/// `terminals.Terminal.write`: the scrollback is one million **characters** (`len()` of a Python string).
pub const SCROLLBACK: usize = 1_000_000;

/// A failed terminal operation, already shaped as the action's reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyError {
    pub status: u16,
    pub message: String,
}

impl PtyError {
    fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            message: message.into(),
        }
    }
}

/// What `read()` returns, and what a test looks at.
#[derive(Debug)]
struct Buffer {
    output: String,
    /// Characters dropped off the front of `output`; `cursor` is counted from the start of the conversation.
    offset: usize,
    chars: usize,
    /// An incomplete UTF-8 sequence at the end of the last chunk. The source decodes incrementally
    /// (`codecs.getincrementaldecoder("utf-8")("replace")`, `terminals.Terminal._read`), so a character split across two
    /// reads is joined, not replaced twice.
    carry: Vec<u8>,
    /// Last (char skip, byte offset) pair handed to `read` (X D17): the page polls every 60 ms with a monotonically
    /// growing cursor, so resolving the new skip usually walks only the few characters added since.
    last_slice: Option<(usize, usize)>,
}

impl Buffer {
    fn new() -> Self {
        Self {
            output: String::new(),
            offset: 0,
            chars: 0,
            carry: Vec::new(),
            last_slice: None,
        }
    }

    fn push_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.output.push_str(text);
        self.chars += text.chars().count();
        if self.chars > SCROLLBACK {
            let excess = self.chars - SCROLLBACK;
            if let Some((cut, _)) = self.output.char_indices().nth(excess) {
                self.output.drain(..cut);
                self.chars -= excess;
                self.offset += excess;
                self.last_slice = self.last_slice.and_then(|(skip, byte)| {
                    if skip >= excess && byte >= cut {
                        Some((skip - excess, byte - cut))
                    } else {
                        None
                    }
                });
            }
        }
    }
}

/// Append one chunk of bytes the way the source's incremental decoder does.
fn decode_append(buffer: &mut Buffer, data: &[u8]) {
    let mut bytes = Vec::with_capacity(buffer.carry.len() + data.len());
    bytes.extend_from_slice(&buffer.carry);
    bytes.extend_from_slice(data);
    buffer.carry.clear();
    let mut rest: &[u8] = &bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                buffer.push_str(text);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    // `from_utf8` just proved this prefix is valid UTF-8; the safe conversion keeps the decode
                    // exactly as the source's incremental decoder does it without an `unsafe` block.
                    if let Ok(text) = std::str::from_utf8(&rest[..valid]) {
                        buffer.push_str(text);
                    }
                }
                match error.error_len() {
                    Some(len) => {
                        buffer.push_str("\u{fffd}");
                        rest = &rest[valid + len..];
                    }
                    None => {
                        buffer.carry.extend_from_slice(&rest[valid..]);
                        break;
                    }
                }
            }
        }
    }
}

/// One running shell. The table owns it; the reader thread appends to [`Buffer`] and records the exit code.
pub struct Terminal {
    pub id: String,
    /// `c.dir.name` (`workbench.Workbench._post`): the session folder the terminal belongs to.
    pub owner: String,
    pub cwd: PathBuf,
    pub name: String,
    pub started: f64,
    buffer: Arc<Mutex<Buffer>>,
    process: Mutex<imp::Process>,
}

impl Terminal {
    /// `Terminal.__init__` (`terminals.Terminal.__init__`) plus `TerminalRead` (`67-71`).
    fn spawn(cwd: &Path, owner: &str, name: &str, rows: u16, cols: u16) -> std::io::Result<Arc<Self>> {
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|span| span.as_secs_f64())
            .unwrap_or(0.0);
        let id = terminal_id();
        let buffer = Arc::new(Mutex::new(Buffer::new()));
        let process = imp::spawn(&shell(), cwd, rows, cols, Arc::clone(&buffer))?;
        Ok(Arc::new(Self {
            id,
            owner: owner.to_string(),
            cwd: cwd.to_path_buf(),
            name: name.to_string(),
            started,
            buffer,
            process: Mutex::new(process),
        }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Buffer> {
        self.buffer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn process(&self) -> std::sync::MutexGuard<'_, imp::Process> {
        self.process.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `terminals.Terminal.read`. `after` is a character position, clamped to the surviving scrollback.
    pub fn read(&self, after: i64) -> Value {
        // Poll the process before taking the buffer lock (F40/F80): read used to hold buffer and then wait for
        // process, while close held process and waited for the reader thread to take buffer — a cycle.
        let exit = self.process().poll();
        let mut buffer = self.lock();
        let reset = after < buffer.offset as i64;
        let skip = if reset {
            0
        } else {
            (after - buffer.offset as i64).max(0) as usize
        };
        // Resolve `skip` (characters) to a byte offset, reusing the previous read's pair when possible (X D17).
        let mut byte = match buffer.last_slice {
            Some((cached_skip, cached_byte)) if cached_skip <= skip && cached_byte <= buffer.output.len() => {
                let mut byte = cached_byte;
                let mut remaining = skip - cached_skip;
                while remaining > 0 {
                    match buffer.output[byte..].chars().next() {
                        Some(ch) => {
                            byte += ch.len_utf8();
                            remaining -= 1;
                        }
                        None => {
                            byte = buffer.output.len();
                            break;
                        }
                    }
                }
                byte
            }
            _ => buffer
                .output
                .char_indices()
                .nth(skip)
                .map(|(index, _)| index)
                .unwrap_or(buffer.output.len()),
        };
        if byte > buffer.output.len() {
            byte = buffer.output.len();
        }
        buffer.last_slice = Some((skip, byte));
        let output: String = buffer.output[byte..].to_string();
        json!({
            "id": self.id,
            "cwd": self.cwd.to_string_lossy(),
            "owner": self.owner,
            "started": self.started,
            "name": self.name,
            "output": output,
            "reset": reset,
            "cursor": buffer.offset + buffer.chars,
            "exit": exit,
        })
    }

    /// `terminals.Terminal.read`: text as raw bytes, 64 KB at most, refused once the shell has exited.
    pub fn write(&self, text: &str) -> Result<(), PtyError> {
        let bytes = text.as_bytes();
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(PtyError::bad("Terminal input is limited to 64 KB."));
        }
        let mut process = self.process();
        if process.poll().is_some() {
            return Err(PtyError::bad("This terminal has exited. Start a new terminal."));
        }
        process.write(bytes).map_err(|error| {
            PtyError::bad(if error.kind() == std::io::ErrorKind::BrokenPipe {
                "This terminal has closed."
            } else {
                "Terminal input is blocked; only part of the paste may have been accepted."
            })
        })
    }

    /// `terminals.Terminal.write`: clamp, then tell the shell its window changed.
    pub fn resize(&self, rows: i64, cols: i64) {
        let rows = rows.clamp(2, 200) as u16;
        let cols = cols.clamp(10, 500) as u16;
        self.process().resize(rows, cols);
    }

    /// `terminals.Terminal.resize`: hang up, then kill if it will not go, and wait for the reader to finish.
    fn close(self: &Arc<Self>) {
        let mut process = self.process();
        process.terminate();
    }

    fn exited(&self) -> Option<i64> {
        self.process().poll()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.process
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .terminate();
    }
}

/// One process-global table (`workbench.terminals`, `workbench.validate_advanced`). There is one app per process, and the
/// table must be shared by the GET and POST routes, so a global is the same single instance the source keeps on
/// `Workbench` without threading a new field through `Hub`.
fn table() -> &'static Mutex<Vec<Arc<Terminal>>> {
    static TABLE: OnceLock<Mutex<Vec<Arc<Terminal>>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(Vec::new()))
}

fn lock_table() -> std::sync::MutexGuard<'static, Vec<Arc<Terminal>>> {
    table().lock().unwrap_or_else(PoisonError::into_inner)
}

/// `len(self.terminals)` (`workbench.Workbench._post`).
pub fn count() -> usize {
    lock_table().len()
}

/// `workbench.Workbench._post`: open the shell, name it, optionally type one command line into it, return `read()`.
pub fn start(cwd: &Path, owner: &str, command: Option<&str>, name: &str) -> Result<Value, PtyError> {
    let rows = 30u16;
    let cols = 100u16;
    // `term.name = str(name)[:60]` happens before the command is typed (`workbench.Workbench._post`).
    let name: String = name.chars().take(60).collect();
    // Check the limit and insert under one lock (X D10): a count-then-insert gap let concurrent starts exceed 12.
    let mut terminals = lock_table();
    if terminals.len() >= MAX_TERMINALS {
        return Err(PtyError::conflict(
            "Close a terminal before opening another (maximum 12).",
        ));
    }
    let terminal = Terminal::spawn(cwd, owner, &name, rows, cols).map_err(|error| {
        PtyError::bad(format!(
            "Integrated terminals could not be started on this computer: {error}"
        ))
    })?;
    terminals.push(Arc::clone(&terminal));
    drop(terminals);
    if let Some(command) = command {
        // The script is typed as a line, with a carriage return as Enter.
        let line = format!("{}\r", command.trim());
        if let Err(error) = terminal.write(&line) {
            // A terminal whose start command could not be typed is removed again (X D10).
            lock_table().retain(|entry| entry.id != terminal.id);
            return Err(error);
        }
    }
    Ok(terminal.read(0))
}

/// `workbench.Workbench._post`: the terminal's owner, for the "No such terminal in this session." check.
pub fn owner_of(id: &str) -> Option<String> {
    lock_table()
        .iter()
        .find(|terminal| terminal.id == id)
        .map(|terminal| terminal.owner.clone())
}

/// Find one terminal by id.
fn find(id: &str) -> Option<Arc<Terminal>> {
    lock_table().iter().find(|terminal| terminal.id == id).cloned()
}

/// `workbench.Workbench.get` / `get.rs:945`: every terminal, as the workbench's `TerminalRef`s.
pub fn snapshot() -> Vec<(String, String, PathBuf)> {
    lock_table()
        .iter()
        .map(|terminal| (terminal.id.clone(), terminal.owner.clone(), terminal.cwd.clone()))
        .collect()
}

/// `terminal.read(after)`.
pub fn read(id: &str, after: i64) -> Option<Value> {
    find(id).map(|terminal| terminal.read(after))
}

/// The exit code of one terminal: `Some(None)` while it runs, `None` when no such terminal exists.
pub fn exited(id: &str) -> Option<Option<i64>> {
    find(id).map(|terminal| terminal.exited())
}

/// `terminal.write(text)`.
pub fn input(id: &str, text: &str) -> Result<(), PtyError> {
    let terminal = find(id).ok_or_else(|| PtyError::bad("This terminal has closed."))?;
    terminal.write(text)
}

/// `terminal.resize(...)`.
pub fn resize(id: &str, rows: i64, cols: i64) {
    if let Some(terminal) = find(id) {
        terminal.resize(rows, cols);
    }
}

/// `terminal.close(); self.terminals.pop(term.id)` (`workbench.Workbench.close`).
pub fn close(id: &str) -> Result<(), PtyError> {
    let terminal = {
        let mut terminals = lock_table();
        let index = terminals
            .iter()
            .position(|terminal| terminal.id == id)
            .ok_or_else(|| PtyError::bad("This terminal has closed."))?;
        terminals.remove(index)
    };
    terminal.close();
    Ok(())
}

/// Whether a terminal is open in that folder (`workbench.Workbench.close`).
pub fn in_folder(cwd: &Path) -> bool {
    let wanted = crate::control::resolve_path(cwd);
    lock_table()
        .iter()
        .any(|terminal| crate::control::resolve_path(&terminal.cwd) == wanted && terminal.exited().is_none())
}

/// `any(t.owner == sid and t.process.poll() is None ...)` (`server.Hub.remove`): a session's live terminals.
pub fn running_owned(owner: &str) -> bool {
    lock_table()
        .iter()
        .any(|terminal| terminal.owner == owner && terminal.exited().is_none())
}

/// `server.Hub.remove`: forget every terminal a session owned, closing the live ones first.
pub fn close_owned(owner: &str) {
    let removed: Vec<Arc<Terminal>> = {
        let mut table = lock_table();
        let (mine, rest) = std::mem::take(&mut *table)
            .into_iter()
            .partition(|terminal| terminal.owner == owner);
        *table = rest;
        mine
    };
    for terminal in removed {
        terminal.close();
    }
}

/// `workbench.terminals_running()` (`workbench.Workbench.terminals_running`).
pub fn running() -> bool {
    lock_table().iter().any(|terminal| terminal.exited().is_none())
}

/// `workbench.close()` (`workbench.Workbench.close`): the server's shutdown hook.
pub fn close_all() {
    let terminals: Vec<Arc<Terminal>> = {
        let mut table = lock_table();
        std::mem::take(&mut *table)
    };
    for terminal in terminals {
        terminal.close();
    }
}

/// `uuid.uuid4().hex`: 32 lowercase hex digits from 16 random bytes.
fn terminal_id() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut id = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// What the Windows shell is: `%COMSPEC%`, else `cmd.exe`.
///
/// The source's terminal only exists on POSIX (`terminals.Terminal.__init__`, `$SHELL` or `/bin/bash`). ConPTY needs a
/// console application, and `cmd` is the one Windows guarantees; `$SHELL`/`$SHELL`-like variables are not how a
/// Windows terminal is chosen. The Unix path keeps the source's rule.
fn shell() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("COMSPEC")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("cmd.exe"))
    }
    #[cfg(unix)]
    {
        std::env::var_os("SHELL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/bin/bash"))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The PTY channel: `portable-pty` (`ConPTY` on Windows, `openpty` + `setsid`/`TIOCSCTTY` elsewhere).
mod imp {
    use super::{decode_append, Buffer};
    use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
    use std::io::{Read, Write};
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    #[cfg(windows)]
    use job::Job;

    /// `portable-pty` 0.9 opens ConPTY with `PSEUDOCONSOLE_INHERIT_CURSOR` (its flags are hard-coded):
    /// the console host starts by writing this cursor-position request to the output pipe and blocks until the
    /// terminal answers it on the input pipe. The hand-written layer passed flags 0 and had no such handshake.
    /// [`DSR_REPLY`] is queued on the input pipe at spawn, before any user input can be; the reader removes the
    /// request from the output so neither the scrollback nor the page ever sees it.
    #[cfg(windows)]
    const DSR_QUERY: &[u8] = b"\x1b[6n";
    /// The answer: cursor at row 1, column 1 — the top-left the shell starts at either way.
    #[cfg(windows)]
    const DSR_REPLY: &[u8] = b"\x1b[1;1R";

    /// A Windows Job Object that holds the shell and its descendants.
    ///
    /// `portable-pty` 0.9 creates the shell with a plain `CreateProcessW` and keeps only its process handle, so
    /// its `ChildKiller::kill` is `TerminateProcess` on the shell alone and it creates no Job Object. The
    /// hand-written layer used a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` job so that closing the terminal also
    /// reaped grandchildren — including the ones a shell that had already exited left behind. This wrapper
    /// restores that: the job is created and limited before the shell is spawned, the shell is assigned to it
    /// right after spawn, and [`Job::drop`] closes the one handle we own, which is what triggers
    /// `KILL_ON_JOB_CLOSE` when `TerminateJobObject` has not already done the job.
    #[cfg(windows)]
    mod job {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

        /// Sole owner of one unnamed Job Object handle. `None` from [`Job::create`] means the job could not be
        /// set up (or the shell could not be assigned to it) and the caller must fall back to `taskkill`.
        pub struct Job {
            handle: HANDLE,
        }

        // SAFETY: a job object handle is a plain kernel handle value, not tied to the creating thread; `Job` is
        // its only owner and every use (`AssignProcessToJobObject`, `TerminateJobObject`, `CloseHandle`) is a
        // thread-safe kernel call on that handle, so moving the ownership to another thread is sound.
        unsafe impl Send for Job {}

        impl Job {
            /// Create an unnamed job limited to `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, or `None` on failure.
            pub fn create() -> Option<Self> {
                // SAFETY: a null `SECURITY_ATTRIBUTES` and a null name ask for an unnamed job with default
                // security; the call touches no caller memory and returns null on failure.
                let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
                if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                    return None;
                }
                // `Job` now owns the handle, so every failure path below closes it (and with
                // `KILL_ON_JOB_CLOSE` already set, an empty job has nothing to kill anyway).
                let job = Self { handle };
                // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a `repr(C)` plain-data struct, so all-zero
                // bytes are a valid value; `LimitFlags` is then the only field we rely on.
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                // SAFETY: `job.handle` is a live job handle this `Job` owns; `info` is a fully initialised
                // `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` and the length passed is exactly its size, as
                // `JobObjectExtendedLimitInformation` requires.
                let configured = unsafe {
                    SetInformationJobObject(
                        job.handle,
                        JobObjectExtendedLimitInformation,
                        std::ptr::from_ref(&info).cast::<core::ffi::c_void>(),
                        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    )
                };
                if configured == 0 {
                    return None;
                }
                Some(job)
            }

            /// Assign `process` to the job. `process` must be a live process handle opened with
            /// `PROCESS_SET_QUOTA | PROCESS_TERMINATE`; `portable-pty`'s `CreateProcessW` handle has both.
            /// Returns `false` when the kernel refuses (for example a pre-Windows-8 parent job that allows no
            /// nested job), leaving the caller to use the `taskkill` backstop.
            pub fn assign(&self, process: HANDLE) -> bool {
                // SAFETY: `self.handle` is a live job handle owned by `self`; `process` is the caller's live
                // process handle and is only read by this call, not consumed or closed here.
                unsafe { AssignProcessToJobObject(self.handle, process) != 0 }
            }

            /// Assign the process with id `pid` by opening it with the access rights
            /// `AssignProcessToJobObject` requires. Only used when `portable-pty` cannot lend its handle.
            pub fn assign_pid(&self, pid: u32) -> bool {
                // SAFETY: `OpenProcess` takes plain values and returns null on failure; a non-null result is a
                // new handle owned by this function and closed below.
                let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
                if process.is_null() {
                    return false;
                }
                let assigned = self.assign(process);
                // SAFETY: `process` is the live handle `OpenProcess` just returned and is not used afterwards.
                unsafe { CloseHandle(process) };
                assigned
            }

            /// Terminate every process in the job with exit code 1 (`TerminateProcess` / `taskkill`'s code);
            /// returns whether the kernel accepted the call.
            pub fn terminate(&self) -> bool {
                // SAFETY: `self.handle` is a live job handle owned by `self`; `TerminateJobObject` only acts on
                // the job and its processes and consumes no handle.
                unsafe { TerminateJobObject(self.handle, 1) != 0 }
            }
        }

        impl Drop for Job {
            fn drop(&mut self) {
                // SAFETY: `self.handle` is the job handle created in `Job::create` and this is its only owner;
                // closing it here is the last close (the handle is never duplicated or inherited), so a job
                // still holding processes kills them through `KILL_ON_JOB_CLOSE`.
                unsafe { CloseHandle(self.handle) };
            }
        }
    }

    pub struct Process {
        /// The spawned shell; `try_wait` is the exit-code poll on both platforms.
        child: Box<dyn Child + Send + Sync>,
        /// The master side, held for `resize`. Dropping it closes the pseudo console / hangs up the terminal.
        master: Option<Box<dyn MasterPty + Send>>,
        /// The input side of the master, taken once by `take_writer`. Dropping it closes the shell's stdin.
        writer: Option<Box<dyn Write + Send>>,
        reader: Option<JoinHandle<()>>,
        /// Windows only: the Job Object holding the shell and its descendants, closed by `terminate` (or by
        /// `Drop` when `terminate` never ran). `None` when the job could not be created or assigned.
        #[cfg(windows)]
        job: Option<Job>,
        /// Set once [`Process::terminate`] has run: `close` calls it and then `Drop` calls it again.
        terminated: bool,
    }

    impl Process {
        /// The exit code, `None` while the shell runs. Windows reports `STILL_ACTIVE` for a live process and
        /// `portable-pty` turns that into `Ok(None)`, so the value is never mistaken for a real exit code.
        pub fn poll(&mut self) -> Option<i64> {
            match self.child.try_wait() {
                Ok(Some(status)) => Some(i64::from(status.exit_code())),
                _ => None,
            }
        }

        pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
            let Some(writer) = self.writer.as_mut() else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "the terminal's input pipe is closed",
                ));
            };
            writer.write_all(data)?;
            writer.flush()
        }

        /// `rows`/`cols` are character cells, as in `TIOCSWINSZ`. `portable-pty` maps them to
        /// `COORD { X: cols, Y: rows }` on Windows and `winsize { ws_row: rows, ws_col: cols }` elsewhere; the
        /// kernel/ConPTY then tells the shell (SIGWINCH / the resize event) as before.
        pub fn resize(&mut self, rows: u16, cols: u16) {
            if let Some(master) = self.master.as_ref() {
                let _ = master.resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                });
            }
        }

        /// Hang up, then kill if it will not go, and wait for the reader to finish.
        pub fn terminate(&mut self) {
            if self.terminated {
                return;
            }
            // Close the input pipe first: the shell sees EOF and can exit on its own before the console goes.
            self.writer.take();
            #[cfg(windows)]
            {
                // The Job Object holds the shell and every descendant it started after being assigned, so
                // `TerminateJobObject` kills the whole tree — including grandchildren that `TerminateProcess` on
                // the shell cannot reach and the ones an already-exited shell left behind. Dropping the handle
                // right after closes the last handle to the job, the other half of the `KILL_ON_JOB_CLOSE`
                // contract (it still kills anything left in the job if `TerminateJobObject` returned an error).
                let mut tree_killed = false;
                if let Some(job) = self.job.take() {
                    tree_killed = job.terminate();
                    drop(job);
                }
                if !tree_killed {
                    // Backstop: no Job Object could be created or assigned (for example
                    // `AssignProcessToJobObject` was refused), or `TerminateJobObject` failed. Then the
                    // descendant tree (`cmd` → `ping`, `npm` → `node`) is walked by `taskkill /F /T`, the same
                    // backstop the hand-written layer kept for the case where its job object could not be
                    // assigned. It is a console program, so it goes through `freehand_core::win::command`.
                    if let Some(pid) = self.child.process_id() {
                        let _ = freehand_core::win::command("taskkill")
                            .args(["/F", "/T", "/PID", &pid.to_string()])
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status();
                    }
                }
                // Terminate the shell itself if neither above could, then wait up to two seconds for its exit
                // code: the old `TerminateProcess` + `WaitForSingleObject(2000)`. After
                // `TerminateJobObject` this is a no-op on an already-dead shell.
                let _ = self.child.kill();
                for _ in 0..40 {
                    match self.child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                    }
                }
                // Dropping the master calls `ClosePseudoConsole`; the reader's clone of the output pipe then
                // reaches EOF once the console host has gone.
                self.master.take();
            }
            #[cfg(unix)]
            {
                // `terminals.Terminal.close`: hang up the whole process group with SIGHUP, wait at most two seconds
                // for the shell to exit, then SIGKILL the group and wait at most two seconds more.
                // `portable-pty` starts the shell through `setsid` + `TIOCSCTTY`, so the shell is the session
                // leader and its process group id equals its pid. `ChildKiller::kill` would signal only that
                // one process (SIGHUP, ~250 ms grace, SIGKILL) and leave the shell's children untouched, so it
                // is kept only as the fallback for when `killpg` itself fails.
                if let Some(pid) = self.child.process_id() {
                    if self.poll().is_none() {
                        // SAFETY: `pid` is the process id of the shell this `Process` spawned; `portable-pty`'s
                        // Unix backend calls `setsid` in the child before exec, so the shell leads a process
                        // group whose id is that same pid. `killpg` takes only integers and touches no memory;
                        // failure is just a -1 return (`ESRCH`/`EPERM`), handled by the fallback below.
                        let hung_up = unsafe { libc::killpg(pid as libc::pid_t, libc::SIGHUP) } == 0;
                        if hung_up {
                            if !wait_for_exit(&mut *self.child, std::time::Duration::from_secs(2)) {
                                // SAFETY: same live process group as the `SIGHUP` above; `SIGKILL` cannot be
                                // caught or ignored, and a race with the group already disappearing merely
                                // returns -1 (`ESRCH`), which is ignored exactly like upstream's
                                // `ProcessLookupError` pass.
                                let _ = unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
                                let _ = wait_for_exit(&mut *self.child, std::time::Duration::from_secs(2));
                            }
                        } else {
                            // `killpg` failed (the group could not be signalled): fall back to `portable-pty`'s
                            // per-process SIGHUP → SIGKILL on the shell.
                            let _ = self.child.kill();
                        }
                    }
                } else {
                    let _ = self.child.kill();
                }
                // Dropping the master hangs up the pty; `wait` reaps the child (returning the cached status if a
                // `try_wait` above already reaped it); the reader sees EOF as the slave closes.
                self.master.take();
                let _ = self.child.wait();
            }
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
            self.terminated = true;
        }
    }

    /// Poll `child` until it exits or `limit` elapses; `true` means it was reaped.
    #[cfg(unix)]
    fn wait_for_exit(child: &mut (dyn Child + Send + Sync), limit: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return true,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            self.terminate();
        }
    }

    /// Start `shell` in a PTY of that size, reading its output into `buffer`.
    pub fn spawn(
        shell: &Path,
        cwd: &Path,
        rows: u16,
        cols: u16,
        buffer: Arc<Mutex<Buffer>>,
    ) -> std::io::Result<Process> {
        // `portable-pty` silently falls back to the user's home directory when the requested cwd is not a
        // directory; the hand-written layer passed it straight to `CreateProcessW`/`Command::current_dir`, which
        // fails instead. Keep failing rather than starting the shell somewhere the caller did not ask for.
        if !cwd.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("current directory {} does not exist", cwd.display()),
            ));
        }
        let mut command = CommandBuilder::new(shell);
        command.cwd(cwd);
        #[cfg(unix)]
        {
            // The source's terminal runs an interactive shell (`terminals.Terminal.__init__`) with this colour contract.
            command.arg("-i");
            command.env("TERM", "xterm-256color");
            command.env("COLORTERM", "truecolor");
        }
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(pty_error)?;
        // Create and configure the Job Object before spawning: `portable-pty` has no suspended-spawn hook, so
        // the only work left after `spawn_command` returns is the assignment itself, which keeps the window in
        // which the running shell could start a child outside the job as short as possible. A failure here is
        // not fatal; `terminate` falls back to `taskkill`.
        #[cfg(windows)]
        let job = Job::create();
        let mut child = pair.slave.spawn_command(command).map_err(pty_error)?;
        #[cfg(windows)]
        let job = job.and_then(|job| {
            // Prefer the process handle portable-pty already owns (`CreateProcessW` returns it with full access
            // and keeps it open until the child is reaped): opening by pid would race a shell that exits right
            // after printing its prompt. `OpenProcess` is only the fallback when no raw handle is exposed.
            let assigned = match child.as_raw_handle() {
                Some(handle) => job.assign(handle),
                None => child.process_id().is_some_and(|pid| job.assign_pid(pid)),
            };
            // On failure `job` is dropped here, closing the handle; the shell is not in the job, so `terminate`
            // will use the `taskkill /F /T` backstop instead.
            assigned.then_some(job)
        });
        // The slave is only the spawn handle; the parent's copy is closed as soon as the child owns the terminal.
        drop(pair.slave);
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(pty_error(error));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(pty_error(error));
            }
        };
        #[cfg(windows)]
        let mut writer = writer;
        #[cfg(windows)]
        {
            // Answer ConPTY's opening cursor-position request now, before any user input can enter the pipe: the
            // console host reads it while initialising the console and will not start the shell until it has it.
            // This reproduces the hand-written layer's flags-0 behaviour (no handshake at all) on top of
            // `portable-pty`'s hard-coded `PSEUDOCONSOLE_INHERIT_CURSOR`. It has to happen here rather than in the
            // reader thread so an immediate `close` cannot take the writer away before the answer is queued.
            let _ = writer.write_all(DSR_REPLY);
            let _ = writer.flush();
        }
        // The reader decodes every chunk into the scrollback through the same incremental UTF-8 `Buffer` as before.
        let thread = std::thread::Builder::new()
            .name("freehand-terminal".to_string())
            .spawn(move || {
                let mut reader = reader;
                let mut chunk = [0u8; 16_384];
                // On Windows, until the console host has asked for its cursor position, output is inspected for
                // `DSR_QUERY` only: the request is kept out of the scrollback, exactly as the flags-0 hand-written
                // console never emitted it. Anything else disables the filter and is decoded untouched.
                #[cfg(windows)]
                let mut handshake_pending: Vec<u8> = Vec::with_capacity(DSR_QUERY.len());
                #[cfg(windows)]
                let mut handshake = true;
                loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => break,
                        #[cfg(windows)]
                        Ok(read) if handshake => {
                            handshake_pending.extend_from_slice(&chunk[..read]);
                            if handshake_pending.starts_with(DSR_QUERY) {
                                let rest = handshake_pending[DSR_QUERY.len()..].to_vec();
                                handshake_pending.clear();
                                handshake = false;
                                if !rest.is_empty() {
                                    let mut buffer = buffer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                    decode_append(&mut buffer, &rest);
                                }
                            } else if !DSR_QUERY.starts_with(&handshake_pending[..]) {
                                // Not the handshake: ordinary output that happened to start with ESC. Flush it.
                                let flushed = std::mem::take(&mut handshake_pending);
                                handshake = false;
                                let mut buffer = buffer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                decode_append(&mut buffer, &flushed);
                            }
                            // Otherwise a proper prefix (the query arrived split across reads): wait for the rest.
                        }
                        Ok(read) => {
                            let mut buffer = buffer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                            decode_append(&mut buffer, &chunk[..read]);
                        }
                        Err(_) => break,
                    }
                }
            });
        let thread = match thread {
            Ok(thread) => thread,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        Ok(Process {
            child,
            master: Some(pair.master),
            writer: Some(writer),
            reader: Some(thread),
            #[cfg(windows)]
            job,
            terminated: false,
        })
    }

    /// `portable-pty` reports failures as `anyhow::Error`; the rest of this module speaks `std::io::Error`, which
    /// `start` formats into the 400 it always did.
    fn pty_error(error: impl std::fmt::Display) -> std::io::Error {
        std::io::Error::other(error.to_string())
    }
}

/// The workbench's view of the terminal table, over [`Hub`].
///
/// `HubHost` (the existing adapter) reports no terminals because the PTY table was not part of the build. This
/// wrapper keeps every other method as it is and supplies the four terminal ones, so the actions in
/// `freehand-workbench` are reused rather than reimplemented in the route.
pub(crate) struct TerminalHost<'a> {
    pub(crate) hub: &'a Hub,
}

impl TerminalHost<'_> {
    fn base(&self) -> HubHost<'_> {
        HubHost { hub: self.hub }
    }
}

/// Run one workbench action against the terminal table, off the async runtime like the other blocking actions.
pub(crate) async fn dispatch_post(
    hub: Arc<Hub>,
    action: String,
    body: Value,
) -> Result<Value, freehand_workbench::workbench::ActionError> {
    let params = freehand_workbench::workbench::Params {
        query: Vec::new(),
        body,
    };
    tokio::task::spawn_blocking(move || {
        let host = TerminalHost { hub: &hub };
        freehand_workbench::workbench::post::handle(&host, &action, &params)
    })
    .await
    .unwrap_or_else(|error| Err(freehand_workbench::workbench::ActionError::unexpected(error)))
}

/// Run one GET action against the terminal table.
pub(crate) async fn dispatch_get(
    hub: Arc<Hub>,
    action: String,
    query: Vec<(String, String)>,
) -> Result<Value, freehand_workbench::workbench::ActionError> {
    let params = freehand_workbench::workbench::Params {
        query,
        body: Value::Null,
    };
    tokio::task::spawn_blocking(move || {
        let host = TerminalHost { hub: &hub };
        freehand_workbench::workbench::get::handle(&host, &action, &params)
    })
    .await
    .unwrap_or_else(|error| Err(freehand_workbench::workbench::ActionError::unexpected(error)))
}

impl GetHost for TerminalHost<'_> {
    fn home(&self) -> PathBuf {
        self.base().home()
    }

    fn started(&self) -> f64 {
        self.base().started()
    }

    fn build(&self) -> String {
        self.base().build()
    }

    fn busy(&self) -> bool {
        self.base().busy()
    }

    fn cwd(&self) -> PathBuf {
        self.base().cwd()
    }

    fn context(&self, sid: &str) -> Option<freehand_workbench::workbench::SessionCtx> {
        self.base().context(sid)
    }

    fn controllers(&self) -> Vec<freehand_workbench::workbench::SessionCtx> {
        self.base().controllers()
    }

    fn idle(&self, cwd: &Path) -> Result<(), freehand_workbench::workbench::ActionError> {
        self.base().idle(cwd)
    }

    fn projects(&self) -> Vec<PathBuf> {
        self.base().projects()
    }

    fn list_project(&self, path: &str) {
        self.base().list_project(path);
    }

    fn listed_sessions(&self) -> Vec<Value> {
        self.base().listed_sessions()
    }

    fn row(&self, record: &Value) -> Value {
        self.base().row(record)
    }

    fn terminals(&self) -> Vec<freehand_workbench::workbench::TerminalRef> {
        snapshot()
            .into_iter()
            .map(|(id, owner, _cwd)| freehand_workbench::workbench::TerminalRef { id, owner })
            .collect()
    }

    fn terminal_in(&self, cwd: &Path) -> bool {
        in_folder(cwd)
    }

    fn terminal_read(&self, id: &str, after: i64) -> Value {
        read(id, after).unwrap_or(Value::Null)
    }
}

impl PostHost for TerminalHost<'_> {
    fn terminal_count(&self) -> usize {
        count()
    }

    fn terminal_start(&self, cwd: &Path, owner: &str, command: Option<&str>, name: &str) -> Value {
        match start(cwd, owner, command, name) {
            Ok(value) => value,
            Err(error) => {
                // `post.rs` turns a null into its 400; the message is kept for the route's log and tests.
                let _ = error;
                Value::Null
            }
        }
    }

    fn terminal_owner(&self, id: &str) -> Option<String> {
        owner_of(id)
    }

    fn terminal_input(&self, id: &str, text: &str) {
        let _ = input(id, text);
    }

    fn terminal_resize(&self, id: &str, rows: i64, cols: i64) {
        resize(id, rows, cols);
    }

    fn terminal_close(&self, id: &str) {
        let _ = close(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_ids_are_uuid4_hex() {
        let id = terminal_id();
        assert_eq!(id.len(), 32, "uuid4().hex is 32 characters");
        assert!(id.chars().all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()));
    }

    #[test]
    fn a_split_utf8_character_is_joined_not_replaced() {
        let mut buffer = Buffer::new();
        // "中" is E4 B8 AD; at uppercase, then the rest.
        decode_append(&mut buffer, &[0xe4]);
        assert!(buffer.output.is_empty(), "an incomplete sequence waits");
        decode_append(&mut buffer, &[0xb8, 0xad]);
        assert_eq!(buffer.output, "中");
        assert!(buffer.carry.is_empty());
    }

    #[test]
    fn invalid_bytes_become_a_replacement_character() {
        let mut buffer = Buffer::new();
        decode_append(&mut buffer, b"a\xffb");
        assert_eq!(buffer.output, "a\u{fffd}b");
    }

    #[test]
    fn the_scrollback_drops_from_the_front_and_moves_the_offset() {
        let mut buffer = Buffer::new();
        buffer.push_str(&"x".repeat(SCROLLBACK + 3));
        assert_eq!(buffer.chars, SCROLLBACK);
        assert_eq!(buffer.offset, 3);
        assert_eq!(buffer.output.chars().count(), SCROLLBACK);
    }

    /// A private copy of `ping.exe` under a name only this test knows, so the probe's grandchild can be found
    /// again through `Get-Process -Name` without touching any other `ping` on the machine. (`tasklist /FI` and
    /// `Get-CimInstance Win32_Process` are both access-denied in this environment; `Get-Process` works.)
    #[cfg(windows)]
    struct PingProbe {
        name: String,
        exe: PathBuf,
    }

    #[cfg(windows)]
    impl PingProbe {
        fn new() -> Self {
            let name = format!("fhp{}", &terminal_id()[..8]);
            let root = std::env::var_os("SystemRoot")
                .or_else(|| std::env::var_os("windir"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
            let exe = std::env::temp_dir().join(format!("{name}.exe"));
            std::fs::copy(root.join("System32").join("ping.exe"), &exe)
                .expect("copy ping.exe to a uniquely named probe");
            Self { name, exe }
        }

        /// Process ids of the probe's `ping`, empty when none is running.
        fn pids(&self) -> Vec<u32> {
            let script = format!(
                "Get-Process -Name {} -ErrorAction SilentlyContinue | ForEach-Object {{ $_.Id }}",
                self.name
            );
            let output = freehand_core::win::command("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .stdin(std::process::Stdio::null())
                .output()
                .expect("powershell is available to look up the probe process");
            String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .filter_map(|word| word.parse::<u32>().ok())
                .collect()
        }
    }

    #[cfg(windows)]
    impl Drop for PingProbe {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.exe);
        }
    }

    /// L-55 a: the Job Object must reap a grandchild that outlived the shell. `start /b` launches the probe
    /// `ping` as a child of the shell and then `exit` ends the shell, so the grandchild is orphaned: walking
    /// parent pids from the shell can no longer find it. It was started after the shell had been assigned to
    /// the Job Object, so it inherited the job, and closing the terminal must still kill it. (`ping -n 60`
    /// would otherwise keep it alive for about a minute.)
    #[cfg(windows)]
    #[test]
    fn closing_a_terminal_kills_a_grandchild_that_outlived_the_shell() {
        use std::time::{Duration, Instant};

        let probe = PingProbe::new();
        let cwd = std::env::temp_dir();
        let terminal = Terminal::spawn(&cwd, "probe", "probe", 30, 100).expect("spawn the probe terminal");
        let line = format!(
            "start /b \"\" \"{}\" -n 60 127.0.0.1 >nul & exit\r",
            probe.exe.display()
        );
        terminal.write(&line).expect("type the probe command");

        let deadline = Instant::now() + Duration::from_secs(20);
        let mut pids: Vec<u32> = Vec::new();
        while Instant::now() < deadline {
            pids = probe.pids();
            if terminal.exited().is_some() && !pids.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            terminal.exited().is_some(),
            "the probe shell should have exited before the terminal is closed"
        );
        assert!(
            !pids.is_empty(),
            "the probe ping grandchild should still be running after the shell exited"
        );
        assert_eq!(pids.len(), 1, "exactly one probe ping should be running: {pids:?}");
        eprintln!("probe: shell has exited; probe ping pid(s) alive before close: {pids:?}");

        terminal.close();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = probe.pids();
            if alive.is_empty() {
                eprintln!("probe: probe ping pid(s) alive after close: []");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the grandchild {alive:?} survived closing the terminal"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
