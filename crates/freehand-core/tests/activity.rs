use freehand_core::activity::doing;
use serde_json::json;

#[test]
fn test_activity_prefers_a_bounded_plain_text_description_and_keeps_command_fallback() {
    let event = json!({"type": "tool_start", "name": "bash", "args": {"command": "  pytest -q\nmore"}});
    assert_eq!(doing(&event, None).unwrap()["text"], "pytest -q");
    for value in [serde_json::Value::Null, json!({}), json!(5), json!("  ")] {
        let mut event = event.clone();
        event["args"]["description"] = value;
        assert_eq!(doing(&event, None).unwrap()["text"], "pytest -q");
    }
    let mut event = event;
    event["args"]["description"] = json!("  检查\n 回归测试 ");
    assert_eq!(doing(&event, None).unwrap()["text"], "检查 回归测试");
    event["args"]["description"] = json!("x".repeat(500));
    assert_eq!(
        doing(&event, None).unwrap()["text"].as_str().unwrap().chars().count(),
        120
    );
}

#[test]
fn activity_keeps_the_label_while_thinking_and_ends_on_idle() {
    let thinking = json!({"type": "model_call"});
    let state = doing(&thinking, None).expect("thinking");
    assert_eq!(state["kind"], "thinking");
    let reasoning = json!({"type": "reasoning"});
    assert_eq!(doing(&reasoning, Some(&state)), Some(state.clone()));
    let started =
        json!({"type": "tool_start", "name": "bash", "args": {"description": "Run tests", "command": "pytest"}});
    let state = doing(&started, Some(&state)).expect("command");
    assert_eq!(state["kind"], "command");
    assert_eq!(state["text"], "Run tests");
    assert_eq!(state["label"], "Run tests");
    assert_eq!(doing(&json!({"type": "turn_end"}), Some(&state)), None);
}
