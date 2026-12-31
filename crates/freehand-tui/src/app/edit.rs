//! `impl App` — edit responsibilities.

use super::*;

impl App {
    pub(super) fn char_len(&self) -> usize {
        self.input.chars().count()
    }

    /// The byte offset of character `at`, clamped to the end.
    pub(super) fn byte_at(&self, at: usize) -> usize {
        self.input
            .char_indices()
            .nth(at)
            .map_or(self.input.len(), |(index, _)| index)
    }

    pub(super) fn selected_input(&self) -> Option<String> {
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
    pub(super) fn token_range(&self, start: usize, end: usize) -> (usize, usize) {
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

    pub(super) fn remember(&mut self) {
        if self.undo.len() >= 100 {
            self.undo.remove(0);
        }
        self.undo.push((self.input.clone(), self.cursor));
        self.redo.clear();
    }

    /// `ui.Interactive.paste_image`: Ctrl-V (`pasted=false`) or a paste that brought no text (`pasted=true`). Every
    /// way out says something: a key that seems to do nothing cannot be told from one the terminal never passed on
    /// (0.2.2).
    pub(super) fn paste_image(&mut self, pasted: bool) {
        match self.turn.paste_image_result(pasted) {
            Err(reason) => self.flash(if pasted {
                format!("Nothing to paste: no text on the clipboard, and no image could be read ({reason})")
            } else {
                format!("Could not read the clipboard ({reason})")
            }),
            Ok(Some(image)) if !image.token.is_empty() => {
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
            Ok(Some(_)) => {}
            Ok(None) => {
                // `ui.Interactive.paste_image`: only macOS is told about Cmd+V; elsewhere it would be wrong. A paste
                // that brought no text was Cmd+V, so its hint is not repeated.
                self.flash(if pasted {
                    "Nothing to paste: no text or image on the clipboard"
                } else if cfg!(target_os = "macos") {
                    "No image on the clipboard (Cmd+V pastes text)"
                } else {
                    "No image on the clipboard"
                })
            }
        }
    }

    pub(super) fn insert(&mut self, text: &str) {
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
        self.input_changed();
        self.cursor += text.chars().count();
        self.menu_dismissed = false;
        self.menu_selected = 0;
        self.input_changed();
    }

    pub(super) fn backspace(&mut self) {
        self.input_anchor = None;
        if self.cursor == 0 {
            return;
        }
        self.remember();
        let start = self.byte_at(self.cursor - 1);
        let end = self.byte_at(self.cursor);
        self.input.replace_range(start..end, "");
        self.input_changed();
        self.cursor -= 1;
        self.menu_dismissed = false;
        self.input_changed();
    }

    pub(super) fn delete(&mut self) {
        self.input_anchor = None;
        if self.cursor >= self.char_len() {
            return;
        }
        self.remember();
        let start = self.byte_at(self.cursor);
        let end = self.byte_at(self.cursor + 1);
        self.input.replace_range(start..end, "");
        self.input_changed();
        self.menu_dismissed = false;
        self.input_changed();
    }

    pub(super) fn history_prev(&mut self) {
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
        // Recalled history is file content too: drop control characters and ESC before it enters the input buffer.
        self.input = crate::sanitize::strip_control_chars(&self.history[at]);
        self.input_changed();
        self.cursor = self.char_len();
        self.input_anchor = None;
    }

    pub(super) fn history_next(&mut self) {
        let Some(index) = self.history_at else { return };
        if index + 1 < self.history.len() {
            self.history_at = Some(index + 1);
            self.input = crate::sanitize::strip_control_chars(&self.history[index + 1]);
            self.input_changed();
        } else {
            self.history_at = None;
            self.input = self.draft.clone();
            self.input_changed();
        }
        self.cursor = self.char_len();
        self.input_anchor = None;
    }

    pub(super) fn scroll_page(&mut self, direction: isize) {
        let height = if self.log.height > 0 {
            self.log.height
        } else {
            self.layout.height.saturating_sub(1).max(1)
        };
        self.log.scroll(direction * height as isize);
    }

    // ---- the menu and help ------------------------------------------------------------------------------------- //
}
