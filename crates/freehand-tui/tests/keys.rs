//! `A-M5-01`: every key row of `tui.py`'s `InputArea` produces the action upstream binds it to, and `A-M5-05`: the
//! non-TTY degradations are the upstream ones.
//!
//! The table test walks the bindings one row per line, in the order the docs list them; the tests after it are the
//! ones the table cannot express because the same key means different things in different states.

use freehand_tui::input::{
    accepts_keys, action_for, action_for_ctx, bracketed_paste, detect_mode, is_terminal, resolve_size, spinner_enabled,
    stdin_is_terminal, stdout_is_terminal, Action, Context, Finding, Key, Mode, Size, MODEL_BUSY,
    SEARCH_NEEDS_FULL_SCREEN,
};

fn act(spec: &str, ctx: &Context<'_>) -> Option<Action> {
    action_for_ctx(&Key::parse(spec), ctx)
}

fn insert(s: &str) -> Option<Action> {
    Some(Action::Insert(s.to_string()))
}

#[test]
fn table_matches_upstream() {
    // Default context: idle full-screen input, empty, no menu, no help, not searching, not scrolled.
    let ctx = Context::new("");
    let cases: &[(&str, Option<Action>)] = &[
        // tui.InputArea._bindings.token_operator.apply, 1038-1041 and the CSI-u patch at 59-62
        ("enter", Some(Action::Submit)),
        ("ctrl+j", Some(Action::Newline)),
        ("alt+enter", Some(Action::Newline)),
        ("shift+enter", Some(Action::Newline)),
        ("ctrl+enter", Some(Action::Newline)),
        // tui.InputArea._bindings.token_operator.begin, 1020-1028, 1030-1036
        ("up", Some(Action::HistoryPrev)),
        ("down", Some(Action::HistoryNext)),
        ("ctrl+p", Some(Action::HistoryPrev)),
        ("ctrl+n", Some(Action::HistoryNext)),
        // prompt_toolkit's own buffer keys, which upstream does not rebind
        ("left", Some(Action::MoveLeft)),
        ("right", Some(Action::MoveRight)),
        ("home", Some(Action::MoveHome)),
        ("end", Some(Action::MoveEnd)),
        ("backspace", Some(Action::Backspace)),
        ("delete", Some(Action::Delete)),
        // tui.InputArea._bindings._
        ("ctrl+g", Some(Action::EditInEditor)),
        ("ctrl+x", Some(Action::BeginCtrlX)),
        ("ctrl+e", Some(Action::MoveEnd)),
        ("ctrl+r", Some(Action::HistorySearch)),
        // tui.InputArea._bindings._
        ("alt+p", Some(Action::ModelPicker)),
        ("alt+shift+p", Some(Action::ModelPicker)),
        // tui.InputArea._bindings._
        ("ctrl+c", Some(Action::ArmCtrlC)),
        ("ctrl+d", Some(Action::Quit)),
        // tui.InputArea._bindings._
        ("?", Some(Action::ToggleHelp)),
        ("ctrl+v", Some(Action::PasteImage)),
        // tui.InputArea._bindings._
        ("ctrl+o", Some(Action::Fold)),
        ("ctrl+l", Some(Action::Redraw)),
        // tui.InputArea._bindings._
        ("pageup", Some(Action::PageUp)),
        ("pagedown", Some(Action::PageDown)),
        ("alt+up", Some(Action::JumpPrevMessage)),
        ("ctrl+up", Some(Action::JumpPrevMessage)),
        ("alt+down", Some(Action::JumpNextMessage)),
        ("ctrl+down", Some(Action::JumpNextMessage)),
        ("ctrl+end", None), // filter=scrolled, and the buffer has no binding for it
        // tui.InputArea._bindings._, 1064-1080
        ("ctrl+f", Some(Action::StartSearch)),
        ("esc", Some(Action::ArmEsc { clear: false })),
        // tui.InputArea._bindings._ (Tab only does something with the menu open) and prompt_toolkit insertion
        ("tab", None),
        ("a", insert("a")),
        ("!", insert("!")),
        ("A", insert("A")),
        ("F1", None),
    ];
    for (spec, expected) in cases {
        assert_eq!(act(spec, &ctx), expected.clone(), "key {spec}");
    }
    assert!(cases.len() >= 40, "the table itself must cover 40+ bindings");
}

#[test]
fn enter_after_a_backslash_adds_a_line() {
    let after_slash = Context::new("abc\\");
    assert_eq!(
        act("enter", &after_slash),
        Some(Action::Newline),
        "tui.InputArea._bindings.token_operator.apply"
    );
    // The `\` has to be before the cursor, not merely somewhere in the text.
    let before_slash = Context::new("abc\\").with_before_cursor("abc");
    assert_eq!(act("enter", &before_slash), Some(Action::Submit));
    assert_eq!(act("enter", &Context::new("abc")), Some(Action::Submit));
}

#[test]
fn end_scrolls_to_bottom_only_when_scrolled_back() {
    // tui.InputArea._bindings._: `filter=scrolled`; otherwise the buffer's own End (end of line) applies.
    let scrolled = Context::new("").with_scrolled();
    assert_eq!(act("end", &scrolled), Some(Action::ScrollBottom));
    assert_eq!(act("ctrl+end", &scrolled), Some(Action::ScrollBottom));
    assert_eq!(act("end", &Context::new("")), Some(Action::MoveEnd));
    assert_eq!(act("ctrl+end", &Context::new("")), None);
}

#[test]
fn menu_enter_has_three_outcomes() {
    // `/command`: complete and send (tui.InputArea._bindings.token_operator.apply).
    let command = Context::new("/").with_menu("/help");
    assert_eq!(act("enter", &command), Some(Action::MenuCompleteAndSubmit));
    // `/rename` waits for its argument: complete and add a space (tui.InputArea._bindings.token_operator.apply).
    let needs_arg = Context::new("/re").with_menu("/rename").with_needs_arg(true);
    assert_eq!(act("enter", &needs_arg), Some(Action::MenuCompleteWithSpace));
    // A command that is not in NEEDS_ARG sends even when needs_arg is set for another row.
    let plain = Context::new("/he").with_menu("/help").with_needs_arg(false);
    assert_eq!(act("enter", &plain), Some(Action::MenuCompleteAndSubmit));
    // `@file`: complete, never send (tui.InputArea._bindings.token_operator.apply).
    let file = Context::new("@sr").with_menu("@src/");
    assert_eq!(act("enter", &file), Some(Action::MenuComplete));
}

#[test]
fn menu_navigation_keys() {
    let menu = Context::new("/").with_menu("/help");
    assert_eq!(act("up", &menu), Some(Action::MenuPrev));
    assert_eq!(act("ctrl+p", &menu), Some(Action::MenuPrev));
    assert_eq!(act("down", &menu), Some(Action::MenuNext));
    assert_eq!(act("ctrl+n", &menu), Some(Action::MenuNext));
    assert_eq!(act("tab", &menu), Some(Action::MenuComplete));
}

#[test]
fn menu_suppresses_the_editor_and_history_search() {
    let menu = Context::new("/").with_menu("/help");
    // `~menu` on these three upstream (tui.InputArea._bindings._, 1082).
    assert_eq!(act("ctrl+g", &menu), None);
    assert_eq!(act("ctrl+r", &menu), None);
    assert_eq!(act("ctrl+x", &menu), None);
    // Without the menu they are bound again.
    assert_eq!(act("ctrl+g", &Context::new("/")), Some(Action::EditInEditor));
}

#[test]
fn history_prev_takes_back_a_queued_message() {
    // tui.InputArea._bindings.token_operator.begin: empty input, model busy, a message queued.
    let taking = Context::new("").with_busy().with_queued();
    assert_eq!(act("up", &taking), Some(Action::TakeBack));
    // A non-empty input goes to the history even while messages are queued.
    let typed = Context::new("hi").with_busy().with_queued();
    assert_eq!(act("up", &typed), Some(Action::HistoryPrev));
    // Up takes the queued message before it opens the help page (that binding has no `~helping`, tui.InputArea._bindings.token_operator.begin).
    let help_taking = Context::new("").with_busy().with_queued().with_help();
    assert_eq!(act("up", &help_taking), Some(Action::TakeBack));
    // Empty input, nothing queued: history.
    assert_eq!(act("up", &Context::new("")), Some(Action::HistoryPrev));
}

#[test]
fn help_page_keys() {
    let help = Context::new("").with_help();
    assert_eq!(act("up", &help), Some(Action::HelpPrev));
    assert_eq!(act("down", &help), Some(Action::HelpNext));
    assert_eq!(act("pageup", &help), Some(Action::HelpPrev));
    assert_eq!(act("pagedown", &help), Some(Action::HelpNext));
    assert_eq!(act("esc", &help), Some(Action::CloseHelp));
    // Enter still sends with the panel open: its filter does not exclude `helping`.
    assert_eq!(act("enter", &help), Some(Action::Submit));
}

#[test]
fn escape_chain_follows_upstream_priority() {
    // menu → help → busy → the double-press chain (tui.ScreenLog.press).
    let menu_and_help = Context::new("").with_menu("/help").with_help().with_busy();
    assert_eq!(act("esc", &menu_and_help), Some(Action::CloseMenu));
    let help_and_busy = Context::new("").with_help().with_busy().with_esc_again();
    assert_eq!(act("esc", &help_and_busy), Some(Action::CloseHelp));
    let busy = Context::new("").with_busy().with_esc_again();
    assert_eq!(act("esc", &busy), Some(Action::Interrupt));
    // Vi INSERT mode: Esc leaves INSERT for NORMAL (`tui.InputBuffer`).
    let vi_insert = Context::new("").with_vim(false);
    assert_eq!(act("esc", &vi_insert), Some(Action::ViNormal));
    let vi_normal = Context::new("").with_vim(true);
    assert_eq!(act("esc", &vi_normal), Some(Action::ArmEsc { clear: false }));
}

#[test]
fn escape_twice_clears_or_rewinds() {
    // First Esc with text: arm the "clear" variant (tui.InputBuffer.text).
    assert_eq!(act("esc", &Context::new("draft")), Some(Action::ArmEsc { clear: true }));
    // Second Esc within the window: clear, not rewind (tui.InputBuffer.text).
    assert_eq!(
        act("esc", &Context::new("draft").with_esc_again()),
        Some(Action::ClearInput)
    );
    // On an empty input it rewinds (tui.InputArea._bindings._).
    assert_eq!(act("esc", &Context::new("").with_esc_again()), Some(Action::Rewind));
    // Outside the window it arms again instead of acting.
    assert_eq!(act("esc", &Context::new("draft")), Some(Action::ArmEsc { clear: true }));
}

#[test]
fn ctrl_c_chain() {
    assert_eq!(
        act("ctrl+c", &Context::new("q").with_finding(Finding::Typing)),
        Some(Action::EndSearch),
        "tui.ScreenLog.search: the search ends first"
    );
    assert_eq!(act("ctrl+c", &Context::new("").with_busy()), Some(Action::Interrupt));
    assert_eq!(act("ctrl+c", &Context::new("draft")), Some(Action::ClearInput));
    assert_eq!(act("ctrl+c", &Context::new("").with_ctrl_c_again()), Some(Action::Quit));
    assert_eq!(act("ctrl+c", &Context::new("")), Some(Action::ArmCtrlC));
}

#[test]
fn ctrl_d_chain() {
    assert_eq!(
        act("ctrl+d", &Context::new("draft")),
        Some(Action::Delete),
        "tui.InputArea._bindings._"
    );
    assert_eq!(
        act("ctrl+d", &Context::new("").with_busy().with_ctrl_d_idle()),
        Some(Action::ArmCtrlD),
        "tui.InputArea.flash: flash, do not quit"
    );
    assert_eq!(act("ctrl+d", &Context::new("").with_busy()), Some(Action::Quit));
    assert_eq!(act("ctrl+d", &Context::new("")), Some(Action::Quit));
    // Ctrl-D carries `filter=typing`: no quit from inside the search box.
    assert_eq!(act("ctrl+d", &Context::new("").with_finding(Finding::Typing)), None);
}

#[test]
fn placeholder_is_deleted_whole() {
    let before = Context::new("[Image #1]").with_placeholder(true, false);
    assert_eq!(
        act("backspace", &before),
        Some(Action::DeletePlaceholder { before: true })
    );
    let after = Context::new("[Image #1]").with_placeholder(false, true);
    assert_eq!(act("delete", &after), Some(Action::DeletePlaceholder { before: false }));
    // Not next to a placeholder: the ordinary single-character delete.
    assert_eq!(act("backspace", &Context::new("ab")), Some(Action::Backspace));
    assert_eq!(act("delete", &Context::new("ab")), Some(Action::Delete));
}

#[test]
fn editor_sequence_ctrl_x_ctrl_e() {
    assert_eq!(act("ctrl+g", &Context::new("")), Some(Action::EditInEditor));
    // Ctrl-X alone starts the sequence (tui.InputArea._bindings._).
    assert_eq!(act("ctrl+x", &Context::new("")), Some(Action::BeginCtrlX));
    // Ctrl-E after Ctrl-X: the editor (tui.InputArea._bindings._).
    let pending = Context::new("").with_ctrl_x_pending();
    assert_eq!(act("ctrl+e", &pending), Some(Action::EditInEditor));
    // Ctrl-E alone: emacs end of line.
    assert_eq!(act("ctrl+e", &Context::new("")), Some(Action::MoveEnd));
}

#[test]
fn alt_p_while_busy_flashes() {
    assert_eq!(
        act("alt+p", &Context::new("").with_busy()),
        Some(Action::Flash(MODEL_BUSY)),
        "tui.InputArea._bindings._"
    );
    assert_eq!(act("alt+p", &Context::new("")), Some(Action::ModelPicker));
    assert_eq!(act("alt+shift+p", &Context::new("")), Some(Action::ModelPicker));
}

#[test]
fn search_state_keys() {
    let typing = Context::new("").with_finding(Finding::Typing);
    for key in ["ctrl+f", "enter", "up", "ctrl+p"] {
        assert_eq!(act(key, &typing), Some(Action::SearchOlder), "{key} steps older");
    }
    for key in ["down", "ctrl+n"] {
        assert_eq!(act(key, &typing), Some(Action::SearchNewer), "{key} steps newer");
    }
    // `n` / `N` steer only once the search is `moving` (tui.ScreenLog.search, 1197).
    assert_eq!(act("n", &typing), None);
    assert_eq!(act("N", &typing), None);
    let moving = Context::new("").with_finding(Finding::Moving);
    assert_eq!(act("n", &moving), Some(Action::SearchOlder));
    assert_eq!(act("N", &moving), Some(Action::SearchNewer));
    // Esc leaves the search eagerly, and Ctrl-C ends it too (tui.ScreenLog.search, 1202).
    assert_eq!(act("esc", &typing), Some(Action::EndSearch));
    assert_eq!(act("ctrl+c", &typing), Some(Action::EndSearch));
    // Ctrl-O has no filter: it still folds while the search is open (tui.ScreenLog.search).
    assert_eq!(act("ctrl+o", &typing), Some(Action::Fold));
}

#[test]
fn question_mark_and_vim_modes() {
    // Empty input: toggle the panel (tui.InputArea._bindings).
    assert_eq!(act("?", &Context::new("")), Some(Action::ToggleHelp));
    // With text it is an ordinary character.
    assert_eq!(act("?", &Context::new("hi")), insert("?"));
    // Vi NORMAL mode owns `?`; INSERT mode does not.
    assert_eq!(act("?", &Context::new("").with_vim(true)), None);
    assert_eq!(act("?", &Context::new("").with_vim(false)), Some(Action::ToggleHelp));
}

#[test]
fn non_tty_search_and_fold_degrade() {
    // Ctrl-F off the full screen: the sentence, not a search (tui.ScreenLog.search).
    for mode in [Mode::Inline, Mode::Pipe] {
        assert_eq!(
            act("ctrl+f", &Context::new("").with_mode(mode)),
            Some(Action::Flash(SEARCH_NEEDS_FULL_SCREEN)),
            "ctrl+f in {mode:?}"
        );
        assert_eq!(
            act("ctrl+o", &Context::new("").with_mode(mode)),
            Some(Action::PrintLastCommand),
            "ctrl+o in {mode:?}"
        );
    }
    // The full screen keeps both real behaviours.
    assert_eq!(act("ctrl+f", &Context::new("")), Some(Action::StartSearch));
    assert_eq!(act("ctrl+o", &Context::new("")), Some(Action::Fold));
}

#[test]
fn mode_detection_matches_upstream() {
    // ui.Renderer.images_viewed: a console passed in means inline, whatever the streams say.
    assert_eq!(detect_mode(true, true, true), Mode::Inline);
    assert_eq!(detect_mode(true, false, false), Mode::Inline);
    // Both streams a TTY and no console: full screen.
    assert_eq!(detect_mode(false, true, true), Mode::FullScreen);
    // Either stream not a TTY: a pipe.
    assert_eq!(detect_mode(false, true, false), Mode::Pipe);
    assert_eq!(detect_mode(false, false, true), Mode::Pipe);
    assert_eq!(detect_mode(false, false, false), Mode::Pipe);
    assert!(is_terminal(true, true));
    assert!(!is_terminal(true, false));
    assert!(!is_terminal(false, true));
}

#[test]
fn terminal_size_falls_back_to_80x24() {
    // tui.InputArea._layout for the width, tui.wait for the height: each falls back on its own.
    assert_eq!(resolve_size(None, None), Size { cols: 80, rows: 24 });
    assert_eq!(resolve_size(Some(120), None), Size { cols: 120, rows: 24 });
    assert_eq!(resolve_size(None, Some(40)), Size { cols: 80, rows: 40 });
    assert_eq!(resolve_size(Some(120), Some(40)), Size { cols: 120, rows: 40 });
    assert_eq!(Size::default(), Size::FALLBACK);
}

#[test]
fn spinner_only_on_a_tty_and_a_pipe_has_no_input_area() {
    // ui.tail_lines.
    assert!(spinner_enabled(true, true));
    assert!(!spinner_enabled(true, false));
    assert!(!spinner_enabled(false, true));
    // ui.tail_lines: a pipe never builds the input area; the other two modes do.
    assert!(!accepts_keys(Mode::Pipe));
    assert!(accepts_keys(Mode::FullScreen));
    assert!(accepts_keys(Mode::Inline));
    // The real probes only have to answer without panicking in a test process (stdout is a pipe there).
    let _ = (stdin_is_terminal(), stdout_is_terminal());
}

#[test]
fn bracketed_paste_normalises_line_endings() {
    // tui.InputArea._bindings._: CRLF and CR become LF for the host.
    let idle = Context::new("");
    assert_eq!(
        bracketed_paste("a\r\nb\rc", &idle),
        Action::Paste("a\nb\nc".to_string())
    );
    assert_eq!(
        bracketed_paste("one\ntwo", &idle),
        Action::Paste("one\ntwo".to_string())
    );
    // tui.ScreenLog.search: in the search box `\n` becomes a space; CR is a C0 control and is dropped on entry.
    let finding = Context::new("").with_finding(Finding::Typing);
    assert_eq!(bracketed_paste("a\r\nb", &finding), Action::Paste("a b".to_string()));
}

#[test]
fn suspend_only_where_sigtstp_exists() {
    // tui.InputArea._bindings: `hasattr(signal, "SIGTSTP")`; Windows has no Ctrl-Z suspension.
    #[cfg(unix)]
    assert_eq!(act("ctrl+z", &Context::new("")), Some(Action::Suspend));
    #[cfg(not(unix))]
    assert_eq!(act("ctrl+z", &Context::new("")), None);
}

#[test]
fn action_for_keeps_the_text_only_signature() {
    // The convenience entry takes the input text and means "cursor at its end".
    assert_eq!(action_for(&Key::parse("enter"), ""), Some(Action::Submit));
    assert_eq!(action_for(&Key::parse("enter"), "a\\"), Some(Action::Newline));
    assert_eq!(action_for(&Key::parse("up"), ""), Some(Action::HistoryPrev));
    assert_eq!(action_for(&Key::parse("?"), "hi"), insert("?"));
    assert_eq!(action_for(&Key::parse("ctrl+d"), ""), Some(Action::Quit));
}

#[test]
fn unbound_and_missing_keys_are_none() {
    let ctx = Context::new("");
    for key in ["F1", "insert", "ctrl+q", "ctrl+alt+p"] {
        assert_eq!(act(key, &ctx), None, "key {key}");
    }
    // A lone Ctrl is not a printable character either.
    assert_eq!(act("ctrl+a", &ctx), None);
}
