use super::*;
use crate::selection::{Pos, Selection};

#[test]
fn a_selection_over_an_empty_viewport_does_not_panic() {
    // The viewport is empty because the console was shrunk to one row; the selection was made before that.
    let mut app = App::new(80, 1);
    app.selection = Some(Selection {
        anchor: Pos { row: 0, col: 0 },
        cursor: Pos { row: 2, col: 3 },
        pressed: true,
        word: false,
    });
    let frame = app.frame();
    assert!(!frame.is_empty(), "the frame still draws its footer");
}

#[test]
fn a_long_input_wraps_by_display_cells_and_reports_the_hardware_cursor() {
    let mut app = App::new(20, 10);
    app.input = "abcdefghijklmnopqrstuvwxyz".to_string();
    app.cursor = 26;
    let frame = app.frame();
    let (row, col) = app.input_cursor.expect("the composer has a visible cursor");
    assert!(row < frame.len(), "cursor row {row} inside the frame");
    assert!(
        frame[row].contains("rstuvwxyz"),
        "the tail is visible on the cursor row: {:?}",
        frame[row]
    );
    assert_eq!(col, 3 + 9, "prefix 3 cells + nine chars after the wrap");
    assert!(
        frame.iter().any(|line| line.contains(" › abcdefghijklmnopq")),
        "the first 17 cells stay on the first row: {frame:?}"
    );
}

#[test]
fn a_multiline_input_scrolls_to_keep_the_caret_and_tail_visible() {
    let mut app = App::new(20, 5);
    app.input = (0..10).map(|i| format!("line{i}")).collect::<Vec<_>>().join("\n");
    app.cursor = app.input.chars().count();
    let frame = app.frame();
    let (row, _) = app.input_cursor.expect("cursor visible at the end");
    assert!(frame[row].contains("line9"), "tail line visible: {frame:?}");
    assert_eq!(app.input_scroll, 6, "ten rows with four visible starts at 6");
    assert!(
        frame.iter().all(|line| !line.contains("line0")),
        "old rows scrolled away: {frame:?}"
    );
    // Moving the caret to the start scrolls back up.
    app.cursor = 0;
    let first = app.frame();
    let (row, _) = app.input_cursor.expect("cursor visible at the start");
    assert!(first[row].contains(" › line0"), "start line visible: {first:?}");
    assert_eq!(app.input_scroll, 0);
}
