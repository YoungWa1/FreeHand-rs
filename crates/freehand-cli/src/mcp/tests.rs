use super::*;

#[test]
fn describe_prefers_the_url_and_lists_the_whole_command() {
    assert_eq!(describe(&serde_json::json!({"url": "https://x"})), "https://x");
    assert_eq!(
        describe(&serde_json::json!({"command": "npx", "args": ["-y", "srv", "--flag"]})),
        "npx -y srv --flag"
    );
}

#[test]
fn only_entries_that_say_how_to_start_are_known() {
    let settings = serde_json::json!({
        "mcp_servers": {
            "a": {"command": "npx"},
            "b": {"url": "http://x"},
            "c": {"env": {}},
            "d": {"command": ""},
            "e": "not an object"
        }
    });
    let known = servers(settings.as_object().unwrap());
    assert_eq!(known.keys().cloned().collect::<Vec<_>>(), vec!["a", "b"]);
}

#[test]
fn repr_and_names_follow_python() {
    assert_eq!(py_repr("x"), "'x'");
    assert_eq!(py_repr("it's"), "\"it's\"");
    assert!(valid_server_name("a-1_b.c"));
    assert!(!valid_server_name("_a"));
    assert!(!valid_server_name("a/b"));
}

#[test]
fn result_text_keeps_text_and_renders_the_rest() {
    let text = result_text(&serde_json::json!({
        "content": [{"type": "text", "text": "hello"}, {"type": "resource", "resource": {"uri": "file:///a"}}]
    }));
    assert_eq!(text, "hello\n[resource file:///a]");
    let structured = result_text(&serde_json::json!({"content": [], "structuredContent": {"a": 1}}));
    assert_eq!(structured, "{\n \"a\": 1\n}");
}

#[test]
fn base64_round_trips_the_standard_alphabet() {
    assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
    assert_eq!(decode_base64("aGVs bG8=").unwrap(), b"hello");
    assert!(decode_base64("not base64!").is_none());
}
