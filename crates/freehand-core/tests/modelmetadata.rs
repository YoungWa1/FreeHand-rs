//! Behavioural parity for `freehand_core::modelmetadata` against upstream `modelmetadata.py` (FreeHand 0.1.3).
//!
//! Every expectation in `fixtures/modelmetadata_expected.json` was produced by *running* the Python module; see
//! `tests/gen_modelmetadata_expected.py` (regenerate with
//! `E:/Agent/.py-embed/python.exe crates/freehand-core/tests/gen_modelmetadata_expected.py`). The fixture also pins
//! the SHA-256 of the vendored snapshot, so the Rust port cannot keep passing after the data file drifts.
//!
//! Mapping to upstream tests:
//! * `test_model_metadata.test_catalog_conflicts_are_conservative_deterministic_and_exact_ids_win`, test_model_metadata.test_malformed_catalog_fields_and_private_fields_do_not_escape, test_model_metadata.test_bundle_is_shipped_as_package_data_and_contains_only_valid_metadata, test_model_metadata.test_bundle_lookup_returns_independent_values_and_missing_snapshot_is_optional — `build` conflicts/aliases,
//!   invalid limits, malformed/private fields, bundled snapshot, independent lookup;
//! * `test_model_efforts.use_kimi` — `effort_levels` table, `build_efforts` per-service levels and same-host
//!   intersection, `efforts` lookup order, `""` vs `None`, bundled `efforts`.

use std::sync::OnceLock;

use freehand_core::modelmetadata::{
    build, build_efforts, bundled, bundled_efforts, capabilities, clean, clean_efforts, effort_levels, efforts,
    from_document, from_path, hostname_of, lookup, DEFAULT_EFFORTS, HOST_PROVIDERS, LEVELS, LIMITS,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

fn fixture() -> &'static Value {
    static FIXTURE: OnceLock<Value> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        serde_json::from_str(include_str!("fixtures/modelmetadata_expected.json"))
            .expect("the generated fixture is valid JSON")
    })
}

/// A named array of cases in the fixture.
fn cases(name: &str) -> &'static Vec<Value> {
    fixture()[name]
        .as_array()
        .unwrap_or_else(|| panic!("fixture has no `{name}` array"))
}

fn object(value: &Value) -> &Map<String, Value> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("expected a JSON object, got {value}"))
}

fn as_value(map: Map<String, Value>) -> Value {
    Value::Object(map)
}

fn expected_optional_levels(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(levels) => Some(levels.clone()),
        other => panic!("expected a string or null, got {other}"),
    }
}

fn expected_optional_list(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::Null => None,
        Value::Array(items) => Some(
            items
                .iter()
                .map(|item| item.as_str().expect("level names are strings").to_string())
                .collect(),
        ),
        other => panic!("expected an array or null, got {other}"),
    }
}

#[test]
fn the_vendored_snapshot_is_the_exact_file_the_fixture_was_generated_from() {
    let source = fixture()["source"].as_str().expect("fixture names its source");
    assert!(
        source.contains("modelmetadata.py"),
        "unexpected fixture source: {source}"
    );
    assert!(source.contains("7b0523e"), "unexpected fixture source: {source}");

    let bytes = include_bytes!("../data/model-metadata.json");
    let bundled_fixture = &fixture()["bundled"];
    assert_eq!(
        format!("{:x}", Sha256::digest(bytes)),
        bundled_fixture["snapshot_sha256"].as_str().unwrap(),
        "crates/freehand-core/data/model-metadata.json differs from the upstream snapshot"
    );
    assert_eq!(
        bytes.len() as u64,
        bundled_fixture["snapshot_bytes"].as_u64().unwrap(),
        "snapshot size changed"
    );
}

#[test]
fn constants_match_upstream() {
    assert_eq!(LIMITS, ["context_window", "max_output_tokens"]);
    assert_eq!(LEVELS, ["none", "low", "medium", "high", "xhigh", "max"]);
    assert_eq!(DEFAULT_EFFORTS, ["low", "medium", "high", "xhigh", "max"]);
    // Order-sensitive and deliberately containing duplicate hosts (`modelmetadata.HOST_PROVIDERS`).
    assert_eq!(HOST_PROVIDERS.len(), 13);
    assert_eq!(HOST_PROVIDERS[0], ("api.openai.com", "openai"));
    assert_eq!(HOST_PROVIDERS[8], ("openai.azure.com", "azure"));
    assert_eq!(HOST_PROVIDERS[9], ("services.ai.azure.com", "azure-cognitive-services"));
    assert_eq!(HOST_PROVIDERS[10], ("services.ai.azure.com", "azure"));
    assert_eq!(HOST_PROVIDERS[11], ("aiplatform.googleapis.com", "google-vertex"));
    assert_eq!(
        HOST_PROVIDERS[12],
        ("aiplatform.googleapis.com", "google-vertex-anthropic")
    );
}

#[test]
fn clean_keeps_only_well_formed_public_fields() {
    for case in cases("clean") {
        let value = &case["value"];
        assert_eq!(as_value(clean(value)), case["expected"], "clean({value})");
    }
}

#[test]
fn clean_writes_fields_in_upstream_order_and_sorts_modalities() {
    // `type(x) is bool` is not `type(x) is int`, even though `bool` subclasses `int` in Python.
    let value = serde_json::json!({
        "reasoning": true,
        "input_modalities": ["text", "image", "text"],
        "max_output_tokens": 32000,
        "context_window": 200000,
        "api_key": "private",
        "cost": {"input": 1.0},
        "output": 7,
    });
    let cleaned = clean(&value);
    let keys: Vec<&str> = cleaned.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["context_window", "max_output_tokens", "input_modalities", "reasoning"]
    );
    assert_eq!(cleaned["input_modalities"], serde_json::json!(["image", "text"]));
    assert_eq!(cleaned.len(), 4, "private fields must not escape: {cleaned:?}");

    // A non-dict input is `{}`, not an error.
    assert!(clean(&Value::Null).is_empty());
    assert!(clean(&serde_json::json!([1, 2])).is_empty());
}

#[test]
fn capabilities_lifts_limit_modalities_and_reasoning() {
    for case in cases("capabilities") {
        let info = object(&case["value"]);
        assert_eq!(
            as_value(capabilities(info)),
            case["expected"],
            "capabilities({})",
            case["value"]
        );
    }
}

#[test]
fn build_is_conservative_deterministic_and_exact_ids_win() {
    for (name, section) in object(&fixture()["build"]) {
        let catalog = object(&section["catalog"]);
        let built = build(catalog);
        assert_eq!(as_value(built.clone()), section["expected"], "build case `{name}`");
        // `build` ends each entry with `clean(merged)`, so every value is already normalised.
        for (model, value) in &built {
            assert_eq!(
                value,
                &Value::Object(clean(value)),
                "build case `{name}` left `{model}` unnormalised"
            );
        }
    }

    // Reversing the catalog order must not change `build` (`test_model_metadata.test_catalog_conflicts_are_conservative_deterministic_and_exact_ids_win`).
    let catalog = object(&fixture()["build"]["upstream_conflicts"]["catalog"]);
    let reversed: Map<String, Value> = catalog.iter().rev().map(|(k, v)| (k.clone(), v.clone())).collect();
    assert_eq!(build(catalog), build(&reversed));
}

#[test]
fn effort_levels_match_the_upstream_table() {
    for case in cases("effort_levels") {
        let expected = expected_optional_levels(&case["expected"]);
        assert_eq!(
            effort_levels(Some(&case["options"])),
            expected,
            "effort_levels({})",
            case["options"]
        );
    }
    // `None` (no field) is unknown just like a non-list.
    assert_eq!(effort_levels(None), None);
}

#[test]
fn clean_efforts_keeps_only_known_levels() {
    for case in cases("clean_efforts") {
        assert_eq!(
            as_value(clean_efforts(Some(&case["value"]))),
            case["expected"],
            "clean_efforts({})",
            case["value"]
        );
    }
    assert!(clean_efforts(None).is_empty());
}

#[test]
fn build_efforts_keys_services_by_api_host_or_provider_name() {
    for (name, section) in object(&fixture()["build_efforts"]) {
        let catalog = object(&section["catalog"]);
        assert_eq!(
            as_value(build_efforts(catalog)),
            section["expected"],
            "build_efforts case `{name}`"
        );
    }
}

#[test]
fn efforts_tries_services_and_name_candidates_in_order() {
    for case in cases("efforts") {
        let tables: Vec<Map<String, Value>> = case["tables"]
            .as_array()
            .expect("tables is an array")
            .iter()
            .map(|table| object(table).clone())
            .collect();
        let references: Vec<&Map<String, Value>> = tables.iter().collect();
        let api_base = case["api_base"].as_str();
        let model = case["model"].as_str().unwrap();
        assert_eq!(
            efforts(&references, api_base, model),
            expected_optional_list(&case["expected"]),
            "efforts({api_base:?}, {model})"
        );
    }

    // The distinction that matters to callers: "cannot be set" is `[]`, "unknown service/model" is `None`.
    let table = serde_json::json!({"api.anthropic.com": {"claude-x": ""}});
    let table = object(&table);
    assert_eq!(
        efforts(&[table], Some("https://api.anthropic.com"), "claude-x"),
        Some(Vec::new())
    );
    assert_eq!(efforts(&[table], Some("http://127.0.0.1:4000/v1"), "claude-x"), None);
}

#[test]
fn hostname_of_matches_urllib_parse() {
    for case in cases("hostnames") {
        let api_base = case["api_base"].as_str().unwrap_or("");
        let got = hostname_of(api_base);
        let expected = case["expected"].as_str().map(str::to_string);
        assert_eq!(got, expected, "hostname_of({:?})", case["api_base"]);
    }
}

#[test]
fn the_bundled_snapshot_has_the_documented_models_and_levels() {
    let section = &fixture()["bundled"];
    let count = section["count"].as_u64().unwrap();
    assert!(count > 3900, "upstream ships > 3900 models, fixture says {count}");
    assert_eq!(bundled().len() as u64, count);

    for (model, value) in bundled() {
        assert_eq!(
            value,
            &Value::Object(clean(value)),
            "bundled model `{model}` is not clean"
        );
    }

    for (model, expected) in object(&section["lookups"]) {
        assert_eq!(
            as_value(lookup(model)),
            *expected,
            "lookup({model:?}) disagrees with the upstream snapshot"
        );
    }
    assert!(lookup("not-a-real-model-123").is_empty());

    for model in section["wanted_present"].as_array().unwrap() {
        let model = model.as_str().unwrap();
        assert!(
            bundled().contains_key(model),
            "the fixture saw upstream model `{model}` but the vendored snapshot does not have it"
        );
    }

    assert_eq!(
        bundled_efforts().len() as u64,
        section["efforts_services"].as_u64().unwrap()
    );
    for lookup_case in section["efforts_lookups"].as_array().unwrap() {
        let api_base = lookup_case["api_base"].as_str().unwrap();
        let model = lookup_case["model"].as_str().unwrap();
        assert_eq!(
            efforts(&[bundled_efforts()], Some(api_base), model),
            expected_optional_list(&lookup_case["expected"]),
            "bundled efforts({api_base:?}, {model:?})"
        );
    }
    for lookup_case in section["real_efforts_lookups"].as_array().unwrap() {
        let api_base = lookup_case["api_base"].as_str().unwrap();
        let model = lookup_case["model"].as_str().unwrap();
        assert_eq!(
            efforts(&[bundled_efforts()], Some(api_base), model),
            expected_optional_list(&lookup_case["expected"]),
            "bundled efforts({api_base:?}, {model:?})"
        );
    }
    for (service, expected) in object(&section["sample_efforts_tables"]) {
        assert_eq!(
            bundled_efforts()
                .get(service)
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new())),
            *expected,
            "bundled_efforts()[{service:?}]"
        );
    }
}

#[test]
fn lookup_returns_an_independent_copy() {
    let mut first = lookup("gpt-5");
    assert_eq!(first["context_window"], serde_json::json!(400000));
    first.insert("reasoning".to_string(), Value::String("changed".to_string()));
    first.insert("input_modalities".to_string(), serde_json::json!(["audio"]));
    assert_eq!(lookup("gpt-5")["reasoning"], Value::Bool(true));
    assert_eq!(
        lookup("gpt-5")["input_modalities"],
        serde_json::json!(["image", "text"])
    );
    // The cached map itself must not have been touched either.
    assert_eq!(bundled()["gpt-5"]["reasoning"], Value::Bool(true));
}

#[test]
fn from_document_parses_models_and_efforts_like_the_readers_do() {
    let text = r#"{
        "models": {
            "coder": {"context_window": 96000, "max_output_tokens": 12000,
                      "input_modalities": ["text", "image"], "reasoning": true, "api_key": "omit"},
            "private": {"context_window": 0, "api_key": "omit"}
        },
        "efforts": {"api.example.com": {"coder": "low high", "bad": "loud"}, "broken": 3}
    }"#;
    let (models, efforts_table) = from_document(text);
    assert_eq!(
        models["coder"],
        serde_json::json!({
            "context_window": 96000, "max_output_tokens": 12000,
            "input_modalities": ["image", "text"], "reasoning": true,
        })
    );
    assert_eq!(models["private"], serde_json::json!({}));
    assert_eq!(
        as_value(efforts_table),
        serde_json::json!({"api.example.com": {"coder": "low high"}})
    );
}

#[test]
fn missing_or_broken_snapshots_degrade_to_empty_tables() {
    for text in [
        "",
        "not json",
        "[]",
        "null",
        "{\"models\": 3, \"efforts\": []}",
        "{ oops",
    ] {
        assert_eq!(from_document(text), (Map::new(), Map::new()), "from_document({text:?})");
    }

    let directory = std::env::temp_dir().join(format!(
        "freehand-modelmetadata-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let missing = directory.join("does-not-exist.json");
    assert_eq!(from_path(&missing), (Map::new(), Map::new()));

    let broken = directory.join("broken.json");
    std::fs::write(&broken, b"{\"models\": {").unwrap();
    assert_eq!(from_path(&broken), (Map::new(), Map::new()));

    let good = directory.join("good.json");
    std::fs::write(&good, br#"{"models": {"m": {"context_window": 42}}}"#).unwrap();
    let (models, efforts_table) = from_path(&good);
    assert_eq!(models["m"], serde_json::json!({"context_window": 42}));
    assert!(efforts_table.is_empty());

    std::fs::remove_dir_all(&directory).unwrap();
}
