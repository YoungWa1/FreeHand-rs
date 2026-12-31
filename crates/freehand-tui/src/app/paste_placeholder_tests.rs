use super::*;

fn big(label: &str) -> String {
    format!("{label}:{}", "x".repeat(1600))
}

#[test]
fn a_paste_body_containing_placeholder_text_is_expanded_once_without_looping() {
    let body = "[Pasted text #1 +2 lines] inner\n[Pasted text #1 got no close\nsecond line".to_string();
    let mut pastes = std::collections::BTreeMap::new();
    pastes.insert(1usize, body.clone());
    // Exact token: expands to the body verbatim; the placeholder-like text inside the body is not re-expanded.
    assert_eq!(
        expand_pastes("[Pasted text #1 +3 lines] tail", &pastes),
        format!("{body} tail")
    );
    // Modified placeholder (typed inside): bounded by the original string and leaves the tail intact.
    assert_eq!(
        expand_pastes("[Pasted text #1 edited] tail", &pastes),
        format!("{body} tail")
    );
    // Unterminated placeholder stops and leaves the remainder as it was.
    assert_eq!(expand_pastes("x [Pasted text #1", &pastes), "x [Pasted text #1");
}

#[test]
fn deleting_an_earlier_paste_never_reuses_an_id_that_is_still_in_the_input() {
    let mut app = App::new(100, 30);
    let first = big("first");
    let second = big("second");
    let third = big("third");
    app.key(Action::Paste(first));
    app.key(Action::Paste(second.clone()));
    assert_eq!(app.pastes.len(), 2);
    // Backspace just after token #1 removes only it; token #2 still owns id 2 while `pastes.len()` becomes 1.
    app.cursor = app.input.find(']').unwrap() + 1;
    app.key(Action::DeletePlaceholder { before: true });
    assert_eq!(app.pastes.len(), 1);
    assert_eq!(app.pastes.get(&2).map(String::as_str), Some(second.as_str()));
    app.cursor = app.input.chars().count();
    app.key(Action::Paste(third.clone()));
    assert_eq!(
        app.pastes.get(&2).map(String::as_str),
        Some(second.as_str()),
        "token #2 keeps its own body"
    );
    assert_eq!(app.pastes.get(&3).map(String::as_str), Some(third.as_str()));
    assert_eq!(
        expand_pastes(&app.input, &app.pastes),
        format!(" {second} {third} "),
        "the existing #2 token expands to the old body, not the new paste"
    );
}

#[test]
fn deleting_inside_a_paste_token_removes_the_whole_placeholder_and_never_leaves_broken_text() {
    let mut app = App::new(100, 30);
    app.key(Action::Paste(big("payload")));
    app.cursor = app.input.find(']').unwrap();
    assert!(app.cursor > 0);
    // Drive the real key table with this interface's context: Delete inside a placeholder must map to
    // DeletePlaceholder, not to the ordinary single-character Delete.
    let action = input::action_for_ctx(&input::Key::parse("delete"), &app.context()).expect("Delete is bound");
    assert_eq!(action, Action::DeletePlaceholder { before: false });
    app.key(action);
    assert!(
        app.input.trim().is_empty(),
        "the whole token is removed (only the separator space after it remains), got {:?}",
        app.input
    );
    assert!(app.pastes.is_empty());
}
