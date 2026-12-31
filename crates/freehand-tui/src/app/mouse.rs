//! `impl App` — mouse responsibilities.

use super::*;

impl App {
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

    /// The button came up: a click (no drag, not a word) on a link or the question card acts; otherwise the text the
    /// selection covers is ready for the clipboard (`tui.py:copy`).
    pub fn mouse_release(&mut self, row: usize, col: usize) -> Option<String> {
        let pos = crate::selection::Pos { row, col };
        let click = self.selection.as_ref().is_some_and(|selection| {
            selection.pressed && !selection.word && selection.anchor == pos && selection.cursor == pos
        });
        let selection = self.selection.as_mut()?;
        selection.drag(pos);
        let _ = selection.release();
        if click {
            if self.question_click(row, col) {
                self.selection = None;
                return None;
            }
            if let Some(url) = self.link_at(row, col) {
                self.selection = None;
                self.follow_link(&url);
                return None;
            }
        }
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
}
