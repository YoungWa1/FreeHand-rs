//! Tests for the turn engine helpers.

use super::*;

#[test]
fn a_live_context_prompt_overrides_the_session_copy() {
    let mut cfg = json!({ "context_prompt": "old" });
    let settings: serde_json::Map<String, Value> = json!({ "context_prompt": "new" })
        .as_object()
        .cloned()
        .unwrap_or_default();
    apply_live_context_prompt(&mut cfg, &settings);
    assert_eq!(cfg["context_prompt"], "new");
}

#[test]
fn clearing_the_context_prompt_drops_the_session_copy() {
    // Saving an empty value removes the key from the settings file; the session's snapshot must not survive.
    let mut cfg = json!({ "context_prompt": "old", "model": "m" });
    let settings = serde_json::Map::new();
    apply_live_context_prompt(&mut cfg, &settings);
    assert!(cfg.get(k::CONTEXT_PROMPT).is_none());
    assert_eq!(cfg["model"], "m");
}

#[test]
fn a_non_object_config_is_left_alone() {
    let mut cfg = json!(null);
    let settings: serde_json::Map<String, Value> = json!({ "context_prompt": "new" })
        .as_object()
        .cloned()
        .unwrap_or_default();
    apply_live_context_prompt(&mut cfg, &settings);
    assert_eq!(cfg, Value::Null);
}

/// `control.Controller.observe` (0.2.0): a `request_user_input` result is shown through `questions.receipt`,
/// and `ok` is false when the receipt has no label (an unknown tool, a validation refusal).
#[test]
fn a_request_user_input_tool_end_carries_its_receipt() {
    let waiting = observed_event(
        "tool_end",
        &json!({
            "name": "request_user_input",
            "result": "{\"status\":\"pending\",\"request_id\":\"abc123\"}",
        }),
    )
    .expect("tool_end");
    assert_eq!(waiting["type"], "tool_end");
    assert_eq!(waiting["status"], "Asked");
    assert_eq!(waiting["output"], "Sent to the conversation");
    assert_eq!(waiting["ok"], true, "a labelled receipt is a success");

    let answered = observed_event(
        "tool_end",
        &json!({
            "name": "request_user_input",
            "result": "{\"status\":\"answered\",\"answers\":[{\"question\":\"Which?\",\"answer\":\"B\"}]}",
        }),
    )
    .expect("tool_end");
    assert_eq!(answered["status"], "Answered");
    assert_eq!(answered["output"], "Which? → B");

    // `ok = bool(status)`: no label means the call produced no usable result.
    let unknown = observed_event(
        "tool_end",
        &json!({ "name": "request_user_input", "result": "unknown tool request_user_input" }),
    )
    .expect("tool_end");
    assert_eq!(unknown["status"], "");
    assert_eq!(unknown["output"], "unknown tool request_user_input");
    assert_eq!(unknown["ok"], false);

    // Any other tool keeps the plain shape this build always had.
    let bash = observed_event("tool_end", &json!({ "name": "bash", "result": "out" })).expect("tool_end");
    assert_eq!(bash["ok"], true);
    assert_eq!(bash["status"], "");
}
