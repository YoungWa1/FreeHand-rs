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
            Some(EventKind::User) => Some(self.user(
                event.get("text").and_then(Value::as_str).unwrap_or(""),
                &attachments(event),
            )),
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
        let body = markdown_lines(text);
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
        if name == "request_user_input" {
            // A question is not a command with output: the receipt says what became of it, and "Asked" says nothing
            // at all (`ui.Renderer.tool_end`, which shows the detail as a dim note, or as an error when the tool
            // gave no status).
            let (status, detail) = freehand_agent::questions::receipt(&result);
            if status == "Asked" {
                return None;
            }
            return Some(self.notice(&detail));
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
            format!("✓ Worked for {}", duration(seconds))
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

/// The band across the width that sets what you sent apart from the thread (`ui.Renderer.retry`).
fn band(width: usize, body: &[String]) -> Vec<String> {
    let room = width.saturating_sub(3).max(1);
    let mut out = Vec::new();
    for (n, line) in body.iter().enumerate() {
        let parts = if cells(line) <= room {
            vec![line.clone()]
        } else {
            divide_line(line, room)
        };
        for (i, part) in parts.iter().enumerate() {
            let prefix = if n == 0 && i == 0 { " › " } else { "   " };
            let mut row = format!("{prefix}{part}");
            let pad = width.saturating_sub(cells(&row));
            row.push_str(&" ".repeat(pad));
            out.push(row);
        }
    }
    out
}

// ---- shell commands --------------------------------------------------------------------------------------------- //
const KINDS: [(&str, &str, &str, &str, &str); 4] = [
    ("search", "Searching for", "Searched for", "pattern", "patterns"),
    ("read", "Reading", "Read", "file", "files"),
    ("list", "Listing", "Listed", "directory", "directories"),
    ("run", "Running", "Ran", "shell command", "shell commands"),
];

fn command_kind(command: &str) -> &'static str {
    static WRITES: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let writes = WRITES.get_or_init(|| {
        // The source's pattern uses look-around, which Rust's `regex` does not support: `Regex::new` returned an
        // error, `.ok()` swallowed it, and a redirection was then classified by its first word instead
        // (`ls > out.txt` showed "Listed"). This spelling says the same thing with consuming pieces:
        //   * `>` or `>>` whose preceding character is absent or not a digit/`&` (so `2>`, `&>` are not writes);
        //   * not redirecting into `/dev/null` or `&N` (the character after the operator must not be `/` or `&`);
        //   * or `tee`, `sed ... -i`, `-delete`, `-exec`.
        regex::Regex::new(r"(?:^|[^0-9&])>>?\s*[^\s/&]|\btee\b|\bsed\s+(?:-\w+\s+)*-i|\s-(?:delete|exec)\b").ok()
    });
    if writes.as_ref().is_some_and(|re| re.is_match(command)) {
        return "run";
    }
    for segment in split_command(command.trim()) {
        let words: Vec<&str> = segment.split_whitespace().collect();
        let Some(first) = words.first() else { continue };
        if matches!(*first, "cd" | "export" | "set" | "source" | "." | "pushd" | "popd") {
            continue;
        }
        let first = if words.len() >= 2 && words[0] == "git" && words[1] == "grep" {
            "git grep"
        } else {
            *first
        };
        return match first {
            "grep" | "rg" | "ag" | "ack" | "find" | "fd" | "git grep" => "search",
            "cat" | "head" | "tail" | "less" | "more" | "nl" | "wc" | "bat" => "read",
            "ls" | "tree" | "du" | "exa" | "eza" => "list",
            _ => "run",
        };
    }
    "run"
}

fn split_command(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = command.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if two == "&&" || two == "||" {
            out.push(current.trim().to_string());
            current.clear();
            i += 2;
        } else if chars[i] == ';' || chars[i] == '|' || chars[i] == '\n' {
            out.push(current.trim().to_string());
            current.clear();
            i += 1;
        } else {
            current.push(chars[i]);
            i += 1;
        }
    }
    out.push(current.trim().to_string());
    out
}

/// `summary_text` (`ui.summary_text`): "Read 2 files, ran 1 shell command", or while one runs the -ing form.
fn summary_text(commands: &[String], active: bool) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for command in commands {
        let kind = command_kind(command);
        match counts.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((kind, 1)),
        }
    }
    let mut out = String::new();
    let mut first = true;
    for (kind, doing, did, one, many) in KINDS {
        let Some((_, n)) = counts.iter().find(|(k, _)| *k == kind) else {
            continue;
        };
        let verb = if active { doing } else { did };
        if first {
            out.push_str(verb);
            out.push(' ');
            first = false;
        } else {
            out.push_str(", ");
            let mut chars = verb.chars();
            if let Some(c) = chars.next() {
                out.extend(c.to_lowercase());
                out.push_str(chars.as_str());
            }
            out.push(' ');
        }
        out.push_str(&n.to_string());
        out.push(' ');
        out.push_str(if *n == 1 { one } else { many });
    }
    if active {
        out.push('…');
    }
    out
}

/// `bash_parts` (`ui.bash_parts`): (output, succeeded, status such as "2.0s" or "exit 1 · 2.0s").
fn bash_parts(result: &str) -> (String, bool, String) {
    let (body, tail) = match result.rfind('\n') {
        Some(at) => (&result[..at], &result[at + 1..]),
        None => ("", result),
    };
    if !tail.starts_with('[') {
        return (result.to_string(), false, String::new());
    }
    let ok = tail.starts_with("[exit 0");
    let trimmed = tail.trim_matches(|c| c == '[' || c == ']');
    let parts: Vec<&str> = if trimmed.is_empty() {
        vec!["not run"]
    } else {
        trimmed.split(", ").collect()
    };
    let status = if ok {
        parts.get(1..).unwrap_or(&[]).join(" · ")
    } else {
        parts.join(" · ")
    };
    (body.to_string(), ok, status)
}

fn tail_lines(body: &str, limit: usize, hint: &str) -> Vec<String> {
    let trimmed = body.trim_end_matches('\n');
    let lines: Vec<&str> = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split('\n').collect()
    };
    if lines.len() <= limit {
        return lines.into_iter().map(str::to_string).collect();
    }
    let mut out = vec![format!("… +{} earlier lines{hint}", lines.len() - limit + 1)];
    out.extend(lines[lines.len() - (limit - 1)..].iter().map(|s| s.to_string()));
    out
}

/// The run of commands as one summary line, or every command with its output under ctrl+o (`ui.Interactive.command`).
fn group_text(width: usize, group: &GroupState, expanded: bool) -> Vec<String> {
    if expanded {
        return group_detail(width, group);
    }
    let commands: Vec<String> = group.calls.iter().map(|c| c.command.clone()).collect();
    let running = group.calls.last().is_some_and(|c| c.result.is_none());
    let mut line = summary_text(&commands, running);
    let failed: Vec<&Call> = group
        .calls
        .iter()
        .filter(|c| match &c.result {
            None => false,
            Some(result) if result == STOPPED => false,
            Some(result) => !bash_parts(result).1,
        })
        .collect();
    if !failed.is_empty() {
        line.push_str(&format!(" · {} failed", failed.len()));
    }
    if group.calls.iter().any(|c| c.result.as_deref() == Some(STOPPED)) {
        line.push_str(" · stopped");
    }
    let mut out = Vec::new();
    let summary_room = width.saturating_sub(cells(BRANCH)).max(1);
    let mut wrapped = divide_line(&line, summary_room);
    if wrapped.is_empty() {
        wrapped.push(String::new());
    }
    out.push(format!("{BRANCH}{}", wrapped.remove(0)));
    for part in wrapped {
        out.push(format!("{PIPE}  {part}"));
    }
    // `ui.Interactive.command` / `control.Controller.follow_output.read`: the last four lines a running command has printed.
    if running {
        if let Some(call) = group.calls.last() {
            let lines: Vec<&str> = call.live.lines().filter(|line| !line.trim().is_empty()).collect();
            let tail = &lines[lines.len().saturating_sub(TAIL_LINES)..];
            for line in tail {
                out.push(format!(
                    "{PIPE}    {}",
                    fit(line, width.saturating_sub(cells(PIPE) + 5).max(1))
                ));
            }
        }
    }
    for call in failed.iter().take(FAILED_SHOWN) {
        out.extend(failure(width, call));
    }
    if failed.len() > FAILED_SHOWN {
        out.push(format!(
            "{PIPE}    … and {} more failed (ctrl+o for every command)",
            failed.len() - FAILED_SHOWN
        ));
    }
    out
}

fn failure(width: usize, call: &Call) -> Vec<String> {
    let result = call.result.as_deref().unwrap_or("");
    let (body, _ok, status) = bash_parts(result);
    let lead = format!("{PIPE}    ");
    let mut out = vec![header(width, "bash", &call.args, Some(&status), &lead)];
    let hint = if width >= 56 {
        " (ctrl+o for all of it)"
    } else {
        " (ctrl+o)"
    };
    for line in tail_lines(&body, FAILED_LINES, hint) {
        out.push(format!(
            "{PIPE}      {}",
            fit(&line, width.saturating_sub(cells(&lead) + 1).max(1))
        ));
    }
    out
}

fn group_detail(width: usize, group: &GroupState) -> Vec<String> {
    let mut out = Vec::new();
    for (i, call) in group.calls.iter().enumerate() {
        if i > 0 {
            out.push(PIPE.to_string());
        }
        match &call.result {
            None => {
                out.push(header(width, "bash", &call.args, Some("running"), BRANCH));
                out.extend(extra_command_lines(width, &call.command));
                // Ctrl-O shows the whole output the command has produced so far, not only the four-line tail.
                for line in call.live.lines().filter(|line| !line.trim().is_empty()) {
                    out.push(format!(
                        "{PIPE}      {}",
                        fit(line, width.saturating_sub(cells(&format!("{PIPE}      "))).max(1))
                    ));
                }
            }
            Some(result) => {
                let (body, _ok, status) = bash_parts(result);
                out.push(header(width, "bash", &call.args, Some(&status), BRANCH));
                out.extend(extra_command_lines(width, &call.command));
                let trimmed = body.trim_end_matches('\n');
                let mut lines: Vec<String> = if trimmed.is_empty() {
                    vec!["(no output)".to_string()]
                } else {
                    trimmed.split('\n').map(str::to_string).collect()
                };
                if lines.len() > 500 {
                    let total = lines.len() - 500;
                    lines.truncate(500);
                    lines.push(format!("… +{total} lines"));
                }
                let room = width.saturating_sub(cells(INDENT) + 1).max(1);
                for line in lines {
                    out.extend(wrap_prefixed(INDENT, &line, room));
                }
            }
        }
    }
    out
}

fn extra_command_lines(width: usize, command: &str) -> Vec<String> {
    command
        .trim()
        .lines()
        .skip(1)
        .map(|line| {
            let padded = format!("  {}", line.expand_spaces());
            let room = width.saturating_sub(cells(INDENT) + 1).max(1);
            wrap_prefixed(&format!("{PIPE}  "), &padded, room).join("\n")
        })
        .collect()
}

trait ExpandSpaces {
    fn expand_spaces(&self) -> String;
}

impl ExpandSpaces for str {
    fn expand_spaces(&self) -> String {
        // `expandtabs(4)` in the original (`ui.Renderer.tool_end`).
        let mut out = String::new();
        let mut column = 0usize;
        for ch in self.chars() {
            if ch == '\t' {
                let stop = 4 - (column % 4);
                out.push_str(&" ".repeat(stop));
                column += stop;
            } else {
                out.push(ch);
                column += cell_width(ch);
            }
        }
        out
    }
}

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

// ---- Markdown -------------------------------------------------------------------------------------------------- //
struct MdBlock {
    lines: Vec<String>,
    new_line: bool,
}

fn is_table_separator(line: &str) -> bool {
    let cells = table_cells(line);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim();
            let cell = cell.strip_prefix(':').unwrap_or(cell);
            let cell = cell.strip_suffix(':').unwrap_or(cell);
            cell.len() >= 3 && cell.chars().all(|ch| ch == '-')
        })
}

fn table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    trimmed.split('|').map(|cell| inline(cell.trim())).collect()
}

fn render_table(rows: &[Vec<String>]) -> Vec<String> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let mut line = String::new();
        for (column, width) in widths.iter().enumerate() {
            if column > 0 {
                line.push_str(" | ");
            }
            let cell = row.get(column).map(String::as_str).unwrap_or("");
            line.push_str(cell);
            for _ in cell.chars().count()..*width {
                line.push(' ');
            }
        }
        out.push(line);
        if index == 0 {
            let mut rule = String::new();
            for (column, width) in widths.iter().enumerate() {
                if column > 0 {
                    rule.push_str("-+-");
                }
                rule.push_str(&"-".repeat(*width));
            }
            out.push(rule);
        }
    }
    out
}
/// What `Md(...)` prints, as plain text (`ui.Md`): headings without `#`, `-` and `1.` list markers, code
/// blocks unindented, a rule as `---`, links as text and address.
pub fn markdown_lines(text: &str) -> Vec<String> {
    let source: Vec<&str> = text.split('\n').collect();
    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut i = 0;
    while i < source.len() {
        let raw = source[i];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = if trimmed.starts_with("```") { "```" } else { "~~~" };
            i += 1;
            let mut code = Vec::new();
            while i < source.len() {
                let candidate = source[i].trim();
                if candidate.starts_with(marker) {
                    i += 1;
                    break;
                }
                code.push(source[i].to_string());
                i += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            blocks.push(MdBlock {
                lines: code,
                new_line: true,
            });
            continue;
        }
        if let Some(level) = heading_level(trimmed) {
            let content: String = trimmed.chars().skip(level).collect();
            blocks.push(MdBlock {
                lines: vec![inline(content.trim())],
                new_line: true,
            });
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            blocks.push(MdBlock {
                lines: vec!["---".to_string()],
                new_line: false,
            });
            i += 1;
            continue;
        }
        if trimmed.starts_with('>') {
            let mut quoted = Vec::new();
            while i < source.len() && source[i].trim_start().starts_with('>') {
                let line = source[i].trim_start().trim_start_matches('>').trim_start();
                quoted.push(line.to_string());
                i += 1;
            }
            blocks.push(MdBlock {
                lines: vec![format!("▌ {}", inline(&quoted.join(" ")))],
                new_line: true,
            });
            continue;
        }
        if parse_item(trimmed).is_some() {
            i = collect_list(&source, i, &mut blocks);
            continue;
        }
        // A GitHub table: header, a `---` separator row, then rows. Rich draws borders; plain text keeps the
        // columns aligned so the table still reads.
        if trimmed.contains('|') && i + 1 < source.len() && is_table_separator(source[i + 1]) {
            let mut rows: Vec<Vec<String>> = Vec::new();
            rows.push(table_cells(source[i]));
            i += 2;
            while i < source.len() && source[i].contains('|') && !source[i].trim().is_empty() {
                rows.push(table_cells(source[i]));
                i += 1;
            }
            blocks.push(MdBlock {
                lines: render_table(&rows),
                new_line: true,
            });
            continue;
        }
        let mut paragraph = Vec::new();
        while i < source.len() {
            let line = source[i];
            let t = line.trim();
            if t.is_empty() || heading_level(t).is_some() || is_rule(t) || parse_item(t).is_some() {
                break;
            }
            if t.starts_with("```") || t.starts_with("~~~") || t.starts_with('>') {
                break;
            }
            paragraph.push(t.to_string());
            i += 1;
        }
        if paragraph.is_empty() {
            i += 1;
            continue;
        }
        blocks.push(MdBlock {
            lines: vec![inline(&paragraph.join(" "))],
            new_line: true,
        });
    }
    let mut out = Vec::new();
    for (position, block) in blocks.iter().enumerate() {
        if position > 0 && blocks[position - 1].new_line {
            out.push(String::new());
        }
        out.extend(block.lines.iter().cloned());
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Bullet,
    Number,
}

struct ListItem {
    indent: usize,
    marker: Marker,
    content: String,
}

fn parse_item(line: &str) -> Option<ListItem> {
    let indent = line.chars().take_while(|c| *c == ' ').count();
    let rest: String = line.chars().skip(indent).collect();
    for marker in ["- ", "* ", "+ "] {
        if let Some(content) = rest.strip_prefix(marker) {
            return Some(ListItem {
                indent,
                marker: Marker::Bullet,
                content: content.trim().to_string(),
            });
        }
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && rest[digits.len()..].starts_with(". ") {
        return Some(ListItem {
            indent,
            marker: Marker::Number,
            content: rest[digits.len() + 2..].trim().to_string(),
        });
    }
    None
}

fn collect_list(source: &[&str], start: usize, blocks: &mut Vec<MdBlock>) -> usize {
    let mut i = start;
    let mut lists: Vec<Vec<ListItem>> = Vec::new();
    let mut current: Vec<ListItem> = Vec::new();
    let mut kind: Option<Marker> = None;
    while i < source.len() {
        let line = source[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            let mut next = i + 1;
            while next < source.len() && source[next].trim().is_empty() {
                next += 1;
            }
            if next < source.len() && parse_item(source[next].trim()).is_some() {
                i = next;
                continue;
            }
            break;
        }
        if let Some(item) = parse_item(trimmed) {
            if kind.is_some_and(|k| k != item.marker) && !current.is_empty() {
                lists.push(std::mem::take(&mut current));
            }
            kind = Some(item.marker);
            current.push(item);
            i += 1;
        } else if !current.is_empty() && line.starts_with(' ') {
            if let Some(last) = current.last_mut() {
                last.content.push(' ');
                last.content.push_str(trimmed);
            }
            i += 1;
        } else {
            break;
        }
    }
    if !current.is_empty() {
        lists.push(current);
    }
    for list in lists {
        let mut lines = Vec::new();
        let ordered = list.first().is_some_and(|item| item.marker == Marker::Number);
        let last_number = 1 + list.len();
        let number_width = last_number.to_string().len() + 2;
        for (index, item) in list.iter().enumerate() {
            let pad = " ".repeat(item.indent);
            let content = inline(&item.content);
            if ordered {
                let numeral = format!("{}.", index + 1);
                lines.push(format!("{pad}{numeral:<number_width$}{content}"));
            } else {
                lines.push(format!("{pad}- {content}"));
            }
        }
        blocks.push(MdBlock { lines, new_line: true });
    }
    i
}

fn heading_level(line: &str) -> Option<usize> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest: String = line.chars().skip(hashes).collect();
    if rest.is_empty() || rest.starts_with(' ') {
        Some(hashes)
    } else {
        None
    }
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-') || compact.chars().all(|c| c == '*') || compact.chars().all(|c| c == '_'))
}

fn inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if (ch == '!' && i + 1 < chars.len() && chars[i + 1] == '[') || ch == '[' {
            let open = if ch == '!' { i + 1 } else { i };
            if let Some((label, url, next)) = parse_link(&chars, open) {
                let words = inline(&label);
                out.push_str(&words);
                // `ui._say_once`: a link whose words are its address (`[app/main.py](app/main.py)`) is that address,
                // once — the address beside it would say the same thing twice.
                if ch == '!' || !says_once(&words, &url) {
                    out.push_str(&format!(" ({url})"));
                }
                i = next;
                continue;
            }
        }
        if ch == '`' {
            if let Some(end) = (i + 1..chars.len()).find(|&j| chars[j] == '`') {
                let code: String = chars[i + 1..end].iter().collect();
                out.push_str(&code);
                i = end + 1;
                continue;
            }
        }
        if ch == '*' || ch == '_' || ch == '~' {
            let run = chars[i..].iter().take_while(|c| **c == ch).count();
            let marker: String = std::iter::repeat_n(ch, run).collect();
            if let Some(end) = find_marker(&chars, i + run, &marker) {
                let inner: String = chars[i + run..end].iter().collect();
                out.push_str(&inline(&inner));
                i = end + run;
                continue;
            }
        }
        if ch == '<' {
            if let Some(end) = (i..chars.len()).find(|&j| chars[j] == '>') {
                let inner: String = chars[i + 1..end].iter().collect();
                // An autolink (`<https://…>`, `<someone@example.com>`) is that address, once (`ui._say_once`);
                // anything else between angle brackets is text, as it is upstream.
                if is_autolink(&inner) {
                    out.push_str(&inner);
                } else {
                    out.push_str(&format!("<{inner}>"));
                }
                i = end + 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// `ui.RichMarkdown._say_once`: is this link's address the very words it is drawn with?
///
/// The address is unquoted first (`urllib.parse.unquote`) and `mailto:` left off, so `[a b](a%20b)` and
/// `<https://x>` count, and `[docs](https://x)` does not.
fn says_once(words: &str, url: &str) -> bool {
    if words.is_empty() {
        return false;
    }
    let href = percent_decode(url);
    href.strip_prefix("mailto:").unwrap_or(&href) == words
}

/// `urllib.parse.unquote`: `%XX` becomes the byte it names; a run that is not UTF-8 is replaced, not refused.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            if let Some(byte) = hex {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `markdown_it`'s autolink: an absolute URI (a scheme, a colon, nothing that breaks a link) or an email address.
fn is_autolink(text: &str) -> bool {
    if text.is_empty() || text.contains(char::is_whitespace) {
        return false;
    }
    if let Some((scheme, rest)) = text.split_once(':') {
        let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if scheme_ok && !rest.is_empty() {
            return true;
        }
    }
    match text.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
        }
        None => false,
    }
}

fn find_marker(chars: &[char], from: usize, marker: &str) -> Option<usize> {
    let marker: Vec<char> = marker.chars().collect();
    let mut i = from;
    while i + marker.len() <= chars.len() {
        if chars[i..i + marker.len()] == marker[..] {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `[label](url)` starting at `open` (the `[`).
fn parse_link(chars: &[char], open: usize) -> Option<(String, String, usize)> {
    if chars.get(open)? != &'[' {
        return None;
    }
    let close = (open + 1..chars.len()).find(|&j| chars[j] == ']')?;
    if chars.get(close + 1)? != &'(' {
        return None;
    }
    let end = (close + 2..chars.len()).find(|&j| chars[j] == ')')?;
    let label: String = chars[open + 1..close].iter().collect();
    let url: String = chars[close + 2..end].iter().collect();
    Some((label, url, end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_tables_keep_columns_aligned() {
        let lines = markdown_lines(
            "| name | n |
| --- | ---: |
| a | 22 |
| bb | 3 |",
        );
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].starts_with("name"), "{lines:?}");
        assert!(lines[0].trim_end().ends_with("n"), "{lines:?}");
        assert!(lines[2].starts_with("a "), "{lines:?}");
        assert!(lines[2].trim_end().ends_with("22"), "{lines:?}");
        assert!(lines[3].starts_with("bb"), "{lines:?}");
    }
    use serde_json::json;

    fn render(events: &[Value], width: usize) -> Vec<String> {
        let mut renderer = Renderer::with_width(width);
        for event in events {
            renderer.event(event);
        }
        renderer.lines().to_vec()
    }

    /// Tool output wraps at the pane's width instead of being cut with an ellipsis: a long `cat` stays readable
    /// (`ui.py`'s `gutter` renders every line at the width, so upstream never loses the rest).
    #[test]
    fn long_tool_output_wraps_instead_of_being_cut() {
        let long = "z".repeat(120);
        let mut renderer = Renderer::with_width(40);
        // A non-bash tool renders through `elbow`, the block that used to cut each output line with `fit`.
        renderer.event(&json!({"type": "tool_start", "name": "read", "args": {"path": "big.txt"}}));
        renderer.event(&json!({"type": "tool_end", "name": "read", "args": {"path": "big.txt"}, "result": long}));
        let lines = renderer.lines().to_vec();
        let body: Vec<&String> = lines.iter().filter(|line| line.contains('z')).collect();
        assert!(
            body.len() >= 3,
            "120 z's at 40 cells are at least three rows: {lines:?}"
        );
        assert!(body.iter().all(|line| !line.contains('…')), "nothing is cut: {lines:?}");
        let joined: String = body.iter().map(|line| line.as_str()).collect();
        assert_eq!(joined.matches('z').count(), 120, "every character survives: {lines:?}");
    }

    fn reply_events(text: &str) -> Vec<Value> {
        vec![
            json!({"type": "user", "text": "hi"}),
            json!({"type": "model_call", "turn": 1}),
            json!({"type": "text", "delta": text}),
            json!({"type": "turn_end", "status": "replied", "elapsed_s": 3.0}),
        ]
    }

    #[test]
    fn empty_input_renders_nothing() {
        let mut renderer = Renderer::with_width(40);
        assert!(renderer.event(&json!({"type": "model_call"})).is_empty());
        assert!(renderer.lines().is_empty());
    }

    #[test]
    fn a_reply_has_no_padding_above_or_below() {
        let lines = render(&reply_events("Just one line.\n"), 60);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].starts_with(" › hi"));
        assert_eq!(lines[1], PIPE);
        assert_eq!(lines[2], format!("{BRANCH}Just one line."));
        assert_eq!(lines[3], PIPE);
        assert_eq!(lines[4], " ╰─ ✓ Worked for 3s");
    }

    #[test]
    fn a_running_command_is_replaced_not_appended() {
        let mut renderer = Renderer::with_width(80);
        renderer.event(&json!({"type": "user", "text": "go"}));
        renderer.event(&json!({"type": "model_call", "turn": 1}));
        renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "ls"}}));
        let running = renderer.lines().to_vec();
        assert!(running.iter().any(|line| line.contains("Listing 1 directory")));
        renderer
            .event(&json!({"type": "tool_end", "name": "bash", "args": {"command": "ls"}, "result": "[exit 0, 0.1s]"}));
        let lines = renderer.lines().to_vec();
        assert_eq!(lines.len(), running.len(), "the same block was rewritten, not appended");
        assert!(lines.iter().any(|line| line.contains("Listed 1 directory")));
        assert!(!lines.iter().any(|line| line.contains("Listing")));
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("listing") || line.contains("Listing"))
                .count(),
            0
        );
    }

    #[test]
    fn wide_characters_are_measured_in_cells() {
        assert_eq!(cells("中文"), 4);
        let lines = render(&reply_events("中文回复\n"), 20);
        assert_eq!(lines[2], format!("{BRANCH}中文回复"));
    }

    #[test]
    fn a_command_group_summarises_by_kind() {
        let mut renderer = Renderer::with_width(80);
        renderer.event(&json!({"type": "user", "text": "go"}));
        renderer.event(&json!({"type": "model_call", "turn": 1}));
        renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "ls"}}));
        renderer
            .event(&json!({"type": "tool_end", "name": "bash", "args": {"command": "ls"}, "result": "[exit 0, 0.1s]"}));
        assert!(renderer.lines().iter().any(|line| line == " ├─ Listed 1 directory"));
    }

    #[test]
    fn markdown_lists_and_code_match_rich() {
        let text = "before\n\n- one\n- two\n\n```\nprint(1)\n```\n\nafter";
        let lines = markdown_lines(text);
        assert_eq!(lines, vec!["before", "", "- one", "- two", "", "print(1)", "", "after"]);
    }

    #[test]
    fn long_tool_output_is_cropped_with_a_note() {
        let mut renderer = Renderer::with_width(100);
        renderer.event(&json!({"type": "user", "text": "go"}));
        renderer.event(&json!({"type": "model_call", "turn": 1}));
        renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "cargo test"}}));
        let output = format!("{}\n[exit 1, 1.2s]", vec!["line"; 400].join("\n"));
        renderer
            .event(&json!({"type": "tool_end", "name": "bash", "args": {"command": "cargo test"}, "result": output}));
        let lines = renderer.lines().to_vec();
        assert!(lines.iter().any(|line| line.contains("earlier lines")));
        assert!(lines.iter().any(|line| line.contains("1 failed")));
    }
    #[test]
    fn redirections_are_classified_as_writes_without_look_around() {
        // Each of these used to fall through to the first word because the pattern could not compile.
        assert_eq!(command_kind("ls > out.txt"), "run", "a redirect writes a file");
        assert_eq!(command_kind("echo hi >> log"), "run", "an append writes a file");
        assert_eq!(command_kind("cat x | tee y"), "run", "tee writes");
        assert_eq!(command_kind("sed -i s/a/b/ f"), "run", "sed -i writes");
        // The exceptions the pattern exists for: a list whose stderr is dropped is still a list.
        assert_eq!(command_kind("ls"), "list");
        assert_eq!(command_kind("ls 2>/dev/null"), "list");
        assert_eq!(command_kind("ls >/dev/null"), "list");
        assert_eq!(
            command_kind("cmd 2>&1"),
            "run",
            "an fd duplication is not a file redirect"
        );
    }
}
