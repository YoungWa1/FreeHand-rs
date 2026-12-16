//! `A-M5-04`/`A-M5-06` for the layout: the footer, the menu, the help screen and the stage.
//!
//! The expected text is not written here. `tests/fixtures/layout/gen_layout_fixtures.py` drives the upstream
//! `InputArea._footer`/`_menu`/`_help` and `meter.stage` and dumps what they drew; `manifest.json` records the same
//! inputs. A mismatch means our layout drifted from the original, not that someone edited an expectation.

use std::fs;
use std::path::{Path, PathBuf};

use freehand_tui::layout::{BarKind, FooterState, Hint, Layout, Slam};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("layout")
}

/// Fixtures are compared with their trailing cells: the menu pads its label column and the help pads each key, and a
/// row that loses that padding is a row that shifted.
fn read_lines(name: &str) -> Vec<String> {
    let path = fixtures_dir().join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

fn manifest() -> Value {
    let text = fs::read_to_string(fixtures_dir().join("manifest.json")).expect("read manifest.json");
    serde_json::from_str(&text).expect("parse manifest.json")
}

/// What the generator passed upstream: model, effort, the share in use, and the footer's tail.
fn footer_state() -> FooterState {
    let mut state = FooterState::new("gpt-6.1-sol", "high");
    state.level = Some(0.42);
    state.tail = "\u{2248}$1.23".to_string();
    state
}

/// `ui.COMMANDS`, in the order `/` lists them.
fn commands() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "/diff",
            "file changes since your last message (/diff all: since the first; /diff PATH: one file)",
        ),
        ("/undo", "put the files back as they were before your last message"),
        (
            "/copy",
            "copy the model's last reply (/copy 2: the one before it; /copy code: a code block in it)",
        ),
        (
            "/fork",
            "copy this conversation into a new session and go on there (also /branch)",
        ),
        ("/context", "open the model's editable transcript in $EDITOR"),
        (
            "/thinking",
            "show the model's reasoning summaries (full) or leave them out",
        ),
        (
            "/export",
            "save this session as a web page (or Markdown: /export notes.md)",
        ),
        ("/new", "start a new session in this directory"),
        (
            "/resume",
            "switch to an earlier session (ctrl+a: every folder's; ctrl+r renames, ctrl+d deletes)",
        ),
        ("/rename", "give this session a title"),
        ("/status", "model, credentials, context and cost of this session"),
        ("/quit", "leave (Ctrl-D also works)"),
        ("/model", "switch the model"),
        ("/effort", "reasoning effort, among those the model takes"),
        (
            "/usage",
            "this session's tokens and cost (and your ChatGPT plan's page)",
        ),
        ("/login", "sign in with ChatGPT, or save an OpenAI or Anthropic API key"),
        ("/logout", "remove the ChatGPT sign-in or a saved API key"),
        ("/mcp", "your MCP servers and their tools"),
        ("/skills", "the skills a new session here is told about"),
        ("/theme", "dark or light colours, or auto (the terminal's)"),
        ("/vim", "vim keys in the input, or back to the usual ones"),
        (
            "/mouse",
            "turn mouse capture off (the terminal selects) or back on (wheel scrolls, drag copies)",
        ),
        ("/help", "commands and keys"),
    ]
}

/// The stage's own fixture: the bar's origin is the footer's, and frame 80 is waiting (no sparks yet).
fn stage_at(columns: usize, frame: f64) -> Vec<String> {
    let layout = Layout::new(columns, 40);
    let origin = layout.footer_origin(&footer_state());
    let slam = Slam::new(0.42, 0.15, "48.2K \u{2192} \u{2248}9.6K tokens (-80%)");
    layout.stage(&slam, frame, origin, BarKind::Wide)
}

fn build(fixture: &Value) -> Vec<String> {
    let kind = fixture["kind"].as_str().expect("fixture kind");
    let columns = fixture["columns"].as_u64().expect("columns") as usize;
    match kind {
        "footer" => vec![Layout::new(columns, 40).footer(&footer_state())],
        "menu" => {
            let prefix = fixture["prefix"].as_str().expect("prefix");
            let selected = fixture["selected"].as_u64().expect("selected") as usize;
            Layout::new(columns, 40).menu(prefix, &commands(), selected)
        }
        "help" => {
            let rows = fixture["rows"].as_u64().expect("rows") as usize;
            Layout::new(columns, rows).help_at(false, 0).lines
        }
        "stage" => stage_at(columns, fixture["frame"].as_f64().expect("frame")),
        other => panic!("unknown fixture kind {other}"),
    }
}

fn report(name: &str, expected: &[String], actual: &[String]) {
    if expected == actual {
        return;
    }
    let mut message = format!("{name}: {} expected lines, {} actual\n", expected.len(), actual.len());
    for i in 0..expected.len().max(actual.len()) {
        let want = expected.get(i).map(String::as_str).unwrap_or("<missing>");
        let got = actual.get(i).map(String::as_str).unwrap_or("<missing>");
        if want != got {
            message.push_str(&format!("  line {i}\n    expected: {want:?}\n    actual:   {got:?}\n"));
        }
    }
    panic!("{message}");
}

// ---- golden ------------------------------------------------------------------------------------------------------ //

#[test]
fn golden_layout_matches_upstream_line_by_line() {
    let manifest = manifest();
    let fixtures = manifest["fixtures"].as_array().expect("fixtures array");
    let mut checked = 0;
    for fixture in fixtures {
        let name = fixture["name"].as_str().expect("fixture name");
        let expected = read_lines(fixture["file"].as_str().expect("file"));
        let actual = build(fixture);
        report(name, &expected, &actual);
        checked += 1;
    }
    assert!(checked >= 6, "at least six golden fixtures, found {checked}");
}

#[test]
fn every_fixture_has_a_file_of_the_declared_width() {
    let manifest = manifest();
    for fixture in manifest["fixtures"].as_array().expect("fixtures") {
        let name = fixture["name"].as_str().expect("name");
        let path = fixtures_dir().join(fixture["file"].as_str().expect("file"));
        assert!(path.is_file(), "{} is missing", path.display());
        let columns = fixture["columns"].as_u64().unwrap_or(0) as usize;
        for line in read_lines(fixture["file"].as_str().expect("file")) {
            assert!(
                line.width() <= columns,
                "{name}: a row is {} cells in {columns} columns: {line:?}",
                line.width()
            );
        }
    }
}

// ---- the footer -------------------------------------------------------------------------------------------------- //

#[test]
fn the_footer_is_exactly_one_row_at_every_width() {
    for columns in [20, 30, 40, 80, 100, 120, 160] {
        let row = Layout::new(columns, 24).footer(&footer_state());
        assert!(
            !row.contains('\n'),
            "the footer must stay one line at {columns}: {row:?}"
        );
        assert_eq!(row.width(), columns, "the footer fills {columns} cells: {row:?}");
    }
}

#[test]
fn the_footer_keeps_the_bar_the_cost_and_the_hint_at_eighty() {
    let row = Layout::new(80, 24).footer(&footer_state());
    assert!(row.starts_with("  gpt-6.1-sol · high"), "{row:?}");
    assert!(row.contains("? for shortcuts"), "{row:?}");
    assert!(row.contains("42%"), "{row:?}");
    assert!(row.contains("\u{2248}$1.23"), "{row:?}");
    assert_eq!(row.matches('\u{2501}').count(), 16, "wide bar at 80 columns: {row:?}");
}

#[test]
fn the_footer_gives_up_the_bar_then_the_cost_then_the_hint() {
    // 40 columns: no room for a bar (bar_width is 0), so the label is the percentage.
    let forty = Layout::new(40, 24).footer(&footer_state());
    assert!(!forty.contains('\u{2501}'), "{forty:?}");
    assert!(forty.contains("42% context"), "{forty:?}");
    assert!(
        !forty.contains("? for shortcuts"),
        "the hint goes before the model: {forty:?}"
    );
    assert!(!forty.contains("1.23"), "the cost goes with it: {forty:?}");

    // 20 columns: still too wide for the model, so it is cut with an ellipsis.
    let twenty = Layout::new(20, 24).footer(&footer_state());
    assert_eq!(twenty, "  gpt-6.1-sol · h…  ");
}

#[test]
fn a_flash_takes_the_hints_place_and_is_never_given_up() {
    let mut state = footer_state();
    state.flash = Some("Copied 12 characters".to_string());
    let wide = Layout::new(80, 24).footer(&state);
    assert!(wide.contains("Copied 12 characters"), "{wide:?}");
    assert!(!wide.contains("? for shortcuts"), "{wide:?}");

    // A search's count is kept the same way, down to the last give-up on a narrow row.
    state.flash = None;
    state.hint = Hint::finding(false, 0, 0);
    let narrow = Layout::new(20, 24).footer(&state);
    assert!(narrow.contains("type to search"), "{narrow:?}");
}

#[test]
fn a_slam_on_the_stage_leaves_the_bar_s_place_empty() {
    let mut state = footer_state();
    state.staging = true;
    let row = Layout::new(80, 24).footer(&state);
    assert!(!row.contains('\u{2501}'), "the bar is on the stage: {row:?}");
    assert!(row.contains("context "), "its label stays: {row:?}");
    assert_eq!(row.width(), 80);
}

#[test]
fn the_footer_origin_is_where_the_stage_travels_from() {
    for (columns, origin) in [
        (20, (31, 12)),
        (30, (41, 12)),
        (40, (38, 12)),
        (80, (48, 16)),
        (100, (48, 36)),
        (120, (64, 40)),
        (140, (76, 48)),
    ] {
        assert_eq!(
            Layout::new(columns, 24).footer_origin(&footer_state()),
            origin,
            "origin at {columns} columns"
        );
    }
}

// ---- the menu ---------------------------------------------------------------------------------------------------- //

#[test]
fn the_menu_filters_on_the_prefix_and_marks_the_selected_row() {
    let layout = Layout::new(80, 24);
    let rows = layout.menu("/co", &commands(), 1);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[0].starts_with("   /copy"), "{:?}", rows[0]);
    assert!(rows[1].starts_with(" ❯ /context"), "{:?}", rows[1]);
    assert!(!rows.iter().any(|row| row.contains("/diff")), "{rows:?}");
    // The label column is as wide as the longest name of the whole list, selected row included.
    assert_eq!(rows[0].find("copy"), Some(4));
}

#[test]
fn the_menu_scrolls_with_the_selection_and_says_where_it_is() {
    let layout = Layout::new(80, 24);
    let rows = layout.menu("/", &commands(), 10);
    // Eight rows, the window centred on the selection, and a footer line naming the position.
    assert_eq!(rows.len(), 9, "{rows:?}");
    assert_eq!(rows[8], "   11 of 23 · ↑↓ for more");
    let marked = rows
        .iter()
        .position(|row| row.starts_with(" ❯ "))
        .expect("a selected row");
    assert_eq!(
        marked, 4,
        "10 - 8 / 2 = 6 is the window start, so row 4 holds it: {rows:?}"
    );
    assert!(rows[marked].contains("/status"), "{:?}", rows[marked]);
}

#[test]
fn a_menu_row_never_exceeds_the_width() {
    // Upstream pads the label column and then crops the description to `width - label_w - 4`, so the widest row is
    // `width - 1` cells, not `width`: three cells for the mark, label_w, and the description's room.
    for columns in [40, 56, 70, 80, 100, 140] {
        for row in Layout::new(columns, 24).menu("/", &commands(), 0) {
            assert!(row.width() <= columns, "{columns}: {row:?}");
        }
    }
}

// ---- the help ---------------------------------------------------------------------------------------------------- //

#[test]
fn the_help_fills_three_columns_at_a_hundred_and_twenty_and_two_at_eighty() {
    let two = Layout::new(80, 40).help();
    assert_eq!(two.len(), 9);
    let three = Layout::new(120, 40).help();
    assert_eq!(three.len(), 6);
    // Columns are filled down, so the first row is the first key of each column.
    assert!(
        three[0].contains("  /         ") && three[0].contains("ctrl+r"),
        "{:?}",
        three[0]
    );
}

#[test]
fn the_help_wraps_to_one_column_on_a_narrow_screen() {
    let rows = Layout::new(40, 40).help();
    assert_eq!(rows.len(), 18, "one key per row: {rows:?}");
    assert!(rows[0].starts_with("  /"), "{:?}", rows[0]);
    assert!(rows[17].contains("quit"), "{:?}", rows[17]);
}

#[test]
fn the_help_pages_when_the_screen_is_short() {
    let view = Layout::new(80, 12).help_at(false, 0);
    assert!(view.paged);
    assert_eq!(view.pages, 2);
    assert_eq!(view.lines.len(), 7, "six rows and the page line: {:?}", view.lines);
    assert_eq!(view.lines[6], " 1/2 · ↑↓ more · esc close");

    let second = Layout::new(80, 12).help_at(false, 1);
    assert_eq!(second.page, 1);
    assert_eq!(
        second.lines.last().map(String::as_str),
        Some(" 2/2 · ↑↓ more · esc close")
    );
    assert_eq!(second.lines.len(), 4, "three keys left and the page line");
    // Asking for a page past the end stays on the last one.
    assert_eq!(Layout::new(80, 12).help_at(false, 99).page, 1);
}

// ---- the stage --------------------------------------------------------------------------------------------------- //

#[test]
fn the_stage_is_four_rows_with_the_label_the_bar_and_the_percentage() {
    let rows = stage_at(80, 80.0);
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[0], " ".repeat(80));
    assert!(
        rows[1].starts_with(" ◈ The model is editing its own context"),
        "{:?}",
        rows[1]
    );
    // The label sits where it sits in the footer: "context" ends where the bar starts.
    let expected = format!("  context {}  42%{}", "\u{2501}".repeat(16), " ".repeat(49));
    assert_eq!(rows[2], expected);
    assert_eq!(rows[3], " ".repeat(80));
}

#[test]
fn the_stage_holds_the_result_line_once_the_slam_has_landed() {
    let rows = stage_at(80, 80.0 + 60.0);
    // frame 140 is past HIT (44) and before END (90), so the result line is held.
    assert!(rows[1].contains("The model edited its own context"), "{:?}", rows[1]);
    assert!(rows[1].contains("48.2K \u{2192} \u{2248}9.6K tokens"), "{:?}", rows[1]);
}
