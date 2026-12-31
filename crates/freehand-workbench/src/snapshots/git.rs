//! Git subprocess helpers with timeout enforcement.

use super::*;

pub(super) struct GitRun {
    pub(super) code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

/// Run a git child with the timeout upstream enforces (`snapshots.Snapshots.__init__`), killing it when it overruns.
pub(super) fn run(command: Command, timeout: Duration) -> Result<GitRun, ExtrasError> {
    let (code, out, err) = run_raw(command, timeout)?;
    Ok(GitRun {
        code,
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

pub(super) fn run_raw(command: Command, timeout: Duration) -> Result<(Option<i32>, Vec<u8>, Vec<u8>), ExtrasError> {
    run_with_input(command, timeout, None)
}

pub(super) fn run_with_input(
    mut command: Command,
    timeout: Duration,
    input: Option<&[u8]>,
) -> Result<(Option<i32>, Vec<u8>, Vec<u8>), ExtrasError> {
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ExtrasError::Git("git is not installed".to_string()));
        }
        Err(err) => return Err(ExtrasError::Io(err)),
    };
    let out_pipe = child.stdout.take().expect("stdout is piped");
    let err_pipe = child.stderr.take().expect("stderr is piped");
    let out_reader = std::thread::spawn(move || crate::workbench::read_bounded(out_pipe, 8 * 1024 * 1024));
    let err_reader = std::thread::spawn(move || crate::workbench::read_bounded(err_pipe, 8 * 1024 * 1024));
    let writer = input.map(|bytes| {
        use std::io::Write as _;
        let mut pipe = child.stdin.take().expect("stdin is piped");
        let data = bytes.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        })
    });
    let deadline = Instant::now() + timeout;
    let pid = child.id();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().or(Some(-1)),
            Ok(None) => {
                if Instant::now() >= deadline {
                    // Kill the whole tree: git may have spawned helpers holding the pipes or the index.
                    freehand_agent::bash::kill_tree(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_reader.join();
                    let _ = err_reader.join();
                    if let Some(writer) = writer {
                        let _ = writer.join();
                    }
                    return Err(ExtrasError::Git(format!(
                        "snapshot took longer than {TIMEOUT_S}s (too many files?)"
                    )));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => return Err(err.into()),
        }
    };
    let out = out_reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok((code, out, err))
}
