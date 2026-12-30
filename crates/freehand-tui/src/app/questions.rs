//! The model's questions in the answer box (`tui.InputArea` 0.2.1, `questions.py`).
//!
//! Kept out of `app.rs` so the behavioural file stays inside its size budget: this holds the drafts one request keeps
//! while its panel is closed, the multi-question form, `←/→`/`Tab` between questions, `F2`/`F3`/Enter, reopening an
//! answered question taken back from the queue, and the question card above the input.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::*;
use crate::log::cells;

/// A pending `request_user_input` request being answered (`tui.InputArea.question` / `answers` / `answer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answering {
    /// The request as `questions.Questions.snapshot` gives it: `{"id", "wait", "questions": [{"title", "options"}]}`.
    pub request: Value,
    /// The drafts so far, one per question of the request, in the order they were asked.
    pub answers: Vec<String>,
    /// The question in view (`tui.InputArea.at`).
    pub at: usize,
    /// The buffer for the question in view (`tui.InputArea.answer`); always equal to `answers[at]`.
    pub text: String,
    /// Caret position in characters inside `text` (`Buffer.cursor_position`).
    pub cursor: usize,
}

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

/// `tui.pad`: pad with spaces to `width` cells, measuring wide characters.
fn pad_cells(text: &str, width: usize) -> String {
    let used = cells(text);
    format!("{text}{}", " ".repeat(width.saturating_sub(used)))
}

fn question_list(request: &Value) -> Vec<Value> {
    request
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn request_id(request: &Value) -> String {
    request.get("id").and_then(Value::as_str).unwrap_or("").to_string()
}

fn options_of(question: &Value) -> Vec<String> {
    question
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| option.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

impl App {
    /// Hand the answer box the outbox its answers are delivered through (`ui.Interactive.send_answer`).
    pub fn attach_answer_outbox(&mut self, outbox: Arc<Mutex<VecDeque<String>>>) {
        self.answer_outbox = Some(outbox);
    }

    /// `ui.Interactive.send_answer`: an answer sent while the model works waits for the next turn; otherwise it starts
    /// one, shown as the person's message (and read by the renderer as the answer to its question).
    pub(crate) fn send_answer_message(&mut self, text: &str) {
        if self.busy {
            self.queued.push_back(text.to_string());
        } else {
            self.start_turn_with(text, text);
        }
    }

    /// Drain messages the question box handed back on this tick (it may be called from any thread).
    pub(crate) fn drain_answer_outbox(&mut self) {
        let Some(outbox) = self.answer_outbox.clone() else {
            return;
        };
        let mut texts = Vec::new();
        if let Ok(mut guard) = outbox.lock() {
            texts.extend(guard.drain(..));
        }
        for text in texts {
            self.send_answer_message(&text);
        }
    }

    /// `tui.InputArea._pending_questions`: the open requests, the ones that do not block the model first.
    pub fn pending_questions(&self) -> Vec<Value> {
        self.questions
            .as_ref()
            .map(|questions| questions.snapshot())
            .unwrap_or_default()
    }

    /// `tui.InputArea._drafts`: the drafts for *request*. Leaving the panel keeps them; another request starts empty,
    /// or with what was answered when its reply was taken back.
    fn drafts_for(&mut self, request: &Value) -> (String, Vec<String>, usize) {
        let id = request_id(request);
        let count = question_list(request).len();
        if let Some(answering) = &self.answering {
            if request_id(&answering.request) == id && answering.answers.len() == count {
                return (id, answering.answers.clone(), answering.at);
            }
        }
        if let Some((cached, answers, at)) = &self.answer_memory {
            if *cached == id && answers.len() == count {
                return (id.clone(), answers.clone(), *at);
            }
        }
        let mut drafts = vec![String::new(); count];
        if let Some(saved) = request.get("draft").and_then(Value::as_array) {
            for (index, item) in saved.iter().enumerate().take(count) {
                if let Some(text) = item.as_str() {
                    drafts[index] = text.to_string();
                }
            }
        }
        self.answer_memory = Some((id.clone(), drafts.clone(), 0));
        (id, drafts, 0)
    }

    /// `tui.InputArea._answer_changed`: store the buffer and tell the box whether this request's form has text.
    fn answer_changed(&mut self) {
        let Some((index, text)) = self
            .answering
            .as_ref()
            .map(|answering| (answering.at, answering.text.clone()))
        else {
            return;
        };
        let (id, active) = {
            let Some(answering) = self.answering.as_mut() else {
                return;
            };
            if index < answering.answers.len() {
                answering.answers[index] = text;
            }
            let active = answering.answers.iter().any(|text| !text.trim().is_empty());
            (request_id(&answering.request), active)
        };
        if let Some(questions) = self.questions.as_ref() {
            questions.draft(&id, active);
        }
        if let Some(answering) = self.answering.as_ref() {
            self.answer_memory = Some((id, answering.answers.clone(), answering.at));
        }
    }

    /// `tui.InputArea._sync_question`, run before every frame: the question in view may have been answered or expired
    /// on another thread, in which case the box closes and the message input comes back.
    pub(crate) fn sync_question(&mut self) {
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        let key = request_id(&answering.request);
        let found = self
            .pending_questions()
            .into_iter()
            .find(|request| request_id(request) == key);
        match found {
            Some(request) => {
                if let Some(answering) = self.answering.as_mut() {
                    answering.request = request;
                }
            }
            None => self.close_question(),
        }
    }

    /// F2: open the first pending request's answer box (`tui.InputArea._bindings`, filter=typing).
    pub(super) fn open_question(&mut self) {
        let Some(request) = self.pending_questions().into_iter().next() else {
            return;
        };
        self.open_request(request);
    }

    fn open_request(&mut self, request: Value) {
        let (id, answers, at) = self.drafts_for(&request);
        let count = answers.len();
        let at = if count == 0 { 0 } else { at.min(count - 1) };
        let text = answers.get(at).cloned().unwrap_or_default();
        let cursor = text.chars().count();
        let active = answers.iter().any(|text| !text.trim().is_empty());
        self.answering = Some(Answering {
            request,
            answers,
            at,
            text,
            cursor,
        });
        self.answer_memory = self
            .answering
            .as_ref()
            .map(|answering| (id.clone(), answering.answers.clone(), answering.at));
        if let Some(questions) = self.questions.as_ref() {
            questions.draft(&id, active);
        }
    }

    /// `tui.InputArea._close_question`: back to the message input, keeping the drafts for the next F2.
    pub(super) fn close_question(&mut self) {
        if let Some(answering) = &self.answering {
            self.answer_memory = Some((request_id(&answering.request), answering.answers.clone(), answering.at));
        }
        self.answering = None;
    }

    fn show_question(&mut self, index: usize) {
        let Some(answering) = self.answering.as_mut() else {
            return;
        };
        if index >= answering.answers.len() {
            return;
        }
        answering.at = index;
        answering.text = answering.answers[index].clone();
        answering.cursor = answering.text.chars().count();
        self.answer_changed();
    }

    /// `tui.InputArea._picked`: the line holds nothing the person typed (empty, or one of the options).
    fn picked(&self) -> bool {
        let Some(answering) = self.answering.as_ref() else {
            return true;
        };
        if answering.text.is_empty() {
            return true;
        }
        question_list(&answering.request)
            .get(answering.at)
            .map(|question| options_of(question).contains(&answering.text))
            .unwrap_or(false)
    }

    /// ↑ / ↓ in the answer box: the option before or after the one typed, wrapping round (`tui.InputArea._bindings`).
    fn answer_option(&mut self, step: isize) {
        let options = {
            let Some(answering) = self.answering.as_ref() else {
                return;
            };
            let Some(question) = question_list(&answering.request).get(answering.at).cloned() else {
                return;
            };
            options_of(&question)
        };
        if options.is_empty() {
            return;
        }
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        // Nothing typed yet: ↓ starts at the first option, ↑ at the last (`pos = -1 if step == 1 else 0`).
        let pos = match options.iter().position(|option| *option == answering.text) {
            Some(at) => at as isize,
            None if step == 1 => -1,
            None => 0,
        };
        let next = (pos + step).rem_euclid(options.len() as isize) as usize;
        let text = options[next].clone();
        if let Some(answering) = self.answering.as_mut() {
            answering.cursor = text.chars().count();
            answering.text = text;
        }
        self.answer_changed();
    }

    /// Enter (take this answer) or F3 (skip the whole request) in the answer box (`tui.InputArea._bindings`).
    pub(super) fn confirm_answer(&mut self, skip: bool) {
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        if !skip {
            if answering.text.trim().is_empty() {
                // `self.flash("Choose or type an answer; F3 skips the request")`
                self.flash("Choose or type an answer; F3 skips the request");
                return;
            }
            let count = answering.answers.len();
            let at = answering.at;
            if count > 0 {
                // The next question without an answer, the earlier ones last.
                let left = (1..count)
                    .map(|step| (at + step) % count)
                    .find(|index| answering.answers[*index].trim().is_empty());
                if let Some(next) = left {
                    self.show_question(next);
                    return;
                }
            }
        }
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        let id = request_id(&answering.request);
        let answers: Vec<String> = answering
            .answers
            .iter()
            .map(|answer| answer.trim().to_string())
            .collect();
        let outcome = match self.questions.as_ref() {
            Some(questions) => questions.answer(&id, if skip { None } else { Some(&answers) }),
            None => Ok(()),
        };
        if let Err(reason) = outcome {
            // `Questions.answer` raises when the request went away or an answer was empty: it is said, not fatal.
            self.flash(reason);
        }
        self.answer_memory = None;
        self.answering = None;
    }

    fn replace_answer(&mut self, edit: impl FnOnce(&str, usize) -> (String, usize)) {
        let Some(answering) = self.answering.as_mut() else {
            return;
        };
        let (text, cursor) = edit(&answering.text, answering.cursor);
        answering.text = text;
        answering.cursor = cursor;
        self.answer_changed();
    }

    /// The answer row and the caret column: the placeholder when empty, else the buffer with its caret at `cursor`.
    pub(super) fn answer_row(&self) -> (String, usize) {
        let Some(answering) = self.answering.as_ref() else {
            return (String::new(), 0);
        };
        if answering.text.is_empty() {
            let choices = question_list(&answering.request)
                .get(answering.at)
                .map(|question| !options_of(question).is_empty())
                .unwrap_or(false);
            let placeholder = if choices {
                "Choose above, or type your own answer"
            } else {
                "Type your answer"
            };
            return (format!(" › {placeholder}"), 3);
        }
        let before: String = answering.text.chars().take(answering.cursor).collect();
        (format!(" › {}", answering.text), 3 + cells(&before))
    }

    /// `tui.InputArea._question_text`: the card above the input area while a question waits, and the active
    /// question, its options, the offers of earlier questions and the keys that end it.
    pub fn question_prompt(&mut self) -> Vec<String> {
        let pending = self.pending_questions();
        if pending.is_empty() {
            return Vec::new();
        }
        let request = match &self.answering {
            Some(answering) => answering.request.clone(),
            None => pending[0].clone(),
        };
        let (_id, drafts, at) = self.drafts_for(&request);
        let questions = question_list(&request);
        if questions.is_empty() {
            return Vec::new();
        }
        let at = at.min(questions.len() - 1);
        let question = &questions[at];
        let opened = self.answering.is_some();
        let width = self.width().saturating_sub(4).max(16);
        let typed: Vec<String> = drafts.iter().map(|draft| draft.trim().to_string()).collect();
        let mut head = String::from(" ◆ Question for you");
        if questions.len() > 1 {
            let cells_text: Vec<String> = (0..questions.len())
                .map(|index| {
                    format!(
                        " {}{} ",
                        index + 1,
                        if typed.get(index).is_some_and(|text| !text.is_empty()) {
                            " ✓"
                        } else {
                            ""
                        }
                    )
                })
                .collect();
            let joined = cells_text.concat();
            if cells(&joined) + 18 <= width {
                head.push_str("  ");
                head.push_str(&joined);
            } else {
                head.push_str(&format!("  {} of {}", at + 1, questions.len()));
            }
        }
        if !opened {
            let used = cells(&head);
            for hint in [" · F2 to answer", " · F2"] {
                if used + hint.len() <= width + 3 {
                    head.push_str(hint);
                    break;
                }
            }
        }
        let mut out = vec![head];
        let title = question.get("title").and_then(Value::as_str).unwrap_or("");
        let mut lines: Vec<String> = Vec::new();
        for part in title.lines() {
            if part.is_empty() {
                lines.push(String::new());
            } else {
                lines.extend(wrap_cells(part, width));
            }
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        if !opened && lines.len() > 3 {
            let mut shown = lines[..2].to_vec();
            shown.push(fit(&format!("{} …", lines[2]), width));
            lines = shown;
        }
        for line in lines {
            out.push(format!("   {line}"));
        }
        if !opened {
            return out;
        }
        let options = options_of(question);
        let has_options = !options.is_empty();
        if has_options {
            out.push(String::new());
        }
        let text = self
            .answering
            .as_ref()
            .map(|answering| answering.text.clone())
            .unwrap_or_default();
        for option in &options {
            let selected = text == *option;
            let mut wrapped = wrap_cells(option, width.saturating_sub(2).max(1));
            if wrapped.is_empty() {
                wrapped.push(String::new());
            }
            let first = wrapped.remove(0);
            if selected {
                out.push(format!("   ❯ {}", pad_cells(&first, width.saturating_sub(2))));
            } else {
                out.push(format!("     {first}"));
            }
            for line in wrapped {
                if selected {
                    out.push(pad_cells(&format!("     {line}"), width + 3));
                } else {
                    out.push(format!("     {line}"));
                }
            }
        }
        let left = (0..questions.len()).any(|index| index != at && typed[index].is_empty());
        let keys: [Option<(&str, &str, &str)>; 5] = [
            if questions.len() > 1 {
                Some(("←→ question", "←→", "←→"))
            } else {
                None
            },
            if has_options {
                Some(("↑↓ choose or type your own", "↑↓ or type", "↑↓"))
            } else {
                Some(("type your answer", "type", "type"))
            },
            if left {
                Some(("enter next", "enter next", "enter next"))
            } else {
                Some(("enter send", "enter send", "enter send"))
            },
            if questions.len() > 1 {
                Some(("f3 skip all", "f3 skip", "f3 skip"))
            } else {
                Some(("f3 skip", "f3 skip", "f3 skip"))
            },
            Some(("esc back", "esc", "esc")),
        ];
        let hints: Vec<String> = (0..3)
            .map(|length| {
                keys.iter()
                    .flatten()
                    .map(|key| [key.0, key.1, key.2][length])
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .collect();
        let hint = hints
            .iter()
            .find(|hint| cells(hint) <= width)
            .cloned()
            .unwrap_or_else(|| fit(&hints[2], width));
        out.push(String::new());
        out.push(String::new());
        out.push(format!("   {hint}"));
        out
    }

    /// Keys while the answer box is open. `Some` when the action belonged to the box, `None` for the keys upstream
    /// leaves ungated (Ctrl-O, Ctrl-L, PgUp/PgDn, a redraw), which the message loop still answers.
    pub(super) fn answer_key(&mut self, action: &Action) -> Option<Option<i32>> {
        match action {
            Action::Insert(text) => {
                let text = text.clone();
                self.replace_answer(|current, cursor| {
                    let at: usize = current
                        .char_indices()
                        .nth(cursor)
                        .map(|(index, _)| index)
                        .unwrap_or(current.len());
                    let mut next = current.to_string();
                    next.insert_str(at, &text);
                    (next, cursor + text.chars().count())
                });
                Some(None)
            }
            // A bracketed paste into the answer box loses its line breaks, as upstream's does (`data.replace("\n", " ")`).
            Action::Paste(text) => {
                let text = text.replace('\n', " ");
                self.replace_answer(|current, cursor| {
                    let at: usize = current
                        .char_indices()
                        .nth(cursor)
                        .map(|(index, _)| index)
                        .unwrap_or(current.len());
                    let mut next = current.to_string();
                    next.insert_str(at, &text);
                    (next, cursor + text.chars().count())
                });
                Some(None)
            }
            Action::Backspace => {
                self.replace_answer(|current, cursor| {
                    let chars: Vec<char> = current.chars().collect();
                    if cursor == 0 || cursor > chars.len() {
                        return (current.to_string(), cursor);
                    }
                    let mut next: String = chars[..cursor - 1].iter().collect();
                    next.extend(&chars[cursor..]);
                    (next, cursor - 1)
                });
                Some(None)
            }
            Action::Delete => {
                self.replace_answer(|current, cursor| {
                    let chars: Vec<char> = current.chars().collect();
                    if cursor >= chars.len() {
                        return (current.to_string(), cursor);
                    }
                    let mut next: String = chars[..cursor].iter().collect();
                    next.extend(&chars[cursor + 1..]);
                    (next, cursor)
                });
                Some(None)
            }
            // An arrow moves between the questions unless it has somewhere to go in what the person typed.
            Action::MoveLeft => {
                let at_start = self.answering.as_ref().is_none_or(|answering| answering.cursor == 0);
                if self.picked() || at_start {
                    let index = self.answering.as_ref().map_or(0, |answering| answering.at);
                    if index > 0 {
                        self.show_question(index - 1);
                    }
                } else if let Some(answering) = self.answering.as_mut() {
                    answering.cursor -= 1;
                }
                Some(None)
            }
            Action::MoveRight => {
                let at_end = self
                    .answering
                    .as_ref()
                    .is_none_or(|answering| answering.cursor >= answering.text.chars().count());
                if self.picked() || at_end {
                    if let Some(answering) = self.answering.as_ref() {
                        if answering.at + 1 < answering.answers.len() {
                            let next = answering.at + 1;
                            self.show_question(next);
                        }
                    }
                } else if let Some(answering) = self.answering.as_mut() {
                    answering.cursor += 1;
                }
                Some(None)
            }
            Action::MoveHome => {
                if let Some(answering) = self.answering.as_mut() {
                    answering.cursor = 0;
                }
                Some(None)
            }
            Action::MoveEnd => {
                if let Some(answering) = self.answering.as_mut() {
                    answering.cursor = answering.text.chars().count();
                }
                Some(None)
            }
            Action::NextList => {
                if let Some(answering) = self.answering.as_ref() {
                    let next = answering.at + 1;
                    if next < answering.answers.len() {
                        self.show_question(next);
                    }
                }
                Some(None)
            }
            Action::PrevList => {
                if let Some(answering) = self.answering.as_ref() {
                    if answering.at > 0 {
                        let prev = answering.at - 1;
                        self.show_question(prev);
                    }
                }
                Some(None)
            }
            Action::AnswerConfirm => {
                self.confirm_answer(false);
                Some(None)
            }
            Action::SkipQuestion => {
                self.confirm_answer(true);
                Some(None)
            }
            Action::AnswerPrev => {
                self.answer_option(-1);
                Some(None)
            }
            Action::AnswerNext => {
                self.answer_option(1);
                Some(None)
            }
            Action::CloseQuestion | Action::OpenQuestion => {
                self.close_question();
                Some(None)
            }
            _ => None,
        }
    }

    /// ↑ while the model works (`ui.Interactive.take_back`): a queued answer goes back to its question (reopened
    /// with its draft) instead of into the input.
    pub(super) fn take_back(&mut self) {
        let Some(text) = self.queued.pop_back() else {
            self.flash("Nothing is queued");
            return;
        };
        if let Some(questions) = self.questions.clone() {
            if questions.reopen(&text) {
                let request = self
                    .pending_questions()
                    .into_iter()
                    .find(|request| request.get("draft").is_some_and(|draft| !draft.is_null()));
                if let Some(request) = request {
                    self.answer_memory = None;
                    self.answering = None;
                    self.open_request(request);
                }
                return;
            }
        }
        self.input = text;
        self.cursor = self.char_len();
        self.input_anchor = None;
        self.history_at = None;
        self.menu_dismissed = false;
    }
}
