//! Reading numbers out of a [`Value`] under `arbitrary_precision`: one place, one set of rules.
//!
//! The workspace builds `serde_json` with `preserve_order`, `arbitrary_precision` and `float_roundtrip`
//! (`Cargo.toml`). `arbitrary_precision` keeps a number as the literal the parser saw, which is what makes
//! `Value` round-trips byte-faithful for transcript/journal/request pass-through (see the matrix in
//! `crates/freehand-core/tests/number_fidelity.rs`). It also changes what the numeric accessors answer:
//!
//! | shape | `arbitrary_precision` answer | why |
//! |---|---|---|
//! | `1.0`, `0.0`, `-0.0` | `as_u64` = `None`, `as_i64` = `None`, `as_f64` = `Some` | the literal has a `.`, so it is not parsed as an integer |
//! | `1e3` | `as_u64` = `None`, `as_i64` = `None`, `as_f64` = `Some(1000.0)` | the literal is stored as `1e+3`; `parse::<u64>()` rejects the exponent |
//! | `-0` | `as_u64` = `None`, `as_i64` = `Some(0)`, `as_f64` = `Some(-0.0)` | `"-0".parse::<i64>()` is `0`; `parse::<u64>()` rejects the sign |
//! | `i64::MAX` | `as_u64` = `Some`, `as_i64` = `Some` | fits both |
//! | `u64::MAX` | `as_u64` = `Some`, `as_i64` = `None`, `as_f64` = `Some` (rounded) | does not fit `i64`; `f64` loses the low bits |
//! | `u64::MAX + 1` | `as_u64` = `None`, `as_i64` = `None`, `as_f64` = `Some` (rounded) | fits neither integer, still parses as `f64` |
//! | `1e309` | all three `None` | `f64` overflows to infinity, and `as_f64` keeps only finite values |
//! | `1e-400` | `as_f64` = `Some(0.0)` | underflows to zero, which is finite |
//!
//! Without `arbitrary_precision`, `1.0` would be stored as `Float(1.0)` and `1e3` as `Float(1000.0)`;
//! `1.0` would still fail `as_u64`/`as_i64`, but `as_f64` of huge integers would round with no integer path at
//! all. The point of this module is that callers do not depend on which of those two worlds `serde_json` is in:
//! they ask for the shape they need and get the documented answer, and the matrix test fails first if a
//! dependency bump changes it.
//!
//! Two layers:
//!
//! * [`as_u64`], [`as_i64`], [`as_f64`] — strict: only a JSON number of that representation. No strings, no
//!   booleans, no coercion. This is what replaces `.as_u64()` / `.as_i64()` / `.as_f64()` at wire boundaries.
//! * [`to_u64`] — Python `int()` coercion for non-negative counters: `1.0` and `1e3` become `1` and `1000`,
//!   numeric strings parse, bools are `0`/`1`. Use this where the Python source says `int(u.get("input_tokens")
//!   or 0)` and the current Rust code used `.as_u64().unwrap_or(0)` — that combination silently turns a
//!   float-shaped counter into zero, which Python never does.
//!
//! Note on `serde_json::from_value`: with `arbitrary_precision`, typed deserialisation of integers from an
//! already-parsed `Value` (`from_value::<StructWithU64>(value)`) fails with `invalid number`; typed structs must
//! deserialise from the wire text (`from_str`) directly. The accessors here do not have that problem because
//! they read `Number`'s literal, not the typed deserialiser.

use serde_json::Value;

/// The strict `u64` view of a JSON number: an unsigned integer literal that fits `u64`.
///
/// * `Some` for `0`, `1`, `9223372036854775807`, `18446744073709551615`.
/// * `None` for negative literals (`-1`, `-0`), literals with a fraction or exponent (`1.0`, `1e3`), values above
///   `u64::MAX` (`18446744073709551616`), and every non-number (`"1"`, `true`, `null`, arrays, objects).
///
/// This is deliberately the same answer as `serde_json::Number::as_u64` under `arbitrary_precision`; the
/// difference is that the rule is written down here and pinned by tests, so a call site can be audited.
pub fn as_u64(value: &Value) -> Option<u64> {
    let Value::Number(number) = value else {
        return None;
    };
    // `arbitrary_precision` keeps the raw literal; `parse::<u64>()` accepts only digits that fit and rejects
    // fractional/exponent/negative spellings. `Number::from(u64)` renders plain digits.
    number.to_string().parse::<u64>().ok()
}

/// The strict `i64` view of a JSON number: a signed integer literal that fits `i64`.
///
/// `-0` is `Some(0)` (the literal `"-0".parse::<i64>()` is zero), `i64::MIN` is `Some`, `u64::MAX` is `None`,
/// `1.0` and `1e3` are `None`, and every non-number is `None`.
pub fn as_i64(value: &Value) -> Option<i64> {
    let Value::Number(number) = value else {
        return None;
    };
    number.to_string().parse::<i64>().ok()
}

/// The strict finite `f64` view of a JSON number: parse the literal as `f64`, keep it only when finite.
///
/// `1`, `-0`, `1.0`, `1e3`, `1e-7`, `1e308` and even the 30-digit integer `123456789012345678901234567890` are
/// `Some` (the last rounded to the nearest double, `1.2345678901234568e29`). `1e309` is `None` because it
/// overflows to infinity; `1e-400` is `Some(0.0)` because underflow is finite. Non-numbers are `None`.
pub fn as_f64(value: &Value) -> Option<f64> {
    let Value::Number(number) = value else {
        return None;
    };
    let parsed = number.to_string().parse::<f64>().ok()?;
    parsed.is_finite().then_some(parsed)
}

/// Python `int(x)` truncated toward zero and reduced to a non-negative `u64` counter.
///
/// The accepted shapes mirror `int(...)` for the token counters upstream reads with `int(u.get(key) or 0)`:
///
/// * booleans are `0`/`1` (`bool` is an `int` subclass in Python);
/// * an integer literal is itself when it fits `u64`; a negative integer is `None` (the callers count in `u64`,
///   and a negative counter has no representation there);
/// * a fractional or exponent literal is parsed as `f64`, truncated toward zero and converted when it fits
///   `u64`: `1.0` -> `Some(1)`, `1.9` -> `Some(1)`, `-0.5` -> `Some(0)`, `1e3` -> `Some(1000)`. This is the
///   `1.0` pitfall [`as_u64`] documents: a counter written as `1.0` counts as one here, not zero. Overflow
///   (`1e309`, a 30-digit integer) is `None`;
/// * a string is trimmed and parsed as an unsigned integer (`" 12 "` -> `Some(12)`); `"1.5"`, `"1e3"` and the
///   empty string are `None` (Python `int("1.5")` raises too);
/// * anything else is `None`.
///
/// Callers choose their own fallback for `None` — the token-count sites use `0`.
pub fn to_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Bool(flag) => Some(u64::from(*flag)),
        Value::Number(number) => {
            let literal = number.to_string();
            if !literal.contains('.') && !literal.contains('e') && !literal.contains('E') {
                // Integer literal (possibly negative). `"-0"` parses as `0` for `i64`, not for `u64`.
                if let Ok(unsigned) = literal.parse::<u64>() {
                    return Some(unsigned);
                }
                if literal.starts_with('-') {
                    return literal
                        .parse::<i64>()
                        .ok()
                        .and_then(|signed| u64::try_from(signed).ok());
                }
                return None;
            }
            let float = literal.parse::<f64>().ok()?;
            if !float.is_finite() {
                return None;
            }
            let truncated = float.trunc();
            // `u64::MAX as f64` is 2^64, which is one past the largest `u64`: compare against it exclusively.
            if truncated < 0.0 || truncated >= 18_446_744_073_709_551_616.0 {
                return None;
            }
            Some(truncated as u64)
        }
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parsed(text: &str) -> Value {
        serde_json::from_str(text).expect("the matrix literal is valid JSON")
    }

    #[test]
    fn strict_accessors_follow_the_documented_matrix() {
        // Rows of the table in the module docs, exercised through all three accessors.
        let rows: &[(&str, Option<u64>, Option<i64>, Option<f64>)] = &[
            ("0", Some(0), Some(0), Some(0.0)),
            ("-0", None, Some(0), Some(-0.0)),
            ("1", Some(1), Some(1), Some(1.0)),
            ("-1", None, Some(-1), Some(-1.0)),
            // `i64::MAX as f64`, `i64::MIN as f64` and `u64::MAX as f64` are 2^63, -2^63 and 2^64: the low bits
            // round away when these integers cross into `f64`.
            (
                "9223372036854775807",
                Some(9_223_372_036_854_775_807),
                Some(i64::MAX),
                Some(9_223_372_036_854_775_808.0),
            ),
            (
                "-9223372036854775808",
                None,
                Some(i64::MIN),
                Some(-9_223_372_036_854_775_808.0),
            ),
            (
                "18446744073709551615",
                Some(u64::MAX),
                None,
                Some(18_446_744_073_709_551_616.0),
            ),
            ("18446744073709551616", None, None, Some(18_446_744_073_709_551_616.0)),
            (
                "123456789012345678901234567890",
                None,
                None,
                Some(1.2345678901234568e29),
            ),
            ("0.1", None, None, Some(0.1)),
            ("1.0", None, None, Some(1.0)),
            ("-0.0", None, None, Some(-0.0)),
            ("1e3", None, None, Some(1000.0)),
            ("1e-7", None, None, Some(1e-7)),
            ("1e308", None, None, Some(1e308)),
            ("1e309", None, None, None),
            ("1e-400", None, None, Some(0.0)),
            (
                "3.141592653589793238462643383279",
                None,
                None,
                Some(std::f64::consts::PI),
            ),
        ];
        for (text, u, i, f) in rows {
            let value = parsed(text);
            assert_eq!(as_u64(&value), *u, "as_u64({text})");
            assert_eq!(as_i64(&value), *i, "as_i64({text})");
            assert_eq!(as_f64(&value), *f, "as_f64({text})");
        }
    }

    #[test]
    fn strict_accessors_reject_non_numbers() {
        for value in [
            json!("1"),
            json!(true),
            json!(false),
            json!(null),
            json!([1]),
            json!({"n": 1}),
        ] {
            assert_eq!(as_u64(&value), None, "as_u64({value})");
            assert_eq!(as_i64(&value), None, "as_i64({value})");
            assert_eq!(as_f64(&value), None, "as_f64({value})");
        }
    }

    #[test]
    fn to_u64_is_python_int_for_counters() {
        // Booleans, integer and fractional/exponent literals, strings, and non-numbers.
        assert_eq!(to_u64(&json!(true)), Some(1));
        assert_eq!(to_u64(&json!(false)), Some(0));
        assert_eq!(to_u64(&json!(0)), Some(0));
        assert_eq!(to_u64(&json!(-1)), None);
        assert_eq!(to_u64(&parsed("18446744073709551615")), Some(u64::MAX));
        assert_eq!(to_u64(&parsed("18446744073709551616")), None);
        assert_eq!(to_u64(&parsed("123456789012345678901234567890")), None);
        assert_eq!(to_u64(&parsed("1.0")), Some(1));
        assert_eq!(to_u64(&parsed("1.9")), Some(1));
        assert_eq!(to_u64(&parsed("-0.0")), Some(0));
        assert_eq!(to_u64(&parsed("-0.5")), Some(0));
        assert_eq!(to_u64(&parsed("-1.0")), None);
        assert_eq!(to_u64(&parsed("1e3")), Some(1000));
        assert_eq!(to_u64(&parsed("1.5e3")), Some(1500));
        assert_eq!(to_u64(&parsed("1e-400")), Some(0));
        assert_eq!(to_u64(&parsed("1e309")), None);
        assert_eq!(to_u64(&json!(" 12 ")), Some(12));
        assert_eq!(to_u64(&json!("+12")), Some(12));
        assert_eq!(to_u64(&json!("1.5")), None);
        assert_eq!(to_u64(&json!("1e3")), None);
        assert_eq!(to_u64(&json!("")), None);
        assert_eq!(to_u64(&json!("-1")), None);
        assert_eq!(to_u64(&json!("abc")), None);
        assert_eq!(to_u64(&json!(null)), None);
        assert_eq!(to_u64(&json!([1])), None);
    }
}
