//! `agent.Agent.can_resume` / `submit(Resume)` (0.2.1): the "Try again" retry of a failed model call.

use super::*;

impl Agent {
    /// `agent.Agent.can_resume` (0.2.1): whether *turn* is the failed model call a "Try again" would retry.
    pub fn can_resume(&self, turn: u64) -> bool {
        !self.store.items.is_empty()
            && self.meta.get("status").and_then(Value::as_str) == Some("error")
            && self.meta_u64(meta::TURN) == turn
    }

    /// `agent.Agent.submit(Resume(turn))` (0.2.1): retry the failed model call without adding a user message.
    ///
    /// The transcript is re-read first (`sync` / `adopt_edits`), because another process or the person may have
    /// advanced the session since the button was clicked; a stale retry must not overwrite a newer outcome. Like
    /// the controller's `submit(..., clear_cancel=False)`, the stop button is left to the caller's reset: a cancel
    /// that arrived just before this call must still stop the retry.
    pub fn submit_resume(&mut self, turn: u64) -> io::Result<()> {
        if self.control.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        self.sync()?;
        // 0.2.2 (`agent.Agent.start`): repair open calls before the retry's journal line and note.
        self.start();
        // `load_transcript_if_edited(when="between turns")` runs before the stale check (`agent.Agent.submit`).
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
            drop(ctx);
        }
        // Another process may have advanced the session since the button was clicked. Check before `flush_notes`
        // so a stale retry leaves the notes and the previous outcome untouched.
        if !self.can_resume(turn) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This failed request is no longer current.",
            ));
        }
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
            turn::flush_notes(&mut ctx);
            drop(ctx);
        } else {
            self.flush_notes_for_provider();
        }
        let turn_no = self.meta_u64(meta::TURN);
        journal_event(&self.dir, "turn_resume", json!({"turn": turn_no}))?;
        self.observe("turn_resume", json!({}));
        set(&mut self.meta, meta::STATUS, json!("running"));
        self.save_transcript_with_images(true)?;
        if self.store.edited_pending {
            let t0 = self.t0();
            save_meta(&self.dir, &mut self.meta, t0)?;
        }
        self.last_summary.clear();
        Ok(())
    }
}
