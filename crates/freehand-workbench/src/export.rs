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
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(text) => text.clone(),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                integer.to_string()
            } else if let Some(unsigned) = number.as_u64() {
                unsigned.to_string()
            } else if let Some(float) = number.as_f64() {
                py_float_repr(float)
            } else {
                number.to_string()
            }
        }
        other => py_json_dumps(other),
    }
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

/// Python `str.strip()` with no argument: every Unicode White_Space character at either end.
pub fn py_strip(text: &str) -> String {
    text.trim_matches(is_py_space).to_string()
}

fn is_py_space(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'
            | '\u{000a}'
            | '\u{000b}'
            | '\u{000c}'
            | '\u{000d}'
            | '\u{001c}'
            | '\u{001d}'
            | '\u{001e}'
            | '\u{001f}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// Python `re`'s `\s` for a `str` pattern (the White_Space property minus the information separators).
fn is_re_space(ch: char) -> bool {
    is_py_space(ch) && !matches!(ch, '\u{001c}'..='\u{001f}')
}

/// Python `str.splitlines()` (the separators that change a line, without the terminator).
pub fn py_splitlines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(std::mem::take(&mut current));
        } else if is_py_line_break(ch) {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn is_py_line_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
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

// ---------------------------------------------------------------------------------------------------------------
// Reading a session: the journal, the calls and replies still in the transcript, and the images it kept.

/// `export._journal_lines`: the journal's raw bytes, one line per LF.
///
/// Only LF separates JSONL records; Unicode line separators can be part of the message being rewound. The Python
/// reader iterates the binary stream, which splits on `\n` alone, so `str::lines` (which also handles `\r`) is not
/// the same fold.
fn each_journal_line(dir: &Path, mut visit: impl FnMut(&[u8])) {
    let Ok(file) = std::fs::File::open(dir.join("log").join("journal.jsonl")) else {
        return;
    };
    let mut reader = std::io::BufReader::new(file);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => return,
            Ok(_) => visit(&raw),
        }
    }
}

/// `export.journal`: the journal's lines, bad ones skipped.
pub fn journal(dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    each_journal_line(dir, |raw| {
        if let Ok(value) = serde_json::from_slice::<Value>(raw) {
            out.push(value);
        }
    });
    out
}

fn is_byte_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn skip_bytes_space(raw: &[u8], at: &mut usize) {
    while *at < raw.len() && is_byte_space(raw[*at]) {
        *at += 1;
    }
}

fn take_literal(raw: &[u8], at: &mut usize, literal: &[u8]) -> bool {
    if raw.get(*at..).is_some_and(|rest| rest.starts_with(literal)) {
        *at += literal.len();
        true
    } else {
        false
    }
}

/// The quoted bytes after `"kind": "`, without the closing quote: `[^"\\]*`.
fn take_quoted_bytes<'a>(raw: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    if !take_literal(raw, at, b"\"") {
        return None;
    }
    let start = *at;
    while *at < raw.len() && raw[*at] != b'"' && raw[*at] != b'\\' {
        *at += 1;
    }
    if *at < raw.len() && raw[*at] == b'"' {
        Some(&raw[start..*at])
    } else {
        None
    }
}

/// Skip one `<scalar>` of `[^,}\s]+`.
fn take_scalar(raw: &[u8], at: &mut usize) -> bool {
    let start = *at;
    while *at < raw.len() && !matches!(raw[*at], b',' | b'}') && !is_byte_space(raw[*at]) {
        *at += 1;
    }
    *at > start
}

/// The kind captured by `_KIND_FIRST` or `_KIND_JOURNAL`, when the record starts with the documented prefix.
/// `None` means the line has to be parsed in full.
fn kind_prefix(raw: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0usize;
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b"{") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if take_literal(raw, &mut at, b"\"kind\"") {
        skip_bytes_space(raw, &mut at);
        if !take_literal(raw, &mut at, b":") {
            return None;
        }
        skip_bytes_space(raw, &mut at);
        return take_quoted_bytes(raw, &mut at).map(<[u8]>::to_vec);
    }
    if !take_literal(raw, &mut at, b"\"ts\"") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b":") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_scalar(raw, &mut at) {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b",") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if take_literal(raw, &mut at, b"\"turn\"") {
        skip_bytes_space(raw, &mut at);
        if !take_literal(raw, &mut at, b":") {
            return None;
        }
        skip_bytes_space(raw, &mut at);
        if !take_scalar(raw, &mut at) {
            return None;
        }
        skip_bytes_space(raw, &mut at);
        if !take_literal(raw, &mut at, b",") {
            return None;
        }
        skip_bytes_space(raw, &mut at);
    }
    if !take_literal(raw, &mut at, b"\"kind\"") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b":") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    take_quoted_bytes(raw, &mut at).map(<[u8]>::to_vec)
}

/// `export.asked_count`: how many messages the person sent as turns, without rebuilding the timeline.
///
/// Huge tool/reply records are skipped by their leading kind without parsing the JSON. A malformed line is skipped
/// exactly as `json.loads` fails on it; a rewind cuts the count back to `users`.
pub fn asked_count(dir: &Path) -> usize {
    let mut count = 0usize;
    each_journal_line(dir, |raw| {
        if let Some(kind) = kind_prefix(raw) {
            if kind != b"user" && kind != b"rewind" {
                return;
            }
        }
        let Ok(event) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        match event.get("kind").and_then(Value::as_str) {
            Some("user") => {
                if !py_truthy(event.get("context_only")) && !py_truthy(event.get("queued")) {
                    count += 1;
                }
            }
            Some("rewind") => {
                let n = int_or_zero(event.get("users")).max(0) as usize;
                if n < count {
                    count = n;
                }
            }
            _ => {}
        }
    });
    count
}

/// `export.journal`: a tool call's arguments, reconstructing the three shapes an old journal can hold.
pub fn tool_args(raw: &str, known: &Map<String, Value>) -> Map<String, Value> {
    let source = if raw.is_empty() { "{}" } else { raw };
    // `json.loads` succeeding on a non-dict ends the fallback: `[]` and `"123"` become `{}`, not `_truncated`.
    if let Ok(value) = serde_json::from_str::<Value>(source) {
        return match value {
            Value::Object(map) => map,
            _ => Map::new(),
        };
    }
    if let Some(Value::Object(map)) = known.get(raw) {
        return map.clone();
    }
    if let Some((key, body)) = partial_prefix(raw) {
        let chars: Vec<char> = body.chars().collect();
        for cut in 0..8 {
            let end = chars.len().saturating_sub(cut);
            let candidate: String = chars[..end].iter().collect();
            let quoted = format!("\"{candidate}\"");
            if let Ok(Value::String(value)) = serde_json::from_str::<Value>(&quoted) {
                let mut map = Map::new();
                map.insert(key.clone(), Value::String(value));
                map.insert("_partial".to_string(), Value::Bool(true));
                return map;
            }
        }
    }
    let mut map = Map::new();
    map.insert("_truncated".to_string(), Value::String(raw.to_string()));
    map
}

/// `re.match(r'\{"(\w+)": "', raw)` → the key and what follows the opening quote.
fn partial_prefix(raw: &str) -> Option<(String, String)> {
    let rest = raw.strip_prefix("{\"")?;
    let key_end = rest.find("\": \"")?;
    let key = &rest[..key_end];
    if key.is_empty() || !key.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return None;
    }
    Some((key.to_string(), rest[key_end + 4..].to_string()))
}

/// `export.user_text`: a message as the person wrote it, without the project context block.
pub fn user_text(text: &str) -> String {
    let text = if let Some(rest) = text.strip_prefix("<context>") {
        match rest.split_once("</context>") {
            Some((_, after)) => after,
            None => "",
        }
    } else {
        text
    };
    py_strip(text)
}

/// `export.journal`: tool calls and replies still in `transcript.json`, keyed the way the old journal cut them.
pub fn known_calls(dir: &Path) -> Map<String, Value> {
    let mut out = Map::new();
    let Ok(text) = std::fs::read_to_string(dir.join("transcript.json")) else {
        return out;
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return out;
    };
    let items = match &data {
        Value::Object(map) => map.get("items").cloned().unwrap_or(Value::Null),
        other => other.clone(),
    };
    let Value::Array(items) = items else {
        return out;
    };
    for item in items {
        let Value::Object(item) = item else {
            continue;
        };
        if item.get("role").and_then(Value::as_str) == Some("assistant") {
            if let Some(Value::Array(content)) = item.get("content") {
                let joined: String = content
                    .iter()
                    .filter_map(|part| part.as_object())
                    .map(|part| py_str_or(part.get("text"), ""))
                    .collect();
                if joined.chars().count() > OLD_TEXT_CUT {
                    let cut: String = joined.chars().take(OLD_TEXT_CUT).collect();
                    out.insert(format!("text:{cut}"), Value::String(joined.clone()));
                }
            }
        }
        if let Some(Value::String(raw)) = item.get("arguments") {
            if let Ok(Value::Object(args)) = serde_json::from_str::<Value>(raw) {
                let key = py_json_dumps(&Value::Object(args.clone()));
                let key: String = key.chars().take(3000).collect();
                out.insert(key, Value::Object(args));
            }
        }
    }
    out
}

/// One entry of the folded timeline (`export.timeline`), in the order the export renders them.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // a page timeline holds a few hundred of these; boxing would only add indirection
pub enum TimelineEntry {
    User {
        text: String,
        queued: bool,
        images: usize,
        ts: Value,
    },
    Shared {
        text: String,
    },
    Assistant {
        text: String,
        partial: bool,
        ts: Value,
    },
    Reasoning {
        text: String,
        ts: Value,
    },
    Tool {
        kind: String,
        args: Map<String, Value>,
        result: Option<Map<String, Value>>,
        stopped: bool,
    },
    Finish {
        summary: String,
        partial: bool,
        ts: Value,
    },
    Edit {
        you: bool,
        before: Value,
        after: Value,
        tokens_before: Value,
        tokens_after_est: Value,
        images_before: Value,
        images_after: Value,
        viewed: Option<Value>,
    },
    Compaction {
        failed: bool,
        tokens_before: Value,
        estimated_tokens_after: Value,
        error: Value,
        archive: Value,
        fallback: bool,
    },
    Interrupt {
        ts: Value,
    },
    Changes {
        files: Value,
        commit: Value,
        to: Value,
    },
    Refusal {
        details: Value,
    },
    TurnEnd {
        status: Value,
        summary: String,
        ts: Value,
    },
    Step {
        model: Value,
        input_tokens: Value,
        cached_tokens: Value,
        output_tokens: Value,
    },
}

/// `export.timeline`: the entries a rewind (Esc Esc) left behind. `Vec`, because a rewind truncates it.
pub fn timeline(dir: &Path) -> Vec<TimelineEntry> {
    timeline_with(dir, &journal(dir), 0)
}

/// `export.timeline(d, events, first)`: the timeline fold over a slice of journal records, with the person's
/// message numbering starting at *first*. Only old clipped entries read `transcript.json`, lazily.
pub fn timeline_with(dir: &Path, events: &[Value], first: usize) -> Vec<TimelineEntry> {
    let mut known: Option<Map<String, Value>> = None;
    let mut out: Vec<TimelineEntry> = Vec::new();
    let mut pending: Option<TimelineEntry> = None;
    for event in events {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
        // `export.timeline`: a tool call that never got a result is emitted before whatever ends the turn.
        if matches!(kind, "user" | "interrupt" | "assistant" | "rewind") && pending.is_some() {
            if let Some(mut entry) = pending.take() {
                if let TimelineEntry::Tool { stopped, .. } = &mut entry {
                    *stopped = kind == "interrupt";
                }
                out.push(entry);
            }
        }
        match kind {
            "user" => {
                let body = py_str_or(event.get("text"), "");
                if py_truthy(event.get("context_only")) {
                    out.push(TimelineEntry::Shared { text: body });
                } else {
                    out.push(TimelineEntry::User {
                        text: user_text(&body),
                        queued: py_truthy(event.get("queued")),
                        images: int_or_zero(event.get("images")).max(0) as usize,
                        ts: event.get("ts").cloned().unwrap_or(Value::Null),
                    });
                }
            }
            "assistant" => {
                let body = py_str_or(event.get("text"), "");
                let ts = event.get("ts").cloned().unwrap_or(Value::Null);
                let mut whole = None;
                if body.chars().count() == OLD_TEXT_CUT {
                    if known.is_none() {
                        known = Some(known_calls(dir));
                    }
                    whole = known
                        .as_ref()
                        .and_then(|calls| calls.get(&format!("text:{body}")))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                // `export.timeline`: an old reply cut at 4000 characters is replaced by the transcript's copy.
                out.push(match whole {
                    Some(whole) => TimelineEntry::Assistant {
                        text: whole,
                        partial: false,
                        ts,
                    },
                    None => TimelineEntry::Assistant {
                        text: body.clone(),
                        partial: body.chars().count() == OLD_TEXT_CUT,
                        ts,
                    },
                });
            }
            "tool_call" => {
                // `export.timeline`: a previous call is emitted before this one starts.
                if let Some(entry) = pending.take() {
                    out.push(entry);
                }
                let tool = py_str_required(event.get("tool"));
                let raw_args = py_str_or(event.get("args"), "");
                if raw_args.chars().count() == 3000 && known.is_none() {
                    known = Some(known_calls(dir));
                }
                let empty = Map::new();
                let args = tool_args(&raw_args, known.as_ref().unwrap_or(&empty));
                if tool == "finish" {
                    out.push(TimelineEntry::Finish {
                        summary: py_str_or(args.get("summary"), ""),
                        partial: py_truthy(args.get("_partial")),
                        ts: event.get("ts").cloned().unwrap_or(Value::Null),
                    });
                } else {
                    pending = Some(TimelineEntry::Tool {
                        kind: tool,
                        args,
                        result: None,
                        stopped: false,
                    });
                }
            }
            "tool_result" => {
                let tool = py_str_required(event.get("tool"));
                if let Some(TimelineEntry::Tool { kind, result, .. }) = pending.as_mut() {
                    if kind == &tool {
                        *result = event.as_object().cloned();
                        if let Some(entry) = pending.take() {
                            out.push(entry);
                        }
                    }
                }
            }
            "transcript_edit" => {
                let viewed = event.get("viewed").cloned().filter(|value| py_truthy(Some(value)));
                out.push(TimelineEntry::Edit {
                    you: event.get("when").and_then(Value::as_str) == Some("between turns"),
                    before: event.get("items_before").cloned().unwrap_or(Value::Null),
                    after: event.get("items_after").cloned().unwrap_or(Value::Null),
                    tokens_before: event.get("tokens_before").cloned().unwrap_or(Value::Null),
                    tokens_after_est: event.get("tokens_after_est").cloned().unwrap_or(Value::Null),
                    images_before: event.get("images_before").cloned().unwrap_or(Value::Null),
                    images_after: event.get("images_after").cloned().unwrap_or(Value::Null),
                    viewed,
                });
            }
            "compaction" | "compaction_failed" => out.push(TimelineEntry::Compaction {
                failed: kind == "compaction_failed",
                tokens_before: event.get("tokens_before").cloned().unwrap_or(Value::Null),
                estimated_tokens_after: event.get("estimated_tokens_after").cloned().unwrap_or(Value::Null),
                error: event.get("error").cloned().unwrap_or(Value::Null),
                archive: event.get("archive").cloned().unwrap_or(Value::Null),
                fallback: py_truthy(event.get("fallback")),
            }),
            "interrupt" => out.push(TimelineEntry::Interrupt {
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            }),
            "reasoning" => out.push(TimelineEntry::Reasoning {
                text: py_str_or(event.get("text"), ""),
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            }),
            "changes" => out.push(TimelineEntry::Changes {
                files: event
                    .get("files")
                    .cloned()
                    .filter(|value| py_truthy(Some(value)))
                    .unwrap_or_else(|| Value::Array(Vec::new())),
                commit: event.get("commit").cloned().unwrap_or(Value::Null),
                to: event.get("to").cloned().unwrap_or(Value::Null),
            }),
            "refusal" => out.push(TimelineEntry::Refusal {
                details: event.get("details").cloned().unwrap_or(Value::Null),
            }),
            "turn_end" => out.push(TimelineEntry::TurnEnd {
                status: event.get("status").cloned().unwrap_or(Value::Null),
                summary: py_str_or(event.get("summary"), ""),
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            }),
            "model_call" => out.push(TimelineEntry::Step {
                model: event.get("model").cloned().unwrap_or(Value::Null),
                input_tokens: event.get("input_tokens").cloned().unwrap_or(Value::Null),
                cached_tokens: event.get("cached_tokens").cloned().unwrap_or(Value::Null),
                output_tokens: event.get("output_tokens").cloned().unwrap_or(Value::Null),
            }),
            "rewind" => {
                // `export.timeline`: the entries before the n-th non-queued user start are taken back.
                let starts: Vec<usize> = out
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| matches!(entry, TimelineEntry::User { queued: false, .. }))
                    .map(|(index, _)| index)
                    .collect();
                let wanted = int_or_zero(event.get("users")).max(0) as usize;
                let n = wanted.saturating_sub(first);
                let cut = starts.get(n).copied().unwrap_or(out.len());
                out.truncate(cut);
            }
            _ => {}
        }
    }
    if let Some(entry) = pending {
        out.push(entry);
    }
    out
}

/// `export.timeline`: the command's full output from its file, without the `$ command` line.
pub fn bash_output(args: &Map<String, Value>, result: Option<&Map<String, Value>>) -> String {
    let path = result.map_or_else(String::new, |map| text(map.get("output")));
    let Some(body) = read_text_universal(Path::new(&path)) else {
        return String::new();
    };
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        let prefix = format!("$ {command}\n");
        if let Some(rest) = body.strip_prefix(&prefix) {
            return rest.to_string();
        }
    }
    // `export.bash_output`: no `$ ` prefix (an old log) still drops the first line, which held the command.
    body.split_once('\n').map_or(body.clone(), |(_, rest)| rest.to_string())
}

/// Python's `Path.read_text(encoding="utf-8", errors="replace")`: newline translation included (`\r\n` → `\n`).
fn read_text_universal(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// `export.stored_images`: the images kept with a session, in the order the person sent them.
pub fn stored_images(dir: &Path) -> Vec<PathBuf> {
    let folder = dir.join("images");
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
    paths.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    paths
}

// ---------------------------------------------------------------------------------------------------------------
// The notes the terminal interface writes, reproduced here because the export prints them.

/// `ui.NOT_VERBS`: what a compaction did, in tokens.
pub fn compaction_note(
    tokens_before: Option<&Value>,
    estimated_after: Option<&Value>,
    error: Option<&Value>,
) -> String {
    compaction_note_with(tokens_before, estimated_after, error, false)
}

/// [`compaction_note`] with 0.1.5's `fallback` flag: an opted-out compaction at the window's edge says why it ran.
pub fn compaction_note_with(
    tokens_before: Option<&Value>,
    estimated_after: Option<&Value>,
    error: Option<&Value>,
    fallback: bool,
) -> String {
    if py_truthy(error) {
        return format!(
            "Context compaction skipped: {}",
            py_str_value(error.unwrap_or(&Value::Null))
        );
    }
    let head = if fallback {
        "Context nearly full, compacted as a fallback"
    } else {
        "Context compacted"
    };
    format!(
        "{head}: {} → ~{} tokens; original transcript archived",
        thousands(int_or_zero(tokens_before)),
        thousands(int_or_zero(estimated_after))
    )
}

/// `ui.size_text`: a count in M/K, as the terminal prints it.
pub fn kfmt(value: f64) -> String {
    if value >= 1e6 {
        format!("{:.1}M", value / 1e6)
    } else if value >= 1e3 {
        format!("{:.1}K", value / 1e3)
    } else {
        format!("{}", value as i64)
    }
}

/// `ui.kfmt`: what a context edit did, in tokens or in items.
pub fn edit_note(
    tokens_before: Option<&Value>,
    tokens_after_est: Option<&Value>,
    before: Option<&Value>,
    after: Option<&Value>,
    images_before: Option<&Value>,
    images_after: Option<&Value>,
) -> String {
    let start = int_or_zero(tokens_before);
    let end = tokens_after_est.filter(|value| !value.is_null());
    let mut note = if start != 0 && end.is_some() {
        let end = py_float(end);
        let percent = 100.0 * (end - start as f64) / start as f64;
        format!("{} → ≈{} tokens ({percent:+.0}%)", kfmt(start as f64), kfmt(end))
    } else {
        format!("{} → {} items", py_str_required(before), py_str_required(after))
    };
    let images = int_or_zero(images_after) - int_or_zero(images_before);
    if images != 0 {
        note.push_str(&format!(
            " · {images:+} image{}",
            if images.unsigned_abs() != 1 { "s" } else { "" }
        ));
    }
    note
}

/// `ui.edit_note`: the images a model put into its context, as sizes or kilobytes.
pub fn viewed_note(viewed: &Value) -> String {
    let items: Vec<&Value> = viewed.as_array().map(|list| list.iter().collect()).unwrap_or_default();
    let mut sizes: Vec<String> = Vec::new();
    for item in &items {
        let width = int_or_zero(item.get("w"));
        if width != 0 {
            sizes.push(format!("{}×{}", width, int_or_zero(item.get("h"))));
        } else {
            sizes.push(format!("{} KB", int_or_zero(item.get("kb"))));
        }
    }
    let mut shown: Vec<String> = sizes.iter().take(3).cloned().collect();
    if sizes.len() > 3 {
        shown.push(format!("+{}", sizes.len() - 3));
    }
    format!(
        "{} image{} · {}",
        items.len(),
        if items.len() != 1 { "s" } else { "" },
        shown.join(", ")
    )
}

// ---------------------------------------------------------------------------------------------------------------
// The HTML document (`export.store_image`).

/// `export.store_image`: the stylesheet, byte for byte (a golden file in the tests).
pub const CSS: &str = r#"
:root { --bg:#ffffff; --fg:#1f2328; --dim:#6e7781; --card:#f6f8fa; --line:#d8dee4; --accent:#0e8a7e; --ok:#1a7f37;
  --err:#cf222e; --add:#dafbe1; --del:#ffebe9; --code:#eff1f3; --you:#eef6f5; }
@media (prefers-color-scheme: dark) { :root { --bg:#0d1117; --fg:#e6edf3; --dim:#8b949e; --card:#161b22; --line:#30363d;
  --accent:#4fd1c5; --ok:#4eba65; --err:#ff6b6b; --add:#12301d; --del:#3d1a20; --code:#1f242c; --you:#122624; } }
* { box-sizing:border-box; }
body { margin:0; background:var(--bg); color:var(--fg); font:15px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI",
  Helvetica,Arial,sans-serif; }
main { max-width:880px; margin:0 auto; padding:40px 20px 80px; }
header h1 { font-size:24px; line-height:1.3; margin:0 0 8px; }
.meta { color:var(--dim); font-size:13px; }
.stats { display:flex; flex-wrap:wrap; gap:8px; margin:16px 0 32px; }
.stat { background:var(--card); border:1px solid var(--line); border-radius:8px; padding:6px 12px; font-size:13px; }
.stat b { display:block; font-size:16px; }
.entry { margin:18px 0; }
.you { background:var(--you); border-left:3px solid var(--accent); border-radius:6px; padding:10px 14px;
  white-space:pre-wrap; overflow-wrap:anywhere; }
.label { font-size:12px; color:var(--dim); text-transform:uppercase; letter-spacing:.04em; margin-bottom:4px; }
.reply > :first-child { margin-top:0; } .reply > :last-child { margin-bottom:0; }
.reply pre, pre.out { background:var(--code); border-radius:6px; padding:10px 12px; overflow-x:auto; font-size:13px;
  line-height:1.45; }
code { font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace; font-size:.92em; }
.reply :not(pre) > code { background:var(--code); padding:1px 5px; border-radius:4px; }
.reply table { border-collapse:collapse; } .reply td, .reply th { border:1px solid var(--line); padding:4px 10px; }
details.tool { border:1px solid var(--line); border-radius:8px; background:var(--card); }
details.tool > summary { cursor:pointer; padding:8px 12px; list-style:none; display:flex; gap:8px; align-items:baseline;
  font-size:14px; }
details.tool > summary::-webkit-details-marker { display:none; }
details.tool[open] > summary { border-bottom:1px solid var(--line); }
.dot { color:var(--ok); } .bad .dot { color:var(--err); }
.name { font-weight:600; } .arg { font-family:ui-monospace,Menlo,monospace; font-size:13px; overflow:hidden;
  text-overflow:ellipsis; white-space:nowrap; flex:1; min-width:0; } .side { color:var(--dim); font-size:12px; white-space:nowrap; }
details.tool .body { padding:4px 12px 12px; }
pre.out { margin:8px 0 0; white-space:pre-wrap; overflow-wrap:anywhere; }
.diff { font-family:ui-monospace,Menlo,monospace; font-size:13px; line-height:1.45; overflow-x:auto; margin-top:8px; }
.diff div { white-space:pre; padding:0 8px; } .diff .a { background:var(--add); } .diff .d { background:var(--del); }
.diff .f { color:var(--dim); padding-top:6px; }
.note { color:var(--dim); font-size:13px; text-align:center; margin:22px 0; }
.note::before, .note::after { content:"—"; margin:0 8px; color:var(--line); }
.done { border-left:3px solid var(--ok); padding:2px 14px; }
img.att { max-width:100%; border-radius:6px; border:1px solid var(--line); margin-top:8px; display:block; }
footer { color:var(--dim); font-size:12px; margin-top:48px; text-align:center; }
"#;

/// `export.CSS`: an attached image as a `data:` URI, or `""` when it cannot be shown.
pub fn image_tag(path: &Path) -> String {
    let Ok(data) = std::fs::read(path) else {
        return String::new();
    };
    let mime = image_mime(&data);
    if mime.is_empty() || data.len() > MAX_IMAGE_BYTES {
        return String::new();
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!(
        "<img class=\"att\" alt=\"{}\" src=\"data:{mime};base64,{}\">",
        escape_html(&name),
        base64_encode(&data)
    )
}

/// `export._img`: one `<details>` tool row.
pub fn tool_row(class: &str, name: &str, arg: &str, side: &str, body: &str, open: bool) -> String {
    format!(
        "<details class=\"tool {class}\"{}><summary><span class=\"dot\">●</span>\
         <span class=\"name\">{}</span><span class=\"arg\">{}</span><span class=\"side\">{}</span></summary>\
         <div class=\"body\">{body}</div></details>",
        if open { " open" } else { "" },
        escape_html(name),
        escape_html(arg),
        escape_html(side)
    )
}

/// `export._tool`: a patch as coloured rows; a blank line keeps a space so the row has height.
pub fn diff_html(patch: &str) -> String {
    let mut rows = String::new();
    for line in py_splitlines(patch) {
        if line == "*** Begin Patch" || line == "*** End Patch" {
            continue;
        }
        let class = if line.starts_with("***") || line.starts_with("@@") {
            "f"
        } else if line.starts_with('+') {
            "a"
        } else if line.starts_with('-') {
            "d"
        } else {
            ""
        };
        let escaped = escape_html(&line);
        rows.push_str(&format!(
            "<div class=\"{class}\">{}</div>",
            if escaped.is_empty() { " " } else { &escaped }
        ));
    }
    format!("<div class=\"diff\">{rows}</div>")
}

// ---------------------------------------------------------------------------------------------------------------
// Session metadata: `session.info()` without the terminal interface.

struct SessionInfo {
    title: String,
    cwd: String,
    created: String,
    meta: Map<String, Value>,
}

fn read_json_object(path: &Path) -> Map<String, Value> {
    let Ok(body) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&body) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// `session.sync_catalog`: `session.json` plus the derived title.
fn session_info(dir: &Path) -> SessionInfo {
    let data = read_json_object(&dir.join("session.json"));
    let meta = read_json_object(&dir.join(".state").join("meta.json"));
    let title = match data.get("title").filter(|value| py_truthy(Some(value))) {
        Some(value) => py_str_value(value),
        None => first_user_text(dir),
    };
    SessionInfo {
        title,
        cwd: text(data.get("cwd")),
        created: text(data.get("created")),
        meta,
    }
}

/// `session.sync_catalog`: the person's first words, without the context block.
fn first_user_text(dir: &Path) -> String {
    let Ok(body) = std::fs::read_to_string(dir.join("transcript.json")) else {
        return String::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&body) else {
        return String::new();
    };
    let Some(Value::Array(items)) = data.get("items") else {
        return String::new();
    };
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let content = item.get("content").cloned().unwrap_or(Value::Null);
        let words = match &content {
            Value::String(words) => words.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|part| part.as_object())
                .map(|part| py_str_or(part.get("text"), ""))
                .collect(),
            _ => String::new(),
        };
        if py_strip(&words).is_empty() {
            return String::new();
        }
        let tail = words
            .rsplit_once("</context>")
            .map_or(words.as_str(), |(_, after)| after);
        let line = py_splitlines(&py_strip(tail)).first().cloned().unwrap_or_default();
        return clip_title(&line, 80);
    }
    String::new()
}

/// `session.first_user_text`: a first line too long to be a title, ended at a word with an ellipsis.
pub fn clip_title(line: &str, limit: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= limit {
        return line.to_string();
    }
    let cut: String = chars[..limit - 1].iter().collect();
    let cut_chars: Vec<char> = cut.chars().collect();
    let cut = match cut_chars.iter().rposition(|ch| *ch == ' ') {
        Some(index) if index > limit / 2 => cut_chars[..index].iter().collect::<String>(),
        _ => cut,
    };
    let trimmed = cut.trim_end_matches([' ', ',', ';', ':', '-']);
    format!("{trimmed}…")
}

/// `export.export_html`: a path as the person reads it, relative to the session's folder when it is inside it.
fn relative_to_cwd(path: &str, cwd: &str) -> String {
    let shown = py_path_str(path);
    let candidate = Path::new(&shown);
    if !candidate.is_absolute() {
        return path.to_string();
    }
    let base = if cwd.is_empty() {
        PathBuf::from("/")
    } else {
        PathBuf::from(py_path_str(cwd))
    };
    if !base.is_absolute() {
        return path.to_string();
    }
    match candidate.strip_prefix(&base) {
        Ok(rest) => py_path_str(&rest.to_string_lossy()),
        Err(_) => path.to_string(),
    }
}

/// `str(Path(s))`: Windows spells separators `\` and an empty string is `.`.
fn py_path_str(path: &str) -> String {
    let replaced = if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.to_string()
    };
    if replaced.is_empty() {
        ".".to_string()
    } else {
        replaced
    }
}

// ---------------------------------------------------------------------------------------------------------------
// `_md()`: a commonmark renderer producing the tags markdown-it produces for the shapes an export emits.

/// `export._md`: markdown to HTML with markdown-it's commonmark + table + strikethrough settings.
// Recursion caps (F52): model output can nest block quotes or link labels thousands deep; beyond these limits the
// nested content is emitted as plain text instead of overflowing the stack.
const MAX_BLOCK_DEPTH: usize = 128;
const MAX_INLINE_DEPTH: usize = 64;

std::thread_local! {
    static BLOCK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INLINE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct DepthGuard(&'static std::thread::LocalKey<std::cell::Cell<usize>>);

impl DepthGuard {
    fn enter(key: &'static std::thread::LocalKey<std::cell::Cell<usize>>, limit: usize) -> Option<Self> {
        let allowed = key.with(|cell| {
            let depth = cell.get();
            if depth >= limit {
                false
            } else {
                cell.set(depth + 1);
                true
            }
        });
        allowed.then_some(DepthGuard(key))
    }
}

impl Drop for DepthGuard {
    fn drop(&mut self) {
        self.0.with(|cell| cell.set(cell.get().saturating_sub(1)));
    }
}

pub fn markdown_to_html(text: &str) -> String {
    let lines = py_splitlines(text);
    let mut out = String::new();
    render_blocks(&lines, &mut out, false);
    out
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|ch| *ch == ' ').count()
}

fn strip_indent(line: &str, count: usize) -> String {
    line.chars().skip(count).collect()
}

fn render_blocks(lines: &[String], out: &mut String, tight: bool) {
    let Some(_depth) = DepthGuard::enter(&BLOCK_DEPTH, MAX_BLOCK_DEPTH) else {
        // Too deep: emit the remaining lines as plain escaped text.
        for line in lines {
            out.push_str(&escape_html(line));
            out.push(' ');
        }
        return;
    };
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) {
            index += 1;
            continue;
        }
        if let Some((html, next)) = fenced_code(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = indented_code(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((level, content)) = atx_heading(line) {
            out.push_str(&format!("<h{level}>{}</h{level}>\n", inline(&content)));
            index += 1;
            continue;
        }
        if is_hr(line) {
            out.push_str("<hr />\n");
            index += 1;
            continue;
        }
        if line.trim_start().starts_with('>') {
            let (html, next) = block_quote(lines, index);
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = table(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = list_block(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = setext_heading(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        let (html, next) = paragraph(lines, index, tight);
        out.push_str(&html);
        index = next;
    }
}

fn fenced_code(lines: &[String], start: usize) -> Option<(String, usize)> {
    let line = &lines[start];
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let marker = line[indent..].chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let run = line[indent..].chars().take_while(|ch| *ch == marker).count();
    if run < 3 {
        return None;
    }
    let info = line[indent + run..].trim().to_string();
    let mut body: Vec<String> = Vec::new();
    let mut index = start + 1;
    while index < lines.len() {
        let candidate = &lines[index];
        let candidate_indent = leading_spaces(candidate);
        let trimmed = strip_indent(candidate, candidate_indent);
        let closing = trimmed.chars().take_while(|ch| *ch == marker).count();
        if candidate_indent <= 3 && closing >= run && trimmed[closing..].trim().is_empty() {
            index += 1;
            break;
        }
        body.push(strip_indent(candidate, candidate_indent.min(indent)));
        index += 1;
    }
    let joined = body.join("\n");
    let joined = if body.is_empty() {
        String::new()
    } else {
        format!("{joined}\n")
    };
    let class = if info.is_empty() {
        String::new()
    } else {
        format!(" class=\"language-{}\"", escape_html(&info))
    };
    Some((
        format!("<pre><code{class}>{}</code></pre>\n", escape_html(&joined)),
        index,
    ))
}

fn indented_code(lines: &[String], start: usize) -> Option<(String, usize)> {
    if leading_spaces(&lines[start]) < 4 {
        return None;
    }
    let mut body: Vec<String> = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) {
            body.push(String::new());
            index += 1;
            continue;
        }
        if leading_spaces(line) < 4 {
            break;
        }
        body.push(strip_indent(line, 4));
        index += 1;
    }
    while body.last().is_some_and(|line| line.is_empty()) {
        body.pop();
    }
    let joined = format!("{}\n", body.join("\n"));
    Some((format!("<pre><code>{}</code></pre>\n", escape_html(&joined)), index))
}

fn atx_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut content = rest.trim().to_string();
    let stripped = content.trim_end_matches('#');
    if stripped.len() < content.len() && (stripped.is_empty() || stripped.ends_with(' ')) {
        content = stripped.trim_end().to_string();
    }
    Some((hashes, content))
}

fn is_hr(line: &str) -> bool {
    let trimmed: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
    if trimmed.len() < 3 {
        return false;
    }
    let marker = trimmed.chars().next().unwrap_or(' ');
    matches!(marker, '-' | '*' | '_') && trimmed.chars().all(|ch| ch == marker)
}

fn setext_heading(lines: &[String], start: usize) -> Option<(String, usize)> {
    let next = lines.get(start + 1)?;
    let marker: String = next.chars().filter(|ch| !ch.is_whitespace()).collect();
    let level = if !marker.is_empty() && marker.chars().all(|ch| ch == '=') {
        1
    } else if !marker.is_empty() && marker.chars().all(|ch| ch == '-') {
        2
    } else {
        return None;
    };
    Some((
        format!("<h{level}>{}</h{level}>\n", inline(lines[start].trim())),
        start + 2,
    ))
}

fn block_quote(lines: &[String], start: usize) -> (String, usize) {
    let mut inner: Vec<String> = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let line = &lines[index];
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('>') {
            inner.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            index += 1;
        } else if !is_blank(line) {
            inner.push(line.clone());
            index += 1;
        } else {
            break;
        }
    }
    let mut body = String::new();
    render_blocks(&inner, &mut body, false);
    (format!("<blockquote>\n{body}</blockquote>\n"), index)
}

fn split_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            if ch != '|' {
                current.push('\\');
            }
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current = String::new();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn table(lines: &[String], start: usize) -> Option<(String, usize)> {
    if !lines[start].contains('|') {
        return None;
    }
    let header = split_row(&lines[start]);
    let separator = split_row(lines.get(start + 1)?);
    if header.len() != separator.len() {
        return None;
    }
    let mut aligns: Vec<&str> = Vec::new();
    for cell in &separator {
        let cell = cell.trim();
        let left = cell.starts_with(':');
        let right = cell.ends_with(':');
        let body = cell.trim_matches(':');
        if body.is_empty() || !body.chars().all(|ch| ch == '-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => "center",
            (true, false) => "left",
            (false, true) => "right",
            (false, false) => "",
        });
    }
    let mut out = String::from("<table>\n<thead>\n");
    out.push_str(&table_row(&header, &aligns, "th"));
    out.push_str("</thead>\n");
    let mut index = start + 2;
    let mut body = String::new();
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) || !line.contains('|') {
            break;
        }
        body.push_str(&table_row(&split_row(line), &aligns, "td"));
        index += 1;
    }
    if !body.is_empty() {
        out.push_str("<tbody>\n");
        out.push_str(&body);
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>\n");
    Some((out, index))
}

fn table_row(cells: &[String], aligns: &[&str], tag: &str) -> String {
    let mut row = String::from("<tr>\n");
    for (index, cell) in cells.iter().enumerate() {
        let align = aligns.get(index).copied().unwrap_or("");
        let style = if align.is_empty() {
            String::new()
        } else {
            format!(" style=\"text-align:{align}\"")
        };
        row.push_str(&format!("<{tag}{style}>{}</{tag}>\n", inline(cell)));
    }
    row.push_str("</tr>\n");
    row
}

struct ListMarker {
    ordered: bool,
    start: u64,
    indent: usize,
    content_start: usize,
}

fn list_marker(line: &str) -> Option<ListMarker> {
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let chars: Vec<char> = rest.chars().collect();
    if chars.is_empty() {
        return None;
    }
    if matches!(chars[0], '-' | '+' | '*') {
        if chars.len() > 1 && chars[1] == ' ' {
            return Some(ListMarker {
                ordered: false,
                start: 1,
                indent,
                content_start: indent + 2,
            });
        }
        return None;
    }
    let digits = chars.iter().take_while(|ch| ch.is_ascii_digit()).count();
    if digits == 0 || digits > 9 || chars.len() < digits + 2 {
        return None;
    }
    let delimiter = chars[digits];
    if !matches!(delimiter, '.' | ')') || chars[digits + 1] != ' ' {
        return None;
    }
    let start: String = chars[..digits].iter().collect();
    Some(ListMarker {
        ordered: true,
        start: start.parse().unwrap_or(1),
        indent,
        content_start: indent + digits + 2,
    })
}

/// Whether a line starts a block that interrupts a tight list item.
fn starts_block(lines: &[String], index: usize) -> bool {
    let line = &lines[index];
    fenced_code(lines, index).is_some()
        || atx_heading(line).is_some()
        || is_hr(line)
        || list_marker(line).is_some()
        || line.trim_start().starts_with('>')
        || table(lines, index).is_some()
        || leading_spaces(line) >= 4
}

/// One list item's body: tightly packed items leave the paragraph unwrapped, as markdown-it does.
fn render_item(lines: &[String], tight: bool) -> String {
    if !tight {
        let mut body = String::new();
        render_blocks(lines, &mut body, false);
        return body;
    }
    let mut out = String::new();
    let mut index = 0;
    while index < lines.len() {
        if is_blank(&lines[index]) {
            index += 1;
            continue;
        }
        if starts_block(lines, index) {
            let mut body = String::new();
            render_blocks(&lines[index..], &mut body, false);
            out.push_str(&body);
            break;
        }
        let start = index;
        while index < lines.len() && !is_blank(&lines[index]) && !(index > start && starts_block(lines, index)) {
            index += 1;
        }
        let paragraph = render_inline_lines(&lines[start..index]);
        out.push_str(&paragraph);
        // A paragraph inside a tight item is followed by a line break only when another block follows it.
        let more = lines[index..].iter().any(|line| !is_blank(line));
        if more {
            out.push('\n');
        }
    }
    out
}

/// A paragraph's inline text, with hard and soft breaks (`export.py` never needs the `<p>` wrapper in a tight item).
fn render_inline_lines(lines: &[String]) -> String {
    let mut html = String::new();
    let count = lines.len();
    for (position, line) in lines.iter().enumerate() {
        let mut body = line.trim().to_string();
        let mut hard = false;
        if position + 1 < count {
            let trailing = line.len() - line.trim_end_matches(' ').len();
            if trailing >= 2 {
                hard = true;
                body = line.trim_end().to_string();
            } else if line.trim_end().ends_with('\\') {
                hard = true;
                body = line.trim_end().trim_end_matches('\\').to_string();
            }
        }
        html.push_str(&inline(&body));
        if position + 1 < count {
            if hard {
                html.push_str("<br />\n");
            } else {
                html.push('\n');
            }
        }
    }
    html
}

fn list_block(lines: &[String], start: usize) -> Option<(String, usize)> {
    let first = list_marker(&lines[start])?;
    let ordered = first.ordered;
    let mut items: Vec<(Vec<String>, bool)> = Vec::new();
    let mut index = start;
    let mut loose = false;
    while index < lines.len() {
        let Some(marker) = list_marker(&lines[index]) else {
            break;
        };
        if marker.ordered != ordered {
            break;
        }
        let content_start = marker.content_start;
        let mut item = vec![strip_indent(&lines[index], content_start)];
        index += 1;
        while index < lines.len() {
            let line = &lines[index];
            if is_blank(line) {
                // A blank line belongs to the list only when a further item or indented content follows it;
                // otherwise the list has ended and the blank line is the block separator.
                let mut look = index;
                while look < lines.len() && is_blank(&lines[look]) {
                    look += 1;
                }
                if look == lines.len() {
                    index = look;
                    break;
                }
                let same_level = list_marker(&lines[look])
                    .is_some_and(|next| next.indent == first.indent && next.ordered == ordered);
                if same_level {
                    loose = true;
                    index = look;
                    break;
                }
                if leading_spaces(&lines[look]) >= content_start {
                    // A blank line inside an item makes the list loose (`<li>\n<p>…</p>`).
                    loose = true;
                    item.push(String::new());
                    index += 1;
                    continue;
                }
                index = look;
                break;
            }
            let nested = list_marker(line);
            if nested.is_some_and(|next| next.indent == first.indent) {
                break;
            }
            if leading_spaces(line) < content_start {
                break;
            }
            item.push(strip_indent(line, leading_spaces(line).min(content_start)));
            index += 1;
        }
        while item.last().is_some_and(|line| line.is_empty()) {
            item.pop();
        }
        items.push((item, false));
    }
    let tag = if ordered { "ol" } else { "ul" };
    let mut out = String::new();
    if ordered && first.start != 1 {
        out.push_str(&format!("<ol start=\"{}\">\n", first.start));
    } else {
        out.push_str(&format!("<{tag}>\n"));
    }
    for (item, _) in &items {
        if loose {
            out.push_str("<li>\n");
            out.push_str(&render_item(item, false));
            out.push_str("</li>\n");
        } else {
            out.push_str(&format!("<li>{}</li>\n", render_item(item, true)));
        }
    }
    let close = if ordered { "ol" } else { tag };
    out.push_str(&format!("</{close}>\n"));
    Some((out, index))
}

fn paragraph(lines: &[String], start: usize, tight: bool) -> (String, usize) {
    let mut index = start;
    let mut collected: Vec<String> = Vec::new();
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) {
            break;
        }
        if index > start && starts_block(lines, index) {
            break;
        }
        collected.push(line.clone());
        index += 1;
    }
    let body = render_inline_lines(&collected);
    let html = if tight {
        format!("{body}\n")
    } else {
        format!("<p>{body}</p>\n")
    };
    (html, index)
}

fn inline(content: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    let mut out = String::new();
    inline_into(&chars, &mut out);
    out
}

fn inline_into(chars: &[char], out: &mut String) {
    let Some(_depth) = DepthGuard::enter(&INLINE_DEPTH, MAX_INLINE_DEPTH) else {
        for ch in chars {
            out.push_str(&escape_html(&ch.to_string()));
        }
        return;
    };
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '\\' if index + 1 < chars.len() && chars[index + 1].is_ascii_punctuation() => {
                push_escaped(chars[index + 1], out);
                index += 2;
            }
            '`' => {
                let run = chars[index..].iter().take_while(|c| **c == '`').count();
                if let Some(end) = find_run(chars, index + run, '`', run) {
                    let mut body: String = chars[index + run..end].iter().collect();
                    if body.starts_with(' ') && body.ends_with(' ') && !body.trim().is_empty() {
                        body = body[1..body.len() - 1].to_string();
                    }
                    out.push_str(&format!("<code>{}</code>", escape_html(&body)));
                    index = end + run;
                } else {
                    out.push('`');
                    index += run;
                }
            }
            '!' if chars.get(index + 1) == Some(&'[') => match image(chars, index) {
                Some((consumed, html)) => {
                    out.push_str(&html);
                    index += consumed;
                }
                None => {
                    out.push('!');
                    index += 1;
                }
            },
            '[' => match link(chars, index) {
                Some((consumed, html)) => {
                    out.push_str(&html);
                    index += consumed;
                }
                None => {
                    out.push('[');
                    index += 1;
                }
            },
            '<' => match autolink(chars, index) {
                Some((consumed, html)) => {
                    out.push_str(&html);
                    index += consumed;
                }
                None => {
                    out.push_str("&lt;");
                    index += 1;
                }
            },
            '&' => {
                let (entity, length) = entity(chars, index);
                out.push_str(&entity);
                index += length;
            }
            '*' | '_' => {
                let previous = index.checked_sub(1).and_then(|before| chars.get(before)).copied();
                let (consumed, html) = emphasis(chars, index, previous);
                out.push_str(&html);
                index += consumed;
            }
            '~' if chars.get(index + 1) == Some(&'~') => match find_del(chars, index + 2) {
                Some(end) => {
                    let mut inner = String::new();
                    inline_into(&chars[index + 2..end], &mut inner);
                    out.push_str(&format!("<s>{inner}</s>"));
                    index = end + 2;
                }
                None => {
                    out.push('~');
                    index += 1;
                }
            },
            '>' => {
                out.push_str("&gt;");
                index += 1;
            }
            '"' => {
                out.push_str("&quot;");
                index += 1;
            }
            '\n' => {
                out.push('\n');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
}

fn push_escaped(ch: char, out: &mut String) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        other => out.push(other),
    }
}

fn find_run(chars: &[char], from: usize, marker: char, run: usize) -> Option<usize> {
    let mut index = from;
    while index < chars.len() {
        if chars[index] == marker {
            let found = chars[index..].iter().take_while(|ch| **ch == marker).count();
            if found == run {
                return Some(index);
            }
            index += found;
        } else {
            index += 1;
        }
    }
    None
}

fn find_del(chars: &[char], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 1 < chars.len() {
        if chars[index] == '~' && chars[index + 1] == '~' {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn emphasis(chars: &[char], index: usize, previous: Option<char>) -> (usize, String) {
    let marker = chars[index];
    let run = chars[index..].iter().take_while(|ch| **ch == marker).count();
    let width = if run >= 2 { 2 } else { 1 };
    let after = chars.get(index + width).copied();
    // CommonMark's intraword rule: `_` cannot open emphasis when a word character stands before it.
    if marker == '_' && previous.is_some_and(|ch| ch.is_alphanumeric()) {
        return (1, marker.to_string());
    }
    if !after.is_some_and(|ch| !ch.is_whitespace()) {
        return (1, marker.to_string());
    }
    let mut scan = index + width;
    while scan + width <= chars.len() {
        if chars[scan] == marker {
            let closing = chars[scan..].iter().take_while(|ch| **ch == marker).count();
            if closing >= width && scan > index + width {
                let before = chars[scan - 1];
                let after_close = chars.get(scan + width).copied();
                let intraword = marker == '_' && after_close.is_some_and(|ch| ch.is_alphanumeric());
                if !before.is_whitespace() && !intraword {
                    let mut inner = String::new();
                    inline_into(&chars[index + width..scan], &mut inner);
                    let tag = if width == 2 { "strong" } else { "em" };
                    return (scan + width - index, format!("<{tag}>{inner}</{tag}>"));
                }
            }
            scan += closing.max(1);
        } else {
            scan += 1;
        }
    }
    (1, marker.to_string())
}

fn entity(chars: &[char], index: usize) -> (String, usize) {
    let mut end = index + 1;
    while end < chars.len() && end - index < 34 && (chars[end].is_ascii_alphanumeric() || chars[end] == '#') {
        end += 1;
    }
    if end < chars.len() && chars[end] == ';' && end > index + 1 {
        let body: String = chars[index + 1..end].iter().collect();
        let valid = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
            !hex.is_empty() && hex.chars().all(|ch| ch.is_ascii_hexdigit())
        } else if let Some(decimal) = body.strip_prefix('#') {
            !decimal.is_empty() && decimal.chars().all(|ch| ch.is_ascii_digit())
        } else {
            body.chars().all(|ch| ch.is_ascii_alphanumeric())
        };
        if valid {
            if let Some(decoded) = decode_entity(&body) {
                // markdown-it decodes the entity and escapes the character again, so `&amp;` stays `&amp;`.
                return (escape_html(&decoded), end + 1 - index);
            }
        }
    }
    // `&` alone, and an entity markdown-it does not know, stay text with the ampersand escaped.
    ("&amp;".to_string(), 1)
}

/// markdown-it decodes a known entity to its character (`&copy;` → `©`); `None` means it does not know the name.
fn decode_entity(body: &str) -> Option<String> {
    if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        return Some(char::from_u32(code).unwrap_or('\u{fffd}').to_string());
    }
    if let Some(decimal) = body.strip_prefix('#') {
        let code: u32 = decimal.parse().ok()?;
        return Some(char::from_u32(code).unwrap_or('\u{fffd}').to_string());
    }
    let decoded = match body {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00a0}",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "times" => "×",
        "divide" => "÷",
        "laquo" => "«",
        "raquo" => "»",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "bull" => "•",
        "middot" => "·",
        "deg" => "°",
        "plusmn" => "±",
        "micro" => "µ",
        "para" => "¶",
        "sect" => "§",
        "cent" => "¢",
        "pound" => "£",
        "yen" => "¥",
        "euro" => "€",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        "harr" => "↔",
        "permil" => "‰",
        "prime" => "′",
        "Prime" => "″",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "sup2" => "²",
        "sup3" => "³",
        _ => return None,
    };
    Some(decoded.to_string())
}

fn autolink(chars: &[char], index: usize) -> Option<(usize, String)> {
    let end = chars[index + 1..].iter().position(|ch| *ch == '>')? + index + 1;
    let body: String = chars[index + 1..end].iter().collect();
    if body.contains(' ') || body.contains('<') {
        return None;
    }
    if let Some((scheme, _)) = body.split_once(':') {
        if scheme.len() >= 2
            && scheme.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'))
        {
            // The angle-bracket form is still a link. Run it through the same scheme allowlist as `[x](...)`, so
            // `<javascript:...>` cannot bypass the check that protects ordinary Markdown links.
            let url = safe_url(&body, false)?;
            return Some((
                end + 1 - index,
                format!("<a href=\"{}\">{}</a>", escape_html(&url), escape_html(&body)),
            ));
        }
    }
    if let Some((local, domain)) = body.split_once('@') {
        if !local.is_empty() && domain.contains('.') {
            return Some((
                end + 1 - index,
                format!("<a href=\"mailto:{}\">{}</a>", escape_html(&body), escape_html(&body)),
            ));
        }
    }
    None
}

fn label_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

struct Target {
    url: String,
    title: Option<String>,
    length: usize,
}

fn parse_target(chars: &[char], open: usize) -> Option<Target> {
    if chars.get(open) != Some(&'(') {
        return None;
    }
    let mut index = open + 1;
    while index < chars.len() && chars[index] == ' ' {
        index += 1;
    }
    let mut url = String::new();
    if chars.get(index) == Some(&'<') {
        index += 1;
        while index < chars.len() && chars[index] != '>' {
            url.push(chars[index]);
            index += 1;
        }
        index += 1;
    } else {
        let mut depth = 0;
        while index < chars.len() {
            let ch = chars[index];
            if ch == '\\' && index + 1 < chars.len() {
                url.push(chars[index + 1]);
                index += 2;
                continue;
            }
            if ch.is_whitespace() {
                break;
            }
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            url.push(ch);
            index += 1;
        }
    }
    while index < chars.len() && chars[index] == ' ' {
        index += 1;
    }
    let mut title = None;
    if matches!(chars.get(index), Some('"') | Some('\'') | Some('(')) {
        let quote = chars[index];
        let close = if quote == '(' { ')' } else { quote };
        let start = index + 1;
        index = start;
        while index < chars.len() && chars[index] != close {
            index += 1;
        }
        title = Some(chars[start..index].iter().collect());
        index += 1;
    }
    while index < chars.len() && chars[index] == ' ' {
        index += 1;
    }
    if chars.get(index) != Some(&')') {
        return None;
    }
    Some(Target {
        url,
        title,
        length: index + 1 - open,
    })
}

/// A URL the exported page may point at: `http`, `https`, `mailto`, `file`, or a relative reference.
///
/// The exported document is opened from `file://` and its text comes from the model and the person, so
/// `javascript:` and `data:text/html` must not become clickable. `data:image/…` is kept for images only. This is a
/// deliberate difference from `export.py`, which escapes the text but not the scheme.
fn safe_url(url: &str, image: bool) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("//") || trimmed.contains('\\') {
        // Protocol-relative and backslash forms inherit `file://` and reach a UNC share (X E4).
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Some(trimmed.to_string());
    }
    if lower.starts_with("file:") {
        // Local file references only: `file:/x` and `file:///C:/x`, never `file://host/share` or the UNC-shaped
        // `file:////host/share`. Backslashes were rejected above.
        let rest = &trimmed["file:".len()..];
        let slashes = rest.chars().take_while(|ch| *ch == '/').count();
        if slashes == 2 || slashes >= 4 {
            return None;
        }
        return Some(trimmed.to_string());
    }
    if image && lower.starts_with("data:image/") {
        return Some(trimmed.to_string());
    }
    // A relative reference has no scheme before its first `/`, `?` or `#`: `#x`, `/docs`, `./a`, `a/b`.
    let head = lower.split(['/', '?', '#']).next().unwrap_or("");
    if head.contains(':') {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn link(chars: &[char], open: usize) -> Option<(usize, String)> {
    let close = label_end(chars, open)?;
    let target = parse_target(chars, close + 1)?;
    let mut inner = String::new();
    inline_into(&chars[open + 1..close], &mut inner);
    let title = target
        .title
        .as_ref()
        .map(|title| format!(" title=\"{}\"", escape_html(title)))
        .unwrap_or_default();
    let consumed = close + 1 + target.length - open;
    let html = match safe_url(&target.url, false) {
        Some(url) => format!("<a href=\"{}\"{title}>{inner}</a>", escape_html(&url)),
        // An unsafe target keeps its words and loses the link: the text is still what the person wrote.
        None => inner,
    };
    Some((consumed, html))
}

fn image(chars: &[char], open: usize) -> Option<(usize, String)> {
    let close = label_end(chars, open + 1)?;
    let target = parse_target(chars, close + 1)?;
    let alt: String = chars[open + 2..close].iter().collect();
    let title = target
        .title
        .as_ref()
        .map(|title| format!(" title=\"{}\"", escape_html(title)))
        .unwrap_or_default();
    let consumed = close + 1 + target.length - open;
    let html = match safe_url(&target.url, true) {
        Some(url) => format!(
            "<img src=\"{}\" alt=\"{}\"{title} />",
            escape_html(&url),
            escape_html(&alt)
        ),
        // A rejected image keeps its alt text, so nothing is silently swallowed.
        None => escape_html(&alt),
    };
    Some((consumed, html))
}

// ---------------------------------------------------------------------------------------------------------------
// The document (`export_html`).

/// `export.export_html`: the session as one HTML document.
pub fn export_html(dir: &Path) -> String {
    export_html_at(dir, LocalTime::now())
}

/// [`export_html`] with the footer's clock pinned, so a fixture can compare bytes.
pub fn export_html_at(dir: &Path, now: LocalTime) -> String {
    let info = session_info(dir);
    let config = read_json_object(&dir.join("config.json"));
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = if info.title.is_empty() {
        dir_name.clone()
    } else {
        info.title.clone()
    };
    let mut images = stored_images(dir).into_iter();

    let mut out: Vec<String> = Vec::new();
    for entry in timeline(dir) {
        match entry {
            TimelineEntry::User {
                text,
                queued,
                images: count,
                ..
            } => {
                let mut pictures = String::new();
                for _ in 0..count {
                    let Some(path) = images.next() else { break };
                    pictures.push_str(&image_tag(&path));
                }
                let label = if queued {
                    "You · sent while the model worked"
                } else {
                    "You"
                };
                out.push(format!(
                    "<div class=\"entry\"><div class=\"label\">{label}</div>\
                     <div class=\"you\">{}</div>{pictures}</div>",
                    escape_html(&text)
                ));
            }
            TimelineEntry::Shared { text } => out.push(format!(
                "<div class=\"entry\"><div class=\"label\">You · shared output</div><pre class=\"out\">{}</pre></div>",
                escape_html(&text)
            )),
            TimelineEntry::Assistant { text, .. } => {
                out.push(format!("<div class=\"entry reply\">{}</div>", markdown_to_html(&text)));
            }
            TimelineEntry::Tool { kind, args, result, .. } => match kind.as_str() {
                "bash" => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    bash_entry(&args, result.as_ref())
                )),
                "apply_patch" => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    patch_entry(&args, result.as_ref(), &info)
                )),
                "view_image" => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    view_entry(&args, result.as_ref(), &info)
                )),
                // Any other tool has no row in the page, exactly as upstream renders nothing for it.
                _ => {}
            },
            TimelineEntry::Finish { summary, partial, .. } => {
                let cut = if partial {
                    "<p class=\"note\">… the rest of this reply was not kept in the log</p>"
                } else {
                    ""
                };
                out.push(format!(
                    "<div class=\"entry done reply\">{}{cut}</div>",
                    markdown_to_html(&summary)
                ));
            }
            TimelineEntry::Edit {
                you,
                viewed,
                tokens_before,
                tokens_after_est,
                before,
                after,
                images_before,
                images_after,
            } => match viewed {
                Some(viewed) => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    tool_row("", "View", &viewed_note(&viewed), "", "", false)
                )),
                None => {
                    let who = if you {
                        "You edited the context"
                    } else {
                        "The model edited its context"
                    };
                    let note = edit_note(
                        Some(&tokens_before),
                        Some(&tokens_after_est),
                        Some(&before),
                        Some(&after),
                        Some(&images_before),
                        Some(&images_after),
                    );
                    out.push(format!("<div class=\"note\">✂ {who}: {}</div>", escape_html(&note)));
                }
            },
            TimelineEntry::Compaction {
                tokens_before,
                estimated_tokens_after,
                error,
                fallback,
                ..
            } => {
                let note = compaction_note_with(
                    Some(&tokens_before),
                    Some(&estimated_tokens_after),
                    Some(&error),
                    fallback,
                );
                out.push(format!("<div class=\"note\">{}</div>", escape_html(&note)));
            }
            TimelineEntry::Interrupt { .. } => out.push("<div class=\"note\">Interrupted</div>".to_string()),
            TimelineEntry::Refusal { .. } => {
                out.push("<div class=\"note\">The model declined to continue</div>".to_string())
            }
            // `changes`, `step`, `turn_end` and `reasoning` have no row in the page (`docs/06 §5.5`).
            _ => {}
        }
    }

    let stats = stats_block(&info.meta);
    let started: String = info.created.replace('T', " ").chars().take(16).collect();
    let head = format!(
        "<header><h1>{}</h1><div class=\"meta\">{} · {} · {} · started {}</div></header>{}",
        escape_html(&title),
        escape_html(&config.get("model").map_or_else(String::new, |value| text(Some(value)))),
        escape_html(
            &config
                .get("reasoning_effort")
                .map_or_else(String::new, |value| text(Some(value)))
        ),
        escape_html(&info.cwd),
        escape_html(&started),
        stats
    );
    let footer = format!(
        "<footer>Exported from Freehand {VERSION} on {:04}-{:02}-{:02} {:02}:{:02} · session {}</footer>",
        now.year,
        now.month,
        now.day,
        now.hour,
        now.minute,
        escape_html(&dir_name)
    );
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{} · Freehand</title><style>{CSS}</style></head><body><main>{head}{}{footer}</main></body></html>\n",
        escape_html(&title),
        out.join("\n")
    )
}

fn stats_block(meta: &Map<String, Value>) -> String {
    let mut out = String::from("<div class=\"stats\">");
    if meta.is_empty() {
        // `export.export_html`: the wrapper is always written, even when no meta.json gave it any rows.
        out.push_str("</div>");
        return out;
    }
    let input = int_or_zero(meta.get("input_tokens"));
    let cached = if input != 0 {
        format!(
            "{:.0}%",
            100.0 * int_or_zero(meta.get("cached_tokens")) as f64 / input as f64
        )
    } else {
        "–".to_string()
    };
    let cost_known = meta.get("cost_known").is_none_or(|value| py_truthy(Some(value)));
    let cost = if cost_known {
        format!(
            "{}${:.2}",
            if meta.get("auth").and_then(Value::as_str) == Some("chatgpt") {
                "≈"
            } else {
                ""
            },
            py_float(meta.get("cost_usd"))
        )
    } else {
        "unknown".to_string()
    };
    let label = if meta.get("auth").and_then(Value::as_str) == Some("chatgpt") {
        "Cost at API prices"
    } else {
        "Cost"
    };
    let rows = [
        ("Model calls", py_str_or(meta.get("model_calls"), "0")),
        ("Tool calls", py_str_or(meta.get("tool_calls"), "0")),
        ("Input tokens", thousands(input)),
        ("Cached", cached),
        ("Output tokens", thousands(int_or_zero(meta.get("output_tokens")))),
        (label, cost),
        ("Context edits", py_str_or(meta.get("transcript_edits"), "0")),
    ];
    for (key, value) in rows {
        out.push_str(&format!(
            "<div class=\"stat\"><b>{}</b>{}</div>",
            escape_html(&value),
            escape_html(key)
        ));
    }
    out.push_str("</div>");
    out
}

fn bash_entry(args: &Map<String, Value>, result: Option<&Map<String, Value>>) -> String {
    let command = args
        .get("command")
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("_truncated"))
        .map_or_else(String::new, |value| text(Some(value)));
    let killed = result.is_some_and(|map| py_truthy(map.get("killed")));
    let ok = result
        .and_then(|map| map.get("exit_code"))
        .is_some_and(|value| int_or_zero(Some(value)) == 0)
        && !killed;
    let side = match result {
        None => "interrupted".to_string(),
        Some(map) => {
            let mut side = if killed {
                "killed (timeout)".to_string()
            } else {
                format!("exit {}", py_str_required(map.get("exit_code")))
            };
            // `export.export_html`: the duration is added only when the record has one (not when it is null).
            if let Some(duration) = map.get("duration_s").filter(|value| !value.is_null()) {
                side.push_str(&format!(" · {}s", py_str_value(duration)));
            }
            side
        }
    };
    let mut lines = py_splitlines(bash_output(args, result).trim_end_matches('\n'));
    if lines.len() > MAX_OUTPUT_LINES {
        let half = MAX_OUTPUT_LINES / 2;
        let hidden = lines.len() - MAX_OUTPUT_LINES;
        let mut kept: Vec<String> = lines[..half].to_vec();
        kept.push(format!("… {hidden} lines …"));
        kept.extend_from_slice(&lines[lines.len() - half..]);
        lines = kept;
    }
    let first = py_splitlines(&command).first().cloned().unwrap_or_default();
    let mut body = format!("<pre class=\"out\"><code>$ {}</code></pre>", escape_html(&command));
    if !lines.is_empty() {
        body.push_str(&format!("<pre class=\"out\">{}</pre>", escape_html(&lines.join("\n"))));
    }
    tool_row(if ok { "" } else { "bad" }, "Bash", &first, &side, &body, false)
}

fn patch_entry(args: &Map<String, Value>, result: Option<&Map<String, Value>>, info: &SessionInfo) -> String {
    let patch = args
        .get("patch")
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("_truncated"))
        .map_or_else(String::new, |value| text(Some(value)));
    let files: Vec<String> = match result
        .and_then(|map| map.get("files"))
        .filter(|value| py_truthy(Some(value)))
    {
        Some(Value::Array(items)) => items.iter().map(|item| text(Some(item))).collect(),
        _ => py_splitlines(&patch)
            .into_iter()
            .filter(|line| {
                line.starts_with("*** Update File:")
                    || line.starts_with("*** Add File:")
                    || line.starts_with("*** Delete File:")
            })
            .filter_map(|line| line.split_once(':').map(|(_, rest)| rest.trim().to_string()))
            .collect(),
    };
    let adds = py_splitlines(&patch)
        .iter()
        .filter(|line| line.starts_with('+'))
        .count();
    let dels = py_splitlines(&patch)
        .iter()
        .filter(|line| line.starts_with('-'))
        .count();
    let ok = result
        .and_then(|map| map.get("ok"))
        .is_none_or(|value| !matches!(value, Value::Bool(false)));
    let mut body = diff_html(&patch);
    if !ok {
        let error = result
            .and_then(|map| map.get("error"))
            .map_or_else(String::new, |value| text(Some(value)));
        body.push_str(&format!("<pre class=\"out\">{}</pre>", escape_html(&error)));
    }
    let arg = files
        .iter()
        .map(|file| relative_to_cwd(file, &info.cwd))
        .collect::<Vec<_>>()
        .join(", ");
    tool_row(
        if ok { "" } else { "bad" },
        "Edit",
        &arg,
        &format!("+{adds} −{dels}"),
        &body,
        false,
    )
}

fn view_entry(args: &Map<String, Value>, result: Option<&Map<String, Value>>, info: &SessionInfo) -> String {
    let path = result
        .and_then(|map| map.get("path"))
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("path").filter(|value| py_truthy(Some(value))))
        .map_or_else(String::new, |value| text(Some(value)));
    let shown = py_path_str(&path);
    let ok = result
        .and_then(|map| map.get("ok"))
        .is_none_or(|value| !matches!(value, Value::Bool(false)));
    let body = if ok {
        image_tag(Path::new(&shown))
    } else {
        String::new()
    };
    tool_row(
        if ok { "" } else { "bad" },
        "View",
        &relative_to_cwd(&shown, &info.cwd),
        "",
        &body,
        false,
    )
}

// ---------------------------------------------------------------------------------------------------------------
// The Markdown document (`session.all_sessions`).

/// `session.all_sessions`: the whole session as Markdown, every journal event in the order it happened.
pub fn export_markdown(dir: &Path) -> String {
    export_markdown_with(dir, MD_MAX_OUTPUT_LINES)
}

/// [`export_markdown`] with the output-line budget the caller asks for.
pub fn export_markdown_with(dir: &Path, max_output_lines: usize) -> String {
    let info = session_info(dir);
    let config = read_json_object(&dir.join("config.json"));
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = if info.title.is_empty() {
        dir_name.clone()
    } else {
        info.title.clone()
    };
    let provider = config
        .get("provider")
        .filter(|value| py_truthy(Some(value)))
        .map_or_else(|| "openai-responses".to_string(), py_str_value);
    // `session.find`: `cfg.get('model')` has no default, so an absent model prints `None`.
    let model = py_str_or(config.get("model"), "None");
    let fence = "````";
    let known = known_calls(dir);
    let mut out: Vec<String> = vec![
        format!("# {title}"),
        String::new(),
        format!(
            "Freehand session `{}` · {} · {provider} {model} · started {}",
            dir_name, info.cwd, info.created
        ),
        String::new(),
    ];
    for event in journal(dir) {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
        match kind {
            "user" if !py_truthy(event.get("context_only")) => {
                let queued = if py_truthy(event.get("queued")) {
                    " (queued while the model worked)"
                } else {
                    ""
                };
                out.push(format!("## You{queued}"));
                out.push(String::new());
                out.push(user_text(&py_str_or(event.get("text"), "")));
                out.push(String::new());
            }
            "user" => {
                out.push("## You (shared)".to_string());
                out.push(String::new());
                out.push(format!("{fence}text"));
                out.push(py_str_or(event.get("text"), ""));
                out.push(fence.to_string());
                out.push(String::new());
            }
            "assistant" if py_truthy(event.get("text")) => {
                out.push("## Model".to_string());
                out.push(String::new());
                out.push(py_str_or(event.get("text"), ""));
                out.push(String::new());
            }
            "tool_call" => {
                let tool = py_str_required(event.get("tool"));
                let args = tool_args(&py_str_or(event.get("args"), ""), &known);
                match tool.as_str() {
                    "bash" => {
                        out.push(format!("{fence}console"));
                        out.push(format!("$ {}", text(args.get("command"))));
                    }
                    "apply_patch" => {
                        out.push(format!("{fence}diff"));
                        out.push(py_strip(&text(args.get("patch"))));
                        out.push(fence.to_string());
                        out.push(String::new());
                    }
                    "finish" => {
                        out.push(format!("**Finished:** {}", text(args.get("summary"))));
                        out.push(String::new());
                    }
                    _ => {
                        out.push(format!("`{tool}` {}", py_json_dumps(&Value::Object(args.clone()))));
                        out.push(String::new());
                    }
                }
            }
            "tool_result" if event.get("tool").and_then(Value::as_str) == Some("bash") => {
                let path = text(event.get("output"));
                let body = read_text_universal(Path::new(&path)).unwrap_or_default();
                // `session.fork`: the first line of the file holds the command; only the body is shown.
                let body = body
                    .split_once('\n')
                    .map_or(String::new(), |(_, rest)| rest.to_string());
                let mut lines = py_splitlines(body.trim_end_matches('\n'));
                if lines.len() > max_output_lines {
                    let half = max_output_lines / 2;
                    let hidden = lines.len() - max_output_lines;
                    let mut kept: Vec<String> = lines[..half].to_vec();
                    kept.push(format!("… {hidden} lines …"));
                    kept.extend_from_slice(&lines[lines.len() - half..]);
                    lines = kept;
                }
                let status = if py_truthy(event.get("killed")) {
                    "killed (timeout)".to_string()
                } else {
                    format!("exit {}", py_str_required(event.get("exit_code")))
                };
                out.extend(lines);
                out.push(format!("[{status}, {}s]", py_str_required(event.get("duration_s"))));
                out.push(fence.to_string());
                out.push(String::new());
            }
            "transcript_edit" if py_truthy(event.get("viewed")) => {
                let viewed = event.get("viewed").cloned().unwrap_or(Value::Null);
                out.push(format!("> ◉ The model viewed {}", viewed_note(&viewed)));
                out.push(String::new());
            }
            "transcript_edit" => {
                let who = if event.get("when").and_then(Value::as_str) == Some("between turns") {
                    "You edited"
                } else {
                    "The model edited"
                };
                let note = edit_note(
                    event.get("tokens_before"),
                    event.get("tokens_after_est"),
                    event.get("items_before"),
                    event.get("items_after"),
                    event.get("images_before"),
                    event.get("images_after"),
                );
                out.push(format!("> ↺ {who} the context: {note}"));
                out.push(String::new());
            }
            "interrupt" => {
                out.push("> ⏹ interrupted".to_string());
                out.push(String::new());
            }
            _ => {}
        }
    }
    if !info.meta.is_empty() {
        let input = int_or_zero(info.meta.get("input_tokens"));
        let cached = if input != 0 {
            100.0 * int_or_zero(info.meta.get("cached_tokens")) as f64 / input as f64
        } else {
            0.0
        };
        let cost_known = info.meta.get("cost_known").is_none_or(|value| py_truthy(Some(value)));
        let cost = if cost_known {
            format!("${:.2} at API prices", py_float(info.meta.get("cost_usd")))
        } else {
            "cost unknown".to_string()
        };
        out.push("---".to_string());
        out.push(String::new());
        out.push(format!(
            "{} model calls · {} tool calls · input {} tokens ({cached:.0}% cached) · output {} · {cost}",
            py_str_or(info.meta.get("model_calls"), "0"),
            py_str_or(info.meta.get("tool_calls"), "0"),
            thousands(input),
            thousands(int_or_zero(info.meta.get("output_tokens")))
        ));
        out.push(String::new());
    }
    out.join("\n")
}

// ---------------------------------------------------------------------------------------------------------------
// The file name (`server.Handler.get`).

/// `freehand-{title}.{md|html}`: the title cleaned of what a file name cannot hold, 80 characters at most.
pub fn filename(dir: &Path, format: &str) -> String {
    let extension = if format == "md" { "md" } else { "html" };
    let title = file_title(dir);
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let effective = if title.is_empty() { dir_name } else { title };
    format!("freehand-{effective}.{extension}")
}

/// `server.Handler.get`: the title as a file name can hold it. Empty when the session has no title.
fn file_title(dir: &Path) -> String {
    let raw = session_info(dir).title;
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (ch as u32) < 0x20 {
            continue;
        }
        cleaned.push(ch);
    }
    let mut spaced = String::with_capacity(cleaned.len());
    let mut in_run = false;
    for ch in cleaned.chars() {
        if is_re_space(ch) || ch == '.' {
            if !in_run {
                spaced.push('-');
                in_run = true;
            }
        } else {
            spaced.push(ch);
            in_run = false;
        }
    }
    spaced.trim_matches(['-', '_']).chars().take(80).collect()
}

/// `server.Handler.get`: the ASCII-only spelling for browsers that ignore `filename*`.
pub fn filename_ascii(dir: &Path, format: &str) -> String {
    let extension = if format == "md" { "md" } else { "html" };
    let title = file_title(dir);
    let plain: String = title
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect();
    let plain = plain.trim_matches(['-', '_']);
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let effective = if plain.is_empty() { dir_name } else { plain.to_string() };
    format!("freehand-{effective}.{extension}")
}

/// `server.Handler.get`: the UTF-8 percent-encoded name, and the whole `Content-Disposition` value.
pub fn content_disposition(dir: &Path, format: &str) -> String {
    let extension = if format == "md" { "md" } else { "html" };
    let title = file_title(dir);
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let effective = if title.is_empty() { dir_name } else { title };
    let wide = quote(&format!("freehand-{effective}.{extension}"));
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{wide}",
        filename_ascii(dir, format)
    )
}

/// `urllib.parse.quote(s, safe="")`: letters, digits and `_.-~` stay, everything else is `%XX` of its UTF-8 bytes.
pub fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// The entry point the HTTP handler calls.

/// The exported document (`format` is `"md"` or `"html"`) and the filename the runtime would offer.
pub fn render(session: &Path, format: &str) -> Result<(String, String), ExtrasError> {
    render_at(session, format, LocalTime::now())
}

/// [`render`] with the footer's clock pinned.
pub fn render_at(session: &Path, format: &str, now: LocalTime) -> Result<(String, String), ExtrasError> {
    // The HTTP handler finds the session before it exports (`server.Hub.folder`), so this is the one refusal the
    // export itself has to make: a folder that does not exist has no conversation to show.
    if !session.is_dir() {
        return Err(ExtrasError::NotFound(format!("no session at {}", session.display())));
    }
    let content = if format == "md" {
        export_markdown(session)
    } else {
        export_html_at(session, now)
    };
    Ok((content, filename(session, format)))
}
