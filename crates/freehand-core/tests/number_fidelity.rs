//! Number-shape matrix for `serde_json` with `preserve_order`, `arbitrary_precision` and `float_roundtrip`
//! (the workspace features; see `Cargo.toml`).
//!
//! Why this file exists: `arbitrary_precision` is kept because transcript / journal / request bodies are
//! `Value`-shaped pass-through data and their JSON bytes must match upstream Python. The feature makes numbers
//! behave differently from stock `serde_json`, so the behaviour is pinned here rather than assumed. Review #8
//! proposed deleting the feature; the agreed alternative is to keep it and tighten the typed boundaries that
//! read numbers (see `freehand_core::jsonnum`), with this matrix as the regression fence.
//!
//! Measured behaviour of `serde_json 1.0.154` (2026-12-15):
//!
//! * **Preserved byte for byte** — plain integers of any length (`0`, `-0`, `1`, `-1`, `i64::MAX`, `i64::MIN`,
//!   `u64::MAX`), integers beyond `u64` (including 30-digit ones), decimals with a fixed exponent-free spelling
//!   (`0.1`, `0.30000000000000004`, `1.0`, `-0.0`, the 31-significant-digit pi), and negative-exponent
//!   scientific notation that already spells `e-` (`1e-7`).
//! * **Rewritten on round-trip** — only the exponent spelling is normalised: `E` becomes `e`, and an exponent
//!   without a sign gets an explicit `+`. So `1e3` -> `1e+3`, `1e308` -> `1e+308`, `1e309` -> `1e+309`,
//!   `1E3` -> `1e+3`, `1.0e0` -> `1.0e+0`, `1e999` -> `1e+999`. The digits, sign and fractional part are not
//!   touched. This is serde_json's raw-number scanner (`de::scan_exponent`), not `Value` re-serialisation;
//!   the normalised form is stable on a second round-trip. Negative exponents (`1e-7`) are already in the
//!   canonical spelling and pass through unchanged.
//! * **Not preserved as a number** — nothing in this matrix; `1e309` parses and prints as `1e+309` (stored as
//!   a literal, never converted to `f64`), which is exactly why pass-through JSON stays lossless even for
//!   values a float cannot hold.
//!
//! The second half pins `as_u64` / `as_i64` / `as_f64` under the feature. These are the pitfalls a typed
//! boundary must avoid: `1.0` has no integer accessor, `1e3` has no integer accessor, `-0` is `Some(0)` only
//! for `as_i64`, `u64::MAX` is not an `i64`, large integers round through `as_f64`, and `1e309` has no `f64`.
//! `freehand_core::jsonnum` exposes the same answers under documented names and adds `to_u64` for the sites
//! where Python's `int()` would accept `1.0`.

use freehand_core::jsonnum;
use serde_json::{json, Value};

/// The full requested matrix, in the order the review listed it.
const MATRIX: &[&str] = &[
    "0",
    "-0",
    "1",
    "-1",
    "9223372036854775807",  // i64::MAX
    "-9223372036854775808", // i64::MIN
    "18446744073709551615", // u64::MAX
    "18446744073709551616", // u64::MAX + 1
    "123456789012345678901234567890",
    "0.1",
    "0.30000000000000004",
    "1.0",
    "-0.0",
    "1e3",
    "1e-7",
    "1e308",
    "1e309",
    "3.141592653589793238462643383279",
];

/// What `from_str::<Value>(text).to_string()` actually produces for each [`MATRIX`] entry under
/// `serde_json 1.0.154` with `arbitrary_precision`.
///
/// Most entries are the input verbatim; the five that differ are the exponent spellings serde_json normalises
/// (`1e3`, `1e308`, `1e309`; more shapes are covered in [`exponent_spelling_is_the_only_normalisation`]).
const ROUND_TRIP: &[(&str, &str)] = &[
    ("0", "0"),
    ("-0", "-0"),
    ("1", "1"),
    ("-1", "-1"),
    ("9223372036854775807", "9223372036854775807"),
    ("-9223372036854775808", "-9223372036854775808"),
    ("18446744073709551615", "18446744073709551615"),
    ("18446744073709551616", "18446744073709551616"),
    ("123456789012345678901234567890", "123456789012345678901234567890"),
    ("0.1", "0.1"),
    ("0.30000000000000004", "0.30000000000000004"),
    ("1.0", "1.0"),
    ("-0.0", "-0.0"),
    ("1e3", "1e+3"),
    ("1e-7", "1e-7"),
    ("1e308", "1e+308"),
    ("1e309", "1e+309"),
    ("3.141592653589793238462643383279", "3.141592653589793238462643383279"),
];

#[test]
fn matrix_round_trips_each_shape_to_its_measured_bytes() {
    assert_eq!(MATRIX.len(), 18, "the matrix covers every requested shape");
    assert_eq!(ROUND_TRIP.len(), MATRIX.len());
    for (text, expected) in ROUND_TRIP {
        assert!(MATRIX.contains(text), "the expected table follows the matrix order");
        let value: Value = serde_json::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        let printed = value.to_string();
        assert_eq!(&printed, expected, "to_string after parsing {text}");
        // The same bytes come out of `to_string(&value)` (`Value::to_string` is `to_string(&self)`).
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            printed,
            "to_string(&value) for {text}"
        );
        // The printed form is a fixed point: parsing and printing again changes nothing.
        let reparsed: Value = serde_json::from_str(&printed).unwrap_or_else(|error| panic!("{printed}: {error}"));
        assert_eq!(reparsed.to_string(), printed, "second round-trip of {text}");
        // Parsing is only ever successful here: none of these literals is rejected.
        let _ = value.as_number().unwrap_or_else(|| panic!("{text} is a JSON number"));
    }
}

/// The `assert_eq!(text, printed)` form asked for by the review: every shape that keeps its bytes is listed
/// explicitly, and the three that do not are listed with their actual output instead of being silently skipped.
#[test]
fn preserved_shapes_are_byte_identical_and_the_three_normalised_shapes_are_exact() {
    let preserved = [
        "0",
        "-0",
        "1",
        "-1",
        "9223372036854775807",
        "-9223372036854775808",
        "18446744073709551615",
        "18446744073709551616",
        "123456789012345678901234567890",
        "0.1",
        "0.30000000000000004",
        "1.0",
        "-0.0",
        "1e-7",
        "3.141592653589793238462643383279",
    ];
    for text in preserved {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value.to_string(), text, "{text} must round-trip byte for byte");
    }

    // Normalised: serde_json's `scan_exponent` writes `e`, drops nothing, and inserts `+` when the exponent
    // has no sign. `1e-7` is untouched because its sign is already present.
    let normalised = [("1e3", "1e+3"), ("1e308", "1e+308"), ("1e309", "1e+309")];
    for (text, actual) in normalised {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value.to_string(), actual, "actual round-trip of {text}");
        assert_ne!(
            value.to_string(),
            text,
            "{text} is one of the normalised shapes, not a preserved one"
        );
    }
}

#[test]
fn exponent_spelling_is_the_only_normalisation() {
    // Extra shapes beyond the requested matrix that pin down the rule: `E` -> `e`; a missing exponent sign gains
    // `+`; an explicit `+` or `-` is kept; mantissa digits (including trailing zeros and `.0`) are untouched.
    let rows = [
        ("1e3", "1e+3"),
        ("1E3", "1e+3"),
        ("1e+3", "1e+3"),
        ("1e-3", "1e-3"),
        ("1E-3", "1e-3"),
        ("1.0e0", "1.0e+0"),
        ("0e0", "0e+0"),
        ("-0e0", "-0e+0"),
        ("1.50e2", "1.50e+2"),
        ("1e308", "1e+308"),
        ("1e309", "1e+309"),
        ("1e999", "1e+999"),
        ("-1e309", "-1e+309"),
        ("1e-7", "1e-7"),
        ("1e-400", "1e-400"),
        ("0.000001", "0.000001"),
        ("1000000.0", "1000000.0"),
        (
            "1234567890123456789012345678901234567890",
            "1234567890123456789012345678901234567890",
        ),
    ];
    for (text, expected) in rows {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value.to_string(), expected, "round-trip of {text}");
        let again: Value = serde_json::from_str(&value.to_string()).unwrap();
        assert_eq!(again.to_string(), expected, "second round-trip of {text}");
    }
}

#[test]
fn numbers_inside_a_document_round_trip_the_same_way() {
    // A number's own spelling is decided before it becomes a `Value`; the surrounding object/array keeps the
    // key order (`preserve_order`) and the same number bytes as the scalar case.
    let text = r#"{"a":1e3,"big":123456789012345678901234567890,"f":1.0,"neg":-0,"arr":[0.1,-0.0,1e-7,18446744073709551616],"s":"1e3"}"#;
    let value: Value = serde_json::from_str(text).unwrap();
    let expected = r#"{"a":1e+3,"big":123456789012345678901234567890,"f":1.0,"neg":-0,"arr":[0.1,-0.0,1e-7,18446744073709551616],"s":"1e3"}"#;
    assert_eq!(value.to_string(), expected);
    // Strings are never number-normalised: `"1e3"` stays `"1e3"`.
    assert_eq!(value["s"], json!("1e3"));
}

/// The "从 Value 取数" half: what `as_u64`, `as_i64` and `as_f64` answer for the shapes where a typed boundary
/// is easy to get wrong. These are `serde_json`'s current answers, recorded rather than endorsed; the last
/// test shows `jsonnum` gives the same answers and where `to_u64` differs on purpose.
#[test]
fn extraction_from_value_records_the_arbitrary_precision_pitfalls() {
    let value = |text: &str| serde_json::from_str::<Value>(text).unwrap();

    // `1.0` is a float literal: neither integer accessor accepts it, even though the value is integral.
    let one_point_zero = value("1.0");
    assert_eq!(one_point_zero.as_u64(), None);
    assert_eq!(one_point_zero.as_i64(), None);
    assert_eq!(one_point_zero.as_f64(), Some(1.0));
    assert_eq!(one_point_zero.as_f64().map(f64::to_bits), Some(1.0f64.to_bits()));

    // `1e3`: same story, with the literal stored as `1e+3`.
    let thousand = value("1e3");
    assert_eq!(thousand.to_string(), "1e+3");
    assert_eq!(thousand.as_u64(), None);
    assert_eq!(thousand.as_i64(), None);
    assert_eq!(thousand.as_f64(), Some(1000.0));

    // `-0`: the sign survives in the text and in `as_f64`, is dropped by `as_i64`, and makes `as_u64` fail.
    let negative_zero = value("-0");
    assert_eq!(negative_zero.as_u64(), None);
    assert_eq!(negative_zero.as_i64(), Some(0));
    assert_eq!(negative_zero.as_f64(), Some(-0.0));
    assert!(negative_zero.as_f64().unwrap().is_sign_negative());

    // `i64::MAX`: fits both integers; `as_f64` rounds it up to 2^63.
    let max_i64 = value("9223372036854775807");
    assert_eq!(max_i64.as_u64(), Some(i64::MAX as u64));
    assert_eq!(max_i64.as_i64(), Some(i64::MAX));
    assert_eq!(max_i64.as_f64(), Some(9_223_372_036_854_775_808.0));

    // `i64::MIN`: only `as_i64`; `as_u64` is `None` for the negative literal.
    let min_i64 = value("-9223372036854775808");
    assert_eq!(min_i64.as_u64(), None);
    assert_eq!(min_i64.as_i64(), Some(i64::MIN));
    assert_eq!(min_i64.as_f64(), Some(-9_223_372_036_854_775_808.0));

    // `u64::MAX`: only `as_u64`; `as_f64` rounds it up to 2^64.
    let max_u64 = value("18446744073709551615");
    assert_eq!(max_u64.as_u64(), Some(u64::MAX));
    assert_eq!(max_u64.as_i64(), None);
    assert_eq!(max_u64.as_f64(), Some(18_446_744_073_709_551_616.0));

    // `u64::MAX + 1`: neither integer; `as_f64` gives the same rounded double as `u64::MAX`.
    let over_u64 = value("18446744073709551616");
    assert_eq!(over_u64.as_u64(), None);
    assert_eq!(over_u64.as_i64(), None);
    assert_eq!(over_u64.as_f64(), Some(18_446_744_073_709_551_616.0));

    // A 30-digit integer: no integer accessor, and `as_f64` loses precision (compare against the rounded
    // double, not against the integer).
    let huge = value("123456789012345678901234567890");
    assert_eq!(huge.as_u64(), None);
    assert_eq!(huge.as_i64(), None);
    assert_eq!(huge.as_f64(), Some(1.2345678901234568e29));
    assert_ne!(huge.as_f64().unwrap() as u128, 123456789012345678901234567890u128);

    // `1e309`: overflows `f64`, so `as_f64` is `None` while the number itself still round-trips as text.
    let overflow = value("1e309");
    assert_eq!(overflow.to_string(), "1e+309");
    assert_eq!(overflow.as_u64(), None);
    assert_eq!(overflow.as_i64(), None);
    assert_eq!(overflow.as_f64(), None);
    // `1e308` is the finite neighbour.
    assert_eq!(value("1e308").as_f64(), Some(1e308));

    // `1e-400` underflows to zero, which is finite and therefore `Some(0.0)`.
    assert_eq!(value("1e-400").as_f64(), Some(0.0));

    // The 31-significant-digit pi: the literal is kept, `as_f64` rounds to the nearest double.
    let pi = value("3.141592653589793238462643383279");
    assert_eq!(pi.to_string(), "3.141592653589793238462643383279");
    assert_eq!(pi.as_u64(), None);
    assert_eq!(pi.as_i64(), None);
    assert_eq!(pi.as_f64(), Some(std::f64::consts::PI));

    // Non-numbers never coerce through the `Value` accessors.
    for other in [json!("1"), json!(true), json!(null), json!([1]), json!({"n": 1})] {
        assert_eq!(other.as_u64(), None, "{other}");
        assert_eq!(other.as_i64(), None, "{other}");
        assert_eq!(other.as_f64(), None, "{other}");
    }
}

/// `freehand_core::jsonnum` is the documented façade over the same answers; `to_u64` is the explicit
/// Python-`int()` coercion for counters, where `1.0`, `1e3` and `" 12 "` must count instead of vanishing.
#[test]
fn jsonnum_agrees_with_the_matrix_and_to_u64_coerces_counters() {
    for text in MATRIX {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(jsonnum::as_u64(&value), value.as_u64(), "jsonnum::as_u64({text})");
        assert_eq!(jsonnum::as_i64(&value), value.as_i64(), "jsonnum::as_i64({text})");
        assert_eq!(jsonnum::as_f64(&value), value.as_f64(), "jsonnum::as_f64({text})");
    }

    // The strict accessors are not a coercion: `1.0` and `1e3` still have no integer view.
    assert_eq!(jsonnum::as_u64(&json!(1.0)), None);
    assert_eq!(jsonnum::as_i64(&json!(1.0)), None);
    assert_eq!(jsonnum::as_u64(&serde_json::from_str::<Value>("1e3").unwrap()), None);

    // `to_u64` is the Python `int()` answer for non-negative counters.
    for (text, expected) in [
        ("1.0", Some(1u64)),
        ("1.9", Some(1)),
        ("-0.5", Some(0)),
        ("1e3", Some(1000)),
        ("0", Some(0)),
        ("-0", Some(0)),
        ("-1", None),
        ("1e309", None),
        ("18446744073709551615", Some(u64::MAX)),
        ("18446744073709551616", None),
        ("123456789012345678901234567890", None),
    ] {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(jsonnum::to_u64(&value), expected, "jsonnum::to_u64({text})");
    }
    assert_eq!(jsonnum::to_u64(&json!(true)), Some(1));
    assert_eq!(jsonnum::to_u64(&json!(" 12 ")), Some(12));
    assert_eq!(jsonnum::to_u64(&json!("1.5")), None);
    assert_eq!(jsonnum::to_u64(&json!(null)), None);
}
