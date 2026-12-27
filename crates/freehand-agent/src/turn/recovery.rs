//! Failure-classification helpers for the turn loop: the transcript-edit regexes and the image-input tests.
//!
//! Moved out of `turn.rs` unchanged (same regexes, same order of checks): the loop only calls them.

use super::*;

/// `re.search(r"\b(?:messages|input)(?:\[\d+\]|\.\d+)(?:\.content)?(?=\s|:|$)", message, re.I)`
/// (`agent.ModelError.rejects_transcript_edit`, 0.1.5). The `.content` suffix is optional because gateways also name the message directly.
/// Rust's regex engine has no look-around, so the same trailing boundary is consumed rather than asserted.
pub(super) fn content_path_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:messages|input)(?:\[\d+\]|\.\d+)(?:\.content)?(?:\s|:|$)")
            .expect("the content-path regex is valid")
    })
}

/// `re.search(r"\b(?:missing field|invalid type|unknown variant|unknown field)\b", message, re.I)`
/// (`agent.ModelError.rejects_transcript_edit`).
pub(super) fn schema_error_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:missing field|invalid type|unknown variant|unknown field)\b")
            .expect("the schema-error regex is valid")
    })
}

/// `re.search(r"persistent|clock|reasoning_deadline", body, re.I)` (`agent.Agent.run_turn`, 0.2.0): the service named
/// the Persistent clock while rejecting a request. Alternative substrings, not whole words — "not persistent" and
/// "reasoning_deadline_exceeded" both hit.
pub(super) fn persistent_rejection(body: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)persistent|clock|reasoning_deadline").expect("the persistent regex is valid")
    })
    .is_match(body)
}

/// `image_input_error(body)` (`agent.image_input_error`): some gateways report image validation as an HTTP 200 stream with
/// an unknown error code, so the text is the only signal. Verbatim regex, `re.I`.
pub(super) fn image_input_error(body: &str) -> bool {
    // 0.1.6: a generic processing failure can be transient; only an explicit input rejection is permanent.
    let code = freehand_providers::error::error_code(body);
    if code.as_deref() == Some("invalid_request_error") {
        static DETAIL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let detail_re = DETAIL.get_or_init(|| {
            regex::Regex::new(r"(?i)^could not process (?:the )?image[.!]?$").expect("image detail regex")
        });
        let detail = freehand_core::text::error_detail(body);
        if detail_re.is_match(detail.trim()) {
            return true;
        }
    }
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)input_image image_url normalization error|\binvalid_image(?:_[a-z]+)?\b|\binvalid image\b|\bimage data\b.*\b(?:invalid|valid image|decode)\b",
        )
        .expect("the image-input regex is valid")
    });
    regex.is_match(body)
}

/// The first part of an image-rejection note (`agent.Agent.run_turn`): a 400/422 whose body mentions an image.
pub(super) fn body_mentions_image(body: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:image|vision|multimodal)\b").expect("the image-mention regex is valid")
    });
    regex.is_match(body)
}

/// The whole condition of `agent.image_input_error`: this failure is about an attached image. The 400/422 branch reads
/// the body's words; the 200 branch reads [`image_input_error`].
pub(super) fn image_rejected(failure: &ModelFailure) -> bool {
    // Upstream includes `image_input_error` in the 400/422 branch too (F17): gateways report `invalid_image`
    // on a 400 without the word "image" on a word boundary, and the strip-images recovery must still run.
    (matches!(failure.status, 400 | 422) && (body_mentions_image(&failure.body) || image_input_error(&failure.body)))
        || (failure.status == 200 && image_input_error(&failure.body))
}
