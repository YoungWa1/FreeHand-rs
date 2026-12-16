//! The console-fence state machine of `session.export_markdown`.
//!
//! `export_markdown` reads the journal and opens a ```` ````console ```` fence on a `bash` tool call, which the
//! matching `tool_result` closes. Upstream tracks that with a single `open_console` flag, because events that are not
//! the result — an assistant message, an interrupt, the next tool call — have to close the fence first or the
//! Markdown nests the rest of the session inside a code block. `freehand-cli`'s exporter currently emits the braces
//! without the flag, so a `bash` call followed by anything other than its own result produces a mis-nested document.
//!
//! This module is the flag, ported verbatim, so the exporter can consult one place instead of re-deriving the rules:
//!
//! ```text
//! let mut fence = ConsoleFence::new();
//! for event in events {
//!     let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
//!     out.extend(fence.before(kind).map(str::to_string));
//!     match kind {
//!         "tool_call" if tool == "bash" => {
//!             out.push(fence.opened().to_string());          // ````console
//!             out.push(format!("$ {}", command));
//!         }
//!         "tool_result" if tool == "bash" => {
//!             if let Some(opening) = fence.closed_by_result() { out.push(opening.to_string()); }
//!             out.extend(body);
//!             out.push("````".to_string());
//!             out.push(String::new());
//!         }
//!         _ => {}
//!     }
//! }
//! out.extend(fence.finish().map(str::to_string));
//! ```

/// The fence upstream uses: four backticks, so a code block inside the session cannot close it (`session.export_markdown`).
pub const FENCE: &str = "````";

/// The fence line that opens a console block, without the newline `export_markdown` pushes after it.
pub const CONSOLE: &str = "````console";

/// The events that end an open console block before they are written (`session.export_markdown`).
fn closes_console(kind: &str) -> bool {
    matches!(
        kind,
        "user" | "assistant" | "tool_call" | "transcript_edit" | "interrupt"
    )
}

/// The `open_console` flag of `export_markdown`, as a type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleFence {
    open: bool,
}

impl ConsoleFence {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a console block is open right now.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The lines to emit *before* the event of this kind is written: the closing fence and a blank line when the
    /// console is open and this event is one upstream breaks out of. Empty otherwise.
    pub fn before(&mut self, kind: &str) -> impl Iterator<Item = &'static str> {
        let close = self.open && closes_console(kind);
        if close {
            self.open = false;
        }
        [FENCE, ""].into_iter().take(if close { 2 } else { 0 })
    }

    /// A `bash` tool call: the console is open. Returns the opening fence line, which the caller writes before the
    /// `$ command` line.
    pub fn opened(&mut self) -> &'static str {
        self.open = true;
        CONSOLE
    }

    /// A `bash` tool result: the console closes, and the returned line is the one the caller must write first when
    /// the console was *not* already open (upstream writes it only in that case, `session.export_markdown`).
    pub fn closed_by_result(&mut self) -> Option<&'static str> {
        let opening = if self.open { None } else { Some(CONSOLE) };
        self.open = false;
        opening
    }

    /// Whatever is still open when the journal ends: upstream closes it with a bare fence and a blank line
    /// (`session.export_markdown`).
    pub fn finish(&mut self) -> impl Iterator<Item = &'static str> {
        let close = self.open;
        self.open = false;
        [FENCE, ""].into_iter().take(if close { 2 } else { 0 })
    }
}
