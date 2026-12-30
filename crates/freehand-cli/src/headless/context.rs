//! `session.custom_context_block()` in front of a resumed headless message (`ui.run_headless`, 0.2.1).
//! Kept outside [`super::checkpoint`] so a build without the `workbench` feature still compiles it.

/// The person's `custom_context` setting as the block put in front of a message, or "" when there is none.
pub(crate) fn with_custom_context(text: &str) -> String {
    format!(
        "{}{}",
        freehand_session::skills::custom_context_block(&crate::headless::load_settings()),
        text
    )
}
