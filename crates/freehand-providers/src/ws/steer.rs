//! Steering state and the queue of text typed while a WebSocket call is live.

use serde_json::Value;

use crate::jsonpy;

/// `json.dumps({"type": "response.steer", "previous_response_id": ..., "input": ...})`, default separators.
pub fn steer_payload(previous_response_id: &str, text: &str) -> String {
    format!(
        r#"{{"type": "response.steer", "previous_response_id": {}, "input": {}}}"#,
        jsonpy::dumps_ascii(&Value::String(previous_response_id.to_string())),
        jsonpy::dumps_ascii(&Value::String(text.to_string())),
    )
}

/// What [`SteerState::steer`] decided about a message typed while the model works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerSend {
    /// Send it now, against the current response's id.
    Now { previous: String, text: String },
    /// The response has no id yet: it is queued until `response.created` names one.
    Early,
    /// The chain has ended: the text stays in the inbox for the next call.
    Rejected,
}

/// What one `response.created` means for the steers queued behind it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteerCreated {
    /// The previous response ended with accepted text: this is its continuation, and `steered_in` belongs in the
    /// transcript as user messages where it went in (`providers._StallWatch.ended`).
    pub continuation: bool,
    pub steered_in: Vec<String>,
    /// Early steers to send now that an id exists.
    pub to_send: Vec<SteerSend>,
}

/// The steer half of `send_ws` (`providers.Responses.send_ws.steer`), with no socket in it: which text is early, which was
/// accepted, and which is still waiting.
#[derive(Debug, Clone)]
pub struct SteerState {
    current: Option<String>,
    pending: Vec<String>,
    accepted: Vec<String>,
    early: Vec<String>,
    open: bool,
}

impl Default for SteerState {
    fn default() -> Self {
        Self::new()
    }
}

impl SteerState {
    pub fn new() -> Self {
        Self {
            current: None,
            pending: Vec::new(),
            accepted: Vec::new(),
            early: Vec::new(),
            open: true,
        }
    }

    /// `steer(text)` (`providers.Responses.send_ws.steer`). A send that fails is rolled back with [`Self::on_failed`].
    pub fn steer(&mut self, text: &str) -> SteerSend {
        if !self.open {
            return SteerSend::Rejected;
        }
        match self.current.clone() {
            None => {
                self.early.push(text.to_string());
                SteerSend::Early
            }
            Some(previous) => {
                // Optimistic on purpose: `pending` is the queue, and `on_failed` pops what never landed.
                self.pending.push(text.to_string());
                SteerSend::Now {
                    previous,
                    text: text.to_string(),
                }
            }
        }
    }

    /// `response.created` (`providers.Responses.send_ws.steer`).
    pub fn on_created(&mut self, id: Option<&str>) -> SteerCreated {
        let continuation = self.current.is_some();
        let mut steered_in = Vec::new();
        if continuation {
            steered_in = std::mem::take(&mut self.accepted);
        }
        self.current = id.map(str::to_string);
        let early = std::mem::take(&mut self.early);
        let mut to_send = Vec::new();
        for text in early {
            match self.current.clone() {
                Some(previous) => {
                    self.pending.push(text.clone());
                    to_send.push(SteerSend::Now { previous, text });
                }
                // Still no id: keep it early rather than lose it.
                None => self.early.push(text),
            }
        }
        SteerCreated {
            continuation,
            steered_in,
            to_send,
        }
    }

    /// `response.steer.accepted` (`providers.Responses.send_ws.steer`).
    pub fn on_accepted(&mut self) {
        if !self.pending.is_empty() {
            let text = self.pending.remove(0);
            self.accepted.push(text);
        }
    }

    /// `response.steer.failed` (`providers.Responses.send_ws.steer`).
    pub fn on_failed(&mut self) {
        if !self.pending.is_empty() {
            self.pending.remove(0);
        }
    }

    /// Whether a steer is still unanswered — the reason not to stop reading at a completed response.
    pub fn has_work(&self) -> bool {
        !self.pending.is_empty() || !self.accepted.is_empty()
    }

    /// Whether a new steer may still be taken (`providers.Responses.send_ws.steer` sets `open=False` when the call is over).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// `state["open"] = False` (`providers.Responses.send_ws`, `providers.Responses.send_ws`): what is left waits in the inbox.
    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }
}

/// Texts typed while a call is in flight, waiting to be steered into it (`agent._inbox`'s text half).
///
/// The agent pushes text-only messages here while a WebSocket call is live; [`call_over_socket`] drains it between
/// frames. A message with images never enters: steering carries text only, so it stays in the inbox for the next turn.
#[derive(Debug, Clone, Default)]
pub struct SteerQueue(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl SteerQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, text: &str) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(text.to_string());
    }

    /// Take everything queued; the caller owns it from here.
    pub fn drain(&self) -> Vec<String> {
        let mut queue = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *queue)
    }

    /// Put texts back when the call ended before they could be steered.
    pub fn restore(&self, texts: Vec<String>) {
        let mut queue = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for text in texts {
            queue.push(text);
        }
    }
}
