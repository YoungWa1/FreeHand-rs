//! The terminal's `Questions` box and its bridge to the interface thread (`ui.Interactive.question_boxes`, 0.2.1).
//!
//! `Questions::send` runs on whichever thread answered (the UI thread for a non-waiting request), but starting a
//! turn belongs to the UI thread too. The bridge therefore puts the `Reply to <id>:` message into an outbox the
//! interface drains on its next `pump` (`App::drain_answer_outbox`). The turn guard runs `Questions::finish_turn`
//! when a turn ends, including every early return, like upstream's `finally`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use freehand_agent::agent::Agent;
use freehand_agent::questions::Questions;

use freehand_tui::app::{App, Image};

/// One session's question box and the queue its replies travel through.
pub(crate) fn bridge() -> (Arc<Questions>, Arc<Mutex<VecDeque<String>>>) {
    let outbox = Arc::new(Mutex::new(VecDeque::new()));
    let sender = Arc::clone(&outbox);
    let questions = Questions::new(
        || {},
        move |text| {
            if let Ok(mut queue) = sender.lock() {
                queue.push_back(text.to_string());
            }
            Ok(())
        },
    );
    (Arc::new(questions), outbox)
}

/// Hand the interface the session's question box and outbox, once the screen exists.
pub(crate) fn attach(app: &mut App, shared: &Arc<Mutex<super::Shared>>) {
    let (questions, outbox) = {
        let guard = shared.lock().unwrap_or_else(|error| error.into_inner());
        (guard.questions.clone(), guard.answer_outbox.clone())
    };
    app.attach_questions(questions);
    app.attach_answer_outbox(outbox);
}

/// Ends a turn's questions on every exit path: live forms are sampled; untouched non-waiting requests expire when
/// the turn finished normally (`questions.Questions.finish_turn`, 0.2.1).
pub(crate) struct TurnGuard {
    questions: Arc<Questions>,
    success: bool,
}

impl TurnGuard {
    pub(crate) fn new(questions: Arc<Questions>) -> Self {
        Self {
            questions,
            success: false,
        }
    }

    pub(crate) fn succeeded(&mut self) {
        self.success = true;
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        self.questions.finish_turn(self.success);
    }
}

/// `session.apply_conversation_settings` (0.2.1): overlay preferences between interactive turns without rewriting a
/// session's config, reloading the prompt when one it names changed.
pub(crate) fn apply_conversation_settings(agent: &mut Agent) {
    let settings = super::utils::read_settings();
    let changed = freehand_control::control::apply_conversation_settings(&mut agent.cfg, &settings);
    if changed
        .iter()
        .any(|key| key == "progress_updates" || key == "request_user_input")
    {
        agent.reload_prompt();
    }
}

/// `ui.Interactive.start_turn`: a first message carries the `<context>` block; a later one is the text itself (0.2.2
/// removed the `custom_context` prefix).
pub(crate) fn first_message(shared: &Arc<Mutex<super::Shared>>, cwd: &std::path::Path, text: &str) -> String {
    let fresh = {
        let mut guard = shared.lock().unwrap_or_else(|error| error.into_inner());
        let fresh = guard.fresh;
        guard.fresh = false;
        fresh
    };
    if !fresh {
        return text.to_string();
    }
    let trusted = crate::headless::trust(&crate::headless::load_settings(), cwd) == Some(true);
    format!("{}{}", crate::headless::context_block(cwd, 40_000, trusted), text)
}

impl super::LiveTurn {
    /// `inputs.clipboard_image` 0.2.2: `Ok(None)` when the clipboard holds no image, `Err` when it could not be
    /// read at all (missing helper, failure or timeout).
    pub(crate) fn clipboard_image(&mut self) -> Result<Option<Image>, String> {
        let bytes = match freehand_tui::clipboard::clipboard_image_result_now() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        self.pasted += 1;
        Ok(Some(Image {
            token: format!("[Image #{}]", self.pasted),
            bytes,
            label: "clipboard".to_string(),
        }))
    }
}

/// `ui.Interactive.on_link`'s fallback: the address goes through the same clipboard chain as a copy (`pbcopy`,
/// `wl-copy`, `xclip`, `clip`, then OSC 52).
pub(crate) fn copy_link_text(text: &str) {
    let mut env = freehand_tui::clipboard::SystemEnv;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = freehand_tui::clipboard::copy_to_clipboard(text, &mut env, &mut out);
}
