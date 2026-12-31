//! `impl App` — frame responsibilities.

use super::*;

impl App {
    pub fn frame(&mut self) -> Vec<String> {
        // A width that changed without `resize` still has to re-wrap before the viewport is taken.
        let width = self.layout.width;
        if self.log.width != width {
            self.with_renderer(move |renderer| renderer.set_width(width));
        }
        self.sync_question();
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
        // The pending `request_user_input` question sits above the input area (closed card), or takes its place
        // while open (`_question_text` 0.2.2). A picker takes the whole area's place and draws neither.
        let qview = if asking { None } else { Some(self.question_view()) };
        let prompt = qview.as_ref().map(|view| view.lines.clone()).unwrap_or_default();
        let answering = self.answering.is_some();
        let mut typed = Vec::new();
        let mut input_cursor_at: Option<(usize, usize)> = None;
        self.input_cursor = None;
        if answering {
            // The open dialog draws its own row to type on inside `prompt`.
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
        let log_top = self.log.top;
        let links: Vec<Vec<crate::link::LinkSpan>> = (0..view.len())
            .map(|index| self.log.links.get(log_top + index).cloned().unwrap_or_default())
            .collect();
        let mut lines = self.painted_log(&view, &links);
        let prompt_row = lines.len() + menu.len() + help.len() + stage_lines.len();
        if let Some(view) = &qview {
            if view.lines.is_empty() {
                self.question_area = None;
                self.question_hits.clear();
            } else {
                self.question_area = Some((prompt_row, prompt_row + view.lines.len()));
                self.question_hits = view
                    .hits
                    .iter()
                    .map(|hit| questions::QuestionHit {
                        row: hit.row + prompt_row,
                        start: hit.start,
                        end: hit.end,
                        action: hit.action,
                    })
                    .collect();
                if let Some((relative_row, col)) = view.cursor {
                    self.input_cursor = Some((prompt_row + relative_row, col.min(width.saturating_sub(1))));
                }
            }
        } else {
            self.question_area = None;
            self.question_hits.clear();
        }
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
    pub(super) fn status_row(&self) -> Vec<String> {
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
    pub(super) fn footer_state(&self) -> FooterState {
        let status = self.session.status();
        let model = if status.model.is_empty() {
            "freehand".to_string()
        } else {
            status.model.clone()
        };
        let mut state = FooterState::new(model, self.session.effort());
        state.hint = if self.answering.is_some() {
            // `tui.InputArea._hints` 0.2.2: the answer key returns to the message.
            let label = questions::answer_key_label(&self.answer_key);
            Hint::answering_key(&label)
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
}
