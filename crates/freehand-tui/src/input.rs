//! Keys to actions.
//!
//! Ported from `tui.py`'s `InputArea` (`InputArea._bindings`, `tui.InputArea._bindings`): every `@kb.add` row there has a row
//! in [`action_for_ctx`]. Upstream the filters (`menu_visible`, `empty`, `finding`, `help`, `busy`, `scrolled`,
//! `vi_insert`, ...) read live state from the `Application`; here that state is an explicit [`Context`], so the whole
//! table is a pure function that a test can walk row by row (`A-M5-01`).
//!
//! Three things are decided in this file rather than in the caller:
//!
//! - the Esc / Ctrl-C / Ctrl-D chains. The second press is a different action, and the 1.0 s / 1.5 s / 3.0 s windows
//!   come in as `esc_again` / `ctrl_c_again` / `ctrl_d_idle`, so a test drives a fake clock instead of sleeping
//!   (`tui.ScreenLog.press`, `tui.ScreenLog.press`, `tui.ScreenLog.press`);
//! - the non-TTY degradation (`A-M5-05`): off the full screen Ctrl-F says the upstream sentence instead of searching
//!   (`tui.ScreenLog.press`), Ctrl-O prints the last command's output instead of folding (`ui.Interactive.command`), and sizes
//!   fall back to 80x24 (`tui.ScreenLog.press`, `tui.ScreenLog.press`);
//! - the ANSI patches collapse into one rule: Enter with any modifier adds a line (`tui.ScreenLog.press`, `tui.ScreenLog.press`).
//!
//! What this file does not do: draw, run the clock, or own the text buffer. A [`Key`] is the terminal's report, not
//! a byte stream, so the Esc-prefix wait (`ttimeoutlen=0.1`, `tui.ScreenLog.press`) and the `Ctrl-X` / `Ctrl-E` sequence
//! belong to the event loop; `ctrl_x_pending` tells that loop what it already saw.

use std::io::IsTerminal;

/// Ctrl-F off the full screen (`tui.InputArea.__init__`).
pub const SEARCH_NEEDS_FULL_SCREEN: &str = "Search works on the full screen; scroll the terminal back instead";
/// Alt-P while the model works (`tui.InputArea.__init__`).
pub const MODEL_BUSY: &str = "Alt-P switches the model once it is done (esc stops it)";

/// What a key press asks the interface to do.
///
/// The variant is the *decision*, not the side effect: the caller still owns the buffer, the log, the host and the
/// clock. Compared with the stub this replaces, `Command`, `Cancel`, `ScrollUp` and `ScrollDown` are gone (nothing
/// upstream produced them) and the entries below were added so each upstream binding has its own assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A printable character goes into the message (prompt_toolkit's own insertion binding).
    Insert(String),
    /// A bracketed paste whose line endings [`bracketed_paste`] already normalised.
    Paste(String),
    /// A line break: `Alt-Enter`, `Ctrl-J`, `Shift-Enter`, `Ctrl-Enter`, or a `\` before `Enter`
    /// (`tui.InputArea._bindings.token_operator.apply`, `tui.InputArea._bindings._`).
    Newline,
    /// Send the message (`tui.InputArea._bindings.token_operator.apply`).
    Submit,
    Backspace,
    Delete,
    /// Backspace/Delete next to a paste or image placeholder takes it out whole (`tui.InputArea._bindings.token_operator.apply`).
    DeletePlaceholder {
        before: bool,
    },
    MoveLeft,
    MoveRight,
    WordLeft,
    WordRight,
    /// Ctrl-W (`prompt_toolkit`'s word delete): remove the word before the cursor.
    DeleteWord,
    /// Ctrl-_ / Ctrl-Z on Windows: undo the last edit (`prompt_toolkit`'s own undo binding).
    Undo,
    Redo,
    /// vi NORMAL/INSERT transitions and token-aware operators (`tui.InputArea.edit_in_editor.edit`).
    ViNormal,
    ViInsert,
    ViAppend,
    ViPendingD,
    ViRegister,
    ViDeleteWord,
    ViDeleteChar,
    ViPutAfter,
    ViPutBefore,
    MoveHome,
    MoveEnd,
    SelectLeft,
    SelectRight,
    SelectHome,
    SelectEnd,
    /// Ctrl-C with a selection: copy it (otherwise Ctrl-C is cancel/clear).
    CopySelection,
    /// Ctrl-X: cut the input selection.
    CutSelection,
    HistoryPrev,
    HistoryNext,
    /// Ctrl-R: search what was already sent (`tui.ScreenLog.search`).
    HistorySearch,
    /// Up on an empty input while messages are queued: take the last one back (`tui.ScreenLog.search`).
    TakeBack,
    MenuPrev,
    MenuNext,
    /// Tab, or Enter on an `@file` row: complete, do not send (`tui.ScreenLog.search`).
    MenuComplete,
    /// Enter on `/command`: complete and send (`tui.ScreenLog.search`).
    MenuCompleteAndSubmit,
    /// Enter on a command that takes an argument (`/rename`): complete and add a space (`tui.ScreenLog.search`).
    MenuCompleteWithSpace,
    /// Esc Esc / Ctrl-C on what is typed (`clear_input`, `tui.ScreenLog.search`).
    ClearInput,
    /// Esc Esc on an empty input: back to the start (`tui.ScreenLog.search`).
    Rewind,
    /// First Esc: remember the time and flash "Esc again to …" (`tui.ScreenLog.search`).
    ArmEsc {
        clear: bool,
    },
    /// Stop the turn (`tui.ScreenLog.search`, `tui.ScreenLog.search`).
    Interrupt,
    /// First Ctrl-C: remember the time and flash "Press Ctrl-C again to quit" (`tui.ScreenLog.search`).
    ArmCtrlC,
    /// Leave: the upstream `EOFError` (`tui.ScreenLog.search`, `tui.ScreenLog.search`).
    Quit,
    /// Ctrl-D while the model works and the 3 s window has passed: flash and remember (`tui.ScreenLog.search`).
    ArmCtrlD,
    /// Ctrl-F: start the screen search (`tui.ScreenLog.search`).
    StartSearch,
    /// Esc in the search box (`tui.ScreenLog.search`).
    EndSearch,
    SearchOlder,
    SearchNewer,
    ToggleHelp,
    HelpPrev,
    HelpNext,
    CloseMenu,
    CloseHelp,
    /// Ctrl-G, or Ctrl-X Ctrl-E (`tui.InputArea._bindings._`).
    EditInEditor,
    /// Ctrl-X: the first half of `Ctrl-X Ctrl-E`; the event loop waits for the second key.
    BeginCtrlX,
    /// Ctrl-V (`tui.InputArea._bindings._`).
    PasteImage,
    /// Alt-P (`tui.InputArea._bindings._`).
    ModelPicker,
    /// Ctrl-O on the full screen: flip the global `expanded` (`ui.Interactive.activity`).
    Fold,
    /// Ctrl-O inline: print the last command's whole output (`ui.Interactive.activity`).
    PrintLastCommand,
    /// Ctrl-L (`tui.Host.activity`).
    Redraw,
    PageUp,
    PageDown,
    /// End / Ctrl-End while scrolled: back to the newest output (`tui.Host.activity`).
    ScrollBottom,
    /// Alt-Up / Ctrl-Up (`tui.Host.activity`).
    JumpPrevMessage,
    /// Alt-Down / Ctrl-Down (`tui.Host.activity`).
    JumpNextMessage,
    /// Ctrl-Z where `SIGTSTP` exists (`tui.Host.activity`).
    Suspend,
    /// Say this in the footer hint (`tui.Host.activity`, `tui.Host.activity`).
    Flash(&'static str),
    /// F2 while nothing is answering: open the first pending question (`tui.InputArea._bindings`).
    OpenQuestion,
    /// F2 or Esc while answering: back to the message (`tui.InputArea._close_question`).
    CloseQuestion,
    /// F3 while answering: give the whole request up (`tui.InputArea._bindings`).
    SkipQuestion,
    /// Enter in the answer box: take this answer, or send them all (`tui.InputArea._bindings`).
    AnswerConfirm,
    /// Up in the answer box: the option before the typed one (`tui.InputArea._bindings`).
    AnswerPrev,
    /// Down in the answer box: the option after the typed one (`tui.InputArea._bindings`).
    AnswerNext,
    /// Tab or Right in a picker with several lists: the next list (`tui.select`).
    NextList,
    /// Shift-Tab or Left in a picker with several lists: the list before (`tui.select`).
    PrevList,
}

/// One key press, described the way the terminal reports it.
///
/// `name` holds the key: a single character (`"a"`, `"N"`, `"?"`), or one of `enter`, `tab`, `esc`, `up`, `down`,
/// `left`, `right`, `home`, `end`, `delete`, `backspace`, `pageup`, `pagedown`, `insert`. An uppercase letter key is
/// reported as `name == "N"` with `shift == true`, which is how crossterm reports `Shift+n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Key {
    /// A key with no modifier. An uppercase single letter also sets `shift`, as the terminal would.
    pub fn new(name: impl Into<String>) -> Self {
        let raw: String = name.into();
        let mut shift = false;
        let name = normalize_name(&raw, &mut shift);
        Key {
            name,
            ctrl: false,
            alt: false,
            shift,
        }
    }

    /// Ctrl plus a key, e.g. `Key::with_ctrl("o")` is `ctrl+o`.
    pub fn with_ctrl(name: impl Into<String>) -> Self {
        let mut key = Key::new(name);
        key.ctrl = true;
        key
    }

    /// Alt (xterm's meta) plus a key.
    pub fn with_alt(name: impl Into<String>) -> Self {
        let mut key = Key::new(name);
        key.alt = true;
        key
    }

    /// `spec` is what the docs and the tests write: `ctrl+o`, `alt+enter`, `shift+enter`, `pageup`, `N`, `?`.
    pub fn parse(spec: &str) -> Self {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut parts: Vec<&str> = spec.split('+').collect();
        let raw = parts.pop().unwrap_or("");
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "meta" => alt = true,
                "shift" => shift = true,
                _ => {}
            }
        }
        let name = normalize_name(raw, &mut shift);
        Key { name, ctrl, alt, shift }
    }
}

/// Turn `escape`, `return`, `space` and uppercase letters into the one spelling the table uses.
fn normalize_name(raw: &str, shift: &mut bool) -> String {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "escape" => "esc".to_string(),
        "return" => "enter".to_string(),
        "space" => " ".to_string(),
        "enter" | "tab" | "up" | "down" | "left" | "right" | "home" | "end" | "delete" | "backspace" | "pageup"
        | "pagedown" | "insert" => lower,
        _ => {
            let mut chars = raw.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphabetic() => {
                    if c.is_ascii_uppercase() {
                        *shift = true;
                    }
                    if *shift {
                        c.to_ascii_uppercase().to_string()
                    } else {
                        c.to_ascii_lowercase().to_string()
                    }
                }
                _ => raw.to_string(),
            }
        }
    }
}

/// Which Ctrl-F state the search box is in (`tui.ScreenLog.search`, less-style `n` / `N` after the first match).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Finding {
    /// Ctrl-F was not pressed.
    #[default]
    None,
    /// Typing the query.
    Typing,
    /// Walking its matches with `n` / `N`.
    Moving,
}

impl Finding {
    pub fn is_active(self) -> bool {
        match self {
            Finding::None => false,
            Finding::Typing | Finding::Moving => true,
        }
    }
}

/// How the interface was started (`ui.Renderer.images_viewed`): full screen, inline TTY, or a pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// `console is None` and both streams are a TTY: the log and the input area share the screen.
    #[default]
    FullScreen,
    /// A `console` was passed in: an ordinary rich console, an input area at the bottom, no log model.
    Inline,
    /// No TTY: `-p` and pipes. There is no input area at all.
    Pipe,
}

/// Terminal size with the upstream fallback (`tui.InputArea._layout`, `tui.wait`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    /// What upstream uses when `get_size()` raises: 80x24.
    pub const FALLBACK: Size = Size { cols: 80, rows: 24 };
}

impl Default for Size {
    fn default() -> Self {
        Size::FALLBACK
    }
}

/// The state the upstream key filters read, made explicit.
///
/// Every field maps to one condition in `InputArea._bindings`; the times (`esc_again`, `ctrl_c_again`,
/// `ctrl_d_idle`) are the caller's comparison against the four windows, so tests can pass them directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context<'a> {
    /// The whole input text (`empty` upstream is `text.is_empty()`).
    pub text: &'a str,
    /// The text before the cursor; `Enter` after a `\` is a line break (`tui.InputBuffer.text`).
    pub before_cursor: &'a str,
    /// The completion menu is showing (`menu_visible`, `tui.InputBuffer.text`).
    pub menu: bool,
    /// What the selected menu row would insert; `/` rows submit, `@` rows only complete.
    pub menu_insert: Option<String>,
    /// The selected row is a command that takes an argument (`NEEDS_ARG` upstream: only `/rename`).
    pub needs_arg: bool,
    /// The model is working (`host.busy`).
    pub busy: bool,
    /// Messages are queued while it works (`host.queued`), so Up can take one back.
    pub queued: bool,
    /// The shortcut panel is open (`help`).
    pub help: bool,
    /// Ctrl-F state (`finding`).
    pub finding: Finding,
    /// The log is scrolled away from the newest output (`log.offset > 0`).
    pub scrolled: bool,
    /// Vi editing mode is on (`editing_mode == VI`).
    pub vim: bool,
    /// Vi is in INSERT (Esc belongs to vi, not to the stop/clear chain).
    pub vi_insert: bool,
    /// The vi operator waiting for its motion (`d`) or register (`"`).
    pub vi_pending: Option<char>,
    /// Backspace sits right after a placeholder (`_placeholder(True)`, `tui.InputArea._layout.placeholder`).
    pub has_selection: bool,
    pub placeholder_before: bool,
    /// Delete sits right before a placeholder (`_placeholder(False)`).
    pub placeholder_after: bool,
    /// The previous Esc was less than 1.0 s ago (`tui.ago`).
    pub esc_again: bool,
    /// The previous Ctrl-C was less than 1.5 s ago (`tui.ago`).
    pub ctrl_c_again: bool,
    /// Ctrl-D while busy came more than 3.0 s after the previous one (`tui.ago`).
    pub ctrl_d_idle: bool,
    /// Ctrl-X was just pressed, waiting for Ctrl-E (`tui.ago`).
    pub ctrl_x_pending: bool,
    /// Which interface this is; decides the Ctrl-F / Ctrl-O degradation.
    pub mode: Mode,
    /// A picker is open, so its own keys apply: Left/Right and Tab walk its lists (`tui.select`).
    pub modal: bool,
    /// A question's answer box is open (`tui.InputArea.question`): it owns the keys the message input would take
    /// (`answering` in `tui.InputArea._bindings`, which makes `typing` false).
    pub answering: bool,
}

impl<'a> Default for Context<'a> {
    fn default() -> Self {
        Context {
            text: "",
            before_cursor: "",
            menu: false,
            menu_insert: None,
            needs_arg: false,
            busy: false,
            queued: false,
            help: false,
            finding: Finding::None,
            scrolled: false,
            vim: false,
            vi_insert: true,
            vi_pending: None,
            has_selection: false,
            placeholder_before: false,
            placeholder_after: false,
            esc_again: false,
            ctrl_c_again: false,
            ctrl_d_idle: false,
            ctrl_x_pending: false,
            mode: Mode::FullScreen,
            modal: false,
            answering: false,
        }
    }
}

impl<'a> Context<'a> {
    /// An idle full-screen input holding `text`, cursor at its end.
    pub fn new(text: &'a str) -> Self {
        Context {
            text,
            before_cursor: text,
            ..Context::default()
        }
    }

    pub fn with_before_cursor(mut self, before: &'a str) -> Self {
        self.before_cursor = before;
        self
    }

    /// The completion menu is open on `insert`.
    pub fn with_menu(mut self, insert: &'a str) -> Self {
        self.menu = true;
        self.menu_insert = Some(insert.to_string());
        self
    }

    pub fn with_needs_arg(mut self, on: bool) -> Self {
        self.needs_arg = on;
        self
    }

    pub fn with_busy(mut self) -> Self {
        self.busy = true;
        self
    }

    pub fn with_queued(mut self) -> Self {
        self.queued = true;
        self
    }

    pub fn with_help(mut self) -> Self {
        self.help = true;
        self
    }

    pub fn with_finding(mut self, finding: Finding) -> Self {
        self.finding = finding;
        self
    }

    pub fn with_scrolled(mut self) -> Self {
        self.scrolled = true;
        self
    }

    pub fn with_mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    pub fn with_esc_again(mut self) -> Self {
        self.esc_again = true;
        self
    }

    pub fn with_ctrl_c_again(mut self) -> Self {
        self.ctrl_c_again = true;
        self
    }

    pub fn with_ctrl_d_idle(mut self) -> Self {
        self.ctrl_d_idle = true;
        self
    }

    pub fn with_ctrl_x_pending(mut self) -> Self {
        self.ctrl_x_pending = true;
        self
    }

    /// A picker is open: Left/Right and Tab walk its lists instead of moving the cursor and completing.
    pub fn with_modal(mut self) -> Self {
        self.modal = true;
        self
    }

    /// A question's answer box is open: it owns the keys the message input would take.
    pub fn with_answering(mut self) -> Self {
        self.answering = true;
        self
    }

    /// Whether the cursor touches a placeholder on either side.
    pub fn with_placeholder(mut self, before: bool, after: bool) -> Self {
        self.placeholder_before = before;
        self.placeholder_after = after;
        self
    }

    /// Vi mode: `normal` is `true` for NORMAL, `false` for INSERT.
    pub fn with_vim(mut self, normal: bool) -> Self {
        self.vim = true;
        self.vi_insert = !normal;
        self
    }

    /// Up takes a queued message back only on an empty input while the model works (`tui.InputArea._bindings.token_operator`).
    fn taking(&self) -> bool {
        self.busy && self.queued
    }
}

/// Whether both streams are a terminal; full screen needs both (`ui.Renderer.images_viewed`).
pub fn is_terminal(stdin_tty: bool, stdout_tty: bool) -> bool {
    stdin_tty && stdout_tty
}

/// The three-way decision of `ui.Renderer.images_viewed`: full screen, inline (a console was injected), or a pipe.
pub fn detect_mode(console_injected: bool, stdin_tty: bool, stdout_tty: bool) -> Mode {
    if console_injected {
        Mode::Inline
    } else if is_terminal(stdin_tty, stdout_tty) {
        Mode::FullScreen
    } else {
        Mode::Pipe
    }
}

/// Whether this process's stdin is a terminal (`sys.stdin.isatty()`).
pub fn stdin_is_terminal() -> bool {
    std::io::stdin().is_terminal()
}

/// Whether this process's stdout is a terminal (`sys.stdout.isatty()`).
pub fn stdout_is_terminal() -> bool {
    std::io::stdout().is_terminal()
}

/// Size from two optional probes, each falling back on its own as upstream does: 80 columns, 24 rows.
pub fn resolve_size(cols: Option<u16>, rows: Option<u16>) -> Size {
    Size {
        cols: cols.unwrap_or(Size::FALLBACK.cols),
        rows: rows.unwrap_or(Size::FALLBACK.rows),
    }
}

/// The spinner draws only when asked to and its stream is a TTY (`ui.tail_lines`).
pub fn spinner_enabled(draw: bool, stream_is_tty: bool) -> bool {
    draw && stream_is_tty
}

/// A pipe has no input area; full screen and inline both do (`ui.Renderer.images_viewed`, `ui.Interactive.context_level`).
pub fn accepts_keys(mode: Mode) -> bool {
    match mode {
        Mode::FullScreen | Mode::Inline => true,
        Mode::Pipe => false,
    }
}

/// A bracketed paste, normalised the way `InputArea` does it (`tui.InputArea`).
///
/// In the search box and in a question's answer box every newline becomes a space and nothing else is touched;
/// elsewhere CRLF and CR become LF before `host.on_paste` sees them. Placeholders and images are the host's
/// business, so the text is returned as it stands for it to decide.
pub fn bracketed_paste(data: &str, ctx: &Context<'_>) -> Action {
    if ctx.finding.is_active() || ctx.answering {
        Action::Paste(data.replace('\n', " "))
    } else {
        Action::Paste(data.replace("\r\n", "\n").replace('\r', "\n"))
    }
}

/// The `[Image #n]` / `[Pasted text #n +m lines]` token touching *cursor* on either side (`ui.Renderer.settle`).
///
/// Returns char positions (not bytes): `(start, end)` where `end` is exclusive. The token is matched whole, so a
/// partial `[` or `]` typed by the person is never a placeholder.
pub fn placeholder_at(text: &str, cursor: usize, before: bool) -> Option<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    fn token_end(chars: &[char], start: usize) -> Option<usize> {
        if chars.get(start) != Some(&'[') {
            return None;
        }
        let close = chars[start + 1..].iter().position(|ch| *ch == ']')? + start + 1;
        let end = close + 1;
        let token: String = chars[start..end].iter().collect();
        let valid = token.starts_with("[Image #") && token.ends_with(']')
            || token.starts_with("[Pasted text #") && token.ends_with(" lines]");
        valid.then_some(end)
    }
    if before {
        // Backspace at/inside a placeholder removes the whole token. If the cursor sits just after the token this
        // still finds its opening bracket; if it is after ordinary text, the cursor is past `end` and this returns
        // None so the key edits that text normally.
        let start = chars[..cursor].iter().rposition(|ch| *ch == '[')?;
        let end = token_end(&chars, start)?;
        return (start < cursor && cursor <= end).then_some((start, end));
    }
    // Delete: a token that started before the cursor and still contains it (cursor inside the token, including just
    // before its closing bracket), or a token that begins exactly at the cursor. Previously the forward-only scan
    // missed the opening `[` when the cursor was inside, so Delete removed a single bracket and corrupted the token.
    if cursor > 0 {
        if let Some(start) = chars[..cursor].iter().rposition(|ch| *ch == '[') {
            if let Some(end) = token_end(&chars, start) {
                if cursor < end {
                    return Some((start, end));
                }
            }
        }
    }
    let rel = chars[cursor..].iter().position(|ch| *ch == '[')?;
    let start = cursor + rel;
    let end = token_end(&chars, start)?;
    (cursor < end).then_some((start, end))
}

/// The action a key press means on the default (idle, full-screen, empty) input.
pub fn action_for(key: &Key, input: &str) -> Option<Action> {
    action_for_ctx(key, &Context::new(input))
}

/// The action a key press means, given the state the upstream filters read.
pub fn action_for_ctx(key: &Key, ctx: &Context<'_>) -> Option<Action> {
    // ---- bindings with no filter at all (tui.ScreenLog.press, 1097, 1141, 1145, 1150-1179) ------------------------------
    if is_ctrl(key, "_") {
        return Some(Action::Undo);
    }
    if is_ctrl(key, "y") {
        return Some(Action::Redo);
    }
    if is_ctrl(key, "z") {
        // Windows has no SIGTSTP: upstream checks `hasattr(signal, "SIGTSTP")` and does nothing (`tui.InputArea._bindings._`).
        return if cfg!(unix) { Some(Action::Suspend) } else { None };
    }
    if is_ctrl(key, "c") {
        return Some(ctrl_c(ctx));
    }
    if is_ctrl(key, "o") {
        return Some(match ctx.mode {
            Mode::FullScreen => Action::Fold,
            Mode::Inline | Mode::Pipe => Action::PrintLastCommand,
        });
    }
    if is_ctrl(key, "l") {
        return Some(Action::Redraw);
    }
    if is_plain(key, "pageup") {
        return Some(if ctx.help { Action::HelpPrev } else { Action::PageUp });
    }
    if is_plain(key, "pagedown") {
        return Some(if ctx.help { Action::HelpNext } else { Action::PageDown });
    }
    if is_plain(key, "end") {
        // `filter=scrolled`: not scrolled, the buffer's own End (end of line) applies (`tui.InputArea._bindings._`).
        return Some(if ctx.scrolled {
            Action::ScrollBottom
        } else {
            Action::MoveEnd
        });
    }
    if is_ctrl(key, "end") {
        return if ctx.scrolled { Some(Action::ScrollBottom) } else { None };
    }
    if is_alt(key, "up") || is_ctrl(key, "up") {
        return Some(Action::JumpPrevMessage);
    }
    if is_alt(key, "down") || is_ctrl(key, "down") {
        return Some(Action::JumpNextMessage);
    }

    // ---- the search box owns most keys while it is open (tui.ScreenLog.search) --------------------------------------
    if ctx.finding.is_active() {
        if is_plain(key, "esc") {
            // `eager=True` upstream: no Alt combination is waited for in the search box (`tui.ScreenLog.search`).
            return Some(Action::EndSearch);
        }
        if is_ctrl(key, "f") || is_plain(key, "enter") || is_plain(key, "up") || is_ctrl(key, "p") {
            return Some(Action::SearchOlder);
        }
        if is_plain(key, "down") || is_ctrl(key, "n") {
            return Some(Action::SearchNewer);
        }
        if !key.ctrl && !key.alt {
            match letter(key) {
                // `n` / `N` only steer once a match was stepped to (`moving`, tui.InputArea._bindings, 1197).
                Some('n') if ctx.finding == Finding::Moving => return Some(Action::SearchOlder),
                Some('N') if ctx.finding == Finding::Moving => return Some(Action::SearchNewer),
                _ => {}
            }
        }
        return None;
    }

    // ---- a pending question's answer box owns the keys the message input would take (`answering` in
    // `tui.InputArea._bindings`: `typing = ~finding & ~answering`, and its own f2/f3/enter/up/down bindings) --------
    if ctx.answering {
        if is_plain(key, "esc") || is_plain(key, "f2") {
            return Some(Action::CloseQuestion);
        }
        if is_plain(key, "f3") {
            return Some(Action::SkipQuestion);
        }
        if is_plain(key, "enter") {
            return Some(Action::AnswerConfirm);
        }
        if is_plain(key, "up") {
            return Some(Action::AnswerPrev);
        }
        if is_plain(key, "down") {
            return Some(Action::AnswerNext);
        }
        if is_plain(key, "backspace") {
            return Some(Action::Backspace);
        }
        if is_plain(key, "delete") {
            return Some(Action::Delete);
        }
        // The rest of the buffer's own keys, and then nothing else: Ctrl-R, Ctrl-G, Alt-P, Ctrl-V, Ctrl-F, Ctrl-D and
        // `?` are all bound with `typing` upstream, so they do nothing while a question is being answered.
        if is_plain(key, "left") {
            return Some(Action::MoveLeft);
        }
        if is_plain(key, "right") {
            return Some(Action::MoveRight);
        }
        if is_plain(key, "home") {
            return Some(Action::MoveHome);
        }
        return printable(key).map(|c| Action::Insert(c.to_string()));
    }

    // ---- a picker with several lists takes Left/Right and Tab for its lists (tui.select's own bindings) ----------
    if ctx.modal {
        if is_plain(key, "tab") || is_plain(key, "right") {
            return Some(Action::NextList);
        }
        if is_shifted(key, "tab") || is_plain(key, "left") {
            return Some(Action::PrevList);
        }
    }

    // ---- F2 opens the first pending question once it is waiting (tui.InputArea._bindings, filter=typing) ---------
    if is_plain(key, "f2") {
        return Some(Action::OpenQuestion);
    }

    // ---- Ctrl-F starts the search, on the full screen only (tui.ScreenLog.search, 1182) --------------------------------
    if is_ctrl(key, "f") {
        return Some(match ctx.mode {
            Mode::FullScreen => Action::StartSearch,
            Mode::Inline | Mode::Pipe => Action::Flash(SEARCH_NEEDS_FULL_SCREEN),
        });
    }

    // ---- the menu takes Enter, Tab and the arrows first (tui.InputArea._bindings.token_operator) ---------------------------------------
    if ctx.menu {
        if is_plain(key, "enter") {
            return Some(menu_enter(ctx));
        }
        if is_plain(key, "tab") {
            return Some(Action::MenuComplete);
        }
        if is_plain(key, "up") || is_ctrl(key, "p") {
            return Some(Action::MenuPrev);
        }
        if is_plain(key, "down") || is_ctrl(key, "n") {
            return Some(Action::MenuNext);
        }
        // These carry `~menu` upstream (tui.InputArea._bindings._, 1082): with the menu open they do nothing.
        if is_ctrl(key, "g") || is_ctrl(key, "x") || is_ctrl(key, "r") {
            return None;
        }
    }

    // ---- Enter sends, or breaks the line after a `\` (tui.InputArea._bindings.token_operator.apply) ------------------------------------------
    if is_plain(key, "enter") {
        return Some(if ctx.before_cursor.ends_with('\\') {
            Action::Newline
        } else {
            Action::Submit
        });
    }
    // Shift-/Ctrl-/Alt-Enter all mean Ctrl-J upstream, and Ctrl-J inserts a line (tui.OSC, 1039).
    if is_key(key, "enter") && (key.ctrl || key.alt || key.shift) {
        return Some(Action::Newline);
    }
    if is_ctrl(key, "j") {
        return Some(Action::Newline);
    }

    // ---- Up / Down: queued message, help page, or input history (tui.InputArea._bindings.token_operator.begin) -------------------------------
    if is_plain(key, "up") {
        if ctx.text.is_empty() && ctx.taking() {
            return Some(Action::TakeBack);
        }
        if ctx.help {
            return Some(Action::HelpPrev);
        }
        return Some(Action::HistoryPrev);
    }
    if is_plain(key, "down") {
        if ctx.help {
            return Some(Action::HelpNext);
        }
        return Some(Action::HistoryNext);
    }
    // emacs defaults, which upstream leaves in place: Ctrl-P / Ctrl-N walk the history like Up / Down.
    if is_ctrl(key, "p") {
        return Some(Action::HistoryPrev);
    }
    if is_ctrl(key, "n") {
        return Some(Action::HistoryNext);
    }

    // ---- Ctrl-R, Ctrl-G, and the Ctrl-X Ctrl-E sequence (tui.InputArea._bindings._) --------------------------------------
    if is_ctrl(key, "r") {
        return Some(Action::HistorySearch);
    }
    if is_ctrl(key, "g") {
        return Some(Action::EditInEditor);
    }
    if is_ctrl(key, "x") {
        if ctx.has_selection {
            return Some(Action::CutSelection);
        }
        return Some(Action::BeginCtrlX);
    }
    if is_ctrl(key, "e") {
        // Ctrl-E alone is the end of the line in emacs; only after Ctrl-X does it open the editor.
        return Some(if ctx.ctrl_x_pending {
            Action::EditInEditor
        } else {
            Action::MoveEnd
        });
    }

    // ---- Alt-P: the model picker, or why not yet (tui.InputArea._bindings._) ----------------------------------------------
    if key.alt && !key.ctrl && matches!(letter(key), Some('p') | Some('P')) {
        return Some(if ctx.busy {
            Action::Flash(MODEL_BUSY)
        } else {
            Action::ModelPicker
        });
    }

    // ---- Ctrl-V pastes an image (tui.InputArea._bindings._) ---------------------------------------------------------------
    if is_ctrl(key, "v") {
        return Some(Action::PasteImage);
    }

    // ---- `?` toggles the shortcut panel on an empty input (tui.InputArea._bindings) -------------------------------------
    if !key.ctrl && !key.alt && letter(key) == Some('?') {
        if ctx.vim && !ctx.vi_insert {
            return None; // in vi's NORMAL mode `?` is vi's own backward search
        }
        if ctx.text.is_empty() {
            return Some(Action::ToggleHelp);
        }
        return Some(Action::Insert("?".to_string()));
    }

    // ---- vi NORMAL mode (`tui.InputBuffer`): the keys the prompt's vi state owns --------------------------------
    if ctx.vim {
        if ctx.vi_insert {
            if is_plain(key, "esc") {
                return Some(Action::ViNormal);
            }
        } else {
            if let Some(ch) = letter(key) {
                let pending = ctx.vi_pending;
                return Some(match (pending, ch) {
                    (Some('"'), _) => Action::ViRegister,
                    (Some('d'), 'w') => Action::ViDeleteWord,
                    (Some('d'), 'd') => Action::ViDeleteWord,
                    (Some('d'), _) => Action::ViPendingD,
                    (_, 'i') => Action::ViInsert,
                    (_, 'a') => Action::ViAppend,
                    (_, 'h') => Action::MoveLeft,
                    (_, 'l') => Action::MoveRight,
                    (_, '0') => Action::MoveHome,
                    (_, '$') => Action::MoveEnd,
                    (_, 'x') => Action::ViDeleteChar,
                    (_, 'p') => Action::ViPutAfter,
                    (_, 'P') => Action::ViPutBefore,
                    (_, 'd') => Action::ViPendingD,
                    (_, '"') => Action::ViRegister,
                    _ => return None,
                });
            }
        }
    }

    // ---- Backspace / Delete, whole placeholder (tui.InputArea._layout.placeholder) ------------------------------------------------
    if is_plain(key, "backspace") {
        return Some(if ctx.placeholder_before {
            Action::DeletePlaceholder { before: true }
        } else {
            Action::Backspace
        });
    }
    if is_plain(key, "delete") {
        return Some(if ctx.placeholder_after {
            Action::DeletePlaceholder { before: false }
        } else {
            Action::Delete
        });
    }

    // ---- Ctrl-D (tui.InputArea._bindings._) ------------------------------------------------------------------------------
    if is_ctrl(key, "d") {
        if !ctx.text.is_empty() {
            return Some(Action::Delete);
        }
        if ctx.busy && ctx.ctrl_d_idle {
            return Some(Action::ArmCtrlD);
        }
        return Some(Action::Quit);
    }

    // ---- Esc: the priority chain (tui.InputArea._bindings._) -------------------------------------------------------------
    if is_plain(key, "esc") {
        if ctx.vim && ctx.vi_insert {
            return None; // vi: insert → normal
        }
        if ctx.menu {
            return Some(Action::CloseMenu);
        }
        if ctx.help {
            return Some(Action::CloseHelp);
        }
        if ctx.busy {
            return Some(Action::Interrupt);
        }
        if ctx.esc_again {
            // Esc Esc: clear what is typed, or rewind (an empty input).
            return Some(if ctx.text.is_empty() {
                Action::Rewind
            } else {
                Action::ClearInput
            });
        }
        return Some(Action::ArmEsc {
            clear: !ctx.text.is_empty(),
        });
    }

    // ---- the buffer's own keys: no `@kb.add` upstream, prompt_toolkit's defaults ---------------------------------
    if is_plain(key, "left") {
        return Some(Action::MoveLeft);
    }
    if is_plain(key, "right") {
        return Some(Action::MoveRight);
    }
    // The word motions/delete prompt_toolkit binds by default (`Ctrl-Left`/`Alt-B`, `Ctrl-Right`/`Alt-F`, `Ctrl-W`).
    if is_ctrl(key, "left") || is_alt(key, "b") {
        return Some(Action::WordLeft);
    }
    if is_ctrl(key, "right") || is_alt(key, "f") {
        return Some(Action::WordRight);
    }
    if is_ctrl(key, "w") {
        return Some(Action::DeleteWord);
    }
    if is_plain(key, "home") {
        return Some(Action::MoveHome);
    }
    // Key::parse puts the modifier on `Key.shift`, never in the name (F60): is_key("shift+left") could never match.
    if is_shifted(key, "left") {
        return Some(Action::SelectLeft);
    }
    if is_shifted(key, "right") {
        return Some(Action::SelectRight);
    }
    if is_shifted(key, "home") {
        return Some(Action::SelectHome);
    }
    if is_shifted(key, "end") {
        return Some(Action::SelectEnd);
    }

    // ---- a printable character (prompt_toolkit's insertion binding) ---------------------------------------------
    printable(key).map(|c| Action::Insert(c.to_string()))
}

/// Enter on the menu: `/command` sends (or waits for its argument), an `@file` row only completes.
/// In the middle of a message only a skill completes, adding a space when the next character needs one.
fn menu_enter(ctx: &Context<'_>) -> Action {
    let insert = ctx.menu_insert.as_deref().unwrap_or("");
    if !insert.starts_with('/') {
        return Action::MenuComplete;
    }
    let last = ctx.before_cursor.split_whitespace().last().unwrap_or("");
    if ctx.needs_arg || ctx.before_cursor.len() > last.len() {
        Action::MenuCompleteWithSpace
    } else {
        Action::MenuCompleteAndSubmit
    }
}

/// Ctrl-C, whose meaning depends on state and on the 1.5 s window (`tui.ScreenLog.window`).
fn ctrl_c(ctx: &Context<'_>) -> Action {
    if ctx.answering {
        Action::CloseQuestion
    } else if ctx.has_selection {
        Action::CopySelection
    } else if ctx.finding.is_active() {
        Action::EndSearch
    } else if ctx.busy {
        Action::Interrupt
    } else if !ctx.text.is_empty() {
        Action::ClearInput
    } else if ctx.ctrl_c_again {
        Action::Quit
    } else {
        Action::ArmCtrlC
    }
}

/// The key's name, for the single-character cases.
fn letter(key: &Key) -> Option<char> {
    let mut chars = key.name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// A printable character that reaches the buffer when nothing binds it.
fn printable(key: &Key) -> Option<char> {
    if key.ctrl || key.alt {
        return None;
    }
    let c = letter(key)?;
    if c.is_control() {
        None
    } else {
        Some(c)
    }
}

/// The key is exactly this name with no modifier.
fn is_plain(key: &Key, name: &str) -> bool {
    key.name == name && !key.ctrl && !key.alt && !key.shift
}

/// The key is this name with Ctrl (Shift is part of the name for letters, so it is ignored here).
fn is_ctrl(key: &Key, name: &str) -> bool {
    key.name == name && key.ctrl && !key.alt
}

/// The key is this name with Alt (xterm's meta).
fn is_alt(key: &Key, name: &str) -> bool {
    key.name == name && key.alt && !key.ctrl
}

/// The key is this name with any modifiers; used for the Enter family.
fn is_key(key: &Key, name: &str) -> bool {
    key.name == name
}

/// The key is this name with Shift and no Ctrl/Alt.
fn is_shifted(key: &Key, name: &str) -> bool {
    key.name == name && key.shift && !key.ctrl && !key.alt
}

/// `usercommands.prose`: hide fenced blocks and inline backtick code from completion, including unfinished code
/// while typing. Ported here so the interface can share it without depending on the CLI crate.
pub fn prose(text: &str) -> String {
    if !text.contains('`') && !text.contains("~~~") {
        return text.to_string();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut ticks: Option<String> = None;
    for line in text.split('\n') {
        if let Some((ch, count)) = fence {
            let marker = line.trim();
            if marker.chars().count() >= count && marker.chars().all(|c| c == ch) {
                fence = None;
            }
            lines.push(String::new());
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(ch) = trimmed.chars().next().filter(|c| *c == '`' || *c == '~') {
            let count = trimmed.chars().take_while(|c| *c == ch).count();
            if count >= 3 {
                fence = Some((ch, count));
                lines.push(String::new());
                continue;
            }
        }
        let mut out = String::new();
        let chars: Vec<char> = line.chars().collect();
        let mut at = 0usize;
        while at < chars.len() {
            if chars[at] == '`' {
                let mut end = at;
                while end < chars.len() && chars[end] == '`' {
                    end += 1;
                }
                let part: String = chars[at..end].iter().collect();
                ticks = match ticks {
                    Some(ref open) if *open == part => None,
                    Some(open) => Some(open),
                    None => Some(part),
                };
                out.push_str(&chars[at..end].iter().collect::<String>());
                at = end;
            } else {
                let mut end = at;
                while end < chars.len() && chars[end] != '`' {
                    end += 1;
                }
                if ticks.is_none() {
                    out.extend(&chars[at..end]);
                }
                at = end;
            }
        }
        lines.push(out);
    }
    lines.join("\n")
}

/// The lowercased names of `/skill` mentions outside code (`usercommands.inline_names`).
pub fn inline_names(text: &str) -> Vec<String> {
    let visible = prose(text);
    let chars: Vec<char> = visible.chars().collect();
    let mut names: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] != '/' {
            index += 1;
            continue;
        }
        let preceded_by_space = index == 0 || chars[index - 1].is_whitespace();
        let starts_name = chars.get(index + 1).is_some_and(|c| c.is_ascii_alphanumeric());
        if !preceded_by_space || !starts_name {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < chars.len() && end < index + 41 {
            let c = chars[end];
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                end += 1;
            } else {
                break;
            }
        }
        let boundary = chars
            .get(end)
            .is_none_or(|c| !(c.is_alphanumeric() || *c == '_' || *c == '/' || *c == '.' || *c == '-'));
        if boundary {
            let name: String = chars[index + 1..end].iter().collect();
            let name = name.to_lowercase();
            if !names.contains(&name) {
                names.push(name);
            }
            index = end;
        } else {
            index += 1;
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_is_normalised_from_the_docs_spelling() {
        assert_eq!(Key::parse("escape"), Key::parse("esc"));
        assert_eq!(Key::parse("alt+escape"), Key::parse("alt+esc"));
    }

    #[test]
    fn uppercase_letter_keys_carry_shift() {
        let n = Key::parse("N");
        assert_eq!((n.name.as_str(), n.shift), ("N", true));
        let n = Key::parse("shift+n");
        assert_eq!((n.name.as_str(), n.shift), ("N", true));
    }

    #[test]
    fn mode_helpers_agree_with_each_other() {
        assert_eq!(detect_mode(false, true, true), Mode::FullScreen);
        assert!(accepts_keys(Mode::FullScreen));
        assert!(!accepts_keys(Mode::Pipe));
    }

    #[test]
    fn a_picker_walks_its_lists_with_left_right_and_tab() {
        let ctx = Context::new("").with_modal();
        let action = |spec: &str| action_for_ctx(&Key::parse(spec), &ctx);
        assert_eq!(action("right"), Some(Action::NextList));
        assert_eq!(action("tab"), Some(Action::NextList));
        assert_eq!(action("left"), Some(Action::PrevList));
        assert_eq!(action("shift+tab"), Some(Action::PrevList));
        // Without a picker those keys are the buffer's own: ←/→ move the cursor, Tab does nothing here.
        let typing = Context::new("hi");
        assert_eq!(action_for_ctx(&Key::parse("right"), &typing), Some(Action::MoveRight));
        assert_eq!(
            action_for_ctx(&Key::parse("shift+tab"), &typing),
            None,
            "Tab completes only with the menu open"
        );
    }

    #[test]
    fn an_answer_box_owns_the_keys_the_message_input_would_take() {
        let ctx = Context::new("").with_answering();
        let action = |spec: &str| action_for_ctx(&Key::parse(spec), &ctx);
        assert_eq!(action("f3"), Some(Action::SkipQuestion));
        assert_eq!(action("enter"), Some(Action::AnswerConfirm));
        assert_eq!(action("up"), Some(Action::AnswerPrev));
        assert_eq!(action("down"), Some(Action::AnswerNext));
        assert_eq!(action("esc"), Some(Action::CloseQuestion));
        assert_eq!(action("f2"), Some(Action::CloseQuestion));
        assert_eq!(action("ctrl+c"), Some(Action::CloseQuestion));
        assert_eq!(action("y"), Some(Action::Insert("y".to_string())));
        // Ctrl-F, Ctrl-R, Ctrl-G, Ctrl-V, Alt-P and Ctrl-D are bound with `typing` upstream, so they do nothing
        // while a question is being answered — even with the model busy, which is when a question usually waits.
        let busy = Context::new("").with_answering().with_busy();
        for spec in ["ctrl+f", "ctrl+r", "ctrl+g", "ctrl+v", "alt+p", "ctrl+d"] {
            assert_eq!(
                action_for_ctx(&Key::parse(spec), &busy),
                None,
                "{spec} must not fire while answering"
            );
        }
        // `?` toggles the shortcut panel with `filter=empty & typing`, so here it is only a character of the answer.
        assert_eq!(
            action_for_ctx(&Key::parse("?"), &busy),
            Some(Action::Insert("?".to_string()))
        );
        // F2 opens the first pending question when nothing is being answered yet (`filter=typing`).
        assert_eq!(
            action_for_ctx(&Key::parse("f2"), &Context::new("hi")),
            Some(Action::OpenQuestion)
        );
        // A paste keeps its spaces: the answer is one line (`data.replace("\n", " ")`).
        assert_eq!(bracketed_paste("a\nb", &ctx), Action::Paste("a b".to_string()));
    }

    #[test]
    fn delete_and_backspace_treat_a_placeholder_atomically_from_every_inside_position() {
        let token = "[Pasted text #1 +3 lines]";
        let text = format!("{token} tail");
        // Delete at the opening bracket, at every internal boundary up to just before `]`, removes the whole token.
        for cursor in 0..token.chars().count() {
            assert_eq!(
                placeholder_at(&text, cursor, false),
                Some((0, token.chars().count())),
                "Delete at {cursor} must select the whole placeholder"
            );
        }
        // Backspace after the token or inside it removes it whole; Backspace at its start edits the previous text.
        for cursor in 1..=token.chars().count() {
            assert_eq!(
                placeholder_at(&text, cursor, true),
                Some((0, token.chars().count())),
                "Backspace at {cursor} must select the whole placeholder"
            );
        }
        assert_eq!(placeholder_at(&text, 0, true), None);
        // Once the cursor is beyond the closing bracket, Delete edits the following text normally.
        let after = token.chars().count() + 1;
        assert_eq!(placeholder_at(&text, after, false), None);
        assert_eq!(placeholder_at(&text, after, true), None);
        // Text that only looks like an opening bracket is not a placeholder.
        assert_eq!(placeholder_at("[note] tail", 2, false), None);
        assert_eq!(placeholder_at(&format!("{token} tail"), after, true), None);
    }
}
