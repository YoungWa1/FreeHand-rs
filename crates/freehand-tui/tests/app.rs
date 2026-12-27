//! The interactive loop as a value: keys, the frame, a turn's events and the in-place replacement.
//!
//! Nothing here opens a terminal: the session and the turn are injected, so every case is deterministic and runs on
//! CI without a TTY. The cases follow `A-M5-01` (keys), `A-M5-03` (folding, no leftover `Running`), `A-M5-04`
//! (resize keeps the place), `A-M5-05` (pipe degradation) and the M5 requirements for the frame and the exit code.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use freehand_tui::app::{App, EmptySession, Image, Turn};
use freehand_tui::commands::{LoginResult, LoginUpdate, Session};
use freehand_tui::input::{self, action_for_ctx, Action, Key, Mode};
use freehand_tui::layout::Layout;
use freehand_tui::log::cells;
use serde_json::{json, Value};

/// What Ctrl-V says with nothing on the clipboard (`ui.Interactive.paste_image`): only macOS is told about Cmd+V.
/// 0.2.0 dropped that aside everywhere else, where the modifier is Ctrl and the sentence would be wrong.
const NO_IMAGE: &str = if cfg!(target_os = "macos") {
    "No image on the clipboard (Cmd+V pastes text)"
} else {
    "No image on the clipboard"
};

/// A turn whose events the test pushes by hand, in order.
#[derive(Clone, Default)]
struct Script {
    events: Rc<RefCell<VecDeque<Value>>>,
    started: Rc<RefCell<Vec<String>>>,
}

impl Script {
    fn push(&self, event: Value) {
        self.events.borrow_mut().push_back(event);
    }

    fn started(&self) -> Vec<String> {
        self.started.borrow().clone()
    }
}

struct Scripted(Script);

impl Turn for Scripted {
    fn start(&mut self, text: &str) -> Result<(), String> {
        self.0.started.borrow_mut().push(text.to_string());
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        self.0.events.borrow_mut().pop_front()
    }
}

fn harness(width: usize, height: usize) -> (App, Script) {
    let script = Script::default();
    let app = App::with_parts(
        width,
        height,
        Mode::FullScreen,
        Box::new(EmptySession),
        Box::new(Scripted(script.clone())),
    );
    (app, script)
}

fn type_text(app: &mut App, text: &str) {
    for ch in text.chars() {
        app.key(Action::Insert(ch.to_string()));
    }
}

fn send(app: &mut App, text: &str) {
    type_text(app, text);
    app.key(Action::Submit);
}

/// Close the running turn the way the agent does.
fn close_turn(app: &mut App, script: &Script) {
    script.push(json!({"type": "turn_end", "status": "done", "elapsed_s": 1.0}));
    app.pump();
}

fn lines(app: &App) -> &[String] {
    &app.log.lines
}

fn footer_width(app: &mut App) -> usize {
    let frame = app.frame();
    cells(frame.last().expect("a frame always has a footer"))
}

/// A session whose background sign-in the test drives by hand (F32).
struct LoginScript {
    updates: VecDeque<LoginUpdate>,
    pending: bool,
}

impl Session for LoginScript {
    fn poll_login(&mut self) -> Option<LoginUpdate> {
        let update = self.updates.pop_front();
        if matches!(update, Some(LoginUpdate::Done(_))) {
            self.pending = false;
        }
        update
    }

    fn login_pending(&self) -> bool {
        self.pending
    }
}

#[test]
fn background_login_lines_and_final_result_reach_the_log() {
    let mut updates = VecDeque::new();
    updates.push_back(LoginUpdate::Lines(vec!["Open https://example.test/auth".to_string()]));
    updates.push_back(LoginUpdate::Done(LoginResult::KeySaved {
        label: "OpenAI".to_string(),
        path: "auth.json".to_string(),
        env_name: None,
    }));
    let session = LoginScript { updates, pending: true };
    let mut app = App::with_parts(
        80,
        24,
        Mode::FullScreen,
        Box::new(session),
        Box::new(Scripted(Script::default())),
    );
    assert!(app.pump(), "the streamed line and final result are updates");
    assert!(lines(&app)
        .iter()
        .any(|line| line.contains("Open https://example.test/auth")));
    assert!(lines(&app)
        .iter()
        .any(|line| line.contains("API key saved in auth.json")));
    assert!(!app.session.login_pending());
    assert!(!app.pump(), "nothing left to do");
}

#[test]
fn submitting_writes_the_user_line_and_shows_running() {
    let (mut app, script) = harness(80, 24);
    type_text(&mut app, "hello model");
    assert_eq!(app.key(Action::Submit), None);

    assert!(app.is_busy(), "the turn is in flight");
    assert_eq!(script.started(), vec!["hello model".to_string()]);
    assert!(
        lines(&app).iter().any(|line| line.contains("hello model")),
        "the user's line is on screen"
    );
    assert!(
        lines(&app).iter().any(|line| line.contains("Running")),
        "Running … is the newest row"
    );
    assert_eq!(app.history, vec!["hello model".to_string()]);
}

#[test]
fn editing_respects_the_cursor() {
    let (mut app, _script) = harness(80, 24);
    type_text(&mut app, "abc");
    app.key(Action::MoveLeft);
    type_text(&mut app, "X");
    assert_eq!(app.input, "abXc");
    app.key(Action::Backspace);
    assert_eq!(app.input, "abc", "backspace takes the character before the cursor");
    app.key(Action::MoveHome);
    type_text(&mut app, ">");
    assert_eq!(app.input, ">abc");
    app.key(Action::MoveEnd);
    app.key(Action::Newline);
    type_text(&mut app, "z");
    assert_eq!(app.input, ">abc\nz");
    app.key(Action::MoveEnd);
    app.key(Action::Backspace);
    assert_eq!(app.input, ">abc\n");
}

#[test]
fn history_walks_back_and_forth_and_keeps_the_draft() {
    let (mut app, script) = harness(80, 24);
    send(&mut app, "one");
    close_turn(&mut app, &script);
    send(&mut app, "two");
    close_turn(&mut app, &script);
    type_text(&mut app, "draft");

    app.key(Action::HistoryPrev);
    assert_eq!(app.input, "two");
    app.key(Action::HistoryPrev);
    assert_eq!(app.input, "one");
    app.key(Action::HistoryNext);
    assert_eq!(app.input, "two");
    app.key(Action::HistoryNext);
    assert_eq!(app.input, "draft", "the unsent draft comes back");

    // A repeat of the newest entry is not stored twice (`tui.InputArea.give_back`).
    app.key(Action::ClearInput);
    send(&mut app, "two");
    close_turn(&mut app, &script);
    assert_eq!(app.history, vec!["one".to_string(), "two".to_string()]);
}

#[test]
fn a_turn_ends_in_place_and_never_leaves_running_behind() {
    let (mut app, script) = harness(80, 24);
    send(&mut app, "go");
    let before = lines(&app).len();
    let blocks_before = app.log.blocks.len();
    assert!(app
        .log
        .blocks
        .iter()
        .any(|block| block.lines.iter().any(|line| line.contains("Running"))));

    script.push(json!({"type": "model_call", "turn": 1}));
    script.push(json!({"type": "text", "delta": "hi there\n"}));
    script.push(json!({"type": "turn_end", "status": "replied", "elapsed_s": 3.0}));
    app.pump();

    assert!(!app.is_busy());
    assert!(
        !lines(&app).iter().any(|line| line.contains("Running")),
        "the placeholder was replaced, not left beside the answer"
    );
    assert!(lines(&app).iter().any(|line| line.contains("hi there")));
    assert!(lines(&app).iter().any(|line| line.contains("Worked for 3s")));
    assert_eq!(
        lines(&app).iter().filter(|line| line.contains("hi there")).count(),
        1,
        "the answer is printed once"
    );
    // The user block stays; the running block became the close block (no extra block was added for it).
    assert!(lines(&app).len() > before, "the reply itself still takes room");
    assert!(app.log.blocks.len() >= blocks_before);
    let last = app.log.blocks.last().expect("a block");
    assert!(
        last.lines.iter().any(|line| line.contains("Worked for 3s")),
        "the receipt is the last block"
    );
}

#[test]
fn a_turn_with_no_output_rewrites_the_placeholder_in_place() {
    let (mut app, script) = harness(80, 24);
    send(&mut app, "quiet");
    let running = app.running.expect("the placeholder is up");
    assert!(app.log.blocks.iter().any(|block| block.id == running));
    close_turn(&mut app, &script);

    assert!(!app.is_busy());
    assert!(
        app.log.blocks.iter().any(|block| block.id == running),
        "the same block is still there"
    );
    let receipt = app.log.blocks.last().expect("the receipt");
    assert!(
        receipt.lines.iter().any(|line| line.contains("Worked for 1s")),
        "rewritten, not appended"
    );
    assert!(!lines(&app).iter().any(|line| line.contains("Running")));
}

#[test]
fn fold_expands_history_in_place() {
    let (mut app, script) = harness(100, 24);
    send(&mut app, "run it");
    script.push(json!({"type": "model_call", "turn": 1}));
    script.push(json!({"type": "tool_start", "name": "bash", "args": {"command": "cargo test"}}));
    script.push(json!({
        "type": "tool_end",
        "name": "bash",
        "args": {"command": "cargo test"},
        "result": "all green\n[exit 0, 1.0s]",
    }));
    script.push(json!({"type": "turn_end", "status": "done", "elapsed_s": 2.0}));
    app.pump();

    assert!(lines(&app).iter().any(|line| line.contains("Ran 1 shell command")));
    assert!(!lines(&app).iter().any(|line| line.contains("Running")));
    let collapsed = lines(&app).len();
    assert!(
        !lines(&app).iter().any(|line| line.contains("$ cargo test")),
        "collapsed: no command lines"
    );

    app.key(Action::Fold);
    assert!(
        lines(&app).iter().any(|line| line.contains("$ cargo test")),
        "ctrl+o shows the command"
    );
    assert!(lines(&app).iter().any(|line| line.contains("all green")));
    assert_ne!(lines(&app).len(), collapsed, "expanding re-flows the history");

    app.key(Action::Fold);
    assert!(!lines(&app).iter().any(|line| line.contains("$ cargo test")));
}

#[test]
fn a_frame_is_log_then_menu_then_help_then_input_then_footer() {
    let (mut app, _script) = harness(80, 24);
    type_text(&mut app, "/he");
    let frame = app.frame();
    assert_eq!(
        cells(frame.last().expect("footer")),
        80,
        "the footer is exactly one screen wide"
    );
    assert!(
        frame
            .iter()
            .any(|line| line.contains("/help") && line.contains("commands and keys")),
        "menu row"
    );
    assert!(frame.iter().any(|line| line.starts_with(" › /he")), "the typed line");

    let (mut app, _script) = harness(80, 24);
    app.key(Action::ToggleHelp);
    let frame = app.frame();
    assert!(
        frame
            .iter()
            .any(|line| line.contains("quickly") || line.contains("commands")),
        "help rows"
    );
    assert!(
        frame.iter().any(|line| line.contains("for shortcuts")),
        "the footer hint stays"
    );
    assert_eq!(cells(frame.last().expect("footer")), 80);
}

#[test]
fn resize_rewraps_the_footer_and_keeps_the_reader_in_place() {
    let (mut app, _script) = harness(80, 24);
    for width in [20usize, 40, 80, 120] {
        app.resize(width, 24);
        assert_eq!(
            footer_width(&mut app),
            width,
            "footer width follows the terminal at {width}"
        );
        assert_eq!(app.layout.width, width);
        let _ = Layout::new(width, 24);
    }

    // Fill the screen, scroll up, resize: the same block stays at the top (`A-M5-04`).
    for index in 0..40 {
        app.log.push(vec![format!("line {index}")]);
    }
    app.resize(40, 10);
    app.frame();
    app.key(Action::PageUp);
    let scrolled = app.frame();
    let top = scrolled[0].clone();
    assert!(top.starts_with("line "), "the pane moved to a real line: {top:?}");
    app.resize(20, 10);
    let after = app.frame();
    assert!(
        after.iter().any(|line| line == &top),
        "the reader's line survived the resize"
    );
}

#[test]
fn quit_help_and_an_unknown_command() {
    let (mut app, _script) = harness(80, 24);
    type_text(&mut app, "/quit");
    assert_eq!(app.key(Action::Submit), Some(0), "`/quit` leaves with code 0");

    let (mut app, _script) = harness(80, 24);
    type_text(&mut app, "/exit");
    assert_eq!(app.key(Action::Submit), Some(0), "the `exit` alias leaves too");

    let (mut app, _script) = harness(80, 24);
    send(&mut app, "/help");
    assert!(
        lines(&app).iter().any(|line| line.starts_with("Conversation")),
        "/help lists the groups"
    );
    assert!(lines(&app).iter().any(|line| line.contains("/model")));

    let (mut app, _script) = harness(80, 24);
    send(&mut app, "/nope");
    assert!(lines(&app).iter().any(|line| line.contains("No command /nope")));
    assert_eq!(
        app.input, "/nope",
        "the unknown command goes back in the input (`ui.Interactive.command`)"
    );
}

#[test]
fn ctrl_d_and_double_ctrl_c_quit() {
    let (mut app, _script) = harness(80, 24);
    let quit = action_for_ctx(&Key::parse("ctrl+d"), &app.context());
    assert_eq!(app.key(quit.expect("ctrl+d is bound")), Some(0));

    let (mut app, _script) = harness(80, 24);
    let first = action_for_ctx(&Key::parse("ctrl+c"), &app.context()).expect("ctrl+c is bound");
    assert_eq!(app.key(first), None);
    let second = action_for_ctx(&Key::parse("ctrl+c"), &app.context()).expect("ctrl+c is bound");
    assert_eq!(app.key(second), Some(0), "the second Ctrl-C leaves");
}

#[test]
fn esc_twice_clears_the_message() {
    let (mut app, _script) = harness(80, 24);
    type_text(&mut app, "abc");
    let first = action_for_ctx(&Key::parse("esc"), &app.context()).expect("esc is bound");
    assert_eq!(first, Action::ArmEsc { clear: true });
    app.key(first);
    let second = action_for_ctx(&Key::parse("esc"), &app.context()).expect("esc is bound");
    assert_eq!(second, Action::ClearInput);
    app.key(second);
    assert!(app.input.is_empty());
}

#[test]
fn page_up_scrolls_back_and_end_returns() {
    let (mut app, _script) = harness(80, 12);
    for index in 0..40 {
        app.log.push(vec![format!("line {index}")]);
    }
    app.frame();
    app.key(Action::PageUp);
    let frame = app.frame();
    assert!(
        frame.iter().any(|line| line.contains("newer lines")),
        "the scroll marker is drawn"
    );
    app.key(Action::ScrollBottom);
    assert!(app.log.offset == 0);
    let frame = app.frame();
    assert!(!frame.iter().any(|line| line.contains("newer lines")));
}

#[test]
fn menu_completion_turns_a_prefix_into_the_command() {
    let (mut app, _script) = harness(80, 24);
    type_text(&mut app, "/he");
    app.key(Action::MenuComplete);
    assert_eq!(app.input, "/help");
    app.key(Action::Submit);
    assert!(lines(&app).iter().any(|line| line.starts_with("Conversation")));
}

#[test]
fn a_message_typed_while_busy_is_queued_and_sent_next() {
    let (mut app, script) = harness(80, 24);
    send(&mut app, "first");
    assert!(app.is_busy());
    send(&mut app, "second");
    assert_eq!(app.queued.len(), 1, "it waits for the running turn");
    close_turn(&mut app, &script);
    assert!(app.is_busy(), "the queued message started a turn of its own");
    assert_eq!(script.started(), vec!["first".to_string(), "second".to_string()]);
    assert!(lines(&app).iter().any(|line| line.contains("second")));
    assert_eq!(app.history, vec!["first".to_string(), "second".to_string()]);
}

#[test]
fn a_pipe_has_no_input_area() {
    let mut app = App::with_mode(Mode::Pipe, 80, 24);
    assert!(app.key(Action::Insert("x".to_string())).is_none());
    assert!(
        app.input.is_empty(),
        "a pipe never accepts keys (`ui.Renderer.images_viewed`)"
    );
    assert!(!input::accepts_keys(Mode::Pipe));
    let frame = app.frame();
    assert_eq!(
        frame.len(),
        1,
        "only the footer, since there is no input row and the log is empty"
    );
    assert!(frame[0].contains("freehand"), "the footer still names the model");
    assert_eq!(app.submit_text("hello"), None, "a piped line is a message, not a key");
    assert!(!app.is_busy(), "the stubbed turn ends at once");
    assert!(lines(&app).iter().any(|line| line.contains("not connected")));
}

#[test]
fn not_connected_says_so_and_closes_the_turn() {
    let mut app = App::new(80, 24);
    send(&mut app, "hello");
    assert!(!app.is_busy(), "the placeholder turn ends at once");
    assert!(
        lines(&app).iter().any(|line| line.contains("not connected")),
        "it says what is missing"
    );
    assert!(!lines(&app).iter().any(|line| line.contains("Running")));
}

/// A turn that answers the two driver-only calls: a clipboard image and an interrupt.
#[derive(Clone, Default)]
struct DriverTurn {
    image: Rc<RefCell<Option<Image>>>,
    interrupts: Rc<RefCell<usize>>,
}

impl Turn for DriverTurn {
    fn start(&mut self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        None
    }

    fn paste_image(&mut self) -> Option<Image> {
        self.image.borrow_mut().take()
    }

    fn interrupt(&mut self) {
        *self.interrupts.borrow_mut() += 1;
    }
}

fn driver_harness(token: Option<&str>) -> (App, DriverTurn) {
    let image = token.map(|token| Image {
        token: token.to_string(),
        bytes: Vec::new(),
        label: "clipboard".to_string(),
    });
    let turn = DriverTurn {
        image: Rc::new(RefCell::new(image)),
        ..DriverTurn::default()
    };
    let app = App::with_parts(80, 24, Mode::FullScreen, Box::new(EmptySession), Box::new(turn.clone()));
    (app, turn)
}

#[test]
fn ctrl_v_inserts_the_token_the_driver_read_from_the_clipboard() {
    let (mut app, turn) = driver_harness(Some("[Image #1]"));
    app.key(Action::PasteImage);
    assert_eq!(
        app.input, "[Image #1] ",
        "upstream adds the separating space itself (`ui.Interactive.activity`)"
    );
    assert_eq!(app.cursor, app.input.chars().count(), "the cursor follows the token");
    // The image was taken, not cloned: the driver owns the bytes and hands them over once.
    assert!(turn.image.borrow().is_none());

    // A second Ctrl-V with nothing left on the clipboard falls back to the upstream sentence.
    app.key(Action::PasteImage);
    assert_eq!(app.flash.as_ref().expect("a flash is set").0, NO_IMAGE);
    assert_eq!(
        app.input, "[Image #1] ",
        "the input is unchanged when there is no image"
    );
}

#[test]
fn ctrl_v_says_the_upstream_sentence_when_there_is_no_image() {
    let (mut app, _turn) = driver_harness(None);
    type_text(&mut app, "before ");
    app.key(Action::PasteImage);
    assert_eq!(app.input, "before ", "a refused paste leaves the message alone");
    assert_eq!(
        app.flash.as_ref().expect("a flash is set").0,
        NO_IMAGE,
        "the wording is `ui.Interactive.activity`"
    );
}

#[test]
fn an_empty_token_is_ignored_rather_than_flashed() {
    // `add_image` upstream has already explained the refusal in this case, so `paste_image` returns None there and
    // an empty token is the driver's way of saying the same: nothing is inserted and nothing new is flashed.
    let (mut app, _turn) = driver_harness(Some(""));
    app.key(Action::PasteImage);
    assert!(app.input.is_empty());
    assert!(app.flash.is_none());
}

#[test]
fn interrupt_tells_the_runtime_before_the_screen_closes_the_turn() {
    let (mut app, turn) = driver_harness(None);
    send(&mut app, "hello");
    assert!(app.is_busy());
    app.key(Action::Interrupt);
    assert_eq!(*turn.interrupts.borrow(), 1, "the runtime is told to cancel");
    assert!(!app.is_busy(), "and then the UI closes the turn");
    assert!(
        !lines(&app).iter().any(|line| line.contains("Running")),
        "the placeholder is gone"
    );
}

#[test]
fn interrupt_while_idle_does_not_call_the_runtime() {
    let (mut app, turn) = driver_harness(None);
    app.key(Action::Interrupt);
    assert_eq!(*turn.interrupts.borrow(), 0);
}
