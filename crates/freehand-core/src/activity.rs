//! What a turn is "at" for the interface's live activity line (`control.doing`, 0.2.2).
//!
//! The web page and the TUI both show one line per turn: thinking, writing, running a command (its description or
//! first line), retrying or compacting. This is the pure state transition; the event transport lives elsewhere.

use serde_json::{json, Map, Value};

use crate::py::{py_str, truthy};

/// The `kind` of a [`doing`] state, if it has one.
pub fn doing_kind(state: Option<&Value>) -> Option<&str> {
    state.and_then(|state| state.get("kind")).and_then(Value::as_str)
}

/// `control.doing(event, was)`: the new activity state, `was` when the event says nothing new, and `None` once the
/// turn ended.
///
/// 0.2.2 keeps a manual retry visible until the first response event and drops a step's description when the turn
/// returns to thinking or starts compacting; a described command owns its label only while it runs.
pub fn doing(event: &Value, was: Option<&Value>) -> Option<Value> {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    if kind == "model_call" && doing_kind(was) == Some("retrying") {
        return was.cloned();
    }
    if matches!(kind, "model_call" | "reasoning" | "tool_end" | "retry_end") {
        return if doing_kind(was) == Some("thinking") {
            was.cloned()
        } else {
            Some(json!({"kind": "thinking"}))
        };
    }
    if kind == "text" {
        return if doing_kind(was) == Some("writing") {
            was.cloned()
        } else {
            Some(json!({"kind": "writing"}))
        };
    }
    if kind == "tool_start" {
        let empty = Map::new();
        let args = event.get("args").and_then(Value::as_object).unwrap_or(&empty);
        let description = match args.get("description").and_then(Value::as_str) {
            Some(text) => text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(120)
                .collect::<String>(),
            None => String::new(),
        };
        let command = match args.get("command").filter(|value| truthy(value)) {
            Some(value) => py_str(value),
            None => String::new(),
        };
        let line = if !description.is_empty() {
            description.clone()
        } else {
            command
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("")
                .to_string()
        };
        let line: String = line.chars().take(160).collect();
        let name = match event.get("name").filter(|value| truthy(value)) {
            Some(value) => py_str(value),
            None => String::new(),
        };
        let mut state = Map::new();
        if name == "bash" {
            state.insert("kind".into(), Value::String("command".into()));
            state.insert("text".into(), Value::String(line));
        } else {
            state.insert("kind".into(), Value::String("tool".into()));
            state.insert("text".into(), Value::String(name));
        }
        if !description.is_empty() {
            state.insert("label".into(), Value::String(description));
        }
        return Some(Value::Object(state));
    }
    if matches!(kind, "turn_resume" | "retry") {
        return Some(json!({"kind": "retrying"}));
    }
    if kind == "compaction_start" {
        return Some(json!({"kind": "compacting"}));
    }
    if matches!(kind, "turn_end" | "idle" | "interrupt") {
        return None;
    }
    was.cloned()
}
