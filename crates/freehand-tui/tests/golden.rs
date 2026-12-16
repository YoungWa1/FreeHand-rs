//! `A-M5-06`: the renderer's plain text, line for line, against what upstream rich printed.
//!
//! The expected text is not written here. `tests/fixtures/gen_golden.py` runs the upstream `Renderer` (rich, via
//! `ScreenLog`/`LogConsole`) over each scripted event stream and dumps the screen; `manifest.json` carries the same
//! streams. This test replays them through our `Renderer` and compares, so a mismatch means our rendering drifted
//! from the original, not that someone edited an expectation.

use std::fs;
use std::path::{Path, PathBuf};

use freehand_tui::{LogState, Renderer};
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn read_lines(name: &str) -> Vec<String> {
    let text = fs::read_to_string(fixtures_dir().join(name)).unwrap_or_else(|err| panic!("read fixture {name}: {err}"));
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

fn replay(fixture: &Value) -> Renderer {
    let width = fixture["width"].as_u64().unwrap_or(80) as usize;
    let mut renderer = Renderer::with_width(width);
    for event in fixture["events"].as_array().cloned().unwrap_or_default() {
        renderer.event(&event);
    }
    if fixture.get("expanded").and_then(Value::as_bool) == Some(true) {
        // ctrl+o is a render-time switch and a whole re-flow, not a second print (`ui.Interactive.replay`).
        renderer.set_expanded(true);
    }
    renderer
}

fn report(name: &str, expected: &[String], actual: &[String]) {
    if expected == actual {
        return;
    }
    let mut message = format!("{name}: {} expected lines, {} actual\n", expected.len(), actual.len());
    let rows = expected.len().max(actual.len());
    for i in 0..rows {
        let want = expected.get(i).map(String::as_str).unwrap_or("<missing>");
        let got = actual.get(i).map(String::as_str).unwrap_or("<missing>");
        if want != got {
            message.push_str(&format!("  line {i}\n    expected: {want:?}\n    actual:   {got:?}\n"));
        }
    }
    panic!("{message}");
}

#[test]
fn golden_rendering_matches_upstream_line_by_line() {
    let manifest = manifest();
    let fixtures = manifest["fixtures"].as_array().expect("fixtures array");
    let mut checked = 0;
    for fixture in fixtures {
        let name = fixture["name"].as_str().expect("fixture name");
        let expected = read_lines(fixture["lines"].as_str().expect("lines"));
        let mut renderer = replay(fixture);
        if widget_resize(fixture, &mut renderer, name) {
            checked += 1;
            continue;
        }
        let actual = renderer.lines().to_vec();
        report(name, &expected, &actual);
        checked += 1;
    }
    assert!(checked >= 6, "at least six golden fixtures, found {checked}");
}

/// The resize fixture: check the viewport before the resize, then the anchored viewport after it.
fn widget_resize(fixture: &Value, renderer: &mut Renderer, name: &str) -> bool {
    let Some(height) = fixture.get("view_height").and_then(Value::as_u64) else {
        return false;
    };
    let height = height as usize;
    let scroll = fixture["scroll_before_resize"].as_u64().unwrap_or(0) as isize;
    let resize_to = fixture["resize_to"].as_u64().expect("resize_to") as usize;
    renderer.view(height);
    renderer.log_mut().scroll(scroll);
    let before = renderer.view(height);
    report(
        &format!("{name}/before"),
        &read_lines(fixture["before"].as_str().expect("before")),
        &before,
    );
    renderer.set_width(resize_to);
    let after = renderer.view(height);
    report(
        &format!("{name}/after"),
        &read_lines(fixture["after"].as_str().expect("after")),
        &after,
    );
    assert_eq!(renderer.log().width, resize_to);
    true
}

#[test]
fn every_fixture_has_an_event_stream_and_a_file() {
    let manifest = manifest();
    for fixture in manifest["fixtures"].as_array().expect("fixtures") {
        let name = fixture["name"].as_str().expect("name");
        assert!(fixture.get("events").is_some(), "{name} has no events");
        let path = fixtures_dir().join(fixture["lines"].as_str().expect("lines"));
        assert!(path.is_file(), "{} is missing", path.display());
    }
}

// ---- behaviour tests that do not depend on a golden file -------------------------------------------------------- //

#[test]
fn folding_and_unfolding_changes_the_line_count_without_duplicates() {
    let manifest = manifest();
    let fixture = manifest["fixtures"]
        .as_array()
        .expect("fixtures")
        .iter()
        .find(|f| f["name"] == "tool_collapsed")
        .expect("tool_collapsed fixture")
        .clone();
    let mut renderer = replay(&fixture);
    let folded = renderer.lines().to_vec();
    renderer.set_expanded(true);
    let expanded = renderer.lines().to_vec();
    assert!(expanded.len() > folded.len(), "ctrl+o shows more of every command");
    assert!(expanded.iter().any(|line| line.contains("$ cargo test --quiet")));
    for line in &expanded {
        assert!(
            !line.contains("Running 1 shell command"),
            "no leftover Running line: {line:?}"
        );
    }
    renderer.set_expanded(false);
    assert_eq!(renderer.lines(), folded.as_slice());
}

#[test]
fn dropping_a_cancelled_turn_removes_its_lines() {
    let mut log = LogState::new(60);
    log.push(vec![" › question".to_string()]);
    let reply = log.push_gutter(
        vec!["a half written answer".to_string()],
        freehand_tui::log::Gutter::blank(" ├─ "),
    );
    log.push(vec![" │".to_string()]);
    assert_eq!(log.count(), 3);
    log.drop_from(reply);
    assert_eq!(log.count(), 1);
    assert_eq!(log.lines[0], " › question");
}
