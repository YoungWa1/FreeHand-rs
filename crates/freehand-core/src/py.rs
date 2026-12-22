//! Python value semantics, in one place.
//!
//! The port is written against Python source, so idioms such as `value or default`, `str(x)`, `bool(x)` and
//! `repr(x)` appear at hundreds of call sites. Translating them by hand at each site used to leave a copy of
//! `py_str` in almost every module, and the copies drifted apart; they live here so a module cannot answer a
//! Python question its own way.

use serde_json::Value;

/// Python truthiness of a JSON value: `None`/`False`/`0`/`""`/`[]`/`{}` are falsy, everything else is not.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(_) => crate::jsonnum::as_f64(value).is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python's `a or b or c`: the first truthy candidate, or the last one when all of them are falsy.
pub fn first_truthy(values: Vec<Value>) -> Value {
    let mut last = Value::Null;
    for value in values {
        if truthy(&value) {
            return value;
        }
        last = value;
    }
    last
}

/// Python's `str(x)` for the scalars a config value can hold.
///
/// `True`/`False` spell with a capital, `None` spells `None`, integers keep their digits and floats use
/// Python's `repr` (through [`crate::tokens::py_repr_f64`], which is the same spelling `json.dumps`
/// uses). Arrays and objects are not produced by any call site here; they render as their compact JSON so a
/// wrong type still has a stable answer instead of a panic.
pub fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(text) => text.clone(),
        Value::Number(_) => {
            if let Some(integer) = crate::jsonnum::as_i64(value) {
                integer.to_string()
            } else if let Some(integer) = crate::jsonnum::as_u64(value) {
                integer.to_string()
            } else {
                crate::tokens::py_repr_f64(crate::jsonnum::as_f64(value).unwrap_or(f64::NAN))
            }
        }
        other => py_repr_value(other),
    }
}

/// Python's `str(x or "")`: the falsy values become the empty string before `str()`.
pub fn py_str_or_empty(value: &Value) -> String {
    if truthy(value) {
        py_str(value)
    } else {
        String::new()
    }
}

/// Python's `repr(value)` for a `str`: the quote Python would pick, and the escapes it would emit.
///
/// Python prefers single quotes unless the text holds a single quote and no double quote; backslashes and the
/// chosen quote are escaped; `\n`, `\r`, `\t` keep their short forms and other C0/C1 controls use `\xNN`.
/// Non-ASCII text is written as-is: Python only escapes it when it is unprintable, and a person's place name
/// is expected to be printable (the regexes upstream only accept ASCII anyway).
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch == quote => {
                out.push('\\');
                out.push(ch);
            }
            ch if (ch as u32) < 0x20 || (0x7f..=0x9f).contains(&(ch as u32)) => {
                out.push_str(&format!("\\x{:02x}", ch as u32));
            }
            _ => out.push(ch),
        }
    }
    out.push(quote);
    out
}

/// [`truthy`] for the `dict.get(key)` shape, where a missing key is `None`.
pub fn truthy_opt(value: Option<&Value>) -> bool {
    value.is_some_and(truthy)
}

/// [`py_str`] for the `dict.get(key)` shape, where a missing key spells `None`.
pub fn py_str_opt(value: Option<&Value>) -> String {
    match value {
        Some(value) => py_str(value),
        None => "None".to_string(),
    }
}

/// [`py_str_or_empty`] for the `dict.get(key)` shape.
pub fn py_str_or_empty_opt(value: Option<&Value>) -> String {
    value.map(py_str_or_empty).unwrap_or_default()
}

/// Python's `repr(value)` for any JSON value.
///
/// A container's `str()` *is* its `repr()`, so strings inside are single-quoted and `True`/`None` keep their Python
/// spelling; `json.dumps` would write `"a"` and `true` instead.
pub fn py_repr_value(value: &Value) -> String {
    match value {
        Value::String(text) => py_repr(text),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("{}: {}", py_repr(key), py_repr_value(value)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        other => py_str(other),
    }
}

/// `int(v)` for the JSON shapes the runtime sees: bools are 0/1, numbers truncate toward zero, numeric strings
/// parse, everything else is `None`. Four provider modules kept byte-identical copies of this.
pub fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(_) => {
            if let Some(integer) = crate::jsonnum::as_i64(value) {
                Some(integer)
            } else if let Some(integer) = crate::jsonnum::as_u64(value) {
                i64::try_from(integer).ok()
            } else {
                crate::jsonnum::as_f64(value).map(|float| float.trunc() as i64)
            }
        }
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Python `str.strip()` with no argument: every Unicode White_Space character at either end.
pub fn py_strip(text: &str) -> String {
    text.trim_matches(is_py_space).to_string()
}

pub fn is_py_space(ch: char) -> bool {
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

/// Python `str.splitlines()` (every separator that ends a line, without the terminator).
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
        } else if matches!(
            ch,
            '\n' | '\u{000b}'
                | '\u{000c}'
                | '\u{001c}'
                | '\u{001d}'
                | '\u{001e}'
                | '\u{0085}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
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
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn truthiness_is_pythons() {
        for falsy in [
            json!(null),
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!truthy(&falsy), "{falsy}");
        }
        for truthy_value in [json!(true), json!(1), json!("x"), json!([0]), json!({"a": 0})] {
            assert!(truthy(&truthy_value), "{truthy_value}");
        }
    }

    #[test]
    fn py_str_spells_scalars_like_python() {
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(false)), "False");
        assert_eq!(py_str(&json!(123)), "123");
        assert_eq!(py_str(&json!(-4)), "-4");
        assert_eq!(py_str(&json!(1.5)), "1.5");
        assert_eq!(py_str(&json!("claude-opus-5-5")), "claude-opus-5-5");
        assert_eq!(py_str_or_empty(&json!(0)), "");
        assert_eq!(py_str_or_empty(&json!(true)), "True");
    }

    #[test]
    fn py_repr_quotes_like_python() {
        assert_eq!(py_repr("us-east-1"), "'us-east-1'");
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("both'\"quotes"), "'both\\'\"quotes'");
        assert_eq!(py_repr("a\\b"), "'a\\\\b'");
        assert_eq!(py_repr("a\nb"), "'a\\nb'");
        assert_eq!(py_repr("\x01"), "'\\x01'");
    }
}
