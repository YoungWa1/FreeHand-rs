use freehand_core::activity::{doing, doing_kind};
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

    // `str(args.get("command") or "")`: falsy non-strings have no line, while a truthy number keeps Python's text.
    for (command, expected) in [
        (json!(null), ""),
        (json!(0), ""),
        (json!(false), ""),
        (json!(123), "123"),
    ] {
        let fallback = json!({"type": "tool_start", "name": "bash", "args": {"command": command}});
        assert_eq!(doing(&fallback, None).unwrap()["text"], expected);
    }
}

#[test]
fn activity_drops_labels_when_a_step_is_over_and_keeps_manual_retries() {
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
    assert_eq!(
        doing(&json!({"type": "model_call"}), Some(&state)),
        Some(json!({"kind": "thinking"})),
        "a command description belongs only to the running command"
    );
    let retrying = doing(&json!({"type": "turn_resume"}), None).expect("turn_resume");
    assert_eq!(retrying, json!({"kind": "retrying"}));
    assert_eq!(doing_kind(Some(&retrying)), Some("retrying"));
    assert_eq!(
        doing(&json!({"type": "model_call"}), Some(&retrying)),
        Some(retrying.clone()),
        "manual retry visibility survives the request's start"
    );
    assert_eq!(
        doing(&json!({"type": "retry_end"}), Some(&retrying)),
        Some(json!({"kind": "thinking"}))
    );
    assert_eq!(
        doing(&json!({"type": "retry"}), Some(&state)),
        Some(json!({"kind": "retrying"}))
    );
    assert_eq!(
        doing(&json!({"type": "compaction_start"}), Some(&state)),
        Some(json!({"kind": "compacting"}))
    );
    assert_eq!(doing(&json!({"type": "turn_end"}), Some(&state)), None);
    assert_eq!(doing(&json!({"type": "idle"}), Some(&state)), None);
    assert_eq!(doing(&json!({"type": "interrupt"}), Some(&state)), None);
    let writing = json!({"kind": "writing"});
    assert_eq!(doing(&json!({"type": "unknown"}), Some(&writing)), Some(writing));
}
