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
        // The input pipe was closed by `Terminal::close`/`Drop` (via `close_input`) before `terminate` runs;
        // when a write was blocked, terminating the process/console is what unblocks it.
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

/// Start `shell` (with the arguments `terminals.windows_shell` chose) in a PTY of that size, reading its output
/// into `buffer`. The writer is returned alongside the process so it can live behind its own lock.
pub fn spawn(
    shell: &Path,
    args: &[std::ffi::OsString],
    cwd: &Path,
    rows: u16,
    cols: u16,
    buffer: Arc<Mutex<Buffer>>,
) -> std::io::Result<(Process, Box<dyn Write + Send>)> {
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
    for arg in args {
        command.arg(arg);
    }
    {
        // The colour contract of the source's terminal (`terminals.Terminal.__init__`): the terminal it opens is
        // an xterm-256color with truecolor, on Windows too (0.2.0 passes both into the ConPTY child env).
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
    }
    #[cfg(windows)]
    {
        // `terminals.Terminal.__init__` (0.2.0): Git Bash's login profile otherwise changes directory to the
        // user's home, so a terminal opened on a session's folder starts somewhere else.
        command.env("CHERE_INVOKING", "1");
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
    Ok((
        Process {
            child,
            master: Some(pair.master),
            reader: Some(thread),
            #[cfg(windows)]
            job,
            terminated: false,
        },
        writer,
    ))
}

/// `portable-pty` reports failures as `anyhow::Error`; the rest of this module speaks `std::io::Error`, which
/// `start` formats into the 400 it always did.
fn pty_error(error: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(error.to_string())
}
