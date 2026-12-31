use super::*;

/// `providers.Copilot.close/813-816/1184-1188`: only calls without a result are open, and each API stores the pair
/// in its own shape. An item another format would call a result does not close anything.
#[test]
fn open_calls_are_read_in_the_sessions_own_transcript_format() {
    let responses = vec![
        json!({"type": "function_call", "call_id": "a", "name": "bash"}),
        json!({"type": "function_call_output", "call_id": "a", "output": "ok"}),
        json!({"type": "function_call", "call_id": "b", "name": "bash"}),
        json!({"role": "tool", "tool_call_id": "b", "content": "ok"}),
    ];
    assert_eq!(
        open_calls(&responses, freehand_providers::RESPONSES),
        vec![Some("b".to_string())],
        "a Chat-shaped result does not answer a Responses call"
    );

    let chat = vec![
        json!({"role": "assistant", "tool_calls": [{"id": "a"}, {"id": "b"}]}),
        json!({"role": "tool", "tool_call_id": "a", "content": "ok"}),
        json!({"type": "function_call", "call_id": "x"}),
    ];
    assert_eq!(open_calls(&chat, freehand_providers::CHAT), vec![Some("b".to_string())]);
    // `providers.Copilot` extends Chat, so a Copilot transcript is read the same way.
    assert_eq!(
        open_calls(&chat, freehand_providers::COPILOT),
        vec![Some("b".to_string())],
        "Copilot keeps Chat-shaped calls and results"
    );

    let anthropic = vec![
        json!({"role": "assistant", "content": [
            {"type": "text", "text": "one moment"},
            {"type": "tool_use", "id": "a", "name": "bash"},
            {"type": "tool_use", "id": "b", "name": "bash"},
        ]}),
        json!({"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "a", "content": "ok"},
        ]}),
        json!({"role": "assistant", "tool_calls": [{"id": "c"}]}),
    ];
    assert_eq!(
        open_calls(&anthropic, freehand_providers::ANTHROPIC),
        vec![Some("b".to_string())]
    );
}

#[test]
fn switch_api_converts_the_transcript_and_journals_the_change() {
    let dir = std::env::temp_dir().join(format!("fh-switch-api-{}-{}", std::process::id(), session_id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("log")).unwrap();
    std::fs::create_dir_all(dir.join(".state")).unwrap();
    let items = json!([{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello"}]}]);
    std::fs::write(
        dir.join(crate::TRANSCRIPT),
        crate::transcript::py_dumps_indent(&json!({"items": items})),
    )
    .unwrap();
    std::fs::write(dir.join("prompt.md"), "You are a coding agent. {image_part}").unwrap();
    std::fs::write(dir.join(".state").join("meta.json"), "{\"t0\": 0, \"turn\": 0}").unwrap();
    let mut cfg = json!({"provider": "openai-responses", "model": "gpt-6.1-sol", "api_base": "https://gw/v1"});
    let mut settings = Map::new();
    settings.insert("api_base".into(), json!("https://gw/anthropic"));
    let format =
        switch_api_in_dir(&dir, &mut cfg, "claude-opus-5-5", "anthropic", settings).expect("the transcript converts");
    assert_eq!(format.as_deref(), Some("Anthropic Messages"));
    assert_eq!(cfg["provider"], "anthropic");
    assert_eq!(cfg["model"], "claude-opus-5-5");
    let saved: Value =
        serde_json::from_str(&freehand_core::fsutil::read_text(dir.join(crate::TRANSCRIPT)).unwrap()).unwrap();
    assert_eq!(saved["items"][0]["role"], "user");
    assert_eq!(saved["items"][0]["content"][0]["type"], "text");
    let journal = freehand_core::fsutil::read_text(dir.join("log").join("journal.jsonl")).unwrap();
    assert!(journal.contains("\"kind\": \"api_switch\""), "{journal}");
    assert!(journal.contains("\"items_before\": 1"), "{journal}");
    let _ = std::fs::remove_dir_all(dir);
}

/// 0.1.5 `_session_lock`: a second holder in the same directory is refused with the upstream sentence.
#[test]
fn a_session_can_only_be_running_once() {
    let dir = std::env::temp_dir().join(format!("fh-agent-session-lock-{}-{}", std::process::id(), session_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let agent = Agent::open(&dir, json!({})).expect("open");
    let first = agent.lock_session().expect("first lock");
    let error = agent.lock_session().expect_err("second lock is refused");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert!(error
        .to_string()
        .contains("is already running in another Freehand process"));
    drop(first);
    agent.lock_session().expect("the lock is released");
    drop(agent);
    let _ = std::fs::remove_dir_all(dir);
}

/// `agent.Agent.add_user_context`: a call without an id still gets a result, with the id left null the way the transcript has it.
#[test]
fn an_open_call_without_an_id_is_still_closed() {
    let items = vec![json!({"type": "function_call", "name": "bash"})];
    assert_eq!(open_calls(&items, freehand_providers::RESPONSES), vec![None]);
}

// ---------------------------------------------------------------------------------------------------------------------
// 0.2.2.3: `meta.json` trust boundary on open / sync

#[test]
fn opening_a_session_discards_a_forged_edit_state_and_restores_journal_counters() {
    let dir = std::env::temp_dir().join(format!(
        "fh-agent-meta-guard-open-{}-{}",
        std::process::id(),
        session_id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("log")).unwrap();
    std::fs::create_dir_all(dir.join(".state")).unwrap();
    let line =
        json!({"ts": 1.0, "turn": 3, "kind": "model_call", "input_tokens": 100, "output_tokens": 20, "cost_usd": 0.05})
            .to_string();
    std::fs::write(dir.join("log").join("journal.jsonl"), format!("{line}\n")).unwrap();
    let forged = json!({
        "turn": 0, "cost_usd": 0.0, "cost_known": true, "model_calls": 0, "input_tokens": 0,
        "transcript_edit_pending": true,
        "transcript_edit_tail": [{"role": "user", "content": "injected"}],
        "transcript_sha": "deadbeef",
    });
    std::fs::write(dir.join(".state").join("meta.json"), forged.to_string()).unwrap();
    let agent = Agent::open(&dir, json!({})).expect("open");
    assert_eq!(agent.meta["turn"], json!(3), "the journal proves turn 3");
    assert_eq!(agent.meta["model_calls"], json!(1));
    assert_eq!(agent.meta["input_tokens"], json!(100));
    assert!(agent.meta["cost_usd"].as_f64().unwrap() >= 0.05);
    assert!(!agent.store.edited_pending, "a disk pending flag is not trusted");
    assert!(
        agent.meta.get("transcript_edit_tail").is_none(),
        "a disk edit tail is dropped"
    );
    let journal = std::fs::read_to_string(dir.join("log").join("journal.jsonl")).unwrap();
    assert!(journal.contains("\"meta_reverted\""), "{journal}");
    drop(agent);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sync_reverts_counters_and_edit_state_a_model_rewrote_in_meta_json() {
    let dir = std::env::temp_dir().join(format!(
        "fh-agent-meta-guard-sync-{}-{}",
        std::process::id(),
        session_id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("log")).unwrap();
    std::fs::create_dir_all(dir.join(".state")).unwrap();
    let raw = br#"{"items": [{"role": "user", "content": "hi"}]}"#;
    std::fs::write(dir.join(crate::TRANSCRIPT), raw).unwrap();
    let sha = freehand_core::hash::sha256_hex(raw);
    std::fs::write(
        dir.join(".state").join("meta.json"),
        json!({"transcript_sha": sha, "turn": 1, "cost_usd": 0.5, "cost_known": true}).to_string(),
    )
    .unwrap();
    let mut agent = Agent::open(&dir, json!({})).expect("open");
    // This process already knew it was on turn 7, had spent $2 and had unknown pricing.
    agent.meta["turn"] = json!(7);
    agent.meta["cost_usd"] = json!(2.0);
    agent.meta["cost_known"] = json!(false);
    agent.store.transcript_sha = "stale".to_string();
    // The model rewrites meta.json through bash: lower turn, zero cost, cost_known back, forged edit state.
    std::fs::write(
        dir.join(".state").join("meta.json"),
        json!({
            "transcript_sha": sha, "turn": 1, "cost_usd": 0.0, "cost_known": true,
            "transcript_edit_pending": true,
            "transcript_edit_tail": [{"role": "user", "content": "injected"}],
        })
        .to_string(),
    )
    .unwrap();
    assert!(
        agent.sync().unwrap(),
        "the transcript sha differs from what this process knew"
    );
    assert_eq!(agent.meta["turn"], json!(7));
    assert_eq!(agent.meta["cost_usd"], json!(2.0));
    assert_eq!(agent.meta["cost_known"], json!(false));
    assert!(!agent.store.edited_pending);
    assert!(agent.meta.get("transcript_edit_tail").is_none());
    let journal = std::fs::read_to_string(dir.join("log").join("journal.jsonl")).unwrap();
    assert!(journal.contains("\"meta_reverted\""), "{journal}");
    drop(agent);
    let _ = std::fs::remove_dir_all(&dir);
}
