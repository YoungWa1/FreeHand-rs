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
            match env.run(argv, Some(text.as_bytes()), COPY_TIMEOUT) {
                Ok(output) if output.success => return Ok(()),
                // A non-zero exit, a spawn failure or the timeout all stop the chain, as upstream's `break` does.
                _ => break,
            }
        }
    }
    out.write_all(&osc52(text))?;
    out.flush()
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

/// The platform `clipboard_image` should behave as (`sys.platform` upstream).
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
    let result = match platform {
        Platform::Darwin => darwin_image(env),
        Platform::Linux => linux_image(env),
        Platform::Windows => windows_image(env),
        Platform::Other => Ok(None),
    };
    result.ok().flatten()
}

/// Convenience for the TUI driver: this platform's clipboard image with the real environment.
pub fn clipboard_image_now() -> Option<Vec<u8>> {
    let mut env = SystemEnv;
    clipboard_image(Platform::current(), &mut env)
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

fn linux_image(env: &mut dyn ClipboardEnv) -> Result<Option<Vec<u8>>, String> {
    let wayland = env.var("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
    if wayland && env.which("wl-paste") {
        let types = env.run(&["wl-paste", "--list-types"], None, IMAGE_TIMEOUT)?;
        if offers_png(&types.stdout) {
            let data = env.run(&["wl-paste", "--type", "image/png"], None, IMAGE_TIMEOUT)?;
            return Ok(non_empty(data.stdout));
        }
        // No image/png on the Wayland clipboard: upstream falls on to the X11 probe instead of giving up.
    }
    if env.which("xclip") {
        let arguments = ["xclip", "-selection", "clipboard", "-t", "TARGETS", "-o"];
        let targets = env.run(&arguments, None, IMAGE_TIMEOUT)?;
        if offers_png(&targets.stdout) {
            let arguments = ["xclip", "-selection", "clipboard", "-t", "image/png", "-o"];
            let data = env.run(&arguments, None, IMAGE_TIMEOUT)?;
            return Ok(non_empty(data.stdout));
        }
    }
    Ok(None)
}

/// Windows: `arboard`'s image first, then the PowerShell fallback for clipboards it cannot decode.
///
/// `arboard` decodes the clipboard's PNG or `CF_DIBV5` pixels to RGBA, which [`encode_png`] stores as PNG. Clipboards
/// that only expose `CF_DIB`/`CF_BITMAP` (where `arboard` answers `ContentNotAvailable`) still go through PowerShell:
/// `System.Windows.Forms.Clipboard` asks for the image and `System.Drawing` saves it as PNG, which is read back here.
/// The script exits non-zero when the clipboard has no image (exit 3) or when it cannot reach the clipboard at all, so
/// both are the same quiet `None` here.
fn windows_image(env: &mut dyn ClipboardEnv) -> Result<Option<Vec<u8>>, String> {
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
    let temporary = TempDir::create().map_err(|error| error.to_string())?;
    let path = temporary.path.join("clip.png");
    let script = windows_script(&path);
    let arguments = [program.as_str(), "-NoProfile", "-STA", "-Command", script.as_str()];
    let output = env.run(&arguments, None, POWERSHELL_IMAGE_TIMEOUT)?;
    if !output.success {
        return Ok(None);
    }
    // A successful script always leaves the PNG behind; a zero-byte or absent file is "no image" like `sips` noise.
    let size = std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
    if size == 0 {
        return Ok(None);
    }
    let data = std::fs::read(&path).map_err(|error| error.to_string())?;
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

fn darwin_image(env: &mut dyn ClipboardEnv) -> Result<Option<Vec<u8>>, String> {
    let temporary = TempDir::create().map_err(|error| error.to_string())?;
    for (class, name) in [("PNGf", "clip.png"), ("TIFF", "clip.tiff")] {
        let path = temporary.path.join(name);
        // Upstream writes the clipboard through `osascript` because the clipboard class is only reachable from
        // AppleScript. The `try` is upstream's: an absent class leaves no file, which the size check below sees.
        let script = format!(
            "set f to (open for access POSIX file \"{}\" with write permission)\n\
             try\nwrite (the clipboard as \u{ab}class {class}\u{bb}) to f\nend try\nclose access f",
            path.display()
        );
        env.run(&["osascript", "-e", &script], None, IMAGE_TIMEOUT)?;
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
            env.run(&arguments, None, SIPS_TIMEOUT)?;
            png
        } else {
            path
        };
        let data = std::fs::read(&path).map_err(|error| error.to_string())?;
        return Ok(non_empty(data));
    }
    Ok(None)
}

/// A throwaway directory, standing in for Python's `tempfile.TemporaryDirectory` on the macOS path.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create() -> io::Result<Self> {
        let base = std::env::temp_dir();
        for attempt in 0..100u32 {
            let path = base.join(format!("freehand-clipboard-{}-{attempt}", std::process::id()));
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
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    /// A writer that records the bytes and whether the caller flushed.
    #[derive(Default)]
    struct Spy {
        bytes: Rc<RefCell<Vec<u8>>>,
        flushed: Rc<RefCell<bool>>,
    }

    impl Write for Spy {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            *self.flushed.borrow_mut() = true;
            Ok(())
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Call {
        argv: Vec<String>,
        input: Option<Vec<u8>>,
        timeout: Duration,
    }

    /// The injected environment: which programs exist, which variables are set and what `run` answers.
    #[derive(Default)]
    struct FakeEnv {
        programs: Vec<String>,
        vars: Vec<(String, String)>,
        replies: VecDeque<Result<Output, String>>,
        calls: Vec<Call>,
        /// Runs before the reply, for the macOS tests that need `osascript` to leave a file behind.
        effect: Option<Box<dyn FnMut(&[String])>>,
    }

    impl FakeEnv {
        fn with(programs: &[&str]) -> Self {
            Self {
                programs: programs.iter().map(|program| program.to_string()).collect(),
                ..Self::default()
            }
        }

        fn var(mut self, name: &str, value: &str) -> Self {
            self.vars.push((name.to_string(), value.to_string()));
            self
        }

        fn reply(mut self, success: bool, stdout: &[u8]) -> Self {
            self.replies.push_back(Ok(Output {
                success,
                stdout: stdout.to_vec(),
                stderr: Vec::new(),
            }));
            self
        }

        fn failure(mut self) -> Self {
            self.replies.push_back(Err("timed out".to_string()));
            self
        }

        fn effect(mut self, effect: impl FnMut(&[String]) + 'static) -> Self {
            self.effect = Some(Box::new(effect));
            self
        }

        fn calls(&self) -> &[Call] {
            &self.calls
        }
    }

    impl ClipboardEnv for FakeEnv {
        fn which(&self, program: &str) -> bool {
            self.programs.iter().any(|candidate| candidate == program)
        }

        fn var(&self, name: &str) -> Option<String> {
            self.vars
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        }

        fn run(&mut self, argv: &[&str], input: Option<&[u8]>, timeout: Duration) -> Result<Output, String> {
            let argv: Vec<String> = argv.iter().map(|argument| argument.to_string()).collect();
            self.calls.push(Call {
                argv: argv.clone(),
                input: input.map(|bytes| bytes.to_vec()),
                timeout,
            });
            if let Some(effect) = self.effect.as_mut() {
                effect(&argv);
            }
            self.replies.pop_front().unwrap_or_else(|| {
                Ok(Output {
                    success: true,
                    ..Output::default()
                })
            })
        }
    }

    fn copy_with(env: &mut FakeEnv, text: &str) -> (Vec<u8>, bool) {
        let spy = Spy::default();
        let mut spy = spy;
        copy_to_clipboard(text, env, &mut spy).expect("the writer cannot fail");
        let bytes = spy.bytes.borrow().clone();
        let flushed = *spy.flushed.borrow();
        (bytes, flushed)
    }

    #[test]
    fn base64_matches_python_b64encode() {
        // Empty input must stay empty: an OSC 52 with no payload is still a valid "clear the clipboard" write.
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        // UTF-8 bytes, not code points: `中文` is E4 B8 AD E6 96 87.
        assert_eq!(base64("中文".as_bytes()), "5Lit5paH");
    }

    #[test]
    fn osc52_is_the_escape_the_terminal_reads() {
        assert_eq!(osc52("hi"), b"\x1b]52;c;aGk=\x07");
        assert_eq!(osc52(""), b"\x1b]52;c;\x07");
        // The payload is the base64 of the UTF-8 bytes, so the sequence is pure ASCII whatever the text was.
        assert_eq!(osc52("中文"), b"\x1b]52;c;5Lit5paH\x07");
    }

    #[test]
    fn copy_tries_pbcopy_first_and_stops_when_it_works() {
        let mut env = FakeEnv::with(&["pbcopy", "wl-copy", "xclip"]).reply(true, b"");
        let (written, _) = copy_with(&mut env, "你好");
        assert!(written.is_empty(), "a helper that took the text needs no OSC 52");
        assert_eq!(env.calls().len(), 1);
        assert_eq!(env.calls()[0].argv, vec!["pbcopy"]);
        assert_eq!(env.calls()[0].input.as_deref(), Some("你好".as_bytes()));
        assert_eq!(env.calls()[0].timeout, COPY_TIMEOUT);
    }

    #[test]
    fn copy_walks_the_helpers_in_order() {
        // No pbcopy: wl-copy is the next one, and it succeeds.
        let mut env = FakeEnv::with(&["wl-copy", "xclip", "clip"]).reply(true, b"");
        let _ = copy_with(&mut env, "text");
        assert_eq!(env.calls().len(), 1);
        assert_eq!(env.calls()[0].argv, vec!["wl-copy"]);

        // Neither of those: xclip gets the upstream flags, ahead of Windows' clip.
        let mut env = FakeEnv::with(&["xclip", "clip"]).reply(true, b"");
        let _ = copy_with(&mut env, "text");
        assert_eq!(env.calls()[0].argv, vec!["xclip", "-selection", "clipboard"]);
    }

    #[test]
    fn copy_uses_clip_exe_last_before_osc52() {
        // The Windows helper: on a real Windows this is the one that exists, and its argv is the bare program.
        let mut env = FakeEnv::with(&["clip"]).reply(true, b"");
        let (written, _) = copy_with(&mut env, "hello");
        assert!(written.is_empty(), "clip.exe took the text, so no OSC 52");
        assert_eq!(env.calls().len(), 1);
        assert_eq!(env.calls()[0].argv, vec!["clip"]);
        assert_eq!(env.calls()[0].input.as_deref(), Some(b"hello".as_ref()));
        assert_eq!(env.calls()[0].timeout, COPY_TIMEOUT);
    }

    #[test]
    fn a_failing_xclip_is_not_followed_by_clip() {
        // Upstream's `break` is about a helper that exists: one broken helper must not hand the text to another
        // program, and that holds for the Windows entry too even though the two never coexist in practice.
        let mut env = FakeEnv::with(&["xclip", "clip"]).reply(false, b"");
        let (written, _) = copy_with(&mut env, "text");
        assert_eq!(written, osc52("text"));
        assert_eq!(env.calls().len(), 1);
    }

    #[test]
    fn copy_falls_back_to_osc52_when_no_helper_exists() {
        let mut env = FakeEnv::with(&[]);
        let (written, flushed) = copy_with(&mut env, "clip me");
        assert_eq!(written, osc52("clip me"));
        assert!(flushed, "the escape has to reach the terminal");
        assert!(env.calls().is_empty());
    }

    #[test]
    fn copy_skips_helpers_over_ssh_and_writes_osc52() {
        let mut env = FakeEnv::with(&["pbcopy", "wl-copy", "xclip"]).var("SSH_CONNECTION", "10.0.0.1 1 2 3");
        let (written, _) = copy_with(&mut env, "remote");
        assert_eq!(written, osc52("remote"));
        assert!(
            env.calls().is_empty(),
            "a remote helper would write the wrong clipboard"
        );
    }

    #[test]
    fn an_empty_ssh_connection_variable_does_not_skip_the_helpers() {
        // `os.environ.get("SSH_CONNECTION")` is falsy for "", so upstream still tries the helpers.
        let mut env = FakeEnv::with(&["pbcopy"]).var("SSH_CONNECTION", "").reply(true, b"");
        let (written, _) = copy_with(&mut env, "text");
        assert!(written.is_empty());
        assert_eq!(env.calls().len(), 1);
    }

    #[test]
    fn a_failing_helper_does_not_hand_the_text_to_the_next_one() {
        let mut env = FakeEnv::with(&["pbcopy", "wl-copy", "xclip"]).failure();
        let (written, _) = copy_with(&mut env, "text");
        assert_eq!(written, osc52("text"));
        assert_eq!(
            env.calls().len(),
            1,
            "upstream breaks out of the chain on an OSError or timeout"
        );
        assert_eq!(
            env.calls()[0].timeout,
            COPY_TIMEOUT,
            "a hung helper is killed after two seconds"
        );
    }

    #[test]
    fn a_non_zero_exit_falls_back_to_osc52() {
        let mut env = FakeEnv::with(&["pbcopy", "wl-copy"]).reply(false, b"");
        let (written, _) = copy_with(&mut env, "text");
        assert_eq!(written, osc52("text"));
        assert_eq!(env.calls().len(), 1, "check=True makes a non-zero exit end the chain");
    }

    #[test]
    fn image_on_other_platforms_is_none_like_upstream() {
        // Everything is "installed" and would answer; a platform upstream has no branch for returns None.
        let mut env = FakeEnv::with(&["wl-paste", "xclip", "osascript", "powershell"]).reply(true, b"image/png");
        assert_eq!(clipboard_image(Platform::Other, &mut env), None);
        assert!(env.calls().is_empty());
    }

    #[test]
    fn image_linux_does_not_read_when_the_targets_lack_png() {
        let mut env = FakeEnv::with(&["xclip"]).reply(true, b"UTF8_STRING\nimage/jpeg\n");
        assert_eq!(clipboard_image(Platform::Linux, &mut env), None);
        assert_eq!(
            env.calls().len(),
            1,
            "the bytes are only asked for after the type check"
        );
        assert_eq!(
            env.calls()[0].argv,
            vec!["xclip", "-selection", "clipboard", "-t", "TARGETS", "-o"]
        );
    }

    #[test]
    fn image_linux_reads_xclip_png_with_the_upstream_arguments() {
        let mut env = FakeEnv::with(&["xclip"])
            .reply(true, b"TARGETS\nimage/png")
            .reply(true, b"\x89PNG\r\n");
        assert_eq!(
            clipboard_image(Platform::Linux, &mut env),
            Some(b"\x89PNG\r\n".to_vec())
        );
        assert_eq!(
            env.calls()[1].argv,
            vec!["xclip", "-selection", "clipboard", "-t", "image/png", "-o"]
        );
        assert_eq!(env.calls()[1].timeout, IMAGE_TIMEOUT);
    }

    #[test]
    fn image_linux_prefers_wl_paste_on_wayland() {
        let mut env = FakeEnv::with(&["wl-paste", "xclip"])
            .var("WAYLAND_DISPLAY", "wayland-0")
            .reply(true, b"text/plain image/png")
            .reply(true, b"png-bytes");
        assert_eq!(clipboard_image(Platform::Linux, &mut env), Some(b"png-bytes".to_vec()));
        assert_eq!(env.calls()[0].argv, vec!["wl-paste", "--list-types"]);
        assert_eq!(env.calls()[1].argv, vec!["wl-paste", "--type", "image/png"]);
        assert_eq!(
            env.calls().len(),
            2,
            "xclip is not consulted when Wayland had the image"
        );
    }

    #[test]
    fn image_linux_without_wayland_png_falls_through_to_xclip() {
        let mut env = FakeEnv::with(&["wl-paste", "xclip"])
            .var("WAYLAND_DISPLAY", "wayland-0")
            .reply(true, b"text/plain")
            .reply(true, b"image/png")
            .reply(true, b"png-bytes");
        assert_eq!(clipboard_image(Platform::Linux, &mut env), Some(b"png-bytes".to_vec()));
        let arguments: Vec<&[String]> = env.calls().iter().map(|call| call.argv.as_slice()).collect();
        assert_eq!(
            arguments,
            vec![
                &["wl-paste".to_string(), "--list-types".to_string()][..],
                &[
                    "xclip".to_string(),
                    "-selection".to_string(),
                    "clipboard".to_string(),
                    "-t".to_string(),
                    "TARGETS".to_string(),
                    "-o".to_string()
                ][..],
                &[
                    "xclip".to_string(),
                    "-selection".to_string(),
                    "clipboard".to_string(),
                    "-t".to_string(),
                    "image/png".to_string(),
                    "-o".to_string()
                ][..],
            ]
        );
    }

    #[test]
    fn image_linux_probe_failure_is_none_without_trying_xclip() {
        // The outer `except` in upstream wraps the whole function: a failed probe is not followed by the next one.
        let mut env = FakeEnv::with(&["wl-paste", "xclip"])
            .var("WAYLAND_DISPLAY", "wayland-0")
            .failure();
        assert_eq!(clipboard_image(Platform::Linux, &mut env), None);
        assert_eq!(env.calls().len(), 1);
    }

    #[test]
    fn image_linux_empty_bytes_are_none() {
        let mut env = FakeEnv::with(&["xclip"]).reply(true, b"image/png").reply(true, b"");
        assert_eq!(clipboard_image(Platform::Linux, &mut env), None);
    }

    /// Pull the target path out of the AppleScript `copy_to_clipboard`-style `POSIX file "..."`.
    fn script_target(script: &str) -> PathBuf {
        let start = script.find("POSIX file \"").expect("the script names a file") + "POSIX file \"".len();
        let rest = &script[start..];
        let end = rest
            .find("\" with write permission")
            .expect("the script closes the quote");
        PathBuf::from(&rest[..end])
    }

    #[test]
    fn image_darwin_reads_png_through_osascript() {
        let mut env = FakeEnv::with(&["osascript"]).effect(|argv| {
            if argv[0] != "osascript" {
                return;
            }
            let script = &argv[2];
            if script.contains("\u{ab}class PNGf\u{bb}") {
                std::fs::write(script_target(script), b"png-bytes").expect("write fake clipboard file");
            }
        });
        assert_eq!(clipboard_image(Platform::Darwin, &mut env), Some(b"png-bytes".to_vec()));
        assert_eq!(env.calls().len(), 1);
        assert_eq!(env.calls()[0].argv[..2], ["osascript".to_string(), "-e".to_string()]);
        assert!(env.calls()[0].argv[2].contains("clip.png"));
        assert_eq!(env.calls()[0].timeout, IMAGE_TIMEOUT);
    }

    #[test]
    fn image_darwin_converts_tiff_with_sips() {
        let mut env = FakeEnv::with(&["osascript", "sips"]).effect(|argv| match argv[0].as_str() {
            "osascript" => {
                let script = &argv[2];
                if script.contains("\u{ab}class TIFF\u{bb}") {
                    std::fs::write(script_target(script), b"tiff-bytes").expect("write fake TIFF");
                }
            }
            "sips" => {
                let out = argv[argv.len() - 1].clone();
                std::fs::write(out, b"converted-png").expect("write converted PNG");
            }
            _ => {}
        });
        assert_eq!(
            clipboard_image(Platform::Darwin, &mut env),
            Some(b"converted-png".to_vec())
        );
        assert_eq!(env.calls().len(), 3);
        assert!(env.calls()[0].argv[2].contains("\u{ab}class PNGf\u{bb}"));
        assert!(env.calls()[1].argv[2].contains("\u{ab}class TIFF\u{bb}"));
        assert_eq!(env.calls()[2].argv[0], "sips");
        assert_eq!(
            env.calls()[2].argv[1..4],
            ["-s".to_string(), "format".to_string(), "png".to_string()]
        );
        assert_eq!(env.calls()[2].timeout, SIPS_TIMEOUT);
    }

    #[test]
    fn image_darwin_with_nothing_on_the_clipboard_is_none() {
        // `osascript` succeeds but writes no file for either class, which is upstream's empty-clipboard case.
        let mut env = FakeEnv::with(&["osascript"]);
        assert_eq!(clipboard_image(Platform::Darwin, &mut env), None);
        assert_eq!(env.calls().len(), 2);
    }

    #[test]
    fn image_darwin_osascript_failure_is_none() {
        let mut env = FakeEnv::with(&["osascript"]).failure();
        assert_eq!(clipboard_image(Platform::Darwin, &mut env), None);
        assert_eq!(env.calls().len(), 1);
    }

    /// Pull the `$image.Save('...')` path out of the Windows helper script.
    fn windows_script_target(script: &str) -> PathBuf {
        let start = script.find("$image.Save('").expect("the script saves the image") + "$image.Save('".len();
        let rest = &script[start..];
        let end = rest
            .find("', [System.Drawing.Imaging.ImageFormat]::Png)")
            .expect("the format argument");
        PathBuf::from(rest[..end].replace("''", "'"))
    }

    /// The script path is only checkable this way: the temporary directory itself is not injectable.
    #[test]
    fn ps_single_quoted_doubles_only_the_quote() {
        assert_eq!(ps_single_quoted("C:\\a b\\clip.png"), "'C:\\a b\\clip.png'");
        assert_eq!(ps_single_quoted("C:\\it's\\clip.png"), "'C:\\it''s\\clip.png'");
        assert_eq!(ps_single_quoted(""), "''");
    }

    #[test]
    fn windows_script_saves_the_clipboard_image_as_png() {
        let path = Path::new("C:\\temp\\it's here\\clip.png");
        let script = windows_script(path);
        assert!(script.contains("[System.Windows.Forms.Clipboard]::ContainsImage()"));
        assert!(script.contains("[System.Windows.Forms.Clipboard]::GetImage()"));
        assert!(script.contains("[System.Drawing.Imaging.ImageFormat]::Png"));
        // The doubled quote is how the path survives PowerShell's single-quoted literal.
        assert!(script.contains("$image.Save('C:\\temp\\it''s here\\clip.png'"));
        // No image is a normal answer, not a helper failure the caller has to distinguish.
        assert!(script.contains("exit 3"));
    }

    #[test]
    fn image_windows_asks_powershell_in_sta_and_reads_the_png() {
        let mut env = FakeEnv::with(&["powershell"]).effect(|argv| {
            if argv[0] != "powershell" || argv.len() < 5 {
                return;
            }
            std::fs::write(windows_script_target(&argv[4]), b"\x89PNG\r\n\x1a\n").expect("write fake PNG");
        });
        assert_eq!(
            clipboard_image(Platform::Windows, &mut env),
            Some(b"\x89PNG\r\n\x1a\n".to_vec())
        );
        assert_eq!(env.calls().len(), 1);
        let argv = &env.calls()[0].argv;
        assert_eq!(argv[0], "powershell");
        assert_eq!(
            argv[1..4],
            ["-NoProfile".to_string(), "-STA".to_string(), "-Command".to_string()]
        );
        assert_eq!(env.calls()[0].timeout, POWERSHELL_IMAGE_TIMEOUT);
    }

    #[test]
    fn image_windows_without_an_image_is_none() {
        // `ContainsImage` was false, so the script exited 3 and left no file: the same quiet None as macOS/Linux.
        let mut env = FakeEnv::with(&["powershell"]).reply(false, b"");
        assert_eq!(clipboard_image(Platform::Windows, &mut env), None);
        assert_eq!(env.calls().len(), 1);
    }

    #[test]
    fn image_windows_success_without_a_file_is_none() {
        // Defensive: a helper that claims success but wrote nothing has no image to offer.
        let mut env = FakeEnv::with(&["powershell"]).reply(true, b"");
        assert_eq!(clipboard_image(Platform::Windows, &mut env), None);
    }

    #[test]
    fn image_windows_missing_powershell_is_none_without_running_anything() {
        let mut env = FakeEnv::with(&[]);
        assert_eq!(clipboard_image(Platform::Windows, &mut env), None);
        assert!(env.calls().is_empty());
    }

    #[test]
    fn image_windows_powershell_path_is_injectable() {
        // A machine where only `pwsh` is on PATH, or a test double: the variable names the program to run.
        let program = "C:\\tools\\pwsh.exe";
        let mut env = FakeEnv::with(&[program])
            .var("FREEHAND_CLIPBOARD_POWERSHELL", program)
            .effect(move |argv| {
                if argv[0] == program && argv.len() >= 5 {
                    std::fs::write(windows_script_target(&argv[4]), b"png").expect("write fake PNG");
                }
            });
        assert_eq!(clipboard_image(Platform::Windows, &mut env), Some(b"png".to_vec()));
        assert_eq!(env.calls()[0].argv[0], program);
    }

    #[test]
    fn image_windows_empty_override_falls_back_to_powershell() {
        let mut env = FakeEnv::with(&["powershell"]).var("FREEHAND_CLIPBOARD_POWERSHELL", "  ");
        assert_eq!(clipboard_image(Platform::Windows, &mut env), None);
        assert_eq!(env.calls()[0].argv[0], "powershell");
    }

    // ---- the one test that uses the real clipboard --------------------------------------------------------------

    /// Run PowerShell and return whether it succeeded plus its trimmed stdout.
    ///
    /// `[Console]::OutputEncoding` is set first: Windows PowerShell writes a redirected stdout in the console code
    /// page (GBK on this machine), which turns `—`, `剪贴板` and `✓` into `?` before the bytes ever reach this
    /// process. The production paths use the Win32 clipboard API and never go through PowerShell; only this helper
    /// does.
    #[cfg(windows)]
    fn powershell(script: &str) -> Option<(bool, String)> {
        let mut command = Command::new("powershell");
        freehand_core::win::hide_console(&mut command);
        let script = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}");
        let output = command
            .args(["-NoProfile", "-STA", "-Command", &script])
            .output()
            .ok()?;
        Some((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    }

    /// Whether this process can reach a clipboard at all: session 0 and a non-interactive window station cannot.
    #[cfg(windows)]
    fn interactive_desktop() -> bool {
        matches!(powershell("[Environment]::UserInteractive"), Some((true, text)) if text.eq_ignore_ascii_case("true"))
    }

    /// A real-clipboard test skips loudly on a host without a desktop and fails when `FREEHAND_REQUIRE_DEPS=1`
    /// is set, so a green run there means the clipboard path really ran.
    #[cfg(windows)]
    fn skip_without_dependency(test: &str, reason: &str) {
        if std::env::var_os("FREEHAND_REQUIRE_DEPS").is_some() {
            panic!("{test}: {reason} (FREEHAND_REQUIRE_DEPS is set)");
        }
        eprintln!("SKIP {test}: {reason}");
    }

    /// Put a real string on the real clipboard through the Win32 path and read it back with the platform API.
    ///
    /// `R-M9-05`'s text chain: `CF_UNICODETEXT` here, the read done by PowerShell only because the read side is not
    /// part of the TUI (a paste comes in as terminal input). The previous clipboard text is restored.
    /// The clipboard is one global resource: the two real-clipboard tests take turns, or one reads back what the
    /// other just wrote.
    #[cfg(windows)]
    fn clipboard_serial() -> std::sync::MutexGuard<'static, ()> {
        use std::sync::{Mutex, OnceLock};
        static SERIAL: OnceLock<Mutex<()>> = OnceLock::new();
        SERIAL
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(windows)]
    #[test]
    fn windows_text_round_trip_through_the_real_clipboard() {
        let _serial = clipboard_serial();
        if !interactive_desktop() {
            skip_without_dependency(
                "windows_text_round_trip_through_the_real_clipboard",
                "no interactive desktop session",
            );
            return;
        }
        let previous =
            powershell("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::GetText()")
                .map(|(_, text)| text)
                .unwrap_or_default();
        let sample = "Freehand clipboard — 剪贴板 ✓";
        let mut env = SystemEnv;
        assert!(
            env.native_set_text(sample),
            "CF_UNICODETEXT write must succeed on an interactive desktop"
        );
        let read =
            powershell("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::GetText()")
                .expect("PowerShell reads the clipboard");
        assert!(read.0, "the read script ran");
        assert_eq!(read.1, sample, "the Win32 write holds UTF-16 text unchanged");
        // Restore whatever was there before, and never leave the test sample behind on failure.
        let restore = if previous.is_empty() {
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::Clear()".to_string()
        } else {
            format!(
                "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::SetText({})",
                ps_single_quoted(&previous)
            )
        };
        let _ = powershell(&restore);
    }

    /// Put a real bitmap on the real clipboard, read it back through the production path, then restore the text.
    ///
    /// A machine without an interactive desktop (a service, a build agent's session 0) skips with the reason
    /// printed instead of failing: the feature is correct there, it just cannot be exercised.
    #[cfg(windows)]
    #[test]
    fn windows_image_round_trip_through_the_real_clipboard() {
        let _serial = clipboard_serial();
        if !interactive_desktop() {
            skip_without_dependency(
                "windows_image_round_trip_through_the_real_clipboard",
                "no interactive desktop session ([Environment]::UserInteractive is not True)",
            );
            return;
        }
        // The clipboard is shared with the person using this machine: save what is there and put it back.
        let previous = powershell("Get-Clipboard -Raw")
            .map(|(_, text)| text)
            .unwrap_or_default();
        let placed = powershell(
            "Add-Type -AssemblyName System.Windows.Forms\n\
             Add-Type -AssemblyName System.Drawing\n\
             $bitmap = New-Object System.Drawing.Bitmap 8, 8\n\
             $bitmap.SetPixel(0, 0, [System.Drawing.Color]::Red)\n\
             [System.Windows.Forms.Clipboard]::SetImage($bitmap)\n\
             $bitmap.Dispose()",
        );
        if !matches!(placed, Some((true, _))) {
            skip_without_dependency(
                "windows_image_round_trip_through_the_real_clipboard",
                "SetImage failed in this session",
            );
            return;
        }
        let image = clipboard_image_now();
        // Restore before asserting: a failed assertion must not leave the test bitmap on the clipboard.
        let restore = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             [System.Windows.Forms.Clipboard]::SetText({})",
            ps_single_quoted(&previous)
        );
        let _ = powershell(&restore);
        let image = image.expect("a bitmap was on the clipboard, so clipboard_image_now must return PNG bytes");
        assert!(
            image.starts_with(b"\x89PNG\r\n\x1a\n"),
            "PowerShell saved a PNG; got {} bytes starting {:?}",
            image.len(),
            &image[..image.len().min(8)]
        );
    }

    // ---- `R-M9-05`'s Win32 half: DIB decoding and the dependency-free PNG encoder -------------------------------
    //
    // The clipboard itself needs a real window station, so only the pure halves are tested here; the round-trip test
    // above covers the OS path when this machine has an interactive session.

    /// A 2x2 32-bit bottom-up DIB: bottom row red/green, top row blue/white.
    fn two_by_two_dib() -> Vec<u8> {
        let mut dib = Vec::new();
        let mut header = [0u8; 40];
        header[0..4].copy_from_slice(&40u32.to_le_bytes()); // biSize
        header[4..8].copy_from_slice(&2i32.to_le_bytes()); // biWidth
        header[8..12].copy_from_slice(&2i32.to_le_bytes()); // biHeight (bottom-up)
        header[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
        header[14..16].copy_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib.extend_from_slice(&header);
        // B, G, R, A order, bottom row first.
        dib.extend_from_slice(&[0, 0, 255, 255, 0, 255, 0, 255]); // red, green
        dib.extend_from_slice(&[255, 0, 0, 255, 255, 255, 255, 255]); // blue, white
        dib
    }

    #[test]
    fn a_dib_is_converted_to_top_down_rgba() {
        let (width, height, rgba) = dib_to_rgba(&two_by_two_dib()).expect("a 32-bit BI_RGB bitmap");
        assert_eq!((width, height), (2, 2));
        assert_eq!(
            rgba,
            vec![
                0, 0, 255, 255, // top-left: blue
                255, 255, 255, 255, // top-right: white
                255, 0, 0, 255, // bottom-left: red
                0, 255, 0, 255, // bottom-right: green
            ],
            "a bottom-up bitmap is flipped, and BGRA becomes RGBA"
        );
    }

    #[test]
    fn a_top_down_32_bit_dib_with_no_alpha_is_opaque() {
        let mut dib = two_by_two_dib();
        dib[8..12].copy_from_slice(&(-2i32).to_le_bytes()); // negative height: rows are stored top-down
        for pixel in dib[40..].as_chunks_mut::<4>().0 {
            pixel[3] = 0; // many producers leave the alpha byte at zero
        }
        let (_, _, rgba) = dib_to_rgba(&dib).expect("a top-down bitmap");
        assert_eq!(
            rgba[0..4],
            [255, 0, 0, 255],
            "the stored first row is the top row when the height is negative"
        );
        assert!(
            rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
            "no alpha anywhere means opaque"
        );
    }

    #[test]
    fn an_unsupported_dib_layout_is_refused_rather_than_guessed() {
        let mut dib = two_by_two_dib();
        dib[14..16].copy_from_slice(&16u16.to_le_bytes()); // 16 bpp needs colour masks this converter does not model
        assert!(dib_to_rgba(&dib).is_none());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS with masks is not read past the header
        dib.truncate(30);
        assert!(dib_to_rgba(&dib).is_none(), "a truncated bitmap is not decoded");
    }

    #[test]
    fn the_png_encoder_writes_stored_zlib_and_valid_crcs() {
        let rgba = vec![
            0, 0, 255, 255, // blue
            255, 255, 255, 255, // white
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
        ];
        let png = encode_png(2, 2, &rgba);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let mut at = 8;
        let mut chunks = Vec::new();
        while at < png.len() {
            let length = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) as usize;
            let kind = &png[at + 4..at + 8];
            let data = &png[at + 8..at + 8 + length];
            let stored = u32::from_be_bytes([
                png[at + 8 + length],
                png[at + 8 + length + 1],
                png[at + 8 + length + 2],
                png[at + 8 + length + 3],
            ]);
            let mut covered = Vec::new();
            covered.extend_from_slice(kind);
            covered.extend_from_slice(data);
            assert_eq!(
                stored,
                crc32(&covered),
                "chunk {:?} carries its own CRC",
                std::str::from_utf8(kind)
            );
            chunks.push((kind.to_vec(), data.to_vec()));
            at += 12 + length;
        }
        assert_eq!(chunks.len(), 3, "IHDR, IDAT, IEND");
        assert_eq!(chunks[0].1[0..4], [0, 0, 0, 2], "width");
        assert_eq!(chunks[0].1[4..8], [0, 0, 0, 2], "height");
        assert_eq!(chunks[0].1[8..13], [8, 6, 0, 0, 0], "8-bit RGBA, no interlace");

        let zlib = &chunks[1].1;
        assert_eq!(&zlib[..2], &[0x78, 0x01], "a zlib header");
        // One final stored block: BFINAL=1, BTYPE=00, then the scan lines each prefixed by filter type 0.
        assert_eq!(zlib[2], 1);
        let length = u16::from_le_bytes([zlib[3], zlib[4]]) as usize;
        assert_eq!(
            length,
            2 * (1 + 2 * 4),
            "two scan lines, each 1 filter byte + 8 pixel bytes"
        );
        let mut raw = Vec::new();
        for row in 0..2 {
            raw.push(0);
            raw.extend_from_slice(&rgba[row * 8..row * 8 + 8]);
        }
        assert_eq!(
            &zlib[7..7 + length],
            raw.as_slice(),
            "stored bytes are the filtered scan lines"
        );
        assert_eq!(
            &zlib[zlib.len() - 4..],
            &adler32(&raw).to_be_bytes(),
            "the Adler-32 covers the uncompressed scan lines"
        );
    }
}
