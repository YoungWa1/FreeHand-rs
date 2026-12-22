use super::*;

#[test]
fn a_local_time_stamp_and_its_zone_spelling() {
    let time = LocalTime {
        year: 2026,
        month: 12,
        day: 3,
        hour: 15,
        minute: 0,
        second: 0,
        offset_minutes: 480,
    };
    assert_eq!(time.stamp(), "20261203-150000");
    assert_eq!(time.iso8601(), "2026-12-03T15:00:00+0800");
    assert_eq!(time.session_id("abcdef"), "20261203-150000-abcdef");
    let west = LocalTime {
        offset_minutes: -300,
        ..time
    };
    assert_eq!(west.iso8601(), "2026-12-03T15:00:00-0500");
}

#[test]
fn clip_title_counts_code_points_and_breaks_at_a_word() {
    let long = "a".repeat(81);
    let clipped = clip_title(&long);
    assert_eq!(clipped.chars().count(), 80);
    assert!(clipped.ends_with('…'));
    let cjk = "中".repeat(100);
    assert_eq!(clip_title(&cjk).chars().count(), 80);
}
