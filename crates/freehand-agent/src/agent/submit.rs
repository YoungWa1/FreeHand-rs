//! `Agent::submit` and `add_user_context`: append a message outside the turn loop and persist it.

use super::*;

impl Agent {
    /// A message typed while the model was working, or the first message of a headless run.
    ///
    /// The order is `agent.Agent.journal`: reset the stop button, `sync()` what another process wrote, adopt an
    /// edited transcript, flush the notes *before* the person's message, append that message, journal it, and save.
    /// `save_transcript` does not write `meta.json` — `status = "running"` stays in memory until the turn ends
    /// (`agent.Agent.journal`), which is the window Harbor polls.
    pub fn submit(&mut self, text: &str) -> io::Result<()> {
        self.submit_with_images(text, Vec::new())
    }

    /// [`Agent::submit`] with the image parts the person attached (`agent.Agent`):
    /// `self.items.append(self.provider.user([{"type": "input_text", "text": text}, *images]))`.
    pub fn submit_with_images(&mut self, text: &str, images: Vec<Value>) -> io::Result<()> {
        self.control.reset();
        // `reset_cancel()` clears the stop button for the next turn; the "the person interrupted" flag belongs to the
        // same turn boundary, or a later programmatic cancel of a session that was once ^C'd would read as one.
        self.user_interrupt.store(false, Ordering::SeqCst);
        self.submit_text(text, images)
    }

    /// `control.Controller.turn`: the interactive turn's `submit(..., clear_cancel=False)`.
    ///
    /// The stop-button reset belongs to the controller's `send` (`control.Controller.turn`), which has already done it before
    /// the turn starts. Resetting again here would erase a `cancel()` that arrived between "busy is now true" and this
    /// call — the request would run on, and the person's Stop would be silently lost.
    pub fn submit_keeping_cancel(&mut self, text: &str) -> io::Result<()> {
        self.submit_keeping_cancel_with_images(text, Vec::new())
    }

    /// [`Agent::submit_keeping_cancel`] with the person's image parts (`agent.Agent`).
    pub fn submit_keeping_cancel_with_images(&mut self, text: &str, images: Vec<Value>) -> io::Result<()> {
        self.submit_text(text, images)
    }

    fn submit_text(&mut self, text: &str, images: Vec<Value>) -> io::Result<()> {
        if self.control.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        self.sync()?;
        // 0.2.2 (`agent.Agent.start`): repair a crashed turn's open calls before this message is appended, so the
        // journal and the flushed harness note come before the person's message.
        self.start();
        let before;
        if let Some(client) = self.client.clone() {
            let mut ctx = TurnCtx::new(
                &mut self.store,
                &mut self.meta,
                &self.cfg,
                &self.dir,
                &mut self.notes,
                &*client,
            );
            ctx.io.cancel = Some(self.control.token());
            turn::adopt_edits(&mut ctx, "between turns").map_err(|failure| io::Error::other(failure.message))?;
            // `before = len(self.items)` (0.2.1): upstream takes it after the edit is adopted and before notes and
            // the person's message are appended.
            before = ctx.state.store.items.len();
            turn::flush_notes(&mut ctx);
            drop(ctx);
            let item = client.user_parts(text, &images);
            self.push_user_item(item);
        } else {
            // No client yet (a `submit` before the session's first `run`): the Responses message shape is the
            // crate's default; notes still go in front of the message in the configured provider's note shape.
            before = self.store.items.len();
            self.flush_notes_for_provider();
            let item = turn::user_parts_message(text, &images);
            self.push_user_item(item);
        }
        let turn = self.meta_u64(meta::TURN);
        journal_event(
            &self.dir,
            "user",
            json!({"text": text, "images": images.len(), "turn": turn}),
        )?;
        set(&mut self.meta, meta::STATUS, json!("running"));
        self.save_transcript_with_images(true)?;
        // `if self.edited_pending: self.save_meta()` (0.2.0): the message joined the provisional edit's tail, which
        // lives in `meta` and must reach the disk with it.
        if self.store.edited_pending {
            let t0 = self.t0();
            save_meta(&self.dir, &mut self.meta, t0)?;
        }
        // A non-interactive submit (`agent.headless`, upstream's `submit(..., interactive=False)`) wraps its turn
        // with the checkpoint. The Rust port splits submit from `run_interactive`, so the pair waits here.
        self.pending_headless_checkpoint = self.headless.then(|| (text.to_string(), before));
        // `session.set_preview` (F27): remember the first line of the person's first message in session.json so a
        // session list or the TUI /resume can name an untitled session without re-reading every transcript.
        let has_preview = self
            .meta
            .get("preview")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty());
        if !has_preview {
            let preview = freehand_session::store::transcript_preview(&self.dir);
            if !preview.is_empty() {
                let _ = freehand_session::store::set_preview(&self.dir, &preview);
                set(&mut self.meta, "preview", json!(preview));
            }
        }
        self.last_summary.clear();
        Ok(())
    }

    /// `agent.add_user_context(text)` (`agent.Agent.add_user_context`): something the person shares between turns without
    /// asking for one (`!command` with `share`). The text enters the transcript as a user item, is journaled with
    /// `context_only`, and no turn starts.
    pub fn add_user_context(&mut self, text: &str) -> io::Result<()> {
        let _lock = self.lock_session()?;
        // 0.2.2 (`agent.Agent.start`): the UI's session open repairs open calls before any between-turns message.
        self.start();
        // `load_transcript_if_edited(when="between turns")`: an edit on disk wins, exactly as it does before a submit.
        if let Some(client) = self.client.clone() {
            let mut ctx = TurnCtx::new(
                &mut self.store,
                &mut self.meta,
                &self.cfg,
                &self.dir,
                &mut self.notes,
                &*client,
            );
            ctx.io.cancel = Some(self.control.token());
            turn::adopt_edits(&mut ctx, "between turns").map_err(|failure| io::Error::other(failure.message))?;
            turn::flush_notes(&mut ctx);
            drop(ctx);
            let item = client.user_parts(text, &[]);
            self.push_user_item(item);
        } else {
            self.flush_notes_for_provider();
            let item = turn::user_parts_message(text, &[]);
            self.push_user_item(item);
        }
        let turn = self.meta_u64(meta::TURN);
        journal_event(
            &self.dir,
            "user",
            json!({"text": text, "context_only": true, "turn": turn}),
        )?;
        self.save_transcript_with_images(true)?;
        // `if self.edited_pending: self.save_meta()` (0.2.0) — the message is part of the edit's tail now.
        if self.store.edited_pending {
            let t0 = self.t0();
            save_meta(&self.dir, &mut self.meta, t0)?;
        }
        Ok(())
    }
}
