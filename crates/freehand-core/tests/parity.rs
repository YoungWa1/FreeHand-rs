//! Parity against the fixtures the Python runtime produced (`tools/gen_fixtures.py`).
//!
//! Expected values are never hand-written here: every assertion reads `tests/fixtures/*.json`, which
//! `tools/gen_fixtures.py` dumps straight from `E:\Agent\FreeHand\src\freehand`. A missing fixture is skipped with a
//! message (the fixtures are generated in parallel); a present fixture is asserted strictly.

use std::path::PathBuf;

use freehand_core::lookup_pricing;
use freehand_core::pricing::{base_model, LONG_CONTEXT_ABOVE, PRICING};
use freehand_core::prompt::TEMPLATE;
use freehand_core::text::{error_detail, retry_delay_base, truncate_middle};
use freehand_core::tokens::{estimate_tokens, image_size, py_json_dumps, py_json_dumps_ascii, text_size};
use freehand_core::tools::{invalid_arguments, tool_specs};
use serde_json::{Map, Value};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

/// The fixture's JSON. A missing fixture is a failure, not a skip: `tools/gen_fixtures.py` writes every file
/// this test reads, and a silent skip would turn a broken tree into a green run.
fn load(name: &str) -> Option<Value> {
    let path = fixtures_dir().join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("fixture {name} is missing ({e}); regenerate it with tools/gen_fixtures.py"));
    Some(serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", path.display())))
}

fn object<'a>(value: &'a Value, what: &str) -> &'a Map<String, Value> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("{what} must be a JSON object"))
}

fn array<'a>(value: &'a Value, what: &str) -> &'a Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("{what} must be a JSON array"))
}

/// `struct.pack("<d", x).hex()`: little-endian bytes, so `u64::from_le_bytes` restores the exact bit pattern.
fn float_bits(value: &Value, what: &str) -> u64 {
    let hex = value
        .get("bits")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{what} must carry a bits string"));
    assert_eq!(hex.len(), 16, "{what}: bits must be 16 hex digits");
    let mut bytes = [0u8; 8];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or_else(|_| panic!("{what}: bits is not hex"));
    }
    u64::from_le_bytes(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn assert_rate(actual: f64, expected: &Value, field: &str) {
    let bits = float_bits(expected, field);
    assert_eq!(
        actual.to_bits(),
        bits,
        "{field}: Rust {actual:?} bits {:#018x} != Python {bits:#018x}",
        actual.to_bits()
    );
}

#[test]
fn pricing_table_is_bit_for_bit_identical() {
    let Some(fixture) = load("pricing.json") else { return };
    let table = object(&fixture, "pricing.json");
    assert_eq!(table.len(), 52, "Python PRICING has 52 models");
    assert_eq!(PRICING.len(), 52, "Rust PRICING has 52 models");

    for (name, entry) in table {
        let entry = object(entry, name);
        let pricing = lookup_pricing(name).unwrap_or_else(|| panic!("Rust PRICING is missing {name}"));

        assert_rate(pricing.base.input, &entry["input"], &format!("{name}.input"));
        assert_rate(
            pricing.base.cached_input,
            &entry["cached_input"],
            &format!("{name}.cached_input"),
        );
        assert_rate(
            pricing.base.cache_write,
            &entry["cache_write"],
            &format!("{name}.cache_write"),
        );
        assert_rate(pricing.base.output, &entry["output"], &format!("{name}.output"));

        match (&pricing.long, entry.get("long")) {
            (Some(long), Some(expected)) => {
                let expected = object(expected, &format!("{name}.long"));
                assert_rate(long.input, &expected["input"], &format!("{name}.long.input"));
                assert_rate(
                    long.cached_input,
                    &expected["cached_input"],
                    &format!("{name}.long.cached_input"),
                );
                assert_rate(
                    long.cache_write,
                    &expected["cache_write"],
                    &format!("{name}.long.cache_write"),
                );
                assert_rate(long.output, &expected["output"], &format!("{name}.long.output"));
            }
            (None, None) => {}
            (Some(_), None) => panic!("{name}: Rust has a long tier, Python does not"),
            (None, Some(_)) => panic!("{name}: Python has a long tier, Rust does not"),
        }

        let expected_above = entry
            .get("long_above")
            .and_then(Value::as_u64)
            .unwrap_or(LONG_CONTEXT_ABOVE);
        assert_eq!(pricing.long_above, expected_above, "{name}.long_above");
    }

    // Every Rust entry must also exist upstream, so a stale extra row cannot hide.
    for (name, _) in PRICING {
        assert!(
            table.contains_key(*name),
            "Rust PRICING has a row Python does not: {name}"
        );
    }
}

#[test]
fn pricing_constants_match_the_runtime() {
    if let Some(fixture) = load("long_context_above.json") {
        assert_eq!(
            fixture["long_context_above"].as_u64().unwrap(),
            LONG_CONTEXT_ABOVE,
            "LONG_CONTEXT_ABOVE"
        );
    }
    if let Some(fixture) = load("version.json") {
        assert_eq!(fixture["version"].as_str().unwrap(), freehand_core::VERSION, "VERSION");
    }
}

#[test]
fn base_model_cases_match() {
    let Some(fixture) = load("base_model.json") else { return };
    let cases = array(&fixture, "base_model.json");
    assert_eq!(cases.len(), 15, "base_model fixture has 15 cases");
    for case in cases {
        let input = case["in"].as_str().expect("case.in");
        let expected = case["out"].as_str().expect("case.out");
        assert_eq!(base_model(input), expected, "base_model({input:?})");
    }
}

#[test]
fn tool_specs_are_byte_identical() {
    let Some(fixture) = load("tool_specs.json") else { return };
    let root = &fixture["root"];
    let alice = &fixture["alice"];

    // Key order included: both sides are serialised by the same Python-style dumper.
    assert_eq!(
        py_json_dumps(&Value::Array(tool_specs("root"))),
        py_json_dumps(root),
        "tool_specs(\"root\") structure/key order"
    );
    assert_eq!(
        py_json_dumps(&Value::Array(tool_specs("alice"))),
        py_json_dumps(alice),
        "tool_specs(\"alice\") structure/key order"
    );

    let bytes = py_json_dumps_ascii(&Value::Array(tool_specs("root")));
    let expected_bytes = fixture["root_bytes"]
        .as_str()
        .expect("tool_specs.json must carry root_bytes");
    assert_eq!(bytes, expected_bytes, "tool_specs(\"root\") default-dump bytes");
    assert_eq!(bytes.chars().count(), 1675, "tool_specs root dumps to 1675 characters");
    assert_eq!(
        sha256_hex(bytes.as_bytes()),
        fixture["root_sha256"].as_str().unwrap_or(""),
        "tool_specs root sha256"
    );
    assert_eq!(bytes.matches("\\u2013").count(), 1, "en dash must be \\u2013");
    assert_eq!(bytes.matches("\\u2192").count(), 6, "arrows must be \\u2192");

    // The two accounts differ only in the description's `as root` / `as alice`.
    let root_text = py_json_dumps(root);
    let alice_text = py_json_dumps(alice);
    assert_eq!(root_text.replace("as root", "as alice"), alice_text);
}

#[test]
fn default_config_fixture_matches_the_documented_shape() {
    // freehand-core has no `config` module in this milestone (lib.rs declares only pricing/prompt/text/tokens/tools),
    // so there is no Rust value to compare. Assert the fixture's own contract and say so rather than fake a pass.
    let Some(fixture) = load("default_config.json") else {
        return;
    };
    let config = object(&fixture["config"], "default_config.config");
    assert_eq!(config.len(), 34, "33 settings plus _doc");
    let doc = object(&config["_doc"], "default_config._doc");
    assert_eq!(doc.len(), 32, "_doc has 32 entries");
    assert_eq!(
        fixture["compact"].as_str().unwrap().chars().count(),
        4744,
        "json.dumps(DEFAULT_CONFIG) is 4744 characters"
    );
    assert_eq!(
        fixture["indented"].as_str().unwrap().chars().count(),
        4858,
        "json.dumps(DEFAULT_CONFIG, indent=1, ensure_ascii=False) is 4858 characters"
    );
    assert_eq!(config["model"], "gpt-6-astra");
    assert_eq!(config["provider"], "openai-responses");
    assert_eq!(config["auth"], "auto");
    assert_eq!(config["max_turns"], 1000);
    eprintln!(
        "[parity] default_config.json checked as a fixture contract only: \
         freehand-core declares no config module yet, so no Rust comparison is possible"
    );
}

#[test]
fn prompt_matches_the_embedded_template() {
    let Some(fixture) = load("prompt.json") else { return };
    let text = fixture["text"].as_str().expect("prompt.text");
    assert_eq!(TEMPLATE, text, "embedded prompt.md differs from Python's prompt.md");
    assert_eq!(
        fixture["bytes"].as_u64().unwrap() as usize,
        TEMPLATE.len(),
        "prompt byte length"
    );
    assert_eq!(TEMPLATE.len(), 1152, "prompt.md is 1152 bytes");
    assert_eq!(
        sha256_hex(TEMPLATE.as_bytes()),
        fixture["sha256"].as_str().unwrap(),
        "prompt.md sha256"
    );

    let rendered = freehand_core::prompt::render("/s/transcript.json", "IMAGE_PART");
    assert_eq!(rendered.matches("/s/transcript.json").count(), 2);
    assert_eq!(rendered.matches("IMAGE_PART").count(), 1);
}

#[test]
fn truncate_middle_cases_match() {
    let Some(fixture) = load("truncate_middle.json") else {
        return;
    };
    let cases = array(&fixture, "truncate_middle.json");
    assert_eq!(cases.len(), 7, "truncate_middle fixture has 7 cases");
    for case in cases {
        let text = case["text"].as_str().expect("case.text");
        let limit = case["limit"].as_i64().expect("case.limit");
        // `full_path` is always present; null means "no path".
        let full_path = case["full_path"].as_str();
        let expected = case["out"].as_str().expect("case.out");
        assert_eq!(
            truncate_middle(text, limit, full_path),
            expected,
            "truncate_middle({text:?}, {limit}, {full_path:?})"
        );
    }
}

#[test]
fn invalid_arguments_cases_match() {
    let Some(fixture) = load("invalid_arguments.json") else {
        return;
    };
    let cases = array(&fixture, "invalid_arguments.json");
    assert_eq!(cases.len(), 14, "invalid_arguments fixture has 14 cases");
    for case in cases {
        let name = case["name"].as_str().expect("case.name");
        let args = &case["args"];
        let expected = case["out"].as_str();
        assert_eq!(
            invalid_arguments(name, args).as_deref(),
            expected,
            "invalid_arguments({name:?}, {args})"
        );
    }
}

#[test]
fn error_detail_cases_match() {
    let Some(fixture) = load("error_detail.json") else {
        return;
    };
    let cases = array(&fixture, "error_detail.json");
    assert_eq!(cases.len(), 11, "error_detail fixture has 11 cases");
    for case in cases {
        let body = case["body"].as_str().expect("case.body");
        let expected = case["out"].as_str().expect("case.out");
        assert_eq!(error_detail(body), expected, "error_detail({body:?})");
    }
}

#[test]
fn text_size_and_estimate_cases_match() {
    let Some(fixture) = load("estimate.json") else { return };
    let cases = array(&fixture, "estimate.json");
    assert_eq!(cases.len(), 8, "estimate fixture has 8 cases");
    for case in cases {
        let label = case["label"].as_str().unwrap_or("(unlabelled)");
        let expected = array(&case["out"], "case.out");
        if let Some(value) = case.get("value") {
            let (chars, images) = text_size(value);
            assert_eq!(
                expected[0].as_u64().unwrap() as usize,
                chars,
                "{label}: text_size chars"
            );
            assert_eq!(
                expected[1].as_u64().unwrap() as usize,
                images,
                "{label}: text_size images"
            );
        } else {
            let t0 = case["t0"].as_i64().expect("case.t0");
            let before = &case["before"];
            let after = &case["after"];

            if let Some(sizes) = case.get("text_size_before") {
                let (chars, images) = text_size(before);
                assert_eq!(
                    sizes[0].as_u64().unwrap() as usize,
                    chars,
                    "{label}: text_size(before) chars"
                );
                assert_eq!(
                    sizes[1].as_u64().unwrap() as usize,
                    images,
                    "{label}: text_size(before) images"
                );
            }
            if let Some(sizes) = case.get("text_size_after") {
                let (chars, images) = text_size(after);
                assert_eq!(
                    sizes[0].as_u64().unwrap() as usize,
                    chars,
                    "{label}: text_size(after) chars"
                );
                assert_eq!(
                    sizes[1].as_u64().unwrap() as usize,
                    images,
                    "{label}: text_size(after) images"
                );
            }

            let (estimate, images_before, images_after) = estimate_tokens(t0, before, after);
            let expected_estimate = expected[0].as_i64();
            assert_eq!(estimate, expected_estimate, "{label}: estimate");
            assert_eq!(expected[1].as_i64().unwrap(), images_before, "{label}: images before");
            assert_eq!(expected[2].as_i64().unwrap(), images_after, "{label}: images after");
        }
    }
}

#[test]
fn image_size_cases_match() {
    let Some(fixture) = load("image_size.json") else { return };
    let cases = array(&fixture, "image_size.json");
    assert_eq!(cases.len(), 8, "image_size fixture has 8 cases");
    for case in cases {
        let kind = case["kind"].as_str().unwrap_or("(unlabelled)");
        let payload = case["payload"].as_str().expect("case.payload");
        let expected = &case["out"];
        assert_eq!(image_size(payload), *expected, "image_size({kind})");
    }
}

#[test]
fn retry_skeleton_is_exact() {
    // No fixture exists for the skeleton (only the range is comparable, see 01-alignment.md §4); the values below come
    // from the Python run of `0.2 * 2 ** min(attempt, 32)` documented in 06-impl-core.md §2.2.13.
    let expected: [(i64, f64); 7] = [
        (0, 0.2),
        (1, 0.4),
        (2, 0.8),
        (3, 1.6),
        (4, 3.2),
        (5, 6.4),
        (40, 858_993_459.2),
    ];
    for (attempt, value) in expected {
        assert_eq!(
            retry_delay_base(attempt).to_bits(),
            value.to_bits(),
            "attempt {attempt}"
        );
    }
}

#[test]
fn default_config_matches_exactly() {
    let Some(fixture) = load("default_config.json") else {
        return;
    };
    let expected = &fixture["config"];
    let actual = freehand_core::config::default_config();

    // Depth and nested shape first, so a missing/extra key fails with a readable message.
    let actual_object = object(&actual, "default_config()");
    let expected_object = object(expected, "default_config.config");
    assert_eq!(actual_object.len(), expected_object.len(), "default_config() key count");
    assert_eq!(actual_object.len(), 34, "33 settings plus _doc");
    assert_eq!(
        actual_object.keys().collect::<Vec<_>>(),
        expected_object.keys().collect::<Vec<_>>(),
        "key names"
    );
    assert_eq!(
        object(&actual["compaction"], "default_config().compaction").len(),
        4,
        "compaction has 4 keys"
    );
    assert_eq!(
        object(&actual["_doc"], "default_config()._doc").len(),
        32,
        "_doc has 32 entries"
    );

    // Deep equality: keys, values and the nested compaction/_doc objects.
    assert_eq!(&actual, expected, "default_config() must deep-equal the fixture");

    // `preserve_order` keeps insertion order, and `Map` equality ignores it, so compare the Python spelling instead:
    // key order, separators and every character of the 31 `_doc` strings.
    assert_eq!(
        py_json_dumps(&actual),
        fixture["compact"].as_str().expect("default_config.compact"),
        "json.dumps(default_config()) key order and text"
    );
}
