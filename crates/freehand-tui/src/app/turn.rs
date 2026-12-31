//! `impl App` — turn responsibilities.

use super::*;

impl App {
    /// Put `text` in the input and submit it, as the pipe mode does with each line of stdin.
    pub fn submit_text(&mut self, text: &str) -> Option<i32> {
        self.input = text.to_string();
        self.cursor = self.char_len();
        self.submit()
    }

    pub(super) fn submit(&mut self) -> Option<i32> {
        let text = std::mem::take(&mut self.input);
        self.input_changed();
        let text = expand_pastes(&text, &self.pastes);
        self.pastes.clear();
        self.cursor = 0;
        // A selection cannot outlive the text it pointed into (X E11): a stale anchor highlighted new input.
        self.input_anchor = None;
        self.history_at = None;
        self.menu_dismissed = false;
        if text.trim().is_empty() {
            return None;
        }
        // `ui.Interactive.shell`: a non-literal line starting with `!` is the person's shell, `!!` is not shared.
        let trimmed = text.trim_start();
        if !text.starts_with(char::is_whitespace) && trimmed.starts_with('!') {
            let share = !trimmed.starts_with("!!");
            let command = trimmed.trim_start_matches('!').trim();
            if let Err(reason) = self.turn.shell(command, share) {
                let _ = self.log.push(vec![reason]);
            }
            return None;
        }
        // Consecutive duplicates are not worth a second Up (`tui.InputArea.give_back`).
        if self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        // `ProjectHistory.store_string` (`inputs.ProjectHistory.store_string`): the shared file learns this message too.
        if let Some((path, cwd)) = &self.history_file {
            crate::history::store(path, cwd, &text);
        }
        // A command runs now; anything else is a message for the model.
        let literal = text.starts_with(char::is_whitespace);
        match commands::parse_input(&text) {
            Input::Command(command) => {
                // `BUSY_OK` (`ui.Interactive.BUSY_OK`): only eleven commands run during a turn; the rest go back in the
                // input rather than being executed against a session a worker thread is using.
                if self.busy && !commands::runs_while_busy(&command.name) {
                    self.flash(format!(
                        "{} runs once the model is done; it is back in the input (esc stops the model)",
                        command.name
                    ));
                    self.input = text;
                    self.cursor = self.char_len();
                    return None;
                }
                self.interaction = self.session.interaction();
                self.command = Some(Replay { line: text, printed: 0 });
                return self.run_command();
            }
            Input::Unknown(_) if !literal => {
                // A message command (`/skill`, the person's own, `/init`, `/review`): its text is the message.
                if let Some(expanded) = self.session.expand_message(&text) {
                    return self.send_message(&text, &expanded);
                }
                // An unknown command is not a command: it prints its near miss even while the model works.
                self.interaction = self.session.interaction();
                self.command = Some(Replay { line: text, printed: 0 });
                return self.run_command();
            }
            Input::Unknown(_) => {
                self.interaction = self.session.interaction();
                self.command = Some(Replay { line: text, printed: 0 });
                return self.run_command();
            }
            Input::Message => {}
        }
        // `ui.Interactive.handle`: a skill named in the middle of the message.
        let model_text = if let Some(expanded) = self.session.expand_message(&text) {
            expanded
        } else {
            text.clone()
        };
        self.send_message(&text, &model_text)
    }

    /// Queue or start an expanded message: `display` is what the conversation shows, `model_text` what the model
    /// receives (`ui.Interactive.handle`, `model_text or text`).
    pub(super) fn send_message(&mut self, display: &str, model_text: &str) -> Option<i32> {
        if self.busy {
            // Queued, sent when the running turn ends (upstream's `queued`).
            self.queued.push_back(model_text.to_string());
            let _ = display;
            self.flash("Message queued for when the model is done");
            return None;
        }
        self.start_turn_with(display, model_text);
        None
    }

    /// Run the command line in [`App::command`], stopping whenever it needs an answer.
    ///
    /// A command is re-run from the start after each answer because its picker is a blocking call upstream. Only the
    /// lines printed before the question are already on screen, so the re-run skips them (`Replay::printed`).
    pub(super) fn run_command(&mut self) -> Option<i32> {
        if let Some(interaction) = self.interaction.as_ref() {
            interaction.reset_replay();
        }
        loop {
            let replay = self.command.clone()?;
            let outcome = commands::run_line(&replay.line, self.session.as_mut());
            let Some(outcome) = outcome else {
                self.command = None;
                return None;
            };
            let already = replay.printed.min(outcome.lines.len());
            let fresh: Vec<String> = outcome.lines[already..].to_vec();
            if !fresh.is_empty() {
                self.log.push(fresh);
            }
            if let Some(prefill) = outcome.prefill {
                self.input = prefill;
                self.cursor = self.char_len();
            }
            if outcome.pending {
                let question = self
                    .interaction
                    .as_ref()
                    .and_then(|interaction| interaction.take_question());
                match question {
                    Some(question) => {
                        if let Some(replay) = self.command.as_mut() {
                            replay.printed = outcome.lines.len();
                        }
                        self.ask(question);
                        return None;
                    }
                    // A pipe has no keyboard to ask with: the question is cancelled so the command can finish its
                    // report (`ui.py`'s pickers have the same dead end without a prompt).
                    None => {
                        if let Some(interaction) = self.interaction.as_ref() {
                            interaction.answer(Answer::Cancelled);
                        }
                        continue;
                    }
                }
            }
            // `/new`, `/resume` and `/fork` hand back a cleared screen: the old conversation belongs to the old
            // session (`start_over`, `ui.Interactive.start_over`).
            if let Some(reset) = self.session.take_screen_reset() {
                self.reset_and_replay(&reset);
            }
            self.command = None;
            return if outcome.quit { Some(0) } else { None };
        }
    }

    /// Show the message, start the turn, and take whatever events are already there.
    pub(super) fn start_turn(&mut self, text: &str) {
        self.start_turn_with(text, text);
    }

    /// As [`App::start_turn`], with the text the model receives separate from what the conversation shows.
    pub(super) fn start_turn_with(&mut self, display: &str, model_text: &str) {
        let budget = self.session.image_max_bytes();
        let mut images: Vec<Image> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        // `ui.Interactive.compose`: the referenced pasted images in the order their tokens appear, each prepared for
        // this session's budget and capped at `attachments.IMAGES_MAX`.
        let mut referenced: Vec<usize> = Vec::new();
        for captures in image_token_re().captures_iter(model_text) {
            if let Some(number) = captures.get(1).and_then(|m| m.as_str().parse::<usize>().ok()) {
                if !referenced.contains(&number) {
                    referenced.push(number);
                }
            }
        }
        for number in referenced {
            let token = format!("[Image #{number}]");
            let Some(stored) = self.images.iter().find(|image| image.token == token).cloned() else {
                continue;
            };
            if images.len() >= freehand_core::attachments::IMAGES_MAX {
                problems.push(format!(
                    "Only {} images can be attached per message.",
                    freehand_core::attachments::IMAGES_MAX
                ));
                break;
            }
            let bytes = if stored.bytes.is_empty() {
                stored.bytes.clone()
            } else {
                match freehand_core::attachments::prepare(&stored.bytes, budget) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        let label = if stored.label.is_empty() { &token } else { &stored.label };
                        problems.push(format!("{label} was not attached ({error})"));
                        continue;
                    }
                }
            };
            images.push(Image {
                token,
                bytes,
                label: stored.label,
            });
        }
        // `ui.Interactive.start_turn`: a path typed or dragged into the message is an attachment too, with the
        // runtime's own size and format checks. A file that cannot be attached is said out loud, never silently
        // dropped.
        if let Some(cwd) = self.session.files_root() {
            let remaining = freehand_core::attachments::IMAGES_MAX.saturating_sub(images.len());
            let (found, notes) = crate::files::find_images(model_text, &cwd, budget, remaining);
            for image in found {
                let label = image
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                images.push(Image {
                    token: String::new(),
                    bytes: image.data,
                    label,
                });
            }
            problems.extend(notes);
        }
        for problem in &problems {
            self.notice(problem);
        }
        let count = images.len();
        let event = if count == 0 {
            json!({"type": "user", "text": display})
        } else {
            json!({"type": "user", "text": display, "attachments": [format!("{count} image{}", if count == 1 { "" } else { "s" })]})
        };
        self.render_event(&event);
        self.busy = true;
        self.busy_since = Some(Instant::now());
        self.saw_output = false;
        match self.turn.start_images(model_text, &images) {
            Ok(()) => {
                self.running = Some(self.push_running());
                self.pump();
            }
            Err(reason) => {
                self.busy = false;
                self.busy_since = None;
                self.notice(&format!("Could not start the turn: {reason}"));
            }
        }
    }

    pub(super) fn interrupt(&mut self) {
        if !self.busy {
            return;
        }
        // Upstream cancels the agent first and then finishes the turn, so the runtime has stopped before the screen
        // says it did (`ui.Interactive.send.stopped`).
        self.turn.interrupt();
        // A question the turn was blocked on is given up with it (`questions.Questions.clear`).
        if let Some(questions) = self.questions.as_ref() {
            questions.clear();
        }
        self.answering = None;
        self.answer_memory = None;
        self.question_left = None;
        self.finish_turn(&json!({"type": "interrupt"}));
    }

    // ---- the turn ---------------------------------------------------------------------------------------------- //

    /// Reduce every event the turn has ready. The terminal driver calls this once per loop tick; a test calls it
    /// after pushing events into a scripted [`Turn`].
    /// Reduce every event the turn has ready and every update from a background sign-in (F32). Returns whether
    /// anything changed so the terminal driver knows to redraw.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        self.drain_answer_outbox();
        let status_line = self.session.status_line_text();
        if status_line != self.status_line {
            self.status_line = status_line;
            changed = true;
        }
        while let Some(update) = self.session.poll_login() {
            match update {
                LoginUpdate::Lines(lines) => {
                    if !lines.is_empty() {
                        self.log.push(lines);
                        changed = true;
                    }
                }
                LoginUpdate::Done(result) => {
                    let outcome = commands::login_finished(self.session.as_mut(), result);
                    if !outcome.lines.is_empty() {
                        self.log.push(outcome.lines);
                    }
                    if let Some(prefill) = outcome.prefill {
                        self.input = prefill;
                        self.cursor = self.char_len();
                    }
                    changed = true;
                }
            }
        }
        // Guard against a turn that keeps producing events without ever ending.
        for _ in 0..100_000 {
            if !self.busy && self.queued.is_empty() {
                changed |= self.sync_question();
                return changed;
            }
            let Some(event) = self.turn.next_event() else {
                changed |= self.sync_question();
                return changed;
            };
            self.apply_event(&event);
            changed = true;
        }
        changed
    }

    /// `ui.Interactive.context_edited`：把 `transcript_edit` 事件变为上下文压缩动画（IT-7，2026-12-24）。
    /// 差值 ≤0.005、无窗口/无令牌估计或 `viewed` 为真时不播放（与上游一致）。
    pub(super) fn apply_transcript_edit(&mut self, event: &Value) {
        if event.get("viewed").is_some_and(|viewed| match viewed {
            Value::Bool(flag) => *flag,
            Value::Array(items) => !items.is_empty(),
            _ => false,
        }) {
            return;
        }
        let status = self.session.status();
        let Some(window) = status.context_window.filter(|window| *window > 0) else {
            return;
        };
        let before = status.context_used as f64 / window as f64;
        let Some(tokens_after) = event.get("tokens_after_est").and_then(Value::as_f64) else {
            return;
        };
        let after = (tokens_after / window as f64).min(1.0);
        if (after - before).abs() <= 0.005 {
            return;
        }
        let by_model = event.get("when").and_then(Value::as_str).unwrap_or("") != "between turns";
        let note = edit_note(event);
        let slam = if by_model {
            Slam::new(before, after, note)
        } else {
            Slam::by_user(before, after, note)
        };
        self.slam = Some(ActiveSlam {
            slam,
            started: Instant::now(),
        });
    }

    /// 是否有动画正在播放（TUI 主循环据此提高重绘频率，IT-7）。
    pub fn animating(&self) -> bool {
        self.slam.is_some()
    }

    pub(super) fn apply_event(&mut self, event: &Value) {
        let kind = EventKind::from_str(event_kind(event));
        match kind {
            Some(EventKind::TurnEnd) | Some(EventKind::Interrupt) => self.finish_turn(event),
            Some(EventKind::TranscriptEdit) => self.apply_transcript_edit(event),
            _ => {
                // Keep the placeholder newest: take it away, let the event print, put it back.
                if let Some(id) = self.running.take() {
                    self.remove_if_last(id);
                }
                // Streaming events can flush a whole block when the turn closes, so they count as output even when
                // this event itself drew nothing.
                if matches!(
                    kind,
                    Some(EventKind::Text) | Some(EventKind::Reasoning) | Some(EventKind::Stream)
                ) {
                    self.saw_output = true;
                }
                let before = self.log.blocks.len();
                if kind == Some(EventKind::ToolEnd) {
                    self.last_output = event.get("result").map(|value| match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    });
                }
                self.render_event(event);
                if self.log.blocks.len() > before {
                    self.saw_output = true;
                }
                self.running = Some(self.push_running());
            }
        }
    }

    /// The end of a turn: no `Running …` is left beside the finished output.
    ///
    /// Two shapes (`A-M5-03`). When nothing was printed after the placeholder, its row is rewritten with the
    /// renderer's close line — that is the plain `redraw_from` case. When output already stands after it, the
    /// placeholder is taken off and the close line appends where it belongs, so the receipt stays last.
    pub(super) fn finish_turn(&mut self, event: &Value) {
        let running = self.running.take();
        self.busy = false;
        self.busy_since = None;
        match running {
            Some(id) if self.log.blocks.last().map(|block| block.id) == Some(id) && !self.saw_output => {
                let close = self.render_event(event);
                // Everything the renderer added lands after the placeholder (a spacer, the close line): take it all
                // off and put the close line on the placeholder's own row.
                if let Some(index) = self.log.index_of(id) {
                    if let Some(after) = self.log.blocks.get(index + 1).map(|block| block.id) {
                        self.log.drop_from(after);
                    }
                }
                if close.is_empty() {
                    self.remove_if_last(id);
                } else {
                    self.log.redraw_from(id, close);
                }
            }
            Some(id) => {
                self.remove_if_last(id);
                self.render_event(event);
            }
            None => {
                self.render_event(event);
            }
        }
        self.saw_output = false;
        let next = self.queued.pop_front();
        if let Some(text) = next {
            self.start_turn(&text);
        }
    }

    pub(super) fn push_running(&mut self) -> u64 {
        self.log.push_deferred(|width| vec![fit(RUNNING, width)])
    }

    pub(super) fn remove_if_last(&mut self, id: u64) {
        if self.log.blocks.last().map(|block| block.id) == Some(id) {
            self.log.drop_from(id);
        }
    }

    /// Render one event with the log swapped into the renderer (the only thread that renders is this one).
    pub(super) fn render_event(&mut self, event: &Value) -> Vec<String> {
        // `ui.Renderer.retry`: a retry replaces the footer hint with the service's own reason; the next model call,
        // stream event or tool clears it.
        match EventKind::from_str(event.get("type").and_then(Value::as_str).unwrap_or("")) {
            Some(EventKind::Retry) => {
                let reason = event
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("retrying")
                    .to_string();
                let wait = event.get("wait_s").and_then(Value::as_f64).unwrap_or(0.0);
                self.retry = Some((reason, Instant::now() + Duration::from_secs_f64(wait.max(0.0))));
            }
            Some(EventKind::TransportFallback) => {
                self.flash("Falling back from WebSockets to HTTPS transport.");
                self.retry = None;
            }
            Some(EventKind::ModelCall) | Some(EventKind::Stream) | Some(EventKind::ToolStart) => self.retry = None,
            _ => {}
        }
        *self.renderer.log_mut() = std::mem::take(&mut self.log);
        let changed = self.renderer.event(event);
        self.log = std::mem::take(self.renderer.log_mut());
        changed
    }

    pub(super) fn with_renderer<R>(&mut self, f: impl FnOnce(&mut Renderer) -> R) -> R {
        *self.renderer.log_mut() = std::mem::take(&mut self.log);
        let result = f(&mut self.renderer);
        self.log = std::mem::take(self.renderer.log_mut());
        result
    }

    // ---- the frame --------------------------------------------------------------------------------------------- //

    // ---- mouse selection (`tui.ScreenLog.to_mark`) --------------------------------------------------------------------- //
}
