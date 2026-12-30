use super::*;
#[test]
fn match_cells_measures_each_gap_once_and_skips_overlaps() {
    // Two hits: cells 0 and 12 (`hello world hello`).
    assert_eq!(match_cells("hello world hello", "hello"), vec![0, 12]);
    // Non-overlapping: `aaaa` holds two `aa`, not three.
    assert_eq!(match_cells("aaaa", "aa"), vec![0, 2]);
    // Wide characters count as two cells, so the offset is a cell offset and not a character index.
    assert_eq!(match_cells("中文abc中文", "abc"), vec![4]);
    assert_eq!(match_cells("中文中文", "中文"), vec![0, 4]);
    // Nothing to find, and an empty query (upstream returns before searching).
    assert_eq!(match_cells("hello", "zzz"), Vec::<usize>::new());
    assert_eq!(match_cells("hello", ""), Vec::<usize>::new());
    assert_eq!(match_cells("", "x"), Vec::<usize>::new());
}

#[test]
fn highlight_matches_marks_every_match_and_the_one_in_view_apart() {
    let frags = vec![("class:x".to_string(), "ab cd ab".to_string())];
    let starts = match_cells("ab cd ab", "ab");
    assert_eq!(starts, vec![0, 6]);
    let out = highlight_matches(&frags, &starts, cells("ab"), Some(6));
    let text: String = out.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(text, "ab cd ab", "the words are untouched");
    // One fragment per cell, and the two `a`/`b` pairs carry the search classes: the second is `current`.
    let marked: Vec<(String, String)> = out
        .iter()
        .filter(|(style, _)| style.contains("search"))
        .map(|(style, text)| (style.clone(), text.clone()))
        .collect();
    assert_eq!(
        marked,
        vec![
            ("class:x class:search".to_string(), "a".to_string()),
            ("class:x class:search".to_string(), "b".to_string()),
            ("class:x class:search.current".to_string(), "a".to_string()),
            ("class:x class:search.current".to_string(), "b".to_string()),
        ]
    );
    // A styled line split across fragments is walked once, in display order.
    let split = vec![("a".to_string(), "x".to_string()), ("b".to_string(), "ab".to_string())];
    let out = highlight_matches(&split, &match_cells("xab", "ab"), 2, None);
    assert_eq!(
        out,
        vec![
            ("a".to_string(), "x".to_string()),
            ("b class:search".to_string(), "a".to_string()),
            ("b class:search".to_string(), "b".to_string()),
        ]
    );
    // No matches: every cell keeps its own style and gains nothing.
    let plain = vec![("class:x".to_string(), "ab".to_string())];
    assert_eq!(
        highlight_matches(&plain, &[], 2, None),
        vec![
            ("class:x".to_string(), "a".to_string()),
            ("class:x".to_string(), "b".to_string()),
        ]
    );
}

#[test]
fn terminal_control_sequences_never_reach_the_screen() {
    let mut log = LogState::new(80);
    log.push(vec![
        "before\x1b[2Jafter".to_string(),
        "clip\x1b]52;c;secret\x07 text".to_string(),
        "bell\x07ok".to_string(),
    ]);
    assert_eq!(log.lines, vec!["beforeafter", "clip text", "bellok"]);
    let terminated_osc = "\x1b]52;c;secret\x1b\\".to_string();
    assert_eq!(clean_line(&terminated_osc), "");
    assert_eq!(clean_line("a\tb"), "a\tb");
}

#[test]
fn push_appends_in_order() {
    let mut log = LogState::new(20);
    let a = log.push(vec!["one".into()]);
    let b = log.push(vec!["two".into(), "three".into()]);
    assert_eq!(log.lines, vec!["one", "two", "three"]);
    assert_eq!(log.starts, vec![0, 1]);
    assert_ne!(a, b);
}

#[test]
fn redraw_from_replaces_in_place_and_never_duplicates() {
    let mut log = LogState::new(40);
    log.push(vec![" › run it".into()]);
    let id = log.push(vec![" ├─ Running 1 shell command…".into()]);
    log.push(vec![" ╰─ ✓ Done".into()]);
    log.redraw_from(id, vec![" ├─ Ran 1 shell command".into()]);
    assert_eq!(log.lines, vec![" › run it", " ├─ Ran 1 shell command", " ╰─ ✓ Done"]);
    assert!(!log.lines.iter().any(|l| l.contains("Running")));
}

#[test]
fn redraw_from_shifts_later_blocks() {
    let mut log = LogState::new(60);
    let id = log.push(vec!["a".into()]);
    log.push(vec!["b".into()]);
    log.redraw_from(id, vec!["a1".into(), "a2".into(), "a3".into()]);
    assert_eq!(log.lines, vec!["a1", "a2", "a3", "b"]);
    assert_eq!(log.starts, vec![0, 3]);
}

#[test]
fn drop_from_cleans_up() {
    let mut log = LogState::new(60);
    let keep = log.push(vec!["keep".into()]);
    let cut = log.push(vec!["half a reply".into(), "more".into()]);
    log.drop_from(cut);
    assert_eq!(log.lines, vec!["keep"]);
    assert_eq!(log.blocks.len(), 1);
    assert_eq!(log.index_of(keep), Some(0));
    assert_eq!(log.index_of(cut), None);
}

#[test]
fn drop_from_unknown_id_is_a_no_op() {
    let mut log = LogState::new(60);
    log.push(vec!["keep".into()]);
    log.drop_from(999);
    assert_eq!(log.lines, vec!["keep"]);
}

#[test]
fn empty_blocks_add_no_lines() {
    let mut log = LogState::new(60);
    log.push(Vec::new());
    assert!(log.lines.is_empty());
    assert_eq!(log.viewport(10), Vec::<String>::new());
}

#[test]
fn long_line_folds_and_keeps_the_gutter() {
    let mut log = LogState::new(20);
    log.push_gutter(vec!["one two three four five six".into()], Gutter::new(" ├─ ", " │  "));
    assert_eq!(log.lines[0], " ├─ one two three");
    assert_eq!(log.lines[1], " │  four five six");
    assert_eq!(log.wraps, vec![Some(Wrap::Space), None]);
}

#[test]
fn a_chopped_word_joins_without_a_space() {
    let mut log = LogState::new(10);
    log.push(vec!["abcdefghijklmno".into()]);
    assert_eq!(log.lines, vec!["abcdefghij", "klmno"]);
    assert_eq!(log.wraps, vec![Some(Wrap::Join), None]);
}

#[test]
fn reflow_keeps_the_same_block_when_lines_reflow() {
    let mut log = LogState::new(40);
    log.push(vec![" › ask".into()]);
    log.push_gutter(
        vec![
            "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen \
                 seventeen eighteen nineteen twenty"
                .into(),
        ],
        Gutter::new(" ├─ ", " │  "),
    );
    log.push(vec![" ╰─ ✓ done".into()]);
    log.view(3);
    log.scroll(2);
    log.view(3);
    let (block, within) = log.anchor();
    assert_eq!(block, 1, "the pane starts inside the reply");
    assert_eq!(within, 0);
    log.reflow(16);
    log.view(3);
    assert_eq!(log.anchor().0, 1, "still inside the reply after the resize");
    assert!(log.top >= log.starts[1] && log.top < log.lines.len());
}

#[test]
fn gutter_blank_lines_keep_the_prefix() {
    let mut log = LogState::new(20);
    log.push_gutter(
        vec!["first".into(), String::new(), "third".into()],
        Gutter::new(" ├─ ", " │  "),
    );
    assert_eq!(log.lines, vec![" ├─ first", " │  ", " │  third"]);
}

#[test]
fn redraw_from_zero_returns_to_the_newest() {
    let mut log = LogState::new(30);
    for i in 0..10 {
        log.push(vec![format!("line {i}")]);
    }
    log.view(3);
    log.scroll(5);
    assert!(log.offset > 0);
    log.redraw_from(0, vec!["line 0".into()]);
    assert_eq!(log.offset, 0);
}

#[test]
fn wide_characters_take_two_cells() {
    assert_eq!(cells("中文"), 4);
    assert_eq!(cells("🚀"), 2);
    let mut log = LogState::new(10);
    log.push(vec!["中文中文中文".into()]);
    assert_eq!(log.lines, vec!["中文中文中", "文"]);
}

#[test]
fn reflow_keeps_the_anchor_block_and_line() {
    let mut log = LogState::new(20);
    for i in 0..10 {
        log.push(vec![format!("line {i}")]);
    }
    log.view(4); // newest four: lines 6..9
    log.scroll(3);
    log.view(4); // top 3
    assert_eq!(log.top, 3);
    let (block, within) = log.anchor();
    assert_eq!((block, within), (3, 0));
    log.reflow(10);
    let shown = log.view(4);
    assert_eq!(log.top, 3, "the pane still starts on line 3");
    assert_eq!(shown[0], "line 3");
}

#[test]
fn reflow_at_the_bottom_stays_at_the_bottom() {
    let mut log = LogState::new(40);
    for i in 0..5 {
        log.push(vec![format!("line {i}")]);
    }
    log.view(3);
    assert_eq!(log.offset, 0);
    log.reflow(20);
    assert_eq!(log.offset, 0);
    assert_eq!(log.view(2).last().unwrap(), "line 4");
}

#[test]
fn reflow_force_shows_the_newest() {
    let mut log = LogState::new(20);
    for i in 0..10 {
        log.push(vec![format!("line {i}")]);
    }
    log.view(3);
    log.scroll(4);
    assert!(log.offset > 0);
    log.reflow_force(12);
    assert_eq!(log.offset, 0);
}

#[test]
fn viewport_marks_how_far_back_it_is() {
    let mut log = LogState::new(30);
    for i in 0..10 {
        log.push(vec![format!("line {i}")]);
    }
    log.view(3);
    log.scroll(2);
    let shown = log.viewport(3);
    assert_eq!(shown.len(), 3);
    assert!(shown[2].contains("newer lines"));
    assert_eq!(shown[0], "line 5");
}

#[test]
fn new_output_does_not_push_a_scrolled_back_view() {
    let mut log = LogState::new(30);
    for i in 0..10 {
        log.push(vec![format!("line {i}")]);
    }
    log.view(3);
    log.scroll(4);
    let before = log.viewport(3);
    log.push(vec!["new output".into()]);
    let after = log.viewport(3);
    assert_eq!(before[..2], after[..2], "the pane keeps looking at the same lines");
}

#[test]
fn csi_osc_charset_and_c0_controls_are_removed_but_layout_stays() {
    assert_eq!(clean("a\x1b[31mred\x1b[0m b"), "ared b");
    assert_eq!(clean("x\x1b]0;title\x07y"), "xy");
    assert_eq!(clean("x\x1b]0;title\x1b\\y"), "xy");
    assert_eq!(clean("x\x1b(BY"), "xY");
    assert_eq!(clean("a\x00b\x07c\x1b[2Jd"), "abcd");
    assert_eq!(clean("line\tone\nline two"), "line\tone\nline two");
}
