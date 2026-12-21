//! Modal questions: the interface's half of upstream `tui.select` / `tui.ask` / `tui.secret`.
//!
//! A slash command is one synchronous function, but a picker needs the person at the keyboard. The seam is a small
//! value instead of a callback: [`Question`] is what the command wants to know, [`Answer`] is what came back, and
//! [`Interaction`] is the queue both ends pass it through. A command that asks gets `None` when the interface has
//! not answered yet; the interface takes the question, waits for a key, and re-runs the same command line with the
//! answer queued. Re-running is safe because every command only *reads* before its picker and does its write after
//! the answer (`ui.py`'s own commands have that shape); the alternative — a continuation per picker site — would
//! thread a state machine through 23 commands.
//!
//! # What a question is not
//!
//! This is not a general-purpose dialog toolkit. Upstream's pickers also carry `actions` (ctrl+a/ctrl+r/ctrl+d in
//! `/resume`) and a free-typed extra row (`/model`'s `typed=`); both are recorded as remaining differences in
//! `docs/07-reconciliation.md` rather than half-implemented here.

use std::sync::Mutex;

use crate::commands::Choice;

/// What a command needs from the person (`tui.select`, `tui.secret`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// An arrow-key list: up/down move, Enter picks, Esc cancels, printable keys filter (`tui.secret`).
    Select {
        title: String,
        subtitle: String,
        choices: Vec<Choice>,
        /// The row selected first; clamped by the interface. `0` is upstream's default (`tui.ScreenLog.selected`).
        initial: usize,
        /// `/resume`, `/undo` and `/effort` pass `filterable=False`; `/model` filters (`ui.py`).
        filterable: bool,
    },
    /// One line typed without being shown (`tui.secret`), for an API key (`ui.Interactive.secret`).
    Secret {
        title: String,
        /// The dim line under the title, e.g. where the key is saved and that it is not shown.
        detail: String,
    },
    /// One line typed in the clear with an offered starting value (`ui.input` for a region, resource or deployment).
    Text {
        title: String,
        detail: String,
        initial: String,
    },
}

impl Question {
    /// A filterable single-choice list, the shape most commands want.
    pub fn select(title: impl Into<String>, choices: &[Choice]) -> Question {
        Question::Select {
            title: title.into(),
            subtitle: String::new(),
            choices: choices.to_vec(),
            initial: 0,
            filterable: true,
        }
    }

    /// The same with a subtitle and a non-default first row (`ui.py`'s `select(..., initial=)`).
    pub fn select_at(
        title: impl Into<String>,
        subtitle: impl Into<String>,
        choices: &[Choice],
        initial: usize,
    ) -> Question {
        Question::Select {
            title: title.into(),
            subtitle: subtitle.into(),
            choices: choices.to_vec(),
            initial,
            filterable: true,
        }
    }

    /// A list Enter-by-habit must not confirm: `/undo` and delete confirmations (`ui.Interactive.undo`, `ui.Interactive.undo`).
    pub fn confirm(title: impl Into<String>, choices: &[Choice]) -> Question {
        Question::Select {
            title: title.into(),
            subtitle: String::new(),
            choices: choices.to_vec(),
            initial: 0,
            filterable: false,
        }
    }

    pub fn secret(title: impl Into<String>, detail: impl Into<String>) -> Question {
        Question::Secret {
            title: title.into(),
            detail: detail.into(),
        }
    }

    /// A line typed in the clear: the places a service address leaves open (`ui.Interactive.open`).
    pub fn text(title: impl Into<String>, detail: impl Into<String>, initial: impl Into<String>) -> Question {
        Question::Text {
            title: title.into(),
            detail: detail.into(),
            initial: initial.into(),
        }
    }

    /// The row list, for an interface that draws it.
    pub fn choices(&self) -> &[Choice] {
        match self {
            Question::Select { choices, .. } => choices,
            Question::Secret { .. } | Question::Text { .. } => &[],
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Question::Select { title, .. } | Question::Secret { title, .. } | Question::Text { title, .. } => title,
        }
    }
}

/// What the person did with a [`Question`] (`tui.select` returning `None` is [`Answer::Cancelled`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A row of a select.
    Picked(usize),
    /// The line a secret question got.
    Text(String),
    /// Esc / Ctrl-C / Ctrl-D (`tui.secret`, `tui.secret`).
    Cancelled,
}

/// The queue between a command and the interface that draws its question.
///
/// Both ends hold the same value (the production session owns it, the [`App`](crate::app::App) borrows it for the
/// length of a command line), so neither needs a callback into the other. A `Mutex` rather than an `Rc<RefCell>`:
/// the session behind the commands is `Box<dyn Session>` and the interface must not care how it is driven.
pub struct Interaction {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The question the command is waiting on; the interface takes it and draws it.
    question: Option<Question>,
    /// Answers the interface has given since the command started, in order.
    answers: Vec<Answer>,
    /// How many of `answers` the current replay has already consumed (F56).
    cursor: usize,
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new()
    }
}

impl Interaction {
    pub fn new() -> Interaction {
        Interaction {
            state: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// A command asking: the queued answer when the interface has already given one, else `None` after recording the
    /// question for the interface to pick up. This is the only method the command layer sees.
    pub fn ask(&self, question: Question) -> Option<Answer> {
        let mut state = self.lock();
        if let Some(answer) = state.answers.get(state.cursor).cloned() {
            state.cursor += 1;
            return Some(answer);
        }
        state.question = Some(question);
        None
    }

    /// Start a fresh replay of the command from its first question (F56): answers already given are replayed in
    /// order instead of being popped, so a command with two or more questions keeps each answer with its own question.
    pub fn reset_replay(&self) {
        self.lock().cursor = 0;
    }

    /// The interface taking the question a command is waiting on. Exactly one question is pending at a time.
    pub fn take_question(&self) -> Option<Question> {
        self.lock().question.take()
    }

    /// The interface handing an answer back; the command's next run consumes it.
    pub fn answer(&self, answer: Answer) {
        self.lock().answers.push(answer);
    }

    /// Whether a command is waiting on the interface (a re-run would consume the queued answers).
    pub fn waiting(&self) -> bool {
        self.lock().question.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Choice> {
        vec![
            Choice::new("No, keep them", ""),
            Choice::new("Yes, restore these files", ""),
        ]
    }

    #[test]
    fn a_question_waits_until_the_interface_answers_it() {
        let interaction = Interaction::new();
        assert_eq!(interaction.ask(Question::confirm("Undo these changes?", &rows())), None);
        assert!(interaction.waiting());
        let question = interaction.take_question().expect("the interface reads the question");
        assert_eq!(question.title(), "Undo these changes?");
        assert_eq!(question.choices().len(), 2);
        assert!(!interaction.waiting());
        interaction.answer(Answer::Picked(1));
        // The next run of the command gets the answer instead of asking again.
        assert_eq!(
            interaction.ask(Question::confirm("Undo these changes?", &rows())),
            Some(Answer::Picked(1))
        );
        assert!(!interaction.waiting());
    }

    #[test]
    fn answers_come_back_in_the_order_they_were_given() {
        let interaction = Interaction::new();
        interaction.answer(Answer::Picked(0));
        interaction.answer(Answer::Text("sk-secret".into()));
        assert_eq!(
            interaction.ask(Question::secret("OpenAI API key", "")),
            Some(Answer::Picked(0))
        );
        assert_eq!(
            interaction.ask(Question::secret("OpenAI API key", "")),
            Some(Answer::Text("sk-secret".into()))
        );
        // A queued cancel is an answer too, not "nothing yet".
        interaction.answer(Answer::Cancelled);
        assert_eq!(interaction.ask(Question::secret("x", "")), Some(Answer::Cancelled));
    }

    #[test]
    fn two_questions_keep_their_own_answers_across_replays() {
        let interaction = Interaction::new();
        let first = Question::confirm("First?", &rows());
        let second = Question::confirm("Second?", &rows());
        // First pass: ask Q1, then the interface answers.
        assert_eq!(interaction.ask(first.clone()), None);
        interaction.answer(Answer::Picked(0));
        // Replay: Q1 gets its own answer, then Q2 is asked.
        interaction.reset_replay();
        assert_eq!(interaction.ask(first.clone()), Some(Answer::Picked(0)));
        assert_eq!(interaction.ask(second.clone()), None);
        interaction.answer(Answer::Picked(1));
        // Next replay gives both answers in order instead of handing the second answer to Q1 (F56).
        interaction.reset_replay();
        assert_eq!(interaction.ask(first), Some(Answer::Picked(0)));
        assert_eq!(interaction.ask(second), Some(Answer::Picked(1)));
    }

    #[test]
    fn a_question_that_is_never_taken_does_not_leak_into_the_next_one() {
        let interaction = Interaction::new();
        assert_eq!(interaction.ask(Question::secret("first", "")), None);
        // A second ask replaces the pending question: two commands cannot be pending at once.
        assert_eq!(interaction.ask(Question::secret("second", "")), None);
        assert_eq!(interaction.take_question().expect("one question").title(), "second");
        assert!(interaction.take_question().is_none());
    }
}
