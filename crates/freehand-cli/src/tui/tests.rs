use super::*;

fn keys(bytes: &[u8]) -> Vec<Incoming> {
    let mut parser = Parser::default();
    parser.feed(bytes);
    parser.drain(Instant::now() + ESC_DELAY)
}

#[test]
fn sgr_mouse_reports_become_press_drag_and_release() {
    // `CSI < b ; x ; y M` with the button down is a press, `b` with bit 32 is a drag, `m` is the release.
    assert_eq!(
        keys(b"\x1b[<0;12;5M"),
        vec![Incoming::Mouse {
            press: true,
            drag: false,
            button: 0,
            row: 4,
            col: 11
        }]
    );
    assert_eq!(
        keys(b"\x1b[<32;12;5M"),
        vec![Incoming::Mouse {
            press: true,
            drag: true,
            button: 32,
            row: 4,
            col: 11
        }]
    );
    assert_eq!(
        keys(b"\x1b[<0;12;5m"),
        vec![Incoming::Mouse {
            press: false,
            drag: false,
            button: 0,
            row: 4,
            col: 11
        }]
    );
    // Wheel reports use buttons 64/65; they must not be read as a left-button press.
    assert_eq!(
        keys(b"\x1b[<64;12;5M"),
        vec![Incoming::Mouse {
            press: true,
            drag: false,
            button: 64,
            row: 4,
            col: 11
        }]
    );
    assert_eq!(
        keys(b"\x1b[<65;12;5M"),
        vec![Incoming::Mouse {
            press: true,
            drag: false,
            button: 65,
            row: 4,
            col: 11
        }]
    );
}

#[test]
fn the_terminal_appearance_reply_and_change_are_read() {
    // OSC 11 background reply: white is light, black is dark (`style.background_theme`).
    assert_eq!(keys(b"]11;rgb:ffff/ffff/ffff"), vec![Incoming::Theme("light")]);
    assert_eq!(keys(b"]11;rgb:0000/0000/0000\\"), vec![Incoming::Theme("dark")]);
    // The `CSI ?997` notification after `?2031h`/`?996n`.
    assert_eq!(keys(b"[?997;1n"), vec![Incoming::Theme("dark")]);
    assert_eq!(keys(b"[?997;2n"), vec![Incoming::Theme("light")]);
}

#[test]
fn mouse_tracking_is_reversible() {
    assert_eq!(mouse_tracking(true), "\x1b[?1002h");
    assert_eq!(mouse_tracking(false), "\x1b[?1002l");
}

#[test]
fn arrows_and_control_bytes_map_to_the_keys_the_table_reads() {
    assert_eq!(keys(b"\x1b[A"), vec![Incoming::Key(Key::parse("up"))]);
    assert_eq!(keys(b"\x1b[B"), vec![Incoming::Key(Key::parse("down"))]);
    assert_eq!(keys(b"\x1b[5~"), vec![Incoming::Key(Key::parse("pageup"))]);
    assert_eq!(keys(b"\x1b[6~"), vec![Incoming::Key(Key::parse("pagedown"))]);
    assert_eq!(keys(b"\x1b[3~"), vec![Incoming::Key(Key::parse("delete"))]);
    assert_eq!(keys(b"\x0f"), vec![Incoming::Key(Key::parse("ctrl+o"))]);
    assert_eq!(keys(b"\r"), vec![Incoming::Key(Key::parse("enter"))]);
    assert_eq!(keys(b"\x7f"), vec![Incoming::Key(Key::parse("backspace"))]);
}

#[test]
fn plain_text_and_utf8_arrive_one_character_at_a_time() {
    assert_eq!(
        keys("hi".as_bytes()),
        vec![Incoming::Key(Key::parse("h")), Incoming::Key(Key::parse("i")),]
    );
    assert_eq!(keys("中".as_bytes()), vec![Incoming::Key(Key::new("中"))]);
    // A lead byte split across two reads waits for its continuation.
    let mut parser = Parser::default();
    parser.feed(&[0xe4]);
    assert!(parser.drain(Instant::now()).is_empty());
    parser.feed(&[0xb8, 0xad]);
    assert_eq!(parser.drain(Instant::now()), vec![Incoming::Key(Key::new("中"))]);
}

#[test]
fn a_lone_esc_waits_and_then_arrives() {
    let mut parser = Parser::default();
    parser.feed(b"\x1b");
    let now = Instant::now();
    assert!(parser.drain(now).is_empty(), "a sequence may still follow");
    let later = now + ESC_DELAY + Duration::from_millis(1);
    assert_eq!(parser.drain(later), vec![Incoming::Key(Key::parse("esc"))]);
}

#[test]
fn alt_enter_and_kitty_enter_insert_a_line() {
    // `ESC CR` is xterm's Alt-Enter.
    assert_eq!(keys(b"\x1b\r"), vec![Incoming::Key(Key::parse("alt+enter"))]);
    // `CSI 13;2 u`: Shift-Enter under the kitty protocol.
    assert_eq!(keys(b"\x1b[13;2u"), vec![Incoming::Key(Key::parse("shift+enter"))]);
    // `CSI 27;2;13~`: the legacy spelling of the same key.
    assert_eq!(keys(b"\x1b[27;2;13~"), vec![Incoming::Key(Key::parse("shift+enter"))]);
}

#[test]
fn a_bracketed_paste_is_one_action() {
    let pasted = keys(b"\x1b[200~one\r\ntwo\x1b[201~");
    assert_eq!(pasted, vec![Incoming::Paste("one\ntwo".to_string())]);
}

#[test]
fn modifier_encoding_matches_xterm() {
    assert_eq!(keys(b"\x1b[1;3A"), vec![Incoming::Key(Key::parse("alt+up"))]);
    assert_eq!(keys(b"\x1b[1;5A"), vec![Incoming::Key(Key::parse("ctrl+up"))]);
}

#[test]
fn a_pipe_runs_every_line_and_leaves_on_quit() {
    let input = io::Cursor::new(b"hello\n/status\n/quit\nnever reached\n".to_vec());
    let mut output = Vec::new();
    let code = run_pipe(input, &mut output).expect("the pipe driver runs");
    assert_eq!(code, 0);
    let text = String::from_utf8(output).expect("utf-8 output");
    assert!(text.contains("hello"), "the message is printed: {text}");
    assert!(text.contains("not connected"), "the stub turn says what is missing");
    assert!(text.contains("Model"), "/status printed its rows");
    assert!(!text.contains("never reached"), "`/quit` stops reading");
    assert!(
        !text.contains("\x1b[?1049h"),
        "a pipe never enters the alternate screen"
    );
}

#[test]
fn an_empty_pipe_exits_without_blocking() {
    let mut output = Vec::new();
    assert_eq!(
        run_pipe(io::Cursor::new(Vec::new()), &mut output).expect("empty stdin"),
        0
    );
    assert!(output.is_empty());
}

#[test]
fn right_and_middle_mouse_buttons_never_select() {
    let mut app = App::new(40, 8);
    app.log.push(vec!["hello world".to_string()]);
    let before = app.frame();
    // A right press/drag/release is not a selection (0.2.1 `tui.py:_mouse`).
    dispatch(
        &mut app,
        Incoming::Mouse {
            press: true,
            drag: false,
            button: 2,
            row: 0,
            col: 2,
        },
    );
    dispatch(
        &mut app,
        Incoming::Mouse {
            press: true,
            drag: true,
            button: 34,
            row: 0,
            col: 8,
        },
    );
    dispatch(
        &mut app,
        Incoming::Mouse {
            press: false,
            drag: false,
            button: 2,
            row: 0,
            col: 8,
        },
    );
    assert_eq!(app.frame(), before, "no highlight from a non-left button");
    assert!(!app.has_selection());
}
