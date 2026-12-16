//! What a turn is "at" for the interface's live activity line (`control.Controller.turn`).
//!
//! The web page and the TUI both show one line per turn: thinking, writing, running a command (its description or
//! first line), retrying or compacting. This is the pure state transition; the event transport lives elsewhere.

use serde_json::{json, Value};

/// `control.doing(event, was)`: the new activity state, `was` when the event says nothing new, `None` when the turn
/// ended. `label` carries the model's description of the latest step across the thinking that follows it.
pub fn doing(event: &Value, was: Option<&Value>) -> Option<Value> {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    let mut label = serde_json::Map::new();
    if let Some(label_text) = was
        .and_then(|state| state.get("label"))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        label.insert("label".into(), Value::String(label_text.to_string()));
    }
    fn with_label(kind: &str, extra: Value, label: &serde_json::Map<String, Value>) -> Option<Value> {
        let mut out = serde_json::Map::new();
        out.insert("kind".into(), Value::String(kind.to_string()));
        if let Value::Object(extra) = extra {
            out.extend(extra);
        }
        out.extend(label.clone());
        Some(Value::Object(out))
    }
    match kind {
        "model_call" | "reasoning" | "tool_end" | "retry_end" => {
            if kind == "reasoning"
                && was.and_then(|state| state.get("kind")).and_then(Value::as_str) == Some("thinking")
            {
                return was.cloned();
            }
            with_label("thinking", json!({}), &label)
        }
        "text" => {
            if was.and_then(|state| state.get("kind")).and_then(Value::as_str) == Some("writing") {
                return was.cloned();
            }
            with_label("writing", json!({}), &label)
        }
        "tool_start" => {
            let args = event
                .get("args")
                .filter(|args| args.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let description = args
                .get("description")
                .and_then(Value::as_str)
                .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let description: String = description.chars().take(120).collect();
            let line = if !description.is_empty() {
                description.clone()
            } else {
                args.get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("")
                    .to_string()
            };
            if !description.is_empty() {
                label.insert("label".into(), Value::String(description));
            }
            let line: String = line.chars().take(160).collect();
            if event.get("name").and_then(Value::as_str) == Some("bash") {
                with_label("command", json!({ "text": line }), &label)
            } else {
                let name = event.get("name").and_then(Value::as_str).unwrap_or("");
                with_label("tool", json!({ "text": name }), &label)
            }
        }
        "retry" => with_label("retrying", json!({}), &label),
        "compaction_start" => with_label("compacting", json!({}), &label),
        "turn_end" | "idle" | "interrupt" => None,
        _ => was.cloned(),
    }
}
