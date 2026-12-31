use super::*;

#[test]
fn escape_is_normalised_from_the_docs_spelling() {
    assert_eq!(Key::parse("escape"), Key::parse("esc"));
    assert_eq!(Key::parse("alt+escape"), Key::parse("alt+esc"));
}

#[test]
fn uppercase_letter_keys_carry_shift() {
    let n = Key::parse("N");
    assert_eq!((n.name.as_str(), n.shift), ("N", true));
    let n = Key::parse("shift+n");
    assert_eq!((n.name.as_str(), n.shift), ("N", true));
}

#[test]
fn mode_helpers_agree_with_each_other() {
    assert_eq!(detect_mode(false, true, true), Mode::FullScreen);
    assert!(accepts_keys(Mode::FullScreen));
    assert!(!accepts_keys(Mode::Pipe));
}

#[test]
fn a_picker_walks_its_lists_with_left_right_and_tab() {
    let ctx = Context::new("").with_modal();
    let action = |spec: &str| action_for_ctx(&Key::parse(spec), &ctx);
    assert_eq!(action("right"), Some(Action::NextList));
    assert_eq!(action("tab"), Some(Action::NextList));
    assert_eq!(action("left"), Some(Action::PrevList));
    assert_eq!(action("shift+tab"), Some(Action::PrevList));
    // Without a picker those keys are the buffer's own: ←/→ move the cursor, Tab does nothing here.
    let typing = Context::new("hi");
    assert_eq!(action_for_ctx(&Key::parse("right"), &typing), Some(Action::MoveRight));
    assert_eq!(
        action_for_ctx(&Key::parse("shift+tab"), &typing),
        None,
        "Tab completes only with the menu open"
    );
}

#[test]
fn an_answer_box_owns_the_keys_the_message_input_would_take() {
    let ctx = Context::new("").with_answering();
    let action = |spec: &str| action_for_ctx(&Key::parse(spec), &ctx);
    assert_eq!(action("f3"), Some(Action::SkipQuestion));
    assert_eq!(action("enter"), Some(Action::AnswerConfirm));
    assert_eq!(action("up"), Some(Action::AnswerPrev));
    assert_eq!(action("down"), Some(Action::AnswerNext));
    assert_eq!(action("esc"), Some(Action::SkipQuestion));
    assert_eq!(action("f3"), Some(Action::SkipQuestion));
    assert_eq!(action("f2"), Some(Action::CloseQuestion));
    assert_eq!(action("ctrl+c"), Some(Action::CloseQuestion));
    assert_eq!(action("y"), Some(Action::Insert("y".to_string())));
    // Ctrl-F, Ctrl-R, Ctrl-G, Ctrl-V, Alt-P and Ctrl-D are bound with `typing` upstream, so they do nothing
    // while a question is being answered — even with the model busy, which is when a question usually waits.
    let busy = Context::new("").with_answering().with_busy();
    for spec in ["ctrl+f", "ctrl+r", "ctrl+g", "ctrl+v", "alt+p", "ctrl+d"] {
        assert_eq!(
            action_for_ctx(&Key::parse(spec), &busy),
            None,
            "{spec} must not fire while answering"
        );
    }
    // `?` toggles the shortcut panel with `filter=empty & typing`, so here it is only a character of the answer.
    assert_eq!(
        action_for_ctx(&Key::parse("?"), &busy),
        Some(Action::Insert("?".to_string()))
    );
    // The answer key opens the first pending question when nothing is being answered yet (`filter=typing`).
    assert_eq!(
        action_for_ctx(&Key::parse("f2"), &Context::new("hi").with_question_pending()),
        Some(Action::OpenQuestion)
    );
    assert_eq!(
        action_for_ctx(&Key::parse("f2"), &Context::new("hi")),
        None,
        "with no question waiting F2 is unbound"
    );
    // 0.2.2: the configured answer key leaves an open dialog and opens a waiting request, taking priority over
    // the editing binding it has in common (Ctrl-Y is redo outside a question).
    let f4 = Key::parse("f4");
    let ctrl_y = Key::parse("ctrl+y");
    let open = Context::new("").with_answering().with_answer_key(f4.clone());
    assert_eq!(action_for_ctx(&f4, &open), Some(Action::CloseQuestion));
    assert_eq!(action_for_ctx(&Key::parse("f2"), &open), None);
    let plain = Context::new("hi")
        .with_question_pending()
        .with_answer_key(ctrl_y.clone());
    assert_eq!(action_for_ctx(&ctrl_y, &plain), Some(Action::OpenQuestion));
    let none = Context::new("hi").with_answer_key(ctrl_y.clone());
    assert_eq!(action_for_ctx(&ctrl_y, &none), Some(Action::Redo));
    // A paste keeps its spaces: the answer is one line (`data.replace("\n", " ")`).
    assert_eq!(bracketed_paste("a\nb", &ctx), Action::Paste("a b".to_string()));
    // Control characters and ESC never reach the input buffer; CR is normalised to LF first, tab survives.
    let typing = Context::new("hi");
    assert_eq!(
        bracketed_paste("a\x1b[2Jb\x1b]52;c;AA\x07\tc\r\nd\re\x00\x7f\u{9b}f", &typing),
        Action::Paste("a[2Jb]52;c;AA\tc\nd\nef".to_string())
    );
}

#[test]
fn delete_and_backspace_treat_a_placeholder_atomically_from_every_inside_position() {
    let token = "[Pasted text #1 +3 lines]";
    let text = format!("{token} tail");
    // Delete at the opening bracket, at every internal boundary up to just before `]`, removes the whole token.
    for cursor in 0..token.chars().count() {
        assert_eq!(
            placeholder_at(&text, cursor, false),
            Some((0, token.chars().count())),
            "Delete at {cursor} must select the whole placeholder"
        );
    }
    // Backspace after the token or inside it removes it whole; Backspace at its start edits the previous text.
    for cursor in 1..=token.chars().count() {
        assert_eq!(
            placeholder_at(&text, cursor, true),
            Some((0, token.chars().count())),
            "Backspace at {cursor} must select the whole placeholder"
        );
    }
    assert_eq!(placeholder_at(&text, 0, true), None);
    // Once the cursor is beyond the closing bracket, Delete edits the following text normally.
    let after = token.chars().count() + 1;
    assert_eq!(placeholder_at(&text, after, false), None);
    assert_eq!(placeholder_at(&text, after, true), None);
    // Text that only looks like an opening bracket is not a placeholder.
    assert_eq!(placeholder_at("[note] tail", 2, false), None);
    assert_eq!(placeholder_at(&format!("{token} tail"), after, true), None);
}
