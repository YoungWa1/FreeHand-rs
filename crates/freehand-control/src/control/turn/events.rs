//! Observation helpers: output following, agent callbacks mapped to interface events, and small shared formatters.

use super::*;

/// `control.observe` (`control.Controller.observe`) for the kinds the loop actually reports. The streaming kinds (`stream` →
/// `text`/`reasoning`/`block_end`) are produced by the provider layer, which this build does not route through the
/// observer yet; `delivered`, `compaction*` and `transcript_edit` belong to slices not ported here.
/// `control.follow_output` (`control.Controller.observe`): while a bash tool runs, read the newest `log/outputs` file and
/// emit what it grew as `tool_output` deltas. The file is already written incrementally by `bash::run`; this only
/// reads it, so the model loop keeps knowing nothing about the interface.
#[derive(Clone)]
pub(super) struct OutputTail {
    controller: Arc<Controller>,
    log: Arc<Session>,
    dir: PathBuf,
    stop: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

impl OutputTail {
    pub(super) fn new(controller: Arc<Controller>, log: Arc<Session>, dir: PathBuf) -> Self {
        Self {
            controller,
            log,
            dir,
            stop: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn observe(&self, event: Value) {
        // Stop following also when the turn is ending or stopping: a cancelled bash tool may never send
        // `tool_end`, and the 200 ms follower thread used to poll for the life of the session (F85).
        let ending = matches!(
            event.get("type").and_then(Value::as_str),
            Some("tool_end" | "stopping" | "turn_end")
        );
        let starting = event.get("type").and_then(Value::as_str) == Some("tool_start");
        if ending {
            if let Some(stop) = lock_or_recover(&self.stop).take() {
                stop.store(true, Ordering::SeqCst);
            }
        }
        let bash = event.get("name").and_then(Value::as_str) == Some("bash");
        self.controller.emit(event);
        if starting && bash {
            let stop = Arc::new(AtomicBool::new(false));
            *lock_or_recover(&self.stop) = Some(Arc::clone(&stop));
            let log = Arc::clone(&self.log);
            let out_dir = self.dir.join("log").join("outputs");
            std::thread::spawn(move || follow(&log, &out_dir, &stop));
        }
    }
}

/// Read one command's output file every 200 ms, skipping its `$ command` first line, until `stop` or 20 000 chars.
pub fn follow(log: &Session, out_dir: &Path, stop: &AtomicBool) {
    const OUTPUT_MAX: usize = 20_000;
    let before: std::collections::HashSet<String> = std::fs::read_dir(out_dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let mut path: Option<PathBuf> = None;
    let mut position = 0u64;
    let mut skipped = false;
    let mut sent = 0usize;
    while !stop.load(Ordering::SeqCst) && sent < OUTPUT_MAX {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if path.is_none() {
            let mut fresh: Vec<String> = std::fs::read_dir(out_dir)
                .map(|entries| {
                    entries
                        .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
                        .filter(|name| !before.contains(name))
                        .collect()
                })
                .unwrap_or_default();
            fresh.sort();
            if let Some(name) = fresh.last() {
                path = Some(out_dir.join(name));
            }
        }
        let Some(file) = path.as_ref() else { continue };
        let mut raw = Vec::new();
        if let Ok(mut handle) = std::fs::File::open(file) {
            use std::io::{Read, Seek, SeekFrom};
            if handle.seek(SeekFrom::Start(position)).is_ok() {
                let _ = handle.read_to_end(&mut raw);
            }
        }
        position += raw.len() as u64;
        let text = String::from_utf8_lossy(&raw);
        if text.is_empty() {
            continue;
        }
        let text = if !skipped {
            match text.find(char::from(10)) {
                Some(at) => {
                    skipped = true;
                    &text[at + 1..]
                }
                None => "",
            }
        } else {
            &text
        };
        if text.is_empty() || stop.load(Ordering::SeqCst) {
            continue;
        }
        sent += text.chars().count();
        log.emit(json!({"type": "tool_output", "delta": text}));
    }
}

pub fn observed_event(kind: &str, data: &Value) -> Option<Value> {
    match kind {
        "model_call" => Some(json!({
            "type": "model_call",
            "turn": data.get("turn").cloned().unwrap_or(Value::Null),
        })),
        // `control.Controller.observe`: the provider's streamed increments the page draws while the reply arrives. The
        // runtime hands them over as `("stream", {"event": <provider event>, "data": <payload>})`
        // (`agent.Agent.observe`, `send_client.rs` wraps them the same way), and the interface only knows the three
        // shapes below. Without this arm every delta was dropped, so a reply appeared only when the turn ended and
        // the page had no sign of work in the meantime (ledger 192).
        "stream" => {
            let event = data.get("event").and_then(Value::as_str)?;
            let inner = data.get("data");
            let delta = |key: &str| inner.and_then(|inner| inner.get(key)).cloned().unwrap_or(Value::Null);
            match event {
                "response.output_text.delta" => Some(json!({ "type": "text", "delta": delta("delta") })),
                "response.reasoning_summary_text.delta" => {
                    Some(json!({ "type": "reasoning", "delta": delta("delta") }))
                }
                "response.output_item.done" | "response.completed" | "response.reasoning_summary_part.done" => {
                    Some(json!({ "type": "block_end" }))
                }
                _ => None,
            }
        }
        // `control.Controller.emit`: `self.emit({"type": kind})` for `compaction_start`.
        "compaction_start" | "turn_resume" => Some(json!({ "type": kind })),
        "tool_start" => Some(json!({
            "type": "tool_start",
            "name": data.get("name").cloned().unwrap_or(Value::Null),
            "args": data.get("args").cloned().unwrap_or(Value::Null),
        })),
        "tool_end" => {
            let name = data.get("name").cloned().unwrap_or(Value::Null);
            let output = match data.get("result") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => serde_json::to_string(other).unwrap_or_default(),
                None => String::new(),
            };
            let mut ok = true;
            let mut status = String::new();
            let mut output = output;
            let raw_output = output.clone();
            if name.as_str() == Some("request_user_input") {
                // `control.Controller.observe` (0.2.0): `questions.receipt(output)` — the label and the body the page
                // shows for a `request_user_input` result, and `ok = bool(status)`, so a result with no label (an
                // unknown tool, a validation refusal) is drawn as a failure.
                let (label, body) = freehand_agent::questions::receipt(&output);
                ok = !label.is_empty();
                status = label;
                output = body;
            }
            let mut event = json!({
                "type": "tool_end",
                "name": name,
                "output": clip(&output),
                "ok": ok,
                "status": status,
            });
            if name.as_str() == Some("request_user_input") {
                // `control.Controller.observe` (0.2.1): the answers and a pending request id for the page's own layout.
                if let Some(map) = event.as_object_mut() {
                    map.insert(
                        "answers".to_string(),
                        json!(freehand_agent::questions::answered(&raw_output)),
                    );
                    map.insert(
                        "request".to_string(),
                        json!(freehand_agent::questions::pending_id(&raw_output)),
                    );
                }
            }
            Some(event)
        }
        // A subtask child's streamed activity becomes live output on the running subtask tool call.
        "subtask" => {
            let slot = data.get("slot").cloned().unwrap_or(Value::Null);
            let inner = data.get("data").cloned().unwrap_or(Value::Null);
            let line = match inner.get("kind").and_then(Value::as_str).unwrap_or("") {
                "text" => inner.get("delta").and_then(Value::as_str).map(str::to_string),
                "tool_start" => inner
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|name| format!("→ {name}")),
                "tool_end" => inner
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|name| format!("✓ {name}")),
                _ => None,
            };
            line.map(|text| json!({ "type": "tool_output", "delta": format!("[subtask {slot}] {text}") }))
        }
        // `control.Controller.observe`: `{"type": "retry", **data}`.
        "retry" => {
            let mut event = data.clone();
            if let Value::Object(map) = &mut event {
                map.insert("type".to_string(), json!("retry"));
            }
            Some(event)
        }
        // `control.Controller.observe`: `{"type": kind, **data}` — the page keeps showing the reply over the other transport.
        "transport_fallback" => {
            let mut event = data.clone();
            if let Value::Object(map) = &mut event {
                map.insert("type".to_string(), json!(kind));
            }
            Some(event)
        }
        _ => None,
    }
}

/// `control.OUTPUT_MAX`: at most `OUTPUT_MAX` (20000) characters of a command's output.
pub fn clip(text: &str) -> String {
    text.chars().take(20_000).collect()
}

pub fn with_state(mut event: Value, state: Value) -> Value {
    if let Value::Object(map) = &mut event {
        map.insert("state".to_string(), state);
    }
    event
}

/// `control.Controller.turn`: `replied` reports no summary (the text is on the page), `done` too; every other status keeps the
/// loop's own words.
pub fn turn_status(outcome: &RunOutcome, summary: &str) -> (&'static str, String) {
    match outcome {
        RunOutcome::Done | RunOutcome::Replied => ("replied", String::new()),
        RunOutcome::Cancelled => ("interrupted", String::new()),
        other => (other.status(), summary.to_string()),
    }
}

/// `len(self.asked())` (`control.Controller.messages`): the person's own turns, not the messages delivered mid-turn.
pub fn asked_count(dir: &Path) -> usize {
    freehand_workbench::export::asked_count(dir)
}

/// `export.store_image` for a queued message's picture: the queue directory, a name that cannot escape it, and a
/// random suffix so two messages cannot overwrite each other's picture.
pub fn store_queue_image(dir: &Path, _name: &str, data: &[u8]) -> String {
    // `export.store_image(self.dir / ".state" / "queue", data)`: the shared writer picks `NNNN.ext` from the bytes'
    // sniffed type, so the queued-image route (which accepts only that shape) can serve it back.
    freehand_workbench::export::store_image(&dir.join(".state").join("queue"), data)
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// Apply the global `context_prompt` to a session's config (`docs/18` L-76): the global setting is authoritative on
/// every turn start, so a value set after the session was created takes effect, and clearing it (the key is removed
/// from the settings file, `routes_settings.rs`) also drops the copy the session config was created with.
pub(super) fn apply_live_context_prompt(cfg: &mut Value, live_settings: &serde_json::Map<String, Value>) {
    let Value::Object(map) = cfg else {
        return;
    };
    match live_settings.get("context_prompt") {
        Some(value) => {
            map.insert("context_prompt".to_string(), value.clone());
        }
        None => {
            map.remove("context_prompt");
        }
    }
}

pub fn agent_error(message: String) -> RouteError {
    RouteError::api_with(
        StatusCode::INTERNAL_SERVER_ERROR,
        message.clone(),
        "error",
        json!({ "detail": message }),
    )
}
