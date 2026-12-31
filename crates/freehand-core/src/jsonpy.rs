//! Python-compatible JSON spellings.
//!
//! The Python runtime writes JSON three different ways and the difference is observable, so each one has its own
//! function here rather than a single flag:
//!
//! * `dumps` — `json.dumps(v, ensure_ascii=False)`: default separators `", "` and `": "`, non-ASCII kept as is.
//!   Used for transcripts and for the audit blob.
//! * `dumps_ascii` — `json.dumps(v)`: same separators, non-ASCII escaped as `\uXXXX`. Used where upstream hashes or
//!   compares a body, and in error previews.
//! * `dumps_sorted` — `json.dumps(v, sort_keys=True, ensure_ascii=…)`: the transcript-diff tokenisation.
//! * `dumps_indent` / `dumps_indent_ascii` — `json.dumps(v, indent=1, ensure_ascii=…)` plus the trailing newline
//!   upstream writes: every state file on disk (`transcript.json`, `meta.json`, `session.json`, …).
//!
//! `serde_json` alone cannot do this: its compact writer uses `,`/`:`, and `to_string_pretty` uses two spaces.
//!
//! Strings and numbers are re-spelled here rather than through `serde_json`'s `Formatter` because the two rules that
//! matter most — Python's `repr(float)` and Python's `\uXXXX` escaping — are orthogonal to serde's writer and much
//! easier to get right (and to test) as plain functions.

use std::fmt::Write as _;

use serde_json::Value;

/// `json.dumps(value, ensure_ascii=False)`.
pub fn dumps(value: &Value) -> String {
    dumps_sorted(value, false, false)
}

/// `json.dumps(value)` (the default `ensure_ascii=True`).
pub fn dumps_ascii(value: &Value) -> String {
    dumps_sorted(value, false, true)
}

/// The general form: `json.dumps(value, sort_keys=…, ensure_ascii=…)` with the default separators.
pub fn dumps_sorted(value: &Value, sort_keys: bool, ascii_only: bool) -> String {
    let mut out = String::new();
    write_value(&mut out, value, sort_keys, ascii_only);
    out
}

fn write_value<W: std::fmt::Write>(out: &mut W, value: &Value, sort_keys: bool, ascii_only: bool) {
    match value {
        Value::Null => {
            let _ = out.write_str("null");
        }
        Value::Bool(true) => {
            let _ = out.write_str("true");
        }
        Value::Bool(false) => {
            let _ = out.write_str("false");
        }
        Value::Number(number) => {
            let _ = out.write_str(&py_number(number));
        }
        Value::String(text) => write_string(out, text, ascii_only),
        Value::Array(items) => {
            let _ = out.write_char('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    let _ = out.write_str(", ");
                }
                write_value(out, item, sort_keys, ascii_only);
            }
            let _ = out.write_char(']');
        }
        Value::Object(map) => {
            let _ = out.write_char('{');
            if sort_keys {
                // Python compares `str` by code point; UTF-8 byte order is the same order, so `sort` on the `&str`
                // is exactly `sorted(d)`.
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for (i, key) in keys.into_iter().enumerate() {
                    if i > 0 {
                        let _ = out.write_str(", ");
                    }
                    write_string(out, key, ascii_only);
                    let _ = out.write_str(": ");
                    write_value(out, &map[key], sort_keys, ascii_only);
                }
            } else {
                // `preserve_order` keeps the insertion order Python's dicts have.
                for (i, (key, item)) in map.iter().enumerate() {
                    if i > 0 {
                        let _ = out.write_str(", ");
                    }
                    write_string(out, key, ascii_only);
                    let _ = out.write_str(": ");
                    write_value(out, item, sort_keys, ascii_only);
                }
            }
            let _ = out.write_char('}');
        }
    }
}

/// A JSON number spelled the way Python `json.dumps` spells it.
///
/// `arbitrary_precision` keeps the original literal inside `Number`, which is what we want for integers: Python
/// prints `int` verbatim (no exponent, no precision loss, arbitrarily many digits). Anything with a `.` or an `e` is
/// a `float` upstream, and Python prints those with `repr(float)` — so it is re-spelled here.
fn py_number(number: &serde_json::Number) -> String {
    let literal = number.to_string();
    let is_float_literal = literal.contains('.') || literal.contains('e') || literal.contains('E');
    if !is_float_literal {
        // `json.loads("-0")` is the int 0 upstream, so the sign is not preserved for integers.
        if literal == "-0" {
            return "0".to_string();
        }
        return literal;
    }
    match literal.parse::<f64>() {
        Ok(float) => py_float_repr(float),
        // Not representable as f64 (e.g. `1e400`): leave the literal alone rather than inventing a value.
        Err(_) => literal,
    }
}

/// `repr(float)` as CPython spells it (`PyOS_double_to_string` in `'r'` mode).
///
/// The shortest round-tripping digits come from Rust's `{:e}` (same shortest-repr algorithm as `Display`/`Debug`).
/// CPython then picks fixed vs. scientific notation from the decimal point position `decpt`:
/// scientific when `decpt <= -4 || decpt > 16`, fixed otherwise. The exponent is signed and zero-padded to two
/// digits, which is where `1e-07` and `1e+16` differ from serde's `1e-7`/`1e16`. Integral floats keep their `.0`
/// and `-0.0` keeps its sign.
pub fn py_float_repr(float: f64) -> String {
    if float.is_nan() {
        return "NaN".to_string();
    }
    if float.is_infinite() {
        return if float < 0.0 { "-Infinity" } else { "Infinity" }.to_string();
    }
    if float == 0.0 {
        return if float.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }

    let negative = float.is_sign_negative();
    // `{:e}` of a finite non-zero f64 is shortest and looks like `d.ddde±n` or `de±n`.
    let scientific = format!("{:e}", float.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("`{:e}` always contains an exponent");
    let exponent: i32 = exponent.parse().expect("`{:e}` exponent is an integer");
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let decpt = exponent + 1;

    let mut out = String::new();
    if negative {
        let _ = out.write_char('-');
    }

    if decpt <= -4 || decpt > 16 {
        let _ = out.write_str(&digits[..1]);
        if digits.len() > 1 {
            let _ = out.write_char('.');
            let _ = out.write_str(&digits[1..]);
        }
        let _ = out.write_char('e');
        let _ = out.write_char(if exponent < 0 { '-' } else { '+' });
        let magnitude = exponent.unsigned_abs();
        if magnitude < 10 {
            let _ = out.write_char('0');
        }
        let _ = out.write_str(&magnitude.to_string());
    } else if decpt <= 0 {
        let _ = out.write_str("0.");
        for _ in 0..(-decpt) {
            let _ = out.write_char('0');
        }
        let _ = out.write_str(&digits);
    } else {
        let decpt = decpt as usize;
        if decpt < digits.len() {
            let _ = out.write_str(&digits[..decpt]);
            let _ = out.write_char('.');
            let _ = out.write_str(&digits[decpt..]);
        } else {
            let _ = out.write_str(&digits);
            for _ in 0..(decpt - digits.len()) {
                let _ = out.write_char('0');
            }
            let _ = out.write_str(".0");
        }
    }
    out
}

/// A JSON string literal spelled the way Python's `encoder` spells it.
///
/// `"` `\` and the five short escapes are used first; every remaining code point below `0x20` becomes `\u00XX`
/// (lower-case hex). With `ensure_ascii=True` anything above `0x7e` becomes `\uXXXX`, using a UTF-16 surrogate pair
/// above the BMP — `😀` is `"\ud83d\ude00"`, not `"\U0001f600"`.
fn write_string<W: std::fmt::Write>(out: &mut W, text: &str, ascii_only: bool) {
    let _ = out.write_char('"');
    for ch in text.chars() {
        match ch {
            '"' => {
                let _ = out.write_str("\\\"");
            }
            '\\' => {
                let _ = out.write_str("\\\\");
            }
            '\n' => {
                let _ = out.write_str("\\n");
            }
            '\r' => {
                let _ = out.write_str("\\r");
            }
            '\t' => {
                let _ = out.write_str("\\t");
            }
            '\u{08}' => {
                let _ = out.write_str("\\b");
            }
            '\u{0c}' => {
                let _ = out.write_str("\\f");
            }
            ch if (ch as u32) < 0x20 => {
                let _ = out.write_str(&format!("\\u{:04x}", ch as u32));
            }
            ch if ascii_only && (ch as u32) > 0x7e => {
                let code = ch as u32;
                if code <= 0xFFFF {
                    let _ = out.write_str(&format!("\\u{:04x}", code));
                } else {
                    let offset = code - 0x1_0000;
                    let high = 0xD800 + (offset >> 10);
                    let low = 0xDC00 + (offset & 0x3FF);
                    let _ = out.write_str(&format!("\\u{:04x}\\u{:04x}", high, low));
                }
            }
            ch => {
                let _ = out.write_char(ch);
            }
        }
    }
    let _ = out.write_char('"');
}

/// Stream `json.dumps(items, sort_keys=True, ensure_ascii=False)` into any `fmt::Write` sink.
///
/// Byte-for-byte the same spelling as `py_json_dumps_sorted(&Value::Array(items.to_vec()))`, without cloning the
/// item list or allocating the whole JSON string.
pub fn dumps_sorted_items_into<W: std::fmt::Write>(out: &mut W, items: &[Value]) {
    let _ = out.write_char('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            let _ = out.write_str(", ");
        }
        write_value(out, item, true, false);
    }
    let _ = out.write_char(']');
}

/// SHA-256 hex digest of `json.dumps(items, sort_keys=True, ensure_ascii=False)`.
///
/// Identical to `sha256_hex(&py_json_dumps_sorted(&Value::Array(items.to_vec())))`, streamed into the hasher so the
/// hot transcript-checkpoint path clones neither the items nor their serialized form.
pub fn sha256_sorted_items(items: &[Value]) -> String {
    use sha2::Digest as _;

    struct Sink(sha2::Sha256);
    impl std::fmt::Write for Sink {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            self.0.update(text.as_bytes());
            Ok(())
        }
    }

    let mut sink = Sink(sha2::Sha256::new());
    dumps_sorted_items_into(&mut sink, items);
    sink.0.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `json.dumps(value, indent=1, ensure_ascii=True)` plus a newline: Python's indented encoder.
///
/// Every level gets one space, a list/object element is followed by a comma and newline, and an empty container stays `[]`/`{}`.
/// Scalars and keys are spelled the way [`dumps_ascii`] spells them, so the bytes match upstream's `auth.json`/state
/// writes.
pub fn dumps_indent_ascii(value: &Value) -> String {
    dumps_indent_mode(value, true)
}

/// `json.dumps(value, indent=1, ensure_ascii=False)` plus a newline: the spelling of the session state files.
///
/// Same indentation rules as [`dumps_indent_ascii`], but scalars and keys keep their non-ASCII characters
/// (`ensure_ascii=False`), which is what `transcript.json` and `meta.json` contain. The two share the value walk and
/// differ only in the escape flag.
pub fn dumps_indent(value: &Value) -> String {
    dumps_indent_mode(value, false)
}

fn dumps_indent_mode(value: &Value, ascii_only: bool) -> String {
    let mut out = String::new();
    write_indented(&mut out, value, 0, ascii_only);
    out.push('\n');
    out
}

fn write_indented(out: &mut String, value: &Value, level: usize, ascii_only: bool) {
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push('[');
            out.push('\n');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                    out.push('\n');
                }
                push_spaces(out, level + 1);
                write_indented(out, item, level + 1, ascii_only);
            }
            out.push('\n');
            push_spaces(out, level);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            out.push('{');
            out.push('\n');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                    out.push('\n');
                }
                push_spaces(out, level + 1);
                out.push_str(&dumps_sorted(&Value::String(key.clone()), false, ascii_only));
                out.push_str(": ");
                write_indented(out, item, level + 1, ascii_only);
            }
            out.push('\n');
            push_spaces(out, level);
            out.push('}');
        }
        leaf => out.push_str(&dumps_sorted(leaf, false, ascii_only)),
    }
}

fn push_spaces(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn separators_are_pythons_default() {
        let v = serde_json::json!({"a": 1, "b": [1, 2]});
        assert_eq!(dumps(&v), r#"{"a": 1, "b": [1, 2]}"#);
    }

    #[test]
    fn empty_containers_have_no_inner_spaces() {
        assert_eq!(dumps(&json!({})), "{}");
        assert_eq!(dumps(&json!([])), "[]");
        assert_eq!(dumps(&json!({"a": [], "b": {}})), r#"{"a": [], "b": {}}"#);
    }

    #[test]
    fn non_ascii_is_kept_by_default() {
        assert_eq!(dumps(&json!({"中": "文"})), r#"{"中": "文"}"#);
        assert_eq!(dumps(&json!("中文 😀")), "\"中文 😀\"");
    }

    #[test]
    fn ascii_mode_escapes_non_ascii_with_lowercase_hex() {
        assert_eq!(dumps_ascii(&json!({"中": "文"})), r#"{"\u4e2d": "\u6587"}"#);
        // The boundary: 0x7f is escaped, 0x7e is not.
        assert_eq!(dumps_ascii(&json!("\u{7e}\u{7f}")), "\"~\\u007f\"");
        assert_eq!(dumps(&json!("\u{7f}")), "\"\u{7f}\"");
    }

    #[test]
    fn ascii_mode_uses_utf16_surrogate_pairs() {
        assert_eq!(dumps_ascii(&json!("😀")), r#""\ud83d\ude00""#);
        assert_eq!(dumps_ascii(&json!("𝄞")), r#""\ud834\udd1e""#);
    }

    #[test]
    fn control_characters_use_pythons_escapes() {
        let input = "q\"b\\c\n\r\t\u{08}\u{0c}\u{01}\u{1f}";
        assert_eq!(dumps(&json!(input)), "\"q\\\"b\\\\c\\n\\r\\t\\b\\f\\u0001\\u001f\"");
        // Escaping is identical under ensure_ascii=True.
        assert_eq!(
            dumps_ascii(&json!(input)),
            "\"q\\\"b\\\\c\\n\\r\\t\\b\\f\\u0001\\u001f\""
        );
    }

    #[test]
    fn floats_use_python_repr() {
        let cases: [(serde_json::Value, &str); 12] = [
            (json!(1.0), "1.0"),
            (json!(0.0), "0.0"),
            (json!(-0.0), "-0.0"),
            (json!(2.5), "2.5"),
            (json!(123.456), "123.456"),
            (json!(0.1), "0.1"),
            (json!(1e-4), "0.0001"),
            (json!(1e-5), "1e-05"),
            (json!(1e-7), "1e-07"),
            (json!(1e15), "1000000000000000.0"),
            (json!(1e16), "1e+16"),
            (json!(-1.5e-7), "-1.5e-07"),
        ];
        for (value, want) in cases {
            assert_eq!(dumps(&value), want, "for {value}");
        }
    }

    #[test]
    fn numbers_keep_their_literal_shape() {
        // Python prints `int` verbatim, however many digits.
        let big: serde_json::Value = serde_json::from_str("123456789012345678901234567890").unwrap();
        assert_eq!(dumps(&big), "123456789012345678901234567890");
        // A float that arrived as `1e-7` is re-spelled the way Python would write it back.
        let short: serde_json::Value = serde_json::from_str("1e-7").unwrap();
        assert_eq!(dumps(&short), "1e-07");
        // Integral literal floats never lose the `.0`.
        let integral: serde_json::Value = serde_json::from_str("7.0").unwrap();
        assert_eq!(dumps(&integral), "7.0");
    }

    #[test]
    fn floats_at_the_notation_boundaries() {
        // Below `1e-4` / at or above `1e16` Python switches to the signed, zero-padded exponent form.
        let cases: [(serde_json::Value, &str); 8] = [
            (json!(5e-324), "5e-324"),
            (json!(1e-323), "1e-323"),
            (json!(1e-100), "1e-100"),
            (json!(1e100), "1e+100"),
            (json!(1.7976931348623157e308), "1.7976931348623157e+308"),
            (json!(2.2250738585072014e-308), "2.2250738585072014e-308"),
            (json!(9999999999999998.0), "9999999999999998.0"),
            (json!(1.0000000000000002), "1.0000000000000002"),
        ];
        for (value, want) in cases {
            assert_eq!(dumps(&value), want, "for {value}");
        }
    }

    #[test]
    fn sort_keys_orders_by_code_point() {
        let v = json!({"b": 1, "a": 2, "中": 3, "A": 4});
        assert_eq!(dumps_sorted(&v, true, false), r#"{"A": 4, "a": 2, "b": 1, "中": 3}"#);
        // With sort_keys off the insertion order Python would have is kept.
        assert_eq!(dumps_sorted(&v, false, false), r#"{"b": 1, "a": 2, "中": 3, "A": 4}"#);
        // Sorting and escaping compose.
        assert_eq!(dumps_sorted(&v, true, true), r#"{"A": 4, "a": 2, "b": 1, "\u4e2d": 3}"#);
    }

    #[test]
    fn nested_values_use_the_same_spelling() {
        let v = json!({"a": {"x": [1, 2, {"y": null, "z": true}]}, "b": false});
        assert_eq!(dumps(&v), r#"{"a": {"x": [1, 2, {"y": null, "z": true}]}, "b": false}"#);
    }

    #[test]
    fn indented_writers_use_one_space_per_level_and_end_with_a_newline() {
        // The session state files: `indent=1`, element separator `,\n`, `": "` between key and value.
        let v = json!({"a": [1, {"中": "文"}], "b": {}});
        assert_eq!(
            dumps_indent(&v),
            "{\n \"a\": [\n  1,\n  {\n   \"中\": \"文\"\n  }\n ],\n \"b\": {}\n}\n"
        );
        // The same walk with `ensure_ascii=True` (`auth.json`): only the escaping differs.
        assert_eq!(
            dumps_indent_ascii(&v),
            "{\n \"a\": [\n  1,\n  {\n   \"\\u4e2d\": \"\\u6587\"\n  }\n ],\n \"b\": {}\n}\n"
        );
    }

    #[test]
    fn streamed_sorted_sha256_matches_the_string_fingerprint() {
        let items = vec![
            json!({"b": 1, "a": [true, null, "中"]}),
            json!({"z": 2.5, "y": -0.0, "x": {"k": "v"}}),
            json!("plain"),
        ];
        let rendered = dumps_sorted(&Value::Array(items.clone()), true, false);
        let expected = crate::hash::sha256_hex(rendered.as_bytes());
        assert_eq!(sha256_sorted_items(&items), expected);
        assert_eq!(sha256_sorted_items(&[]), crate::hash::sha256_hex(b"[]"));
    }
}
