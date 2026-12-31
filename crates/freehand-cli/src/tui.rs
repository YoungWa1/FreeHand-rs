//! The real terminal behind the interface.
//!
//! `freehand-tui` is a value: [`App::key`] and [`App::frame`]. This module is the machine around it — raw mode, the
//! window size, one key at a time, the frame on screen, and the terminal put back the way it was. It is deliberately
//! thin: the window size comes from `crossterm::terminal::size`, raw mode on Unix from
//! `crossterm::terminal::enable_raw_mode`/`disable_raw_mode`, and drawing is plain ANSI (the golden bytes).
//!
//! # Layers
//!
//! `platform.rs` (raw mode, console/terminal setup, stdin byte reader) → byte stream →
//! `freehand_tui::terminal_input::Parser` (pure bytes-to-events, no IO) → [`Incoming`] → [`dispatch`] → [`App`].
//! This file is the driver and the event loop; all Win32 FFI is confined to `platform.rs`.
//!
//! # Why the key reader is not crossterm's `event::read`
//!
//! The keyboard stream also carries the terminal's appearance reports (`OSC 11` background replies, `CSI ?997;Nn`
//! after mode 2031, the `CSI ?2031;N$y` answer): upstream keeps them out of key bindings in
//! `terminal_theme.ColorParser`, and this driver does the same in [`Parser`]. `crossterm::event::Event` has no shape
//! for those reports — its Unix parser turns an `OSC 11` reply into `Alt+]` followed by ordinary characters and drops
//! unknown private CSI — so reading keys through it would leak a report into the input buffer and lose the theme
//! change. The same parser also owns the Esc timeout, the kitty/legacy modified-Enter spellings and the SGR mouse
//! button bits the interface reads. It therefore stays, and so does the Windows console setup that makes the console
//! hand it UTF-8 and VT input (`ENABLE_VIRTUAL_TERMINAL_INPUT`, the code page, output VT processing): crossterm's
//! Windows `enable_raw_mode` only clears line input, echo and processed input.
//!
//! # Shutdown
//!
//! [`restore_terminal`] is idempotent and is called from three places: `Terminal`'s `Drop`, the panic hook installed
//! on entry, and the end of a normal run. Even a panic therefore leaves the terminal out of the alternate screen with
//! the cursor visible and line wrap back on (`docs/06-impl-tui.md` §1.2).
//!
//! # Non-TTY
//!
//! [`run`] asks [`input::detect_mode`] first. A pipe never enters raw mode and never waits for a key: [`run_pipe`]
//! reads standard input line by line and prints the log's new lines, so `echo hello | freehand` degrades instead of
//! hanging (`A-M5-05`).
//!
//! The model runtime is not connected in this build yet: [`App`] is built with its `NotConnected` turn, which closes
//! the turn at once and says so. Every other part (commands, editing, history, folding, help, scroll) is live.

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::live::{self, Interactive, Shared, StartOptions};

use freehand_tui::app::App;
use freehand_tui::crossterm::terminal as crossterm_terminal;
#[cfg(test)]
use freehand_tui::input::Key;
use freehand_tui::input::{self, Action, Mode, Size};
use freehand_tui::log::cell_width;
#[cfg(test)]
use freehand_tui::terminal_input::ESC_DELAY;
use freehand_tui::terminal_input::{Incoming, Parser};

use self::platform::{set_mouse_capture, spawn_stdin_reader, Terminal};

mod platform;

/// The interface's clock while idle (`tui.InputBuffer.delete_before_cursor`).
const TICK_IDLE: Duration = Duration::from_millis(120);
/// The interface's clock while a turn runs (`tui.InputBuffer.delete_before_cursor`).
const TICK_BUSY: Duration = Duration::from_millis(33);

/// The terminal's window size through `crossterm::terminal::size`, or `None` when it cannot be read (a pipe, a
/// detached console). Callers turn `None` into the upstream 80x24 fallback (`tui.InputBuffer.delete_before_cursor`).
///
/// `crossterm::terminal::size` opens `CONOUT$`/`/dev/tty`, so it still finds a console when this process's stdout is
/// redirected to a pipe. Upstream's `get_size` reads stdout (`shutil.get_terminal_size`), and a pipe must keep the
/// 80x24 fallback, so the query is only made when stdout is a terminal.
fn terminal_size() -> Option<Size> {
    if !input::stdout_is_terminal() {
        return None;
    }
    crossterm_terminal::size().ok().map(|(cols, rows)| Size { cols, rows })
}

/// Start the interactive interface on this process's terminal, or degrade on a pipe.
///
/// Returns the exit code; the caller turns it into the process exit status.
#[allow(dead_code)] // the interactive entry; `main.rs` drives `freehand_tui` directly
pub fn run() -> Result<i32, String> {
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    run_interactive(&cwd, &StartOptions::default())
}

/// `run_interactive` (`cli.run_interactive`): open the session, then drive it on this terminal.
///
/// The session is opened *before* the alternate screen starts, because the trust question and the resume list are
/// asked on the terminal's cooked mode. Pipe mode is this build's extension (`A-M5-05`): upstream stops with exit 2
/// there, while `echo hello | freehand` here degrades to one line at a time.
pub fn run_interactive(cwd: &Path, options: &StartOptions) -> Result<i32, String> {
    let mode = input::detect_mode(false, input::stdin_is_terminal(), input::stdout_is_terminal());
    let size = terminal_size().unwrap_or(Size::FALLBACK);
    let opened = match live::open(cwd, options, mode, (size.cols as usize, size.rows as usize)) {
        Ok(opened) => opened,
        Err(live::Stop(code)) => return Ok(code),
    };
    let Interactive {
        mut app,
        shared,
        session_name,
        width,
    } = opened;
    let first = options.first.clone().filter(|text| !text.trim().is_empty());
    match mode {
        Mode::Pipe => {
            if let Some(text) = first {
                app.submit_text(&text);
            }
            let code = run_pipe_with(app, io::stdin().lock(), io::stdout().lock());
            live::close_status_line(&shared);
            code
        }
        // `Inline` is only reachable when a console object was injected, which this entry point never does.
        Mode::Inline | Mode::FullScreen => run_full_screen_with(app, Some((shared, session_name, width)), first),
    }
}

/// The non-TTY degradation: one submitted line per input line, the log's new lines appended, no raw mode.
#[allow(dead_code)] // the pipe entry used by the tests and by a future `--pipe`
pub fn run_pipe<R: BufRead, W: Write>(reader: R, writer: W) -> Result<i32, String> {
    let app = App::with_mode(Mode::Pipe, Size::FALLBACK.cols as usize, Size::FALLBACK.rows as usize);
    run_pipe_with(app, reader, writer)
}

/// [`run_pipe`] over an interface that already has a session behind it.
pub fn run_pipe_with<R: BufRead, W: Write>(mut app: App, mut reader: R, mut writer: W) -> Result<i32, String> {
    let mut printed = 0usize;
    let mut buffer = String::new();
    loop {
        buffer.clear();
        let read = reader
            .read_line(&mut buffer)
            .map_err(|err| format!("reading standard input: {err}"))?;
        if read == 0 {
            break;
        }
        let text = buffer.trim_end_matches(['\r', '\n']);
        if text.trim().is_empty() {
            continue;
        }
        let code = app.submit_text(text);
        let lines = app.log.lines.clone();
        let start = printed.min(lines.len());
        for line in &lines[start..] {
            writeln!(writer, "{}", freehand_tui::log::clean(line))
                .map_err(|err| format!("writing standard output: {err}"))?;
        }
        printed = lines.len();
        writer
            .flush()
            .map_err(|err| format!("writing standard output: {err}"))?;
        if let Some(code) = code {
            return Ok(code);
        }
    }
    Ok(0)
}

/// The full-screen driver over an interface that already has a session behind it.
///
/// `live` carries the numbers the goodbye line needs, and the width the session reports to `/help`.
fn run_full_screen_with(
    mut app: App,
    live: Option<(Arc<Mutex<Shared>>, String, Arc<AtomicUsize>)>,
    first: Option<String>,
) -> Result<i32, String> {
    let size = terminal_size().unwrap_or(Size::FALLBACK);
    // `tui.mouse_capture` / `ui.Interactive.command`: the setting decides whether the terminal sends mouse events at all. The command
    // only flips `Shared.mouse`; this driver applies it to the real terminal.
    let mut mouse_on = live
        .as_ref()
        .map(|(shared, _, _)| shared.lock().unwrap_or_else(|error| error.into_inner()).mouse)
        .unwrap_or(true);
    // The guard restores raw mode and the alternate screen on Drop; the panic hook covers an unwind past it.
    let terminal = Terminal::enter(mouse_on)?;

    let receiver = spawn_stdin_reader();

    // `freehand "task"`: the first message is sent at once, as `Interactive.first` is (`ui.Interactive`).
    if let Some(text) = first {
        app.submit_text(&text);
    }

    let mut parser = Parser::default();
    let mut current = size;
    let mut dirty = true;
    let mut code = 0;
    'run: loop {
        if app.pump() {
            dirty = true;
        }
        // A background sign-in (F32) keeps the driver checking for its lines at the busy tick even while idle.
        let login_pending = app.session.login_pending();
        // `/mouse` changes `Shared.mouse`; make the terminal follow it before the next frame.
        if let Some((shared, _, _)) = &live {
            let desired = shared.lock().unwrap_or_else(|error| error.into_inner()).mouse;
            if desired != mouse_on {
                set_mouse_capture(desired)?;
                mouse_on = desired;
                dirty = true;
            }
        }
        if let Some(found) = terminal_size() {
            if found != current {
                current = found;
                app.resize(current.cols as usize, current.rows as usize);
                if let Some((_, _, width)) = live.as_ref() {
                    width.store(current.cols as usize, Ordering::Relaxed);
                }
                dirty = true;
            }
        }
        if dirty || app.is_busy() || login_pending || app.animating() {
            draw(&mut app)?;
            dirty = false;
        }
        let tick = if app.is_busy() || login_pending || app.animating() {
            TICK_BUSY
        } else {
            TICK_IDLE
        };
        match receiver.recv_timeout(tick) {
            Ok(chunk) => parser.feed(&chunk),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break 'run,
        }
        while let Ok(chunk) = receiver.try_recv() {
            parser.feed(&chunk);
        }
        let incoming = parser.drain(Instant::now());
        if !incoming.is_empty() {
            dirty = true;
        }
        for item in incoming {
            // A batch can still contain reports that were sent before `?1002l` took effect.
            if !mouse_on && matches!(item, Incoming::Mouse { .. }) {
                continue;
            }
            if let Some(exit) = dispatch(&mut app, item) {
                code = exit;
                break 'run;
            }
        }
    }
    // `ui.Interactive.print_banner`: the conversation stays in the terminal's scrollback, and the last line says how to come back.
    drop(terminal);
    if let Some((shared, _, _)) = &live {
        live::close_status_line(shared);
    }
    if let Some((shared, session_name, _)) = live {
        write_scrollback_and_goodbye(&app, &shared, &session_name)?;
    }
    Ok(code)
}

/// What the shell shows after the alternate screen goes (`ui.SCROLLBACK_LINES`): the last `SCROLLBACK_LINES` rows with
/// their progress-bar redraws stripped, then the goodbye line.
fn write_scrollback_and_goodbye(app: &App, shared: &Arc<Mutex<Shared>>, session_name: &str) -> Result<(), String> {
    const SCROLLBACK_LINES: usize = 5000;
    let mut out = io::stdout().lock();
    let start = app.log.lines.len().saturating_sub(SCROLLBACK_LINES);
    for line in &app.log.lines[start..] {
        // A progress bar redraws with `\r`; only its last segment is content (`ui.SCROLLBACK_LINES`).
        let text = line.rsplit('\r').next().unwrap_or("");
        writeln!(out, "{text}\x1b[0m").map_err(|error| format!("writing standard output: {error}"))?;
    }
    let shared = shared.lock().unwrap_or_else(|error| error.into_inner());
    let goodbye = live::goodbye(&shared, session_name);
    writeln!(out, "{}", freehand_tui::log::clean(&goodbye))
        .map_err(|error| format!("writing standard output: {error}"))?;
    out.flush().map_err(|error| format!("writing standard output: {error}"))
}

/// Turn one terminal input into the action the key table names, then apply it.
fn dispatch(app: &mut App, item: Incoming) -> Option<i32> {
    // The mouse never reaches the key table: wheel scrolls, left-button drag selects (`tui.InputArea._bindings.token_operator.apply`).
    if let Incoming::Mouse {
        press,
        drag,
        button,
        row,
        col,
    } = &item
    {
        let (press, drag, button, row, col) = (*press, *drag, *button, *row, *col);
        let base = button & 3;
        if button & 64 != 0 {
            // SGR wheel: 64 is up (older lines), 65 is down (toward the newest). Horizontal wheels are ignored.
            if button == 64 || button == 65 {
                app.mouse_wheel(button == 64);
            }
        } else if base != 0 {
            // 0.2.1 (`tui.py:_mouse`): only the left button selects; right and middle presses, drags and releases
            // are ignored.
        } else if drag {
            app.mouse_drag(row, col);
        } else if press {
            app.mouse_press(row, col);
        } else if let Some(text) = app.mouse_release(row, col) {
            freehand_tui::clipboard::set_text(&text);
        }
        return None;
    }
    if let Incoming::Theme(theme) = item {
        app.set_color(theme);
        return None;
    }
    let action = {
        let context = app.context();
        match item {
            Incoming::Paste(text) => Some(input::bracketed_paste(&text, &context)),
            Incoming::Key(key) => input::action_for_ctx(&key, &context),
            Incoming::Mouse { .. } | Incoming::Theme(_) => None,
        }
    };
    match action {
        Some(Action::Suspend) => None,
        Some(action) => app.key(action),
        None => None,
    }
}

/// Draw the whole frame with absolute addressing, never a relative move (`tui.select.move`).
fn draw(app: &mut App) -> Result<(), String> {
    let width = app.layout.width.max(1);
    let height = app.layout.height.max(1);
    let lines = app.frame();
    let mut buffer = String::new();
    buffer.push_str("\x1b[H");
    for row in 0..height {
        let text = lines.get(row).map(String::as_str).unwrap_or("");
        // Every frame row passes through one output boundary: model/pasted content can reach the frame through the
        // question card, the input area, menus, flash and status rows, so only well-formed SGR survives here.
        let clean = freehand_tui::sanitize::sanitize_frame_line(text);
        buffer.push_str(&fit_cells(&clean, width));
        buffer.push_str("\x1b[K");
        if row + 1 < height {
            buffer.push_str("\r\n");
        }
    }
    buffer.push_str("\x1b[J");
    // The terminal entered the alternate screen with the hardware cursor hidden (`?25l`). The composer draws no
    // fake caret, so place the real cursor explicitly after every frame and show it; hide it again when a modal
    // picker owns the keyboard and there is no input caret.
    match app.input_cursor {
        Some((row, col)) => {
            buffer.push_str(&format!(
                "\x1b[{};{}H\x1b[?25h",
                row.min(height.saturating_sub(1)) + 1,
                col.min(width.saturating_sub(1)) + 1
            ));
        }
        None => buffer.push_str("\x1b[?25l"),
    }
    let mut out = io::stdout().lock();
    out.write_all(buffer.as_bytes())
        .map_err(|err| format!("drawing: {err}"))?;
    out.flush().map_err(|err| format!("drawing: {err}"))
}

/// Cut to `width` cells and pad to it, so a stale longer line cannot survive the redraw.
fn fit_cells(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = cell_width(ch);
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    if used < width {
        out.push_str(&" ".repeat(width - used));
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// The terminal state guard shared with `platform.rs`.
// ---------------------------------------------------------------------------------------------------------------------

/// The saved console state, taken at entry and put back exactly once.
static RESTORE: std::sync::Mutex<Option<platform::Saved>> = std::sync::Mutex::new(None);

/// Put the terminal back: console modes, line wrap, cursor, alternate screen. Safe to call twice.
pub fn restore_terminal() {
    let saved = RESTORE.lock().ok().and_then(|mut guard| guard.take());
    if let Some(saved) = saved {
        // Leave the alternate screen while VT processing is still on, then put the console modes back.
        let mut out = io::stdout();
        let _ = out.write_all(b"\x1b[?2031l\x1b[?1006l\x1b[?1002l\x1b[?7h\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        platform::restore(saved);
    }
}

/// The DEC private mode that makes the terminal send mouse events (`tui.mouse_capture`).
fn mouse_tracking(on: bool) -> &'static str {
    if on {
        "\x1b[?1002h"
    } else {
        "\x1b[?1002l"
    }
}

#[cfg(test)]
mod tests;

/// Entry from the CLI's interactive branch (this module only exists when the `tui` feature is on).
pub fn start(
    cwd: &Path,
    cli: &crate::Cli,
    overrides: serde_json::Map<String, serde_json::Value>,
) -> Result<i32, String> {
    run_interactive(
        cwd,
        &live::StartOptions {
            first: cli.first_message.clone(),
            resume: cli.resume.clone(),
            cont: cli.continue_,
            fork: cli.fork,
            overrides,
        },
    )
}
