//! The interactive loop: keys in, log lines out, a turn in between.
//!
//! Ported from `ui.py`'s `Interactive` (`ui.Interactive`). This is the module that ties the other four together:
//! `input` decides what a key means, `commands` runs what a slash command asks, `render` turns agent events into
//! lines, `layout` draws the chrome and `log` holds the screen.
//!
//! # Threads and events
//!
//! `docs/06-impl-tui.md` §0.1 forbids the original's shared `RLock`ed `ScreenLog` touched by a worker thread. Here
//! the screen has exactly one owner — the UI thread — and a turn only sends *semantic* events
//! (`model_call` / `tool_start` / `tool_end` / `text` / `turn_end`) through the [`Turn`] interface. Rendering happens
//! when the UI thread reduces those events in [`App::pump`]; nothing is rendered off-thread.
//!
//! The interface is a value on purpose: the real terminal driver in `freehand-cli` owns the clock, the TTY and the
//! agent thread, while a test drives the same loop with a scripted [`Turn`] and no terminal at all.
//!
//! # Replacing instead of appending
//!
//! While a turn runs, the last block on screen is a `Running …` placeholder. Every event that prints something first
//! takes that block away and puts it back below the new output, so the running line is always the newest row. When
//! `turn_end` arrives, the renderer's close line is moved onto the placeholder with [`LogState::redraw_from`]: the
//! frame the reader sees never contains both `Running …` and the finished turn (`docs/06-impl-tui.md` §1.1).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ask::{Answer, Interaction, Question};
use crate::commands::{self, Input, LoginUpdate, Session};
use crate::event_kind::EventKind;
use crate::input::{self, Action, Context, Finding, Mode};
use crate::layout::{FooterState, Hint, Layout, Slam, SLAM_FPS};
use crate::log::LogState;
use crate::render::{fit, Renderer};

/// What the screen says while a turn runs (`ui.py`'s summary line before there is one).
pub const RUNNING: &str = " ├─ Running …";
/// Esc twice inside this window clears the input, or rewinds an empty one (`tui.ScreenLog.window`).
pub const ESC_WINDOW: Duration = Duration::from_secs(1);
/// Ctrl-C twice inside this window leaves (`tui.ScreenLog.window`).
pub const CTRL_C_WINDOW: Duration = Duration::from_millis(1500);
/// Ctrl-D while busy waits this long before it arms instead of leaving (`tui.ScreenLog.window`).
pub const CTRL_D_WINDOW: Duration = Duration::from_secs(3);
/// How long a footer flash stays (`tui.ScreenLog.window`).
pub const FLASH_WINDOW: Duration = Duration::from_secs(4);
/// Rows of a picker drawn at once (`PICKER_ROWS`, `tui.ScreenLog.window`).
pub const PICKER_ROWS: usize = 10;

/// One image pasted into the input, waiting for the message that sends it (`ui.Interactive.style`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// The `[Image #n]` token the input shows; the message's text names the image by it.
    pub token: String,
    /// The bytes as the clipboard gave them (PNG/JPEG/GIF/WebP, sniffed by the runtime side).
    pub bytes: Vec<u8>,
    /// What the image is called in an attachment note (`clipboard`, or the file's name; `ui.Interactive.add_image`).
    pub label: String,
}

/// The modal question on screen (`tui.select` / `tui.secret`), with the state drawn under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub question: Question,
    /// The row Enter picks, counted in the *matching* rows.
    pub selected: usize,
    /// What has been typed into a filterable list, or the hidden text of a secret.
    pub filter: String,
    /// The list in view when the rows are several lists (`tui.select`'s `state["tab"]`), else 0.
    pub tab: usize,
    /// Where each list was left, to come back to (`left` in `tui.select`).
    pub left: Vec<Option<usize>>,
}

/// What a session switch puts on the cleared screen (`start_over`, `ui.Interactive.start_over`).
///
/// The events are renderer-shaped (`user` / `stream` / `turn_end`), which is the same data the live turn sends; replay
/// therefore draws history through exactly the code path that drew it the first time (`ui.Interactive.start_over`).
#[derive(Debug, Clone, Default)]
pub struct ScreenReset {
    pub events: Vec<Value>,
    /// The welcome rows (`brand.banner`): mark, name/version, slogan and what this session is.
    pub banner: Vec<String>,
    /// A line after the history, e.g. `Resumed · 3 model calls so far`.
    pub notice: Option<String>,
}

/// A pending `request_user_input` request being answered (`tui.InputArea.question` / `answers` / `answer`).
///
/// Upstream keeps the request, the answers taken so far and a one-line `Buffer` for what is typed; the buffer is
/// append-only here (Backspace removes the last character, the cursor keys do nothing), which is what answering a
/// one-line question needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answering {
    /// The request as `questions.Questions.snapshot` gives it: `{"id", "wait", "questions": [{"title", "options"}]}`.
    pub request: Value,
    /// The answers given so far, one per question of the request, in the order they were asked.
    pub answers: Vec<String>,
    /// What has been typed for the question on screen.
    pub text: String,
}

/// A command line stopped at a picker and is re-run each time an answer arrives.
#[derive(Debug, Clone)]
struct Replay {
    line: String,
    /// How many lines of the command's output are already on screen (`Outcome.lines` is recomputed from the start).
    printed: usize,
}

/// What moves a turn, as the UI thread sees it.
///
/// The real implementation is the terminal driver's: it starts the agent on a worker thread and forwards the
/// observer events through a channel. A test implements this over a script. Neither the renderer nor the log is
/// visible through this interface, which is the whole point of §0.1.
pub trait Turn {
    /// Hand `text` to the agent. The first event may not be ready yet; [`Turn::next_event`] is polled later.
    fn start(&mut self, text: &str) -> Result<(), String>;
    /// Hand `text` and the images the message carries; the default drops the images for a driver that has none.
    fn start_images(&mut self, text: &str, images: &[Image]) -> Result<(), String> {
        let _ = images;
        self.start(text)
    }
    /// The next event the agent has produced, or `None` when it has none right now.
    fn next_event(&mut self) -> Option<Value>;
    /// The image on the clipboard as the token to insert (`ui.Interactive.activity`), when the driver can read one.
    ///
    /// `None` is both "nothing on the clipboard" and "this driver cannot read one"; the interface flashes the same
    /// sentence for both because upstream does. The bytes travel with the token so the message can carry them.
    fn paste_image(&mut self) -> Option<Image> {
        None
    }
    /// `!command` (`ui.Interactive.command`): run it in the person's shell and stream its output through the same
    /// `tool_start`/`tool_output`/`tool_end` path a bash tool uses.
    fn shell(&mut self, _command: &str, _share: bool) -> Result<(), String> {
        Err("this interface cannot run shell commands".to_string())
    }

    /// Ask the runtime to stop the running turn. Called before the UI closes the turn, so a cancellation is not
    /// reported as a normal end (`ui.Renderer.output_lines.build`); the default is right for a build with no runtime behind it.
    fn interrupt(&mut self) {}
}

/// The honest default: this build has the interface but no agent wired behind it yet.
///
/// Submit a message and the turn closes at once saying so; every other part of the screen (commands, editing,
/// history, folding, scrolling, help) works. `freehand-cli`'s terminal driver uses the same value until the agent
/// runtime is connected.
#[derive(Default)]
pub struct NotConnected {
    pending: Option<Value>,
}

impl Turn for NotConnected {
    fn start(&mut self, _text: &str) -> Result<(), String> {
        self.pending = Some(json!({
            "type": "turn_end",
            "status": "unavailable",
            "summary": "the model runtime is not connected in this build",
        }));
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        self.pending.take()
    }
}

/// A session with every method at its default: commands work and print their text, nothing is read or written.
#[derive(Default)]
pub struct EmptySession;

impl Session for EmptySession {}

/// One interactive session, as a value: the loop it is driven by lives in `freehand-cli`.
/// 正在播放的上下文压缩动画（IT-7，2026-12-24）：`Slam` 状态机 + 开始时刻。
pub struct ActiveSlam {
    pub slam: Slam,
    pub started: Instant,
}

pub struct App {
    /// The screen. Between events this is the authority; [`Renderer`] owns the same log while it renders.
    pub log: LogState,
    pub renderer: Renderer,
    pub layout: Layout,
    /// What has been typed but not submitted.
    pub input: String,
    /// The cursor, in characters (not bytes) from the start of `input`.
    pub cursor: usize,
    /// Which interface this is; a pipe has no input area (`ui.Spinner.start`).
    pub mode: Mode,
    /// The slash commands' view of the session.
    pub session: Box<dyn Session>,
    /// Where turn events come from.
    pub turn: Box<dyn Turn>,
    /// A turn is in flight.
    pub busy: bool,
    /// The `Running …` block, always the last block while it exists.
    pub running: Option<u64>,
    /// What was submitted, oldest first, for Up / Down.
    pub history: Vec<String>,
    /// The shared `history` file and the folder this interface writes for (`inputs.ProjectHistory`).
    history_file: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// The palette lines are drawn in; `None` is plain text (tests, a pipe, a colourless terminal).
    log_color: Option<&'static [(&'static str, &'static str)]>,
    /// The mouse selection over the drawn frame (`tui.InputBuffer.text`), if there is one.
    selection: Option<crate::selection::Selection>,
    /// The previous press, for the double-click test (`tui.py:_pressed`): the time and the cell.
    last_press: Option<(std::time::Instant, crate::selection::Pos)>,
    /// Where in `history` the input is standing, counted from the end.
    pub history_at: Option<usize>,
    /// The shortcut panel is open (`?`).
    pub help_open: bool,
    pub help_page: usize,
    /// The row Enter takes in the `/` menu.
    pub menu_selected: usize,
    /// `@` completion's snapshot of the project (`tui._modal`), keyed by the session's folder. `RefCell` because
    /// the menu is drawn from `&self`, while a stale index refreshes itself on use.
    files: RefCell<Option<crate::files::FileIndex>>,
    /// The footer's flash and when it was set.
    pub flash: Option<(String, Instant)>,
    /// Messages typed while the model was busy, sent one after another.
    pub queued: VecDeque<String>,
    /// The last command output, for Ctrl-O off the full screen (`ui.Interactive.command`).
    pub last_output: Option<String>,
    /// Ctrl-F's state (`Finding::None` when closed).
    pub finding: Finding,
    /// The modal question on screen; keys go to it until it is answered (`tui.select`).
    pub asking: Option<Asking>,
    /// The `request_user_input` box the runtime asks its questions through (`ui.Interactive.question_boxes`), when
    /// the driver installed one. The interface reads its pending list and answers through it.
    pub questions: Option<Arc<freehand_agent::questions::Questions>>,
    /// The pending question being answered, once F2 opened its answer box (`tui.InputArea.question`).
    pub answering: Option<Answering>,
    /// Images pasted into the input, in the order their `[Image #n]` tokens were inserted (`ui.Interactive.select`).
    pub images: Vec<Image>,
    /// Large pastes collapsed to `[Pasted text #n +m lines]` until the message is sent (`ui.Interactive.select`).
    pub pastes: std::collections::BTreeMap<usize, String>,
    /// Monotonic id for a collapsed paste. Removing an older token must not make the next paste reuse its id while a
    /// different token with that id is still in the input: `BTreeMap::insert` would overwrite its body.
    next_paste_id: usize,
    /// Top visible visual row of the wrapped input (0-based). `frame` scrolls it to keep the caret visible.
    input_scroll: usize,
    /// Absolute screen cell (row, col) of the input caret after the last `frame`, when the composer is active.
    /// The CLI driver places the real terminal cursor here and makes it visible again after entering full screen.
    pub input_cursor: Option<(usize, usize)>,
    /// Input edits for Ctrl-_ / Ctrl-Y (`prompt_toolkit`'s undo/redo): (text, cursor).
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// One end of the input selection; the cursor is the other (`prompt_toolkit`'s shift selection).
    input_anchor: Option<usize>,
    /// The next retry (`ui.Interactive.wait`): the service's reason and when the wait ends.
    retry: Option<(String, Instant)>,
    /// vi state (`tui.wait`): NORMAL/INSERT, the pending operator/register, and the yank register.
    vi_insert: bool,
    vi_pending: Option<char>,
    vi_register: String,
    /// The command line stopped at a picker, re-run as answers arrive.
    command: Option<Replay>,
    /// Where modal answers go (`None` for a session that has no modal interface).
    interaction: Option<Arc<Interaction>>,
    /// The turn printed something after the `Running …` placeholder (so the placeholder can no longer just be
    /// rewritten in place: the receipt has to close the turn instead).
    saw_output: bool,
    /// The text that was in the input when history navigation started.
    draft: String,
    esc_at: Option<Instant>,
    ctrl_c_at: Option<Instant>,
    ctrl_x_pending: bool,
    busy_since: Option<Instant>,
    menu_dismissed: bool,
    /// The last status-line output [`App::pump`] saw, so a background update marks the frame dirty.
    status_line: Option<String>,
    /// 上下文压缩动画（`transcript_edit` 触发，播放完成把结果行推入 log）。
    pub slam: Option<ActiveSlam>,
}

impl App {
    /// An idle full-screen interface with no session and no agent behind it.
    pub fn new(width: usize, height: usize) -> Self {
        Self::with_parts(
            width,
            height,
            Mode::FullScreen,
            Box::new(EmptySession),
            Box::new(NotConnected::default()),
        )
    }

    /// The same, deciding the mode from the streams (`ui.Renderer.images_viewed`).
    pub fn with_mode(mode: Mode, width: usize, height: usize) -> Self {
        Self::with_parts(
            width,
            height,
            mode,
            Box::new(EmptySession),
            Box::new(NotConnected::default()),
        )
    }

    /// Everything injected, which is what a test does.
    pub fn with_parts(width: usize, height: usize, mode: Mode, session: Box<dyn Session>, turn: Box<dyn Turn>) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let renderer = Renderer::with_width(width);
        App {
            log: LogState::new(width),
            renderer,
            layout: Layout::new(width, height),
            input: String::new(),
            cursor: 0,
            mode,
            session,
            turn,
            busy: false,
            running: None,
            history: Vec::new(),
            history_file: None,
            log_color: None,
            selection: None,
            last_press: None,
            history_at: None,
            help_open: false,
            help_page: 0,
            menu_selected: 0,
            files: RefCell::new(None),
            flash: None,
            queued: VecDeque::new(),
            last_output: None,
            finding: Finding::None,
            asking: None,
            questions: None,
            answering: None,
            images: Vec::new(),
            pastes: std::collections::BTreeMap::new(),
            next_paste_id: 1,
            input_scroll: 0,
            input_cursor: None,
            undo: Vec::new(),
            input_anchor: None,
            retry: None,
            vi_insert: true,
            vi_pending: None,
            vi_register: String::new(),
            redo: Vec::new(),
            command: None,
            interaction: None,
            saw_output: false,
            draft: String::new(),
            esc_at: None,
            ctrl_c_at: None,
            ctrl_x_pending: false,
            busy_since: None,
            menu_dismissed: false,
            status_line: None,
            slam: None,
        }
    }

    /// Load the shared input history (`inputs.ProjectHistory`) and remember where to append new entries.
    ///
    /// Called by the interactive driver only: a test or a pipe keeps an in-memory history and never touches disk.
    pub fn enable_history(&mut self, path: std::path::PathBuf, cwd: std::path::PathBuf) {
        self.history = crate::history::load(&path, &cwd);
        self.history_file = Some((path, cwd));
    }

    /// Draw in a palette. `auto` or an unknown name leaves plain text, so `/theme auto` on a terminal that answered
    /// no background probe is still readable.
    pub fn set_color(&mut self, name: &str) {
        self.log_color = crate::theme::palette(name);
    }

    /// Draw a run of log lines: plain for non-code lines by their role, [`crate::theme::highlight`] between fences and
    /// for diff lines. The fence state is tracked across the run, so a code block is coloured wherever it starts.
    fn painted_lines(&self, lines: Vec<String>) -> Vec<String> {
        let Some(palette) = self.log_color else {
            return lines;
        };
        let mut in_fence = false;
        lines
            .into_iter()
            .map(|line| painted_line(palette, &line, &mut in_fence))
            .collect()
    }

    // ---- what the key table reads ------------------------------------------------------------------------------- //

    /// The state `input::action_for_ctx` needs, built from this interface.
    pub fn context(&self) -> Context<'_> {
        let at = self.byte_at(self.cursor);
        let selected = self.selected_menu_name();
        Context {
            text: &self.input,
            before_cursor: &self.input[..at],
            menu: self.menu_visible(),
            menu_insert: selected.clone(),
            needs_arg: selected.as_deref() == Some("/rename"),
            busy: self.busy,
            queued: !self.queued.is_empty(),
            help: self.help_open,
            finding: self.finding,
            scrolled: self.log.offset > 0,
            vim: self.session.vim(),
            vi_insert: if self.session.vim() { self.vi_insert } else { true },
            vi_pending: self.vi_pending,
            has_selection: self.input_anchor.is_some_and(|anchor| anchor != self.cursor),
            placeholder_before: input::placeholder_at(&self.input, self.cursor, true).is_some(),
            placeholder_after: input::placeholder_at(&self.input, self.cursor, false).is_some(),
            esc_again: self.esc_at.is_some_and(|t| t.elapsed() < ESC_WINDOW),
            ctrl_c_again: self.ctrl_c_at.is_some_and(|t| t.elapsed() < CTRL_C_WINDOW),
            ctrl_d_idle: self.busy_since.is_some_and(|t| t.elapsed() > CTRL_D_WINDOW),
            ctrl_x_pending: self.ctrl_x_pending,
            mode: self.mode,
            modal: self.asking.is_some(),
            answering: self.answering.is_some(),
        }
    }

    /// The width the frame is drawn at.
    pub fn width(&self) -> usize {
        self.layout.width
    }

    /// Whether a turn is in flight.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// A new terminal size: the log re-wraps and keeps the reader's place (`A-M5-04`).
    pub fn resize(&mut self, width: usize, height: usize) {
        let width = width.max(1);
        self.layout = Layout::new(width, height.max(1));
        self.with_renderer(|renderer| renderer.set_width(width));
    }

    /// `start_over` (`ui.Interactive.start_over`): another session owns the screen now.
    ///
    /// The old conversation goes, the new session's history is drawn through the same renderer path that drew it
    /// live (`ui.Interactive.start_over`), and a session switch ends in a fresh turn state: no half-written reply, no open
    /// command group, no `Running …` placeholder.
    pub fn reset_and_replay(&mut self, reset: &ScreenReset) {
        self.log.clear();
        // A fresh renderer drops the reply/group/stream state of the old session; the log above is the only carry-over.
        self.renderer = Renderer::with_width(self.layout.width);
        self.running = None;
        self.saw_output = false;
        self.help_open = false;
        self.help_page = 0;
        self.menu_selected = 0;
        self.menu_dismissed = false;
        self.finding = Finding::None;
        // The questions belong to the session that was open: a switch leaves its answer box behind.
        self.answering = None;
        self.command = None;
        self.interaction = None;
        if !reset.banner.is_empty() {
            let _ = self.log.push(reset.banner.clone());
        }
        for event in &reset.events {
            self.render_event(event);
        }
        if let Some(notice) = &reset.notice {
            self.notice(notice);
        }
        self.log.bottom();
    }

    /// The modal question as rows under the history (`tui.picker_body`, `tui.picker_body`): title, subtitle,
    /// the window of choices around the selection, and the one-line key hint.
    fn question_lines(&self) -> Vec<String> {
        let Some(asking) = self.asking.as_ref() else {
            return Vec::new();
        };
        let mut out = vec![format!(" {}", asking.question.title())];
        match &asking.question {
            Question::Select {
                subtitle,
                filterable,
                tabs,
                empty,
                ..
            } => {
                // Several lists: the one in view on a band, or what the search across them all covers
                // (`picker_body(tabs=)`).
                let searching = !asking.filter.trim().is_empty();
                if let Some(tabs) = tabs {
                    if searching {
                        out.push(format!("   {}", tabs.across));
                    } else {
                        out.push(format!(
                            " {}",
                            crate::layout::tab_line(&tabs.names, asking.tab, self.layout.width)
                        ));
                    }
                }
                // `subtitle` is one per list (and one more for the search) when there are tabs.
                let about = match tabs {
                    Some(tabs) => tabs.subtitle(asking.tab, searching),
                    None => subtitle.clone(),
                };
                for line in about.lines().filter(|line| !line.trim().is_empty()) {
                    out.push(format!(" {line}"));
                }
                let matches = self.question_matches();
                let total = matches.len();
                // The selected row stays in view; at most `PICKER_ROWS` rows are drawn (`tui.PICKER_ROWS`).
                let start = asking
                    .selected
                    .saturating_sub(PICKER_ROWS / 2)
                    .min(total.saturating_sub(PICKER_ROWS));
                let stop = (start + PICKER_ROWS).min(total);
                for (offset, index) in matches[start..stop].iter().enumerate() {
                    let choice = &asking.question.choices()[*index];
                    let mark = if start + offset == asking.selected {
                        " ❯ "
                    } else {
                        "   "
                    };
                    let detail = if choice.detail.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", choice.detail)
                    };
                    out.push(format!("{mark}{}{detail}", choice.label));
                }
                if total == 0 {
                    // `empty` is said of a list without rows (`select(empty=)`), else upstream's own sentence.
                    out.push(format!(
                        "   {}",
                        if empty.is_empty() {
                            "nothing matches".to_string()
                        } else {
                            empty.clone()
                        }
                    ));
                }
                if total > PICKER_ROWS {
                    out.push(format!("   {} of {} · ↑↓ for more", asking.selected + 1, total));
                }
                if *filterable && !asking.filter.is_empty() {
                    out.push(format!(" ⌕ {}", asking.filter));
                }
                let mut hint = "   ↑↓ choose · enter select · esc cancel".to_string();
                if tabs.is_some() {
                    hint.push_str(" · ←→ connection");
                }
                if *filterable {
                    hint.push_str(if searching {
                        ""
                    } else if tabs.is_some() {
                        " · type to search all"
                    } else {
                        " · type to filter"
                    });
                }
                out.push(hint);
            }
            Question::Secret { detail, .. } => {
                if !detail.is_empty() {
                    out.push(format!(" {detail}"));
                }
                // Only dots: a key is never shown (`PasswordProcessor(char="•")`, `tui.select.shown`).
                out.push(format!(" › {}", "•".repeat(asking.filter.chars().count())));
                out.push("   enter save · esc cancel".to_string());
            }
            Question::Text { detail, .. } => {
                if !detail.is_empty() {
                    out.push(format!(" {detail}"));
                }
                out.push(format!(" › {}", asking.filter));
                out.push("   enter save · esc cancel".to_string());
            }
        }
        out
    }

    // ---- the keys ---------------------------------------------------------------------------------------------- //

    /// Apply one key press; `Some` when the interface should stop, with the exit code.
    pub fn key(&mut self, action: Action) -> Option<i32> {
        // A pipe has no input area at all (`input::accepts_keys`).
        if !input::accepts_keys(self.mode) {
            return None;
        }
        // A modal question owns every key while it is open (`tui.select`), and Esc cancels it instead of the model.
        if self.asking.is_some() {
            return self.question_key(action);
        }
        // A pending question's answer box owns the keys the message input would take (`answering` upstream).
        if self.answering.is_some() {
            if let Some(result) = self.answer_key(&action) {
                return result;
            }
        }
        // Every key except the arming ones breaks the Esc / Ctrl-C chains (`tui.select`, `tui.select`).
        let arming = matches!(
            &action,
            Action::ArmEsc { .. } | Action::ArmCtrlC | Action::ArmCtrlD | Action::BeginCtrlX
        );
        if !arming {
            self.esc_at = None;
            self.ctrl_c_at = None;
        }
        if !matches!(&action, Action::BeginCtrlX) {
            self.ctrl_x_pending = false;
        }
        match action {
            Action::Insert(text) => {
                self.insert(&text);
                None
            }
            Action::Paste(text) => {
                let lines = text.trim_end_matches(char::from(10)).matches(char::from(10)).count() + 1;
                if text.chars().count() > 1500 || lines > 20 {
                    let n = self.next_paste_id;
                    self.next_paste_id = self.next_paste_id.saturating_add(1);
                    self.pastes.insert(n, text);
                    self.insert(&format!("[Pasted text #{n} +{lines} lines] "));
                } else {
                    self.insert(&text);
                }
                None
            }
            Action::Newline => {
                self.insert("\n");
                None
            }
            Action::Backspace => {
                self.backspace();
                None
            }
            Action::Delete => {
                self.delete();
                None
            }
            Action::DeletePlaceholder { before } => {
                if let Some((start, end)) = input::placeholder_at(&self.input, self.cursor, before) {
                    let (start, end) = (self.byte_at(start), self.byte_at(end));
                    let token = self.input[start..end].to_string();
                    self.input.replace_range(start..end, "");
                    self.cursor = self.input[..start].chars().count();
                    if let Some(_n) = token
                        .strip_prefix("[Image #")
                        .and_then(|rest| rest.trim_end_matches(']').parse::<usize>().ok())
                    {
                        self.images.retain(|image| image.token != token);
                    }
                    if let Some(n) = token
                        .strip_prefix("[Pasted text #")
                        .and_then(|rest| rest.split(' ').next())
                        .and_then(|n| n.parse::<usize>().ok())
                    {
                        self.pastes.remove(&n);
                    }
                }
                None
            }
            Action::SelectLeft => {
                if self.input_anchor.is_none() {
                    self.input_anchor = Some(self.cursor);
                }
                self.cursor = self.cursor.saturating_sub(1);
                None
            }
            Action::SelectRight => {
                if self.input_anchor.is_none() {
                    self.input_anchor = Some(self.cursor);
                }
                self.cursor = (self.cursor + 1).min(self.char_len());
                None
            }
            Action::SelectHome => {
                if self.input_anchor.is_none() {
                    self.input_anchor = Some(self.cursor);
                }
                self.cursor = 0;
                None
            }
            Action::SelectEnd => {
                if self.input_anchor.is_none() {
                    self.input_anchor = Some(self.cursor);
                }
                self.cursor = self.char_len();
                None
            }
            Action::CopySelection => {
                if let Some(text) = self.selected_input() {
                    crate::clipboard::copy_to_stdout(&text);
                }
                None
            }
            Action::CutSelection => {
                if let Some(text) = self.selected_input() {
                    crate::clipboard::copy_to_stdout(&text);
                    if let Some(anchor) = self.input_anchor.take() {
                        let start = anchor.min(self.cursor);
                        let end = anchor.max(self.cursor);
                        let (start, end) = (self.byte_at(start), self.byte_at(end));
                        self.remember();
                        self.input.replace_range(start..end, "");
                        self.cursor = self.input[..start].chars().count();
                    }
                }
                None
            }
            Action::MoveLeft => {
                self.cursor = self.cursor.saturating_sub(1);
                self.input_anchor = None;
                None
            }
            Action::Undo => {
                if let Some((text, cursor)) = self.undo.pop() {
                    self.redo.push((std::mem::take(&mut self.input), self.cursor));
                    self.input = text;
                    self.cursor = cursor.min(self.char_len());
                    self.menu_dismissed = false;
                }
                None
            }
            Action::Redo => {
                if let Some((text, cursor)) = self.redo.pop() {
                    self.undo.push((std::mem::take(&mut self.input), self.cursor));
                    self.input = text;
                    self.cursor = cursor.min(self.char_len());
                    self.menu_dismissed = false;
                }
                None
            }
            Action::ViNormal => {
                self.vi_insert = false;
                self.vi_pending = None;
                None
            }
            Action::ViInsert => {
                self.vi_insert = true;
                self.vi_pending = None;
                None
            }
            Action::ViAppend => {
                self.vi_insert = true;
                self.vi_pending = None;
                self.cursor = (self.cursor + 1).min(self.char_len());
                None
            }
            Action::ViPendingD => {
                self.vi_pending = Some('d');
                None
            }
            Action::ViRegister => {
                self.vi_pending = if self.vi_pending == Some('"') { None } else { Some('"') };
                None
            }
            Action::ViDeleteChar => {
                self.vi_pending = None;
                let chars: Vec<char> = self.input.chars().collect();
                if self.cursor < chars.len() {
                    let (start, end) = self.token_range(self.cursor, self.cursor + 1);
                    self.vi_register = chars[start..end].iter().collect();
                    let (start, end) = (self.byte_at(start), self.byte_at(end));
                    self.remember();
                    self.input.replace_range(start..end, "");
                }
                None
            }
            Action::ViDeleteWord => {
                self.vi_pending = None;
                let chars: Vec<char> = self.input.chars().collect();
                let mut end = self.cursor;
                while end < chars.len() && chars[end].is_whitespace() {
                    end += 1;
                }
                while end < chars.len() && !chars[end].is_whitespace() {
                    end += 1;
                }
                let (start, end) = self.token_range(self.cursor, end.max(self.cursor + 1));
                self.vi_register = chars[start..end.min(chars.len())].iter().collect();
                let (start, end) = (self.byte_at(start), self.byte_at(end));
                self.remember();
                self.input.replace_range(start..end, "");
                self.input_anchor = None;
                None
            }
            Action::ViPutAfter | Action::ViPutBefore => {
                let after = matches!(action, Action::ViPutAfter);
                self.vi_pending = None;
                if !self.vi_register.is_empty() {
                    let at = (self.cursor + usize::from(after)).min(self.char_len());
                    let byte = self.byte_at(at);
                    let text = self.vi_register.clone();
                    self.remember();
                    self.input.insert_str(byte, &text);
                    self.cursor = at + text.chars().count() - usize::from(after);
                }
                None
            }
            Action::WordLeft => {
                self.cursor = word_left(&self.input, self.cursor);
                None
            }
            Action::WordRight => {
                self.cursor = word_right(&self.input, self.cursor);
                None
            }
            Action::DeleteWord => {
                self.remember();
                let from = word_left(&self.input, self.cursor);
                let start = self.byte_at(from);
                let end = self.byte_at(self.cursor);
                self.input.replace_range(start..end, "");
                self.cursor = from;
                None
            }
            Action::MoveRight => {
                self.cursor = (self.cursor + 1).min(self.char_len());
                self.input_anchor = None;
                None
            }
            Action::MoveHome => {
                self.cursor = 0;
                None
            }
            Action::MoveEnd => {
                self.cursor = self.char_len();
                None
            }
            Action::HistoryPrev => {
                self.history_prev();
                None
            }
            Action::HistoryNext => {
                self.history_next();
                None
            }
            Action::TakeBack => {
                self.flash("Nothing is queued");
                None
            }
            Action::HistorySearch => {
                self.flash("Nothing sent yet");
                None
            }
            Action::MenuPrev => {
                self.menu_selected = self.menu_selected.saturating_sub(1);
                None
            }
            Action::MenuNext => {
                let count = self.visible_menu().len();
                if count > 0 {
                    self.menu_selected = (self.menu_selected + 1).min(count - 1);
                }
                None
            }
            Action::MenuComplete => {
                self.complete(false);
                None
            }
            Action::MenuCompleteAndSubmit => {
                self.complete(false);
                self.submit()
            }
            Action::MenuCompleteWithSpace => {
                self.complete(true);
                None
            }
            Action::CloseMenu => {
                self.menu_dismissed = true;
                None
            }
            Action::Submit => self.submit(),
            Action::ClearInput => {
                self.input.clear();
                self.cursor = 0;
                self.menu_dismissed = false;
                self.flash("Cleared · ↑ brings it back");
                None
            }
            Action::Rewind => {
                // Esc Esc: the same picker `/rewind` runs (`ui.Interactive.command`). It may need answers, so it goes through the
                // command replay loop rather than restoring anything here.
                self.menu_dismissed = false;
                self.command = Some(Replay {
                    line: "/rewind".to_string(),
                    printed: 0,
                });
                self.run_command()
            }
            Action::ArmEsc { clear } => {
                self.esc_at = Some(Instant::now());
                self.flash(if clear {
                    "Esc again to clear the message"
                } else {
                    "Esc again to rewind"
                });
                None
            }
            Action::ArmCtrlC => {
                self.ctrl_c_at = Some(Instant::now());
                self.flash("Press Ctrl-C again to quit");
                None
            }
            Action::ArmCtrlD => {
                self.flash("Press Ctrl-D again to stop and quit");
                None
            }
            Action::Interrupt => {
                self.interrupt();
                None
            }
            Action::Quit => Some(0),
            Action::StartSearch => {
                self.finding = Finding::Typing;
                self.flash("Search works on the full screen; scroll the terminal back instead");
                None
            }
            Action::EndSearch => {
                self.finding = Finding::None;
                None
            }
            Action::SearchOlder | Action::SearchNewer => None,
            Action::ToggleHelp => {
                self.help_open = !self.help_open;
                self.help_page = 0;
                None
            }
            Action::CloseHelp => {
                self.help_open = false;
                None
            }
            Action::HelpPrev => {
                self.help_page = self.help_page.saturating_sub(1);
                None
            }
            Action::HelpNext => {
                let view = self.layout.help_at(self.busy, self.help_page);
                if view.page + 1 < view.pages {
                    self.help_page = view.page + 1;
                }
                None
            }
            Action::EditInEditor => {
                let text = expand_pastes(&self.input, &self.pastes);
                let cursor = text.chars().count();
                match self.session.edit_input(&text, cursor) {
                    Ok(Some(edited)) => {
                        self.input = edited;
                        self.cursor = self.char_len();
                        self.pastes.clear();
                        self.menu_dismissed = false;
                    }
                    Ok(None) => {}
                    Err(reason) => self.flash(reason),
                }
                None
            }
            Action::BeginCtrlX => {
                self.ctrl_x_pending = true;
                None
            }
            Action::PasteImage => {
                match self.turn.paste_image() {
                    // Upstream adds the separating space itself (`ui.Interactive.activity`), so a second Ctrl-V does not glue
                    // two tokens together. An empty token means the driver already reported the refusal.
                    Some(image) if !image.token.is_empty() => {
                        if !image.bytes.is_empty() {
                            let budget = self.session.image_max_bytes();
                            match freehand_core::attachments::prepare(&image.bytes, budget) {
                                Ok(bytes) => {
                                    let image = Image {
                                        token: image.token,
                                        bytes,
                                        label: image.label,
                                    };
                                    self.insert(&format!("{} ", image.token));
                                    self.images.push(image);
                                }
                                Err(error) => {
                                    self.flash(format!("clipboard was not attached ({error})"));
                                }
                            }
                        } else {
                            self.insert(&format!("{} ", image.token));
                            self.images.push(image);
                        }
                    }
                    Some(_) => {}
                    // `ui.Interactive.paste_image`: only macOS is told about Cmd+V; elsewhere it would be wrong.
                    None => self.flash(if cfg!(target_os = "macos") {
                        "No image on the clipboard (Cmd+V pastes text)"
                    } else {
                        "No image on the clipboard"
                    }),
                }
                None
            }
            Action::ModelPicker => {
                self.input = "/model".to_string();
                self.cursor = self.char_len();
                self.submit()
            }
            Action::Fold => {
                // Folding is a render-time switch over the whole history (`ui.Interactive.activity`).
                let width = self.layout.width;
                self.with_renderer(move |renderer| {
                    if renderer.log().width != width {
                        renderer.set_width(width);
                    }
                    let expanded = !renderer.expanded();
                    renderer.set_expanded(expanded);
                });
                None
            }
            Action::PrintLastCommand => {
                if let Some(output) = self.last_output.clone() {
                    let lines: Vec<String> = output.lines().map(|line| format!(" {line}")).collect();
                    self.log.push(if lines.is_empty() {
                        vec![" (no output)".to_string()]
                    } else {
                        lines
                    });
                }
                None
            }
            Action::Redraw => None,
            Action::PageUp => {
                self.scroll_page(1);
                None
            }
            Action::PageDown => {
                self.scroll_page(-1);
                None
            }
            Action::ScrollBottom => {
                self.log.bottom();
                None
            }
            Action::JumpPrevMessage => {
                self.log.scroll(10);
                None
            }
            Action::JumpNextMessage => {
                self.log.scroll(-10);
                None
            }
            Action::Suspend => None,
            Action::Flash(text) => {
                self.flash(text);
                None
            }
            // F2 with nothing answered yet: open the first pending question (`tui.InputArea._bindings`).
            Action::OpenQuestion => {
                self.open_question();
                None
            }
            // The rest belong to the answer box, which `answer_key` took them for.
            Action::CloseQuestion
            | Action::SkipQuestion
            | Action::AnswerConfirm
            | Action::AnswerPrev
            | Action::AnswerNext => None,
            // ←/→ and Tab mean the picker's lists only while a picker is open; elsewhere Tab completes.
            Action::NextList | Action::PrevList => None,
        }
    }

    // ---- submitting -------------------------------------------------------------------------------------------- //

    /// Put `text` in the input and submit it, as the pipe mode does with each line of stdin.
    pub fn submit_text(&mut self, text: &str) -> Option<i32> {
        self.input = text.to_string();
        self.cursor = self.char_len();
        self.submit()
    }

    fn submit(&mut self) -> Option<i32> {
        let text = std::mem::take(&mut self.input);
        let text = expand_pastes(&text, &self.pastes);
        self.pastes.clear();
        self.cursor = 0;
        // A selection cannot outlive the text it pointed into (X E11): a stale anchor highlighted new input.
        self.input_anchor = None;
        self.history_at = None;
        self.menu_dismissed = false;
        if text.trim().is_empty() {
            return None;
        }
        // `ui.Interactive.shell`: a non-literal line starting with `!` is the person's shell, `!!` is not shared.
        let trimmed = text.trim_start();
        if !text.starts_with(char::is_whitespace) && trimmed.starts_with('!') {
            let share = !trimmed.starts_with("!!");
            let command = trimmed.trim_start_matches('!').trim();
            if let Err(reason) = self.turn.shell(command, share) {
                let _ = self.log.push(vec![reason]);
            }
            return None;
        }
        // Consecutive duplicates are not worth a second Up (`tui.InputArea.give_back`).
        if self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        // `ProjectHistory.store_string` (`inputs.ProjectHistory.store_string`): the shared file learns this message too.
        if let Some((path, cwd)) = &self.history_file {
            crate::history::store(path, cwd, &text);
        }
        // A command runs now; anything else is a message for the model.
        let literal = text.starts_with(char::is_whitespace);
        match commands::parse_input(&text) {
            Input::Command(command) => {
                // `BUSY_OK` (`ui.Interactive.BUSY_OK`): only eleven commands run during a turn; the rest go back in the
                // input rather than being executed against a session a worker thread is using.
                if self.busy && !commands::runs_while_busy(&command.name) {
                    self.flash(format!(
                        "{} runs once the model is done; it is back in the input (esc stops the model)",
                        command.name
                    ));
                    self.input = text;
                    self.cursor = self.char_len();
                    return None;
                }
                self.interaction = self.session.interaction();
                self.command = Some(Replay { line: text, printed: 0 });
                return self.run_command();
            }
            Input::Unknown(_) if !literal => {
                // A message command (`/skill`, the person's own, `/init`, `/review`): its text is the message.
                if let Some(expanded) = self.session.expand_message(&text) {
                    return self.send_message(&text, &expanded);
                }
                // An unknown command is not a command: it prints its near miss even while the model works.
                self.interaction = self.session.interaction();
                self.command = Some(Replay { line: text, printed: 0 });
                return self.run_command();
            }
            Input::Unknown(_) => {
                self.interaction = self.session.interaction();
                self.command = Some(Replay { line: text, printed: 0 });
                return self.run_command();
            }
            Input::Message => {}
        }
        // `ui.Interactive.handle`: a skill named in the middle of the message.
        let model_text = if let Some(expanded) = self.session.expand_message(&text) {
            expanded
        } else {
            text.clone()
        };
        self.send_message(&text, &model_text)
    }

    /// Queue or start an expanded message: `display` is what the conversation shows, `model_text` what the model
    /// receives (`ui.Interactive.handle`, `model_text or text`).
    fn send_message(&mut self, display: &str, model_text: &str) -> Option<i32> {
        if self.busy {
            // Queued, sent when the running turn ends (upstream's `queued`).
            self.queued.push_back(model_text.to_string());
            let _ = display;
            self.flash("Message queued for when the model is done");
            return None;
        }
        self.start_turn_with(display, model_text);
        None
    }

    /// Run the command line in [`App::command`], stopping whenever it needs an answer.
    ///
    /// A command is re-run from the start after each answer because its picker is a blocking call upstream. Only the
    /// lines printed before the question are already on screen, so the re-run skips them (`Replay::printed`).
    fn run_command(&mut self) -> Option<i32> {
        if let Some(interaction) = self.interaction.as_ref() {
            interaction.reset_replay();
        }
        loop {
            let replay = self.command.clone()?;
            let outcome = commands::run_line(&replay.line, self.session.as_mut());
            let Some(outcome) = outcome else {
                self.command = None;
                return None;
            };
            let already = replay.printed.min(outcome.lines.len());
            let fresh: Vec<String> = outcome.lines[already..].to_vec();
            if !fresh.is_empty() {
                self.log.push(fresh);
            }
            if let Some(prefill) = outcome.prefill {
                self.input = prefill;
                self.cursor = self.char_len();
            }
            if outcome.pending {
                let question = self
                    .interaction
                    .as_ref()
                    .and_then(|interaction| interaction.take_question());
                match question {
                    Some(question) => {
                        if let Some(replay) = self.command.as_mut() {
                            replay.printed = outcome.lines.len();
                        }
                        self.ask(question);
                        return None;
                    }
                    // A pipe has no keyboard to ask with: the question is cancelled so the command can finish its
                    // report (`ui.py`'s pickers have the same dead end without a prompt).
                    None => {
                        if let Some(interaction) = self.interaction.as_ref() {
                            interaction.answer(Answer::Cancelled);
                        }
                        continue;
                    }
                }
            }
            // `/new`, `/resume` and `/fork` hand back a cleared screen: the old conversation belongs to the old
            // session (`start_over`, `ui.Interactive.start_over`).
            if let Some(reset) = self.session.take_screen_reset() {
                self.reset_and_replay(&reset);
            }
            self.command = None;
            return if outcome.quit { Some(0) } else { None };
        }
    }

    /// Open a modal question (`tui.select` / `tui.secret`); the keys go to it until it is answered.
    fn ask(&mut self, question: Question) {
        let initial = match &question {
            Question::Select { choices, initial, .. } => (*initial).min(choices.len().saturating_sub(1)),
            Question::Secret { .. } => 0,
            Question::Text { .. } => 0,
        };
        let filter = match &question {
            Question::Text { initial, .. } => initial.clone(),
            _ => String::new(),
        };
        // `state["tab"] = tab if tabs else 0`: the list in view when the rows are several lists.
        let (tab, lists) = match &question {
            Question::Select { tabs: Some(tabs), .. } => (tabs.start.min(tabs.names.len() - 1), tabs.names.len()),
            _ => (0, 0),
        };
        self.asking = Some(Asking {
            question,
            selected: initial,
            filter,
            tab,
            left: vec![None; lists],
        });
    }

    /// Whether a modal question is open; the driver draws it and sends keys to [`App::key`] as usual.
    pub fn asking(&self) -> Option<&Asking> {
        self.asking.as_ref()
    }

    /// The row indices still listed after the typed filter (`tui.select`'s `shown`).
    ///
    /// With tabs the rows of the list in view are shown while nothing is typed, and a query searches every list at
    /// once — on the label, the detail, and the name of the list the row is in.
    pub fn question_matches(&self) -> Vec<usize> {
        let Some(asking) = self.asking.as_ref() else {
            return Vec::new();
        };
        let Question::Select {
            choices,
            filterable,
            tabs,
            ..
        } = &asking.question
        else {
            return Vec::new();
        };
        let needle = asking.filter.to_lowercase();
        let searching = !needle.trim().is_empty();
        choices
            .iter()
            .enumerate()
            .filter(|(index, choice)| {
                if !*filterable {
                    return true;
                }
                if !searching {
                    // `if tabs and not q: found = [i for i in range(len(rows)) if here(i)]`
                    return tabs
                        .as_ref()
                        .is_none_or(|tabs| tabs.of.get(*index) == Some(&asking.tab));
                }
                if choice.label.to_lowercase().contains(&needle) || choice.detail.to_lowercase().contains(&needle) {
                    return true;
                }
                // `q in tabs[tab_of[i]].lower()`: a query names a list, and every model of it is found.
                tabs.as_ref().is_some_and(|tabs| {
                    tabs.of
                        .get(*index)
                        .and_then(|at| tabs.names.get(*at))
                        .is_some_and(|name| name.to_lowercase().contains(&needle))
                })
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Move to another of the picker's lists (`tui.select`'s `turn`): Left/Right or Tab.
    ///
    /// Each list remembers where it was left, the query is dropped (it was a search of every list, and this is one of
    /// them), and the row goes back to where that list was.
    fn question_turn(&mut self, step: isize) {
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        let lists = match &asking.question {
            Question::Select { tabs: Some(tabs), .. } => tabs.names.len(),
            _ => 0,
        };
        if lists == 0 {
            return;
        }
        if asking.filter.is_empty() {
            if let Some(slot) = asking.left.get_mut(asking.tab) {
                *slot = Some(asking.selected);
            }
        }
        asking.filter.clear();
        asking.tab = ((asking.tab as isize + step).rem_euclid(lists as isize)) as usize;
        let remembered = asking.left.get(asking.tab).copied().flatten();
        let first = self.question_matches().first().copied().unwrap_or(0);
        if let Some(asking) = self.asking.as_mut() {
            asking.selected = remembered.unwrap_or(first);
        }
        self.question_clamp();
    }

    /// Keep the selected row inside the list in view: `state["at"]` may point at a row of another list after a
    /// search of all of them was dropped (`tui.select`'s `backspace`).
    fn question_clamp(&mut self) {
        let matches = self.question_matches();
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        if !matches.is_empty() && asking.selected >= matches.len() {
            asking.selected = matches.len() - 1;
        }
    }

    // ---- the model's own questions (`request_user_input`, `questions.py`) --------------------------------------- //

    /// Hand the interface the box the runtime asks its questions through
    /// (`ui.Interactive.question_boxes[session_dir]`, `Agent.user_input`). Without one the interface still shows the
    /// question, and answering it has nothing to hand the answer to.
    pub fn attach_questions(&mut self, questions: Arc<freehand_agent::questions::Questions>) {
        self.questions = Some(questions);
    }

    /// `tui.InputArea._pending_questions`: the open requests, the ones that do not block the model first.
    pub fn pending_questions(&self) -> Vec<Value> {
        self.questions
            .as_ref()
            .map(|questions| questions.snapshot())
            .unwrap_or_default()
    }

    /// `tui.InputArea._question_text`: the line above the input area while a question waits, and the options and keys
    /// of the one being answered.
    ///
    /// Without an answer box open it shows the first request and says how to open one; with it open, the question of
    /// `answers.len()`, its options (the typed one marked) and the keys that end it.
    pub fn question_prompt(&self) -> Vec<String> {
        let pending = self.pending_questions();
        if pending.is_empty() {
            return Vec::new();
        }
        let answering = self.answering.as_ref();
        let request = match answering {
            Some(answering) => &answering.request,
            None => &pending[0],
        };
        let index = answering.map_or(0, |answering| answering.answers.len());
        let questions = request
            .get("questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(question) = questions.get(index) else {
            return Vec::new();
        };
        let number = if questions.len() > 1 {
            format!(" {}/{}", index + 1, questions.len())
        } else {
            String::new()
        };
        let heading = if request.get("wait").and_then(Value::as_bool).unwrap_or(false) {
            "Waiting for your answer"
        } else {
            "Question for you"
        };
        let title = question.get("title").and_then(Value::as_str).unwrap_or("");
        let mut out = vec![format!(" ◆ {heading}{number}  {title}")];
        let Some(answering) = answering else {
            out.push("   F2 to answer".to_string());
            return out;
        };
        let options: Vec<String> = question
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(|option| option.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        for option in &options {
            let active = &answering.text == option;
            out.push(format!("   {} {option}", if active { "●" } else { "○" }));
        }
        let hint = if options.is_empty() {
            "Type your answer"
        } else {
            "↑↓ select or type"
        };
        out.push(format!("   {hint} · Enter confirm · F3 skip request · Esc back"));
        out
    }

    /// F2: open the first pending request's answer box (`tui.InputArea._bindings`, filter=typing).
    fn open_question(&mut self) {
        let Some(request) = self.pending_questions().into_iter().next() else {
            return;
        };
        self.answering = Some(Answering {
            request,
            answers: Vec::new(),
            text: String::new(),
        });
    }

    /// `tui.InputArea._close_question`: back to the message input.
    fn close_question(&mut self) {
        self.answering = None;
    }

    /// ↑ / ↓ in the answer box: the option before or after the one typed, wrapping round (`tui.InputArea._bindings`).
    fn answer_option(&mut self, step: isize) {
        let Some(answering) = self.answering.as_mut() else {
            return;
        };
        let options: Vec<String> = answering
            .request
            .get("questions")
            .and_then(Value::as_array)
            .and_then(|questions| questions.get(answering.answers.len()))
            .and_then(|question| question.get("options"))
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(|option| option.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if options.is_empty() {
            return;
        }
        // Nothing typed yet: ↓ starts at the first option, ↑ at the last (`pos = -1 if step == 1 else 0`).
        let pos = match options.iter().position(|option| *option == answering.text) {
            Some(at) => at as isize,
            None if step == 1 => -1,
            None => 0,
        };
        let next = (pos + step).rem_euclid(options.len() as isize) as usize;
        answering.text = options[next].clone();
    }

    /// Enter (take this answer) or F3 (skip the whole request) in the answer box (`tui.InputArea._bindings`).
    ///
    /// A request with several questions keeps the box open, showing the next one, until every question has an
    /// answer. The answers then go back through the box, which sends them as a message or hands them to the call
    /// that is waiting.
    fn confirm_answer(&mut self, skip: bool) {
        let Some(answering) = self.answering.as_mut() else {
            return;
        };
        if !skip {
            let text = answering.text.trim().to_string();
            if text.is_empty() {
                return;
            }
            answering.answers.push(text);
            answering.text.clear();
            let count = answering
                .request
                .get("questions")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if answering.answers.len() < count {
                return;
            }
        }
        let id = answering
            .request
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let answers = answering.answers.clone();
        let outcome = match self.questions.as_ref() {
            Some(questions) => questions.answer(&id, if skip { None } else { Some(&answers) }),
            None => Ok(()),
        };
        if let Err(reason) = outcome {
            // `Questions.answer` raises when the request went away or an answer was empty: it is said, not fatal.
            self.flash(reason);
        }
        self.close_question();
    }

    /// The message typed into the answer box (`tui.InputArea.answer.insert_text`).
    fn answer_insert(&mut self, text: &str) {
        if let Some(answering) = self.answering.as_mut() {
            answering.text.push_str(text);
        }
    }

    /// Keys while the answer box is open. `Some` when the action belonged to the box, `None` for the keys upstream
    /// leaves ungated (Ctrl-O, Ctrl-L, PgUp/PgDn, a redraw), which the message loop still answers.
    fn answer_key(&mut self, action: &Action) -> Option<Option<i32>> {
        match action {
            Action::Insert(text) => {
                self.answer_insert(text);
                Some(None)
            }
            // A bracketed paste into the answer box loses its line breaks, as upstream's does (`data.replace("\n", " ")`).
            Action::Paste(text) => {
                self.answer_insert(&text.replace('\n', " "));
                Some(None)
            }
            Action::Backspace => {
                if let Some(answering) = self.answering.as_mut() {
                    answering.text.pop();
                }
                Some(None)
            }
            // The answer is one line and the cursor is at its end: Delete, ←/→ and Home/End do nothing.
            Action::Delete | Action::MoveLeft | Action::MoveRight | Action::MoveHome | Action::MoveEnd => Some(None),
            Action::AnswerConfirm => {
                self.confirm_answer(false);
                Some(None)
            }
            Action::SkipQuestion => {
                self.confirm_answer(true);
                Some(None)
            }
            Action::AnswerPrev => {
                self.answer_option(-1);
                Some(None)
            }
            Action::AnswerNext => {
                self.answer_option(1);
                Some(None)
            }
            Action::CloseQuestion | Action::OpenQuestion => {
                self.close_question();
                Some(None)
            }
            _ => None,
        }
    }

    /// Hand the answer to a question programmatically, as a test or a non-terminal driver does.
    ///
    /// Returns whether a question was open; the command then runs on with the answer queued.
    pub fn answer(&mut self, answer: Answer) -> bool {
        if self.asking.take().is_none() {
            return false;
        }
        if let Some(interaction) = self.interaction.as_ref() {
            interaction.answer(answer);
        }
        self.run_command();
        true
    }

    /// Keys while a modal question is open: up/down move, Enter picks, Esc cancels, typing filters (`tui.select.move`).
    fn question_key(&mut self, action: Action) -> Option<i32> {
        match action {
            Action::Insert(text) | Action::Paste(text) => self.question_type(&text),
            Action::Backspace => {
                if let Some(asking) = self.asking.as_mut() {
                    asking.filter.pop();
                    asking.selected = 0;
                }
                // Back in one list after a search of every one of them: the row goes back to where that list was
                // left (`if idx and state["at"] not in idx: state["at"] = left.get(state["tab"], idx[0])`).
                let empty = self.asking.as_ref().is_some_and(|asking| asking.filter.is_empty());
                let remembered = self
                    .asking
                    .as_ref()
                    .and_then(|asking| asking.left.get(asking.tab).copied().flatten());
                if empty {
                    if let (Some(at), Some(asking)) = (remembered, self.asking.as_mut()) {
                        asking.selected = at;
                    }
                }
                self.question_clamp();
            }
            Action::HistoryPrev | Action::MenuPrev | Action::PageUp | Action::HelpPrev => {
                self.question_move(-1, 1);
            }
            Action::HistoryNext | Action::MenuNext | Action::PageDown | Action::HelpNext => {
                self.question_move(1, 1);
            }
            // ←/→ and Tab walk the picker's lists (`tui.select`'s own bindings), when it has more than one.
            Action::NextList => self.question_turn(1),
            Action::PrevList => self.question_turn(-1),
            Action::Submit | Action::MenuCompleteAndSubmit => self.question_choose(),
            // Esc, Ctrl-C and Ctrl-D give the question up (`tui.select.offered`, `tui.select`).
            Action::ArmEsc { .. }
            | Action::Interrupt
            | Action::ArmCtrlC
            | Action::ArmCtrlD
            | Action::Quit
            | Action::CloseMenu
            | Action::CloseHelp => {
                self.answer(Answer::Cancelled);
            }
            _ => {}
        }
        None
    }

    fn question_type(&mut self, text: &str) {
        let Some(asking) = self.asking.as_mut() else { return };
        match &asking.question {
            Question::Secret { .. } => {
                // A key's whitespace is dropped, as `tui.secret` does.
                asking
                    .filter
                    .push_str(&text.chars().filter(|ch| !ch.is_whitespace()).collect::<String>());
            }
            Question::Text { .. } => asking.filter.push_str(text),
            Question::Select { filterable: false, .. } => {}
            Question::Select { .. } => {
                asking.filter.push_str(text);
                asking.selected = 0;
            }
        }
    }

    fn question_move(&mut self, direction: isize, step: usize) {
        let matches = self.question_matches().len();
        let Some(asking) = self.asking.as_mut() else { return };
        if matches == 0 {
            return;
        }
        let delta = direction * step as isize;
        asking.selected = (asking.selected as isize + delta).clamp(0, matches as isize - 1) as usize;
    }

    fn question_choose(&mut self) {
        let answer = {
            let Some(asking) = self.asking.as_ref() else { return };
            match &asking.question {
                Question::Secret { .. } | Question::Text { .. } => Answer::Text(asking.filter.clone()),
                Question::Select { .. } => {
                    let matches = self.question_matches();
                    let Some(index) = matches.get(asking.selected.min(matches.len().saturating_sub(1))) else {
                        return;
                    };
                    Answer::Picked(*index)
                }
            }
        };
        self.answer(answer);
    }

    /// Show the message, start the turn, and take whatever events are already there.
    fn start_turn(&mut self, text: &str) {
        self.start_turn_with(text, text);
    }

    /// As [`App::start_turn`], with the text the model receives separate from what the conversation shows.
    fn start_turn_with(&mut self, display: &str, model_text: &str) {
        let budget = self.session.image_max_bytes();
        let mut images: Vec<Image> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        // `ui.Interactive.compose`: the referenced pasted images in the order their tokens appear, each prepared for
        // this session's budget and capped at `attachments.IMAGES_MAX`.
        let mut referenced: Vec<usize> = Vec::new();
        for captures in image_token_re().captures_iter(model_text) {
            if let Some(number) = captures.get(1).and_then(|m| m.as_str().parse::<usize>().ok()) {
                if !referenced.contains(&number) {
                    referenced.push(number);
                }
            }
        }
        for number in referenced {
            let token = format!("[Image #{number}]");
            let Some(stored) = self.images.iter().find(|image| image.token == token).cloned() else {
                continue;
            };
            if images.len() >= freehand_core::attachments::IMAGES_MAX {
                problems.push(format!(
                    "Only {} images can be attached per message.",
                    freehand_core::attachments::IMAGES_MAX
                ));
                break;
            }
            let bytes = if stored.bytes.is_empty() {
                stored.bytes.clone()
            } else {
                match freehand_core::attachments::prepare(&stored.bytes, budget) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        let label = if stored.label.is_empty() { &token } else { &stored.label };
                        problems.push(format!("{label} was not attached ({error})"));
                        continue;
                    }
                }
            };
            images.push(Image {
                token,
                bytes,
                label: stored.label,
            });
        }
        // `ui.Interactive.start_turn`: a path typed or dragged into the message is an attachment too, with the
        // runtime's own size and format checks. A file that cannot be attached is said out loud, never silently
        // dropped.
        if let Some(cwd) = self.session.files_root() {
            let remaining = freehand_core::attachments::IMAGES_MAX.saturating_sub(images.len());
            let (found, notes) = crate::files::find_images(model_text, &cwd, budget, remaining);
            for image in found {
                let label = image
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                images.push(Image {
                    token: String::new(),
                    bytes: image.data,
                    label,
                });
            }
            problems.extend(notes);
        }
        for problem in &problems {
            self.notice(problem);
        }
        let count = images.len();
        let event = if count == 0 {
            json!({"type": "user", "text": display})
        } else {
            json!({"type": "user", "text": display, "attachments": [format!("{count} image{}", if count == 1 { "" } else { "s" })]})
        };
        self.render_event(&event);
        self.busy = true;
        self.busy_since = Some(Instant::now());
        self.saw_output = false;
        match self.turn.start_images(model_text, &images) {
            Ok(()) => {
                self.running = Some(self.push_running());
                self.pump();
            }
            Err(reason) => {
                self.busy = false;
                self.busy_since = None;
                self.notice(&format!("Could not start the turn: {reason}"));
            }
        }
    }

    fn interrupt(&mut self) {
        if !self.busy {
            return;
        }
        // Upstream cancels the agent first and then finishes the turn, so the runtime has stopped before the screen
        // says it did (`ui.Interactive.send.stopped`).
        self.turn.interrupt();
        // A question the turn was blocked on is given up with it (`questions.Questions.clear`).
        if let Some(questions) = self.questions.as_ref() {
            questions.clear();
        }
        self.answering = None;
        self.finish_turn(&json!({"type": "interrupt"}));
    }

    // ---- the turn ---------------------------------------------------------------------------------------------- //

    /// Reduce every event the turn has ready. The terminal driver calls this once per loop tick; a test calls it
    /// after pushing events into a scripted [`Turn`].
    /// Reduce every event the turn has ready and every update from a background sign-in (F32). Returns whether
    /// anything changed so the terminal driver knows to redraw.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        let status_line = self.session.status_line_text();
        if status_line != self.status_line {
            self.status_line = status_line;
            changed = true;
        }
        while let Some(update) = self.session.poll_login() {
            match update {
                LoginUpdate::Lines(lines) => {
                    if !lines.is_empty() {
                        self.log.push(lines);
                        changed = true;
                    }
                }
                LoginUpdate::Done(result) => {
                    let outcome = commands::login_finished(self.session.as_mut(), result);
                    if !outcome.lines.is_empty() {
                        self.log.push(outcome.lines);
                    }
                    if let Some(prefill) = outcome.prefill {
                        self.input = prefill;
                        self.cursor = self.char_len();
                    }
                    changed = true;
                }
            }
        }
        // Guard against a turn that keeps producing events without ever ending.
        for _ in 0..100_000 {
            if !self.busy && self.queued.is_empty() {
                return changed;
            }
            let Some(event) = self.turn.next_event() else {
                return changed;
            };
            self.apply_event(&event);
            changed = true;
        }
        changed
    }

    /// `ui.Interactive.context_edited`：把 `transcript_edit` 事件变为上下文压缩动画（IT-7，2026-12-24）。
    /// 差值 ≤0.005、无窗口/无令牌估计或 `viewed` 为真时不播放（与上游一致）。
    fn apply_transcript_edit(&mut self, event: &Value) {
        if event.get("viewed").is_some_and(|viewed| match viewed {
            Value::Bool(flag) => *flag,
            Value::Array(items) => !items.is_empty(),
            _ => false,
        }) {
            return;
        }
        let status = self.session.status();
        let Some(window) = status.context_window.filter(|window| *window > 0) else {
            return;
        };
        let before = status.context_used as f64 / window as f64;
        let Some(tokens_after) = event.get("tokens_after_est").and_then(Value::as_f64) else {
            return;
        };
        let after = (tokens_after / window as f64).min(1.0);
        if (after - before).abs() <= 0.005 {
            return;
        }
        let by_model = event.get("when").and_then(Value::as_str).unwrap_or("") != "between turns";
        let note = edit_note(event);
        let slam = if by_model {
            Slam::new(before, after, note)
        } else {
            Slam::by_user(before, after, note)
        };
        self.slam = Some(ActiveSlam {
            slam,
            started: Instant::now(),
        });
    }

    /// 是否有动画正在播放（TUI 主循环据此提高重绘频率，IT-7）。
    pub fn animating(&self) -> bool {
        self.slam.is_some()
    }

    fn apply_event(&mut self, event: &Value) {
        let kind = EventKind::from_str(event_kind(event));
        match kind {
            Some(EventKind::TurnEnd) | Some(EventKind::Interrupt) => self.finish_turn(event),
            Some(EventKind::TranscriptEdit) => self.apply_transcript_edit(event),
            _ => {
                // Keep the placeholder newest: take it away, let the event print, put it back.
                if let Some(id) = self.running.take() {
                    self.remove_if_last(id);
                }
                // Streaming events can flush a whole block when the turn closes, so they count as output even when
                // this event itself drew nothing.
                if matches!(
                    kind,
                    Some(EventKind::Text) | Some(EventKind::Reasoning) | Some(EventKind::Stream)
                ) {
                    self.saw_output = true;
                }
                let before = self.log.blocks.len();
                if kind == Some(EventKind::ToolEnd) {
                    self.last_output = event.get("result").map(|value| match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    });
                }
                self.render_event(event);
                if self.log.blocks.len() > before {
                    self.saw_output = true;
                }
                self.running = Some(self.push_running());
            }
        }
    }

    /// The end of a turn: no `Running …` is left beside the finished output.
    ///
    /// Two shapes (`A-M5-03`). When nothing was printed after the placeholder, its row is rewritten with the
    /// renderer's close line — that is the plain `redraw_from` case. When output already stands after it, the
    /// placeholder is taken off and the close line appends where it belongs, so the receipt stays last.
    fn finish_turn(&mut self, event: &Value) {
        let running = self.running.take();
        self.busy = false;
        self.busy_since = None;
        match running {
            Some(id) if self.log.blocks.last().map(|block| block.id) == Some(id) && !self.saw_output => {
                let close = self.render_event(event);
                // Everything the renderer added lands after the placeholder (a spacer, the close line): take it all
                // off and put the close line on the placeholder's own row.
                if let Some(index) = self.log.index_of(id) {
                    if let Some(after) = self.log.blocks.get(index + 1).map(|block| block.id) {
                        self.log.drop_from(after);
                    }
                }
                if close.is_empty() {
                    self.remove_if_last(id);
                } else {
                    self.log.redraw_from(id, close);
                }
            }
            Some(id) => {
                self.remove_if_last(id);
                self.render_event(event);
            }
            None => {
                self.render_event(event);
            }
        }
        self.saw_output = false;
        let next = self.queued.pop_front();
        if let Some(text) = next {
            self.start_turn(&text);
        }
    }

    fn push_running(&mut self) -> u64 {
        self.log.push_deferred(|width| vec![fit(RUNNING, width)])
    }

    fn remove_if_last(&mut self, id: u64) {
        if self.log.blocks.last().map(|block| block.id) == Some(id) {
            self.log.drop_from(id);
        }
    }

    /// Render one event with the log swapped into the renderer (the only thread that renders is this one).
    fn render_event(&mut self, event: &Value) -> Vec<String> {
        // `ui.Renderer.retry`: a retry replaces the footer hint with the service's own reason; the next model call,
        // stream event or tool clears it.
        match EventKind::from_str(event.get("type").and_then(Value::as_str).unwrap_or("")) {
            Some(EventKind::Retry) => {
                let reason = event
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("retrying")
                    .to_string();
                let wait = event.get("wait_s").and_then(Value::as_f64).unwrap_or(0.0);
                self.retry = Some((reason, Instant::now() + Duration::from_secs_f64(wait.max(0.0))));
            }
            Some(EventKind::TransportFallback) => {
                self.flash("Falling back from WebSockets to HTTPS transport.");
                self.retry = None;
            }
            Some(EventKind::ModelCall) | Some(EventKind::Stream) | Some(EventKind::ToolStart) => self.retry = None,
            _ => {}
        }
        *self.renderer.log_mut() = std::mem::take(&mut self.log);
        let changed = self.renderer.event(event);
        self.log = std::mem::take(self.renderer.log_mut());
        changed
    }

    fn with_renderer<R>(&mut self, f: impl FnOnce(&mut Renderer) -> R) -> R {
        *self.renderer.log_mut() = std::mem::take(&mut self.log);
        let result = f(&mut self.renderer);
        self.log = std::mem::take(self.renderer.log_mut());
        result
    }

    // ---- the frame --------------------------------------------------------------------------------------------- //

    // ---- mouse selection (`tui.ScreenLog.to_mark`) --------------------------------------------------------------------- //

    /// The lines a frame draws, top to bottom: log viewport, typed rows, menu, help, footer.
    ///
    /// A press on the frame: starts a drag, or — within 0.4 s on the same cell — takes the word under it
    /// (`tui.py:press`'s double-click branch).
    pub fn mouse_press(&mut self, row: usize, col: usize) -> Option<String> {
        let pos = crate::selection::Pos { row, col };
        let double = self
            .last_press
            .take()
            .filter(|(at, last)| at.elapsed() < std::time::Duration::from_millis(400) && *last == pos);
        self.last_press = Some((std::time::Instant::now(), pos));
        let line = self.frame().get(row).cloned().unwrap_or_default();
        let mut selection = self.selection.unwrap_or_default();
        if double.is_some() {
            selection.select_word(pos, &line);
        } else {
            selection.press(pos);
        }
        self.selection = Some(selection);
        None
    }

    /// A wheel report: three lines per notch, as `tui.ScreenLog.scroll` (`log.scroll(3)` / `log.scroll(-3)`).
    pub fn mouse_wheel(&mut self, up: bool) {
        self.log.scroll(if up { 3 } else { -3 });
    }

    /// A drag with the button held. At the top or bottom row the log scrolls under the drag (`tui.ScreenLog.bottom`).
    pub fn mouse_drag(&mut self, row: usize, col: usize) {
        let height = self.log.height.max(1);
        let max_offset = self.log.lines.len().saturating_sub(height);
        let mut row = row;
        if row == 0 && self.log.offset < max_offset {
            self.log.scroll(1);
            if let Some(selection) = self.selection.as_mut() {
                selection.shift_rows(1);
            }
        } else if row + 1 >= height && self.log.offset > 0 {
            self.log.scroll(-1);
            if let Some(selection) = self.selection.as_mut() {
                selection.shift_rows(-1);
            }
            row = height.saturating_sub(1);
        }
        if let Some(selection) = self.selection.as_mut() {
            selection.drag(crate::selection::Pos { row, col });
        }
    }

    /// The button came up: the text the selection covers, ready for the clipboard (`tui.py:copy`).
    pub fn mouse_release(&mut self, row: usize, col: usize) -> Option<String> {
        let selection = self.selection.as_mut()?;
        selection.drag(crate::selection::Pos { row, col });
        selection.release()?;
        let frame = self.frame();
        // `frame()` just refreshed the viewport; `top` and `height` align `wraps` with the frame's log rows.
        let mut wraps = vec![None; frame.len()];
        let top = self.log.top;
        let available = self.log.wraps.len().saturating_sub(top);
        let count = self.log.height.min(available).min(wraps.len());
        if count > 0 {
            wraps[..count].copy_from_slice(&self.log.wraps[top..top + count]);
        }
        let text = crate::selection::extract_with_wraps(&frame, &self.selection?, &wraps);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// A click that selected nothing clears the highlight (`tui.py:press` resets `sel` on every press).
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some_and(|selection| selection.ordered().is_some())
    }

    pub fn frame(&mut self) -> Vec<String> {
        // A width that changed without `resize` still has to re-wrap before the viewport is taken.
        let width = self.layout.width;
        if self.log.width != width {
            self.with_renderer(move |renderer| renderer.set_width(width));
        }
        // A picker takes the input area's place while it is open (`tui.InputArea._bindings`: L5..L9 are replaced).
        let asking = self.asking.is_some();
        let menu = if !asking && self.menu_visible() {
            self.layout.menu_rows(&self.visible_menu(), self.menu_selected)
        } else {
            Vec::new()
        };
        let help = if !asking && self.help_open {
            self.layout.help_at(self.busy, self.help_page).lines
        } else {
            Vec::new()
        };
        let question = self.question_lines();
        // The pending `request_user_input` question sits above the input area (`_question_text`'s window). A picker
        // takes the whole area's place, so nothing of it is drawn while one is open.
        let prompt = if asking { Vec::new() } else { self.question_prompt() };
        let answering = self.answering.is_some();
        let mut typed = Vec::new();
        let mut input_cursor_at: Option<(usize, usize)> = None;
        self.input_cursor = None;
        if answering {
            // `ConditionalContainer(answer, filter=answering)`: the answer box takes the input's row while it is open.
            let text = self
                .answering
                .as_ref()
                .map(|answering| answering.text.clone())
                .unwrap_or_default();
            let cursor_col = 3 + crate::log::cells(&text);
            typed.push(format!(" › {text}"));
            input_cursor_at = Some((0, cursor_col.min(width.saturating_sub(1))));
        } else if !asking && input::accepts_keys(self.mode) {
            let selection = self
                .input_anchor
                .map(|anchor| (anchor.min(self.cursor), anchor.max(self.cursor)));
            // Wrap by display cells (wide CJK/emoji count as two), keep a bounded input viewport, and scroll it so
            // the caret is always on screen. The old code emitted one unbounded row per logical line and `fit_cells`
            // cut everything past the terminal width, so the tail of a long message was invisible while editing.
            const MARK_WIDTH: usize = 3; // " › " / "   "
            let available = width.saturating_sub(MARK_WIDTH).max(1);
            let rows = wrap_input_rows(&self.input, available);
            let cursor = self.cursor.min(self.char_len());
            let cursor_row = rows
                .iter()
                .enumerate()
                .find(|(index, (_, end, _))| {
                    cursor < *end || (cursor == *end && rows.get(index + 1).is_none_or(|(_, start, _)| *start != *end))
                })
                .map(|(index, _)| index)
                .unwrap_or(rows.len().saturating_sub(1));
            let max_rows = self.layout.height.saturating_sub(1).clamp(1, 8);
            let visible_count = rows.len().min(max_rows).max(1);
            let max_scroll = rows.len().saturating_sub(visible_count);
            if cursor_row < self.input_scroll {
                self.input_scroll = cursor_row;
            } else if cursor_row >= self.input_scroll + visible_count {
                self.input_scroll = cursor_row + 1 - visible_count;
            }
            self.input_scroll = self.input_scroll.min(max_scroll);
            let top = self.input_scroll.min(max_scroll);
            for (index, (text, start, _)) in rows.iter().enumerate().skip(top).take(visible_count) {
                let mark = if index == 0 { " › " } else { "   " };
                typed.push(format!("{mark}{}", input_selection(text, *start, selection)));
            }
            let cursor_text: String = self
                .input
                .chars()
                .skip(rows[cursor_row].1)
                .take(cursor.saturating_sub(rows[cursor_row].1))
                .collect();
            let cursor_col = MARK_WIDTH + cursor_text.chars().map(crate::log::cell_width).sum::<usize>();
            input_cursor_at = Some((cursor_row.saturating_sub(top), cursor_col.min(width.saturating_sub(1))));
        } else {
            self.input_scroll = 0;
        }
        if !asking && !answering && input::accepts_keys(self.mode) && self.input.is_empty() {
            // `tui.InputArea._layout.placeholder`: the empty input says what /, @ and ! do.
            typed.clear();
            typed.push(" › Ask anything · / commands · @ files".to_string());
        }
        let status = if !asking && !self.menu_visible() && !self.help_open {
            self.status_row()
        } else {
            Vec::new()
        };
        let mut footer_state = self.footer_state();
        let mut stage_lines: Vec<String> = Vec::new();
        let mut stage_done: Option<String> = None;
        if let Some(active) = self.slam.as_ref() {
            let clock = active.started.elapsed().as_secs_f64() * SLAM_FPS;
            if active.slam.done(clock) {
                stage_done = Some(active.slam.line());
            } else {
                let origin = self.layout.footer_origin(&footer_state);
                stage_lines = self.layout.stage(&active.slam, clock, origin, footer_state.kind);
            }
        }
        if let Some(line) = stage_done {
            // 舞台关闭：结果行推入 scrollback（上游 `release(("transcript_edit", data))`），下一帧起不再占位。
            self.slam = None;
            let _ = self.log.push(vec![line]);
        }
        footer_state.staging = !stage_lines.is_empty();
        let chrome = 1
            + stage_lines.len()
            + menu.len()
            + help.len()
            + prompt.len()
            + typed.len()
            + question.len()
            + status.len();
        let log_height = self.layout.height.saturating_sub(chrome);
        let view = self.log.view(log_height);
        let mut lines = self.painted_lines(view);
        if let Some((typed_row, col)) = input_cursor_at {
            // The input is drawn after the log, menu, help panel and before modal questions/footer.
            let row = lines.len() + menu.len() + help.len() + stage_lines.len() + prompt.len() + typed_row;
            if row < self.layout.height {
                self.input_cursor = Some((row, col));
            }
        }
        if let Some((first, last)) = self.selection.and_then(|selection| selection.ordered()) {
            // A selection can outlive the lines it was made on: resizing to one row empties the viewport without
            // clearing the selection, and `0..=0` would then index `lines[0]` of an empty frame.
            if let Some(last_row) = lines.len().checked_sub(1) {
                let end = last.row.min(last_row);
                for (row, line) in lines.iter_mut().enumerate().take(end + 1).skip(first.row) {
                    let from = if row == first.row { first.col } else { 0 };
                    let to = if row == last.row { last.col } else { usize::MAX };
                    *line = crate::selection::highlight(line, from, to);
                }
            }
        }
        lines.extend(menu);
        lines.extend(help);
        lines.extend(stage_lines);
        lines.extend(prompt);
        lines.extend(self.painted_lines(typed));
        lines.extend(question);
        lines.extend(status);
        lines.push(self.layout.footer(&footer_state));
        lines
    }

    /// The user's status-line command output, one row above the footer (`tui.InputArea._status_row`).
    fn status_row(&self) -> Vec<String> {
        match self.session.status_line_text() {
            Some(line) if !line.is_empty() => {
                let clipped = status_line_row(&line, self.layout.width);
                if clipped.is_empty() {
                    Vec::new()
                } else {
                    vec![clipped]
                }
            }
            _ => Vec::new(),
        }
    }

    /// 构造 footer 的状态（`tui.InputArea._help`）；`staging` 在 slam 活动时让上下文条位置留空。
    fn footer_state(&self) -> FooterState {
        let status = self.session.status();
        let model = if status.model.is_empty() {
            "freehand".to_string()
        } else {
            status.model.clone()
        };
        let mut state = FooterState::new(model, self.session.effort());
        state.hint = if self.answering.is_some() {
            // `tui.InputArea._hints`: an answer box says what Enter does, before anything else it could say.
            Hint::answering()
        } else if self.busy {
            Hint::busy()
        } else if self.finding.is_active() {
            Hint::finding(false, 0, 0)
        } else {
            Hint::default()
        };
        state.flash = self.current_flash();
        if let Some((reason, until)) = &self.retry {
            let left = until.saturating_duration_since(Instant::now()).as_secs_f64();
            state.flash = Some(if left > 0.0 {
                format!("Retrying in {}s · {reason}", left.ceil() as u64)
            } else {
                "Retrying now".to_string()
            });
        } else if self.busy && self.busy_since.is_some_and(|at| at.elapsed() > Duration::from_secs(30)) {
            // `ui.cost_text`: half a minute without a byte says what the screen is waiting for.
            state.flash = Some("Waiting for the service to answer".to_string());
        }
        state.level = status
            .context_window
            .filter(|window| *window > 0)
            .map(|window| status.context_used as f64 / window as f64);
        state.tail = status.cost;
        state.staging = self.slam.is_some();
        state
    }

    // ---- editing helpers ---------------------------------------------------------------------------------------- //

    fn char_len(&self) -> usize {
        self.input.chars().count()
    }

    /// The byte offset of character `at`, clamped to the end.
    fn byte_at(&self, at: usize) -> usize {
        self.input
            .char_indices()
            .nth(at)
            .map_or(self.input.len(), |(index, _)| index)
    }

    fn selected_input(&self) -> Option<String> {
        let anchor = self.input_anchor?;
        if anchor == self.cursor {
            return None;
        }
        let mut start = anchor.min(self.cursor);
        let mut end = anchor.max(self.cursor);
        let chars: Vec<char> = self.input.chars().collect();
        // A selection that touches a paste/image token copies the token whole (`test_tui_audit.py`).
        for marker in ["[Pasted text #", "[Image #"] {
            let mut at = 0usize;
            while let Some(found) = chars[at..].iter().position(|ch| *ch == '[') {
                let open = at + found;
                let Some(close) = chars[open..].iter().position(|ch| *ch == ']').map(|n| open + n + 1) else {
                    break;
                };
                let token: String = chars[open..close].iter().collect();
                if token.starts_with(marker) && open < end && close > start {
                    start = start.min(open);
                    end = end.max(close);
                }
                at = close;
            }
        }
        Some(chars[start..end.min(chars.len())].iter().collect())
    }

    /// Expand a character range to whole paste/image tokens (`tui.InputBuffer.span`).
    fn token_range(&self, start: usize, end: usize) -> (usize, usize) {
        let chars: Vec<char> = self.input.chars().collect();
        for marker in ["[Pasted text #", "[Image #"] {
            let mut at = 0usize;
            while let Some(found) = chars[at..].iter().position(|ch| *ch == '[') {
                let open = at + found;
                let Some(close) = chars[open..].iter().position(|ch| *ch == ']').map(|n| open + n + 1) else {
                    break;
                };
                let token: String = chars[open..close].iter().collect();
                if token.starts_with(marker) && open < end && close > start {
                    return (start.min(open), end.max(close));
                }
                at = close;
            }
        }
        (start, end)
    }

    fn remember(&mut self) {
        if self.undo.len() >= 100 {
            self.undo.remove(0);
        }
        self.undo.push((self.input.clone(), self.cursor));
        self.redo.clear();
    }

    fn insert(&mut self, text: &str) {
        self.input_anchor = None;
        // `tui.InputBuffer.insert_text`: a caret inside a placeholder moves to its end first, so the token stays
        // whole and the typed text lands after it.
        if let Some((start, end)) = input::placeholder_at(&self.input, self.cursor, true) {
            if start < self.cursor && self.cursor < end {
                self.cursor = end;
            }
        }
        self.remember();
        let at = self.byte_at(self.cursor);
        self.input.insert_str(at, text);
        self.cursor += text.chars().count();
        self.menu_dismissed = false;
        self.menu_selected = 0;
    }

    fn backspace(&mut self) {
        self.input_anchor = None;
        if self.cursor == 0 {
            return;
        }
        self.remember();
        let start = self.byte_at(self.cursor - 1);
        let end = self.byte_at(self.cursor);
        self.input.replace_range(start..end, "");
        self.cursor -= 1;
        self.menu_dismissed = false;
    }

    fn delete(&mut self) {
        self.input_anchor = None;
        if self.cursor >= self.char_len() {
            return;
        }
        self.remember();
        let start = self.byte_at(self.cursor);
        let end = self.byte_at(self.cursor + 1);
        self.input.replace_range(start..end, "");
        self.menu_dismissed = false;
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let at = match self.history_at {
            None => {
                self.draft = self.input.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(index) => index - 1,
        };
        self.history_at = Some(at);
        self.input = self.history[at].clone();
        self.cursor = self.char_len();
        self.input_anchor = None;
    }

    fn history_next(&mut self) {
        let Some(index) = self.history_at else { return };
        if index + 1 < self.history.len() {
            self.history_at = Some(index + 1);
            self.input = self.history[index + 1].clone();
        } else {
            self.history_at = None;
            self.input = self.draft.clone();
        }
        self.cursor = self.char_len();
        self.input_anchor = None;
    }

    fn scroll_page(&mut self, direction: isize) {
        let height = if self.log.height > 0 {
            self.log.height
        } else {
            self.layout.height.saturating_sub(1).max(1)
        };
        self.log.scroll(direction * height as isize);
    }

    // ---- the menu and help ------------------------------------------------------------------------------------- //

    /// The menu rows: `/` commands (Freehand's own, then the skills by name), or `@` files when the word before the
    /// cursor starts with `@`. In the middle of a message only skills complete (`tui.InputArea._suggest`).
    ///
    /// `(insert, label, description)`, as `tui.InputArea.play_slam.tick` builds them: a folder inserts `@dir/` without a trailing
    /// space so the menu stays open inside it; a file inserts `@path ` and closes.
    fn visible_menu(&self) -> Vec<(String, String, String)> {
        let skills = self.session.skills();
        let skill_rows: Vec<(String, String, String)> = skills
            .iter()
            .map(|skill| {
                let name = format!("/{}", skill.name.to_lowercase());
                let about = if skill.description.is_empty() {
                    "a skill".to_string()
                } else {
                    skill.description.chars().take(200).collect()
                };
                (name.clone(), name, format!("{about} (skill)"))
            })
            .collect();
        let before = &self.input[..self.byte_at(self.cursor)];
        if before.starts_with('/') && !before.contains(' ') && !before.contains('\n') {
            let table = command_table();
            let tail = &before[1..];
            let mut all: Vec<(String, String)> = table
                .iter()
                .map(|(name, about)| ((*name).to_string(), (*about).to_string()))
                .collect();
            for (name, about) in self.session.message_commands() {
                if !all.iter().any(|(seen, _)| *seen == name) {
                    all.push((name, about));
                }
            }
            for (insert, _, desc) in &skill_rows {
                if !all.iter().any(|(seen, _)| seen == insert) {
                    all.push((insert.clone(), desc.clone()));
                }
            }
            let mut rows: Vec<(String, String, String)> = Vec::new();
            for (name, about) in &all {
                if name.starts_with(before) {
                    rows.push((name.clone(), name.clone(), about.clone()));
                }
            }
            if !tail.is_empty() {
                for (name, about) in &all {
                    let body = name.get(1..).unwrap_or("");
                    if body.contains(tail) && !rows.iter().any(|(seen, _, _)| seen == name) {
                        rows.push((name.clone(), name.clone(), about.clone()));
                    }
                }
            }
            return rows;
        }
        let word = if before.chars().next_back().is_some_and(|ch| !ch.is_whitespace()) {
            before.split_whitespace().next_back().unwrap_or("")
        } else {
            ""
        };
        if word.starts_with('/') && before.len() > word.len() && !before.starts_with('!') {
            // In the middle of a message only skills complete, and one already named is not offered again.
            let visible = input::prose(before);
            if !visible.ends_with(word) {
                return Vec::new();
            }
            let prior = &visible[..visible.len() - word.len()];
            let named: Vec<String> = input::inline_names(prior);
            let lower = word.to_lowercase();
            let inner = lower.get(1..).unwrap_or("");
            let mut starts: Vec<(String, String, String)> = Vec::new();
            let mut inside: Vec<(String, String, String)> = Vec::new();
            for (insert, label, desc) in &skill_rows {
                if named.iter().any(|name| format!("/{name}") == *insert) {
                    continue;
                }
                if insert.starts_with(&lower) {
                    starts.push((insert.clone(), label.clone(), desc.clone()));
                } else if !inner.is_empty() && insert.get(1..).unwrap_or("").contains(inner) {
                    inside.push((insert.clone(), label.clone(), desc.clone()));
                }
            }
            starts.extend(inside);
            return starts;
        }
        if !word.starts_with('@') {
            return Vec::new();
        }
        self.sync_files();
        let mut slot = self.files.borrow_mut();
        let Some(index) = slot.as_mut() else {
            return Vec::new();
        };
        index
            .matches(&word[1..], 30)
            .into_iter()
            .map(|path| {
                let folder = path.ends_with('/');
                let insert = format!("@{}{}", path, if folder { "" } else { " " });
                let desc = if folder { "folder".to_string() } else { String::new() };
                (insert, path, desc)
            })
            .collect()
    }

    /// Rebuild the index when the session's folder changed (`/new`, `/resume`, `/fork`).
    fn sync_files(&self) {
        let root = self.session.files_root();
        let mut slot = self.files.borrow_mut();
        let same = match (slot.as_ref(), root.as_ref()) {
            (Some(index), Some(root)) => index.root() == root,
            (None, None) => true,
            _ => false,
        };
        if !same {
            *slot = root.map(crate::files::FileIndex::new);
        }
    }

    fn menu_visible(&self) -> bool {
        !self.menu_dismissed && !self.help_open && !self.visible_menu().is_empty()
    }

    /// The command the selected row stands for; `None` for an `@file` row, which only completes.
    fn selected_menu_name(&self) -> Option<String> {
        if !self.menu_visible() {
            return None;
        }
        let items = self.visible_menu();
        let (insert, _, _) = items.get(self.menu_selected.min(items.len().saturating_sub(1)))?;
        insert.starts_with('/').then(|| insert.clone())
    }

    fn complete(&mut self, space: bool) {
        let items = self.visible_menu();
        let Some((insert, _, _)) = items
            .get(self.menu_selected.min(items.len().saturating_sub(1)))
            .cloned()
        else {
            return;
        };
        let at = self.byte_at(self.cursor);
        let before = &self.input[..at];
        let token_start = before
            .rfind(char::is_whitespace)
            .map(|index| index + before[index..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0);
        if insert.starts_with('@') {
            // `tui.InputArea._accept_menu`: replace the word before the cursor, not the whole input; a folder keeps the menu.
            self.input.replace_range(token_start..at, &insert);
            self.cursor = self.input[..token_start + insert.len()].chars().count();
            self.menu_dismissed = !insert.ends_with('/');
            self.menu_selected = 0;
            return;
        }
        let mut name = insert;
        if space {
            let after = &self.input[at..];
            if !name.ends_with('/') && !after.starts_with(char::is_whitespace) {
                name.push(' ');
            }
        }
        self.input.replace_range(token_start..at, &name);
        self.cursor = self.input[..token_start + name.len()].chars().count();
        self.menu_dismissed = true;
        self.menu_selected = 0;
    }

    // ---- small state ------------------------------------------------------------------------------------------- //

    fn flash(&mut self, text: impl Into<String>) {
        self.flash = Some((text.into(), Instant::now()));
    }

    fn current_flash(&self) -> Option<String> {
        self.flash
            .as_ref()
            .filter(|(_, at)| at.elapsed() < FLASH_WINDOW)
            .map(|(text, _)| text.clone())
    }

    fn notice(&mut self, text: &str) {
        self.log.push(vec![format!("  {text}")]);
    }
}

/// `ui.COMMANDS` in the order `/` lists them.
pub fn command_table() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for (_, group) in commands::COMMAND_GROUPS {
        for (name, about) in group.iter() {
            out.push((*name, *about));
        }
    }
    out
}

/// `ui.kfmt`：令牌数缩写（K/M）。
fn kfmt_tokens(value: f64) -> String {
    if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{}", value.trunc() as i64)
    }
}

/// `ui.edit_note`：`"48.2K → ≈9.6K tokens (-80%)"`；无令牌数时用 items 数。
fn edit_note(data: &Value) -> String {
    let t0 = data.get("tokens_before").and_then(Value::as_f64).unwrap_or(0.0);
    let t1 = data.get("tokens_after_est").and_then(Value::as_f64);
    let mut note = match t1 {
        Some(t1) if t0 != 0.0 => format!(
            "{} → ≈{} tokens ({:+.0}%)",
            kfmt_tokens(t0),
            kfmt_tokens(t1),
            100.0 * (t1 - t0) / t0
        ),
        _ => format!(
            "{} → {} items",
            data.get("before").and_then(Value::as_u64).unwrap_or(0),
            data.get("after").and_then(Value::as_u64).unwrap_or(0)
        ),
    };
    let images = data.get("images_after").and_then(Value::as_i64).unwrap_or(0)
        - data.get("images_before").and_then(Value::as_i64).unwrap_or(0);
    if images != 0 {
        note.push_str(&format!(
            " · {:+} image{}",
            images,
            if images.abs() != 1 { "s" } else { "" }
        ));
    }
    note
}

fn event_kind(event: &Value) -> &str {
    event
        .get("type")
        .or_else(|| event.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The start of the word before *cursor*: skip spaces, then non-spaces.
fn word_left(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut at = cursor.min(chars.len());
    while at > 0 && chars[at - 1].is_whitespace() {
        at -= 1;
    }
    while at > 0 && !chars[at - 1].is_whitespace() {
        at -= 1;
    }
    at
}

/// The end of the word after *cursor*: skip spaces, then non-spaces.
fn word_right(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut at = cursor.min(chars.len());
    while at < chars.len() && chars[at].is_whitespace() {
        at += 1;
    }
    while at < chars.len() && !chars[at].is_whitespace() {
        at += 1;
    }
    at
}

/// `re.findall(r"\[Image #(\d+)\]", text)` as a compiled pattern.
fn image_token_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[Image #(\d+)\]").expect("the image token regex is valid"))
}

/// `tui.InputArea._status_row` + `_clip_fragments`: remove OSC and non-SGR controls, keep SGR colours, expand tabs
/// to stops of four, and cut to *width* terminal cells.
pub fn status_line_row(line: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let line = line.rsplit('\r').next().unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut used = 0usize;
    let mut styled = false;
    let mut col = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\x1b' {
            match chars.get(index + 1) {
                Some(']') => {
                    // OSC: skip through BEL or ST.
                    index += 2;
                    while index < chars.len() {
                        if chars[index] == '\x07' {
                            index += 1;
                            break;
                        }
                        if chars[index] == '\x1b' && chars.get(index + 1) == Some(&'\\') {
                            index += 2;
                            break;
                        }
                        index += 1;
                    }
                    continue;
                }
                Some('[') => {
                    let start = index;
                    index += 2;
                    while index < chars.len() && !('@'..='~').contains(&chars[index]) {
                        index += 1;
                    }
                    if index < chars.len() {
                        let final_byte = chars[index];
                        index += 1;
                        if final_byte == 'm' {
                            out.extend(&chars[start..index]);
                            styled = true;
                        }
                    }
                    continue;
                }
                Some('(') | Some(')') => {
                    index += 2;
                    continue;
                }
                Some(_) => {
                    index += 2;
                    continue;
                }
                None => {
                    index += 1;
                    continue;
                }
            }
        }
        if ch == '\t' {
            let spaces = 4 - (col % 4);
            for _ in 0..spaces {
                if used + 1 > width {
                    break;
                }
                out.push(' ');
                used += 1;
                col += 1;
            }
            index += 1;
            continue;
        }
        if (ch as u32) < 0x20 || ch == '\x7f' {
            index += 1;
            continue;
        }
        let cell = crate::log::cell_width(ch);
        if used + cell > width {
            break;
        }
        out.push(ch);
        used += cell;
        col += cell;
        index += 1;
    }
    if styled {
        out.push_str("\x1b[0m");
    }
    out
}

/// `ui.Interactive.expand_pastes`: put each collapsed paste's body back where its token stands.
fn expand_pastes(text: &str, pastes: &std::collections::BTreeMap<usize, String>) -> String {
    let mut out = text.to_string();
    for (n, body) in pastes {
        let lines = body.trim_end_matches(char::from(10)).matches(char::from(10)).count() + 1;
        let token = format!("[Pasted text #{n} +{lines} lines]");
        if out.contains(&token) {
            out = out.replace(&token, body);
            continue;
        }
        // The person typed inside the placeholder: keep the body rather than send the literal token.
        let prefix = format!("[Pasted text #{n}");
        while let Some(start) = out.find(&prefix) {
            let Some(end) = out[start..].find(']').map(|at| start + at + 1) else {
                break;
            };
            out.replace_range(start..end, body);
        }
    }
    out
}

/// Reverse-video the selected cells of one input line, whose first character is *offset* in the whole input.
fn input_selection(line: &str, offset: usize, selection: Option<(usize, usize)>) -> String {
    let Some((start, end)) = selection else {
        return line.to_string();
    };
    let chars: Vec<char> = line.chars().collect();
    let from = start.saturating_sub(offset).min(chars.len());
    let to = end.saturating_sub(offset).min(chars.len());
    if from >= to {
        return line.to_string();
    }
    let before: String = chars[..from].iter().collect();
    let middle: String = chars[from..to].iter().collect();
    let after: String = chars[to..].iter().collect();
    format!("{before}\u{1b}[7m{middle}\u{1b}[0m{after}")
}

/// Split `input` into visual rows of at most `available` display cells. Each row is `(text, global_start,
/// global_end)`, with character offsets into the whole input (newlines count as one character). Empty logical lines
/// still occupy a row so a caret on a blank line has somewhere visible to sit.
fn wrap_input_rows(input: &str, available: usize) -> Vec<(String, usize, usize)> {
    let available = available.max(1);
    let mut rows = Vec::new();
    let mut offset = 0usize;
    for line in input.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            rows.push((String::new(), offset, offset));
        } else {
            let mut current = String::new();
            let mut start = 0usize;
            let mut used = 0usize;
            for (index, ch) in chars.iter().enumerate() {
                let cell = crate::log::cell_width(*ch);
                if !current.is_empty() && used.saturating_add(cell) > available {
                    rows.push((std::mem::take(&mut current), offset + start, offset + index));
                    start = index;
                    used = 0;
                }
                current.push(*ch);
                used = used.saturating_add(cell);
            }
            if !current.is_empty() {
                rows.push((current, offset + start, offset + chars.len()));
            }
        }
        offset += chars.len() + 1;
    }
    if rows.is_empty() {
        rows.push((String::new(), 0, 0));
    }
    rows
}

#[cfg(test)]
mod input_selection_tests;

#[cfg(test)]
mod paste_placeholder_tests;

#[cfg(test)]
mod viewport_tests;

/// What one rendered line means to the colour layer, and so which palette role paints it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineRole {
    /// A code-fence delimiter: the `rule` colour, and it flips the fence state.
    Rule,
    /// Inside a fence (or a diff): handed to [`crate::theme::highlight`] instead of a whole-line role.
    Code,
    /// A whole-line palette role.
    Role(&'static str),
}

/// Classify one rendered log line. Pure so the block-colour rules can be read (and tested) without an `App`:
///
/// * the fence delimiters are `rule`, and toggle the fence state; lines inside are syntax-highlighted;
/// * the person's input line (` › …`) is `accent`;
/// * a result marker anywhere in the line paints the whole line: `[stopped]` is `warn`, `[killed …]` and a non-zero
///   `[exit N, …]` are `err`, `[exit 0, …]` is `ok`;
/// * the harness and tool-block furniture — the `●` header dot, `[harness]` notes, horizontal rules, the `│`/`├─`/`╰─`
///   gutters and `…` elision hints — is `dim`;
/// * everything else is the ordinary `text` colour.
fn classify_line(line: &str, in_fence: &mut bool) -> LineRole {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        *in_fence = !*in_fence;
        return LineRole::Rule;
    }
    if *in_fence {
        return LineRole::Code;
    }
    if line.starts_with(" › ") || trimmed.starts_with("› ") {
        return LineRole::Role("accent");
    }
    if trimmed.contains(crate::render::STOPPED) {
        return LineRole::Role("warn");
    }
    if trimmed.contains("[killed") {
        return LineRole::Role("err");
    }
    if let Some(rest) = trimmed.split_once("[exit ").map(|(_, rest)| rest) {
        let code = rest.split(',').next().unwrap_or("").trim();
        return LineRole::Role(if code == "0" { "ok" } else { "err" });
    }
    if trimmed.starts_with(crate::render::DOT)
        || trimmed.starts_with("[harness]")
        || trimmed.starts_with('─')
        || trimmed.starts_with('│')
        || trimmed.starts_with('├')
        || trimmed.starts_with('╰')
        || trimmed.starts_with('…')
    {
        return LineRole::Role("dim");
    }
    LineRole::Role("text")
}

/// Paint one rendered log line with `palette`, tracking the code-fence state across the run.
fn painted_line(palette: &[(&str, &str)], line: &str, in_fence: &mut bool) -> String {
    match classify_line(line, in_fence) {
        LineRole::Rule => crate::theme::paint(palette, "rule", line),
        LineRole::Code => crate::theme::highlight(palette, line),
        LineRole::Role(role) => crate::theme::paint(palette, role, line),
    }
}

#[cfg(test)]
mod color_tests;

#[cfg(test)]
mod slam_tests;
