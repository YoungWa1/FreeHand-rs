//! Windows console suppression.
//!
//! `git`, `bash`, `taskkill` and friends are console programs. A GUI process that starts one without
//! `CREATE_NO_WINDOW` gets a console window for it, and when the caller is a page polling for state the result is a
//! black window appearing and disappearing over and over — which looks exactly like the application flashing. Every
//! spawn in this workspace goes through this helper for that reason.

/// Hide the console window a child process would otherwise open.
#[cfg(windows)]
pub fn hide_console(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Nothing to do off Windows, where this only exists so callers need no `cfg`.
#[cfg(not(windows))]
pub fn hide_console(_command: &mut std::process::Command) {}

/// A `std::process::Command` that will not open a console window.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    hide_console(&mut command);
    command
}

/// Open a file, folder or URL in the desktop's own handler.
///
/// Windows: `ShellExecuteW(…, "open", …)`. It is the API `cmd /c start` wraps, but it takes the path as a single wide
/// string — there is no command line for `&`, `%VAR%` or quotes to be interpreted in — and it returns immediately
/// instead of handing back a child's exit code (`explorer.exe` reports 1 even when it opened the folder).
///
/// Unix: `open` on macOS, `xdg-open` elsewhere, started and not waited for.
#[cfg(windows)]
pub fn shell_open(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;

    type Handle = *mut std::ffi::c_void;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            window: Handle,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> Handle;
    }
    const SW_SHOWNORMAL: i32 = 1;

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let file = wide(path.as_os_str());
    // SAFETY: two NUL-terminated strings that outlive the call, a null parent/handle and the documented show code; the
    // return value is a status word, not an owned handle, so nothing is closed here.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(std::io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}

/// Open a file, folder or URL with the platform's handler (see the Windows form for why this is not `xdg-open` there).
#[cfg(not(windows))]
pub fn shell_open(path: &std::path::Path) -> std::io::Result<()> {
    let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    // Opened and released: the opener is a display program the caller must not wait on.
    std::process::Command::new(program)
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}
