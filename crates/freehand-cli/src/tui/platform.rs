//! Platform layer of the terminal driver: raw mode, the console/terminal modes, and the stdin byte reader.
//!
//! Layering: this module reads raw bytes from stdin (and puts the terminal in and out of raw mode) → the byte stream
//! → [`freehand_tui::terminal_input::Parser`] → events → the driver in `tui.rs`. Nothing here interprets key bytes;
//! nothing in the parser touches a terminal. The Windows console setup is hand-written Win32 FFI because the console
//! must be put into UTF-8 code page and VT input/output mode for the parser and the ANSI frames to see the same bytes
//! as upstream; on Unix raw mode and the window size are `crossterm`'s. Every `unsafe` block lives in this file, in
//! the `sys` submodule for the current platform, and carries its own `// SAFETY:` note.

use std::io::{self, Read, Write};
use std::sync::mpsc::{channel, Receiver};

pub(super) use self::sys::{enter_raw, restore, Saved};

/// What a terminal driver has to save and put back.
#[cfg(windows)]
mod sys {
    use std::ffi::c_void;

    type Handle = *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> Handle;
        fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: Handle, mode: u32) -> i32;
        fn GetConsoleCP() -> u32;
        fn SetConsoleCP(code_page: u32) -> i32;
        fn GetConsoleOutputCP() -> u32;
        fn SetConsoleOutputCP(code_page: u32) -> i32;
    }

    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // -10 as a DWORD
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // -11 as a DWORD

    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_WINDOW_INPUT: u32 = 0x0008;
    const ENABLE_MOUSE_INPUT: u32 = 0x0010;
    const ENABLE_INSERT_MODE: u32 = 0x0020;
    const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
    const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

    const ENABLE_PROCESSED_OUTPUT: u32 = 0x0001;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    /// UTF-8, so a read returns the same bytes the parser and the frame already speak (`SetConsoleCP`).
    const UTF8_CODE_PAGE: u32 = 65001;

    #[derive(Clone, Copy)]
    pub struct Saved {
        input: Option<u32>,
        output: Option<u32>,
        input_code_page: u32,
        output_code_page: u32,
    }

    pub fn enter_raw() -> Result<Saved, String> {
        // SAFETY: `GetStdHandle` only reads this process's standard-input handle slot; it takes no pointers and has no
        // preconditions. The result may be null or a pseudo handle, which the null check and `GetConsoleMode` below
        // reject before any use.
        let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        // SAFETY: `GetStdHandle` only reads this process's standard-output handle slot; it takes no pointers and has no
        // preconditions. The result may be null or a pseudo handle, which the null check and `GetConsoleMode` below
        // reject before any use.
        let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        let mut input_mode = 0u32;
        let mut output_mode = 0u32;
        // SAFETY: `input` was checked non-null just before this call, and `&mut input_mode` is a valid, aligned `u32`
        // for the duration of the call; `GetConsoleMode` writes through it only on success (`!= 0`).
        let input_ok = !input.is_null() && unsafe { GetConsoleMode(input, &mut input_mode) } != 0;
        // SAFETY: `output` was checked non-null just before this call, and `&mut output_mode` is a valid, aligned
        // `u32` for the duration of the call; `GetConsoleMode` writes through it only on success (`!= 0`).
        let output_ok = !output.is_null() && unsafe { GetConsoleMode(output, &mut output_mode) } != 0;
        if !input_ok && !output_ok {
            return Err("the console modes could not be read; stdin and stdout are not a console".to_string());
        }
        if input_ok {
            // Raw key input: clear processed/line/echo input and the console's own mouse/quick-edit/insert handling,
            // then ask for window input and VT input. The original mode is recorded in `Saved` and put back by
            // `restore`, including on the error path and on panic.
            let raw = (input_mode
                & !(ENABLE_PROCESSED_INPUT
                    | ENABLE_LINE_INPUT
                    | ENABLE_ECHO_INPUT
                    | ENABLE_MOUSE_INPUT
                    | ENABLE_QUICK_EDIT_MODE
                    | ENABLE_INSERT_MODE))
                | ENABLE_EXTENDED_FLAGS
                | ENABLE_WINDOW_INPUT
                | ENABLE_VIRTUAL_TERMINAL_INPUT;
            // Older consoles reject VT input; the keys still arrive, only the escape sequences are missing.
            // SAFETY: `input` is the non-null handle whose mode was just read successfully, and `raw` is derived from
            // that mode by clearing/setting documented console input mode bits only. No pointers are passed; if the
            // call fails the non-VT fallback below runs, and `Saved.input` still holds the original mode to restore.
            if unsafe { SetConsoleMode(input, raw) } == 0 {
                let without_vt = raw & !ENABLE_VIRTUAL_TERMINAL_INPUT;
                // SAFETY: same non-null input handle as above; `without_vt` is the same derived mode with only
                // `ENABLE_VIRTUAL_TERMINAL_INPUT` cleared, for consoles that reject VT input. No pointers are passed,
                // and the original mode remains recorded in `Saved.input` for `restore`.
                unsafe { SetConsoleMode(input, without_vt) };
            }
        }
        if output_ok {
            // Keep processed output and turn on VT processing, so the ANSI frames reach the console as escapes.
            let mode = output_mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            // SAFETY: `output` is the non-null handle whose mode was just read successfully, and `mode` only ORs the
            // documented `ENABLE_PROCESSED_OUTPUT` and `ENABLE_VIRTUAL_TERMINAL_PROCESSING` bits into it. No pointers
            // are passed; the original output mode is recorded in `Saved.output` and put back by `restore`.
            unsafe { SetConsoleMode(output, mode) };
        }
        // SAFETY: `GetConsoleCP` takes no arguments and only reads this process's console input code page; no
        // pointers or handles are involved.
        let input_code_page = unsafe { GetConsoleCP() };
        // SAFETY: `GetConsoleOutputCP` takes no arguments and only reads this process's console output code page; no
        // pointers or handles are involved.
        let output_code_page = unsafe { GetConsoleOutputCP() };
        if input_code_page != 0 && input_code_page != UTF8_CODE_PAGE {
            // SAFETY: `SetConsoleCP` takes a plain `u32` code page (`65001`, UTF-8) and no pointers. The previous
            // non-zero code page was just read into `Saved.input_code_page`, which `restore` writes back.
            unsafe { SetConsoleCP(UTF8_CODE_PAGE) };
        }
        if output_code_page != 0 && output_code_page != UTF8_CODE_PAGE {
            // SAFETY: `SetConsoleOutputCP` takes a plain `u32` code page (`65001`, UTF-8) and no pointers. The previous
            // non-zero code page was just read into `Saved.output_code_page`, which `restore` writes back.
            unsafe { SetConsoleOutputCP(UTF8_CODE_PAGE) };
        }
        Ok(Saved {
            input: if input_ok { Some(input_mode) } else { None },
            output: if output_ok { Some(output_mode) } else { None },
            input_code_page,
            output_code_page,
        })
    }

    pub fn restore(saved: Saved) {
        // SAFETY: `GetStdHandle` only reads this process's standard-input handle slot; no pointers or preconditions.
        // A null handle is never passed to `SetConsoleMode`: `saved.input` is `Some` only if `enter_raw` read the
        // mode from a non-null handle, and the mode is only set below under the same condition.
        let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        // SAFETY: `GetStdHandle` only reads this process's standard-output handle slot; no pointers or preconditions.
        // A null handle is never passed to `SetConsoleMode`: `saved.output` is `Some` only if `enter_raw` read the
        // mode from a non-null handle, and the mode is only set below under the same condition.
        let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if let Some(mode) = saved.input {
            // SAFETY: `input` is the standard-input handle whose original mode `enter_raw` read after a non-null
            // check, and `mode` is that exact saved value, so this only restores documented console input mode bits.
            // No pointers are passed.
            unsafe { SetConsoleMode(input, mode) };
        }
        if let Some(mode) = saved.output {
            // SAFETY: `output` is the standard-output handle whose original mode `enter_raw` read after a non-null
            // check, and `mode` is that exact saved value, so this only restores documented console output mode bits.
            // No pointers are passed.
            unsafe { SetConsoleMode(output, mode) };
        }
        if saved.input_code_page != 0 && saved.input_code_page != UTF8_CODE_PAGE {
            // SAFETY: `SetConsoleCP` takes a plain `u32` code page and no pointers; this is the non-zero code page
            // `GetConsoleCP` returned in `enter_raw` before the temporary switch to UTF-8.
            unsafe { SetConsoleCP(saved.input_code_page) };
        }
        if saved.output_code_page != 0 && saved.output_code_page != UTF8_CODE_PAGE {
            // SAFETY: `SetConsoleOutputCP` takes a plain `u32` code page and no pointers; this is the non-zero code
            // page `GetConsoleOutputCP` returned in `enter_raw` before the temporary switch to UTF-8.
            unsafe { SetConsoleOutputCP(saved.output_code_page) };
        }
    }
}

/// Unix: raw mode is `crossterm::terminal::enable_raw_mode`/`disable_raw_mode`, which saves this terminal's termios
/// on entry and puts the same attributes back on restore. The window size is `crossterm::terminal::size` on both
/// platforms (see `terminal_size` in `tui.rs`).
#[cfg(not(windows))]
mod sys {
    #[derive(Clone, Copy)]
    pub struct Saved;

    pub fn enter_raw() -> Result<Saved, String> {
        freehand_tui::crossterm::terminal::enable_raw_mode().map_err(|err| format!("raw mode: {err}"))?;
        Ok(Saved)
    }

    pub fn restore(_saved: Saved) {
        let _ = freehand_tui::crossterm::terminal::disable_raw_mode();
    }
}

/// Turn mouse reporting on or off while the full screen is up (`tui.mouse_capture`, `tui.mouse_capture`).
///
/// `?1002` is button-event tracking (press, drag, release, wheel) and `?1006` asks for SGR coordinates. SGR keeps
/// `?1006` harmless when tracking is off; the mode that matters for the person's own terminal selection is `?1002`.
pub(super) fn set_mouse_capture(on: bool) -> Result<(), String> {
    let mut out = io::stdout();
    out.write_all(super::mouse_tracking(on).as_bytes())
        .map_err(|err| format!("turning mouse reporting on or off: {err}"))?;
    out.flush()
        .map_err(|err| format!("turning mouse reporting on or off: {err}"))
}

/// The alternate screen, hidden cursor and no line wrap; restored on Drop, and on panic before Drop.
pub(super) struct Terminal;

impl Terminal {
    pub(super) fn enter(mouse: bool) -> Result<Self, String> {
        let saved = enter_raw()?;
        *super::RESTORE
            .lock()
            .map_err(|_| "the terminal state lock is poisoned".to_string())? = Some(saved);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            super::restore_terminal();
            previous(info);
        }));
        let mut out = io::stdout();
        let tracking = super::mouse_tracking(mouse);
        let sequence =
            format!("\x1b[?1049h\x1b[?7l\x1b[?25l{tracking}\x1b[?1006h\x1b[H\x1b[2J\x1b]11;?\x07\x1b[?2031h\x1b[?996n");
        // The `Terminal` value that puts the console back on `Drop` does not exist yet, so a failed write here would
        // leave the process in raw input mode, on the alternate screen, with the code page changed. Put the terminal
        // back before reporting the error instead of relying on a destructor that was never constructed.
        if let Err(error) = out.write_all(sequence.as_bytes()).and_then(|()| out.flush()) {
            super::restore_terminal();
            return Err(format!("entering the alternate screen: {error}"));
        }
        Ok(Terminal)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        super::restore_terminal();
    }
}

/// Start the thread that reads stdin as bytes and hands each read over the channel.
///
/// The reader does no parsing: a read may end mid-sequence or mid-UTF-8 character, and the parser buffers what it
/// cannot finish yet. It ends at end-of-file or when the receiver is gone.
pub(super) fn spawn_stdin_reader() -> Receiver<Vec<u8>> {
    let (sender, receiver) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut buffer = [0u8; 512];
        loop {
            match stdin.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    if sender.send(buffer[..read].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    receiver
}
