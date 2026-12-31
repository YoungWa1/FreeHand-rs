//! Turning agent events into blocks.
//!
//! Ported from `Renderer` (`ui.Renderer`). Every block here has to match what rich prints, because the golden
//! files for `A-M5-06` are generated with `export_text()`.
//!
//! The renderer owns the [`LogState`] because the two are one mechanism (`docs/06-impl-tui.md` §0.2): a command that
//! is running occupies a block, and finishing it does not print a second block — it redraws the first one
//! (`ui.Deferred`). A block's text is built lazily from the width, the way rich's `Deferred` is (`ui.Deferred`), so a
//! resize re-renders a tool header with its outcome on the right rather than squeezing the old line.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use serde_json::Value;

use crate::event_kind::EventKind;
use crate::log::{cell_width, cells, divide_line, Gutter, LogState};

mod answers;
pub use answers::reply_pairs;

/// The thread: a turn hangs off one vertical line, each step is a branch, the turn's receipt closes it (`ui.ALIASES`).
pub const DOT: &str = "●";
pub const PIPE: &str = " │";
pub const BRANCH: &str = " ├─ ";
pub const CLOSE: &str = " ╰─ ";
/// Tool output and diffs, under the thread (`ui.CLOSE`).
pub const INDENT: &str = " │    ";

/// The result of a command the person stopped with Esc, which never sent one (`ui.CLOSE`).
pub const STOPPED: &str = "[stopped]";
const FAILED_LINES: usize = 8;
const FAILED_SHOWN: usize = 3;
const TAIL_LINES: usize = 4;

/// A run of shell commands between two other things on the thread (`ui.Interactive.shell`).
#[derive(Default)]
struct GroupState {
    calls: Vec<Call>,
    done: bool,
}

#[derive(Clone)]
struct Call {
    command: String,
    args: Value,
    result: Option<String>,
    /// `tool_output` deltas of the running command (`control.Controller.follow_output`), shown as its last four lines.
    live: String,
}

struct Group {
    block: u64,
    printed: bool,
    state: Rc<RefCell<GroupState>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    Text,
    Reasoning,
}

/// Renders the event stream a turn produces.
pub struct Renderer {
    log: LogState,
    width: usize,
    live: bool,
    in_turn: bool,
    in_reply: bool,
    printed: bool,
    open: Option<Stream>,
    partial: String,
    md: Vec<String>,
    fence: bool,
    group: Option<Group>,
    expanded: Rc<Cell<bool>>,
    /// Titles of each request left to answer later (`ui.Renderer.asked`).
    asked: std::collections::HashMap<String, Vec<String>>,
    /// Seconds this turn the model spent waiting for an answer (`ui.Renderer.waited`).
    pub waited: f64,
    tool_started: Option<std::time::Instant>,
    tool_name: Option<String>,
    tool_waits: bool,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::with_width(80)
    }
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A renderer whose log is drawn at `width` cells, as `Console(width=…)` does.
    pub fn with_width(width: usize) -> Self {
        Self {
            log: LogState::new(width),
            width,
            live: true,
            in_turn: false,
            in_reply: false,
            printed: false,
            open: None,
            partial: String::new(),
            md: Vec::new(),
            fence: false,
            group: None,
            expanded: Rc::new(Cell::new(false)),
            asked: std::collections::HashMap::new(),
            waited: 0.0,
            tool_started: None,
            tool_name: None,
            tool_waits: false,
        }
    }

    /// The screen.
    pub fn log(&self) -> &LogState {
        &self.log
    }

    /// The screen, mutably, for a caller that scrolls or drops a turn.
    pub fn log_mut(&mut self) -> &mut LogState {
        &mut self.log
    }

    /// Every line on screen, as plain text.
    pub fn lines(&self) -> &[String] {
        &self.log.lines
    }

    /// The visible window (`LogState::view`).
    pub fn view(&mut self, height: usize) -> Vec<String> {
        self.log.view(height)
    }

    /// ctrl+o: every command with its whole output (`ui.Interactive.command`).
    ///
    /// Folding is a render-time switch, not a data change: the flag flips and every block is drawn again from the
    /// start, which is why history re-flows instead of growing (`docs/06-impl-tui.md` §1.1).
    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded.get() == expanded {
            return;
        }
        self.expanded.set(expanded);
        match &self.group {
            Some(group) => {
                let id = group.block;
                self.redraw_group(id);
            }
            None => self.log.reflow_force(self.width),
        }
    }

    pub fn expanded(&self) -> bool {
        self.expanded.get()
    }

    /// A new pane width: every block is drawn again, and the reader keeps their place (`tui.select.every`).
    pub fn set_width(&mut self, width: usize) {
        self.log.reflow(width);
        self.width = self.log.width;
    }

    /// One agent event, e.g. `{"type": "tool_start", ...}`. Returns the lines of the block it changed, if any.
    pub fn event(&mut self, event: &Value) -> Vec<String> {
        let name = event
            .get("type")
            .or_else(|| event.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let changed = match EventKind::from_str(name) {
            Some(EventKind::User) => {
                self.waited = 0.0;
                Some(self.user(
                    event.get("text").and_then(Value::as_str).unwrap_or(""),
                    &attachments(event),
                ))
            }
            Some(EventKind::Delivered) => Some(self.user(event.get("text").and_then(Value::as_str).unwrap_or(""), &[])),
            Some(EventKind::ModelCall) => self.model_call(),
            Some(EventKind::Text) => {
                let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
                self.write(delta, Stream::Text)
            }
            Some(EventKind::Reasoning) => {
                let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
                self.write(delta, Stream::Reasoning)
            }
            Some(EventKind::Stream) => self.stream(event),
            Some(EventKind::ToolStart) => self.tool_start(event),
            Some(EventKind::ToolOutput) => self.tool_output(event),
            Some(EventKind::ToolEnd) => self.tool_end(event),
            Some(EventKind::TurnEnd) => Some(self.turn_end(event)),
            Some(EventKind::Interrupt) => Some(self.interrupted()),
            // Replay-only events (`ui.Renderer.result`): a dim side note, the context-edit result line, and a raw line
            // (a turn that closed without a duration).
            Some(EventKind::Notice) => Some(self.notice(text_of(event))),
            Some(EventKind::Edit) => Some(self.plain(text_of(event))),
            Some(EventKind::Line) => Some(self.plain(text_of(event))),
            // Unknown or unhandled here (including every provider stream name, handled inside `stream`): nothing is
            // drawn, and the event is otherwise left exactly as it came.
            _ => None,
        };
        match changed {
            Some(id) => self
                .log
                .blocks
                .iter()
                .find(|b| b.id == id)
                .map(|b| b.lines.clone())
                .unwrap_or_default(),
            None => Vec::new(),
        }
    }

    // ---- layout helpers ----------------------------------------------------------------------------------------- //
    fn gap(&mut self, kind: &str) -> Option<u64> {
        if self
            .group
            .as_ref()
            .is_some_and(|g| g.state.borrow().calls.iter().any(|c| c.result.is_none()))
        {
            // Something said aside leaves a running command's line to finish where it is (`ui.Interactive.command`).
        } else {
            self.end_group();
        }
        if kind != "reply" {
            self.in_reply = false;
        }
        let mut pushed = None;
        if self.printed {
            let line = if self.in_turn { PIPE.to_string() } else { String::new() };
            pushed = Some(self.log.push(vec![line]));
        }
        self.printed = true;
        pushed
    }

    // ---- people ------------------------------------------------------------------------------------------------- //
    fn user(&mut self, text: &str, attachments: &[String]) -> u64 {
        self.close_line();
        self.gap("user");
        if let Some(id) = self.answer_user(text) {
            return id;
        }
        let mut body = split_lines(text);
        if body.len() > 12 {
            let more = body.len() - 9;
            let tail: Vec<String> = body[body.len() - 3..].to_vec();
            body.truncate(6);
            body.push(format!("… {more} more lines"));
            body.extend(tail);
        }
        for label in attachments {
            body.push(format!("⎿  {label}"));
        }
        let id = self.log.push_deferred(move |width| band(width, &body));
        self.in_turn = true;
        id
    }

    fn model_call(&mut self) -> Option<u64> {
        self.tool_name = None;
        self.tool_waits = false;
        self.tool_started = None;
        if let Some(id) = self.end_group() {
            let _ = id;
        }
        self.in_reply = false;
        self.close_line();
        None
    }

    // ---- streamed text ------------------------------------------------------------------------------------------ //
    fn close_line(&mut self) {
        if let Some(open) = self.open.take() {
            if !self.partial.is_empty() {
                let partial = std::mem::take(&mut self.partial);
                self.emit(&partial, open);
            }
        }
        self.partial.clear();
        self.flush_md();
    }

    fn flush_md(&mut self) -> Option<u64> {
        if self.md.is_empty() {
            return None;
        }
        let text = self.md.join("\n");
        self.md.clear();
        self.fence = false;
        Some(self.reply(&text, ""))
    }

    fn reply(&mut self, text: &str, _mark_style: &str) -> u64 {
        let rest = format!("{PIPE}  ");
        let mark = if self.in_reply {
            self.log.push(vec![PIPE.to_string()]);
            rest.clone()
        } else {
            self.gap("reply");
            BRANCH.to_string()
        };
        self.in_reply = true;
        let body = markdown_lines_marked(text);
        let gutter = Gutter::new(mark, rest);
        self.log.push_deferred_gutter(gutter, move |_width| body.clone())
    }

    /// A provider stream event (`docs/03-interfaces-tui.md` §7): only the text deltas and the two endings matter.
    fn stream(&mut self, event: &Value) -> Option<u64> {
        let name = event.get("event").and_then(Value::as_str).unwrap_or("");
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        match EventKind::from_str(name) {
            Some(EventKind::ResponseOutputTextDelta) => {
                let delta = data.get("delta").and_then(Value::as_str).unwrap_or("");
                self.write(delta, Stream::Text)
            }
            Some(EventKind::ResponseReasoningSummaryTextDelta) => {
                let delta = data.get("delta").and_then(Value::as_str).unwrap_or("");
                self.write(delta, Stream::Reasoning)
            }
            Some(EventKind::ResponseOutputItemDone) | Some(EventKind::ResponseCompleted) => {
                self.close_line();
                None
            }
            // A provider event the interface does not draw is forwarded untouched by the caller, never dropped here.
            _ => None,
        }
    }

    fn write(&mut self, text: &str, kind: Stream) -> Option<u64> {
        if self.open != Some(kind) {
            self.close_line();
            self.open = Some(kind);
        }
        self.partial.push_str(text);
        let mut last = None;
        while let Some(at) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=at).collect();
            let line = &line[..line.len() - 1];
            if kind == Stream::Reasoning {
                if !line.trim().is_empty() {
                    last = Some(self.thread(line));
                }
            } else {
                last = self.emit(line, kind).or(last);
            }
        }
        last
    }

    fn emit(&mut self, line: &str, kind: Stream) -> Option<u64> {
        if kind == Stream::Reasoning {
            return self.flush_md();
        }
        let stripped = line.trim();
        if stripped.starts_with("```") || stripped.starts_with("~~~") {
            self.md.push(line.to_string());
            self.fence = !self.fence;
            if !self.fence {
                return self.flush_md();
            }
            None
        } else if self.fence {
            self.md.push(line.to_string());
            None
        } else if stripped.is_empty() {
            self.flush_md()
        } else {
            self.md.push(line.to_string());
            None
        }
    }

    fn thread(&mut self, line: &str) -> u64 {
        let text = line.to_string();
        self.log
            .push_deferred_gutter(Gutter::new(format!("{PIPE} "), format!("{PIPE} ")), move |_w| {
                vec![text.clone()]
            })
    }

    // ---- tools -------------------------------------------------------------------------------------------------- //
    fn tool_start(&mut self, event: &Value) -> Option<u64> {
        self.close_line();
        let name = event.get("name").and_then(Value::as_str).unwrap_or("");
        let args = event.get("args").cloned().unwrap_or(Value::Null);
        self.tool_name = Some(name.to_string());
        self.tool_waits = args.get("wait").and_then(Value::as_bool).unwrap_or(false);
        self.tool_started = Some(std::time::Instant::now());
        if name == "request_user_input" {
            // `ui.Renderer.tool_start`: a question closes the running command's group instead of joining it, and
            // draws nothing of its own until it ends.
            return self.end_group();
        }
        if name == "bash" {
            if self.group.is_none() {
                self.gap("tool");
                let state = Rc::new(RefCell::new(GroupState::default()));
                let expanded = self.expanded.clone();
                let shared = state.clone();
                let id = self
                    .log
                    .push_deferred(move |width| group_text(width, &shared.borrow(), expanded.get()));
                self.group = Some(Group {
                    block: id,
                    printed: true,
                    state,
                });
            }
            let command = args.get("command").and_then(Value::as_str).unwrap_or("").to_string();
            // The call is part of the block before it is drawn: "Running …" and then "Ran …", not both (`ui.Renderer.tool_start`).
            if let Some(group) = &self.group {
                group.state.borrow_mut().calls.push(Call {
                    command,
                    args,
                    result: None,
                    live: String::new(),
                });
                let id = group.block;
                self.redraw_group(id);
                return Some(id);
            }
            None
        } else {
            // In the full screen a tool other than bash prints nothing until it ends (`ui.Renderer.tool_start`).
            None
        }
    }

    /// `tool_output` (`control.Controller.follow_output.read`): append a delta to the running call and redraw its tail.
    fn tool_output(&mut self, event: &Value) -> Option<u64> {
        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
        if delta.is_empty() {
            return None;
        }
        let group = self.group.as_ref()?;
        let id = group.block;
        {
            let mut state = group.state.borrow_mut();
            if let Some(call) = state.calls.iter_mut().rev().find(|call| call.result.is_none()) {
                call.live.push_str(delta);
                let keep: String = call
                    .live
                    .chars()
                    .rev()
                    .take(8_000)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                call.live = keep;
            }
        }
        self.redraw_group(id);
        Some(id)
    }

    fn tool_end(&mut self, event: &Value) -> Option<u64> {
        let name = event.get("name").and_then(Value::as_str).unwrap_or("");
        let args = event.get("args").cloned().unwrap_or(Value::Null);
        let result = event.get("result").map(render_value).unwrap_or_default();
        let started = self.tool_started.take();
        self.tool_name = None;
        self.tool_waits = false;
        if name == "request_user_input" {
            if self.live && args.get("wait").and_then(Value::as_bool).unwrap_or(false) {
                if let Some(started) = started {
                    self.waited += started.elapsed().as_secs_f64();
                }
            }
            return Some(self.exchange(&args, &result));
        }
        if name == "bash" {
            let block = self.group.as_ref().map(|group| group.block);
            if let Some(id) = block {
                let filled = {
                    let group = self.group.as_ref().expect("group was just read");
                    let mut state = group.state.borrow_mut();
                    match state.calls.iter_mut().rev().find(|c| c.result.is_none()) {
                        Some(call) => {
                            call.result = Some(result.clone());
                            true
                        }
                        None => false,
                    }
                };
                self.redraw_group(id);
                if filled {
                    return Some(id);
                }
            }
            // A cancelled turn: the call was never started on screen.
            return Some(
                self.log
                    .push(vec![header(self.width, name, &args, Some("stopped"), BRANCH)]),
            );
        }
        Some(self.result(name, &args, false, result.lines().map(str::to_string).take(3).collect()))
    }

    fn result(&mut self, name: &str, args: &Value, ok: bool, lines: Vec<String>) -> u64 {
        if self.live {
            self.gap("tool");
            let name = name.to_string();
            let args = args.clone();
            let meta = if ok { None } else { Some("failed".to_string()) };
            self.log
                .push_deferred(move |width| vec![header(width, &name, &args, meta.as_deref(), BRANCH)]);
        }
        let body = if lines.is_empty() {
            vec!["(no output)".to_string()]
        } else {
            lines
        };
        self.elbow(body)
    }

    fn elbow(&mut self, lines: Vec<String>) -> u64 {
        self.log.push_deferred(move |width| {
            let room = width.saturating_sub(cells(INDENT) + 1).max(1);
            lines
                .iter()
                .flat_map(|line| wrap_prefixed(INDENT, line, room))
                .collect()
        })
    }

    fn redraw_group(&mut self, id: u64) {
        let Some(group) = &self.group else { return };
        let state = group.state.clone();
        let expanded = self.expanded.clone();
        self.log
            .redraw_deferred(id, move |width| group_text(width, &state.borrow(), expanded.get()));
    }

    fn end_group(&mut self) -> Option<u64> {
        let group = self.group.take()?;
        group.state.borrow_mut().done = true;
        let state = group.state.clone();
        let expanded = self.expanded.clone();
        if group.printed {
            self.log.redraw_deferred(group.block, move |width| {
                group_text(width, &state.borrow(), expanded.get())
            });
            Some(group.block)
        } else {
            let id = self
                .log
                .push_deferred(move |width| group_text(width, &state.borrow(), expanded.get()));
            Some(id)
        }
    }

    // ---- the end of a turn -------------------------------------------------------------------------------------- //
    fn turn_end(&mut self, event: &Value) -> u64 {
        self.close_line();
        let status = event.get("status").and_then(Value::as_str).unwrap_or("done");
        let summary = event.get("summary").and_then(Value::as_str).unwrap_or("");
        let text = if status == "context_full" {
            format!(
                "The conversation no longer fits: {summary}. /context opens the transcript so you can cut it down \
                 (the model's own edits work the same way), /new starts a fresh session, /model can switch to a \
                 model with a larger window."
            )
        } else if status != "replied" && status != "done" {
            format!("{status}: {summary}")
        } else {
            let seconds = event.get("elapsed_s").and_then(Value::as_f64).unwrap_or(0.0);
            let worked = (seconds - self.waited).max(0.0);
            self.waited = 0.0;
            format!("✓ Worked for {}", duration(worked))
        };
        self.close_turn(text)
    }

    fn close_turn(&mut self, text: String) -> u64 {
        self.close_line();
        self.gap("done");
        let id = self.log.push_deferred_gutter(Gutter::blank(CLOSE), move |width| {
            vec![fit(&text, width.saturating_sub(cells(CLOSE)).max(1))]
        });
        self.in_turn = false;
        id
    }

    fn interrupted(&mut self) -> u64 {
        if let Some(group) = &self.group {
            if let Some(call) = group
                .state
                .borrow_mut()
                .calls
                .iter_mut()
                .rev()
                .find(|c| c.result.is_none())
            {
                call.result = Some(STOPPED.to_string());
            }
        }
        self.close_line();
        self.end_group();
        let text = "Interrupted · tell the model what to do instead".to_string();
        self.gap("done");
        let id = self.log.push_deferred_gutter(Gutter::blank(CLOSE), move |width| {
            vec![fit(&text, width.saturating_sub(cells(CLOSE)).max(1))]
        });
        self.in_turn = false;
        id
    }

    /// A dim side note (`ui.Renderer.interrupted`), drawn on the thread like a tool's aside.
    fn notice(&mut self, text: &str) -> u64 {
        self.close_line();
        self.gap("notice");
        self.thread(text)
    }

    /// A line printed as it is, with no gutter (`ui.gutter`'s context-edit line and a replay turn that has no
    /// duration to report).
    fn plain(&mut self, text: &str) -> u64 {
        self.close_line();
        let text = text.to_string();
        self.log.push_deferred(move |_width| vec![text.clone()])
    }
}

/// The text a replay-only event carries, whichever of the two names it used.
fn text_of(event: &Value) -> &str {
    event.get("text").and_then(Value::as_str).unwrap_or("")
}

fn attachments(event: &Value) -> Vec<String> {
    event
        .get("attachments")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// A tool result that arrived as JSON.
fn render_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Python's `str.splitlines()`: a trailing newline starts no line of its own (`""` is one empty line).
fn split_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    while out.len() > 1 && out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

mod commands;
use answers::band;

use commands::*;
// ---- tool headers ---------------------------------------------------------------------------------------------- //
/// A branch of the thread: the tool call, and on its right what came of it (`ui.Renderer.settle`).
fn header(width: usize, name: &str, args: &Value, meta: Option<&str>, lead: &str) -> String {
    let edge = width.min(110).saturating_sub(1) as isize;
    let meta_width = meta.map(cells).unwrap_or(0) as isize;
    let room = (edge - cells(lead) as isize - if meta.is_some() { meta_width + 2 } else { 0 }).max(0) as usize;
    let mut text = String::from(lead);
    text.push_str(&header_parts(name, args, room));
    if let Some(meta) = meta {
        let pad = (edge - cells(&text) as isize - meta_width).max(2) as usize;
        text.push_str(&" ".repeat(pad));
        text.push_str(meta);
    }
    text
}

fn header_parts(name: &str, args: &Value, room: usize) -> String {
    if name == "bash" {
        let command = args.get("command").and_then(Value::as_str).unwrap_or("");
        let trimmed = command.trim();
        let lines: Vec<&str> = if trimmed.is_empty() {
            vec![""]
        } else {
            trimmed.split('\n').collect()
        };
        let mut notes = Vec::new();
        if lines.len() > 1 {
            notes.push(format!(
                " +{} line{}",
                lines.len() - 1,
                if lines.len() > 2 { "s" } else { "" }
            ));
        }
        if let Some(seconds) = timeout_seconds(args) {
            notes.push(format!(" · timeout {}", duration(seconds)));
        }
        let notes_width: usize = notes.iter().map(|n| cells(n)).sum();
        let text_room = room.saturating_sub(2 + notes_width).max(12);
        format!("$ {}{}", fit(lines[0], text_room), notes.concat())
    } else {
        let shown = fit(&py_json(args), room.saturating_sub(cells(name) + 2).max(12));
        format!("{name}({shown})")
    }
}

fn timeout_seconds(args: &Value) -> Option<f64> {
    match args.get("timeout_s")? {
        Value::Number(n) => n.as_f64(),
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) | Value::Null => None,
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// `json.dumps(args, ensure_ascii=False)`: Python's separators and no ASCII escaping.
pub fn py_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\"")),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_json).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("{}: {}", serde_json::to_string(key).unwrap_or_default(), py_json(value)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `tui.duration`: whole seconds, then minutes and hours.
pub fn duration(seconds: f64) -> String {
    let s = seconds as i64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    }
}

// ---- text fitting ---------------------------------------------------------------------------------------------- //
/// `tui.fit`: cut to `width` cells, ending with `…` when cut (`tui.cells`).
/// One body line as drawn: wrapped to `room` cells, never cut, with `prefix` on every row it takes.
///
/// The renderer used to cut long tool output with `fit` (an ellipsis, the rest gone). Upstream's rich wraps the same
/// text (`ui.py`'s `gutter` renders each line at the pane's width), so a long `cat` or build log stayed readable.
fn wrap_prefixed(prefix: &str, text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    if crate::render::cells(text) <= room {
        return vec![format!("{prefix}{text}")];
    }
    crate::log::divide_line(text, room)
        .into_iter()
        .map(|part| format!("{prefix}{part}"))
        .collect()
}

pub fn fit(text: &str, width: usize) -> String {
    if cells(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = cell_width(ch);
        if used + w > width.saturating_sub(1) {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

mod markdown;
pub use markdown::{markdown_lines, markdown_lines_marked};

#[cfg(test)]
#[path = "render/tests.rs"]
mod tests;
