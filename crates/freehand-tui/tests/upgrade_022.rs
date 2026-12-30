//! 0.2.2 in the value interface: question cards that keep the draft, numbered choices, the review page, the
//! configurable answer key, clicks on cards and web links, link colouring, and clipboard image errors.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use freehand_agent::questions::Questions;
use freehand_tui::app::{App, EmptySession, Image, Turn};
use freehand_tui::input::{self, Action, Key, Mode};
use freehand_tui::log::cells;
use freehand_tui::render::Renderer;
use std::time::Duration;

use freehand_tui::app::TYPING_PAUSE;
use serde_json::{json, Value};

struct TestTurn {
    opened: Rc<RefCell<Vec<String>>>,
    copied: Rc<RefCell<Vec<String>>>,
    open_ok: Rc<Cell<bool>>,
    pasted: Rc<RefCell<Vec<bool>>>,
    paste_script: Rc<RefCell<VecDeque<Result<Option<Image>, String>>>>,
}

impl Default for TestTurn {
    fn default() -> Self {
        Self {
            opened: Rc::default(),
            copied: Rc::default(),
            open_ok: Rc::new(Cell::new(false)),
            pasted: Rc::default(),
            paste_script: Rc::new(RefCell::new(VecDeque::new())),
        }
    }
}

impl Turn for TestTurn {
    fn start(&mut self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        None
    }

    fn paste_image_result(&mut self, pasted: bool) -> Result<Option<Image>, String> {
        self.pasted.borrow_mut().push(pasted);
        self.paste_script.borrow_mut().pop_front().unwrap_or(Ok(None))
    }

    fn open_url(&mut self, url: &str) -> bool {
        self.opened.borrow_mut().push(url.to_string());
        self.open_ok.get()
    }

    fn copy_text(&mut self, text: &str) {
        self.copied.borrow_mut().push(text.to_string());
    }
}

fn question_box() -> (Arc<Questions>, Arc<Mutex<Vec<String>>>) {
    let sent: Arc<Mutex<Vec<String>>> = Arc::default();
    let outbox = sent.clone();
    let questions = Questions::new(
        || {},
        move |text| {
            outbox.lock().unwrap().push(text.to_string());
            Ok(())
        },
    );
    (Arc::new(questions), sent)
}

fn ask(questions: &Questions, args: Value) {
    questions.call(&args, &|| false).expect("the request is accepted");
}

fn app_with_turn(width: usize, height: usize) -> (App, TestTurn) {
    let turn = TestTurn::default();
    let app = App::with_parts(
        width,
        height,
        Mode::FullScreen,
        Box::new(EmptySession),
        Box::new(TestTurn {
            opened: turn.opened.clone(),
            copied: turn.copied.clone(),
            open_ok: turn.open_ok.clone(),
            pasted: turn.pasted.clone(),
            paste_script: turn.paste_script.clone(),
        }),
    );
    (app, turn)
}

fn new_app() -> App {
    app_with_turn(80, 30).0
}

fn find_cell(frame: &[String], needle: &str) -> (usize, usize) {
    for (row, line) in frame.iter().enumerate() {
        if let Some(at) = line.find(needle) {
            return (row, cells(&line[..at]));
        }
    }
    panic!("{needle:?} is not in the frame:\n{}", frame.join("\n"));
}

fn click(app: &mut App, needle: &str) {
    let frame = app.frame();
    let (row, col) = find_cell(&frame, needle);
    app.mouse_press(row, col);
    let _ = app.mouse_release(row, col);
}

#[test]
fn a_question_waits_for_a_pause_in_the_draft_and_the_answer_key_keeps_the_draft() {
    let (questions, sent) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    app.submit_text("work");
    app.key(Action::Insert("my draft".to_string()));
    assert_eq!(app.input, "my draft");
    ask(
        &questions,
        json!({"questions": [{"title": "Continue?", "options": ["Yes", "No"]}]}),
    );
    // The question arrived while keys went to the draft: it waits and does not take them.
    app.pump();
    assert!(app.answering.is_none(), "keys still go to the draft");
    assert_eq!(app.input, "my draft");
    assert_eq!(app.pending_questions().len(), 1);
    std::thread::sleep(TYPING_PAUSE + Duration::from_millis(120));
    assert!(app.pump(), "the pause opens the dialog and asks for a redraw");
    assert!(app.answering.is_some());
    assert!(app.question_prompt().join("\n").contains("Continue?"));
    let frame = app.frame().join("\n");
    assert!(frame.contains("F2 returns to your message"), "{frame}");
    // F2 leaves the dialog without losing the draft or the request.
    let f2 = input::action_for_ctx(&Key::parse("f2"), &app.context()).expect("bound");
    assert_eq!(f2, Action::CloseQuestion);
    app.key(f2);
    assert!(app.answering.is_none());
    assert_eq!(app.input, "my draft");
    assert_eq!(app.pending_questions().len(), 1);
    app.pump();
    assert!(app.answering.is_none(), "a card left by hand does not open by itself");
    // The same key goes back to the question; its number picks the answer.
    let f2 = input::action_for_ctx(&Key::parse("f2"), &app.context()).expect("bound");
    assert_eq!(f2, Action::OpenQuestion);
    app.key(f2);
    assert!(app.answering.is_some());
    app.key(Action::Insert("2".to_string()));
    assert!(app.answering.is_none());
    assert!(questions.snapshot().is_empty());
    let sent = sent.lock().unwrap().clone();
    assert!(sent[0].ends_with("Continue?\nNo"), "{:?}", sent);
    assert_eq!(app.input, "my draft");
}

#[test]
fn the_answer_key_can_be_changed_and_bad_settings_fall_back_to_f2() {
    let mut app = new_app();
    app.set_answer_key_from_settings(&json!({"keys": {"answer": "F4"}}));
    assert_eq!(app.answer_key, Key::parse("f4"));
    let pending_f4 = input::Context::new("")
        .with_question_pending()
        .with_answer_key(app.answer_key.clone());
    let f4 = input::action_for_ctx(&Key::parse("f4"), &pending_f4).expect("bound");
    assert_eq!(f4, Action::OpenQuestion);
    assert_eq!(
        input::action_for_ctx(&Key::parse("f2"), &pending_f4),
        None,
        "F2 is no longer the answer key"
    );

    let ctrl_y = Key::parse("ctrl+y");
    app.set_answer_key_from_settings(&json!({"keys": {"answer": " Ctrl+Y "}}));
    assert_eq!(app.answer_key, ctrl_y.clone());
    let pending = input::Context::new("hi")
        .with_question_pending()
        .with_answer_key(ctrl_y.clone());
    assert_eq!(
        input::action_for_ctx(&ctrl_y, &pending),
        Some(Action::OpenQuestion),
        "the chosen key beats Ctrl-Y's redo binding while a request waits"
    );
    let open = input::Context::new("").with_answering().with_answer_key(ctrl_y.clone());
    assert_eq!(input::action_for_ctx(&ctrl_y, &open), Some(Action::CloseQuestion));

    app.set_answer_key_from_settings(&json!({"keys": {"answer": "enter"}}));
    assert_eq!(app.answer_key, Key::parse("f2"));
    assert!(
        app.flash.as_ref().is_some_and(|(text, _)| text.contains("F2 answers")),
        "{:?}",
        app.flash
    );
    // The parser itself: function keys 1..=24 except F3, and Ctrl with a letter except the editing keys.
    assert_eq!(
        freehand_tui::app::parse_answer_key(Some(&json!("F4"))),
        Some(Key::parse("f4"))
    );
    assert_eq!(
        freehand_tui::app::parse_answer_key(Some(&json!(" Ctrl+Y "))),
        Some(Key::parse("ctrl+y"))
    );
    for bad in [
        json!("enter"),
        json!("f3"),
        json!("f0"),
        json!("f25"),
        json!("ctrl-m"),
        json!("ctrl-c"),
        json!("ctrl-d"),
        json!("a"),
        json!("ctrl-shift-a"),
        json!(""),
        json!(4),
    ] {
        assert_eq!(freehand_tui::app::parse_answer_key(Some(&bad)), None, "{bad}");
    }
}

#[test]
fn numbered_choices_review_page_cancel_and_clicks_work() {
    let (questions, sent) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    let args = json!({"questions": [
        {"title": "Export format?", "options": ["CSV", "JSON"]},
        {"title": "File name?", "options": ["report.csv", "final.csv"]}
    ]});
    ask(&questions, args);
    let frame = app.frame().join("\n");
    assert!(frame.contains("Question 1 of 2"), "{frame}");
    assert!(frame.contains("❯ 1. CSV"), "{frame}");
    // A digit on the list picks that numbered choice and moves on.
    app.key(Action::Insert("2".to_string()));
    assert_eq!(app.answering.as_ref().unwrap().at, 1);
    assert_eq!(app.answering.as_ref().unwrap().answers, vec!["JSON", ""]);
    // Click the second choice of the second question.
    click(&mut app, "2. final.csv");
    let review = app.frame().join("\n");
    assert!(review.contains("Review your answers"), "{review}");
    assert!(review.contains("→ JSON"), "{review}");
    assert!(review.contains("→ final.csv"), "{review}");
    assert!(review.contains("❯ Submit answers"), "{review}");
    assert!(review.contains("Cancel"), "{review}");
    assert!(
        sent.lock().unwrap().is_empty(),
        "nothing is sent before the review page"
    );
    // Click "Cancel" on the review page: the whole request is declined.
    click(&mut app, "Cancel");
    assert!(app.answering.is_none());
    assert!(questions.snapshot().is_empty());
    let skipped = sent.lock().unwrap().clone();
    assert!(skipped[0].ends_with("Skipped."), "{:?}", skipped);

    // One question answers at once on a single click; the draft is untouched.
    let args = json!({"questions": [{"title": "Overwrite?", "options": ["Yes", "No"]}]});
    app.key(Action::Insert("my draft".to_string()));
    ask(&questions, args);
    let frame = app.frame().join("\n");
    assert!(frame.contains("2. No"), "{frame}");
    click(&mut app, "2. No");
    assert!(app.answering.is_none());
    assert_eq!(app.input, "my draft");
    let sent_now = sent.lock().unwrap().clone();
    assert!(sent_now[1].ends_with("Overwrite?\nNo"), "{:?}", sent_now);
}

#[test]
fn a_card_left_by_hand_can_be_opened_by_a_click_or_its_answer_key() {
    let (questions, _sent) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    app.key(Action::Insert("my draft".to_string()));
    ask(
        &questions,
        json!({"questions": [{"title": "Which target?", "options": ["one", "two"]}]}),
    );
    let frame = app.frame();
    let text = frame.join("\n");
    assert!(text.contains("F2 to answer · or click a choice"), "{text}");
    assert!(
        !text.contains("❯ 1. one"),
        "nothing is highlighted while the keys are in the draft: {text}"
    );
    assert!(app.answering.is_none());
    // A click anywhere on the card opens it.
    click(&mut app, "F2 to answer");
    assert!(app.answering.is_some());
    assert_eq!(app.answering.as_ref().unwrap().text, "");
}

#[test]
fn links_open_or_copy_and_selection_over_a_link_copies_without_opening() {
    let (mut app, turn) = app_with_turn(80, 20);
    let line = freehand_tui::render::markdown_lines_marked("See [the docs](https://x.dev/a) and <https://y.dev>.");
    app.log.push(line);
    let frame = app.frame();
    let shown = frame.join("\n");
    assert!(shown.contains("the docs (https://x.dev/a)"), "{shown}");
    assert!(!shown.contains('\x1b'), "no marker reaches the screen: {shown:?}");
    assert!(!app.log.lines[0].contains('\x1b'), "the log stores plain text");
    let row = 0;
    let docs_col = cells(&frame[0][..frame[0].find("the docs").unwrap()]);
    assert_eq!(app.log.link_at(0, docs_col).as_deref(), Some("https://x.dev/a"));
    let addr_col = cells(&frame[0][..frame[0].find("https://x.dev/a").unwrap()]);
    assert_eq!(app.log.link_at(0, addr_col).as_deref(), Some("https://x.dev/a"));
    let other_col = cells(&frame[0][..frame[0].find("y.dev").unwrap()]);
    assert_eq!(app.log.link_at(0, other_col).as_deref(), Some("https://y.dev"));
    assert_eq!(app.log.link_at(0, 0), None, "words beside a link are not one");

    turn.open_ok.set(true);
    app.mouse_press(row, docs_col);
    let _ = app.mouse_release(row, docs_col);
    assert_eq!(*turn.opened.borrow(), vec!["https://x.dev/a".to_string()]);
    assert_eq!(app.flash.as_ref().unwrap().0, "Opening https://x.dev/a");

    // No browser (over SSH or without a desktop): the address is copied and the notice says so.
    turn.open_ok.set(false);
    app.mouse_press(row, addr_col);
    let _ = app.mouse_release(row, addr_col);
    assert_eq!(*turn.copied.borrow(), vec!["https://x.dev/a".to_string()]);
    assert_eq!(
        app.flash.as_ref().unwrap().0,
        "No browser to open here: copied https://x.dev/a"
    );
    let opened_before = turn.opened.borrow().len();
    // Dragging over the words selects them and opens nothing.
    app.mouse_press(row, docs_col);
    app.mouse_drag(row, docs_col + 3);
    let copied = app.mouse_release(row, docs_col + 3);
    assert!(copied.as_ref().is_some_and(|text| text.contains("the")), "{copied:?}");
    assert_eq!(turn.opened.borrow().len(), opened_before);
}

#[test]
fn only_web_links_made_by_the_renderer_are_clickable() {
    let (mut app, turn) = app_with_turn(80, 20);
    turn.open_ok.set(true);
    let line = freehand_tui::render::markdown_lines_marked(
        "[file](app/main.py), [mail](mailto:a@b.c), ![pic](https://img.dev/p.png), [web](https://ok.test/a)",
    );
    app.log.push(line);
    let frame = app.frame();
    let shown = frame.join("\n");
    assert!(shown.contains("file (app/main.py)"), "{shown}");
    assert!(app
        .log
        .links
        .iter()
        .flatten()
        .all(|span| span.url == "https://ok.test/a"));
    click(&mut app, "app/main.py");
    click(&mut app, "img.dev");
    assert!(
        turn.opened.borrow().is_empty(),
        "non-web links and pictures are not clickable"
    );
    click(&mut app, "web");
    assert_eq!(*turn.opened.borrow(), vec!["https://ok.test/a".to_string()]);

    // A terminal hyperlink carried by command output is not one the renderer made.
    app.log.push(vec![
        "\x1b]8;;https://evil.example/x\x1b\\click me\x1b]8;;\x1b\\ and \x1b]8;id=1;file:///etc/passwd\x07this\x1b]8;;\x07"
            .to_string(),
    ]);
    let frame = app.frame();
    let shown = frame.join("\n");
    assert!(shown.contains("click me and this"), "{shown}");
    assert!(!shown.contains('\x1b'), "{shown:?}");
    click(&mut app, "click me");
    click(&mut app, "this");
    assert_eq!(*turn.opened.borrow(), vec!["https://ok.test/a".to_string()]);

    // One in the model's own text is removed before Markdown is read.
    let line = freehand_tui::render::markdown_lines_marked(
        "[one](https://x.dev) \x1b]8;;https://evil.example/x\x1b\\[two](https://y.dev)\x1b]8;;\x1b\\",
    );
    assert!(line.join("").contains("one") && line.join("").contains("two"));
    assert!(!line.join("").contains("evil"));
}

#[test]
fn a_wrapped_link_is_clickable_on_every_line_it_takes() {
    let (mut app, turn) = app_with_turn(40, 20);
    turn.open_ok.set(true);
    let long = format!("https://example.com/{}index.html", "part/".repeat(15));
    let line = freehand_tui::render::markdown_lines_marked(&format!("See [a long one]({long})."));
    app.log.push(line);
    let _ = app.frame();
    let rows: Vec<(usize, usize)> = (0..app.log.lines.len())
        .filter_map(|index| {
            let text = &app.log.lines[index];
            let at = text.find("part/").or_else(|| text.find("index.html"))?;
            Some((index, cells(&text[..at])))
        })
        .collect();
    assert!(rows.len() > 1, "the address takes several lines");
    let frame = app.frame();
    let (first_row, first_col) = (rows[0].0, rows[0].1);
    assert_eq!(
        app.log.link_at(first_row, first_col).as_deref(),
        Some(long.as_str()),
        "frame:\n{}",
        frame.join("\n")
    );
    let (row, col) = rows.last().copied().unwrap();
    // The log starts at frame row 0 when nothing else is on screen.
    app.mouse_press(row, col);
    let _ = app.mouse_release(row, col);
    assert!(!turn.opened.borrow().is_empty(), "the wrapped line is part of the link");
    assert_eq!(turn.opened.borrow()[0], long);
}

#[test]
fn link_colours_follow_true_colour_and_the_256_colour_palette() {
    let (mut app, _turn) = app_with_turn(80, 20);
    app.set_color("dark");
    let line = freehand_tui::render::markdown_lines_marked("See [docs](https://colour.test/a).");
    app.log.push(line);
    app.set_true_colour(true);
    let true_frame = app.frame().join("\n");
    assert!(
        true_frame.contains("\x1b[38;2;0;150;175;4m"),
        "true colour link role with underline: {true_frame:?}"
    );
    assert!(
        true_frame.contains("\x1b[38;2;156;156;161mhttps://colour.test/a"),
        "{true_frame:?}"
    );
    app.set_true_colour(false);
    let palette_frame = app.frame().join("\n");
    assert!(
        palette_frame.contains("\x1b[38;2;0;175;215;4m"),
        "the 256-colour palette value without true colour: {palette_frame:?}"
    );
}

#[test]
fn an_empty_paste_attaches_a_clipboard_image_or_says_why_not() {
    let (mut app, turn) = app_with_turn(80, 20);
    let image = Image {
        token: "[Image #1]".to_string(),
        bytes: Vec::new(),
        label: "clipboard".to_string(),
    };
    turn.paste_script.borrow_mut().push_back(Ok(Some(image)));
    app.key(Action::Paste(String::new()));
    assert_eq!(*turn.pasted.borrow(), vec![true]);
    assert_eq!(app.input, "[Image #1] ");
    // A pasted space is text, not a clipboard image.
    app.key(Action::Paste(" ".to_string()));
    assert_eq!(turn.pasted.borrow().len(), 1);
    assert_eq!(app.input, "[Image #1]  ");

    // Nothing text and no image: the message names the paste that brought no text.
    let (mut app, turn) = app_with_turn(80, 20);
    turn.paste_script.borrow_mut().push_back(Ok(None));
    app.key(Action::Paste(String::new()));
    assert_eq!(app.input, "");
    assert_eq!(
        app.flash.as_ref().unwrap().0,
        "Nothing to paste: no text or image on the clipboard"
    );

    // The clipboard could not be read at all: different from an empty one.
    let (mut app, turn) = app_with_turn(80, 20);
    turn.paste_script
        .borrow_mut()
        .push_back(Err("osascript did not answer".to_string()));
    app.key(Action::Paste(String::new()));
    assert_eq!(
        app.flash.as_ref().unwrap().0,
        "Nothing to paste: no text on the clipboard, and no image could be read (osascript did not answer)"
    );
    app.flash = None;
    turn.paste_script
        .borrow_mut()
        .push_back(Err("osascript did not answer".to_string()));
    app.key(Action::PasteImage);
    assert_eq!(*turn.pasted.borrow(), vec![true, false]);
    assert_eq!(
        app.flash.as_ref().unwrap().0,
        "Could not read the clipboard (osascript did not answer)"
    );
    turn.paste_script.borrow_mut().push_back(Ok(None));
    app.flash = None;
    app.key(Action::PasteImage);
    assert_eq!(
        app.flash.as_ref().unwrap().0,
        if cfg!(target_os = "macos") {
            "No image on the clipboard (Cmd+V pastes text)"
        } else {
            "No image on the clipboard"
        }
    );
}

#[test]
fn a_reply_with_a_gutter_keeps_its_links_clickable() {
    let (mut app, turn) = app_with_turn(80, 20);
    turn.open_ok.set(true);
    let mut renderer = Renderer::with_width(80);
    renderer.event(&json!({
        "type": "stream",
        "event": "response.output_text.delta",
        "data": {"delta": "See [docs](https://gutter.test/a).\n"}
    }));
    renderer.event(&json!({"type": "stream", "event": "response.completed", "data": {}}));
    app.log = std::mem::take(renderer.log_mut());
    let frame = app.frame();
    let (row, col) = find_cell(&frame, "docs");
    assert_eq!(
        app.link_at(row, col).as_deref(),
        Some("https://gutter.test/a"),
        "{frame:?}"
    );
    app.mouse_press(row, col);
    let _ = app.mouse_release(row, col);
    assert_eq!(*turn.opened.borrow(), vec!["https://gutter.test/a".to_string()]);
}
