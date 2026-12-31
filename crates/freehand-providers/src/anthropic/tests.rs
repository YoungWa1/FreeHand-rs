//! Unit tests for the Anthropic Messages builder and stream assembler.

use super::*;

/// `Path(raw).expanduser()` for the two forms that name the person's home (`~` and `~/…`).
///
/// Same rule as the workbench's `expand_user`: a leading `~` is the *person's* home, not `$FREEHAND_HOME`; a
/// `~otheruser` form is left as it is (upstream resolves it through the platform user database, which has no portable
/// Rust equivalent — and the path then simply fails the `is_file` test with the raw path in the message).
fn expand_user(raw: &str) -> String {
    if raw == "~" {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
        if let Some(home) = home {
            return home.to_string_lossy().into_owned();
        }
    }
    if raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
        if let Some(home) = home {
            let rest = raw.strip_prefix('~').unwrap_or(raw).trim_start_matches(['/', '\\']);
            return Path::new(&home).join(rest).to_string_lossy().into_owned();
        }
    }
    raw.to_string()
}

/// R-12: the provider-side `image_mime` is the same sniff as `freehand-core::tokens` and the workbench copy.
#[test]
fn image_mime_sniffs_the_four_supported_formats() {
    assert_eq!(image_mime(b"\x89PNG\r\n\x1a\nxxxx"), "image/png");
    assert_eq!(image_mime(b"\xff\xd8\xff\xe0"), "image/jpeg");
    assert_eq!(image_mime(b"GIF87a...."), "image/gif");
    assert_eq!(image_mime(b"GIF89a...."), "image/gif");
    assert_eq!(image_mime(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
    // Not a supported image: an HTML page, a short GIF prefix, a RIFF of another kind, empty bytes.
    assert_eq!(image_mime(b"<!DOCTYPE html>"), "");
    assert_eq!(image_mime(b"GIF88a"), "");
    assert_eq!(image_mime(b"RIFF\0\0\0\0WAVE"), "");
    assert_eq!(image_mime(b""), "");
}

#[test]
fn valid_image_source_is_the_upstream_schema_check() {
    for good in [
        json!({"type": "url", "url": "https://example.com/a.png"}),
        json!({"type": "base64", "media_type": "image/png", "data": "AAAA"}),
        json!({"type": "base64", "media_type": "image/jpeg", "data": "AAAA"}),
        json!({"type": "base64", "media_type": "image/gif", "data": "AAAA"}),
        json!({"type": "base64", "media_type": "image/webp", "data": "AAAA"}),
    ] {
        assert!(valid_image_source(&good), "{good}");
    }
    for bad in [
        json!(null),
        json!("url"),
        json!({"type": "url"}),
        json!({"type": "url", "url": ""}),
        json!({"type": "url", "url": 3}),
        json!({"type": "base64", "media_type": "text/plain", "data": "AAAA"}),
        json!({"type": "base64", "media_type": "image/png", "data": ""}),
        json!({"type": "base64", "media_type": "image/png"}),
        json!({"type": "file", "url": "https://example.com/a.png"}),
    ] {
        assert!(!valid_image_source(&bad), "{bad}");
    }
}

#[test]
fn base64_matches_pythons_b64encode() {
    // Printed by CPython's `base64.b64encode(...).decode("ascii")` for these payloads.
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
    assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
    assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64_encode(b"\x89PNG\r\n\x1a\n\x00\x01\x02\xff"), "iVBORw0KGgoAAQL/");
}

#[test]
fn expand_user_only_touches_the_home_forms() {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|value| value.to_string_lossy().into_owned());
    if let Some(home) = home {
        let expected = std::path::Path::new(&home)
            .join("x/y.png")
            .to_string_lossy()
            .into_owned();
        assert_eq!(expand_user("~/x/y.png"), expected);
        assert_eq!(expand_user("~"), home);
    }
    // A `~user` form and a mid-path `~` are left as they are (documented deviation for the user database).
    assert_eq!(expand_user("~other/x"), "~other/x");
    assert_eq!(expand_user("a/~/b"), "a/~/b");
}
#[test]
fn consecutive_tool_result_messages_are_joined() {
    let messages = vec![
        json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "a", "content": "1"}]}),
        json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "b", "content": "2"}]}),
        json!({"role": "assistant", "content": [{"type": "text", "text": "x"}]}),
        json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "c", "content": "3"}]}),
    ];
    let joined = joined_results(messages);
    assert_eq!(joined.len(), 3, "the two consecutive result messages became one");
    assert_eq!(joined[0]["content"].as_array().unwrap().len(), 2);
    assert_eq!(joined[2]["content"].as_array().unwrap().len(), 1);
}
