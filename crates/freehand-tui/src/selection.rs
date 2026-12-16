//! Mouse selection over the drawn frame (`tui.ScreenLog.to_mark`, tui.ScreenLog.press).
//!
//! The frame is a grid of cells, but a line's *text* starts after the gutter (the thread's `│`, a message's `›`) and
//! may carry colour escapes. A selection is therefore stored as cell positions and turned into text by measuring each
//! line the same way the renderer laid it out: strip the gutter, count display cells, ignore escapes.
//!
//! Upstream joins the lines rich wrapped and marks where it did (`WRAP_SPACE`/`WRAP_JOIN`); this port keeps the same
//! information beside the rendered lines in `LogState::wraps`, so a copy can join them without invisible markers.

/// A cell in the drawn frame: `row` is the frame line, `col` a display column from the left edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}

/// Where a drag started and where it is now. Both ends are inclusive cells; a press and release on one cell selects
/// nothing (`tui.py:_ordered`), a double click sets [`Selection::word`] and keeps the one-cell selection.
#[derive(Clone, Copy, Debug, Default)]
pub struct Selection {
    pub anchor: Pos,
    pub cursor: Pos,
    pub pressed: bool,
    pub word: bool,
}

impl Selection {
    /// A press: the drag starts here, on no text yet (`tui.py:press`).
    pub fn press(&mut self, pos: Pos) {
        self.anchor = pos;
        self.cursor = pos;
        self.pressed = true;
        self.word = false;
    }

    /// A drag while the button is held.
    pub fn drag(&mut self, pos: Pos) {
        if self.pressed {
            self.cursor = pos;
        }
    }

    /// The viewport moved one line under a drag at an edge: rows that stayed on screen are one row lower (or
    /// higher), so both ends follow. Clamped at the top.
    pub fn shift_rows(&mut self, delta: isize) {
        let shift = |row: usize| -> usize {
            if delta >= 0 {
                row.saturating_add(delta as usize)
            } else {
                row.saturating_sub(delta.unsigned_abs())
            }
        };
        self.anchor.row = shift(self.anchor.row);
        self.cursor.row = shift(self.cursor.row);
    }

    /// The button came up: the selection stays, and this is what a copy would take.
    pub fn release(&mut self) -> Option<(Pos, Pos)> {
        self.pressed = false;
        self.ordered()
    }

    /// A double click: the word under the cell, kept as a one-line selection (`tui.py:press`'s WORD branch,
    /// `WORD = [\w./~:@%+=-]+`).
    pub fn select_word(&mut self, pos: Pos, line: &str) {
        let (plain, start) = measure(line);
        let is_word =
            |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '/' | '~' | ':' | '@' | '%' | '+' | '=' | '-');
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut cell = 0usize;
        let mut begin: Option<usize> = None;
        for ch in plain.chars() {
            let width = cell_width(ch);
            if cell >= start {
                if is_word(ch) {
                    begin.get_or_insert(cell);
                } else if let Some(from) = begin.take() {
                    ranges.push((from, cell));
                }
            }
            cell += width;
        }
        if let Some(from) = begin.take() {
            ranges.push((from, cell));
        }
        match ranges.into_iter().find(|(from, to)| *from <= pos.col && pos.col < *to) {
            Some((from, to)) => {
                self.anchor = Pos {
                    row: pos.row,
                    col: from,
                };
                self.cursor = Pos {
                    row: pos.row,
                    col: to.saturating_sub(1),
                };
                self.word = true;
                self.pressed = false;
            }
            None => self.press(pos),
        }
    }

    /// The cells a copy takes: from the first cell up to the cell after the last.
    pub fn ordered(&self) -> Option<(Pos, Pos)> {
        if self.anchor == self.cursor && !self.word {
            return None;
        }
        let (first, last) = if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        };
        Some((
            first,
            Pos {
                row: last.row,
                col: last.col + 1,
            },
        ))
    }
}

/// Display width of one character: the same rule the renderer uses (East Asian wide and emoji are 2 cells).
pub fn cell_width(ch: char) -> usize {
    let code = ch as u32;
    if code == 0 {
        return 0;
    }
    // Combining marks take no cell of their own.
    if (0x0300..=0x036f).contains(&code) || (0x1ab0..=0x1aff).contains(&code) || (0x20d0..=0x20ff).contains(&code) {
        return 0;
    }
    if (0x1100..=0x115f).contains(&code)
        || (0x2e80..=0xa4cf).contains(&code)
        || (0xac00..=0xd7a3).contains(&code)
        || (0xf900..=0xfaff).contains(&code)
        || (0xfe30..=0xfe4f).contains(&code)
        || (0xff00..=0xff60).contains(&code)
        || (0xffe0..=0xffe6).contains(&code)
        || (0x1f300..=0x1f64f).contains(&code)
        || (0x1f900..=0x1f9ff).contains(&code)
        || (0x20000..=0x3fffd).contains(&code)
    {
        return 2;
    }
    1
}

/// The gutter's width in cells, or 0 when the line is not a threaded one.
///
/// `GUTTER = ^ (?:[├╰]─ |│ {0,2}|› )` (`tui.GUTTER`), with 0.1.5's `› ` (no space before it).
fn gutter_width(line: &str) -> usize {
    let mut chars = line.chars();
    if chars.next() != Some(' ') {
        return 0;
    }
    match chars.next() {
        Some('›') => 3, // " › "
        Some('├') | Some('╰') => {
            let rest: String = chars.take(2).collect();
            if rest == "─ " {
                4
            } else {
                0
            }
        }
        Some('│') => {
            let mut width = 2; // " │"
            for ch in chars.take(2) {
                if ch == ' ' {
                    width += 1;
                } else {
                    break;
                }
            }
            width
        }
        _ => 0,
    }
}

/// The text a line shows and the cell its text starts on, with colour escapes removed.
pub fn measure(line: &str) -> (String, usize) {
    let plain = strip_ansi(line);
    (plain.clone(), gutter_width(&plain))
}

/// Remove CSI/OSC sequences so cell counting sees only the characters a person sees.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for ch in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '\x07' {
                        break;
                    }
                    if ch == '\x1b' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    out
}

/// The cells `from..to` of one measured line, right-trimmed. A wide character half inside the range is dropped, the
/// way a terminal cannot show half of one.
fn slice_cells(text: &str, from: usize, to: usize) -> String {
    let mut out = String::new();
    let mut cell = 0usize;
    for ch in text.chars() {
        let width = cell_width(ch);
        if width == 0 {
            continue;
        }
        if cell >= to {
            break;
        }
        if cell >= from {
            if cell + width > to {
                break;
            }
            out.push(ch);
        }
        cell += width;
    }
    out
}

/// `textwrap.dedent` over the selected lines (`tui.py`: the copy is dedented when it spans more than one line).
fn dedent(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() <= 1 {
        return text.to_string();
    }
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    if indent == 0 {
        return text.to_string();
    }
    lines
        .iter()
        .map(|line| {
            if line.len() >= indent {
                &line[indent..]
            } else {
                line.trim_start()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text a selection takes from the frame (`tui.py:copy`): each line's own text, never the gutter beside it.
pub fn extract(frame: &[String], selection: &Selection) -> String {
    extract_with_wraps(frame, selection, &[])
}

/// [`extract`] with the wrap metadata `LogState` keeps alongside its lines. A visual line that rich wrapped is
/// joined to the next one with a space at a word boundary, or with nothing when a single word was chopped
/// (`tui.wrap`).
pub fn extract_with_wraps(frame: &[String], selection: &Selection, wraps: &[Option<crate::log::Wrap>]) -> String {
    let Some((first, last)) = selection.ordered() else {
        return String::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut join: Option<crate::log::Wrap> = None;
    for row in first.row..=last.row {
        let Some(line) = frame.get(row) else { break };
        let (plain, start) = measure(line);
        let from = if row == first.row { first.col.max(start) } else { start };
        let to = if row == last.row { last.col } else { usize::MAX };
        let mut text = slice_cells(&plain, from, to);
        text = text.trim_end().to_string();
        if let Some(last_text) = out.last_mut() {
            if let Some(wrap) = join {
                if wrap == crate::log::Wrap::Space {
                    last_text.push(' ');
                }
                last_text.push_str(text.trim_start());
            } else {
                out.push(text);
            }
        } else {
            out.push(text);
        }
        join = wraps.get(row).copied().flatten();
    }
    dedent(&out.join("\n"))
}

/// Insert inverse video over the selected cells, so the person sees what a release would copy.
///
/// The escapes already in the line are kept: the highlight is added at cell boundaries, not by re-rendering the line.
pub fn highlight(line: &str, from: usize, to: usize) -> String {
    if to <= from {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut cell = 0usize;
    let mut open = false;
    let mut chars = line.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if ch == '\x1b' {
            // Copy the whole escape untouched.
            out.push(ch);
            match chars.peek().map(|(_, ch)| *ch) {
                Some('[') => {
                    // The introducer itself is not a final byte.
                    if let Some((_, ch)) = chars.next() {
                        out.push(ch);
                    }
                    for (_, ch) in chars.by_ref() {
                        out.push(ch);
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for (_, ch) in chars.by_ref() {
                        out.push(ch);
                        if ch == '\x07' {
                            break;
                        }
                    }
                }
                Some(other) => {
                    out.push(other);
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        let width = cell_width(ch);
        if !open && cell >= from && cell < to {
            out.push_str("\x1b[7m");
            open = true;
        }
        if open && cell >= to {
            out.push_str("\x1b[27m");
            open = false;
        }
        out.push(ch);
        let _ = index;
        cell += width;
    }
    if open {
        out.push_str("\x1b[27m");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Vec<String> {
        vec![
            " › what is going on".to_string(),
            " │ the answer is here".to_string(),
            " │ second line".to_string(),
            "   plain tail".to_string(),
        ]
    }

    #[test]
    fn a_click_selects_nothing_but_a_drag_does() {
        let mut sel = Selection {
            anchor: Pos { row: 0, col: 3 },
            cursor: Pos { row: 0, col: 3 },
            pressed: false,
            word: false,
        };
        assert_eq!(sel.ordered(), None);
        sel.select_word(Pos { row: 0, col: 3 }, " › what is going on");
        assert_eq!(sel.ordered(), Some((Pos { row: 0, col: 3 }, Pos { row: 0, col: 7 })));
    }

    #[test]
    fn the_gutter_is_not_copied() {
        let sel = Selection {
            anchor: Pos { row: 1, col: 0 },
            cursor: Pos { row: 1, col: 999 },
            pressed: true,
            word: false,
        };
        let text = extract(&frame(), &sel);
        assert_eq!(text, "the answer is here");
    }

    #[test]
    fn a_multi_line_copy_joins_lines_and_is_dedented() {
        let sel = Selection {
            anchor: Pos { row: 2, col: 0 },
            cursor: Pos { row: 3, col: 12 },
            pressed: true,
            word: false,
        };
        let text = extract(&frame(), &sel);
        assert_eq!(text, "second line\n   plain tail");
    }

    #[test]
    fn a_drag_at_an_edge_moves_both_selection_ends_with_the_viewport() {
        let mut sel = Selection {
            anchor: Pos { row: 5, col: 0 },
            cursor: Pos { row: 2, col: 3 },
            pressed: true,
            word: false,
        };
        sel.shift_rows(1);
        assert_eq!(sel.anchor.row, 6);
        assert_eq!(sel.cursor.row, 3);
        sel.shift_rows(-2);
        assert_eq!(sel.anchor.row, 4);
        assert_eq!(sel.cursor.row, 1);
        sel.shift_rows(-10);
        assert_eq!(sel.anchor.row, 0);
        assert_eq!(sel.cursor.row, 0);
    }

    #[test]
    fn a_wrapped_line_is_joined_the_way_rich_wrapped_it() {
        let frame = vec![" › the answer".to_string(), " │ continues here".to_string()];
        let sel = Selection {
            anchor: Pos { row: 0, col: 0 },
            cursor: Pos { row: 1, col: 99 },
            pressed: true,
            word: false,
        };
        assert_eq!(
            extract_with_wraps(&frame, &sel, &[Some(crate::log::Wrap::Space), None],),
            "the answer continues here"
        );
        let chopped = extract_with_wraps(&frame, &sel, &[Some(crate::log::Wrap::Join), None]);
        assert_eq!(chopped, "the answercontinues here");
    }

    #[test]
    fn a_partial_line_starts_where_the_drag_does() {
        let sel = Selection {
            anchor: Pos { row: 1, col: 3 },
            cursor: Pos { row: 1, col: 8 },
            pressed: true,
            word: false,
        };
        assert_eq!(extract(&frame(), &sel), "the an");
    }

    #[test]
    fn highlight_wraps_only_the_selected_cells() {
        let painted = " \u{1b}[38;2;1;2;3m│\u{1b}[0m body";
        let out = highlight(painted, 2, 6);
        assert!(out.contains("\u{1b}[7m") && out.contains("\u{1b}[27m"), "{out:?}");
        // The escape that was already there is untouched, and no character was lost.
        assert!(out.contains("\u{1b}[38;2;1;2;3m"));
        assert_eq!(strip_ansi(&out), strip_ansi(painted));
    }
}
