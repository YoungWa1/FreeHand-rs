//! The system prompt, embedded verbatim, and its two placeholder substitutions.
//!
//! The template is 1152 bytes, no BOM, exactly one trailing `\n`, SHA-256
//! `aea7a9a804c2c1fa32fc42b90b36dd4cc49cc320afddf1f8ea624766e010802c`. It is model-visible input, so it is embedded
//! rather than read at runtime: a missing file must not silently change what the model sees.

/// `prompt.md`, byte for byte.
pub const TEMPLATE: &str = include_str!("prompt.md");

/// The placeholders filled in per session.
pub const TRANSCRIPT_PATH: &str = "{transcript_path}";
pub const IMAGE_PART: &str = "{image_part}";

/// `session.DISPLAY_NOTE` `DISPLAY_NOTE`: appended to `prompt.md` for the web and desktop interfaces.
///
/// Model-visible input. The session creator must append it in this exact position (after the template, before the
/// interactive note), or a web session's model is told about a different set of capabilities than upstream's.
pub const DISPLAY_NOTE: &str = "
## Displaying images

In the web and desktop interfaces, show a local image in your reply with `![description](path/to/image.png)`.
Paths can be absolute or relative to the working directory. Images must be in the working directory, session directory,
or system temporary directory. Adding an image to your transcript lets you inspect it; it does not display it in your
reply.
";

/// `session.INTERACTIVE_NOTE` `INTERACTIVE_NOTE`: appended to `prompt.md` for every interactive session.
pub const INTERACTIVE_NOTE: &str = "
This is an interactive session with a person. A reply without a tool call ends your turn and is shown to them; their next message continues the session.
";

/// `session.create()`'s `prompt.md` (`session.create`): the template, the display note for web, then the
/// interactive note.
///
/// One function for every entry point (CLI headless, CLI interactive, web server) so the three cannot drift. The two
/// placeholders stay literal on disk; [`render`] fills them when a run starts.
pub fn session_prompt(web: bool, interactive: bool) -> String {
    let mut text = TEMPLATE.to_string();
    if web {
        text.push_str(DISPLAY_NOTE);
    }
    if interactive {
        text.push_str(INTERACTIVE_NOTE);
    }
    text
}

/// The prompt with `{transcript_path}` and `{image_part}` replaced.
///
/// The two placeholders are disjoint, so the order of the substitutions cannot matter.
pub fn render(transcript_path: &str, image_part: &str) -> String {
    TEMPLATE
        .replace(TRANSCRIPT_PATH, transcript_path)
        .replace(IMAGE_PART, image_part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_keeps_its_byte_contract() {
        assert_eq!(TEMPLATE.len(), 1152);
        assert!(TEMPLATE.ends_with('\n'));
        assert!(!TEMPLATE.starts_with('\u{feff}'));
        assert_eq!(TEMPLATE.matches(TRANSCRIPT_PATH).count(), 2);
        assert_eq!(TEMPLATE.matches(IMAGE_PART).count(), 1);
    }

    #[test]
    fn session_prompt_appends_the_notes_in_upstream_order() {
        assert_eq!(session_prompt(false, false), TEMPLATE);
        assert_eq!(session_prompt(false, true), format!("{TEMPLATE}{INTERACTIVE_NOTE}"));
        assert_eq!(session_prompt(true, false), format!("{TEMPLATE}{DISPLAY_NOTE}"));
        assert_eq!(
            session_prompt(true, true),
            format!("{TEMPLATE}{DISPLAY_NOTE}{INTERACTIVE_NOTE}")
        );
        // The notes are model-visible, so their first and last bytes are part of the contract.
        assert!(DISPLAY_NOTE.starts_with(
            "
## Displaying images

"
        ));
        assert!(DISPLAY_NOTE.ends_with(
            "reply.
"
        ));
        assert!(INTERACTIVE_NOTE.starts_with(
            "
This is an interactive session with a person."
        ));
        assert!(INTERACTIVE_NOTE.ends_with(
            "continues the session.
"
        ));
    }

    #[test]
    fn render_fills_both_placeholders() {
        let rendered = render("/s/transcript.json", "IMAGE");
        assert!(!rendered.contains(TRANSCRIPT_PATH));
        assert!(!rendered.contains(IMAGE_PART));
        assert_eq!(rendered.matches("/s/transcript.json").count(), 2);
        assert_eq!(rendered.matches("IMAGE").count(), 1);
    }
}
