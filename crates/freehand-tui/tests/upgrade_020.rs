//! 0.2.0 behaviour in the value interface: `/model` across the saved connections with reference prices, the
//! picker's tabs, the answer box for `request_user_input`, a link that is its own address, and a question's receipt.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use freehand_agent::questions::Questions;
use freehand_tui::app::{App, Turn};
use freehand_tui::ask::{Answer, Interaction, Question};
use freehand_tui::commands::{parse, price_hint, py_g, run_line, standard_prices, ConnectionModel, Session};
use freehand_tui::input::{self, Action, Key, Mode};
use freehand_tui::render::{markdown_lines, Renderer};
use serde_json::{json, Map, Value};

// ---- the fake session ---------------------------------------------------------------------------------------------- //

/// What the commands read and what they did, shared with the test so the interface can own the session.
#[derive(Default)]
struct State {
    models: Vec<String>,
    current: String,
    others: Vec<ConnectionModel>,
    own: String,
    items: bool,
    catalog: Option<Map<String, Value>>,
    answers: VecDeque<Answer>,
    questions: Vec<Question>,
    calls: Vec<String>,
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn with(self, change: impl FnOnce(&mut State)) -> Shared {
        change(&mut self.0.lock().unwrap());
        self
    }

    fn answers(self, answers: &[Answer]) -> Shared {
        self.with(|state| state.answers = answers.iter().cloned().collect())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }
}

struct Fake {
    shared: Shared,
    /// The interface's end of the modal questions, when the interface is the one driving the command.
    interaction: Option<Arc<Interaction>>,
}

impl Fake {
    fn new(shared: &Shared) -> Fake {
        Fake {
            shared: shared.clone(),
            interaction: None,
        }
    }
}

impl Session for Fake {
    fn model(&self) -> String {
        self.shared.lock().current.clone()
    }

    fn set_model(&mut self, name: &str) {
        self.shared.lock().current = name.to_string();
    }

    fn models(&self) -> Vec<String> {
        self.shared.lock().models.clone()
    }

    fn other_connection_models(&self) -> Vec<ConnectionModel> {
        self.shared.lock().others.clone()
    }

    fn connection_name(&self) -> String {
        self.shared.lock().own.clone()
    }

    fn model_catalog(&self) -> Option<Map<String, Value>> {
        self.shared.lock().catalog.clone()
    }

    fn has_items(&self) -> bool {
        self.shared.lock().items
    }

    fn effort(&self) -> String {
        "high".to_string()
    }

    fn set_effort(&mut self, _value: &str) {}

    fn switch_connection(&mut self, connection: &str, model: &str) -> Result<Vec<String>, String> {
        self.shared.lock().calls.push(format!("switch {connection} {model}"));
        Ok(vec![format!("Model: {model}")])
    }

    fn move_connection(&mut self, connection: &str, name: &str, model: &str) -> Result<Vec<String>, String> {
        self.shared
            .lock()
            .calls
            .push(format!("move {connection} {name} {model}"));
        Ok(vec![
            "Switched to the Anthropic API; the transcript was converted and earlier reasoning left out.".to_string(),
            format!("Model: {model} · {name}"),
        ])
    }

    fn interaction(&self) -> Option<Arc<Interaction>> {
        self.interaction.clone()
    }

    /// The interface hands its answer back through the [`Interaction`] it took the question from, so a command that
    /// stopped at a picker runs on with the row that was picked (`ui.py`'s `select` returns it and the command
    /// continues). Without an interface, a test answers from the queue.
    fn ask(&mut self, question: Question) -> Option<Answer> {
        self.shared.lock().questions.push(question.clone());
        match self.interaction.clone() {
            Some(interaction) => interaction.ask(question),
            None => self.shared.lock().answers.pop_front(),
        }
    }
}

/// A turn that records what it was asked and never answers, so `busy` stays true.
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

/// The `request_user_input` boxes the answers go back through: what the runtime would send, and what changed.
fn question_box() -> (Arc<Questions>, Arc<Mutex<Vec<String>>>, Arc<Mutex<usize>>) {
    let sent: Arc<Mutex<Vec<String>>> = Arc::default();
    let changed: Arc<Mutex<usize>> = Arc::default();
    let outbox = sent.clone();
    let changed_too = changed.clone();
    let questions = Questions::new(
        move || *changed_too.lock().unwrap() += 1,
        move |text| {
            outbox.lock().unwrap().push(text.to_string());
            Ok(())
        },
    );
    (Arc::new(questions), sent, changed)
}

/// Ask a `request_user_input` question of the box, the way the tool call does.
fn ask(questions: &Questions, args: Value) {
    questions
        .call(&args, &|| false)
        .expect("the arguments are one of the shapes the tool takes");
}

fn work() -> Shared {
    Shared::default().with(|state| {
        state.models = vec!["gpt-6-astra".into(), "gpt-6-sol".into()];
        state.current = "gpt-6-astra".into();
        state.own = "Personal".into();
        state.others = vec![
            ConnectionModel {
                connection: "c2".into(),
                name: "Work".into(),
                model: "claude-opus-5-5".into(),
            },
            ConnectionModel {
                connection: "c2".into(),
                name: "Work".into(),
                model: "claude-haiku-5-5".into(),
            },
        ];
    })
}

/// The four amounts of a price row, as strings a test can spell out.
fn amounts(prices: Option<&[String; 4]>) -> Option<[&str; 4]> {
    prices.map(|p| [p[0].as_str(), p[1].as_str(), p[2].as_str(), p[3].as_str()])
}

fn app(shared: &Shared) -> App {
    App::with_parts(
        80,
        30,
        Mode::FullScreen,
        Box::new(Fake {
            shared: shared.clone(),
            interaction: Some(Arc::new(Interaction::new())),
        }),
        Box::new(Scripted::default()),
    )
}

// ---- prices -------------------------------------------------------------------------------------------------------- //

#[test]
fn the_price_columns_are_the_built_in_table_per_million_tokens() {
    let prices = standard_prices(&["gpt-6-astra".to_string(), "nope-1".to_string()], None);
    // `gpt-6-astra`: $10 in, $1 cached read, $12.50 cache write, $50 out, per million tokens.
    assert_eq!(amounts(prices.get("gpt-6-astra")), Some(["$10", "$1", "$12.5", "$50"]));
    assert!(
        !prices.contains_key("nope-1"),
        "a model neither table knows has no price row at all"
    );
    assert_eq!(
        price_hint(prices.get("gpt-6-astra")),
        "in $10  read $1  write $12.5  out $50"
    );
    assert_eq!(price_hint(None), "", "no price, no detail");
    // A gateway prefix and a vendor prefix resolve to the same model's own price (`base_model`).
    assert_eq!(
        standard_prices(&["openai/gpt-6-astra".to_string()], None)
            .get("openai/gpt-6-astra")
            .cloned(),
        standard_prices(&["gpt-6-astra".to_string()], None)
            .get("gpt-6-astra")
            .cloned()
    );
}

#[test]
fn the_synced_catalog_answers_for_a_model_the_table_does_not_know() {
    let mut catalog = Map::new();
    catalog.insert(
        "claude-nova-9".to_string(),
        json!({"pricing": {"input": 2.5e-6, "cached_input": 2.5e-7, "cache_write": 3.125e-6, "output": 1.5e-5}}),
    );
    // The catalog is the service's own listing: a negotiable price, still shown per million tokens.
    let prices = standard_prices(&["claude-nova-9".to_string()], Some(&catalog));
    assert_eq!(
        amounts(prices.get("claude-nova-9")),
        Some(["$2.5", "$0.25", "$3.125", "$15"])
    );
    // A price the table has wins over the catalog: this is the reference price, not the connection's rate.
    let mut both = catalog.clone();
    both.insert(
        "gpt-6-astra".to_string(),
        json!({"pricing": {"input": 1.0, "output": 1.0}}),
    );
    assert_eq!(
        amounts(standard_prices(&["gpt-6-astra".to_string()], Some(&both)).get("gpt-6-astra")),
        Some(["$10", "$1", "$12.5", "$50"])
    );
    // A catalog entry with no price is not a price, and a field the service left out reads as a dash.
    let mut partial = Map::new();
    partial.insert("half-1".to_string(), json!({"pricing": {"input": 1e-6}}));
    partial.insert("empty-1".to_string(), json!({"pricing": {}}));
    partial.insert("none-1".to_string(), json!({"name": "no pricing here"}));
    let prices = standard_prices(&["half-1".to_string(), "none-1".to_string()], Some(&partial));
    assert_eq!(amounts(prices.get("half-1")), Some(["$1", "—", "—", "—"]));
    assert!(!prices.contains_key("none-1"));
}

#[test]
fn six_significant_digits_are_pythons_g_format() {
    // `f"{value:.6g}"`: six significant digits, no trailing zeros, exponential outside 1e-4..1e6.
    assert_eq!(py_g(10.000000000000002, 6), "10");
    assert_eq!(py_g(12.5, 6), "12.5");
    assert_eq!(py_g(0.2, 6), "0.2");
    assert_eq!(py_g(300.0, 6), "300");
    assert_eq!(py_g(1234.56789, 6), "1234.57");
    assert_eq!(py_g(0.0001, 6), "0.0001");
    assert_eq!(py_g(0.00001, 6), "1e-05");
    assert_eq!(py_g(1234567.0, 6), "1.23457e+06");
    assert_eq!(py_g(0.0, 6), "0");
}

// ---- /model across connections ------------------------------------------------------------------------------------- //

#[test]
fn the_model_picker_is_one_list_per_connection_with_prices_on_every_row() {
    let shared = work();
    let mut session = Fake::new(&shared);
    let outcome = run_line("/model", &mut session).expect("a command");
    assert!(outcome.pending, "the picker is open, waiting for an answer");
    let Question::Select {
        title,
        choices,
        initial,
        tabs,
        empty,
        ..
    } = &shared.lock().questions[0]
    else {
        panic!("the model picker is a list");
    };
    assert_eq!(title, "Model");
    assert_eq!(
        choices.iter().map(|choice| choice.label.as_str()).collect::<Vec<_>>(),
        ["gpt-6-astra", "gpt-6-sol", "claude-opus-5-5", "claude-haiku-5-5"],
        "this connection's models first, then the other connection's"
    );
    assert_eq!(
        choices[0].detail, "in $10  read $1  write $12.5  out $50  current",
        "the current model keeps its price and is marked"
    );
    assert_eq!(
        choices[1].detail, "in $2  read $0.2  write $2.5  out $10",
        "`gpt-6-sol` has a price and is not the current model"
    );
    assert_eq!(*initial, 0, "the picker starts on the current model");
    let tabs = tabs.as_ref().expect("two connections are two tabs");
    assert_eq!(tabs.names, ["Personal", "Work"]);
    assert_eq!(tabs.of, [0, 0, 1, 1], "one list a connection");
    assert_eq!(tabs.start, 0);
    assert_eq!(tabs.across, "All connections");
    assert_eq!(
        empty, "no models listed here · type a name to use it",
        "an empty list says what to do instead"
    );
    // One subtitle per list, one more for the search, each with the price legend.
    assert_eq!(tabs.subtitles.len(), 3);
    assert!(tabs.subtitles[0].starts_with("Used for this session and new ones"));
    assert!(tabs.subtitles[1].starts_with("Starts this session on Work · the default for new ones too"));
    assert!(tabs.subtitles[2].starts_with("A model of another connection starts this session there"));
    for subtitle in &tabs.subtitles {
        assert!(
            subtitle.ends_with("Standard USD / 1M tokens · read/write = cache"),
            "{subtitle:?}"
        );
    }
}

#[test]
fn a_conversation_that_moves_to_another_connection_leaves_the_default_alone() {
    let shared = work().with(|state| state.items = true);
    let mut session = Fake::new(&shared);
    let _ = run_line("/model", &mut session).expect("a command");
    let Question::Select { tabs, .. } = &shared.lock().questions[0] else {
        panic!("the model picker is a list");
    };
    let subtitles = &tabs.as_ref().expect("two tabs").subtitles;
    assert!(
        subtitles[1].starts_with("Continues this conversation on Work · new sessions keep their default"),
        "{subtitles:?}"
    );
    assert!(subtitles[2].starts_with("A model of another connection continues this conversation there"));
}

#[test]
fn picking_another_connection_s_model_moves_the_conversation_or_starts_the_session() {
    // A conversation that has started moves; the default for new sessions is left alone.
    let shared = work().with(|state| state.items = true).answers(&[Answer::Picked(2)]);
    let mut session = Fake::new(&shared);
    let outcome = run_line("/model", &mut session).expect("a command");
    assert_eq!(
        shared.lock().calls,
        ["move c2 Work claude-opus-5-5"],
        "the third row is the other connection's first model"
    );
    assert_eq!(
        outcome.lines,
        [
            "Switched to the Anthropic API; the transcript was converted and earlier reasoning left out.",
            "Model: claude-opus-5-5 · Work"
        ]
    );
    // An unused session starts over there instead of moving.
    let shared = work().answers(&[Answer::Picked(3)]);
    let mut session = Fake::new(&shared);
    let outcome = run_line("/model", &mut session).expect("a command");
    assert_eq!(shared.lock().calls, ["switch c2 claude-haiku-5-5"]);
    assert_eq!(outcome.lines, ["Model: claude-haiku-5-5"]);
    // A row of this connection is an ordinary model switch.
    let shared = work().answers(&[Answer::Picked(1)]);
    let mut session = Fake::new(&shared);
    let outcome = run_line("/model", &mut session).expect("a command");
    assert!(shared.lock().calls.is_empty(), "no connection changed");
    assert_eq!(shared.lock().current, "gpt-6-sol");
    assert_eq!(outcome.lines[0], "Model: gpt-6-sol");
}

#[test]
fn one_connection_means_no_tabs_at_all() {
    let shared = Shared::default().with(|state| {
        state.models = vec!["gpt-6-astra".into()];
        state.current = "gpt-6-astra".into();
    });
    let mut session = Fake::new(&shared);
    let _ = run_line("/model", &mut session).expect("a command");
    let Question::Select { tabs, empty, .. } = &shared.lock().questions[0] else {
        panic!("the model picker is a list");
    };
    assert!(tabs.is_none(), "a single list is not a set of tabs");
    assert_eq!(*empty, "");
    // And nothing listed at all still prints the sentence it always did.
    let shared = Shared::default();
    let mut session = Fake::new(&shared);
    let outcome = run_line("/model", &mut session).expect("a command");
    assert!(!outcome.pending);
    assert_eq!(outcome.lines, ["/model NAME switches to another model."]);
}

// ---- the picker's tabs in the interface ---------------------------------------------------------------------------- //

#[test]
fn the_picker_shows_the_list_in_view_and_searches_every_one_of_them() {
    let shared = work();
    let mut app = app(&shared);
    app.submit_text("/model");
    let asking = app.asking().expect("the picker is open");
    assert_eq!(asking.tab, 0, "the session's own connection is first");
    assert_eq!(app.question_matches(), vec![0, 1], "only this connection's models");
    let frame = app.frame().join("\n");
    assert!(
        frame.contains("    Personal   Work  "),
        "the band names both lists: {frame}"
    );
    assert!(
        frame.contains("type to search all"),
        "the hint says the query covers every list: {frame}"
    );

    // → moves to the other connection: the rows are that list's, and the row count resets to its first.
    app.key(Action::NextList);
    assert_eq!(app.asking().expect("still open").tab, 1);
    assert_eq!(app.question_matches(), vec![2, 3]);
    let frame = app.frame().join("\n");
    assert!(
        frame.contains("Starts this session on Work"),
        "the subtitle is the one for the list in view: {frame}"
    );

    // Typing searches every list at once, and the band says so instead of naming one.
    app.key(Action::Insert("gpt".to_string()));
    assert_eq!(
        app.question_matches(),
        vec![0, 1],
        "a search of all of them finds this connection's models while Work is in view"
    );
    let frame = app.frame().join("\n");
    assert!(frame.contains("All connections"), "{frame}");
    assert!(
        !frame.contains("Personal   Work"),
        "the band is replaced by what the search covers: {frame}"
    );
    app.key(Action::Insert("zz".to_string()));
    assert!(app.question_matches().is_empty());
    assert!(
        app.frame().join("\n").contains("no models listed here"),
        "an empty list says what to do instead of `nothing matches`"
    );

    // Dropping the search puts the list in view back, and each list remembers where it was left.
    for _ in 0..5 {
        app.key(Action::Backspace);
    }
    assert_eq!(app.asking().expect("still open").tab, 1);
    assert_eq!(app.question_matches(), vec![2, 3]);
    app.key(Action::HistoryNext);
    assert_eq!(app.asking().expect("still open").selected, 1, "the second row of Work");
    app.key(Action::PrevList);
    assert_eq!(app.asking().expect("still open").tab, 0);
    assert_eq!(
        app.asking().expect("still open").left[1],
        Some(1),
        "Work was left on its second row"
    );
    app.key(Action::NextList);
    assert_eq!(app.asking().expect("still open").selected, 1, "and it comes back there");
}

#[test]
fn the_keys_that_walk_the_lists_are_the_ones_upstream_binds() {
    let shared = work();
    let mut app = app(&shared);
    app.submit_text("/model");
    // The picker's own bindings: Right/Tab forward, Left/Shift-Tab back (`tui.select`).
    for (spec, tab) in [("right", 1), ("left", 0), ("tab", 1), ("shift+tab", 0)] {
        let key = Key::parse(spec);
        let action = input::action_for_ctx(&key, &app.context()).expect("a bound key");
        app.key(action);
        assert_eq!(app.asking().expect("still open").tab, tab, "{spec}");
    }
    // Enter picks the row of the list in view: Work's second model, not the merged list's second.
    app.key(Action::NextList);
    app.key(Action::HistoryNext);
    app.key(Action::Submit);
    assert!(app.asking().is_none());
    assert_eq!(shared.lock().calls, ["switch c2 claude-haiku-5-5"]);
}

// ---- the answer box for `request_user_input` ----------------------------------------------------------------------- //

#[test]
fn a_pending_question_says_who_is_asking_and_f2_opens_its_answer_box() {
    let (questions, _sent, changed) = question_box();
    let shared = work();
    let mut app = app(&shared);
    app.attach_questions(questions.clone());
    ask(
        &questions,
        json!({"questions": [{"title": "Which environment?", "options": ["dev", "prod"]}]}),
    );
    assert_eq!(*changed.lock().unwrap(), 1, "the host was told the list changed");
    // The closed card lists the choices by number and says how to open it (0.2.2).
    let card = app.question_prompt().join("\n");
    assert!(card.contains("◆ Question"), "{card}");
    assert!(card.contains("Which environment?"), "{card}");
    assert!(card.contains("1. dev") && card.contains("2. prod"), "{card}");
    assert!(card.contains("3. Type something else"), "{card}");
    assert!(card.contains("F2 to answer · or click a choice"), "{card}");

    // With no draft typed, the next frame opens the dialog by itself (0.2.2).
    let frame = app.frame().join("\n");
    assert!(
        app.answering.is_some(),
        "the question opens once the draft has rested: {frame}"
    );
    assert!(frame.contains("❯ 1. dev"), "{frame}");
    assert!(frame.contains("2. prod"), "{frame}");
    assert!(frame.contains("3. Type something else"), "{frame}");
    assert!(frame.contains("enter select · ↑↓ move · esc skip all"), "{frame}");
    assert!(
        frame.contains("F2 returns to your message"),
        "the footer says what the answer key does: {frame}"
    );
}

#[test]
fn the_arrow_keys_answer_with_an_option_and_enter_sends_it_back() {
    let (questions, sent, _) = question_box();
    let shared = work();
    let mut app = app(&shared);
    app.attach_questions(questions.clone());
    ask(
        &questions,
        json!({"questions": [{"title": "Which environment?", "options": ["dev", "prod"]}]}),
    );
    app.key(Action::OpenQuestion);
    // 0.2.2: the highlight starts on the first choice; moving walks choices and the typing row, then wraps.
    let prompt = app.question_prompt().join("\n");
    assert!(prompt.contains("❯ 1. dev"), "{prompt}");
    app.key(Action::AnswerNext);
    assert!(app.question_prompt().join("\n").contains("❯ 2. prod"));
    app.key(Action::AnswerNext);
    assert!(app.question_prompt().join("\n").contains("❯ 3. Type something else"));
    app.key(Action::AnswerNext);
    assert!(app.question_prompt().join("\n").contains("❯ 1. dev"), "wraps round");
    // Up from the first choice goes round to the row to type on, then to the last choice.
    app.key(Action::AnswerPrev);
    assert!(app.question_prompt().join("\n").contains("❯ 3. Type something else"));
    app.key(Action::AnswerPrev);
    assert!(app.question_prompt().join("\n").contains("❯ 2. prod"));
    // Enter on the highlighted choice hands the answer back: the question becomes a Reply to <id>: message.
    app.key(Action::AnswerConfirm);
    assert!(app.answering.is_none(), "the box closes once the request is answered");
    assert!(app.pending_questions().is_empty());
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].starts_with("Reply to "), "{sent:?}");
    assert!(
        sent[0].ends_with("Which environment?\nprod"),
        "the question and the answer, as questions.py sends them: {:?}",
        sent[0]
    );
}

#[test]
fn a_request_of_several_questions_keeps_the_box_open_until_each_one_is_answered() {
    let (questions, sent, _) = question_box();
    let shared = work();
    let mut app = app(&shared);
    app.attach_questions(questions.clone());
    ask(
        &questions,
        json!({"questions": [{"title": "Which branch?", "options": ["main", "dev"]}, {"title": "Squash?"}]}),
    );
    app.key(Action::OpenQuestion);
    let prompt = app.question_prompt().join("\n");
    assert!(prompt.contains("Question 1 of 2"), "{prompt}");
    assert!(prompt.contains("❯ 1. main") && prompt.contains("2. dev"), "{prompt}");
    // An empty typed answer does not count; 0.2.2 says what to do instead.
    app.key(Action::AnswerPrev);
    assert!(app.question_prompt().join("\n").contains("❯ 3. Type something else"));
    app.key(Action::AnswerConfirm);
    assert!(app.answering.is_some(), "nothing typed, nothing taken");
    assert!(app
        .frame()
        .join("\n")
        .contains("Type an answer, or press esc to cancel"));
    // Back on the list a digit picks its choice and moves on to the next question.
    app.key(Action::AnswerNext);
    app.key(Action::Insert("2".to_string()));
    let prompt = app.question_prompt().join("\n");
    assert!(prompt.contains("Question 2 of 2"), "{prompt}");
    assert!(prompt.contains("Squash?"), "{prompt}");
    assert!(sent.lock().unwrap().is_empty(), "nothing was sent yet");
    app.key(Action::Insert(" yes ".to_string()));
    app.key(Action::AnswerConfirm);
    // The review page lists the answers and sends them on Enter (0.2.2).
    let review = app.question_prompt().join("\n");
    assert!(review.contains("Review your answers"), "{review}");
    assert!(review.contains("Submit answers"), "{review}");
    assert!(
        sent.lock().unwrap().is_empty(),
        "nothing is sent before the review page"
    );
    app.key(Action::AnswerConfirm);
    assert!(app.answering.is_none());
    let sent = sent.lock().unwrap().clone();
    assert!(sent[0].ends_with("Which branch?\ndev\nSquash?\nyes"), "{:?}", sent[0]);
}

#[test]
fn f3_skips_the_whole_request_and_the_answer_key_only_leaves_it() {
    let (questions, sent, _) = question_box();
    let shared = work();
    let mut app = app(&shared);
    app.attach_questions(questions.clone());
    ask(&questions, json!({"questions": [{"title": "Deploy?"}]}));
    app.key(Action::OpenQuestion);
    // 0.2.2: the answer key (F2) goes back to the draft and leaves the request on its card.
    app.key(Action::CloseQuestion);
    assert!(app.answering.is_none());
    assert_eq!(app.pending_questions().len(), 1, "the question is still waiting");
    assert!(sent.lock().unwrap().is_empty());
    // Esc declines the whole request.
    app.key(Action::OpenQuestion);
    let esc = input::action_for_ctx(&Key::parse("esc"), &app.context()).expect("a bound key");
    assert_eq!(esc, Action::SkipQuestion);
    app.key(esc);
    assert!(app.answering.is_none());
    assert!(app.pending_questions().is_empty());
    let sent_now = sent.lock().unwrap().clone();
    assert!(sent_now[0].starts_with("Reply to "), "{sent_now:?}");
    assert!(sent_now[0].ends_with("Skipped."), "{sent_now:?}");
    // F3 does the same.
    ask(&questions, json!({"questions": [{"title": "Deploy?"}]}));
    app.key(Action::OpenQuestion);
    let f3 = input::action_for_ctx(&Key::parse("f3"), &app.context()).expect("a bound key");
    assert_eq!(f3, Action::SkipQuestion);
    app.key(f3);
    assert!(app.pending_questions().is_empty());
    // With nothing pending, the answer key does nothing at all.
    app.key(Action::OpenQuestion);
    assert!(app.answering.is_none());
}

#[test]
fn a_waiting_request_says_the_call_is_blocked_on_the_answer() {
    let (questions, _, _) = question_box();
    let box_ = questions.clone();
    let blocked =
        std::thread::spawn(move || box_.call(&json!({"wait": true, "questions": [{"title": "Go ahead?"}]}), &|| false));
    // Wait for the request to land in the pending list, which is what the interface reads.
    let shared = work();
    let mut app = app(&shared);
    app.attach_questions(questions.clone());
    for _ in 0..400 {
        if !app.pending_questions().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let id = app.pending_questions()[0]["id"].as_str().unwrap_or("").to_string();
    let card = app.question_prompt().join("\n");
    assert!(card.contains("◆ Question"), "the card names the question: {card}");
    assert!(card.contains("Go ahead?"), "{card}");
    app.key(Action::OpenQuestion);
    app.key(Action::Insert("yes".to_string()));
    app.key(Action::AnswerConfirm);
    let result: Value =
        serde_json::from_str(&blocked.join().expect("the call returns").expect("no error")).expect("json");
    assert_eq!(result["status"], "answered", "{result}");
    assert_eq!(result["request_id"], id.as_str());
    assert_eq!(result["answers"][0]["answer"], "yes");
}

#[test]
fn stopping_the_turn_drops_the_questions_it_was_waiting_on() {
    let (questions, _, _) = question_box();
    let shared = work();
    let mut app = app(&shared);
    app.attach_questions(questions.clone());
    // A turn is in flight, which is when a question is usually asked.
    app.submit_text("hello");
    assert!(app.is_busy());
    ask(&questions, json!({"questions": [{"title": "Continue?"}]}));
    app.key(Action::OpenQuestion);
    assert!(app.answering.is_some());
    app.key(Action::Interrupt);
    assert!(app.pending_questions().is_empty(), "`questions.Questions.clear`");
    assert!(app.answering.is_none(), "and the answer box goes with it");
}

// ---- a link that is its own address -------------------------------------------------------------------------------- //

#[test]
fn a_link_whose_words_are_its_address_is_printed_once() {
    // `ui.RichMarkdown._say_once`: `[app/main.py](app/main.py)` is that address, once.
    assert_eq!(markdown_lines("[app/main.py](app/main.py)"), ["app/main.py"]);
    // A link whose words are its label keeps the address beside it.
    assert_eq!(
        markdown_lines("[the parser](https://example.test/parser)"),
        ["the parser (https://example.test/parser)"]
    );
    // The address is unquoted before it is compared, so an escaped space still matches its words.
    assert_eq!(markdown_lines("[a b](a%20b)"), ["a b"]);
    // `mailto:` is left off, and an autolink is its own address once.
    assert_eq!(
        markdown_lines("[me@example.com](mailto:me@example.com)"),
        ["me@example.com"]
    );
    assert_eq!(markdown_lines("<https://example.test>"), ["https://example.test"]);
    // Anything else between angle brackets is text, not an address.
    assert_eq!(markdown_lines("a <div> tag"), ["a <div> tag"]);
    // An image keeps its address: its words are a caption, not the address.
    assert_eq!(markdown_lines("![diagram](chart.png)"), ["diagram (chart.png)"]);
}

// ---- the receipt of a question ------------------------------------------------------------------------------------- //

#[test]
fn a_question_is_a_receipt_and_not_a_command_with_output() {
    let mut renderer = Renderer::with_width(80);
    let args = json!({"questions": [{"title": "Deploy?"}]});
    // The question closes a running command's group instead of joining it, and draws nothing of its own.
    renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "echo hi"}}));
    renderer.event(&json!({"type": "tool_start", "name": "request_user_input", "args": args}));
    renderer.event(&json!({"type": "tool_start", "name": "bash", "args": {"command": "echo bye"}}));
    assert_eq!(
        renderer
            .lines()
            .iter()
            .filter(|line| line.contains("Running 1 shell command"))
            .count(),
        2,
        "the second command starts a group of its own: {:?}",
        renderer.lines()
    );
    // 0.2.1: a request left to answer later is printed as asked, under its count.
    renderer.event(&json!({
        "type": "tool_end",
        "name": "request_user_input",
        "args": args,
        "result": "{\"status\": \"pending\", \"request_id\": \"abc123\"}",
    }));
    assert!(
        renderer.lines().iter().any(|line| line.contains("Asked 1 question")),
        "{:?}",
        renderer.lines()
    );
    // A skipped request says so, and an answered one prints the pairs.
    renderer.event(&json!({
        "type": "tool_end",
        "name": "request_user_input",
        "args": args,
        "result": "{\"status\": \"skipped\"}",
    }));
    assert!(
        renderer
            .lines()
            .iter()
            .any(|line| line.trim_end() == "Skipped" || line.contains("Skipped")),
        "{:?}",
        renderer.lines()
    );
    renderer.event(&json!({
        "type": "tool_end",
        "name": "request_user_input",
        "args": args,
        "result": "{\"status\": \"answered\", \"answers\": [{\"question\": \"Deploy?\", \"answer\": \"yes\"}]}",
    }));
    assert!(
        renderer.lines().iter().any(|line| line.contains("Deploy?"))
            && renderer.lines().iter().any(|line| line.contains("› yes")),
        "{:?}",
        renderer.lines()
    );
    // A result that is not a receipt at all is shown as it is, which is how a failed call reads.
    renderer.event(&json!({
        "type": "tool_end",
        "name": "request_user_input",
        "args": args,
        "result": "request_user_input does not run in this build",
    }));
    assert!(
        renderer
            .lines()
            .iter()
            .any(|line| line.contains("request_user_input does not run in this build")),
        "{:?}",
        renderer.lines()
    );
}

#[test]
fn the_command_parser_still_reads_model_the_way_it_did() {
    let command = parse("/model gpt-6-sol").expect("/model is a command");
    assert_eq!((command.name.as_str(), command.args.as_str()), ("/model", "gpt-6-sol"));
}
