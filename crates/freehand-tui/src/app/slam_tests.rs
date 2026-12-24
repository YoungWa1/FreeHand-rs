use super::*;
use crate::commands::{Session, Status};

struct SlamSession;
impl Session for SlamSession {
    fn status(&self) -> Status {
        Status {
            context_used: 48_000,
            context_window: Some(100_000),
            ..Status::default()
        }
    }
}

fn app() -> App {
    App::with_parts(
        100,
        24,
        Mode::FullScreen,
        Box::new(SlamSession),
        Box::new(NotConnected::default()),
    )
}

#[test]
fn edit_note_matches_upstream_tokens_and_images() {
    assert_eq!(
        edit_note(&json!({"tokens_before": 48_200, "tokens_after_est": 9_600})),
        "48.2K → ≈9.6K tokens (-80%)"
    );
    assert_eq!(
        edit_note(&json!({
            "tokens_before": null, "tokens_after_est": null, "before": 10, "after": 12,
            "images_before": 0, "images_after": 2
        })),
        "10 → 12 items · +2 images"
    );
}

#[test]
fn a_transcript_edit_starts_the_slam_stage_and_finishes_into_the_log() {
    let mut app = app();
    app.apply_event(&json!({
        "type": "transcript_edit",
        "when": "threshold",
        "tokens_before": 48_000,
        "tokens_after_est": 9_600,
        "viewed": [],
        "images_before": 0,
        "images_after": 0,
        "before": 10,
        "after": 10,
    }));
    assert!(app.animating(), "the slam must start");
    let frame = app.frame();
    assert_eq!(
        frame
            .iter()
            .filter(|line| line.contains("The model is editing its own context"))
            .count(),
        1,
        "{frame:?}"
    );
    // 时间推进到动画结束：stage 消失，结果行进 log。
    app.slam.as_mut().unwrap().started = Instant::now() - Duration::from_secs(10);
    let frame = app.frame();
    assert!(!app.animating(), "the slam ends at SLAM_TOTAL frames");
    assert!(
        frame
            .iter()
            .any(|line| line.contains("The model edited its own context")),
        "{frame:?}"
    );
}

#[test]
fn viewed_or_tiny_edits_do_not_start_the_slam() {
    let mut app = app();
    app.apply_event(&json!({
        "type": "transcript_edit", "tokens_before": 48_000, "tokens_after_est": 9_600,
        "viewed": [{"w": 1, "h": 1}]
    }));
    assert!(!app.animating());
    app.apply_event(&json!({
        "type": "transcript_edit", "tokens_before": 48_000, "tokens_after_est": 47_900, "viewed": []
    }));
    assert!(!app.animating());
}
