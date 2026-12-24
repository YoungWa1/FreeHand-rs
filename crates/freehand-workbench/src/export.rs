//! Markdown and HTML export of a conversation, and the file name the runtime offers for it.
//!
//! Ported from `export.py` (the journal → timeline fold and the HTML document), `session.export_markdown`
//! (`export_markdown`) and `server.Handler.get` (the `Content-Disposition` name), which `G25` calls. The journal is
//! the source, not the transcript: what the model later removed from its own context still appears here.
//!
//! `_md()` is the one deliberate non-byte-equivalent piece (`docs/06-impl-extras.md` §1.9): Python renders with
//! `markdown-it-py` (commonmark + table + strikethrough, raw HTML off). A Rust Markdown dependency cannot match
//! markdown-it's tag-for-tag output, so this module carries a small commonmark renderer that reproduces the shapes
//! the export emits; the fixtures compare byte for byte.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use freehand_session::store::LocalTime;
use serde_json::{Map, Value};

use crate::ExtrasError;
pub use freehand_core::py::truthy_opt as py_truthy;

/// `__version__` in `freehand/__init__.py`; the footer prints it.
pub const VERSION: &str = freehand_core::PRODUCT_VERSION;

/// `export.MAX_OUTPUT_LINES`: lines of a bash result the HTML keeps, half at each end.
const MAX_OUTPUT_LINES: usize = 400;
/// `export.MAX_OUTPUT_LINES`: before 0.1 the journal kept this many characters of a reply.
const OLD_TEXT_CUT: usize = 4000;
/// `session.all_sessions`: lines of a bash result the Markdown export keeps.
const MD_MAX_OUTPUT_LINES: usize = 60;
/// `export.MAX_OUTPUT_LINES`: an attached image larger than this is left out.
const MAX_IMAGE_BYTES: usize = 8_000_000;

/// Python `str()` of a value that is present. `None` spells `"None"`, as CPython writes it.
pub fn py_str_value(value: &Value) -> String {
    freehand_core::py::py_str(value)
}

/// Python `str()` at a place upstream gave a default: absent means the default, present means `str(value)`.
pub fn py_str_or(value: Option<&Value>, default: &str) -> String {
    match value {
        None => default.to_string(),
        Some(value) => py_str_value(value),
    }
}

/// Python `str(value)` where `value` is the result of `.get(...)` with no default; absent is `"None"`.
pub fn py_str_required(value: Option<&Value>) -> String {
    py_str_or(value, "None")
}

/// `str(value)` for interpolation where `None` was already filtered out by `or`.
fn text(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::Null) => String::new(),
        Some(value) => py_str_value(value),
    }
}

/// Python's `repr(float)`: the shortest round-tripping form, with `.0` kept on integral values.
pub fn py_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    let mut text = format!("{value}");
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        text.push_str(".0");
    }
    text
}

/// Python `int(value or 0)`; a string that is not a number yields 0 rather than an error.
pub fn int_or_zero(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Bool(flag)) => i64::from(*flag),
        Some(Value::Number(number)) => {
            if let Some(integer) = number.as_i64() {
                integer
            } else {
                number.as_f64().map(|f| f.trunc() as i64).unwrap_or(0)
            }
        }
        Some(Value::String(text)) => text.trim().parse::<f64>().map(|f| f.trunc() as i64).unwrap_or(0),
        _ => 0,
    }
}

/// Python `float(value or 0)`.
pub fn py_float(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Bool(flag)) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::String(text)) => text.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Python `f"{n:,}"`.
pub fn thousands(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if negative {
        format!("-{out}")
    } else {
        out
    }
}

pub use freehand_core::py::{py_splitlines, py_strip};

/// Python `re`'s `\s` for a `str` pattern (the White_Space property minus the information separators).
fn is_re_space(ch: char) -> bool {
    freehand_core::py::is_py_space(ch) && !matches!(ch, '\u{001c}'..='\u{001f}')
}

/// `html.escape(s)` — the five characters CPython replaces.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}

/// Standard base64 with padding (Python's `base64.b64encode`).
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(first >> 2) as usize] as char);
        out.push(ALPHABET[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(third & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// `export.store_image`: keep an attached image in the session's `images/` folder and return its path.
///
/// The name is the next free four-digit number with the extension the *sniffed* type implies (`image_mime`), so an
/// image whose bytes are not one of the four types is still kept (as `.bin`) but never sent to a model.
pub fn store_image(session: &Path, data: &[u8]) -> std::io::Result<PathBuf> {
    let folder = session.join("images");
    std::fs::create_dir_all(&folder)?;
    let extension = match image_mime(data) {
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        _ => ".bin",
    };
    // `export.store_image`: the next number is one past the **highest stem in use**, and the file is created with
    // `"xb"` so a concurrent writer can never be overwritten. Counting entries (the old way) re-used a number as soon
    // as an earlier image was deleted, and two uploads that raced both took `count + 1` — the second silently
    // truncated the first.
    let mut number = highest_image_number(&folder)? + 1;
    for _ in 0..1000 {
        let path = folder.join(format!("{number:04}{extension}"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                use std::io::Write as _;
                file.write_all(data)?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not find a free image number",
    ))
}

/// The largest `NNNN` stem in `folder`, or `0` when there is none. A stem that is not all digits is not a number
/// this function wrote, so it does not shift the count (`max(int(p.stem) …)` would raise on it upstream).
fn highest_image_number(folder: &Path) -> std::io::Result<u32> {
    let mut highest = 0;
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let Some(stem) = entry
            .path()
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        if stem.is_empty() || !stem.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if let Ok(value) = stem.parse::<u32>() {
            highest = highest.max(value);
        }
    }
    Ok(highest)
}

/// `agent.UNPAIRED`: an `input_image` part for `data`, or `None` when it is not a png/jpeg/gif/webp image.
pub fn image_part(data: &[u8]) -> Option<Value> {
    let mime = image_mime(data);
    if mime.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "type": "input_image",
        "image_url": format!("data:{mime};base64,{}", base64_encode(data)),
        "detail": "auto",
    }))
}

/// `agent.image_part`: an image MIME type sniffed from the leading bytes, or `""`.
pub fn image_mime(data: &[u8]) -> &'static str {
    if data.len() >= 8 && data[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return "image/png";
    }
    if data.len() >= 3 && data[..3] == [0xff, 0xd8, 0xff] {
        return "image/jpeg";
    }
    if data.len() >= 6 && (data[..6] == *b"GIF87a" || data[..6] == *b"GIF89a") {
        return "image/gif";
    }
    if data.len() >= 12 && data[..4] == *b"RIFF" && data[8..12] == *b"WEBP" {
        return "image/webp";
    }
    ""
}

/// Python `json.dumps(value)`: `ensure_ascii`, `", "` and `": "` separators, insertion order kept.
pub fn py_json_dumps(value: &Value) -> String {
    let mut out = String::new();
    write_py_json(value, &mut out);
    out
}

fn write_py_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                out.push_str(&integer.to_string());
            } else if let Some(unsigned) = number.as_u64() {
                out.push_str(&unsigned.to_string());
            } else {
                out.push_str(&py_float_repr(number.as_f64().unwrap_or(0.0)));
            }
        }
        Value::String(text) => write_py_json_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_py_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_py_json_string(key, out);
                out.push_str(": ");
                write_py_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_py_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch if (ch as u32) < 0x7f => out.push(ch),
            ch => {
                let mut buffer = [0u16; 2];
                for unit in ch.encode_utf16(&mut buffer) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

mod markdown;
pub use markdown::markdown_to_html;
mod reading;
pub use reading::*;
mod html;
pub use html::*;
mod document;
pub use document::*;
mod entry;
pub use entry::*;
