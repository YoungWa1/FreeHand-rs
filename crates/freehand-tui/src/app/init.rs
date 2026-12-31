//! `impl App` — init responsibilities.

use super::*;

impl App {
    /// An idle full-screen interface with no session and no agent behind it.
    pub fn new(width: usize, height: usize) -> Self {
        Self::with_parts(
            width,
            height,
            Mode::FullScreen,
            Box::new(EmptySession),
            Box::new(NotConnected::default()),
        )
    }

    /// The same, deciding the mode from the streams (`ui.Renderer.images_viewed`).
    pub fn with_mode(mode: Mode, width: usize, height: usize) -> Self {
        Self::with_parts(
            width,
            height,
            mode,
            Box::new(EmptySession),
            Box::new(NotConnected::default()),
        )
    }

    /// Everything injected, which is what a test does.
    pub fn with_parts(width: usize, height: usize, mode: Mode, session: Box<dyn Session>, turn: Box<dyn Turn>) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let renderer = Renderer::with_width(width);
        App {
            log: LogState::new(width),
            renderer,
            layout: Layout::new(width, height),
            input: String::new(),
            cursor: 0,
            mode,
            session,
            turn,
            busy: false,
            running: None,
            history: Vec::new(),
            history_file: None,
            log_color: None,
            selection: None,
            last_press: None,
            history_at: None,
            help_open: false,
            help_page: 0,
            menu_selected: 0,
            files: RefCell::new(None),
            flash: None,
            queued: VecDeque::new(),
            last_output: None,
            finding: Finding::None,
            asking: None,
            questions: None,
            answering: None,
            answer_memory: None,
            question_left: None,
            typed_at: None,
            answer_key: crate::input::Key::new("f2"),
            question_hits: Vec::new(),
            question_area: None,
            true_colour: crate::theme::true_colour(),
            answer_outbox: None,
            images: Vec::new(),
            pastes: std::collections::BTreeMap::new(),
            next_paste_id: 1,
            input_scroll: 0,
            input_cursor: None,
            undo: Vec::new(),
            input_anchor: None,
            retry: None,
            vi_insert: true,
            vi_pending: None,
            vi_register: String::new(),
            redo: Vec::new(),
            command: None,
            interaction: None,
            saw_output: false,
            draft: String::new(),
            esc_at: None,
            ctrl_c_at: None,
            ctrl_x_pending: false,
            busy_since: None,
            menu_dismissed: false,
            status_line: None,
            slam: None,
        }
    }

    /// Load the shared input history (`inputs.ProjectHistory`) and remember where to append new entries.
    ///
    /// Called by the interactive driver only: a test or a pipe keeps an in-memory history and never touches disk.
    pub fn enable_history(&mut self, path: std::path::PathBuf, cwd: std::path::PathBuf) {
        self.history = crate::history::load(&path, &cwd);
        self.history_file = Some((path, cwd));
    }

    /// Draw in a palette. `auto` or an unknown name leaves plain text, so `/theme auto` on a terminal that answered
    /// no background probe is still readable.
    pub fn set_color(&mut self, name: &str) {
        self.log_color = crate::theme::palette(name);
    }

    /// Whether links use the true-colour palette value (`style.true_colour`); tests pin it for deterministic bytes.
    pub fn set_true_colour(&mut self, on: bool) {
        self.true_colour = on;
    }

    /// `ui.Interactive.make_prompt` (0.2.2): the answer key from `keys.answer`, F2 when absent or unusable. An
    /// unusable setting is said once, so a key that seems to do nothing is explained.
    pub fn set_answer_key_from_settings(&mut self, settings: &Value) {
        let keys = settings.get("keys").and_then(Value::as_object);
        let configured = keys.and_then(|keys| keys.get("answer"));
        if keys.and_then(|keys| keys.get("answer")).is_none() {
            self.answer_key = crate::input::Key::new("f2");
            return;
        }
        match questions::parse_answer_key(configured) {
            Some(key) => self.answer_key = key,
            None => {
                self.answer_key = crate::input::Key::new("f2");
                self.flash(
                    "\"keys\": {\"answer\": …} in the config is not a function key or Ctrl with a letter: F2 answers",
                );
            }
        }
    }

    /// Remember when the draft last changed to something, so a question waits for a pause in the typing (0.2.2).
    pub(super) fn input_changed(&mut self) {
        self.typed_at = if self.input.is_empty() {
            None
        } else {
            Some(Instant::now())
        };
    }

    /// Draw a run of log lines: plain for non-code lines by their role, [`crate::theme::highlight`] between fences and
    /// for diff lines. The fence state is tracked across the run, so a code block is coloured wherever it starts.
    pub(super) fn painted_lines(&self, lines: Vec<String>) -> Vec<String> {
        let Some(palette) = self.log_color else {
            return lines;
        };
        let mut in_fence = false;
        lines
            .into_iter()
            .map(|line| painted_line(palette, &line, &mut in_fence))
            .collect()
    }

    // ---- what the key table reads ------------------------------------------------------------------------------- //

    /// The state `input::action_for_ctx` needs, built from this interface.
    pub fn context(&self) -> Context<'_> {
        let at = self.byte_at(self.cursor);
        let selected = self.selected_menu_name();
        Context {
            text: &self.input,
            before_cursor: &self.input[..at],
            menu: self.menu_visible(),
            menu_insert: selected.clone(),
            needs_arg: selected.as_deref() == Some("/rename"),
            busy: self.busy,
            queued: !self.queued.is_empty(),
            help: self.help_open,
            finding: self.finding,
            scrolled: self.log.offset > 0,
            vim: self.session.vim(),
            vi_insert: if self.session.vim() { self.vi_insert } else { true },
            vi_pending: self.vi_pending,
            has_selection: self.input_anchor.is_some_and(|anchor| anchor != self.cursor),
            placeholder_before: input::placeholder_at(&self.input, self.cursor, true).is_some(),
            placeholder_after: input::placeholder_at(&self.input, self.cursor, false).is_some(),
            esc_again: self.esc_at.is_some_and(|t| t.elapsed() < ESC_WINDOW),
            ctrl_c_again: self.ctrl_c_at.is_some_and(|t| t.elapsed() < CTRL_C_WINDOW),
            ctrl_d_idle: self.busy_since.is_some_and(|t| t.elapsed() > CTRL_D_WINDOW),
            ctrl_x_pending: self.ctrl_x_pending,
            mode: self.mode,
            modal: self.asking.is_some(),
            answering: self.answering.is_some(),
            question_pending: !self.pending_questions().is_empty(),
            answer_key: Some(self.answer_key.clone()),
        }
    }

    /// The width the frame is drawn at.
    pub fn width(&self) -> usize {
        self.layout.width
    }

    /// Whether a turn is in flight.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// A new terminal size: the log re-wraps and keeps the reader's place (`A-M5-04`).
    pub fn resize(&mut self, width: usize, height: usize) {
        let width = width.max(1);
        self.layout = Layout::new(width, height.max(1));
        self.with_renderer(|renderer| renderer.set_width(width));
    }

    /// `start_over` (`ui.Interactive.start_over`): another session owns the screen now.
    ///
    /// The old conversation goes, the new session's history is drawn through the same renderer path that drew it
    /// live (`ui.Interactive.start_over`), and a session switch ends in a fresh turn state: no half-written reply, no open
    /// command group, no `Running …` placeholder.
    pub fn reset_and_replay(&mut self, reset: &ScreenReset) {
        self.log.clear();
        // A fresh renderer drops the reply/group/stream state of the old session; the log above is the only carry-over.
        self.renderer = Renderer::with_width(self.layout.width);
        self.running = None;
        self.saw_output = false;
        self.help_open = false;
        self.help_page = 0;
        self.menu_selected = 0;
        self.menu_dismissed = false;
        self.finding = Finding::None;
        // The questions belong to the session that was open: a switch leaves its answer box behind.
        self.answering = None;
        self.answer_memory = None;
        self.question_left = None;
        self.question_hits.clear();
        self.question_area = None;
        self.typed_at = None;
        self.command = None;
        self.interaction = None;
        if !reset.banner.is_empty() {
            let _ = self.log.push(reset.banner.clone());
        }
        for event in &reset.events {
            self.render_event(event);
        }
        if let Some(notice) = &reset.notice {
            self.notice(notice);
        }
        self.log.bottom();
    }
}
