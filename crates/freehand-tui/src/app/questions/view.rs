use super::*;

/// `tui.wrap`: `text` in lines of at most `width` cells, cut where a word is wider than a line.
pub(crate) fn wrap_cells(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for part in text.split(' ') {
        let mut word = part.to_string();
        while cells(&word) > width {
            let used = cells(&line) + usize::from(!line.is_empty());
            let room = width.saturating_sub(used);
            let (head, rest) = if room > 0 {
                let mut head = String::new();
                let mut taken = 0usize;
                let mut by = 0usize;
                for ch in word.chars() {
                    let w = crate::log::cell_width(ch);
                    if taken + w > room {
                        break;
                    }
                    head.push(ch);
                    taken += w;
                    by += ch.len_utf8();
                }
                (head, word[by..].to_string())
            } else {
                (String::new(), word.clone())
            };
            if !line.is_empty() && !head.is_empty() {
                line.push(' ');
            }
            line.push_str(&head);
            lines.push(std::mem::take(&mut line));
            word = rest;
        }
        if !line.is_empty() && cells(&line) + 1 + cells(&word) > width {
            lines.push(std::mem::take(&mut line));
            line = word;
        } else if line.is_empty() {
            line = word;
        } else {
            line.push(' ');
            line.push_str(&word);
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The cell offset of byte position *at* in *line* (`cells` of the prefix).
fn cell_at_byte(line: &str, at: usize) -> usize {
    cells(&line[..at.min(line.len())])
}

impl App {
    /// How many choices the closed card lists before it is opened (`_passing_rows`, 0.2.2).
    fn passing_rows(&self) -> usize {
        let rows = self.layout.height;
        if rows >= 24 {
            6
        } else if rows >= 16 {
            3
        } else {
            0
        }
    }

    /// The card or dialog drawn for a pending question (`_question_text`, 0.2.2).
    pub(crate) fn question_view(&mut self) -> QuestionView {
        let pending = self.pending_questions();
        if pending.is_empty() {
            return QuestionView {
                lines: Vec::new(),
                hits: Vec::new(),
                cursor: None,
            };
        }
        let opened = self.answering.is_some();
        let request = match &self.answering {
            Some(answering) => answering.request.clone(),
            None => pending[0].clone(),
        };
        let (_id, drafts, at_saved, focus, submit_row) = self.drafts_for(&request);
        let questions = question_list(&request);
        if questions.is_empty() {
            return QuestionView {
                lines: Vec::new(),
                hits: Vec::new(),
                cursor: None,
            };
        }
        let several = questions.len() > 1;
        let at = if opened {
            self.answering.as_ref().map(|a| a.at).unwrap_or(at_saved)
        } else {
            at_saved.min(questions.len() - 1)
        };
        let review = opened && at >= questions.len();
        let total = self.width().max(24);
        let width = total.saturating_sub(8).max(8);
        let typed: Vec<String> = drafts.iter().map(|draft| draft.trim().to_string()).collect();
        let focus_at = focus.get(at).copied().unwrap_or(0);

        let name = if review {
            "Review your answers".to_string()
        } else if several {
            format!("Question {} of {}", at + 1, questions.len())
        } else {
            "Question".to_string()
        };
        let mut dots: Vec<String> = Vec::new();
        if several {
            for (index, text) in typed.iter().enumerate() {
                let mark = if index == at {
                    "●"
                } else if !text.is_empty() {
                    "✔"
                } else {
                    "○"
                };
                dots.push(mark.to_string());
            }
            if cells(&name) + 2 * dots.len() + 10 > total {
                dots.clear();
            }
        }
        let mut lines: Vec<String> = Vec::new();
        let mut hits: Vec<QuestionHit> = Vec::new();
        let fill = total
            .saturating_sub(cells(&name))
            .saturating_sub(2 * dots.len())
            .saturating_sub(9);
        let mut top = format!("╭─ ◆ {name} {} ", "─".repeat(fill));
        for (index, dot) in dots.iter().enumerate() {
            let start = cells(&top);
            top.push_str(dot);
            top.push(' ');
            hits.push(QuestionHit {
                row: 0,
                start,
                end: start + cells(dot),
                action: QuestionAction::Tab(index),
            });
        }
        top.push_str("─╮");
        lines.push(top);

        // The body: one entry per framed row, with hits at body columns.
        let mut body: Vec<String> = Vec::new();
        let mut body_hits: Vec<(usize, usize, usize, QuestionAction)> = Vec::new();
        let mut cursor_body: Option<(usize, usize)> = None;
        let mut listed: Vec<String> = Vec::new();
        if review {
            for (index, question) in questions.iter().enumerate() {
                let title = question
                    .get("title")
                    .and_then(Value::as_str)
                    .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let row = body.len();
                let title_line = format!("  {}", fit(&title, width));
                body.push(title_line);
                body_hits.push((row, 0, total, QuestionAction::Tab(index)));
                let answer = typed.get(index).cloned().unwrap_or_default();
                let row = body.len();
                let (line, _filled) = if answer.is_empty() {
                    ("  → not answered yet".to_string(), false)
                } else {
                    (format!("  → {}", fit(&answer, width.saturating_sub(4))), true)
                };
                body.push(line);
                body_hits.push((row, 0, total, QuestionAction::Tab(index)));
                body.push(String::new());
            }
            for (row_index, label) in ["Submit answers", "Cancel"].iter().enumerate() {
                let selected = submit_row == row_index;
                let row = body.len();
                let line = format!("{}{}", if selected { "  ❯ " } else { "    " }, label);
                body.push(line);
                body_hits.push((row, 0, total, QuestionAction::SubmitRow(row_index)));
            }
        } else {
            let question = &questions[at];
            let title = question.get("title").and_then(Value::as_str).unwrap_or("");
            let mut title_lines: Vec<String> = Vec::new();
            for part in title.lines() {
                if part.is_empty() {
                    title_lines.push(String::new());
                } else {
                    title_lines.extend(wrap_cells(part, width));
                }
            }
            if title_lines.is_empty() {
                title_lines.push(String::new());
            }
            if !opened && title_lines.len() > 3 {
                let third = fit(&format!("{} …", title_lines[2]), width);
                title_lines.truncate(2);
                title_lines.push(third);
            }
            for line in title_lines {
                body.push(format!("  {line}"));
            }
            let options = options_of(question);
            let limit = self.passing_rows();
            listed = if opened {
                options.clone()
            } else {
                options.iter().take(limit).cloned().collect()
            };
            if !listed.is_empty() {
                body.push(String::new());
            }
            let mut last_choice_row = None;
            for (index, text) in listed.iter().enumerate() {
                let selected = opened && index == focus_at;
                let chosen = drafts.get(at).is_some_and(|draft| draft == text);
                let number = format!("{}. ", index + 1);
                let wrapped = wrap_cells(text, width.saturating_sub(number.chars().count() + 2).max(8));
                let (first, more) = wrapped
                    .split_first()
                    .map(|(a, b)| (a.clone(), b.to_vec()))
                    .unwrap_or_default();
                let row = body.len();
                let prefix = if selected { "  ❯ " } else { "    " };
                let mut line = format!("{prefix}{number}{first}");
                if chosen {
                    line.push_str(" ✔");
                }
                body.push(line);
                body_hits.push((row, 0, total, QuestionAction::Choose(index)));
                last_choice_row = Some(row);
                for extra in more {
                    let row = body.len();
                    body.push(format!(
                        "{}{}{extra}",
                        " ".repeat(4),
                        " ".repeat(number.chars().count())
                    ));
                    body_hits.push((row, 0, total, QuestionAction::Choose(index)));
                }
            }
            let _ = last_choice_row;
            if !opened {
                if !listed.is_empty() && listed.len() < options.len() {
                    body.push(format!("    +{} more", options.len() - listed.len()));
                }
                if !listed.is_empty() || options.is_empty() {
                    let own = typed.get(at).cloned().unwrap_or_default();
                    let own = if options.iter().any(|option| option == &own) {
                        String::new()
                    } else {
                        own
                    };
                    let number = if options.is_empty() {
                        String::new()
                    } else {
                        format!("{}. ", options.len() + 1)
                    };
                    let label = if !own.is_empty() {
                        own.clone()
                    } else if options.is_empty() {
                        "Type your answer".to_string()
                    } else {
                        "Type something else".to_string()
                    };
                    let row = body.len();
                    let mut line = format!("    {number}{}", fit(&label, width.saturating_sub(6).max(8)));
                    if !own.is_empty() {
                        line.push_str(" ✔");
                    }
                    body.push(line);
                    body_hits.push((
                        row,
                        0,
                        total,
                        QuestionAction::Open {
                            index: None,
                            row: Some(options.len()),
                        },
                    ));
                }
            } else {
                if options.is_empty() {
                    body.push(String::new());
                }
                let typing_focus = focus_at == options.len();
                let answer_text = self
                    .answering
                    .as_ref()
                    .map(|answering| answering.text.clone())
                    .unwrap_or_default();
                let number = if options.is_empty() {
                    String::new()
                } else {
                    format!("{}. ", options.len() + 1)
                };
                let label = if !answer_text.is_empty() {
                    answer_text.clone()
                } else if options.is_empty() {
                    "Type your answer".to_string()
                } else {
                    "Type something else".to_string()
                };
                let prefix = if typing_focus { "  ❯ " } else { "    " };
                let row = body.len();
                let mut line = format!("{prefix}{number}{}", fit(&label, width.saturating_sub(6).max(8)));
                if !typing_focus && !answer_text.is_empty() {
                    line.push_str(" ✔");
                }
                body.push(line);
                body_hits.push((row, 0, total, QuestionAction::FocusTyping));
                if typing_focus {
                    let cursor_chars = self.answering.as_ref().map(|answering| answering.cursor).unwrap_or(0);
                    let before: String = answer_text.chars().take(cursor_chars).collect();
                    let col = cells(prefix) + cells(&number) + cells(&before);
                    cursor_body = Some((row, col));
                }
            }
        }

        // Frame each body row between the two sides, and shift the body's hits by the left border.
        let body_offset = lines.len();
        let body_row_count = body.len();
        for (offset, row_text) in body.into_iter().enumerate() {
            let used = cells(&row_text);
            let pad = total.saturating_sub(2 + used);
            let line = format!("│{row_text}{}│", " ".repeat(pad));
            lines.push(line);
            for (row, start, end, action) in &body_hits {
                if *row == offset {
                    hits.push(QuestionHit {
                        row: body_offset + offset,
                        start: start.saturating_add(1).min(total),
                        end: end.saturating_add(1).min(total),
                        action: *action,
                    });
                }
            }
        }
        let cursor = cursor_body.map(|(row, col)| (body_offset + row, col + 1));

        let answer_key_label = answer_key_label(&self.answer_key);
        if !opened {
            let hint = format!(
                "{answer_key_label} to answer{}",
                if listed.is_empty() { "" } else { " · or click a choice" }
            );
            let hint = fit(&hint, total.saturating_sub(6).max(1));
            lines.push(format!("│{}│", " ".repeat(total.saturating_sub(2))));
            let dashes = total.saturating_sub(cells(&hint) + 5);
            lines.push(format!("╰─ {hint} {}╯", "─".repeat(dashes)));
        } else {
            // The lower edge of the open dialog, with what the keys do (`_question_foot`).
            let typing = self.typing_row() && !review;
            let switch: Vec<(&str, &str)> = if self.answering.as_ref().is_some_and(|a| a.answers.len() > 1) {
                vec![(if typing { "tab" } else { "←→" }, "question")]
            } else {
                Vec::new()
            };
            let act = ("enter", if typing { "confirm" } else { "select" });
            let move_ = ("↑↓", "move");
            let leave = ("esc", "skip all");
            let candidates: Vec<Vec<(&str, &str)>> = vec![
                [&[act, move_][..], &switch, &[leave]].concat(),
                [&[act][..], &switch, &[leave]].concat(),
                vec![act, leave],
                vec![(act.0, ""), (leave.0, "")],
            ];
            let limit = total.saturating_sub(6);
            let keys = candidates
                .into_iter()
                .find(|keys| {
                    let used: usize = keys
                        .iter()
                        .map(|(key, label)| cells(key) + if label.is_empty() { 0 } else { 1 + cells(label) })
                        .sum();
                    used + 3 * keys.len().saturating_sub(1) <= limit
                })
                .unwrap_or_else(|| vec![(act.0, ""), (leave.0, "")]);
            let hint = keys
                .iter()
                .map(|(key, label)| {
                    if label.is_empty() {
                        key.to_string()
                    } else {
                        format!("{key} {label}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" · ");
            lines.push(format!("│{}│", " ".repeat(total.saturating_sub(2))));
            let edge_row = lines.len();
            let dashes = total.saturating_sub(cells(&hint) + 5);
            let edge = format!("╰─ {hint} {}╯", "─".repeat(dashes));
            for (needle, action) in [("enter", QuestionAction::Confirm), ("esc", QuestionAction::Skip)] {
                if let Some(at) = edge.find(needle) {
                    let start = cell_at_byte(&edge, at);
                    // Include the key's label up to the next separator, so a click on "enter confirm" works.
                    let rest = &edge[at..];
                    let until = rest.find(" · ").unwrap_or(rest.len());
                    let end = start + cells(&rest[..until]);
                    hits.push(QuestionHit {
                        row: edge_row,
                        start,
                        end,
                        action,
                    });
                }
            }
            lines.push(edge);
        }
        let _ = body_row_count;
        QuestionView { lines, hits, cursor }
    }

    /// The question card or dialog as plain lines (`tui.InputArea._question_text`).
    pub fn question_prompt(&mut self) -> Vec<String> {
        self.question_view().lines
    }
}
