//! Putting text on the clipboard, and taking an image off it.
//!
//! Ported from `tui.copy_to_clipboard` (`copy_to_clipboard`) and `inputs.clipboard_image` (`clipboard_image`). Both reach
//! outside the process — `shutil.which`, `os.environ` and `subprocess.run` — so both are written against
//! [`ClipboardEnv`] instead. The tests drive that trait with a fake; nothing in the suite starts `pbcopy`, `xclip`
//! or `osascript`, and the timeouts are exercised by having the fake fail rather than by waiting two seconds.
//!
//! Writing is a chain of helpers first and OSC 52 last: `pbcopy` on macOS, `wl-copy` on Wayland, `xclip` on X11,
//! `clip.exe` on Windows, and when none of those exists the text goes to the terminal itself, which also works over
//! SSH. Reading is the narrower upstream feature: macOS via `osascript`, Linux via `wl-paste`/`xclip`; upstream has
//! no Windows branch, and this build adds one on purpose (`A-M9-05`, a capability expansion) — see
//! [`clipboard_image`]. The Windows native half goes through `arboard` (the platform clipboard crate) behind
//! [`ClipboardEnv::native_set_text`]/[`ClipboardEnv::native_image`]; the helper chain, its timeouts, the OSC 52
//! fallback and the PNG encoder are unchanged, and every failure from the platform API still falls through to them.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How long a clipboard-writing helper may run before it is killed (`tui.LogConsole.redraw_from`, `timeout=2`).
pub const COPY_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an image probe may run (`inputs.find_images` and the other `timeout=5` calls).
pub const IMAGE_TIMEOUT: Duration = Duration::from_secs(5);
/// `sips` gets longer than a probe because it re-encodes a file (`inputs.find_images`, `timeout=10`).
pub const SIPS_TIMEOUT: Duration = Duration::from_secs(10);
/// Windows reads the image through PowerShell, which cold-starts `System.Drawing`/`Windows.Forms` on first use in
/// the session; upstream's five seconds are for helpers that are already primed (`inputs.find_images`).
pub const POWERSHELL_IMAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// One finished helper, the same shape as `subprocess.run(capture_output=True)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// The exit status was zero. Upstream only checks this through `check=True` while writing.
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// What the clipboard code needs from outside the process: PATH, the environment and child processes.
///
/// `run`'s `Err` stands for every `OSError` and `subprocess.SubprocessError` — spawn failure, a dropped pipe, the
/// timeout. The callers treat them the way upstream's `except` clauses do.
pub trait ClipboardEnv {
    /// `shutil.which`: is `program` on PATH?
    fn which(&self, program: &str) -> bool;
    /// An environment variable; `None` when unset. A set-but-empty value is `Some("")`, like `os.environ`.
    fn var(&self, name: &str) -> Option<String>;
    /// Run `argv` to completion, optionally feeding `input` on stdin.
    fn run(&mut self, argv: &[&str], input: Option<&[u8]>, timeout: Duration) -> Result<Output, String>;
    /// Put `text` on the clipboard through the platform API (`R-M9-05`: `arboard`'s Windows `CF_UNICODETEXT`), when
    /// this environment has one. The default is "no API here", which is what every test fake reports.
    fn native_set_text(&mut self, _text: &str) -> bool {
        false
    }
    /// The clipboard's image as PNG through the platform API (`arboard`'s `PNG`/`CF_DIBV5` pixels, `R-M9-05`), when
    /// there is one.
    fn native_image(&mut self) -> Option<Vec<u8>> {
        None
    }
}

/// The real environment: this process's PATH and environment, real child processes, and the platform clipboard API.
pub struct SystemEnv;

impl ClipboardEnv for SystemEnv {
    fn which(&self, program: &str) -> bool {
        which_on_path(program)
    }

    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn run(&mut self, argv: &[&str], input: Option<&[u8]>, timeout: Duration) -> Result<Output, String> {
        run_process(argv, input, timeout)
    }

    fn native_set_text(&mut self, text: &str) -> bool {
        #[cfg(windows)]
        {
            native::set_text(text)
        }
        #[cfg(not(windows))]
        {
            let _ = text;
            false
        }
    }

    fn native_image(&mut self) -> Option<Vec<u8>> {
        #[cfg(windows)]
        {
            native::image_png()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

// ---- text to the clipboard (`tui.InputBuffer.text`) ---------------------------------------------------------------- //

/// Put `text` on the clipboard the way `tui.InputBuffer.text` does.
///
/// `pbcopy`, `wl-copy`, `xclip -selection clipboard` and Windows' `clip.exe` are tried in that order, and only when
/// `SSH_CONNECTION` is not set: over SSH a remote helper would write the *remote* clipboard, not the one in front of
/// the person. `clip.exe` is this build's Windows addition (`A-M9-05`); it sits last among the helpers so the three
/// ported ones keep their upstream order. A helper that exists but fails ends the search instead of trying the next
/// one — upstream `break`s, so a broken `pbcopy` does not silently hand the text to something else. When nothing
/// worked the text goes out as OSC 52 on `out`, which asks the terminal to set the local clipboard and therefore
/// also works over SSH.
pub fn copy_to_clipboard(text: &str, env: &mut dyn ClipboardEnv, out: &mut dyn Write) -> io::Result<()> {
    let ssh = env.var("SSH_CONNECTION").is_some_and(|value| !value.is_empty());
    if !ssh {
        // `R-M9-05`: on Windows the native clipboard (now `arboard`) is the platform API and comes before the helpers.
        // Over SSH it must not run at all, or the text would land on the remote machine's clipboard instead of the
        // person's.
        if env.native_set_text(text) {
            return Ok(());
        }
        for argv in [
            &["pbcopy"][..],
            &["wl-copy"][..],
            &["xclip", "-selection", "clipboard"][..],
            &["clip"][..],
        ] {
            if !env.which(argv[0]) {
                continue;
            }
            let payload = helper_input(argv[0], text, cfg!(windows));
            match env.run(argv, Some(&payload), COPY_TIMEOUT) {
                Ok(output) if output.success => return Ok(()),
                // A non-zero exit, a spawn failure or the timeout all stop the chain, as upstream's `break` does.
                _ => break,
            }
        }
    }
    out.write_all(&osc52(text))?;
    out.flush()
}

/// What a helper is fed on stdin (`text.encode("utf-16" if windows else "utf-8")` in `tui.copy_to_clipboard`).
///
/// `clip.exe` reads the console's code page unless the text starts with a UTF-16 byte order mark, so on Windows it
/// gets UTF-16 with one; every other helper takes UTF-8. The other three are macOS/X11 programs and never Windows'.
pub fn helper_input(program: &str, text: &str, windows: bool) -> Vec<u8> {
    if windows && program == "clip" {
        return utf16_with_bom(text);
    }
    text.as_bytes().to_vec()
}

/// `text.encode("utf-16")`: a byte order mark, then the UTF-16 little-endian units.
fn utf16_with_bom(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// The OSC 52 escape (`tui.OSC`): `ESC ] 52 ; c ; <base64 of the UTF-8 text> BEL`.
pub fn osc52(text: &str) -> Vec<u8> {
    let mut sequence = Vec::with_capacity(8 + base64_len(text.len()));
    sequence.extend_from_slice(b"\x1b]52;c;");
    sequence.extend_from_slice(base64(text.as_bytes()).as_bytes());
    sequence.push(0x07);
    sequence
}

/// Convenience for the TUI: the real environment and this process's stdout.
pub fn copy_to_stdout(text: &str) {
    let mut env = SystemEnv;
    let stdout = io::stdout();
    let mut out = stdout.lock();
    // Copying is best effort: a terminal that cannot take OSC 52 is not a reason to fail `/copy`.
    let _ = copy_to_clipboard(text, &mut env, &mut out);
}

fn base64_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

/// Standard base64 (RFC 4648: `+`, `/` and `=` padding), which is what Python's `base64.b64encode` writes.
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(base64_len(data.len()));
    for chunk in data.chunks(3) {
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let bits = (u32::from(chunk[0]) << 16) | (u32::from(second) << 8) | u32::from(third);
        // A short last chunk emits one or two real characters; the rest of the group is padding.
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[((bits >> (18 - 6 * index)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---- an image off the clipboard (`inputs.InputCompleter.get_completions`) -------------------------------------------------------- //

/// inputs.ClipboardError: the clipboard could not be read at all, which is not the same as holding no image
/// (0.2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardError(pub String);

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ClipboardError {}

/// The platform clipboard_image should behave as (sys.platform upstream).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Darwin,
    Linux,
    /// Windows, where this build adds an image reader that upstream does not have (`A-M9-05`).
    Windows,
    /// Anything else. Upstream has no branch for these in `clipboard_image`, so it returns `None`.
    Other,
}

impl Platform {
    /// The platform this binary runs on.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Darwin
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Other
        }
    }
}

/// The image on the clipboard as PNG bytes, or `None` (`inputs.InputCompleter.get_completions`).
///
/// macOS reads `PNGf` with `osascript` into a temporary file and falls back to `TIFF` converted by `sips`. Linux
/// asks `wl-paste --list-types` (Wayland) or `xclip -t TARGETS -o` (X11) whether `image/png` is offered before
/// asking for the bytes. **Windows is a deliberate capability expansion**: upstream's function only has `darwin`
/// and Linux branches (`inputs.FileIndex.list`), and here a `powershell -STA` child asks `System.Windows.Forms.
/// Clipboard` for a `CF_DIB` bitmap and saves it as PNG into a temporary file, which is read back. PowerShell and
/// `System.Drawing` are part of Windows itself, so this needs no new crate. Everything is best effort: a missing
/// PowerShell, a clipboard with no image, or a session without a usable desktop all answer `None`.
pub fn clipboard_image(platform: Platform, env: &mut dyn ClipboardEnv) -> Option<Vec<u8>> {
    clipboard_image_result(platform, env).ok().flatten()
}

/// inputs.clipboard_image in 0.2.2: the image on the clipboard as PNG bytes, None when it holds none, or the
/// reason the clipboard could not be read at all.
pub fn clipboard_image_result(
    platform: Platform,
    env: &mut dyn ClipboardEnv,
) -> Result<Option<Vec<u8>>, ClipboardError> {
    match platform {
        Platform::Darwin => darwin_image(env),
        Platform::Linux => linux_image(env),
        Platform::Windows => windows_image(env),
        Platform::Other => Ok(None),
    }
}

/// Convenience for the TUI driver: this platform's clipboard image with the real environment.
pub fn clipboard_image_now() -> Option<Vec<u8>> {
    let mut env = SystemEnv;
    clipboard_image(Platform::current(), &mut env)
}

/// clipboard_image_now preserving the reason a clipboard could not be read (0.2.2).
pub fn clipboard_image_result_now() -> Result<Option<Vec<u8>>, ClipboardError> {
    let mut env = SystemEnv;
    clipboard_image_result(Platform::current(), &mut env)
}

/// Turn a helper failure into ClipboardError: a timeout names the helper that did not answer, anything else
/// keeps the error text (inputs.clipboard_image except clauses).
fn helper_error(argv: &[&str], error: String) -> ClipboardError {
    if error.contains("timed out") {
        let program = argv
            .first()
            .map(|program| {
                Path::new(program)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| program.to_string())
            })
            .unwrap_or_default();
        ClipboardError(format!("{program} did not answer"))
    } else if error.is_empty() {
        ClipboardError("OSError".to_string())
    } else {
        ClipboardError(error)
    }
}

fn run_image(env: &mut dyn ClipboardEnv, argv: &[&str], timeout: Duration) -> Result<Output, ClipboardError> {
    env.run(argv, None, timeout).map_err(|error| helper_error(argv, error))
}

/// `None` for empty output, so a helper that replied with nothing is "no image" rather than a zero-byte one.
fn non_empty(data: Vec<u8>) -> Option<Vec<u8>> {
    if data.is_empty() {
        None
    } else {
        Some(data)
    }
}

/// Whether a helper's type listing offers `image/png`; upstream splits on whitespace (`inputs.find_images`).
fn offers_png(types: &[u8]) -> bool {
    String::from_utf8_lossy(types)
        .split_whitespace()
        .any(|kind| kind == "image/png")
}

fn linux_image(env: &mut dyn ClipboardEnv) -> Result<Option<Vec<u8>>, ClipboardError> {
    let wayland = env.var("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
    if wayland && env.which("wl-paste") {
        let types = run_image(env, &["wl-paste", "--list-types"], IMAGE_TIMEOUT)?;
        if offers_png(&types.stdout) {
            let data = run_image(env, &["wl-paste", "--type", "image/png"], IMAGE_TIMEOUT)?;
            return Ok(non_empty(data.stdout));
        }
        // 0.2.2: return None in the Wayland branch; a clipboard that was read and holds no PNG is an answer, not
        // a reason to ask X11 as well.
        return Ok(None);
    }
    if env.which("xclip") {
        let arguments = ["xclip", "-selection", "clipboard", "-t", "TARGETS", "-o"];
        let targets = run_image(env, &arguments, IMAGE_TIMEOUT)?;
        if offers_png(&targets.stdout) {
            let arguments = ["xclip", "-selection", "clipboard", "-t", "image/png", "-o"];
            let data = run_image(env, &arguments, IMAGE_TIMEOUT)?;
            return Ok(non_empty(data.stdout));
        }
        return Ok(None);
    }
    Err(ClipboardError(
        "install wl-clipboard (Wayland) or xclip (X11)".to_string(),
    ))
}

/// Windows: `arboard`'s image first, then the PowerShell fallback for clipboards it cannot decode.
///
/// `arboard` decodes the clipboard's PNG or `CF_DIBV5` pixels to RGBA, which [`encode_png`] stores as PNG. Clipboards
/// that only expose `CF_DIB`/`CF_BITMAP` (where `arboard` answers `ContentNotAvailable`) still go through PowerShell:
/// `System.Windows.Forms.Clipboard` asks for the image and `System.Drawing` saves it as PNG, which is read back here.
/// The script exits non-zero when the clipboard has no image (exit 3) or when it cannot reach the clipboard at all, so
/// both are the same quiet `None` here.
fn windows_image(env: &mut dyn ClipboardEnv) -> Result<Option<Vec<u8>>, ClipboardError> {
    // `R-M9-05` asks for the platform API first: `arboard` turns clipboard pixels into RGBA and the existing PNG
    // encoder stores them. The PowerShell path stays as the fallback for clipboards `arboard` cannot read.
    if let Some(data) = env.native_image() {
        return Ok(non_empty(data));
    }
    let program = windows_powershell(env);
    // `which` first: spawning a missing program would be an `Err`, which the caller cannot tell from a real failure.
    if !env.which(&program) {
        return Ok(None);
    }
    let temporary = TempDir::create().map_err(|error| ClipboardError(error.to_string()))?;
    let path = temporary.path.join("clip.png");
    let script = windows_script(&path);
    let arguments = [program.as_str(), "-NoProfile", "-STA", "-Command", script.as_str()];
    let output = run_image(env, &arguments, POWERSHELL_IMAGE_TIMEOUT)?;
    if !output.success {
        return Ok(None);
    }
    // A successful script always leaves the PNG behind; a zero-byte or absent file is "no image" like `sips` noise.
    let size = std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
    if size == 0 {
        return Ok(None);
    }
    let data = std::fs::read(&path).map_err(|error| ClipboardError(error.to_string()))?;
    Ok(non_empty(data))
}

/// Which PowerShell to run. `FREEHAND_CLIPBOARD_POWERSHELL` is the injection point a test (or a machine with only
/// `pwsh`) uses; a path is accepted, because `which` treats a path as "is this file there".
fn windows_powershell(env: &dyn ClipboardEnv) -> String {
    env.var("FREEHAND_CLIPBOARD_POWERSHELL")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "powershell".to_string())
}

/// The script that turns the clipboard image into `path`.
///
/// `exit 3` is "there is no image", which is a normal answer, not a failure of the helper. The path is passed as a
/// single-quoted PowerShell literal so a temporary directory containing spaces (or quotes) needs no further quoting.
fn windows_script(path: &Path) -> String {
    format!(
        "Add-Type -AssemblyName System.Windows.Forms\n\
         Add-Type -AssemblyName System.Drawing\n\
         if (-not [System.Windows.Forms.Clipboard]::ContainsImage()) {{ exit 3 }}\n\
         $image = [System.Windows.Forms.Clipboard]::GetImage()\n\
         $image.Save({}, [System.Drawing.Imaging.ImageFormat]::Png)\n\
         $image.Dispose()",
        ps_single_quoted(&path.to_string_lossy())
    )
}

/// A PowerShell single-quoted string: the only escape is a doubled quote.
pub fn ps_single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn darwin_image(env: &mut dyn ClipboardEnv) -> Result<Option<Vec<u8>>, ClipboardError> {
    let temporary = TempDir::create().map_err(|error| ClipboardError(error.to_string()))?;
    for (class, name) in [("PNGf", "clip.png"), ("TIFF", "clip.tiff")] {
        let path = temporary.path.join(name);
        // Upstream writes the clipboard through `osascript` because the clipboard class is only reachable from
        // AppleScript. The `try` is upstream's: an absent class leaves no file, which the size check below sees.
        let script = format!(
            "set f to (open for access POSIX file \"{}\" with write permission)\n\
             try\nwrite (the clipboard as \u{ab}class {class}\u{bb}) to f\nend try\nclose access f",
            path.display()
        );
        run_image(env, &["osascript", "-e", &script], IMAGE_TIMEOUT)?;
        let size = std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
        if size == 0 {
            continue;
        }
        let path = if class == "TIFF" {
            // TIFF is the old clipboard class; `sips` turns it into the PNG the rest of the program expects.
            let png = temporary.path.join("clip.png");
            let arguments = [
                "sips",
                "-s",
                "format",
                "png",
                &path.to_string_lossy(),
                "--out",
                &png.to_string_lossy(),
            ];
            run_image(env, &arguments, SIPS_TIMEOUT)?;
            png
        } else {
            path
        };
        let data = std::fs::read(&path).map_err(|error| ClipboardError(error.to_string()))?;
        return Ok(non_empty(data));
    }
    Ok(None)
}

static NEXT_TEMP_DIR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A throwaway directory, standing in for Python's `tempfile.TemporaryDirectory` on the macOS path.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create() -> io::Result<Self> {
        let base = std::env::temp_dir();
        let serial = NEXT_TEMP_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        for attempt in 0..100u32 {
            let path = base.join(format!("freehand-clipboard-{}-{serial}-{attempt}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no unused clipboard temporary directory",
        ))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

// ---- the real environment ------------------------------------------------------------------------------------ //

fn which_on_path(program: &str) -> bool {
    if program.contains(['/', '\\']) {
        return Path::new(program).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| executable(&directory, program))
}

#[cfg(windows)]
fn executable(directory: &Path, program: &str) -> bool {
    // `which` has to mean "would `Command::new` find it", and Windows resolves programs by extension.
    if directory.join(program).is_file() {
        return true;
    }
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    extensions
        .split(';')
        .filter(|extension| !extension.is_empty())
        .any(|extension| directory.join(format!("{program}{extension}")).is_file())
}

#[cfg(not(windows))]
fn executable(directory: &Path, program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    // An existing but non-executable file must not stop the helper chain (X E13): `which` semantics require the
    // executable bit.
    directory
        .join(program)
        .metadata()
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn run_process(argv: &[&str], input: Option<&[u8]>, timeout: Duration) -> Result<Output, String> {
    let (program, arguments) = argv.split_first().ok_or_else(|| "empty command".to_string())?;
    let mut command = Command::new(program);
    // Every clipboard helper (PowerShell on Windows included) is a console program; a GUI or TUI host must not get a
    // console window for each copy or paste.
    freehand_core::win::hide_console(&mut command);
    command
        .args(arguments)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdin = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    // The pipes are read on their own threads: an image can be far larger than a pipe buffer, so waiting for the
    // child while holding its stdout shut would deadlock exactly when it matters.
    std::thread::scope(|scope| {
        if let (Some(mut pipe), Some(bytes)) = (stdin, input) {
            scope.spawn(move || {
                // Dropping `pipe` closes stdin, so the helper sees EOF even when the write failed.
                let _ = pipe.write_all(bytes);
            });
        }
        let stdout = scope.spawn(move || read_all(stdout_pipe));
        let stderr = scope.spawn(move || read_all(stderr_pipe));
        let status = wait_with_timeout(&mut child, timeout);
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        match status {
            Ok(status) => Ok(Output {
                success: status.success(),
                stdout,
                stderr,
            }),
            Err(reason) => Err(reason),
        }
    })
}

fn read_all(pipe: Option<impl io::Read>) -> Vec<u8> {
    let mut buffer = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut buffer);
    }
    buffer
}

fn wait_with_timeout(child: &mut std::process::Child, timeout: Duration) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => return Err(error.to_string()),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {timeout:?}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- the Windows clipboard API (`R-M9-05`) -------------------------------------------------------------------- //

/// The platform clipboard write used by the mouse copy (`tui.py`'s `on_copy`): `arboard`'s `CF_UNICODETEXT` on
/// Windows, and the OSC 52 escape elsewhere (the terminal owns the clipboard there).
#[cfg(windows)]
pub fn set_text(text: &str) -> bool {
    native::set_text(text)
}

/// See the Windows counterpart: other platforms have no clipboard API here, so the terminal is asked with OSC 52.
#[cfg(not(windows))]
pub fn set_text(text: &str) -> bool {
    copy_to_stdout(text);
    true
}

/// The Windows clipboard through `arboard` (no hand-written Win32 FFI here any more).
///
/// Writing is `arboard::Clipboard::set_text` (`CF_UNICODETEXT`); reading is `arboard::Clipboard::get_image`, whose
/// RGBA pixels go through the same dependency-free [`encode_png`] as before. Nothing touches the clipboard until
/// `/copy` or a paste runs, and every failure — no interactive window station, the clipboard held by another
/// process for longer than `arboard`'s own retry window, no image in a format it decodes — is reported as
/// `false`/`None` so the caller falls back to the helper chain, PowerShell, or OSC 52 exactly as it did before.
///
/// The DIB layout the old reader decoded but `arboard` does not (`CF_DIB`, 24/32-bit) is covered by the PowerShell
/// fallback in [`windows_image`]; `arboard` reads `PNG` and `CF_DIBV5`.
#[cfg(windows)]
mod native {
    /// `CF_UNICODETEXT`, the platform clipboard write (`R-M9-05`'s native half of the text chain).
    pub fn set_text(text: &str) -> bool {
        let Ok(mut clipboard) = arboard::Clipboard::new() else {
            return false;
        };
        clipboard.set_text(text).is_ok()
    }

    /// The clipboard's image as PNG through `arboard`: its PNG/`CF_DIBV5` pixels become RGBA, which the existing
    /// stored-deflate [`super::encode_png`] writes as a PNG. `None` when the API refuses or has no image, so the
    /// PowerShell fallback can still serve a `CF_DIB`/`CF_BITMAP` clipboard.
    pub fn image_png() -> Option<Vec<u8>> {
        let mut clipboard = arboard::Clipboard::new().ok()?;
        let image = clipboard.get_image().ok()?;
        let width = u32::try_from(image.width).ok()?;
        let height = u32::try_from(image.height).ok()?;
        let pixels = image.width.checked_mul(image.height)?.checked_mul(4)?;
        if width == 0 || height == 0 || image.bytes.len() < pixels {
            return None;
        }
        Some(super::encode_png(width, height, &image.bytes))
    }
}

/// Decode a Windows device-independent bitmap into top-down RGBA.
///
/// Handles the two layouts a clipboard actually carries: 32-bit BI_RGB/BI_BITFIELDS (BGRA, bottom-up unless the
/// height is negative) and 24-bit BI_RGB (BGR). Palette or 16-bit bitmaps are refused rather than guessed — the
/// PowerShell fallback serves those.
///
/// Since the clipboard read moved to `arboard`, production no longer calls this decoder; it stays because the
/// recorded `R-M9-05` DIB tests drive it directly and the tests are the fixed baseline.
#[cfg(test)]
fn dib_to_rgba(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if dib.len() < 40 {
        return None;
    }
    let u32_at = |at: usize| -> u32 {
        let bytes = [dib[at], dib[at + 1], dib[at + 2], dib[at + 3]];
        u32::from_le_bytes(bytes)
    };
    let i32_at = |at: usize| -> i32 { u32_at(at) as i32 };
    let u16_at = |at: usize| -> u16 { u16::from_le_bytes([dib[at], dib[at + 1]]) };
    let header = u32_at(0) as usize;
    let width = i32_at(4);
    let height = i32_at(8);
    let bit_count = u16_at(14);
    let compression = u32_at(16);
    if header < 40 || width <= 0 || height == 0 || !matches!(bit_count, 24 | 32) {
        return None;
    }
    if !matches!(compression, 0 | 3) {
        return None;
    }
    let (width, tall) = (width as u32, height.unsigned_abs());
    // No palette for 24/32-bit, so the pixels start right after the header (a V5 header is 124 bytes).
    let pixels = header;
    let stride = ((width * bit_count as u32).div_ceil(32) * 4) as usize;
    let needed = pixels + stride * tall as usize;
    if dib.len() < needed {
        return None;
    }
    let top_down = height < 0;
    let mut rgba = vec![0u8; width as usize * tall as usize * 4];
    for row in 0..tall as usize {
        let source_row = if top_down { row } else { tall as usize - 1 - row };
        let base = pixels + source_row * stride;
        for column in 0..width as usize {
            let (b, g, r, a) = if bit_count == 32 {
                let at = base + column * 4;
                (dib[at], dib[at + 1], dib[at + 2], dib[at + 3])
            } else {
                let at = base + column * 3;
                (dib[at], dib[at + 1], dib[at + 2], 255)
            };
            let target = (row * width as usize + column) * 4;
            rgba[target] = r;
            rgba[target + 1] = g;
            rgba[target + 2] = b;
            // Many `CF_DIB` producers leave the 32-bit alpha byte at zero; treat "no alpha anywhere" as opaque.
            rgba[target + 3] = a;
        }
    }
    // A 32-bit bitmap whose alpha channel is entirely zero is opaque (the alpha byte carries no information).
    if bit_count == 32 && rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    Some((width, tall, rgba))
}

/// A minimal PNG encoder: 8-bit RGBA, one `zlib` stream with stored (uncompressed) deflate blocks.
///
/// Clipboard screenshots are stored once and read back by the runtime immediately; the stored-block encoding keeps
/// this dependency-free and byte-deterministic, which is all `A-M9-05` needs. Every chunk carries its own CRC.
#[cfg(any(windows, test))]
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for row in 0..height as usize {
        raw.push(0); // filter type 0 (None) for each scan line
        let start = row * width as usize * 4;
        raw.extend_from_slice(&rgba[start..start + width as usize * 4]);
    }
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &zlib_stored(&raw));
    png_chunk(&mut png, b"IEND", &[]);
    png
}

#[cfg(any(windows, test))]
fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// `zlib` with stored deflate blocks: 2-byte header, max 65535 bytes per block, Adler-32 trailer.
#[cfg(any(windows, test))]
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    } else {
        let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            out.push(if index + 1 == chunks.len() { 1 } else { 0 });
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

#[cfg(any(windows, test))]
fn crc32(bytes: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 != 0 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *entry = value;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc = table[((crc ^ byte as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

#[cfg(any(windows, test))]
fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in bytes {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests;
