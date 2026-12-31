//! The queue behind a turn and its end-of-turn bookkeeping (`take_queued_next`, `finish_work`, `return_waiting`).

use super::*;

/// `control.Controller.work`: the next message after a turn ends — a steered message still in the inbox first (the
/// first starts now, the rest wait at the front of `deferred`), then a `queue`-mode message from `deferred`.
pub(super) fn take_queued_next(
    this: &Arc<Controller>,
    agent: &Agent,
) -> Option<(String, Vec<(String, Vec<u8>)>, String, Vec<Value>)> {
    let mut runtime = this.lock_runtime();
    let mut pending = agent.take_pending();
    if !pending.is_empty() {
        // Every steered message becomes a turn, in order: the first starts now and the rest wait at the front of
        // `deferred`, ahead of queue-mode messages. Previously only the first ran and the rest were dropped by
        // `take_pending().into_iter().next()`.
        let first = pending.remove(0);
        for extra in pending.into_iter().rev() {
            runtime
                .deferred
                .insert(0, (extra.text, parts_to_images(&extra.images), "steer".to_string()));
        }
        Some((
            first.text,
            parts_to_images(&first.images),
            "steer".to_string(),
            Vec::new(),
        ))
    } else if runtime.deferred.is_empty() {
        None
    } else {
        let (text, images, mode) = runtime.deferred.remove(0);
        Some((text, images, mode, Vec::new()))
    }
}

/// The `user` event that starts a turn whose message waited in the queue (`control.Controller.work`).
///
/// `changed` is whether a mid-turn model/effort choice was just applied: the source emits `queue_changed` before the
/// `user` event so the page's chips and its pending choice are redrawn together (`control.Controller.work`, 0.2.0).
pub(super) fn emit_queued_user(
    this: &Arc<Controller>,
    text: &str,
    images: &[(String, Vec<u8>)],
    parts: &[Value],
    mode: &str,
    changed: bool,
) {
    let entry = this.forget_waiting(text, mode);
    if changed {
        let state = this.state();
        this.emit(json!({ "type": "queue_changed", "state": state }));
    }
    this.emit(json!({
        "type": "user",
        "text": text,
        "queued": false,
        "images": images.len() + parts.len(),
        "queue_id": entry.map(|entry| entry.get("id").cloned().unwrap_or(Value::Null)),
        "n": asked_count(&this.dir),
    }));
}

/// Decode input_image parts back into bytes for the next turn's submit and history (`control.history`).
pub(super) fn parts_to_images(parts: &[Value]) -> Vec<(String, Vec<u8>)> {
    use base64::Engine as _;
    parts
        .iter()
        .filter_map(|part| {
            let payload = freehand_core::tokens::image_payload(part);
            let data = payload.split_once(',').map(|(_, data)| data).unwrap_or(&payload);
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()
                .map(|bytes| ("image".to_string(), bytes))
        })
        .collect()
}

/// `work`'s `finally` → `_finish_work(problem)` (`control.Controller._finish_work`, 0.2.0). The order is the
/// source's: a stopping turn drops its questions, the agent goes back, the flags and the queues clear, the un-sent
/// messages are returned (read before the clear), then the interrupt receipt, then `idle`.
pub fn finish_work(this: &Arc<Controller>, agent: Agent, problem: Option<String>) {
    // `if self.stopping: self.questions.clear()` — read under the lock, cleared after it is released: clearing
    // notifies the page, whose `state()` reads the runtime again (upstream's `RLock` is reentrant, this one is not).
    if this.lock_runtime().stopping {
        if let Some(questions) = this.questions.get() {
            questions.clear();
        }
    }
    // `self.mine()`: this process's own journal writes are not another process's (`watch_once`).
    this.mark_journal();
    let (returned, interrupted) = {
        let mut runtime = this.lock_runtime();
        // `return_waiting()` runs before the queues are cleared and before the agent goes back. It needs the agent
        // to withdraw the browser's steers from its inbox, so it is handed the one this worker still owns.
        let returned = return_waiting(&mut runtime, &agent);
        // Put the agent back *before* clearing `busy`: a reader that sees `busy == false` then finds it here.
        runtime.agent = Some(agent);
        runtime.steer = None;
        runtime.busy = false;
        runtime.stopping = false;
        runtime.queued.clear();
        runtime.waiting.clear();
        runtime.deferred.clear();
        let interrupted = runtime.interrupted.take();
        (returned, interrupted)
    };
    *this.lock_cancel() = None;
    if let Some(event) = returned {
        this.emit(event);
    }
    // `control.Controller.apply_pending`: what could not be set now that the turn is over is said in `idle`'s
    // `problem`; a problem the caller already has wins (`problem or self.apply_pending()`).
    let problem = problem.or_else(|| this.apply_pending());
    let state = this.state();
    if let Some(event) = interrupted {
        this.emit(with_state(event, state.clone()));
    }
    let mut idle = json!({ "type": "idle", "state": state });
    if let Some(problem) = problem {
        if let Value::Object(map) = &mut idle {
            map.insert("problem".into(), Value::String(problem));
        }
    }
    this.emit(idle);
}

/// `control.Controller.return_waiting` (0.2.0): withdraw the browser's un-sent messages and hand them back to the
/// input as one `returned` event.
///
/// Only the entries still on `waiting` are withdrawn, one per entry: the agent's inbox can also hold the output of a
/// shared `!command`, which is not a message to give back and must survive for the next call. Withdrawal takes the
/// newest match, so the walk goes backwards and the draft gets the messages in their original order.
///
/// This build's `deferred` also carries steer-mode messages the live socket did not take (upstream's holds queue-mode
/// ones only), so the newest *queue* entry is the one popped, never a steer.
pub(super) fn return_waiting(runtime: &mut Runtime, agent: &Agent) -> Option<Value> {
    let mut unsent: Vec<(String, Vec<Value>)> = Vec::new();
    let waiting: Vec<Value> = runtime.waiting.iter().rev().cloned().collect();
    for entry in waiting {
        let text: String;
        let images: Vec<Value>;
        if entry.get("mode").and_then(Value::as_str) == Some("queue") {
            // `if not self.deferred: continue` — Stop already returned the follow-ups.
            let Some(index) = runtime.deferred.iter().rposition(|(_, _, mode)| mode == "queue") else {
                continue;
            };
            let (queued_text, files, _) = runtime.deferred.remove(index);
            text = queued_text;
            images = files
                .iter()
                .map(|(name, data)| {
                    let url = freehand_core::tokens::image_part(data)
                        .and_then(|part| part.get("image_url").cloned())
                        .unwrap_or(Value::Null);
                    json!({
                        "name": name,
                        "data": base64::engine::general_purpose::STANDARD.encode(data),
                        "url": url,
                    })
                })
                .collect();
        } else {
            text = entry.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            // `self.agent.withdraw_pending(text)`: `None` when the running call already took it.
            let Some(parts) = agent.withdraw_pending(&text) else {
                continue;
            };
            let stored = entry
                .get("images")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            images = stored
                .iter()
                .zip(parts.iter())
                .map(|(image, part)| {
                    let url = part.get("image_url").and_then(Value::as_str).unwrap_or("");
                    json!({
                        "name": image.get("name").cloned().unwrap_or_else(|| json!("image")),
                        "data": url.split_once(',').map(|(_, data)| data).unwrap_or(""),
                        "url": url,
                    })
                })
                .collect();
        }
        unsent.insert(0, (text, images));
    }
    if unsent.is_empty() {
        return None;
    }
    Some(json!({
        "type": "returned",
        "texts": unsent.iter().map(|(text, _)| Value::String(text.clone())).collect::<Vec<_>>(),
        "images": unsent.iter().flat_map(|(_, images)| images.iter().cloned()).collect::<Vec<_>>(),
    }))
}
