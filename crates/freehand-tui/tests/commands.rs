//! `A-M5-02`: the 23 slash commands and the text each prints, against a fake session.
//!
//! The fake is the point: no file is read, no editor starts and no service is reached. Every command is run against
//! the same well-stocked fake and its first line compared with what `ui.py` prints.

use std::collections::VecDeque;

use freehand_tui::ask::{Answer, Question};
use freehand_tui::commands::{
    command_names, commas, effort_label, efforts_text, parse, parse_input, run_line, Choice, Command, Credential,
    DiffReport, DiffState, FileChange, Fork, Input, Language, LoginResult, LogoutPick, McpServer, McpTool, Removed,
    Resumed, Session, SessionRow, Skill, Status, UndoState,
};

/// A session that answers from fields, and records the changes a command makes.
struct Fake {
    lang: Language,
    width: usize,
    model: String,
    models: Vec<String>,
    /// The efforts the current model takes at the service (`Session::model_efforts`).
    model_efforts: Vec<String>,
    /// What `set_model` swaps the offered efforts to, per model: the service decides them (`session.model_changes`).
    efforts_by_model: Vec<(String, Vec<String>)>,
    effort: String,
    thinking: String,
    theme: String,
    vim: bool,
    mouse: bool,
    session_name: String,
    renamed: Option<String>,
    new_name: String,
    export_path: Result<String, String>,
    fork: Option<Fork>,
    context: Result<bool, String>,
    diff: DiffState,
    undo: UndoState,
    restored: Vec<String>,
    choices: VecDeque<Option<usize>>,
    prompts: Vec<String>,
    questions: Vec<Question>,
    replies: Vec<String>,
    clipboard_text: Option<String>,
    sessions: Vec<SessionRow>,
    resumed: Option<Resumed>,
    skills: Vec<Skill>,
    servers: Vec<McpServer>,
    tools: Result<Vec<McpTool>, String>,
    status: Status,
    credentials: Vec<String>,
    removable: Vec<Credential>,
    removed: Vec<Removed>,
    problem: bool,
    login_result: LoginResult,
    logout_picks: Vec<LogoutPick>,
    switched: Result<Option<String>, String>,
    items: bool,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            lang: Language::En,
            width: 80,
            model: "gpt-5".into(),
            models: vec!["gpt-5".into(), "gpt-5-mini".into()],
            model_efforts: vec![
                "low".into(),
                "medium".into(),
                "high".into(),
                "xhigh".into(),
                "max".into(),
            ],
            efforts_by_model: Vec::new(),
            effort: "high".into(),
            thinking: "titles".into(),
            theme: "auto".into(),
            vim: false,
            mouse: false,
            session_name: "s-1".into(),
            renamed: None,
            new_name: "s-2".into(),
            export_path: Ok("/tmp/freehand-s-1.html".into()),
            fork: Some(Fork {
                new: "s-2".into(),
                old: "s-1".into(),
                problem: None,
            }),
            context: Ok(true),
            diff: DiffState::Compared(DiffReport {
                files: vec![
                    FileChange {
                        status: 'M',
                        path: "src/app.rs".into(),
                        added: Some(12),
                        removed: Some(3),
                    },
                    FileChange {
                        status: 'A',
                        path: "src/new.rs".into(),
                        added: Some(5),
                        removed: Some(0),
                    },
                ],
                patch: "diff --git a/src/app.rs b/src/app.rs\nindex 1..2\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n".into(),
                label: "add a parser".into(),
                entries: 2,
            }),
            undo: UndoState::Changes {
                label: "add a parser".into(),
                files: vec![
                    ('M', "src/app.rs".into()),
                    ('A', "src/new.rs".into()),
                ],
            },
            restored: vec!["src/app.rs".into(), "src/new.rs".into()],
            choices: VecDeque::new(),
            prompts: Vec::new(),
            questions: Vec::new(),
            replies: vec!["hello".into()],
            clipboard_text: None,
            sessions: vec![SessionRow {
                title: "Fix the parser".into(),
                detail: "2h ago · 3 calls".into(),
            }],
            resumed: Some(Resumed {
                path: "/other".into(),
                moved: true,
            }),
            skills: vec![Skill {
                name: "code-review".into(),
                description: "Review code".into(),
            }],
            servers: vec![McpServer {
                name: "local".into(),
                description: "a local server".into(),
            }],
            tools: Ok(vec![
                McpTool {
                    name: "read".into(),
                    description: "Read a file".into(),
                },
                McpTool {
                    name: "write".into(),
                    description: "Write a file".into(),
                },
            ]),
            status: Status {
                model: "gpt-5".into(),
                effort: "high".into(),
                provider: String::new(),
                plan: "Using an API key".into(),
                credentials: vec!["OPENAI_API_KEY saved".into()],
                context_used: 61_000,
                context_window: Some(200_000),
                model_calls: 3,
                tool_calls: 12,
                transcript_edits: 1,
                input_tokens: 1234,
                output_tokens: 456,
                cached_tokens: 617,
                cost: "$0.12".into(),
                mcp_servers: 1,
                skills: 2,
                session_path: "~/.freehand/sessions/s-1".into(),
                auth: "api_key".into(),
            },
            credentials: vec!["OPENAI_API_KEY saved".into()],
            removable: Vec::new(),
            removed: Vec::new(),
            problem: false,
            login_result: LoginResult::ChatGpt {
                email: "a@b.c".into(),
                first: false,
                lines: Vec::new(),
            },
            logout_picks: Vec::new(),
            switched: Ok(None),
            items: true,
        }
    }

    fn with_choices(mut self, choices: &[Option<usize>]) -> Fake {
        self.choices = choices.iter().copied().collect();
        self
    }
}

impl Session for Fake {
    fn language(&self) -> Language {
        self.lang
    }
    fn width(&self) -> usize {
        self.width
    }
    fn model(&self) -> String {
        self.model.clone()
    }
    fn set_model(&mut self, name: &str) {
        if let Some((_, offered)) = self.efforts_by_model.iter().find(|(model, _)| model == name) {
            self.model_efforts = offered.clone();
        }
        self.model = name.to_string();
    }
    fn models(&self) -> Vec<String> {
        self.models.clone()
    }
    fn switch_api(&mut self, _name: &str) -> Result<Option<String>, String> {
        self.switched.clone()
    }
    fn has_items(&self) -> bool {
        self.items
    }
    fn effort(&self) -> String {
        self.effort.clone()
    }
    fn set_effort(&mut self, value: &str) {
        self.effort = value.to_string();
    }
    fn model_efforts(&self) -> Vec<String> {
        self.model_efforts.clone()
    }
    fn thinking(&self) -> String {
        self.thinking.clone()
    }
    fn set_thinking(&mut self, mode: &str) {
        self.thinking = mode.to_string();
    }
    fn theme(&self) -> String {
        self.theme.clone()
    }
    fn set_theme(&mut self, name: &str) {
        self.theme = name.to_string();
    }
    fn vim(&self) -> bool {
        self.vim
    }
    fn set_vim(&mut self, on: bool) {
        self.vim = on;
    }
    fn mouse(&self) -> bool {
        self.mouse
    }
    fn set_mouse(&mut self, on: bool) {
        self.mouse = on;
    }
    fn session_name(&self) -> String {
        self.session_name.clone()
    }
    fn rename(&mut self, title: &str) {
        self.renamed = Some(title.to_string());
    }
    fn new_session(&mut self) -> String {
        self.new_name.clone()
    }
    fn export(&mut self, _path: Option<&str>) -> Result<String, String> {
        self.export_path.clone()
    }
    fn fork(&mut self) -> Option<Fork> {
        self.fork.clone()
    }
    fn edit_context(&mut self) -> Result<bool, String> {
        self.context.clone()
    }
    fn diff(&mut self, _all: bool, _path: Option<&str>) -> DiffState {
        self.diff.clone()
    }
    fn undo(&mut self) -> UndoState {
        self.undo.clone()
    }
    fn restore(&mut self) -> Vec<String> {
        self.restored.clone()
    }
    fn choose(&mut self, prompt: &str, _choices: &[Choice]) -> Option<usize> {
        self.prompts.push(prompt.to_string());
        self.choices.pop_front().flatten()
    }
    /// One queued answer per question: `Some(row)` picks it, `None` is Esc, and no queued answer at all means the
    /// host never answered (the command waits), so a test can tell cancellation from "not yet".
    fn ask(&mut self, question: Question) -> Option<Answer> {
        self.prompts.push(question.title().to_string());
        self.questions.push(question);
        match self.choices.pop_front() {
            Some(Some(index)) => Some(Answer::Picked(index)),
            Some(None) => Some(Answer::Cancelled),
            None => None,
        }
    }
    fn replies(&self) -> Vec<String> {
        self.replies.clone()
    }
    fn clipboard(&mut self, text: &str) {
        self.clipboard_text = Some(text.to_string());
    }
    fn sessions(&self) -> Vec<SessionRow> {
        self.sessions.clone()
    }
    fn resume(&mut self, _index: usize) -> Option<Resumed> {
        self.resumed.clone()
    }
    fn skills(&self) -> Vec<Skill> {
        self.skills.clone()
    }
    fn mcp_servers(&self) -> Vec<McpServer> {
        self.servers.clone()
    }
    fn mcp_tools(&mut self, _name: &str) -> Result<Vec<McpTool>, String> {
        self.tools.clone()
    }
    fn status(&self) -> Status {
        self.status.clone()
    }
    fn credentials(&self) -> Vec<String> {
        self.credentials.clone()
    }
    fn removable_credentials(&self) -> Vec<Credential> {
        self.removable.clone()
    }
    fn logout(&mut self, pick: LogoutPick) -> Vec<Removed> {
        self.logout_picks.push(pick);
        self.removed.clone()
    }
    fn credentials_problem(&self) -> bool {
        self.problem
    }
    fn login(&mut self, _pick: usize) -> LoginResult {
        self.login_result.clone()
    }
}

fn run(line: &str, fake: &mut Fake) -> Vec<String> {
    run_line(line, fake)
        .unwrap_or_else(|| panic!("{line} was not read as a command"))
        .lines
}

// ---------------------------------------------------------------------------------------------------------------------
// The 23 commands, a row each: the first line is the text `/help` and `ui.py` say it prints.
// ---------------------------------------------------------------------------------------------------------------------

struct Case {
    line: &'static str,
    first: &'static str,
    choices: &'static [Option<usize>],
}

const CASES: &[Case] = &[
    Case {
        line: "/diff",
        first: "2 files changed since your last message, “add a parser” (/diff all: the whole session) · +17 −3",
        choices: &[],
    },
    Case {
        line: "/undo",
        first: "Restore the files to how they were before “add a parser”:",
        choices: &[Some(1)],
    },
    Case {
        line: "/copy",
        first: "Copied the model's last reply (5 characters).",
        choices: &[],
    },
    Case {
        line: "/fork",
        first: "Forked into s-2; the conversation goes on here. s-1 is kept as it was: /resume or freehand --resume s-1.",
        choices: &[],
    },
    Case {
        line: "/context",
        first: "Your edits are sent with the next message (an invalid edit is reported and ignored).",
        choices: &[],
    },
    Case {
        line: "/thinking full",
        first: "Reasoning summaries: full (the full text is always kept in the transcript)",
        choices: &[],
    },
    Case {
        line: "/export",
        first: "Saved /tmp/freehand-s-1.html",
        choices: &[],
    },
    Case {
        line: "/new",
        first: "New session s-2",
        choices: &[],
    },
    Case {
        line: "/resume",
        first: "This session works in /other: commands and @ files are from there now.",
        choices: &[Some(0)],
    },
    Case {
        line: "/rename My session",
        first: "Renamed: My session",
        choices: &[],
    },
    Case {
        line: "/status",
        first: "Model          gpt-5 · high · openai-responses",
        choices: &[],
    },
    Case {
        line: "/model gpt-5-mini",
        first: "Model: gpt-5-mini",
        choices: &[],
    },
    Case {
        line: "/effort high",
        first: "Reasoning effort: high",
        choices: &[],
    },
    Case {
        line: "/usage",
        first: "This session: 3 model calls · in 1,234 (50% cached) · out 456 · $0.12",
        choices: &[],
    },
    Case {
        line: "/login",
        first: "Signed in with ChatGPT as a@b.c.",
        choices: &[Some(0)],
    },
    Case {
        line: "/logout",
        first: "Signed out of ChatGPT.",
        choices: &[],
    },
    Case {
        line: "/mcp",
        first: "local · a local server · 2 tools",
        choices: &[Some(0)],
    },
    Case {
        line: "/skills",
        first: "code-review  Review code",
        choices: &[],
    },
    Case {
        line: "/theme dark",
        first: "Theme: dark",
        choices: &[],
    },
    Case {
        line: "/vim",
        first: "Vim keys in the input: Esc for normal mode (Esc there stops the model), i to type again. /vim turns them off.",
        choices: &[],
    },
    Case {
        line: "/mouse",
        first: "Mouse on: the wheel scrolls the conversation and a drag copies (Option-drag selects as the terminal does). /mouse turns it off.",
        choices: &[],
    },
    Case {
        line: "/help",
        first: "Conversation",
        choices: &[],
    },
];

#[test]
fn every_command_prints_its_first_line() {
    assert_eq!(command_names().len(), 23, "the table has 23 commands");
    // `/logout` needs something to remove; the rest read the well-stocked fake as it is.
    for case in CASES {
        let mut fake = Fake {
            removable: vec![Credential::ChatGpt { email: "a@b.c".into() }],
            removed: vec![Removed::ChatGpt {
                done: true,
                revoked: true,
            }],
            ..Fake::new()
        }
        .with_choices(case.choices);
        let lines = run(case.line, &mut fake);
        assert_eq!(lines[0], case.first, "{}", case.line);
    }
}

#[test]
fn quit_sets_the_flag_and_prints_nothing() {
    for line in ["/quit", "/exit"] {
        let mut fake = Fake::new();
        let outcome = run_line(line, &mut fake).unwrap();
        assert!(outcome.quit, "{line} quits");
        assert!(outcome.lines.is_empty(), "{line} prints nothing");
    }
}

#[test]
fn aliases_resolve_like_upstream() {
    assert_eq!(parse("/exit").unwrap().name, "/quit");
    assert_eq!(parse("/clear").unwrap().name, "/new");
    assert_eq!(parse("/branch").unwrap().name, "/fork");
    for name in command_names() {
        assert_eq!(parse(name).unwrap().name, name);
    }
}

#[test]
fn unknown_command_says_so_and_puts_the_line_back() {
    let mut fake = Fake::new();
    let outcome = run_line("/xyzzy", &mut fake).unwrap();
    assert_eq!(
        outcome.lines,
        vec!["No command /xyzzy. /help lists them; a space first sends it to the model."]
    );
    assert_eq!(outcome.prefill.as_deref(), Some("/xyzzy"));
}

#[test]
fn unknown_command_suggests_a_near_name() {
    let mut fake = Fake::new();
    let outcome = run_line("/modell", &mut fake).unwrap();
    assert_eq!(
        outcome.lines,
        vec!["No command /modell. Did you mean /model? /help lists them; a space first sends it to the model."]
    );
}

#[test]
fn missing_argument_prints_the_usage() {
    let mut fake = Fake::new();
    assert_eq!(run("/rename", &mut fake), vec!["Usage: /rename <title>"]);
    assert!(fake.renamed.is_none(), "nothing was renamed");
}

#[test]
fn quotes_are_kept_as_typed() {
    // `ui.Interactive.finish_snapshot` passes the rest of the line as it is: it does not unquote, so the title keeps them.
    let command = parse("/rename \"My title\"").unwrap();
    assert_eq!(command.args, "\"My title\"");
    assert_eq!(command.arguments().unwrap(), vec!["My title".to_string()]);
    let mut fake = Fake::new();
    assert_eq!(run("/rename \"My title\"", &mut fake), vec!["Renamed: \"My title\""]);
    assert_eq!(fake.renamed.as_deref(), Some("\"My title\""));
}

#[test]
fn an_ordinary_message_is_not_a_command() {
    for line in ["hello", " /model", "!ls -la", "/Model", "/", ""] {
        let mut fake = Fake::new();
        assert_eq!(parse(line), None, "{line}");
        assert!(run_line(line, &mut fake).is_none(), "{line}");
    }
    // A leading space sends the line to the model, even when it looks like a command.
    assert_eq!(parse_input(" /model"), Input::Message);
}

#[test]
fn a_command_with_arguments_keeps_them_whole() {
    let command = parse("/diff all src/a b.rs").unwrap();
    assert_eq!(command.name, "/diff");
    assert_eq!(command.args, "all src/a b.rs");
    let command = parse("/rename   spaced   title ").unwrap();
    assert_eq!(command.args, "spaced   title");
}

#[test]
fn help_lists_all_23_commands_and_the_keys() {
    let mut fake = Fake::new();
    let lines = run("/help", &mut fake);
    for name in command_names() {
        assert!(
            lines.iter().any(|line| line.trim_start().starts_with(name)),
            "/help lists {name}"
        );
    }
    for group in ["Conversation", "Session", "Model", "Setup"] {
        assert!(lines.contains(&group.to_string()), "/help group {group}");
    }
    assert!(lines.contains(&"Keys".to_string()));
    assert!(lines.iter().any(|line| line.contains("alt+enter")));
    assert!(lines.iter().any(|line| line.contains("new line")));
    assert!(lines.iter().any(|line| line.contains("these keys")));
}

#[test]
fn model_without_a_list_says_how_to_switch() {
    let mut fake = Fake::new();
    fake.models = Vec::new();
    assert_eq!(run("/model", &mut fake), vec!["/model NAME switches to another model."]);
}

#[test]
fn a_typo_in_the_model_name_offers_what_the_service_lists() {
    let mut fake = Fake::new().with_choices(&[Some(0)]);
    fake.models = vec!["gpt-5".into(), "gpt-5-mini".into()];
    let lines = run("/model gpt-6", &mut fake);
    assert_eq!(lines, vec!["Model: gpt-5"]);
    assert!(fake.prompts[0].contains("is not a model this service lists"));
}

#[test]
fn effort_and_theme_reject_values_they_do_not_have() {
    let mut fake = Fake::new();
    assert_eq!(
        run("/effort fast", &mut fake),
        vec![
            "gpt-5 takes the effort low, medium, high, xhigh or max",
            "Reasoning effort: high",
        ]
    );
    assert_eq!(
        run("/theme pink", &mut fake),
        vec!["/theme takes one of: auto, dark, light", "Theme: auto"]
    );
    assert_eq!(
        run("/thinking loud", &mut fake),
        vec![
            "use one of: titles, full, off",
            "Reasoning summaries: titles (the full text is always kept in the transcript)",
        ]
    );
}

#[test]
fn effort_offers_only_the_levels_the_model_takes() {
    let mut fake = Fake::new();
    fake.model_efforts = vec!["low".into(), "high".into()];
    // A level the service does not publish is refused with the list it does (`ui.Interactive.credentials`).
    assert_eq!(
        run("/effort medium", &mut fake),
        vec!["gpt-5 takes the effort low or high", "Reasoning effort: high"]
    );
    assert_eq!(fake.effort, "high", "the refused level changes nothing");
    assert_eq!(run("/effort low", &mut fake), vec!["Reasoning effort: low"]);
    assert_eq!(fake.effort, "low");
    // The current level is named by `effort_label`, not printed raw: "none" is "off".
    fake.model_efforts = vec!["none".into(), "low".into()];
    fake.effort = "none".into();
    assert_eq!(run("/effort low", &mut fake), vec!["Reasoning effort: low"]);
    assert_eq!(run("/effort none", &mut fake), vec!["Reasoning effort: off"]);
}

#[test]
fn off_and_on_are_the_picker_names_for_none_and_high() {
    let mut fake = Fake::new();
    fake.model_efforts = vec!["none".into(), "high".into()];
    fake.effort = "high".into();
    assert_eq!(run("/effort off", &mut fake), vec!["Reasoning effort: off"]);
    assert_eq!(fake.effort, "none");
    assert_eq!(run("/effort on", &mut fake), vec!["Reasoning effort: on"]);
    assert_eq!(fake.effort, "high");
    // A model with more than on/off has no "on": it is refused like any other unknown level.
    fake.model_efforts = vec!["low".into(), "high".into()];
    fake.effort = "high".into();
    assert_eq!(
        run("/effort on", &mut fake),
        vec!["gpt-5 takes the effort low or high", "Reasoning effort: high"]
    );
}

#[test]
fn effort_says_when_the_model_cannot_set_it() {
    let mut fake = Fake::new();
    fake.model_efforts = Vec::new();
    assert_eq!(
        run("/effort high", &mut fake),
        vec!["The reasoning effort of gpt-5 cannot be set."]
    );
    assert_eq!(
        run("/effort", &mut fake),
        vec!["The reasoning effort of gpt-5 cannot be set."],
        "the picker is not offered either"
    );
    assert_eq!(fake.effort, "high", "nothing was changed");
}

#[test]
fn the_effort_picker_shows_the_levels_as_the_model_names_them() {
    let mut fake = Fake::new().with_choices(&[Some(0)]);
    fake.model_efforts = vec!["none".into(), "high".into()];
    fake.effort = "high".into();
    assert_eq!(run("/effort", &mut fake), vec!["Reasoning effort: off"]);
    assert_eq!(fake.effort, "none");
    let Question::Select {
        title,
        choices,
        initial,
        filterable,
        ..
    } = &fake.questions[0]
    else {
        panic!("the effort picker is a select");
    };
    assert_eq!(title, "Reasoning effort");
    assert_eq!(
        choices.iter().map(|choice| choice.label.as_str()).collect::<Vec<_>>(),
        ["off", "on"]
    );
    assert_eq!(choices[1].detail, "current", "the current row is marked");
    assert_eq!(
        *initial, 1,
        "the picker starts on the current level (`ui.Interactive.credentials`)"
    );
    assert!(
        !*filterable,
        "the effort picker does not filter (`ui.Interactive.credentials`)"
    );
}

#[test]
fn a_session_that_knows_no_levels_offers_the_fallback_table() {
    // `ui.EFFORTS`: what upstream offers a model whose levels are not known; the trait's default is
    // that table, so a session not yet wired to the metadata never claims the effort cannot be set.
    struct Silent;
    impl Session for Silent {}
    assert_eq!(Silent.model_efforts(), vec!["low", "medium", "high", "xhigh", "max"]);
}

#[test]
fn effort_labels_follow_the_picker() {
    let toggle = vec!["none".to_string(), "high".to_string()];
    assert_eq!(effort_label("none", &toggle), "off");
    assert_eq!(effort_label("high", &toggle), "on");
    assert_eq!(effort_label("high", &["low".into(), "high".to_string()]), "high");
    assert_eq!(efforts_text(&toggle), "off or on");
    assert_eq!(efforts_text(&["high".to_string()]), "high");
    assert_eq!(
        efforts_text(&["low".into(), "medium".into(), "high".into()]),
        "low, medium or high"
    );
}

#[test]
fn switching_models_fits_the_effort_and_says_so() {
    let mut fake = Fake::new();
    fake.effort = "high".into();
    fake.efforts_by_model = vec![("gpt-5-mini".into(), vec!["low".into(), "medium".into()])];
    assert_eq!(
        run("/model gpt-5-mini", &mut fake),
        vec![
            "Reasoning effort: high \u{2192} medium (gpt-5-mini takes low or medium)",
            "Model: gpt-5-mini",
        ]
    );
    assert_eq!(fake.effort, "medium");
}

#[test]
fn a_toggle_model_names_the_fitted_effort_on_or_off() {
    let mut fake = Fake::new();
    fake.effort = "low".into();
    fake.efforts_by_model = vec![("gpt-5-mini".into(), vec!["none".into(), "high".into()])];
    assert_eq!(
        run("/model gpt-5-mini", &mut fake),
        vec![
            "Reasoning effort: low \u{2192} on (gpt-5-mini takes off or on)",
            "Model: gpt-5-mini",
        ]
    );
    assert_eq!(fake.effort, "high");
}

#[test]
fn a_model_that_takes_the_effort_or_none_at_all_prints_no_effort_line() {
    let mut fake = Fake::new();
    fake.efforts_by_model = vec![("gpt-5-mini".into(), vec!["low".into(), "high".into()])];
    assert_eq!(run("/model gpt-5-mini", &mut fake), vec!["Model: gpt-5-mini"]);
    assert_eq!(fake.effort, "high", "an offered level is kept");

    let mut fake = Fake::new();
    fake.efforts_by_model = vec![("gpt-5-mini".into(), Vec::new())];
    assert_eq!(
        run("/model gpt-5-mini", &mut fake),
        vec!["Model: gpt-5-mini"],
        "nothing is fitted when the model cannot set the effort"
    );
    assert_eq!(fake.effort, "high");
}

#[test]
fn copy_explains_what_it_cannot_do() {
    let mut fake = Fake::new();
    assert_eq!(
        run("/copy what", &mut fake),
        vec!["Use /copy, /copy N (the Nth reply from the end) or /copy code."]
    );
    fake.replies = Vec::new();
    assert_eq!(run("/copy", &mut fake), vec!["No reply to copy yet."]);
    fake.replies = vec!["only one".into()];
    assert_eq!(run("/copy 2", &mut fake), vec!["There is 1 reply to copy from."]);
    assert_eq!(
        run("/copy code", &mut fake),
        vec!["No code block in the model's last reply."]
    );
}

#[test]
fn copy_takes_a_code_block_and_puts_it_on_the_clipboard() {
    let mut fake = Fake::new().with_choices(&[Some(1)]);
    fake.replies = vec!["first\n\n```rust\nfn main() {}\n```\n\n```text\nsecond block\n```".into()];
    let lines = run("/copy code", &mut fake);
    assert_eq!(
        lines,
        vec!["Copied the model's code block from the last reply (12 characters)."]
    );
    assert_eq!(fake.clipboard_text.as_deref(), Some("second block"));
    assert_eq!(fake.prompts, vec!["Copy which code block?"]);
}

#[test]
fn undo_asks_first_and_keeps_the_files_when_told_to() {
    let mut fake = Fake::new().with_choices(&[Some(0)]);
    let lines = run("/undo", &mut fake);
    assert_eq!(lines[0], "Restore the files to how they were before “add a parser”:");
    assert!(lines.contains(&"  restore           src/app.rs".to_string()));
    assert!(lines.contains(&"  remove (added)    src/new.rs".to_string()));
    assert_eq!(lines.last().unwrap(), "Kept.");
}

#[test]
fn undo_restores_and_says_how_many_files() {
    let mut fake = Fake::new().with_choices(&[Some(1)]);
    let lines = run("/undo", &mut fake);
    assert_eq!(
        lines.last().unwrap(),
        "Undone: 2 files restored. The model will be told with your next message."
    );
}

#[test]
fn undo_with_nothing_to_do_says_so() {
    let mut fake = Fake::new();
    fake.undo = UndoState::Nothing;
    assert_eq!(run("/undo", &mut fake), vec!["Nothing to undo in this session."]);
    fake.undo = UndoState::NoChanges {
        label: "add a parser".into(),
    };
    assert_eq!(
        run("/undo", &mut fake),
        vec!["No file changes since before “add a parser”. /undo again to go further back."]
    );
    fake.undo = UndoState::Disabled("undo is off in /tmp".into());
    assert_eq!(run("/undo", &mut fake), vec!["undo is off in /tmp"]);
}

#[test]
fn diff_says_which_range_and_handles_no_changes() {
    let mut fake = Fake::new();
    // `/diff all` names the first message once there is more than one checkpoint.
    let lines = run("/diff all", &mut fake);
    assert_eq!(
        lines[0],
        "2 files changed since your first message, “add a parser” · +17 −3"
    );
    assert!(lines.iter().any(|line| line == "src/app.rs"));
    assert!(lines.iter().any(|line| line == "@@ -1,2 +1,2 @@"));

    fake.diff = DiffState::Compared(DiffReport {
        files: Vec::new(),
        patch: String::new(),
        label: "add a parser".into(),
        entries: 2,
    });
    assert_eq!(
        run("/diff src", &mut fake),
        vec!["No file changes since your last message, “add a parser” (/diff all: the whole session) in src."]
    );

    fake.diff = DiffState::NoEntries;
    assert_eq!(
        run("/diff", &mut fake),
        vec!["Nothing to compare with yet: the files are recorded when you send a message."]
    );

    // Checkpoints off: the reason replaces "undo is off" (`ui.Interactive.undo`).
    fake.diff = DiffState::Disabled("undo is off in /tmp".into());
    assert_eq!(run("/diff", &mut fake), vec!["there are no file checkpoints in /tmp"]);
}

#[test]
fn the_language_hook_does_not_change_the_text() {
    // `web/i18n.js:1` translates UI chrome only: messages and terminal output never. A Chinese interface prints
    // the same text, which is what the port must do.
    let english = {
        let mut fake = Fake::new();
        run("/model gpt-5-mini", &mut fake)
    };
    let chinese = {
        let mut fake = Fake {
            lang: Language::Zh,
            ..Fake::new()
        };
        run("/model gpt-5-mini", &mut fake)
    };
    assert_eq!(english, chinese);
}

#[test]
fn status_is_the_two_column_grid_upstream_builds() {
    let mut fake = Fake::new();
    let lines = run("/status", &mut fake);
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[0], "Model          gpt-5 · high · openai-responses");
    assert_eq!(lines[1], "Account        Using an API key");
    assert_eq!(lines[2], "Credentials    OPENAI_API_KEY saved");
    assert_eq!(lines[3], "Context        61,000 tokens of 200,000 (30%)");
    assert_eq!(
        lines[4],
        "This session   model calls 3 · tool calls 12 · context edits 1"
    );
    assert_eq!(lines[5], "Tokens         in 1,234 (50% cached) · out 456 · $0.12");
    assert_eq!(lines[6], "Extras         1 MCP server (/mcp) · 2 skills (/skills)");
    assert_eq!(lines[7], "Session        ~/.freehand/sessions/s-1");
}

#[test]
fn usage_adds_the_plan_page_only_on_a_chatgpt_sign_in() {
    let mut fake = Fake::new();
    assert_eq!(
        run("/usage", &mut fake),
        vec!["This session: 3 model calls · in 1,234 (50% cached) · out 456 · $0.12"]
    );
    fake.status.auth = "chatgpt".into();
    assert_eq!(
        run("/usage", &mut fake),
        vec![
            "This session: 3 model calls · in 1,234 (50% cached) · out 456 · $0.12",
            "Your ChatGPT plan's usage: https://chatgpt.com/settings/usage",
        ]
    );
}

#[test]
fn commas_are_python_thousands_separators() {
    assert_eq!(commas(0), "0");
    assert_eq!(commas(999), "999");
    assert_eq!(commas(1000), "1,000");
    assert_eq!(commas(1234567), "1,234,567");
}

#[test]
fn a_command_reports_what_it_could_not_do() {
    let mut fake = Fake::new();
    fake.context = Err("No such file or directory".into());
    assert_eq!(
        run("/context", &mut fake),
        vec!["/context failed, No such file or directory"]
    );
    fake.export_path = Err("Permission denied".into());
    assert_eq!(
        run("/export notes.md", &mut fake),
        vec!["/export failed, Permission denied"]
    );
    fake.fork = None;
    assert_eq!(
        run("/fork", &mut fake),
        vec!["Nothing to fork yet: send a message first."]
    );
    fake.servers = Vec::new();
    assert_eq!(
        run("/mcp", &mut fake),
        vec!["No MCP servers. Add one from a shell: `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME --url URL`."]
    );
    fake.skills = Vec::new();
    assert_eq!(
        run("/skills", &mut fake),
        vec!["No skills: `freehand skills` says where they go."]
    );
}

#[test]
fn logout_reports_each_credential_it_removed() {
    let mut fake = Fake {
        removable: vec![Credential::ChatGpt { email: "a@b.c".into() }],
        removed: vec![Removed::ChatGpt {
            done: true,
            revoked: false,
        }],
        problem: true,
        ..Fake::new()
    };
    assert_eq!(
        run("/logout", &mut fake),
        vec![
            "Signed out of ChatGPT here; revocation was not confirmed.",
            "This session has nothing to sign requests with now: /login.",
        ]
    );

    fake.removed = vec![Removed::ApiKey {
        label: "OpenAI API key".into(),
        env_name: Some("OPENAI_API_KEY".into()),
    }];
    fake.problem = false;
    assert_eq!(
        run("/logout", &mut fake),
        vec!["Removed the saved OpenAI API key. OPENAI_API_KEY is still set in the environment and stays in use."]
    );

    fake.removable = Vec::new();
    fake.credentials = Vec::new();
    assert_eq!(
        run("/logout", &mut fake),
        vec!["Nothing to remove: no ChatGPT sign-in and no saved API key."]
    );

    // Two credentials: "All of them" is the row after the last one (`ui.Interactive.credentials`).
    fake.removable = vec![
        Credential::ChatGpt { email: "a@b.c".into() },
        Credential::ApiKey {
            label: "OpenAI API key".into(),
            name: "OPENAI_API_KEY".into(),
        },
    ];
    fake.removed = vec![Removed::ChatGpt {
        done: true,
        revoked: true,
    }];
    fake.choices = vec![Some(2)].into();
    fake.logout_picks.clear();
    assert_eq!(run("/logout", &mut fake), vec!["Signed out of ChatGPT."]);
    assert_eq!(fake.logout_picks, vec![LogoutPick::All]);
}

#[test]
fn login_without_a_credential_says_what_to_do() {
    let mut fake = Fake {
        problem: true,
        login_result: LoginResult::NothingYet,
        ..Fake::new()
    }
    .with_choices(&[Some(0)]);
    assert_eq!(
        run("/login", &mut fake),
        vec!["Nothing to sign requests with yet: /login brings the choices back."]
    );
    // Cancelling the picker says the same thing when there is nothing to sign with. (`None` is the queued
    // `Answer::Cancelled`; without an answer the command would simply wait for the interface.)
    let mut fake = Fake {
        problem: true,
        ..Fake::new()
    }
    .with_choices(&[None]);
    assert_eq!(
        run("/login", &mut fake),
        vec!["Nothing to sign requests with yet: /login brings the choices back."]
    );
}

#[test]
fn login_reports_saved_keys_a_gateway_and_a_failure() {
    let mut fake = Fake {
        login_result: LoginResult::KeySaved {
            label: "OpenAI".into(),
            path: "~/.freehand/auth.json".into(),
            env_name: None,
        },
        ..Fake::new()
    }
    .with_choices(&[Some(1)]);
    assert_eq!(
        run("/login", &mut fake),
        vec!["OpenAI API key saved in ~/.freehand/auth.json."]
    );

    fake.login_result = LoginResult::Gateway {
        settings_path: "~/.freehand/settings.json".into(),
    };
    fake.choices = vec![Some(3)].into();
    let lines = run("/login", &mut fake);
    assert_eq!(
        lines[0],
        "A gateway (LiteLLM, OpenRouter) or a local server (Ollama, vLLM) is named in ~/.freehand/settings.json: \"api_base\" and \"provider\", or \"gateway\" for one that serves several model families. `freehand login --key-env NAME` saves its key."
    );
    assert_eq!(
        lines[1],
        "How to: docs/gateway.md · https://github.com/microsoft/FreeHand/blob/main/docs/gateway.md"
    );

    fake.login_result = LoginResult::Failed("the browser closed".into());
    fake.choices = vec![Some(0)].into();
    assert_eq!(run("/login", &mut fake), vec!["Sign-in failed: the browser closed"]);
}

#[test]
fn parse_keeps_the_line_for_a_near_miss() {
    let command = Command {
        name: "/modle".into(),
        args: String::new(),
        raw: "/modle".into(),
    };
    let parsed = parse_input(&command.raw);
    assert!(matches!(parsed, Input::Unknown(_)));
    assert_eq!(parse("/modle"), None);
}
