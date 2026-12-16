//! Helpers shared by the provider integration tests.
//!
//! Only helpers whose bodies were byte-for-byte identical in every file that had them live here; the variants that
//! differ by a message or by argument names stay in their own test file.

#![allow(dead_code)] // each test binary sees the whole module but only calls part of it

use serde_json::Value;

/// Compare field by field and check key order at every level, naming the one path that differs.
pub fn assert_same(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Object(a), Value::Object(b)) => {
            let a_keys: Vec<_> = a.keys().collect();
            let b_keys: Vec<_> = b.keys().collect();
            assert_eq!(a_keys, b_keys, "keys or their order differ at {path}");
            for (key, expected_value) in b {
                assert_same(&a[key], expected_value, &format!("{path}.{key}"));
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "array length differs at {path}");
            for (i, (actual_value, expected_value)) in a.iter().zip(b).enumerate() {
                assert_same(actual_value, expected_value, &format!("{path}[{i}]"));
            }
        }
        _ => assert_eq!(actual, expected, "value differs at {path}"),
    }
}

/// Look up a named case in a fixture file.
pub fn case<'a>(fixtures: &'a Value, name: &str) -> &'a Value {
    fixtures["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("fixture case {name}"))
}

/// Case-insensitive lookup of one header value.
pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}
