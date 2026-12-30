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

#[test]
fn persistent_servers_belong_to_their_resolved_folder() {
    let base = std::env::temp_dir().join(format!("fh-mcp-folder-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let first = base.join("first");
    let second = base.join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let home = base.join("home");
    let first_text = first.to_string_lossy().into_owned();
    let second_text = second.to_string_lossy().into_owned();
    let spec = |dir: &str, persistent: bool| serde_json::json!({"command": "npx", "args": ["srv"], "persistent": persistent, "cwd": dir});
    let a = spec(&first_text, true);
    let b = spec(&second_text, true);
    // The folder is part of the signature, and the persistent flag (not part of upstream's `_socket_path`
    // fields) does not split one server into two.
    assert_ne!(persistent_state(&home, "srv", &a), persistent_state(&home, "srv", &b));
    assert_eq!(
        persistent_state(&home, "srv", &a),
        persistent_state(&home, "srv", &spec(&first_text, false))
    );
    let resolved = path_text(&server_folder(&a));
    assert_eq!(resolved, path_text(&resolve_path(&first)));
    // A per-call server gets the configured cwd as given (relative stays relative to the caller).
    let built = server("srv", &serde_json::json!({"command": "npx", "cwd": "tools"}), 5.0);
    assert_eq!(built.cwd, Some(PathBuf::from("tools")));
    // Without an explicit cwd the folder is the repository root when inside one, else the folder itself.
    let repo = base.join("repo");
    let sub = repo.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let initialized = freehand_core::win::command("git")
        .args(["init", "-q"])
        .arg(&repo)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);
    if initialized {
        let plain = serde_json::json!({"command": "npx"});
        assert_eq!(
            path_text(&server_folder_in(&plain, &sub)),
            path_text(&resolve_path(&repo))
        );
    }
    let plain = serde_json::json!({"command": "npx"});
    assert!(server_folder_in(&plain, &base).is_absolute());
    let _ = std::fs::remove_dir_all(&base);
}
