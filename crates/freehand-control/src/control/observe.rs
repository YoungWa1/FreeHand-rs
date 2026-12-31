//! Observation and history methods of [`Controller`]: streamed-reply state, history snapshots and status.

use std::io::{Read as _, Seek as _};

use super::*;

impl Controller {
    /// The cursor and persisted history at one emit boundary. The caller returns both in `GET /api/sessions/{sid}`;
    /// the page opens `EventSource?after=seq`, so anything emitted after this point is replayed from the event log.
    /// Only file reads happen here (no runtime lock), so `emit` may safely call into control code while holding its
    /// own runtime lock without creating a lock-order cycle.
    pub fn snapshot_cursor_and_history(&self) -> (u64, Value) {
        let _snapshot_order = self.snapshot_order.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = self.log.seq();
        let history = crate::control::history(&self.dir);
        (seq, history)
    }

    /// `control.Controller.opening_history(recent)`: the page or full history plus the streamed reply (`said`) and
    /// the event cursor (`seq`), retried up to three times if a reply moves from the live stream to the journal
    /// while we read, so the snapshot and the replay never lose or repeat it.
    pub fn opening_history(&self, recent: bool) -> Option<Value> {
        for _ in 0..3 {
            let size = self.journal_size();
            let mut page = if recent {
                self.history_index.page(&self.dir, "", false)?
            } else {
                json!({ "history": crate::control::history(&self.dir) })
            };
            let (said, turn, start, seq, returned) = {
                let _snapshot_order = self.snapshot_order.lock().unwrap_or_else(PoisonError::into_inner);
                let reply = lock_or_recover(&self.reply);
                // `control.Controller.opening_history` (0.2.0): `returned = list(self.pending_returns.values())` —
                // follow-ups a tab that has left never saw, handed back with the cursor of the page that replaces it.
                (
                    reply.said.clone(),
                    reply.said_turn.clone(),
                    reply.reply_start,
                    self.log.seq(),
                    lock_or_recover(&self.pending_returns).clone(),
                )
            };
            let said = if !said.is_empty() && self.reply_written(start, size) {
                String::new()
            } else {
                said
            };
            if size == self.journal_size() {
                if let Value::Object(map) = &mut page {
                    map.insert("said".to_string(), Value::String(said));
                    map.insert("said_turn".to_string(), turn.unwrap_or(Value::Null));
                    map.insert("seq".to_string(), json!(seq));
                    map.insert("returned".to_string(), Value::Array(returned));
                }
                return Some(page);
            }
        }
        None
    }

    /// The reply is visible to history only once the journal holds its assistant record; the transcript item alone
    /// is not enough.
    fn reply_written(&self, start: u64, size: u64) -> bool {
        if size <= start {
            return false;
        }
        let path = self.dir.join("log").join("journal.jsonl");
        let Ok(mut file) = fs::File::open(path) else {
            return false;
        };
        if file.seek(std::io::SeekFrom::Start(start)).is_err() {
            return false;
        }
        let mut bytes = Vec::new();
        if (&mut file).take(size - start).read_to_end(&mut bytes).is_err() {
            return false;
        }
        for raw in bytes.split(|byte| *byte == b'\n') {
            if raw.is_empty() {
                continue;
            }
            let Ok(event) = serde_json::from_slice::<Value>(raw) else {
                continue;
            };
            if event.get("kind").and_then(Value::as_str) == Some("assistant") {
                return true;
            }
        }
        false
    }

    /// One page from this controller's incremental history index.
    pub fn history_page(&self, before: &str, sent_only: bool) -> Option<Value> {
        self.history_index.page(&self.dir, before, sent_only)
    }

    /// `control.Controller.asked_count`: the number of messages the person sent as turns, without a timeline fold.
    pub fn asked_count(&self) -> usize {
        freehand_workbench::export::asked_count(&self.dir)
    }

    /// The state part of `control.Controller.observe`: a new model call clears the streamed reply and records the
    /// journal offset it starts at; a retry or transport fallback clears it because the reply streams again.
    pub fn prepare_observation(&self, kind: &str, data: &Value) {
        match kind {
            "model_call" => {
                let start = self.journal_size();
                let mut reply = lock_or_recover(&self.reply);
                reply.said.clear();
                reply.said_at = 0;
                reply.said_turn = data.get("turn").cloned();
                reply.reply_start = start;
            }
            "retry" | "transport_fallback" => {
                lock_or_recover(&self.reply).said.clear();
            }
            _ => {}
        }
    }

    /// `control.Controller.observe` (0.2.2): the first response event after a manual retry ends the visible
    /// "Retrying…" phase with a `retry_end`.
    pub(crate) fn end_retry_on_first_stream(&self, kind: &str) {
        if kind != "stream" {
            return;
        }
        let retrying = {
            let runtime = self.lock_runtime();
            runtime.retry.is_some() || doing_kind(runtime.doing.as_ref()) == Some("retrying")
        };
        if retrying {
            self.emit(json!({ "type": "retry_end" }));
        }
    }

    /// `control.Controller.observe`: translate one agent callback into the interface event, keeping the streamed
    /// reply state the snapshot handoff needs.
    pub fn observe(&self, kind: &str, data: &Value) {
        self.end_retry_on_first_stream(kind);
        self.prepare_observation(kind, data);
        if let Some(event) = observed_event(kind, data) {
            self.emit(event);
        }
    }

    /// `control.Controller.doing` (0.2.2): what the running turn is at, for Activity's live line.
    pub fn doing(&self) -> Option<Value> {
        self.lock_runtime().doing.clone()
    }

    pub fn listeners(&self) -> usize {
        self.log.listeners()
    }

    /// `session.credentials_problem(self.agent.cfg)` for the session's current config: the ACP prompt checks it before
    /// starting a turn, so an editor gets the sign-in sentence rather than a failed request.
    pub fn credentials_problem(&self) -> Option<String> {
        let (cfg, auth_json) = {
            let runtime = self.lock_runtime();
            let cfg = match runtime.agent.as_ref() {
                Some(agent) => agent.cfg.as_object().cloned().unwrap_or_default(),
                None => config_of(&self.dir),
            };
            (cfg, self.auth_json.clone())
        };
        freehand_agent::send_client::credentials_problem(&cfg, &auth_json)
    }

    /// `Controller.locked_elsewhere()` (`control.Controller.locked_elsewhere`): another process holds the session's lock. ACP refuses
    /// to open such a session instead of driving it beside the other process.
    pub fn locked_elsewhere(&self) -> bool {
        let path = freehand_session::paths::session_lock(self.dir());
        freehand_session::lock::busy(&path).unwrap_or(false)
    }
}
