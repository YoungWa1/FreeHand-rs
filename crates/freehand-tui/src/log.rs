//! The screen: lines, a viewport, and the fact that a block can be rewritten in place.
//!
//! Ported from `ScreenLog` / `LogConsole` (`tui.LogConsole`). The pieces that matter are `redraw_from` (replace a
//! block instead of appending a second one), `reflow` (after a resize, keep the reader looking at the same text)
//! and `drop_from` (what a cancelled turn leaves behind).
//!
//! The invariant is the one in `docs/06-impl-tui.md` §1.1: `blocks` is the only authority. `starts` and `lines` are
//! derived from it and can be rebuilt at any time, at any width. A block that has a build closure is re-rendered at
//! the new width, which is what makes "Running 1 shell command…" turn into "Ran 1 shell command" in place instead of
//! leaving both on screen.

use std::fmt;
use std::sync::OnceLock;

use regex::Regex;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::link::{self, LinkSpan};

/// The prefix of a block's first line and of the lines after it, in cells of the same width.
///
/// `gutter(console, mark, body, rest)` (`ui.gutter`) renders `body` in `console.width - mark.cell_len` cells and
/// puts `mark` before its first line and `rest` before the others. Folding a block has to know that: the text of a
/// reply is measured against `width - 4`, not against `width`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gutter {
    pub first: String,
    pub rest: String,
}

impl Gutter {
    /// A gutter whose continuation lines are blank.
    pub fn new(first: impl Into<String>, rest: impl Into<String>) -> Self {
        Self {
            first: first.into(),
            rest: rest.into(),
        }
    }

    /// A gutter whose continuation lines are as wide as `first` and blank, the default of `gutter()`.
    pub fn blank(first: impl Into<String>) -> Self {
        let first = first.into();
        let rest = " ".repeat(cells(&first));
        Self { first, rest }
    }

    pub fn width(&self) -> usize {
        cells(&self.first)
    }
}

type Build = Box<dyn Fn(usize) -> Vec<String>>;

/// One block of output: an addressable region of lines that can be redrawn.
///
/// `lines` is what the viewport shows now. `raw` keeps the logical lines so a width change can fold them again, and
/// `build` is the equivalent of a rich `Deferred` (`ui.Deferred`): a block whose text depends on the width (a tool
/// header's right edge, a command's output cropped to `width - 7`) re-renders itself instead of being squeezed.
pub struct Block {
    pub id: u64,
    /// The lines as they are shown at the current width.
    pub lines: Vec<String>,
    /// The logical lines, before folding; used when there is no build closure.
    raw: Vec<String>,
    build: Option<Build>,
    gutter: Option<Gutter>,
}

impl Block {
    fn new_static(id: u64, lines: Vec<String>, gutter: Option<Gutter>) -> Self {
        Self {
            id,
            lines: Vec::new(),
            raw: lines,
            build: None,
            gutter,
        }
    }

    fn new_built(id: u64, build: Build, gutter: Option<Gutter>) -> Self {
        Self {
            id,
            lines: Vec::new(),
            raw: Vec::new(),
            build: Some(build),
            gutter,
        }
    }

    /// The logical lines this block holds, for a caller that wants to re-fold them itself.
    pub fn raw(&self) -> &[String] {
        &self.raw
    }
}

impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Block")
            .field("id", &self.id)
            .field("lines", &self.lines)
            .field("raw", &self.raw)
            .field("built", &self.build.is_some())
            .field("gutter", &self.gutter)
            .finish()
    }
}

impl Clone for Block {
    /// Cloning keeps a re-renderable block re-renderable by replaying its current lines; only tests clone blocks.
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            lines: self.lines.clone(),
            raw: if self.raw.is_empty() {
                self.lines.clone()
            } else {
                self.raw.clone()
            },
            build: None,
            gutter: self.gutter.clone(),
        }
    }
}

/// What joins a visual line to the one below it when rich wrapped the logical line there.
///
/// `WRAP_SPACE` / `WRAP_JOIN` (`ui.Interactive.copy`): a copy inserts a space at a word boundary and nothing when a
/// single word was chopped. `None` marks the end of a logical line, so an ordinary newline stays a newline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    Space,
    Join,
}

/// A screen of blocks with a viewport anchored to a block and a line inside it.
#[derive(Debug, Default)]
pub struct LogState {
    pub blocks: Vec<Block>,
    /// Derived: the line `blocks[i]` starts on.
    pub starts: Vec<usize>,
    /// Derived: every block's shown lines, concatenated.
    pub lines: Vec<String>,
    /// Derived alongside `lines`: how each visual line joins the next (`None` at a logical line end).
    pub wraps: Vec<Option<Wrap>>,
    /// Derived alongside `lines`: the clickable web links drawn on each visual line, in display cells (`ui.ScreenLog`
    /// keeps their OSC 8 marks and `link_at` reads them back).
    pub links: Vec<Vec<LinkSpan>>,
    /// The pane's width, as last drawn.
    pub width: usize,
    /// Lines scrolled back from the newest.
    pub offset: usize,
    /// The log line at the pane's first row, as last drawn (`tui.ScreenLog`).
    pub top: usize,
    /// The pane's height, as last drawn (`tui.ScreenLog`).
    pub height: usize,
    next_id: u64,
}

impl LogState {
    pub fn new(width: usize) -> Self {
        Self {
            width,
            ..Self::default()
        }
    }

    /// The lines there are to show, the way `ScreenLog._count()` counts them (`tui.ScreenLog._count`).
    pub fn count(&self) -> usize {
        self.lines.len()
    }

    /// Append a block of logical lines and return its id.
    pub fn push(&mut self, lines: Vec<String>) -> u64 {
        self.push_inner(Block::new_static(0, lines, None))
    }

    /// Append a block with a gutter, so folding keeps the prefix's width out of the text's width.
    pub fn push_gutter(&mut self, lines: Vec<String>, gutter: Gutter) -> u64 {
        self.push_inner(Block::new_static(0, lines, Some(gutter)))
    }

    /// Append a block that renders itself at a given width (rich's `Deferred`, `ui.Deferred`).
    pub fn push_deferred(&mut self, build: impl Fn(usize) -> Vec<String> + 'static) -> u64 {
        self.push_inner(Block::new_built(0, Box::new(build), None))
    }

    /// Append a self-rendering block whose lines carry a gutter.
    pub fn push_deferred_gutter(&mut self, gutter: Gutter, build: impl Fn(usize) -> Vec<String> + 'static) -> u64 {
        self.push_inner(Block::new_built(0, Box::new(build), Some(gutter)))
    }

    fn push_inner(&mut self, mut block: Block) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        block.id = id;
        let index = self.blocks.len();
        self.blocks.push(block);
        self.starts.push(self.lines.len());
        let before = self.lines.len();
        self.rebuild_from(index);
        // `ScreenLog.write` (`tui.ScreenLog.write`): while reading earlier output, new lines must not push it away.
        let added = self.lines.len().saturating_sub(before);
        if self.offset > 0 {
            self.offset += added;
        }
        id
    }

    /// Replace the logical lines of an existing block and redraw from it. This is what stops "Running …" from
    /// staying on screen next to the finished output: the block is rewritten where it is, and every later block
    /// moves by however many lines it gained or lost.
    pub fn redraw_from(&mut self, id: u64, lines: Vec<String>) {
        let Some(index) = self.index_of(id) else { return };
        self.blocks[index].raw = lines;
        self.blocks[index].build = None;
        self.redraw_index(index);
    }

    /// Replace a block with a new build closure, the deferred form of `redraw_from`.
    pub fn redraw_deferred(&mut self, id: u64, build: impl Fn(usize) -> Vec<String> + 'static) {
        let Some(index) = self.index_of(id) else { return };
        self.blocks[index].build = Some(Box::new(build));
        self.redraw_index(index);
    }

    /// Give a block a new gutter (a reply's first line changes from `├─` to `│`), keeping its text.
    pub fn set_gutter(&mut self, id: u64, gutter: Gutter) {
        let Some(index) = self.index_of(id) else { return };
        self.blocks[index].gutter = Some(gutter);
        self.redraw_index(index);
    }

    fn redraw_index(&mut self, index: usize) {
        let before = self.lines.len();
        self.rebuild_from(index);
        let changed = self.lines.len() as isize - before as isize;
        if index == 0 {
            // `redraw_from(0)` is `splice(..., whole=True)`: a new width or ctrl+o starts at the newest output.
            self.offset = 0;
        } else if self.offset > 0 && changed < 0 {
            self.offset = self.offset.saturating_sub(changed.unsigned_abs());
        } else if self.offset > 0 {
            self.offset += changed as usize;
        }
        self.clamp_offset();
    }

    /// Drop everything from a block onwards, for a turn that was cancelled (`tui.highlight`).
    pub fn drop_from(&mut self, id: u64) {
        let Some(index) = self.index_of(id) else { return };
        let start = self.starts[index];
        let removed = self.lines.len().saturating_sub(start);
        self.blocks.truncate(index);
        self.starts.truncate(index);
        self.lines.truncate(start);
        self.wraps.truncate(start);
        self.links.truncate(start);
        if self.offset > 0 {
            self.offset = self.offset.saturating_sub(removed);
        }
        self.clamp_offset();
    }

    /// Take every block off the screen (`LogConsole.clear`, `tui.LogConsole.clear`).
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.starts.clear();
        self.lines.clear();
        self.wraps.clear();
        self.links.clear();
        self.offset = 0;
        self.top = 0;
    }

    /// Re-wrap at a new width without moving the lines the reader is looking at (`tui.wrap`).
    pub fn reflow(&mut self, width: usize) {
        self.reflow_with(width, false);
    }

    /// Re-wrap at a new width with ctrl+o's meaning: show the newest output rather than keeping the place.
    pub fn reflow_force(&mut self, width: usize) {
        self.reflow_with(width, true);
    }

    pub fn reflow_with(&mut self, width: usize, force: bool) {
        let width = width.max(1);
        if width == self.width && !force {
            return;
        }
        // The anchor is (which block, how far into it) — not a line number, which means another text after folding.
        let anchor = if !force && self.offset > 0 && !self.starts.is_empty() {
            Some(self.anchor())
        } else {
            None
        };
        self.width = width;
        self.rebuild_from(0);
        self.offset = 0;
        if let Some((index, within)) = anchor {
            let start = self.starts[index];
            let end = self.starts.get(index + 1).copied().unwrap_or(self.lines.len());
            let last = end.saturating_sub(1).max(start);
            self.show_line((start + within).min(last), 0);
        }
        self.top = self.top.min(self.lines.len());
    }

    /// Which block holds the pane's first line, and how far into it (`tui.LogConsole.__init__.print_`).
    pub fn anchor(&self) -> (usize, usize) {
        let top = self.top.min(self.lines.len());
        let mut index = 0;
        for (i, start) in self.starts.iter().enumerate() {
            if *start <= top {
                index = i;
            } else {
                break;
            }
        }
        let start = self.starts.get(index).copied().unwrap_or(0);
        (index, top.saturating_sub(start))
    }

    /// Scroll so that log line `line` is on the pane's row `row` (`tui.ScreenLog.view`).
    pub fn show_line(&mut self, line: usize, row: usize) {
        let height = if self.height > 0 { self.height } else { 20 };
        let line = line.min(self.lines.len().saturating_sub(1));
        self.offset = self
            .count()
            .saturating_sub(line.saturating_sub(row))
            .saturating_sub(height);
        self.clamp_offset();
    }

    fn clamp_offset(&mut self) {
        let height = if self.height > 0 { self.height } else { 20 };
        self.offset = self.offset.min(self.lines.len().saturating_sub(height));
    }

    /// The visible window: the last `height` lines, or the anchored position when scrolled back.
    ///
    /// The last row says how far back the reader is (`tui.ScreenLog.window`), which is screen text and so belongs here,
    /// not in the drawing code.
    pub fn viewport(&self, height: usize) -> Vec<String> {
        if height == 0 {
            return Vec::new();
        }
        let count = self.lines.len();
        let offset = self.offset.min(count.saturating_sub(height));
        let end = count - offset;
        let top = end.saturating_sub(height);
        let mut shown = self.lines[top..end].to_vec();
        if offset > 0 && !shown.is_empty() {
            let last = shown.len() - 1;
            shown[last] = format!("  ↓ {offset} newer lines · scroll down, PgDn or End");
        }
        shown
    }

    /// Draw the window and remember where it was drawn, so the next resize can anchor to it (`tui.ScreenLog.window`).
    pub fn view(&mut self, height: usize) -> Vec<String> {
        let shown = self.viewport(height);
        self.height = height;
        let count = self.lines.len();
        self.offset = self.offset.min(count.saturating_sub(height));
        let end = count - self.offset;
        self.top = end.saturating_sub(height);
        shown
    }

    /// `ui.ScreenLog.link_at`: the address of the link drawn on display cell *cell* of line *line*, when the
    /// renderer made it (`tui.ScreenLog.link_at`).
    pub fn link_at(&self, line: usize, cell: usize) -> Option<String> {
        self.links
            .get(line)?
            .iter()
            .find(|span| span.start <= cell && cell < span.end)
            .map(|span| span.url.clone())
    }

    pub fn scroll(&mut self, lines: isize) {
        let next = self.offset as isize + lines;
        self.offset = next.max(0) as usize;
        self.clamp_offset();
    }

    pub fn bottom(&mut self) {
        self.offset = 0;
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.blocks.iter().position(|b| b.id == id)
    }

    /// Rebuild `starts` and `lines` from block `index` onwards, folding each block at the current width.
    fn rebuild_from(&mut self, index: usize) {
        let mut line = if index < self.starts.len() {
            self.starts[index]
        } else {
            self.lines.len()
        };
        self.starts.truncate(index);
        self.lines.truncate(line);
        self.wraps.truncate(line);
        self.links.truncate(line);
        for i in index..self.blocks.len() {
            let width = self.width;
            let block = &mut self.blocks[i];
            let raw = match &block.build {
                Some(build) => build(width),
                None => block.raw.clone(),
            };
            let parsed: Vec<ParsedLine> = raw.iter().map(|line| parse_marked_line(line)).collect();
            let (folded, wraps, links) = fold_rich(parsed, width, block.gutter.as_ref());
            block.lines = folded;
            self.starts.push(line);
            line += block.lines.len();
            self.lines.extend(block.lines.iter().cloned());
            self.wraps.extend(wraps);
            self.links.extend(links);
        }
        self.starts.truncate(self.blocks.len());
    }
}

/// Terminal escapes and non-printing controls removed from text that came from the model or a command.
///
/// The expression is `ui.ESCAPES` (`ui.ESCAPES`, 0.1.5). It covers CSI, OSC (including clipboard writes), the
/// two-byte charset selectors and the remaining C0 controls. Tab is retained.
pub fn clean_line(text: &str) -> String {
    static ESCAPES: OnceLock<Regex> = OnceLock::new();
    ESCAPES
        .get_or_init(|| {
            Regex::new(
                r"\x1B\[[0-9;?<>=]*[ -/]*[@-~]|\x1B\][^\x07\x1B]*(?:\x07|\x1B\\)|\x1B[()][A-Z0-9]|[\x00-\x08\x0B-\x1F\x7F]",
            )
            .expect("the terminal escape expression is valid")
        })
        .replace_all(text, "")
        .into_owned()
}

/// How wide `text` is in terminal cells.
pub fn cells(text: &str) -> usize {
    text.width()
}

/// The cell width of one character; control characters count as zero, as in `unicode-width`.
pub fn cell_width(ch: char) -> usize {
    ch.width().unwrap_or(0)
}

/// A styled line: `(style, text)` pairs, as `prompt_toolkit` gives them (`tui.Fragments`).
pub type Fragments = Vec<(String, String)>;

/// Cell offsets of the non-overlapping matches of *query* in the already-lowercased *text* (`tui.match_cells`).
///
/// The whole point of the function, and the reason 0.2.0 added it, is that each gap between two matches is measured
/// once: the search used to call `get_cwidth(text[:at])` for every hit, which is quadratic in a long line, and the
/// screen holds every line of the conversation.
pub fn match_cells(text: &str, query: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    if query.is_empty() {
        return starts;
    }
    let width = cells(query);
    let (mut pos, mut col) = (0usize, 0usize);
    while let Some(found) = text[pos..].find(query) {
        let at = pos + found;
        col += cells(&text[pos..at]);
        starts.push(col);
        col += width;
        pos = at + query.len();
    }
    starts
}

/// Mark the matches [`match_cells`] found, walking the styled line once (`tui.highlight_matches`).
///
/// *current* is the cell offset of the match the search is standing on, which is drawn with its own class; the rest
/// get `class:search`. The style names are upstream's, so a caller that maps them onto ANSI keeps the same shape.
pub fn highlight_matches(
    frags: &[(String, String)],
    starts: &[usize],
    width: usize,
    current: Option<usize>,
) -> Fragments {
    let mut out: Fragments = Vec::new();
    let (mut col, mut i) = (0usize, 0usize);
    for (style, text) in frags {
        for ch in text.chars() {
            while i < starts.len() && col >= starts[i] + width {
                i += 1;
            }
            let mark = if i < starts.len() && col >= starts[i] {
                if Some(starts[i]) == current {
                    " class:search.current"
                } else {
                    " class:search"
                }
            } else {
                ""
            };
            out.push((format!("{style}{mark}"), ch.to_string()));
            col += cell_width(ch);
        }
    }
    out
}

/// One logical line after its link marks were read and the rest of its escapes removed.
struct ParsedLine {
    text: String,
    spans: Vec<LinkSpan>,
}

/// Read the renderer's link marks out of a raw line: the visible text loses every escape, and each registered web
/// address becomes a cell span. A mark whose address the renderer did not make is not a link (`tui.ScreenLog.link_at`).
fn parse_marked_line(raw: &str) -> ParsedLine {
    let mut text = String::new();
    let mut spans: Vec<LinkSpan> = Vec::new();
    let mut active: Option<(String, link::LinkStyle)> = None;
    let mut last = 0usize;
    let mut cell = 0usize;
    for caps in link::marker_pattern().captures_iter(raw) {
        let whole = caps.get(0).expect("the whole match");
        push_parsed_segment(
            &raw[last..whole.start()],
            &mut text,
            &mut spans,
            &mut cell,
            active.as_ref(),
        );
        let parameter = caps.get(1).map(|value| value.as_str()).unwrap_or("");
        let url = caps.get(2).map(|value| value.as_str()).unwrap_or("");
        active = if url.is_empty() || !link::is_registered(url) {
            None
        } else {
            link::parse_marker(parameter, url)
        };
        last = whole.end();
    }
    push_parsed_segment(&raw[last..], &mut text, &mut spans, &mut cell, active.as_ref());
    ParsedLine { text, spans }
}

fn push_parsed_segment(
    segment: &str,
    text: &mut String,
    spans: &mut Vec<LinkSpan>,
    cell: &mut usize,
    active: Option<&(String, link::LinkStyle)>,
) {
    let cleaned = clean_line(segment);
    let width = cells(&cleaned);
    if width == 0 {
        return;
    }
    if let Some((url, style)) = active {
        let start = *cell;
        match spans.last_mut() {
            Some(last) if last.url == *url && last.style == *style && last.end == start => last.end = start + width,
            _ => spans.push(LinkSpan {
                start,
                end: start + width,
                url: url.clone(),
                style: *style,
            }),
        }
    }
    text.push_str(&cleaned);
    *cell += width;
}

/// One wrapped part of a logical line: its text, how it joins the next line, and the character range it covers.
fn divide_range_parts(text: &str, width: usize) -> Vec<(String, Option<Wrap>, usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let breaks = break_positions(text, width);
    let mut out = Vec::new();
    let mut start = 0;
    for at in breaks {
        if at <= start || at >= chars.len() {
            continue;
        }
        let join = if chars[at - 1].is_whitespace() || chars[at].is_whitespace() {
            Wrap::Space
        } else {
            Wrap::Join
        };
        let raw_part: String = chars[start..at].iter().collect();
        out.push((rstrip_end(&raw_part, width), Some(join), start, at));
        start = at;
    }
    let raw_part: String = chars[start..].iter().collect();
    out.push((rstrip_end(&raw_part, width), None, start, chars.len()));
    out
}

/// `fold_with_wraps` plus the link spans of each visual line: the same break positions move each logical span into
/// the part (and after the gutter prefix) it is drawn on.
fn fold_rich(
    raw: Vec<ParsedLine>,
    width: usize,
    gutter: Option<&Gutter>,
) -> (Vec<String>, Vec<Option<Wrap>>, Vec<Vec<LinkSpan>>) {
    let width = width.max(1);
    let available = match gutter {
        Some(g) => width.saturating_sub(g.width()).max(1),
        None => width,
    };
    let mut out = Vec::new();
    let mut wraps = Vec::new();
    let mut links: Vec<Vec<LinkSpan>> = Vec::new();
    let mut first_row = true;
    for line in raw {
        let chars: Vec<char> = line.text.chars().collect();
        let mut cell_at = vec![0usize; chars.len() + 1];
        for (index, ch) in chars.iter().enumerate() {
            cell_at[index + 1] = cell_at[index] + cell_width(*ch);
        }
        let parts = if cells(&line.text) <= available {
            vec![(line.text.clone(), None, 0, chars.len())]
        } else {
            divide_range_parts(&line.text, available)
        };
        for (part, join, start, _end) in parts {
            let body = match gutter {
                Some(_) => part.trim_end(),
                None => part.as_str(),
            };
            let body_width = cells(body);
            let (prefix_cells, visual) = match gutter {
                Some(g) => {
                    let prefix = if first_row { &g.first } else { &g.rest };
                    (g.width(), format!("{prefix}{body}"))
                }
                None => (0, part.clone()),
            };
            let part_start = cell_at.get(start).copied().unwrap_or_else(|| cells(&line.text));
            let mut line_links = Vec::new();
            for span in &line.spans {
                let from = span.start.max(part_start);
                let to = span.end.min(part_start + body_width);
                if from < to {
                    line_links.push(LinkSpan {
                        start: prefix_cells + (from - part_start),
                        end: prefix_cells + (to - part_start),
                        url: span.url.clone(),
                        style: span.style,
                    });
                }
            }
            out.push(visual);
            wraps.push(join);
            links.push(line_links);
            first_row = false;
        }
    }
    (out, wraps, links)
}

/// Fold logical lines to `width` cells, keeping a gutter out of the text's share (`ui.gutter`).
///
/// The logical lines carry no prefix. `gutter()` in the original renders the body into `width - mark.cell_len` and
/// puts `mark` before its first line and `rest` before the others, so that is what happens here.
pub fn fold(raw: Vec<String>, width: usize, gutter: Option<&Gutter>) -> Vec<String> {
    fold_with_wraps(raw, width, gutter).0
}

/// [`fold`] plus the join each visual line contributes to a copy (`None` at the end of a logical line).
fn fold_with_wraps(raw: Vec<String>, width: usize, gutter: Option<&Gutter>) -> (Vec<String>, Vec<Option<Wrap>>) {
    let width = width.max(1);
    let available = match gutter {
        Some(g) => width.saturating_sub(g.width()).max(1),
        None => width,
    };
    let mut out = Vec::new();
    let mut wraps = Vec::new();
    let mut first_row = true;
    for line in raw {
        let parts = if cells(&line) <= available {
            vec![(line, None)]
        } else {
            divide_line_with_wraps(&line, available)
        };
        for (part, join) in parts.iter() {
            match gutter {
                Some(g) => {
                    let prefix = if first_row { &g.first } else { &g.rest };
                    out.push(format!("{prefix}{}", part.trim_end()));
                }
                None => out.push(part.clone()),
            }
            wraps.push(*join);
            first_row = false;
        }
    }
    (out, wraps)
}

/// Fold one line the way rich's `Text.wrap` does: a line that fits is left alone (trailing spaces and all); a longer
/// one is broken at word boundaries and, when a single word is wider than the line, chopped at grapheme boundaries.
pub fn fold_line(line: &str, width: usize, gutter: Option<&Gutter>) -> Vec<String> {
    let width = width.max(1);
    if cells(line) <= width {
        return vec![line.to_string()];
    }
    let available = match gutter {
        Some(g) => width.saturating_sub(g.width()).max(1),
        None => width,
    };
    let mut parts = divide_line(line, available);
    if parts.len() <= 1 && gutter.is_none() {
        return vec![line.to_string()];
    }
    if parts.is_empty() {
        parts.push(String::new());
    }
    let mut out = Vec::with_capacity(parts.len());
    for (i, part) in parts.into_iter().enumerate() {
        match gutter {
            Some(g) => {
                let prefix = if i == 0 { &g.first } else { &g.rest };
                out.push(format!("{prefix}{}", part.trim_end()));
            }
            None => out.push(part),
        }
    }
    out
}

/// rich's `divide_line` (`rich/_wrap.py:26-78`): split `text` into lines no wider than `width` cells.
pub fn divide_line(text: &str, width: usize) -> Vec<String> {
    divide_line_with_wraps(text, width)
        .into_iter()
        .map(|(line, _)| line)
        .collect()
}

/// [`divide_line`] with the join each boundary contributes to a copy: a space at a word boundary, nothing when a
/// single word was chopped. The last part has `None`.
fn divide_line_with_wraps(text: &str, width: usize) -> Vec<(String, Option<Wrap>)> {
    let chars: Vec<char> = text.chars().collect();
    let breaks = break_positions(text, width);
    let mut out = Vec::new();
    let mut start = 0;
    for at in breaks {
        if at <= start || at >= chars.len() {
            continue;
        }
        let join = if chars[at - 1].is_whitespace() || chars[at].is_whitespace() {
            Wrap::Space
        } else {
            Wrap::Join
        };
        out.push((chars[start..at].iter().collect::<String>(), Some(join)));
        start = at;
    }
    out.push((chars[start..].iter().collect(), None));
    out.into_iter()
        .map(|(line, join)| (rstrip_end(&line, width), join))
        .collect()
}

/// rich's `words` (`rich/_wrap.py:12-23`): each word with the whitespace around it.
fn words(text: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        out.push((start, chars[start..i].iter().collect()));
    }
    out
}

fn break_positions(text: &str, width: usize) -> Vec<usize> {
    let mut breaks = Vec::new();
    let mut offset = 0usize;
    for (start, word) in words(text) {
        let word_width = cells(word.trim_end());
        let remaining = width.saturating_sub(offset);
        if remaining >= word_width {
            offset += cells(&word);
        } else if word_width > width {
            let folded = chop_cells(&word, width);
            let mut position = start;
            let last = folded.len().saturating_sub(1);
            for (i, part) in folded.iter().enumerate() {
                if position > 0 {
                    breaks.push(position);
                }
                if i == last {
                    offset = cells(part);
                } else {
                    position += part.chars().count();
                }
            }
        } else if offset > 0 && start > 0 {
            breaks.push(start);
            offset = cells(&word);
        }
    }
    breaks
}

/// rich's `chop_cells` (`rich/cells.py`): split a word into pieces that fit, never inside a wide character.
fn chop_cells(text: &str, width: usize) -> Vec<String> {
    if text.chars().all(|ch| cell_width(ch) <= 1) {
        let chars: Vec<char> = text.chars().collect();
        return chars.chunks(width.max(1)).map(|c| c.iter().collect()).collect();
    }
    let mut out = Vec::new();
    let mut line = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = cell_width(ch);
        if used + w > width && !line.is_empty() {
            out.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push(ch);
        used += w;
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

fn rstrip_end(line: &str, width: usize) -> String {
    if line.chars().count() <= width {
        return line.to_string();
    }
    let excess = line.chars().count() - width;
    let trimmed = line.trim_end();
    if trimmed.chars().count() == line.chars().count() {
        return line.to_string();
    }
    let mut chars: Vec<char> = line.chars().collect();
    let cut = (line.chars().count() - trimmed.chars().count()).min(excess);
    chars.truncate(chars.len() - cut);
    chars.into_iter().collect()
}

/// `ui.clean` (0.1.4, `ui.clean`): text from the model or a command with terminal control sequences removed.
///
/// Written raw, a CSI/OSC sequence acts on the terminal (clears the screen, moves the cursor, sets the clipboard)
/// instead of being read. Newlines and tabs stay: they are layout, not control. Rust's `regex` has no difference from
/// Python's here; the pattern is the source's.
pub fn clean(text: &str) -> String {
    static ESCAPES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let escapes = ESCAPES.get_or_init(|| {
        regex::Regex::new(
            r"\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()][A-Z0-9]|[\x00-\x08\x0b-\x1f\x7f]",
        )
        .expect("the escape regex is valid")
    });
    escapes.replace_all(text, "").into_owned()
}

#[cfg(test)]
mod tests;
