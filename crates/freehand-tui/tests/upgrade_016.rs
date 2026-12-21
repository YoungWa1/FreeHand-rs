//! 0.1.6 behaviour in the value interface: inline skill completion, the status-line row, and attachment limits.

use std::cell::RefCell;
use std::rc::Rc;

use freehand_tui::app::{status_line_row, App, Turn};
use freehand_tui::commands::{Session, Skill};
use freehand_tui::input::{Action, Mode};
use freehand_tui::log::cells;
use serde_json::Value;

#[derive(Clone, Default)]
struct Started(Rc<RefCell<Vec<String>>>);

struct Scripted(Started);

impl Turn for Scripted {
    fn start(&mut self, text: &str) -> Result<(), String> {
        self.0 .0.borrow_mut().push(text.to_string());
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        None
    }
}

struct Skills {
    skills: Vec<Skill>,
    status: Option<String>,
    expanded: Option<(String, String)>,
}

impl Session for Skills {
    fn skills(&self) -> Vec<Skill> {
        self.skills.clone()
    }

    fn status_line_text(&self) -> Option<String> {
        self.status.clone()
    }

    fn expand_message(&mut self, text: &str) -> Option<String> {
        self.expanded
            .as_ref()
            .filter(|(typed, _)| typed == text)
            .map(|(_, expanded)| expanded.clone())
    }
}

fn make_app(session: Skills, width: usize) -> (App, Started) {
    let started = Started::default();
    let app = App::with_parts(
        width,
        24,
        Mode::FullScreen,
        Box::new(session),
        Box::new(Scripted(started.clone())),
    );
    (app, started)
}

fn skills() -> Skills {
    Skills {
        skills: vec![
            Skill {
                name: "deploy".into(),
                description: "ship it".into(),
            },
            Skill {
                name: "debug".into(),
                description: "find it".into(),
            },
        ],
        status: None,
        expanded: None,
    }
}

fn type_text(app: &mut App, text: &str) {
    for ch in text.chars() {
        app.key(Action::Insert(ch.to_string()));
    }
}

#[test]
fn menu_in_the_middle_of_a_message_offers_skills_only_and_hides_named_ones() {
    let (mut app, _) = make_app(skills(), 80);
    type_text(&mut app, "run /de");
    let frame = app.frame().join("\n");
    assert!(frame.contains("/deploy"), "skills complete after a word:\n{frame}");
    assert!(frame.contains("/debug"), "substring matches inside the name:\n{frame}");
    assert!(
        !frame.contains("/model"),
        "built-in commands do not complete mid-message"
    );

    let (mut app, _) = make_app(skills(), 80);
    type_text(&mut app, "use /deploy then /de");
    let frame = app.frame().join("\n");
    assert!(frame.contains("/debug"));
    assert!(
        !frame.contains("❯ /deploy"),
        "a skill already named is not offered again:\n{frame}"
    );

    let (mut app, _) = make_app(skills(), 80);
    type_text(&mut app, "run /mo");
    assert!(!app.frame().join("\n").contains("/model"));

    let (mut app, _) = make_app(skills(), 80);
    type_text(&mut app, "/mo");
    assert!(
        app.frame().join("\n").contains("/model"),
        "a leading / completes built-ins too"
    );
}

#[test]
fn prose_code_blocks_do_not_complete_inline_skills() {
    for text in ["example `run /de", "example\n```sh\nrun /de"] {
        let (mut app, _) = make_app(skills(), 80);
        type_text(&mut app, text);
        let frame = app.frame().join("\n");
        assert!(!frame.contains("/debug"), "{text:?} is inside code:\n{frame}");
    }
    let (mut app, _) = make_app(skills(), 80);
    type_text(&mut app, "`run /deploy` then /de");
    let frame = app.frame().join("\n");
    assert!(
        frame.contains("/deploy") && frame.contains("/debug"),
        "after closed code:\n{frame}"
    );
}

#[test]
fn enter_completes_an_inline_skill_with_a_space_without_sending() {
    let (mut app, started) = make_app(skills(), 80);
    type_text(&mut app, "Please /dep");
    assert!(app.frame().join("\n").contains("/deploy"));
    app.key(Action::MenuCompleteWithSpace);
    assert_eq!(app.input, "Please /deploy ");
    assert_eq!(app.cursor, app.input.chars().count());
    assert!(
        started.0.borrow().is_empty(),
        "completion alone does not send the message"
    );

    // With text after the cursor that is not whitespace, completing inserts the separating space.
    let (mut app, _) = make_app(skills(), 80);
    app.input = "Please /depstaging".into();
    app.cursor = "Please /dep".chars().count();
    app.key(Action::MenuCompleteWithSpace);
    assert_eq!(app.input, "Please /deploy staging");
}

#[test]
fn a_leading_skill_is_expanded_before_the_message_is_sent() {
    let mut session = skills();
    session.expanded = Some((
        "/deploy staging".into(),
        "Use the `deploy` skill: read /skills/deploy/SKILL.md first and follow it.\n\nstaging".into(),
    ));
    let (mut app, started) = make_app(session, 80);
    type_text(&mut app, "/deploy staging");
    app.key(Action::Submit);
    let started = started.0.borrow().clone();
    assert_eq!(started.len(), 1);
    assert!(started[0].starts_with("Use the `deploy` skill"), "{}", started[0]);
    assert!(started[0].ends_with("staging"));
}

#[test]
fn status_row_preserves_ansi_strips_osc_and_clips_to_width() {
    let row = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07\x07 \x1b[1;34m中文测试row\x1b[0m extra";
    let clipped = status_line_row(row, 13);
    // Plain text (no escapes) is at most the requested cells, never contains the OSC terminator, and keeps SGR.
    let plain: String = strip_ansi(&clipped);
    assert!(cells(&plain) <= 13, "{plain:?}");
    assert!(!plain.contains('\x07'));
    assert_eq!(plain, "link 中文测试", "got {plain:?}");
    assert!(clipped.contains("\x1b[1;34m"));
    assert!(clipped.ends_with("\x1b[0m"));
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '\x1b' && chars.get(at + 1) == Some(&'[') {
            at += 2;
            while at < chars.len() && !('@'..='~').contains(&chars[at]) {
                at += 1;
            }
            at += 1;
        } else {
            out.push(chars[at]);
            at += 1;
        }
    }
    out
}

#[test]
fn the_status_row_sits_above_the_footer_and_hides_with_the_menu() {
    let mut session = skills();
    session.status = Some("\x1b[36mstatus-here\x1b[0m".into());
    let (mut app, _) = make_app(session, 40);
    app.frame();
    let frame = app.frame();
    let status_at = frame
        .iter()
        .position(|line| strip_ansi(line).contains("status-here"))
        .expect("status line is drawn");
    assert_eq!(status_at + 1, frame.len() - 1, "one row above the footer");
    assert!(cells(frame.last().unwrap()) == 40, "footer unchanged");

    // `/` opens the command menu: the status row is hidden with the footer's chrome.
    app.input = "/".into();
    app.cursor = 1;
    let menu_frame = app.frame();
    assert!(
        !menu_frame.iter().any(|line| strip_ansi(line).contains("status-here")),
        "hidden while the menu is open"
    );
}

#[test]
fn status_row_without_output_is_absent() {
    let (mut app, _) = make_app(skills(), 80);
    let frame = app.frame();
    assert_eq!(frame.len(), 2, "input row and footer without status: {frame:?}");
    assert!(frame.last().unwrap().contains("freehand"));
}

// ---- `hooks.status_line_command` / `run_status_line_command` / `StatusLineCommand` -------------------------------

use freehand_agent::hooks::{self, StatusLineCommand, StatusLineSpec};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[test]
fn status_line_spec_parses_objects_strings_and_the_footer_fallback() {
    assert_eq!(
        hooks::status_line_spec(&serde_json::json!("  echo hi  ")),
        Some(StatusLineSpec {
            command: "echo hi".into(),
            timeout_s: hooks::DEFAULT_FOOTER_TIMEOUT_S,
            refresh_s: None,
        })
    );
    assert_eq!(
        hooks::status_line_spec(&serde_json::json!({"command": "line", "timeout_s": "bad", "refresh_s": -5})),
        Some(StatusLineSpec {
            command: "line".into(),
            timeout_s: hooks::DEFAULT_FOOTER_TIMEOUT_S,
            refresh_s: None,
        })
    );
    assert_eq!(
        hooks::status_line_spec(&serde_json::json!({"command": "x", "refresh_s": 0.001 }))
            .unwrap()
            .refresh_s,
        Some(1.0)
    );
    assert_eq!(hooks::status_line_spec(&serde_json::json!(true)), None);
    assert_eq!(
        hooks::status_line_spec_from_settings(&serde_json::json!({
            "status_line": {"command": "   "},
            "footer_command": {"command": " echo legacy ", "timeout_s": 1.0}
        })),
        Some(StatusLineSpec {
            command: "echo legacy".into(),
            timeout_s: 1.0,
            refresh_s: None,
        })
    );
}

#[cfg(windows)]
#[test]
fn status_line_command_takes_the_first_line_and_none_on_error_timeout_or_empty() {
    let dir = std::env::temp_dir().join(format!("fh-status-line-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("line.cmd");
    std::fs::write(
        &script,
        "@echo off\r\nset /p data=\r\necho got %data%\r\necho second-line\r\n",
    )
    .unwrap();
    let spec = StatusLineSpec {
        command: script.display().to_string(),
        timeout_s: 5.0,
        refresh_s: None,
    };
    let mut payload = serde_json::Map::new();
    payload.insert("model".into(), serde_json::json!("gpt-6.1-sol"));
    let line = hooks::run_status_line_command(&spec, &payload, &dir).expect("exit 0 prints one line");
    assert!(line.starts_with("got {"), "{line}");
    assert!(line.contains("\"model\":\"gpt-6.1-sol\""), "{line}");
    assert!(!line.contains("second-line"));

    std::fs::write(&script, "@echo off\r\necho error\r\nexit /b 2\r\n").unwrap();
    assert_eq!(hooks::run_status_line_command(&spec, &payload, &dir), None);
    std::fs::write(&script, "@echo off\r\necho.\r\n").unwrap();
    assert_eq!(hooks::run_status_line_command(&spec, &payload, &dir), None);

    let slow = StatusLineSpec {
        command: "ping -n 6 127.0.0.1 >nul".into(),
        timeout_s: 0.2,
        refresh_s: None,
    };
    let started = std::time::Instant::now();
    assert_eq!(hooks::run_status_line_command(&slow, &payload, &dir), None);
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn status_line_manager_updates_and_clears_asynchronously() {
    let dir = std::env::temp_dir().join(format!("fh-status-mgr-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("line.cmd");
    std::fs::write(&script, "@echo off\r\necho m=gpt tok=12\r\n").unwrap();
    let settings = dir.join("config.json");
    std::fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({
            "status_line": {"command": script.display().to_string(), "timeout_s": 5.0}
        }))
        .unwrap(),
    )
    .unwrap();
    let updates = Arc::new(AtomicU64::new(0));
    let callback = Arc::clone(&updates);
    let manager = StatusLineCommand::new(
        settings.clone(),
        dir.clone(),
        Box::new(serde_json::Map::new),
        Box::new(move || {
            callback.fetch_add(1, Ordering::SeqCst);
        }),
        Box::new(|| true),
    );
    let started = std::time::Instant::now();
    manager.trigger();
    assert!(
        started.elapsed() < std::time::Duration::from_millis(500),
        "trigger never blocks"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while manager.line().as_deref() != Some("m=gpt tok=12") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(manager.line().as_deref(), Some("m=gpt tok=12"));
    assert!(updates.load(Ordering::SeqCst) >= 1);

    std::fs::write(&script, "@echo off\r\nexit /b 1\r\n").unwrap();
    manager.trigger();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while manager.line().is_some() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(manager.line(), None, "a failed command clears the line");
    manager.close();
    let _ = std::fs::remove_dir_all(&dir);
}
