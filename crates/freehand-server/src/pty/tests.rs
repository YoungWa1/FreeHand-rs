use super::*;

/// `terminals.windows_shell` (0.2.0): on Windows the shell is `$SHELL` when it names a program (with `--login -i`
/// for the three shells that take them), else `pwsh`/`powershell` with `-NoLogo`, else `%COMSPEC%`/`cmd.exe`.
/// The choice is made from this machine's environment, so the branch it took is checked against the same inputs.
#[test]
fn the_windows_shell_prefers_shell_then_powershell_then_cmd() {
    let (program, args) = shell();
    #[cfg(windows)]
    {
        let named = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        match named {
            Some(named) => {
                assert_eq!(program, named, "a $SHELL that is a file wins");
                let stem = named
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let expected: Vec<std::ffi::OsString> = if matches!(stem.as_str(), "bash" | "zsh" | "sh") {
                    vec!["--login".into(), "-i".into()]
                } else {
                    Vec::new()
                };
                assert_eq!(args, expected, "login flags belong to the three shells that take them");
            }
            None => {
                let powershell = freehand_workbench::workbench::which_path("pwsh")
                    .or_else(|| freehand_workbench::workbench::which_path("powershell"));
                match powershell {
                    Some(found) => {
                        assert_eq!(program, found, "PowerShell is the system's own terminal");
                        assert_eq!(args, vec![std::ffi::OsString::from("-NoLogo")]);
                    }
                    None => {
                        assert_eq!(args, Vec::<std::ffi::OsString>::new(), "cmd takes no arguments");
                        assert!(program.to_string_lossy().to_lowercase().ends_with("cmd.exe"));
                    }
                }
            }
        }
    }
    #[cfg(unix)]
    {
        assert_eq!(args, vec![std::ffi::OsString::from("-i")], "an interactive shell");
        assert!(!program.to_string_lossy().is_empty());
    }
}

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
        std::fs::copy(root.join("System32").join("ping.exe"), &exe).expect("copy ping.exe to a uniquely named probe");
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
    // The probe script is `cmd` syntax (`start /b … & exit`). `terminals.windows_shell` (0.2.0) picks `$SHELL`
    // first and PowerShell next, so the shell under test would be whichever the person's environment names — pin
    // `cmd` here instead, which is the interpreter the probe below is written for.
    let program = std::env::var_os("COMSPEC")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cmd.exe"));
    let terminal =
        Terminal::spawn_with(&program, &[], &cwd, "probe", "probe", 30, 100).expect("spawn the probe terminal");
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

/// A writer whose `write_all` blocks until the test releases it, modelling a full PTY input pipe.
struct BlockingWriter {
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

impl std::io::Write for BlockingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    fn write_all(&mut self, _buf: &[u8]) -> std::io::Result<()> {
        let _ = self.entered.send(());
        let _ = self.release.recv();
        Ok(())
    }
}

/// A blocked `write_all` holds only the writer slot, never the process lock: `Terminal::close` (through
/// `close_input`) must return immediately instead of waiting for the write to drain.
#[test]
fn a_blocked_write_does_not_hold_up_close_input() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let slot: Arc<Mutex<Option<Box<dyn std::io::Write + Send>>>> =
        Arc::new(Mutex::new(Some(Box::new(BlockingWriter {
            entered: entered_tx,
            release: release_rx,
        }))));
    let writer = Arc::clone(&slot);
    let handle = std::thread::spawn(move || write_input(&writer, b"paste"));
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the write reached write_all");
    let started = Instant::now();
    close_input(&slot);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "close_input must not wait for a blocked write"
    );
    assert!(
        slot.try_lock().is_err(),
        "the blocked write still holds the writer slot"
    );
    release_tx.send(()).expect("release the writer");
    assert!(handle.join().expect("writer thread").is_ok());
    close_input(&slot);
    let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(slot.is_none(), "close_input dropped the writer once it was free");
}

/// The table snapshot clones the entries and releases the table lock before any `exited()`/`poll()` runs.
#[test]
fn a_terminal_table_snapshot_does_not_hold_the_table_lock() {
    let snapshot = terminals_snapshot();
    assert!(table().try_lock().is_ok(), "the snapshot must release the table lock");
    assert_eq!(snapshot.len(), count());
}
