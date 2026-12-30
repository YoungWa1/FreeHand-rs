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
    // `clip.exe` reads the console's code page unless the text starts with a UTF-16 byte order mark, so on Windows it
    // is fed UTF-16 (`tui.copy_to_clipboard`'s `text.encode("utf-16" if windows else "utf-8")`).
    assert_eq!(
        env.calls()[0].input.as_deref(),
        Some(helper_input("clip", "hello", cfg!(windows)).as_slice())
    );
    assert_eq!(env.calls()[0].timeout, COPY_TIMEOUT);
}

#[test]
fn clip_is_fed_utf16_with_a_byte_order_mark_and_the_others_utf8() {
    // `"hi".encode("utf-16")` in Python: the BOM, then each UTF-16 little-endian code unit — so `你好` survives the
    // console's code page.
    assert_eq!(
        helper_input("clip", "hi", true),
        vec![0xFF, 0xFE, b'h', 0x00, b'i', 0x00]
    );
    assert_eq!(
        helper_input("clip", "你", true),
        vec![0xFF, 0xFE, 0x60, 0x4F],
        "one wide character is one UTF-16 unit"
    );
    // Outside Windows nothing changes: every helper takes the UTF-8 bytes of the text.
    assert_eq!(helper_input("clip", "你", false), "你".as_bytes());
    assert_eq!(helper_input("pbcopy", "你", true), "你".as_bytes());
    assert_eq!(helper_input("wl-copy", "hi", true), b"hi".to_vec());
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
fn image_linux_without_wayland_png_is_none_and_does_not_ask_xclip() {
    // 0.2.2: the Wayland branch returns None when wl-paste holds no PNG; it is not a reason to probe X11 too.
    let mut env = FakeEnv::with(&["wl-paste", "xclip"])
        .var("WAYLAND_DISPLAY", "wayland-0")
        .reply(true, b"text/plain")
        .reply(true, b"image/png")
        .reply(true, b"png-bytes");
    assert_eq!(clipboard_image(Platform::Linux, &mut env), None);
    assert_eq!(env.calls().len(), 1);
    assert_eq!(env.calls()[0].argv, vec!["wl-paste", "--list-types"]);
}

#[test]
fn clipboard_errors_name_a_missing_reader_and_a_timeout() {
    // 0.2.2: a clipboard that cannot be read is not the same as one holding no image.
    let mut env = FakeEnv::default();
    assert_eq!(
        clipboard_image_result(Platform::Linux, &mut env)
            .unwrap_err()
            .to_string(),
        "install wl-clipboard (Wayland) or xclip (X11)"
    );
    let mut env = FakeEnv::with(&["wl-paste"])
        .var("WAYLAND_DISPLAY", "wayland-0")
        .failure();
    assert_eq!(
        clipboard_image_result(Platform::Linux, &mut env)
            .unwrap_err()
            .to_string(),
        "wl-paste did not answer"
    );
    let mut env = FakeEnv::with(&["xclip"]).reply(true, b"UTF8_STRING\n");
    assert_eq!(clipboard_image_result(Platform::Linux, &mut env), Ok(None));
    // macOS: osascript timing out names the helper, as upstream's subprocess.TimeoutExpired clause does.
    let mut env = FakeEnv::default().failure();
    assert_eq!(
        clipboard_image_result(Platform::Darwin, &mut env)
            .unwrap_err()
            .to_string(),
        "osascript did not answer"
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
    let read = powershell("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::GetText()")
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
