//! `impl App` — keys responsibilities.

use super::*;

impl App {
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
                if text.is_empty() {
                    // 0.2.2: a terminal's own paste key (Cmd+V) sends the clipboard's text, and a copied screenshot
                    // has none — that paste attaches the clipboard image or says why not (`on_paste("")`).
                    self.paste_image(true);
                    return None;
                }
                // Pasted text is untrusted: drop C0 controls and ESC so no escape sequence enters the buffer or a
                // paste body (the frame cleaner is the second line of defence at the output boundary).
                let text = crate::sanitize::strip_control_chars(&text);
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
                    self.input_changed();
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
                        self.input_changed();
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
                    self.input_changed();
                    self.cursor = cursor.min(self.char_len());
                    self.menu_dismissed = false;
                }
                None
            }
            Action::Redo => {
                if let Some((text, cursor)) = self.redo.pop() {
                    self.undo.push((std::mem::take(&mut self.input), self.cursor));
                    self.input = text;
                    self.input_changed();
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
                    self.input_changed();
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
                self.input_changed();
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
                    self.input_changed();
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
                self.input_changed();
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
                self.take_back();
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
                self.input_changed();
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
                        self.input_changed();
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
                self.paste_image(false);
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
}
