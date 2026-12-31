//! Unit tests for the control module: summaries, stream mapping, and upstream parity digests.

use super::*;
use serde_json::json;

#[test]
fn project_path_distinguishes_absent_from_explicit_null() {
    assert_eq!(
        project_path(&json!({ "project": "/a", "cwd": "/b" })),
        Some("/a".to_string())
    );
    assert_eq!(project_path(&json!({ "project": null, "cwd": "/b" })), None);
    assert_eq!(project_path(&json!({ "cwd": "/b" })), Some("/b".to_string()));
}

#[test]
fn item_summary_kinds_and_preview() {
    let user = item_summary(&json!({
        "role": "user",
        "content": "[harness] note\nsecond line",
    }));
    assert_eq!(user["kind"], "note");
    assert_eq!(user["preview"], "[harness] note second line");

    let call = item_summary(&json!({
        "type": "function_call",
        "arguments": "{\"command\":\"ls\"}",
    }));
    assert_eq!(call["kind"], "call");
    assert_eq!(call["preview"], "ls");

    let result = item_summary(&json!({ "type": "function_call_output", "output": "out" }));
    assert_eq!(result["kind"], "result");
    assert_eq!(result["preview"], "out");
}

/// `control.Controller.turn`: the streamed increments must reach the page while the reply arrives. They used to be
/// dropped here, so a turn showed nothing between `model_call` and `turn_end` (ledger 192).
#[test]
fn streamed_increments_become_interface_events() {
    let text = observed_event(
        "stream",
        &json!({"event": "response.output_text.delta", "data": {"delta": "hi"}}),
    )
    .expect("text delta");
    assert_eq!(text, json!({"type": "text", "delta": "hi"}));

    let reasoning = observed_event(
        "stream",
        &json!({"event": "response.reasoning_summary_text.delta", "data": {"delta": "why"}}),
    )
    .expect("reasoning delta");
    assert_eq!(reasoning, json!({"type": "reasoning", "delta": "why"}));

    for done in [
        "response.output_item.done",
        "response.completed",
        "response.reasoning_summary_part.done",
    ] {
        let event = observed_event("stream", &json!({ "event": done, "data": {} })).expect("a block end");
        assert_eq!(event, json!({"type": "block_end"}), "{done}");
    }

    // Anything the page does not draw stays out of the stream.
    assert_eq!(
        observed_event(
            "stream",
            &json!({"event": "response.reasoning_summary_text.done", "data": {}})
        ),
        None
    );

    assert_eq!(
        observed_event("compaction_start", &json!({})),
        Some(json!({"type": "compaction_start"}))
    );
    assert_eq!(
        observed_event("transport_fallback", &json!({"transport": "http"})),
        Some(json!({"type": "transport_fallback", "transport": "http"}))
    );
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

/// `ui.models_scope` over the same inputs Python's `json.dumps`/`hashlib` were run on. The
/// gateway case is the one the old implementation could not produce: its whole route is hashed as
/// `json.dumps(gw, sort_keys=True)`.
#[test]
fn models_scope_matches_the_python_digest() {
    let cases = [
        (
            json!({"provider":"openai-responses","model":"gpt-6.1-sol","gateway":{"api_base":"https://gw.example/v1","api_key_env":"GW_KEY","accounts":["a"]},"connection_id":"c1"}),
            "f1479109f22d9b9de018b0392a647a3a62b73900101d469ea82c1bf2b6d24911",
        ),
        (
            json!({"provider":"anthropic","model":"claude-opus-5-5","auth":"api_key","connection_id":"current"}),
            "63342324c99844ab394dbc91e4036d0c6a809cbd3e7653acde32e82b78b43306",
        ),
        (
            json!({"provider":"openai-chat","api_base":"https://api.deepseek.com/v1","api_key_env":"DEEPSEEK_API_KEY"}),
            "0f179cea967ca71b047918db62f7e8ab66d0508b0e701af3f1099eddfb8a651b",
        ),
        (
            json!({"provider":"openai-responses","model":"gpt-6.1-sol","api_base":"https://api.openai.com/v1","api_key_env":"OPENAI_API_KEY","auth":"auto","connection_id":"current"}),
            "0dcbf44101c5bbe403d3fa33662e705766069f45d52d719378707112db2cd0d0",
        ),
        (
            json!({"gateway":{"api_base":"https://gw.example/v1","api_key_env":"GW","accounts":["a"],"anthropic_api_base":"https://gw.example/anthropic"}}),
            "447a2bb175ce4a8aae6d7ac58d3a51969a8fdf67cd8bc78d5427bd54f74544b2",
        ),
    ];
    for (config, expected) in cases {
        assert_eq!(models_scope(&object(config.clone())), json!(expected), "{config}");
    }
}

/// `ui.service_text`: the plan branch is what `meta.auth`/`plan_signs` decides, and a private
/// address is one service whichever API it speaks.
#[test]
fn service_text_names_the_service_like_the_source() {
    let auth = std::env::temp_dir().join(format!("freehand-no-auth-{}.json", crate::hub::Hub::token()));
    let _ = fs::remove_file(&auth);
    let cases = [
        (
            json!({"provider":"openai-responses","model":"gpt-6.1-sol"}),
            "OpenAI API",
        ),
        (json!({"provider":"openai-responses","auth":"chatgpt"}), "ChatGPT plan"),
        (json!({"provider":"anthropic"}), "Anthropic API"),
        (json!({"provider":"copilot"}), "GitHub Copilot"),
        (json!({"provider":"openai-chat"}), "No service set"),
        (
            json!({"provider":"openai-chat","api_base":"https://openrouter.ai/api/v1"}),
            "OpenRouter API",
        ),
        (
            json!({"provider":"openai-chat","api_base":"https://chat.example/v1"}),
            "chat.example",
        ),
        (
            json!({"provider":"openai-responses","api_base":"https://gateway.example/v1"}),
            "gateway.example",
        ),
    ];
    for (config, expected) in cases {
        assert_eq!(service_text(&object(config.clone()), "", &auth), expected, "{config}");
    }
    // `kind` is the credential the last call was signed with; it wins over `plan_signs`.
    assert_eq!(
        service_text(&object(json!({"provider":"openai-responses"})), "chatgpt", &auth),
        "ChatGPT plan"
    );
}

/// `Snapshots.disabled` (`snapshots.Snapshots`): undo is off only for the person's own home (or a root folder).
#[test]
fn undo_off_is_the_home_folder_reason() {
    let home = home_dir();
    let sub = std::env::temp_dir().join(format!("freehand-undo-{}", crate::hub::Hub::token()));
    fs::create_dir_all(&sub).expect("dir");
    assert_eq!(
        undo_off_for(&home),
        json!(format!("undo is off when working directly in {}", home.display()))
    );
    assert_eq!(undo_off_for(&sub), Value::Null);
    let _ = fs::remove_dir_all(&sub);
}
