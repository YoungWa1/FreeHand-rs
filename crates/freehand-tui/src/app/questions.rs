//! The model's questions in the answer box (`tui.InputArea` 0.2.1 and 0.2.2, `questions.py`).
//!
//! Kept out of `app.rs` so the behavioural file stays inside its size budget: drafts across requests, the
//! multi-question card, numbered choices, the row to type on, the review page, the configurable answer key,
//! `←/→`/Tab between questions and pages, clicks on the card, reopening an answered question taken back from the
//! queue, and the card above the input while the keys stay in the draft.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::*;
use crate::input::Key;
use crate::log::cells;

/// Seconds a key in the draft must rest before a question may take the keyboard (`tui.TYPING_PAUSE`).
pub const TYPING_PAUSE: Duration = Duration::from_secs(1);

/// A pending `request_user_input` request being answered (`tui.InputArea.question` / `answers` / `answer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answering {
    /// The request as `questions.Questions.snapshot` gives it: `{"id", "wait", "questions": [{"title", "options"}]}`.
    pub request: Value,
    /// The answers so far, one per question of the request, in the order they were asked.
    pub answers: Vec<String>,
    /// The question in view (`tui.InputArea.at`); it equals `answers.len()` on the review page.
    pub at: usize,
    /// The row to type an answer on: the own text, empty while a choice is highlighted.
    pub text: String,
    /// Caret position in characters inside `text` (`Buffer.cursor_position`).
    pub cursor: usize,
    /// The highlighted row of each question: a choice, or the one to type on (`tui.InputArea.focus`, 0.2.2).
    pub focus: Vec<usize>,
    /// On the review page: Submit (`0`) or Cancel (`1`) (`tui.InputArea.submit_row`, 0.2.2).
    pub submit_row: usize,
}

/// The drafts kept while the card is closed (`tui.InputArea.answers_for` / `answers` / `at` / `focus`, 0.2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnswerMemory {
    pub id: String,
    pub answers: Vec<String>,
    pub at: usize,
    pub focus: Vec<usize>,
    pub submit_row: usize,
}

/// What a click on the question card does (`ui.Md`/`tui._click` handlers in `_question_text`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuestionAction {
    /// Open the card on question *index* (default: the question in view).
    Open { index: Option<usize>, row: Option<usize> },
    /// Switch to a question or the review page.
    Tab(usize),
    /// A choice, from the list or the closed card.
    Choose(usize),
    /// Highlight the row to type on.
    FocusTyping,
    /// Enter: confirm the highlighted row or answer.
    Confirm,
    /// Esc / the esc hint: skip the whole request.
    Skip,
    /// The review page's Submit or Cancel row.
    SubmitRow(usize),
}

/// One clickable cell range on a question prompt line, relative to the prompt block.
#[derive(Debug, Clone)]
pub(crate) struct QuestionHit {
    pub row: usize,
    pub start: usize,
    pub end: usize,
    pub action: QuestionAction,
}

/// The drawn question block: its lines, the clickable parts, and where the typing caret goes when the row to type
/// on has the keys (relative to the block).
pub(crate) struct QuestionView {
    pub lines: Vec<String>,
    pub hits: Vec<QuestionHit>,
    pub cursor: Option<(usize, usize)>,
}

/// `tui.parse_key`: a shortcut from the settings as a key, or `None` for one that is not a function key or Ctrl
/// with a letter.
pub fn parse_answer_key(name: Option<&Value>) -> Option<Key> {
    let text = name.and_then(Value::as_str)?;
    let text = text.trim().to_lowercase().replace('+', "-");
    if let Some(number) = text.strip_prefix('f') {
        if let Ok(index) = number.parse::<u32>() {
            if number.len() <= 2
                && number.chars().all(|ch| ch.is_ascii_digit())
                && !number.starts_with('0')
                && (1..=24).contains(&index)
                && text != "f3"
            {
                return Some(Key::new(format!("f{index}")));
            }
        }
        return None;
    }
    for prefix in ["ctrl-", "control-", "c-"] {
        if let Some(letter) = text.strip_prefix(prefix) {
            if letter.len() == 1 {
                let ch = letter.chars().next()?;
                if ch.is_ascii_lowercase() && !"mijhcd".contains(ch) {
                    return Some(Key::with_ctrl(letter));
                }
            }
            return None;
        }
    }
    None
}

/// `tui.key_label`: how a configured answer key is spelled to the person (`F4`, `Ctrl-Y`).
pub fn answer_key_label(key: &Key) -> String {
    if key.ctrl {
        format!("Ctrl-{}", key.name.to_uppercase())
    } else {
        key.name.to_uppercase()
    }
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

fn row_for(question: &Value, text: &str) -> usize {
    let choices = options_of(question);
    if choices.iter().any(|choice| choice == text) {
        choices.iter().position(|choice| choice == text).unwrap_or(0)
    } else if !text.trim().is_empty() {
        choices.len()
    } else {
        0
    }
}

mod view;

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
    fn drafts_for(&mut self, request: &Value) -> (String, Vec<String>, usize, Vec<usize>, usize) {
        let id = request_id(request);
        let questions = question_list(request);
        let count = questions.len();
        if let Some(answering) = self.answering.as_ref() {
            if request_id(&answering.request) == id && answering.answers.len() == count {
                return (
                    id,
                    answering.answers.clone(),
                    answering.at,
                    answering.focus.clone(),
                    answering.submit_row,
                );
            }
        }
        if let Some(memory) = &self.answer_memory {
            if memory.id == id && memory.answers.len() == count {
                return (
                    memory.id.clone(),
                    memory.answers.clone(),
                    memory.at,
                    memory.focus.clone(),
                    memory.submit_row,
                );
            }
        }
        let mut answers = vec![String::new(); count];
        if let Some(saved) = request.get("draft").and_then(Value::as_array) {
            for (index, item) in saved.iter().enumerate().take(count) {
                if let Some(text) = item.as_str() {
                    answers[index] = text.to_string();
                }
            }
        }
        let focus: Vec<usize> = (0..count)
            .map(|index| row_for(&questions[index], &answers[index]))
            .collect();
        self.answer_memory = Some(AnswerMemory {
            id: id.clone(),
            answers: answers.clone(),
            at: 0,
            focus: focus.clone(),
            submit_row: 0,
        });
        (id, answers, 0, focus, 0)
    }

    fn save_memory(&mut self) {
        if let Some(answering) = self.answering.as_ref() {
            self.answer_memory = Some(AnswerMemory {
                id: request_id(&answering.request),
                answers: answering.answers.clone(),
                at: answering.at,
                focus: answering.focus.clone(),
                submit_row: answering.submit_row,
            });
        }
    }

    /// `tui.InputArea._drafted`: tell the box whether this request's form has text.
    fn drafted(&mut self) {
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        let active = answering.answers.iter().any(|text| !text.trim().is_empty());
        let id = request_id(&answering.request);
        if let Some(questions) = self.questions.as_ref() {
            questions.draft(&id, active);
        }
        self.save_memory();
    }

    /// `tui.InputArea._answer_changed`: typing is an answer of its own; a chosen answer leaves the line empty.
    fn answer_changed(&mut self) {
        let Some((at, text, choices)) = self.answering.as_ref().map(|answering| {
            let choices = question_list(&answering.request)
                .get(answering.at)
                .map(options_of)
                .unwrap_or_default();
            (answering.at, answering.text.clone(), choices)
        }) else {
            return;
        };
        if at >= self.answering.as_ref().map(|a| a.answers.len()).unwrap_or(0) {
            return;
        }
        if let Some(answering) = self.answering.as_mut() {
            if !text.is_empty() {
                answering.focus[at] = choices.len();
                answering.answers[at] = text;
            } else if !choices.contains(&answering.answers[at]) {
                answering.answers[at].clear();
            }
        }
        self.drafted();
    }

    fn reviewing(&self) -> bool {
        self.answering
            .as_ref()
            .is_some_and(|answering| answering.at >= answering.answers.len())
    }

    fn typing_row(&self) -> bool {
        let Some(answering) = self.answering.as_ref() else {
            return false;
        };
        if answering.at >= answering.answers.len() {
            return false;
        }
        let choices = question_list(&answering.request)
            .get(answering.at)
            .map(|question| options_of(question).len())
            .unwrap_or(0);
        answering.focus.get(answering.at).copied().unwrap_or(0) == choices
    }

    /// `tui.InputArea._sync_question`, run before every frame: a vanished request closes its dialog, and a waiting
    /// one opens by itself once the draft has rested for `TYPING_PAUSE` (0.2.2). Returns whether the dialog changed.
    pub(crate) fn sync_question(&mut self) -> bool {
        if let Some(answering) = self.answering.as_ref() {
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
                    return false;
                }
                None => {
                    self.answering = None;
                    return true;
                }
            }
        }
        if self.asking.is_some() || self.finding.is_active() {
            return false;
        }
        let pending = self.pending_questions();
        let Some(request) = pending.into_iter().next() else {
            return false;
        };
        if self.question_left.as_deref() == Some(request_id(&request).as_str()) {
            return false;
        }
        let rested = self.typed_at.is_none_or(|at| at.elapsed() >= TYPING_PAUSE);
        if !rested {
            return false;
        }
        self.open_request(request, None, None);
        true
    }

    /// The configured answer key opens the first pending request (from the draft) or leaves the dialog for it.
    pub(super) fn open_question(&mut self) {
        if self.answering.is_some() {
            self.leave_question();
            return;
        }
        let Some(request) = self.pending_questions().into_iter().next() else {
            return;
        };
        self.open_request(request, None, None);
    }

    fn open_request(&mut self, request: Value, index: Option<usize>, row: Option<usize>) {
        let questions = question_list(&request);
        let count = questions.len();
        // Load what is remembered for this request without touching a dialog that is not open.
        let answering = self.answering.take();
        let (id, answers, at, focus, submit_row) = self.drafts_for(&request);
        self.answering = answering;
        let at = if count == 0 {
            0
        } else if let Some(index) = index {
            index.min(count)
        } else if row.is_some() {
            // A click on the closed card is about the question it draws, even after leaving the review page.
            at.min(count - 1)
        } else {
            at.min(count)
        };
        let answering = Answering {
            request,
            answers,
            at,
            text: String::new(),
            cursor: 0,
            focus: if focus.len() == count { focus } else { vec![0; count] },
            submit_row,
        };
        self.answering = Some(answering);
        self.show_question_position(at);
        if let Some(row) = row {
            if !self.reviewing() {
                if let Some(answering) = self.answering.as_mut() {
                    if let Some(slot) = answering.focus.get_mut(answering.at) {
                        *slot = row;
                    }
                }
            }
        }
        let _ = id;
        self.save_memory();
    }

    /// `tui.InputArea._show_question`: move to a question or to the review page, bringing back its answer.
    fn show_question_position(&mut self, index: usize) {
        let Some(count) = self.answering.as_ref().map(|answering| answering.answers.len()) else {
            return;
        };
        if index > count {
            return;
        }
        let choices = self
            .answering
            .as_ref()
            .and_then(|answering| question_list(&answering.request).get(index).map(options_of))
            .unwrap_or_default();
        let Some(answering) = self.answering.as_mut() else {
            return;
        };
        answering.at = index;
        if index >= count {
            answering.submit_row = 0;
            answering.text.clear();
            answering.cursor = 0;
        } else {
            let text = answering.answers[index].clone();
            if !text.trim().is_empty() {
                if let Some(slot) = answering.focus.get_mut(index) {
                    *slot = row_for(&question_list(&answering.request)[index], &text);
                }
            }
            let own = if choices.iter().any(|choice| choice == &text) {
                String::new()
            } else {
                text
            };
            answering.cursor = own.chars().count();
            answering.text = own;
        }
        self.save_memory();
    }

    fn show_question(&mut self, index: usize) {
        self.show_question_position(index);
    }

    /// Leave the dialog for the draft, keeping the request on its card and the answers (`_leave_question`, 0.2.2).
    fn leave_question(&mut self) {
        if let Some(answering) = self.answering.as_ref() {
            self.question_left = Some(request_id(&answering.request));
        }
        self.save_memory();
        self.answering = None;
    }

    fn choices(&self) -> Vec<String> {
        self.answering
            .as_ref()
            .and_then(|answering| question_list(&answering.request).get(answering.at).map(options_of))
            .unwrap_or_default()
    }

    fn pick(&mut self, row: usize) {
        if self.reviewing() {
            return;
        }
        if let Some(answering) = self.answering.as_mut() {
            if let Some(slot) = answering.focus.get_mut(answering.at) {
                *slot = row;
            }
        }
        if row < self.choices().len() {
            self.confirm();
        }
    }

    fn digit(&mut self, number: usize) {
        if self.reviewing() {
            if number == 1 || number == 2 {
                if let Some(answering) = self.answering.as_mut() {
                    answering.submit_row = number - 1;
                }
                self.confirm();
            }
            return;
        }
        let choices = self.choices().len();
        if number >= 1 && number <= choices + 1 {
            self.pick(number - 1);
        }
    }

    /// `tui.InputArea._confirm`: Enter answers with the highlighted choice or the typed text.
    fn confirm(&mut self) {
        if self.reviewing() {
            let submit = self
                .answering
                .as_ref()
                .map(|answering| answering.submit_row)
                .unwrap_or(0);
            if submit == 0 {
                self.send_answers();
            } else {
                self.reply(None);
            }
            return;
        }
        let Some((at, choices, row, text)) = self.answering.as_ref().map(|answering| {
            (
                answering.at,
                question_list(&answering.request)
                    .get(answering.at)
                    .map(options_of)
                    .unwrap_or_default(),
                answering.focus.get(answering.at).copied().unwrap_or(0),
                answering.text.clone(),
            )
        }) else {
            return;
        };
        if row < choices.len() {
            let chosen = choices[row].clone();
            if let Some(answering) = self.answering.as_mut() {
                answering.answers[at] = chosen;
                answering.text.clear();
                answering.cursor = 0;
                if let Some(slot) = answering.focus.get_mut(at) {
                    *slot = row;
                }
            }
            self.drafted();
        } else if !text.trim().is_empty() {
            if let Some(answering) = self.answering.as_mut() {
                answering.answers[at] = text;
                if let Some(slot) = answering.focus.get_mut(at) {
                    *slot = choices.len();
                }
            }
            self.drafted();
        } else {
            self.flash("Type an answer, or press esc to cancel");
            return;
        }
        let count = self.answering.as_ref().map(|a| a.answers.len()).unwrap_or(0);
        if count == 1 {
            self.send_answers();
        } else {
            self.show_question(at + 1);
        }
    }

    fn send_answers(&mut self) {
        let Some(answers) = self.answering.as_ref().map(|a| a.answers.clone()) else {
            return;
        };
        let missing: Vec<usize> = answers
            .iter()
            .enumerate()
            .filter(|(_, text)| text.trim().is_empty())
            .map(|(index, _)| index)
            .collect();
        if let Some(first) = missing.first() {
            self.flash("Answer every question first, or press esc to cancel");
            self.show_question(*first);
            return;
        }
        let answers: Vec<String> = answers.into_iter().map(|answer| answer.trim().to_string()).collect();
        self.reply(Some(answers));
    }

    fn reply(&mut self, answers: Option<Vec<String>>) {
        let Some(id) = self.answering.as_ref().map(|a| request_id(&a.request)) else {
            return;
        };
        let outcome = match self.questions.as_ref() {
            Some(questions) => questions.answer(&id, answers.as_deref()),
            None => Ok(()),
        };
        if let Err(reason) = outcome {
            // `Questions.answer` raises when the request went away or an answer was empty: it is said, not fatal.
            self.flash(reason);
        }
        self.answer_memory = None;
        self.answering = None;
    }

    fn answer_option(&mut self, step: isize) {
        let Some(answering) = self.answering.as_mut() else {
            return;
        };
        if answering.at >= answering.answers.len() {
            answering.submit_row = ((answering.submit_row as isize + step).rem_euclid(2)) as usize;
            return;
        }
        let choices = question_list(&answering.request)
            .get(answering.at)
            .map(|question| options_of(question).len())
            .unwrap_or(0);
        let current = answering.focus.get(answering.at).copied().unwrap_or(0) as isize;
        let next = (current + step).rem_euclid((choices + 1) as isize) as usize;
        if let Some(slot) = answering.focus.get_mut(answering.at) {
            *slot = next;
        }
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

    fn switch_page(&mut self, step: isize) {
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        let count = answering.answers.len();
        let pages = count + usize::from(count > 1);
        let index = answering.at as isize + step;
        if index >= 0 && (index as usize) < pages {
            self.show_question(index as usize);
        }
    }

    fn insert_answer_text(&mut self, text: &str) {
        let Some(answering) = self.answering.as_ref() else {
            return;
        };
        if answering.at >= answering.answers.len() {
            return;
        }
        let choices = question_list(&answering.request)
            .get(answering.at)
            .map(|question| options_of(question).len())
            .unwrap_or(0);
        if let Some(slot) = self.answering.as_mut().and_then(|a| a.focus.get_mut(a.at)) {
            *slot = choices;
        }
        self.replace_answer(|current, cursor| {
            let at: usize = current
                .char_indices()
                .nth(cursor)
                .map(|(index, _)| index)
                .unwrap_or(current.len());
            let mut next = current.to_string();
            next.insert_str(at, text);
            (next, cursor + text.chars().count())
        });
    }

    /// Keys while the dialog is open (`tui.InputArea._bindings` 0.2.2). `Some` when the action belonged to the
    /// dialog, `None` for the keys upstream leaves ungated (Ctrl-O, Ctrl-L, PgUp/PgDn).
    pub(super) fn answer_key(&mut self, action: &Action) -> Option<Option<i32>> {
        match action {
            Action::Insert(text) => {
                if self.reviewing() {
                    return Some(None);
                }
                if self.typing_row() {
                    let text = text.clone();
                    self.insert_answer_text(&text);
                } else if text.chars().count() == 1 {
                    if let Some(digit) = text.chars().next().and_then(|ch| ch.to_digit(10)) {
                        if (1..=9).contains(&digit) {
                            self.digit(digit as usize);
                        }
                    }
                }
                Some(None)
            }
            Action::Paste(text) => {
                if self.reviewing() || self.answering.as_ref().is_none_or(|a| a.at >= a.answers.len()) {
                    return Some(None);
                }
                let text = text.replace('\n', " ");
                self.insert_answer_text(&text);
                Some(None)
            }
            Action::Backspace => {
                if self.typing_row() {
                    self.replace_answer(|current, cursor| {
                        let chars: Vec<char> = current.chars().collect();
                        if cursor == 0 || cursor > chars.len() {
                            return (current.to_string(), cursor);
                        }
                        let mut next: String = chars[..cursor - 1].iter().collect();
                        next.extend(&chars[cursor..]);
                        (next, cursor - 1)
                    });
                }
                Some(None)
            }
            Action::Delete => {
                if self.typing_row() {
                    self.replace_answer(|current, cursor| {
                        let chars: Vec<char> = current.chars().collect();
                        if cursor >= chars.len() {
                            return (current.to_string(), cursor);
                        }
                        let mut next: String = chars[..cursor].iter().collect();
                        next.extend(&chars[cursor + 1..]);
                        (next, cursor)
                    });
                }
                Some(None)
            }
            Action::MoveLeft => {
                if self.typing_row() {
                    let cursor = self.answering.as_ref().map(|a| a.cursor).unwrap_or(0);
                    if cursor > 0 {
                        self.replace_answer(|current, cursor| (current.to_string(), cursor - 1));
                        return Some(None);
                    }
                }
                self.switch_page(-1);
                Some(None)
            }
            Action::MoveRight => {
                if self.typing_row() {
                    let (cursor, len) = self
                        .answering
                        .as_ref()
                        .map(|a| (a.cursor, a.text.chars().count()))
                        .unwrap_or((0, 0));
                    if cursor < len {
                        self.replace_answer(|current, cursor| (current.to_string(), cursor + 1));
                        return Some(None);
                    }
                }
                self.switch_page(1);
                Some(None)
            }
            Action::MoveHome => {
                if self.typing_row() {
                    if let Some(answering) = self.answering.as_mut() {
                        answering.cursor = 0;
                    }
                }
                Some(None)
            }
            Action::MoveEnd => {
                if self.typing_row() {
                    if let Some(answering) = self.answering.as_mut() {
                        answering.cursor = answering.text.chars().count();
                    }
                }
                Some(None)
            }
            Action::NextList => {
                self.switch_page(1);
                Some(None)
            }
            Action::PrevList => {
                self.switch_page(-1);
                Some(None)
            }
            Action::AnswerConfirm => {
                self.confirm();
                Some(None)
            }
            Action::SkipQuestion => {
                self.reply(None);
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
                self.leave_question();
                Some(None)
            }
            _ => None,
        }
    }

    /// Apply a click on the card/dialog at frame row *row*, cell *col*. Returns whether the click belonged to it.
    pub(crate) fn question_click(&mut self, row: usize, col: usize) -> bool {
        let Some((area_start, area_end)) = self.question_area else {
            return false;
        };
        if row < area_start || row >= area_end {
            return false;
        }
        let Some((row, col)) = row.checked_sub(area_start).map(|r| (r, col)) else {
            return false;
        };
        let Some(hit) = self
            .question_hits
            .iter()
            .find(|hit| hit.row == row && hit.start <= col && col < hit.end)
            .map(|hit| hit.action)
        else {
            // Anywhere on a card that is not open opens it; an open dialog ignores a click on its frame.
            if self.answering.is_none() {
                let pending = self.pending_questions();
                if let Some(request) = pending.into_iter().next() {
                    self.open_request(request, None, None);
                    return true;
                }
            }
            return false;
        };
        match hit {
            QuestionAction::Open { index, row } => {
                if self.answering.is_none() {
                    let pending = self.pending_questions();
                    if let Some(request) = pending.into_iter().next() {
                        self.open_request(request, index, row);
                    }
                }
            }
            QuestionAction::Tab(index) => {
                if self.answering.is_some() {
                    self.show_question(index);
                } else {
                    let pending = self.pending_questions();
                    if let Some(request) = pending.into_iter().next() {
                        self.open_request(request, Some(index), None);
                    }
                }
            }
            QuestionAction::Choose(index) => {
                if self.answering.is_some() {
                    self.pick(index);
                } else {
                    let pending = self.pending_questions();
                    if let Some(request) = pending.into_iter().next() {
                        self.open_request(request, None, Some(index));
                    }
                    self.pick(index);
                }
            }
            QuestionAction::FocusTyping => {
                if self.answering.is_some() {
                    let choices = self.choices().len();
                    if let Some(answering) = self.answering.as_mut() {
                        if let Some(slot) = answering.focus.get_mut(answering.at) {
                            *slot = choices;
                        }
                    }
                } else {
                    let pending = self.pending_questions();
                    if let Some(request) = pending.into_iter().next() {
                        let choices = question_list(&request)
                            .first()
                            .map(options_of)
                            .map(|options| options.len())
                            .unwrap_or(0);
                        self.open_request(request, None, Some(choices));
                    }
                }
            }
            QuestionAction::Confirm => {
                self.confirm();
            }
            QuestionAction::Skip => {
                self.reply(None);
            }
            QuestionAction::SubmitRow(row) => {
                if let Some(answering) = self.answering.as_mut() {
                    answering.submit_row = row;
                }
                self.confirm();
            }
        }
        true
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
                    self.open_request(request, None, None);
                }
                return;
            }
        }
        self.input = text;
        self.cursor = self.char_len();
        self.input_anchor = None;
        self.history_at = None;
        self.menu_dismissed = false;
        self.input_changed();
    }
}
