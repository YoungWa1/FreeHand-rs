use super::input_selection;

#[test]
fn selected_input_cells_are_reverse_videoed() {
    assert_eq!(input_selection("abcdef", 0, Some((2, 4))), "ab\u{1b}[7mcd\u{1b}[0mef");
    // A selection that only covers another line leaves this one alone.
    assert_eq!(input_selection("abc", 0, Some((5, 7))), "abc");
    assert_eq!(input_selection("abc", 0, None), "abc");
}
