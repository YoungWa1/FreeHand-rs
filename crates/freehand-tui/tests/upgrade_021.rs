//! 0.2.1 behaviour in the value interface: drafts across questions and panels, ←/→/Tab between questions,
//! answers taken back from the queue reopening their question, `Answered` output, the wait removed from the
//! turn's duration, and selecting wide CJK/emoji text by display cell.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use freehand_agent::questions::Questions;
use freehand_tui::app::{App, EmptySession, Turn};
use freehand_tui::input::{self, Action, Key, Mode};
use freehand_tui::render::{reply_pairs, Renderer};
use freehand_tui::selection::{extract, Pos, Selection};
use serde_json::{json, Value};

#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<Vec<String>>>);

impl Turn for Scripted {
    fn start(&mut self, text: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(text.to_string());
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        None
    }
}

fn new_app() -> App {
    App::with_parts(
        80,
        30,
        Mode::FullScreen,
        Box::new(EmptySession),
        Box::new(Scripted::default()),
    )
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

fn typing_key(app: &App, spec: &str) -> Action {
    input::action_for_ctx(&Key::parse(spec), &app.context()).expect("a bound key")
}

#[test]
fn tab_and_arrows_walk_the_questions_while_drafts_stay_with_each_one() {
    let (questions, sent) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    ask(
        &questions,
        json!({"questions": [{"title": "Which branch?", "options": ["main", "dev"]}, {"title": "Squash?"}]}),
    );
    app.key(Action::OpenQuestion);
    // Up from the first choice puts the highlight on the row to type on; typing there is the answer (0.2.2).
    app.key(Action::AnswerPrev);
    app.key(Action::Insert("feature".to_string()));
    assert_eq!(app.answering.as_ref().unwrap().answers[0], "feature");
    assert_eq!(app.answering.as_ref().unwrap().text, "feature");
    // Tab moves to the second question; Shift-Tab back; each keeps its own draft.
    let tab = typing_key(&app, "tab");
    assert_eq!(tab, Action::NextList);
    app.key(tab);
    assert_eq!(app.answering.as_ref().unwrap().at, 1);
    assert!(app.answering.as_ref().unwrap().text.is_empty());
    // Typing is not an option, so ←/→ move inside the text; at either end they change question.
    app.key(Action::Insert("ab".to_string()));
    app.key(Action::MoveLeft);
    assert_eq!(app.answering.as_ref().unwrap().cursor, 1, "← moves in the typed text");
    app.key(Action::MoveHome);
    let left = typing_key(&app, "left");
    assert_eq!(left, Action::MoveLeft);
    app.key(left);
    assert_eq!(
        app.answering.as_ref().unwrap().at,
        0,
        "← at the start goes to the previous question"
    );
    assert_eq!(app.answering.as_ref().unwrap().text, "feature");
    let right = typing_key(&app, "right");
    assert_eq!(right, Action::MoveRight);
    // At the end of the typed text → moves to the next question.
    app.key(right);
    assert_eq!(app.answering.as_ref().unwrap().at, 1);
    assert_eq!(app.answering.as_ref().unwrap().text, "ab");
    // Shift-Tab goes back again.
    let back = typing_key(&app, "shift+tab");
    assert_eq!(back, Action::PrevList);
    app.key(back);
    assert_eq!(app.answering.as_ref().unwrap().at, 0);
    // The answer key leaves for the draft, keeping the answers; the same key opens it again.
    app.key(Action::CloseQuestion);
    assert!(app.answering.is_none());
    app.key(Action::OpenQuestion);
    assert_eq!(app.answering.as_ref().unwrap().text, "feature");
    assert!(sent.lock().unwrap().is_empty(), "nothing was sent by moving around");
}

#[test]
fn an_empty_answer_flashes_and_f3_skips_and_trims_the_answers_sent() {
    let (questions, sent) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    ask(
        &questions,
        json!({"questions": [{"title": "Branch?"}, {"title": "Message?"}]}),
    );
    app.key(Action::OpenQuestion);
    app.key(Action::AnswerConfirm);
    assert!(app.answering.is_some());
    let frame = app.frame().join("\n");
    assert!(
        frame.contains("Type an answer, or press esc to cancel"),
        "the empty Enter says what to do: {frame}"
    );
    app.key(Action::Insert("  dev  ".to_string()));
    app.key(Action::AnswerConfirm);
    app.key(Action::Insert("  hi ".to_string()));
    app.key(Action::AnswerConfirm);
    let review = app.question_prompt().join("\n");
    assert!(
        review.contains("Review your answers") && review.contains("Submit answers"),
        "{review}"
    );
    app.key(Action::AnswerConfirm);
    let sent = sent.lock().unwrap().clone();
    assert!(sent[0].ends_with("Branch?\ndev\nMessage?\nhi"), "{:?}", sent[0]);

    let (questions, sent) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    ask(&questions, json!({"questions": [{"title": "One?"}, {"title": "Two?"}]}));
    app.key(Action::OpenQuestion);
    app.key(Action::SkipQuestion);
    assert!(app.answering.is_none());
    let sent = sent.lock().unwrap().clone();
    assert!(sent[0].ends_with("Skipped."), "{:?}", sent[0]);
}

#[test]
fn taking_back_a_queued_answer_reopens_its_question_with_the_draft() {
    let outbox: Arc<Mutex<VecDeque<String>>> = Arc::default();
    let sent = outbox.clone();
    let questions = Arc::new(Questions::new(
        || {},
        move |text| {
            sent.lock().unwrap().push_back(text.to_string());
            Ok(())
        },
    ));
    let mut app = new_app();
    app.attach_questions(questions.clone());
    app.attach_answer_outbox(outbox);
    ask(
        &questions,
        json!({"questions": [{"title": "Environment?", "options": ["dev", "prod"]}]}),
    );
    app.submit_text("work on this");
    assert!(app.is_busy());
    // The pending question opens by itself; the first choice is highlighted and Enter takes it (0.2.2).
    assert!(app.answering.is_some(), "the pending question opens on the next pump");
    app.key(Action::AnswerConfirm);
    assert!(app.answering.is_none());
    assert!(questions.snapshot().is_empty(), "the answer left the pending list");
    // The answer message reaches the interface on the next pump and queues behind the running turn.
    app.pump();
    assert_eq!(app.queued.len(), 1);
    assert!(app.queued[0].starts_with("Reply to "), "{:?}", app.queued);
    // Taking it back does not put the wire text in the input: the question reopens with "dev" chosen.
    app.key(Action::TakeBack);
    assert!(app.queued.is_empty());
    assert!(app.input.is_empty(), "an answer is not a message to edit");
    let answering = app.answering.as_ref().expect("the question is open again");
    assert_eq!(answering.answers[0], "dev");
    assert_eq!(answering.text, "", "a chosen option is not text in the typing row");
    assert_eq!(answering.focus[0], 0, "the highlight is on the chosen choice");
    assert_eq!(questions.snapshot().len(), 1);
    assert_eq!(questions.snapshot()[0]["draft"], json!(["dev"]));
}

#[test]
fn a_turn_end_expires_an_untouched_request_and_the_box_closes_before_the_next_frame() {
    let (questions, _) = question_box();
    let mut app = new_app();
    app.attach_questions(questions.clone());
    ask(&questions, json!({"questions": [{"title": "Continue?"}]}));
    app.key(Action::OpenQuestion);
    assert!(app.answering.is_some());
    questions.finish_turn(true);
    assert!(questions.snapshot().is_empty(), "untouched non-waiting requests expire");
    let _ = app.frame();
    assert!(app.answering.is_none(), "before_render closes a question that is gone");
}

#[test]
fn reply_pairs_read_answers_by_the_titles_the_question_was_asked_with() {
    let mut asked = HashMap::new();
    asked.insert(
        "abcdef012345".to_string(),
        vec!["Branch?".to_string(), "Squash?".to_string()],
    );
    let text = "Reply to abcdef012345:\nBranch?\ndev\nSquash?\nyes";
    assert_eq!(
        reply_pairs(text, &asked),
        Some((
            vec![
                ("Branch?".to_string(), Some("dev".to_string())),
                ("Squash?".to_string(), Some("yes".to_string())),
            ],
            String::new()
        ))
    );
    // Skipped: every question stays visible with no answer.
    assert_eq!(
        reply_pairs("Reply to abcdef012345:\nSkipped.", &asked),
        Some((
            vec![("Branch?".to_string(), None), ("Squash?".to_string(), None)],
            "Skipped".to_string()
        ))
    );
    // A session that does not remember the request still reads alternating question/answer lines.
    assert_eq!(
        reply_pairs("Reply to abcdef012345:\nQ1\nA1\nQ2\nA2", &HashMap::new()),
        Some((
            vec![
                ("Q1".to_string(), Some("A1".to_string())),
                ("Q2".to_string(), Some("A2".to_string())),
            ],
            String::new()
        ))
    );
    assert_eq!(reply_pairs("Reply to abcdef012345:\nQ1\nA1\nQ2", &HashMap::new()), None);
    assert_eq!(reply_pairs("just a message", &asked), None);
    // A title that is no longer the one before the answer is not guessed at.
    assert_eq!(
        reply_pairs("Reply to abcdef012345:\nBranch?\ndev\nOther?\nyes", &asked),
        None
    );
}

#[test]
fn answers_to_left_open_questions_are_shown_as_question_and_answer_rows() {
    let mut renderer = Renderer::with_width(60);
    let args = json!({"questions": [{"title": "Which environment?", "options": ["dev", "prod"]}]});
    renderer.event(&json!({
        "type": "tool_end",
        "name": "request_user_input",
        "args": args,
        "result": "{\"status\": \"pending\", \"request_id\": \"abcdef012345\"}",
    }));
    assert!(renderer.lines().iter().any(|line| line.contains("Asked 1 question")));
    let lines = renderer.event(&json!({
        "type": "user",
        "text": "Reply to abcdef012345:\nWhich environment?\ndev",
    }));
    let text = lines.join("\n");
    assert!(text.contains("Which environment?"), "{text}");
    assert!(text.contains(" › dev"), "{text}");
    assert!(
        lines.iter().all(|line| line.chars().count() <= 60),
        "each band row fits the width: {lines:?}"
    );
}

#[test]
fn the_wait_for_an_answer_is_removed_from_the_turns_worked_time() {
    let mut renderer = Renderer::with_width(60);
    let args = json!({"wait": true, "questions": [{"title": "Go ahead?"}]});
    renderer.event(&json!({"type": "tool_start", "name": "request_user_input", "args": args}));
    assert_eq!(renderer.doing(), "Waiting for your answer");
    renderer.event(&json!({"type": "tool_end", "name": "request_user_input", "args": args,
        "result": "{\"status\": \"answered\", \"answers\": [{\"question\": \"Go ahead?\", \"answer\": \"yes\"}]}"}));
    assert!(renderer.waited > 0.0, "time waiting for a wait=true answer is recorded");
    renderer.waited = 5.0;
    let lines = renderer.event(&json!({"type": "turn_end", "status": "replied", "elapsed_s": 8.0}));
    assert!(lines.join("\n").contains("Worked for 3s"), "{lines:?}");
    renderer.waited = 4.0;
    renderer.event(&json!({"type": "user", "text": "next"}));
    assert_eq!(renderer.waited, 0.0, "a new turn starts with no waiting");
}

#[test]
fn already_pending_and_not_pending_read_as_the_receipt_detail() {
    let mut renderer = Renderer::with_width(60);
    let args = json!({"questions": [{"title": "Deploy?"}]});
    renderer.event(&json!({"type": "tool_end", "name": "request_user_input", "args": args,
        "result": "{\"status\": \"already_pending\", \"pending\": []}"}));
    assert!(renderer
        .lines()
        .iter()
        .any(|line| line.contains("Questions already pending")));
    renderer.event(&json!({"type": "tool_end", "name": "request_user_input", "args": args,
        "result": "{\"status\": \"not_pending\", \"request_id\": \"x\"}"}));
    assert!(renderer
        .lines()
        .iter()
        .any(|line| line.contains("No longer waiting for this request")));
    renderer.event(
        &json!({"type": "tool_end", "name": "request_user_input", "args": json!({"request_id": "x"}),
        "result": "{\"status\": \"not_pending\", \"request_id\": \"x\"}"}),
    );
}

#[test]
fn a_selection_over_cjk_and_emoji_takes_the_characters_under_the_pointer() {
    // The frame is a display-cell grid: selecting the cells of a wide character copies that whole character once.
    let frame = vec![" › 中文😀ab".to_string()];
    let mut selection = Selection::default();
    selection.press(Pos { row: 0, col: 3 });
    selection.drag(Pos { row: 0, col: 8 });
    selection.release();
    assert_eq!(extract(&frame, &selection), "中文😀");
}
