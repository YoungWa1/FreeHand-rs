//! Python's JSON spelling and the transcript-size/token estimates, ported one-to-one from `agent.py`.
//!
//! `json.dumps` is not one format in the Python runtime: `ensure_ascii=False` is used for `text_size`,
//! `ensure_ascii=True` for audit blobs and the `Received:` echo of `invalid_arguments`, and `sort_keys=True` for the
//! `("o", …)` tokens `viewed_images` compares. Mixing them changes byte counts, so each spelling has its own function
//! here and callers must pick deliberately.

use std::collections::HashSet;

use base64::Engine;
use serde_json::{json, Map, Value};

/// A rough per-image figure for the display's estimate (not billed, not sent).
pub const IMAGE_TOKENS_EST: i64 = 1500;

/// Image part types of Responses, Messages and Chat Completions.
pub const IMAGE_TYPES: [&str; 3] = ["input_image", "image", "image_url"];

/// Text a model may add beside the images it views ("[screenshot of ...]").
pub const VIEW_LABEL_CHARS: usize = 400;

/// `json.dumps(value)`: `", "` / `": "` separators, non-ASCII escaped as `\uXXXX`.
pub fn py_json_dumps_ascii(value: &Value) -> String {
    // One implementation (`jsonpy`): this used to be a second, parallel copy of the same Python spelling rules.
    crate::jsonpy::dumps_ascii(value)
}

/// `json.dumps(value, ensure_ascii=False)`: the same separators, non-ASCII kept as UTF-8.
pub fn py_json_dumps(value: &Value) -> String {
    crate::jsonpy::dumps(value)
}

/// `json.dumps(value, sort_keys=True, ensure_ascii=False)`.
pub fn py_json_dumps_sorted(value: &Value) -> String {
    crate::jsonpy::dumps_sorted(value, true, false)
}

/// Python's `repr(float)`: shortest round-trip digits, scientific notation below 1e-4 and at or above 1e16, and
/// an exponent of at least two digits with a sign.
///
/// The implementation lives in [`crate::jsonpy::py_float_repr`]: this was a second copy of the same CPython
/// spelling (`{:?}` where the other used `{:e}`), and two copies of a float format are two chances to disagree.
pub fn py_repr_f64(x: f64) -> String {
    crate::jsonpy::py_float_repr(x)
}

/// `(JSON characters without image data, number of images)` of transcript items.
///
/// An image is hundreds of KB of base64 but only a thousand or two tokens, so a size-scaled estimate has to leave the
/// data out while still counting the image.
pub fn text_size(value: &Value) -> (usize, usize) {
    let mut images = 0;
    let stripped = strip_images(value, &mut images);
    (py_json_dumps(&stripped).chars().count(), images)
}

fn strip_images(value: &Value, images: &mut usize) -> Value {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(kind)) = map.get("type") {
                if IMAGE_TYPES.contains(&kind.as_str()) {
                    *images += 1;
                    let mut out = Map::new();
                    out.insert("type".to_string(), Value::String(kind.clone()));
                    return Value::Object(out);
                }
            }
            Value::Object(map.iter().map(|(k, v)| (k.clone(), strip_images(v, images))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| strip_images(v, images)).collect()),
        other => other.clone(),
    }
}

/// The context after an edit, from the context before it (`t0` tokens): text scaled by size, images counted.
///
/// Returns `(estimate, images before, images after)`; the estimate is `None` when either side gives no basis for a
/// ratio. Python's `round()` is ties-to-even, hence [`f64::round_ties_even`].
pub fn estimate_tokens(t0: i64, before: &Value, after: &Value) -> (Option<i64>, i64, i64) {
    let (b, bi) = text_size(before);
    let (a, ai) = text_size(after);
    if t0 == 0 || b == 0 {
        return (None, bi as i64, ai as i64);
    }
    let text = (t0 - bi as i64 * IMAGE_TOKENS_EST).max(0);
    let estimate = (text * a as i64) as f64 / b as f64 + ai as f64 * IMAGE_TOKENS_EST as f64;
    (Some(estimate.round_ties_even() as i64), bi as i64, ai as i64)
}

/// Supported image MIME sniffed from the leading bytes, or `""` when the payload is not one.
pub fn image_mime(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if data.starts_with(b"\xff\xd8\xff") {
        return "image/jpeg";
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "image/webp";
    }
    ""
}

/// An `input_image` part for `data`, or `None` when it is not a png/jpeg/gif/webp image.
pub fn image_part(data: &[u8]) -> Option<Value> {
    let mime = image_mime(data);
    if mime.is_empty() {
        return None;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(data);
    Some(json!({
        "type": "input_image",
        "image_url": format!("data:{mime};base64,{b64}"),
        "detail": "auto",
    }))
}

/// An image part's data (a data URL, base64, or a URL), whichever of the three formats it is in.
pub fn image_payload(part: &Value) -> String {
    if part.get("type").and_then(Value::as_str) == Some("image") {
        let source = part.get("source").unwrap_or(&Value::Null);
        return source
            .get("data")
            .and_then(py_truthy_str)
            .or_else(|| source.get("url").and_then(py_truthy_str))
            .unwrap_or_default();
    }
    match part.get("image_url") {
        Some(Value::Object(map)) => map.get("url").and_then(py_truthy_str).unwrap_or_default(),
        Some(other) => py_truthy_str(other).unwrap_or_default(),
        None => String::new(),
    }
}

/// Python `str(x)` for a value that is not falsy; `None` stands for the falsy side of `or`.
fn py_truthy_str(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(false) => None,
        Value::Bool(true) => Some("True".to_string()),
        Value::String(s) => (!s.is_empty()).then(|| s.clone()),
        Value::Number(_) => (crate::jsonnum::as_f64(value) != Some(0.0)).then(|| value.to_string()),
        Value::Array(items) => (!items.is_empty()).then(|| py_json_dumps(value)),
        Value::Object(map) => (!map.is_empty()).then(|| py_json_dumps(value)),
    }
}

/// `{"kb": size, "w": width, "h": height}` of a base64 image, with width and height only when the header gives them.
pub fn image_size(payload: &str) -> Value {
    let b64 = if payload.starts_with("data:") {
        payload.split_once("base64,").map_or(payload, |(_, rest)| rest)
    } else {
        payload
    };
    let mut out = Map::new();
    out.insert("kb".to_string(), json!(b64.chars().count() as i64 * 3 / 4 / 1024));

    let head_chars: String = b64.chars().take(87_384).collect();
    let Some(head) = py_b64decode(&head_chars) else {
        return Value::Object(out);
    };

    if head.len() >= 24 && head.starts_with(b"\x89PNG\r\n\x1a\n") {
        out.insert(
            "w".to_string(),
            json!(u32::from_be_bytes(head[16..20].try_into().unwrap())),
        );
        out.insert(
            "h".to_string(),
            json!(u32::from_be_bytes(head[20..24].try_into().unwrap())),
        );
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        // The signature is six bytes; the logical screen descriptor that follows it is four more. A truncated
        // file (or a model-written data URL) that stops inside those four must not slice out of bounds: the
        // answer is "no width or height known", exactly like a payload that does not decode at all.
        if head.len() >= 10 {
            out.insert(
                "w".to_string(),
                json!(u16::from_le_bytes(head[6..8].try_into().unwrap())),
            );
            out.insert(
                "h".to_string(),
                json!(u16::from_le_bytes(head[8..10].try_into().unwrap())),
            );
        }
    } else if head.starts_with(b"\xff\xd8\xff") {
        let mut i = 2;
        while i + 9 < head.len() && head[i] == 0xff {
            let marker = head[i + 1];
            let length = u16::from_be_bytes([head[i + 2], head[i + 3]]) as usize;
            if (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                let h = u16::from_be_bytes([head[i + 5], head[i + 6]]);
                let w = u16::from_be_bytes([head[i + 7], head[i + 8]]);
                out.insert("h".to_string(), json!(h));
                out.insert("w".to_string(), json!(w));
                break;
            }
            i += 2 + length;
        }
    }
    Value::Object(out)
}

/// Python `base64.b64decode`: characters outside the alphabet are dropped and decoding stops at padding.
fn py_b64decode(text: &str) -> Option<Vec<u8>> {
    let mut clean = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '+' || ch == '/' {
            clean.push(ch);
        } else if ch == '=' {
            break;
        }
    }
    if clean.len() % 4 == 1 {
        return None;
    }
    while !clean.len().is_multiple_of(4) {
        clean.push('=');
    }
    base64::engine::general_purpose::STANDARD.decode(clean).ok()
}

/// Replace every `input_image` part with a short text stand-in. Returns how many were removed.
pub const IMAGE_STRIPPED_TEXT: &str =
    "[harness] an attached image was removed because the API rejected it as invalid image data]";

/// Only `input_image` is handled here; the providers strip the Messages/Chat shapes themselves (original split).
pub fn strip_image_parts(items: &mut [Value]) -> usize {
    let mut removed = 0;
    for item in items.iter_mut() {
        let Some(map) = item.as_object_mut() else {
            continue;
        };
        let Some(Value::Array(content)) = map.get_mut("content") else {
            continue;
        };
        for part in content.iter_mut() {
            if part.get("type").and_then(Value::as_str) == Some("input_image") {
                removed += 1;
                *part = json!({"type": "input_text", "text": IMAGE_STRIPPED_TEXT});
            }
        }
    }
    removed
}

/// Remove every reasoning item in place. Returns how many were removed.
pub fn strip_reasoning_items(items: &mut Vec<Value>) -> usize {
    let before = items.len();
    items.retain(|item| item.get("type").and_then(Value::as_str) != Some("reasoning"));
    before - items.len()
}

/// A developer message carrying one text part.
pub fn dev_message(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "developer",
        "content": [{"type": "input_text", "text": text}],
    })
}

/// A user message carrying the given parts.
pub fn user_message(parts: Vec<Value>) -> Value {
    json!({"type": "message", "role": "user", "content": parts})
}

/// When an edit only puts images into the transcript, the new images' sizes; `None` when it changed anything else.
///
/// A string content and a list of one text block are the same text, so turning one into the other is not a change.
pub fn viewed_images(before: &Value, after: &Value) -> Option<Vec<Value>> {
    let mut a = Vec::new();
    let mut b = Vec::new();
    edit_tokens(before, &mut a);
    edit_tokens(after, &mut b);

    let had: HashSet<&str> = a.iter().filter(|t| t.0 == 'i').map(|t| t.1.as_str()).collect();
    let added: Vec<String> = b
        .iter()
        .filter(|t| t.0 == 'i' && !had.contains(t.1.as_str()))
        .map(|t| t.1.clone())
        .collect();
    if added.is_empty() {
        return None;
    }

    let a: Vec<&Token> = a.iter().filter(|t| t.0 != 'i').collect();
    let b: Vec<&Token> = b.iter().filter(|t| t.0 != 'i').collect();
    let mut i = 0;
    let mut label = 0;
    for token in &b {
        if i < a.len() && token == &a[i] {
            i += 1;
        } else if token.0 == 't' {
            label += token.1.chars().count();
        } else if token.0 != 'u' {
            return None;
        }
    }
    if i < a.len() || label > VIEW_LABEL_CHARS {
        return None;
    }
    Some(added.iter().map(|d| image_size(d)).collect())
}

type Token = (char, String);

const TEXT_TYPES: [&str; 3] = ["text", "input_text", "output_text"];

fn edit_tokens(value: &Value, out: &mut Vec<Token>) {
    match value {
        Value::String(s) => out.push(('t', s.clone())),
        Value::Array(items) => {
            for item in items {
                edit_tokens(item, out);
            }
        }
        Value::Object(map) => {
            let kind = map.get("type");
            let is_image = matches!(kind, Some(Value::String(s)) if IMAGE_TYPES.contains(&s.as_str()));
            let is_text = match kind {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => TEXT_TYPES.contains(&s.as_str()),
                _ => false,
            };
            if is_image {
                out.push(('i', image_payload(value)));
            } else if is_text && map.get("text").is_some_and(Value::is_string) && !map.contains_key("content") {
                out.push(('t', map["text"].as_str().unwrap_or_default().to_string()));
            } else {
                let mut own = Map::new();
                for (k, v) in map {
                    if k != "content" {
                        own.insert(k.clone(), v.clone());
                    }
                }
                let own = Value::Object(own);
                let is_user = own.get("role").and_then(Value::as_str) == Some("user")
                    && match own.get("type") {
                        None | Some(Value::Null) => true,
                        Some(Value::String(s)) => s == "message",
                        _ => false,
                    };
                out.push((if is_user { 'u' } else { 'o' }, py_json_dumps_sorted(&own)));
                if let Some(content) = map.get("content") {
                    edit_tokens(content, out);
                }
            }
        }
        Value::Null => {}
        // The original calls `json.dumps(value)` here, i.e. the default (ASCII) spelling, unlike the line above.
        other => out.push(('o', py_json_dumps_ascii(other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_json_spellings_differ_exactly_where_python_does() {
        let value = json!({"a": 1, "b": [true, null], "c": "中–→"});
        assert_eq!(py_json_dumps(&value), r#"{"a": 1, "b": [true, null], "c": "中–→"}"#);
        assert_eq!(
            py_json_dumps_ascii(&value),
            r#"{"a": 1, "b": [true, null], "c": "\u4e2d\u2013\u2192"}"#
        );
        assert_eq!(py_json_dumps_sorted(&json!({"b": 1, "a": 2})), r#"{"a": 2, "b": 1}"#);
    }

    #[test]
    fn float_repr_matches_python_thresholds() {
        assert_eq!(py_repr_f64(1e-7), "1e-07");
        assert_eq!(py_repr_f64(1.0000000000000001e-7), "1.0000000000000001e-07");
        assert_eq!(py_repr_f64(1e16), "1e+16");
        assert_eq!(py_repr_f64(100.0), "100.0");
        assert_eq!(py_repr_f64(0.001), "0.001");
        assert_eq!(py_repr_f64(-0.0), "-0.0");
        assert_eq!(py_repr_f64(12.5), "12.5");
    }

    #[test]
    fn image_sniffing_matches_the_four_types() {
        assert_eq!(image_mime(b"\x89PNG\r\n\x1a\n....."), "image/png");
        assert_eq!(image_mime(b"\xff\xd8\xff rest"), "image/jpeg");
        assert_eq!(image_mime(b"GIF89a"), "image/gif");
        assert_eq!(image_mime(b"RIFF\0\0\0\0WEBP"), "image/webp");
        assert_eq!(image_mime(b"<html>"), "");
    }
    #[test]
    fn a_truncated_gif_header_reports_no_size_instead_of_panicking() {
        // "R0lGODlh" is base64 of the six-byte signature alone: a real file can be cut exactly here, and a model
        // can write a data URL that stops here. Only `kb` is known; width and height are absent.
        assert_eq!(image_size("R0lGODlh"), json!({"kb": 0}));
        assert_eq!(
            image_size("data:image/gif;base64,R0lGODlh"),
            json!({"kb": 0}),
            "the data-URL prefix is stripped before the header is read"
        );
        // The logical screen descriptor is four more bytes; 7/8/9-byte prefixes are still short of it.
        for (cut, text) in [(7, "R0lGODlhEA=="), (8, "R0lGODlhEAA="), (9, "R0lGODlhEAAg")] {
            assert_eq!(image_size(text), json!({"kb": 0}), "cut at {cut}");
        }
        // Ten bytes are enough: 16x32, little endian.
        assert_eq!(image_size("R0lGODlhEAAgAA=="), json!({"kb": 0, "w": 16, "h": 32}));
    }
}
