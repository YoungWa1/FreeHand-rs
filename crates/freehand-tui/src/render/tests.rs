use super::*;

#[test]
fn markdown_tables_keep_columns_aligned() {
    let lines = markdown_lines(
        "| name | n |
| --- | ---: |
| a | 22 |
| bb | 3 |",
    );
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[0].starts_with("name"), "{lines:?}");
    assert!(lines[0].trim_end().ends_with("n"), "{lines:?}");
    assert!(lines[2].starts_with("a "), "{lines:?}");
    assert!(lines[2].trim_end().ends_with("22"), "{lines:?}");
    assert!(lines[3].starts_with("bb"), "{lines:?}");
}
use serde_json::json;

fn render(events: &[Value], width: usize) -> Vec<String> {
    let mut renderer = Renderer::with_width(width);
    for event in events {
        renderer.event(event);
    }
    renderer.lines().to_vec()
}

/// Tool output wraps at the pane's width instead of being cut with an ellipsis: a long `cat` stays readable
/// (`ui.py`'s `gutter` renders every line at the width, so upstream never loses the rest).
#[test]
fn long_tool_output_wraps_instead_of_being_cut() {
    let long = "z".repeat(120);
    let mut renderer = Renderer::with_width(40);
    // A non-bash tool renders through `elbow`, the block that used to cut each output line with `fit`.
    renderer.event(&json!({"type": "tool_start", "name": "read", "args": {"path": "big.txt"}}));
    renderer.event(&json!({"type": "tool_end", "name": "read", "args": {"path": "big.txt"}, "result": long}));
    let lines = renderer.lines().to_vec();
    let body: Vec<&String> = lines.iter().filter(|line| line.contains('z')).collect();
    assert!(
        body.len() >= 3,
        "120 z's at 40 cells are at least three rows: {lines:?}"
    );
    assert!(body.iter().all(|line| !line.contains('…')), "nothing is cut: {lines:?}");
    let joined: String = body.iter().map(|line| line.as_str()).collect();
    assert_eq!(joined.matches('z').count(), 120, "every character survives: {lines:?}");
}

fn reply_events(text: &str) -> Vec<Value> {
    vec![
        json!({"type": "user", "text": "hi"}),
        json!({"type": "model_call", "turn": 1}),
        json!({"type": "text", "delta": text}),
        json!({"type": "turn_end", "status": "replied", "elapsed_s": 3.0}),
    ]
}

#[test]
fn empty_input_renders_nothing() {
    let mut renderer = Renderer::with_width(40);
    assert!(renderer.event(&json!({"type": "model_call"})).is_empty());
    assert!(renderer.lines().is_empty());
}

#[test]
fn a_reply_has_no_padding_above_or_below() {
    let lines = render(&reply_events("Just one line.\n"), 60);
    assert_eq!(lines.len(), 5);
    assert!(lines[0].starts_with(" › hi"));
    assert_eq!(lines[1], PIPE);
    assert_eq!(lines[2], format!("{BRANCH}Just one line."));
    assert_eq!(lines[3], PIPE);
    assert_eq!(lines[4], " ╰─ ✓ Worked for 3s");
}

#[test]
fn a_running_command_is_replaced_not_appended() {
    let mut renderer = Renderer::with_width(80);
    renderer.event(&json!({"type": "user", "text": "go"}));
    renderer.event(&json!({"type": "model_call", "turn": 1}));
    renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "ls"}}));
    let running = renderer.lines().to_vec();
    assert!(running.iter().any(|line| line.contains("Listing 1 directory")));
    renderer.event(&json!({"type": "tool_end", "name": "bash", "args": {"command": "ls"}, "result": "[exit 0, 0.1s]"}));
    let lines = renderer.lines().to_vec();
    assert_eq!(lines.len(), running.len(), "the same block was rewritten, not appended");
    assert!(lines.iter().any(|line| line.contains("Listed 1 directory")));
    assert!(!lines.iter().any(|line| line.contains("Listing")));
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("listing") || line.contains("Listing"))
            .count(),
        0
    );
}

#[test]
fn wide_characters_are_measured_in_cells() {
    assert_eq!(cells("中文"), 4);
    let lines = render(&reply_events("中文回复\n"), 20);
    assert_eq!(lines[2], format!("{BRANCH}中文回复"));
}

#[test]
fn a_command_group_summarises_by_kind() {
    let mut renderer = Renderer::with_width(80);
    renderer.event(&json!({"type": "user", "text": "go"}));
    renderer.event(&json!({"type": "model_call", "turn": 1}));
    renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "ls"}}));
    renderer.event(&json!({"type": "tool_end", "name": "bash", "args": {"command": "ls"}, "result": "[exit 0, 0.1s]"}));
    assert!(renderer.lines().iter().any(|line| line == " ├─ Listed 1 directory"));
}

#[test]
fn markdown_lists_and_code_match_rich() {
    let text = "before\n\n- one\n- two\n\n```\nprint(1)\n```\n\nafter";
    let lines = markdown_lines(text);
    assert_eq!(lines, vec!["before", "", "- one", "- two", "", "print(1)", "", "after"]);
}

#[test]
fn long_tool_output_is_cropped_with_a_note() {
    let mut renderer = Renderer::with_width(100);
    renderer.event(&json!({"type": "user", "text": "go"}));
    renderer.event(&json!({"type": "model_call", "turn": 1}));
    renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "cargo test"}}));
    let output = format!("{}\n[exit 1, 1.2s]", vec!["line"; 400].join("\n"));
    renderer.event(&json!({"type": "tool_end", "name": "bash", "args": {"command": "cargo test"}, "result": output}));
    let lines = renderer.lines().to_vec();
    assert!(lines.iter().any(|line| line.contains("earlier lines")));
    assert!(lines.iter().any(|line| line.contains("1 failed")));
}
#[test]
fn redirections_are_classified_as_writes_without_look_around() {
    // Each of these used to fall through to the first word because the pattern could not compile.
    assert_eq!(command_kind("ls > out.txt"), "run", "a redirect writes a file");
    assert_eq!(command_kind("echo hi >> log"), "run", "an append writes a file");
    assert_eq!(command_kind("cat x | tee y"), "run", "tee writes");
    assert_eq!(command_kind("sed -i s/a/b/ f"), "run", "sed -i writes");
    // The exceptions the pattern exists for: a list whose stderr is dropped is still a list.
    assert_eq!(command_kind("ls"), "list");
    assert_eq!(command_kind("ls 2>/dev/null"), "list");
    assert_eq!(command_kind("ls >/dev/null"), "list");
    assert_eq!(
        command_kind("cmd 2>&1"),
        "run",
        "an fd duplication is not a file redirect"
    );
}
