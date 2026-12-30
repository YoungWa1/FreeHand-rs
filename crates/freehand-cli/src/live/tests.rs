use super::*;

#[test]
fn a_model_call_becomes_the_event_the_renderer_draws() {
    let event = observed_event("model_call", &json!({"turn": 3})).expect("model_call is drawn");
    assert_eq!(event, json!({"type": "model_call", "turn": 3}));
}

#[test]
fn a_tool_end_keeps_the_result_the_loop_reported() {
    let event = observed_event(
        "tool_end",
        &json!({"name": "bash", "args": {"command": "ls"}, "result": "[exit 0, 0.1s]"}),
    )
    .expect("tool_end is drawn");
    assert_eq!(event["name"], "bash");
    assert_eq!(event["result"], "[exit 0, 0.1s]");
}

#[test]
fn a_retry_is_passed_through_with_its_type() {
    let event = observed_event("retry", &json!({"reason": "429", "wait_s": 1.5})).expect("retry is drawn");
    assert_eq!(event["type"], "retry");
    assert_eq!(event["wait_s"], 1.5);
}

#[test]
fn kinds_the_screen_has_no_place_for_are_dropped() {
    assert!(observed_event("log", &json!({"message": "hi"})).is_none());
    assert!(observed_event("transcript_edit", &json!({"before": 1, "after": 2})).is_none());
}

#[test]
fn a_reply_reads_replied_and_a_stop_reads_interrupted() {
    assert_eq!(turn_status(&RunOutcome::Done), "replied");
    assert_eq!(turn_status(&RunOutcome::Replied), "replied");
    assert_eq!(turn_status(&RunOutcome::Cancelled), "interrupted");
    assert_eq!(turn_status(&RunOutcome::Error), "error");
}

#[test]
fn cost_is_empty_without_usage_and_approximate_on_a_plan() {
    assert_eq!(cost_text(0.0, false, "", 10, true), "");
    assert_eq!(cost_text(0.125, true, "", 0, true), "");
    assert_eq!(cost_text(0.125, true, "", 10, true), "$0.12");
    assert_eq!(cost_text(0.125, true, "chatgpt", 10, true), "≈$0.12 at API prices");
    assert_eq!(cost_text(0.125, true, "chatgpt", 10, false), "≈$0.12");
}

#[test]
fn tokens_are_abbreviated_the_way_python_does() {
    assert_eq!(kfmt(999.0), "999");
    assert_eq!(kfmt(1234.0), "1.2K");
    assert_eq!(kfmt(1_234_567.0), "1.2M");
}

#[test]
fn the_goodbye_line_says_how_to_come_back() {
    let mut shared = Shared::new(
        PathBuf::from("20261205-000000-abc123"),
        PathBuf::from("."),
        [("model".to_string(), json!("m"))].into_iter().collect(),
    );
    shared.input_tokens = 1200;
    shared.output_tokens = 40;
    shared.cost_usd = 0.5;
    let line = goodbye(&shared, "20261205-000000-abc123");
    assert!(
        line.starts_with("Session saved · 1.2K in · 40 out · $0.50 · "),
        "{line}"
    );
    assert!(
        line.ends_with("freehand -c resumes it here (or --resume 20261205-000000-abc123)"),
        "{line}"
    );
}

#[test]
fn a_snapshot_row_becomes_a_file_change_or_is_dropped() {
    let change = file_change(&json!({"status": "A", "path": "a.txt", "binary": false, "added": 3, "deleted": 0}))
        .expect("a row with a path");
    assert_eq!(change.status, 'A');
    assert_eq!(change.added, Some(3));
    assert!(file_change(&json!({"status": "M", "binary": true, "added": 0})).is_none());
}

#[test]
fn meta_counters_reach_the_fields_the_footer_reads() {
    let mut shared = Shared::new(
        PathBuf::from("s"),
        PathBuf::from("."),
        [("model".to_string(), json!("m"))].into_iter().collect(),
    );
    shared.apply_meta(&json!({
        "turn": 2, "model_calls": 3, "tool_calls": 1, "input_tokens": 900, "output_tokens": 40,
        "last_context_tokens": 1200, "cost_usd": 0.5, "cost_known": true,
    }));
    assert_eq!(shared.turn, 2);
    assert_eq!(shared.context_used, 1200);
    assert_eq!(shared.cost_usd, 0.5);
    assert_eq!(shared.model, "m");
}

#[test]
fn the_status_payload_carries_the_twelve_documented_fields() {
    let dir = std::env::temp_dir().join(format!("fh-status-payload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = json!({
        "model": "gpt-6.1-sol",
        "provider": "openai-responses",
        "reasoning_effort": "high",
        "context_window": 400000
    });
    let mut shared = Shared::new(dir.clone(), dir.clone(), cfg.as_object().unwrap().clone());
    shared.context_used = 1234;
    shared.input_tokens = 11;
    shared.output_tokens = 22;
    shared.cost_usd = 0.5;
    shared.t0 = Some(wall_secs() - 2.0);
    shared.status = "idle".to_string();
    let payload = status_payload(&shared);
    let mut keys: Vec<&str> = payload.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "context_window",
            "cost_usd",
            "cwd",
            "effort",
            "elapsed_s",
            "input_tokens",
            "last_context_tokens",
            "model",
            "output_tokens",
            "provider",
            "session",
            "status"
        ]
    );
    assert_eq!(payload["session"], json!(dir.file_name().unwrap().to_string_lossy()));
    assert_eq!(payload["model"], "gpt-6.1-sol");
    assert_eq!(payload["provider"], "openai-responses");
    assert_eq!(payload["effort"], "high");
    assert_eq!(payload["last_context_tokens"], 1234);
    assert_eq!(payload["context_window"], 400000);
    assert_eq!(payload["input_tokens"], 11);
    assert_eq!(payload["output_tokens"], 22);
    assert_eq!(payload["cost_usd"], 0.5);
    assert_eq!(payload["status"], "idle");
    assert!(payload["elapsed_s"].as_f64().unwrap() >= 1.9);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_are_written_with_pythons_layout() {
    // `json.dumps(indent=1)`: one key per line, one space of indent, then the newline the file writer adds. The
    // same serialiser writes `config.json`, and the acceptance tests compare those bytes.
    let text = store::py_dumps_indent_ascii(&json!({"editor_mode": "vim", "theme": "dark"}));
    let prefix = format!("{{{}{}", char::from(10), " \"editor_mode\": \"vim\",");
    assert!(text.starts_with(&prefix), "{text}");
    assert!(text.ends_with("}\n"), "{text}");
}

#[test]
fn the_interactive_shell_command_goes_through_the_approval_gate() {
    let dir = std::env::temp_dir().join(format!("fh-live-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 没有 extras.json：审批门默认开启（deny），缺失配置也拒绝危险命令。
    assert!(approval_refusal_in(&dir, "rm -rf /tmp/x", false).unwrap().is_some());
    std::fs::write(
        dir.join("extras.json"),
        r#"{"approval":{"enabled":true,"mode":"deny"}}"#,
    )
    .unwrap();
    assert!(approval_refusal_in(&dir, "rm -rf /tmp/x", false).unwrap().is_some());
    assert!(
        approval_refusal_in(&dir, "rm -rf /tmp/x", true).unwrap().is_none(),
        "--yolo allows"
    );
    assert!(approval_refusal_in(&dir, "cargo test", false).unwrap().is_none());
    assert!(
        approval_refusal_in(&dir, "cmd /c \"del /f/s/q C:/x\"", false)
            .unwrap()
            .is_some(),
        "interpreter chains go through the same rules"
    );
    // 损坏的 extras.json 与未知模式：失败关闭。
    std::fs::write(dir.join("extras.json"), "{not json").unwrap();
    assert!(approval_refusal_in(&dir, "cargo test", false).is_err());
    std::fs::write(
        dir.join("extras.json"),
        r#"{"approval":{"enabled":true,"mode":"weird"}}"#,
    )
    .unwrap();
    assert!(approval_refusal_in(&dir, "cargo test", false).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_transcript_edit_with_a_token_estimate_reaches_the_interface() {
    let event = observed_event(
        "transcript_edit",
        &json!({"tokens_before": 48_000, "tokens_after_est": 9_600, "when": "threshold", "viewed": []}),
    )
    .expect("a token-estimated edit is forwarded for the TUI slam");
    assert_eq!(event["type"], json!("transcript_edit"));
    assert_eq!(event["tokens_after_est"], json!(9_600));
    assert!(observed_event("transcript_edit", &json!({"before": 1, "after": 2})).is_none());
}

#[test]
fn a_later_interactive_message_has_no_custom_context_prefix() {
    // 0.2.2 removed the `custom_context` setting and its block from later turns.
    let cwd = std::env::current_dir().unwrap();
    let shared = Arc::new(Mutex::new(Shared::new(
        PathBuf::from("20261230-000000-abc123"),
        cwd.clone(),
        Map::new(),
    )));
    shared.lock().unwrap().fresh = false;
    assert_eq!(question_box::first_message(&shared, &cwd, "hello"), "hello");
}
