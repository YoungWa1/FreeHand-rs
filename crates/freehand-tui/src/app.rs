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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ask::{Answer, Interaction, Question};
use crate::commands::{self, Input, LoginUpdate, Session};
use crate::event_kind::EventKind;
use crate::input::{self, Action, Context, Finding, Mode};
use crate::layout::{FooterState, Hint, Layout, Slam, SLAM_FPS};
use crate::log::LogState;
use crate::render::{fit, Renderer};

mod links;
mod questions;
use questions::AnswerMemory;
mod pastes;
use pastes::expand_pastes;
pub use questions::{answer_key_label, parse_answer_key, Answering, TYPING_PAUSE};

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
    /// `ui.Interactive.paste_image`: Ctrl-V (`pasted=false`) or a paste that brought no text (`pasted=true`), with
    /// the reason the clipboard could not be read kept separate from an empty one (0.2.2). The default keeps a
    /// driver's old `paste_image`.
    fn paste_image_result(&mut self, pasted: bool) -> Result<Option<Image>, String> {
        let _ = pasted;
        Ok(self.paste_image())
    }
    /// Hand a web link to the desktop's browser (`ui.Interactive.on_link`, 0.2.2); false where there is none.
    fn open_url(&mut self, url: &str) -> bool {
        crate::link::open_url(url)
    }
    /// Copy text for a link that has no browser to open in (`ui.Interactive.on_link`, 0.2.2).
    fn copy_text(&mut self, text: &str) {
        crate::clipboard::set_text(text);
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
    /// The pending question being answered, once the answer key opened its dialog (`tui.InputArea.question`).
    pub answering: Option<Answering>,
    /// Drafts, focus and review row kept while the dialog is closed (`tui.InputArea.answers_for` / `answers` / `at`).
    pub(super) answer_memory: Option<AnswerMemory>,
    /// The request the person left for the draft; it stays on its card and does not open by itself (`left`, 0.2.2).
    pub(super) question_left: Option<String>,
    /// When the message draft last changed to something non-empty; a question waits for `TYPING_PAUSE` (`typed_at`).
    pub(super) typed_at: Option<Instant>,
    /// The key that opens a pending question and returns from it (`keys.answer`, default F2).
    pub answer_key: crate::input::Key,
    /// Click targets of the question card, in frame coordinates, from the last `frame`.
    pub(super) question_hits: Vec<questions::QuestionHit>,
    /// Rows of the last frame that hold the question card (`question_click`).
    pub(super) question_area: Option<(usize, usize)>,
    /// Whether the terminal says it draws the palette as it is (`style.true_colour`); chooses the link colour.
    pub true_colour: bool,
    /// Messages the question box handed back (`ui.Interactive.send_answer`), drained on the UI thread.
    pub(super) answer_outbox: Option<Arc<Mutex<VecDeque<String>>>>,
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

mod edit;
mod frame;
mod helpers;
mod init;
mod keys;
mod menu;
mod mouse;
mod question_ui;
mod turn;

use helpers::*;
pub use helpers::{command_table, status_line_row};

#[cfg(test)]
mod input_selection_tests;

#[cfg(test)]
mod paste_placeholder_tests;

#[cfg(test)]
mod viewport_tests;

#[cfg(test)]
mod color_tests;

#[cfg(test)]
mod slam_tests;
