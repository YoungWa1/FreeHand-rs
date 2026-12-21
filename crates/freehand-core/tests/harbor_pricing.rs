//! Harbor pricing, upstream 0.1.6 semantics.
//!
//! Upstream 0.1.6 (`integrations/harbor.py`) stopped pinning Harbor's flat `pricing_per_token`
//! (`$10 / $1 / $50` per million tokens): `_config` now leaves `pricing_per_token` at its default `None` unless the
//! caller overrides it, so `agent.Agent.account` prices each call with the model-specific built-in table (long-context
//! tier included). A model with no built-in price and no service-reported cost records `meta.cost_usd = 0.0` with
//! `meta.cost_known = False`; Harbor's `_refresh` then reports `ctx.cost_usd = None` instead of a misleading zero.
//!
//! Expected values come from `tests/fixtures/harbor_cost.json`. Nothing here hand-writes a cost: the fixture carries
//! the exact IEEE-754 bit patterns of the rounded doubles upstream records.

use std::path::PathBuf;

use freehand_core::pricing::{
    harbor_cost, round6, table_cost, Cost, Usage, HARBOR, HARBOR_CACHED_INPUT, HARBOR_CACHE_WRITE, HARBOR_INPUT,
    HARBOR_OUTPUT, LONG_CONTEXT_ABOVE, PRICING,
};
use serde_json::{Map, Value};

fn fixture() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/harbor_cost.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (run the generator that drives upstream Agent.account)",
            path.display()
        )
    });
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", path.display()))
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

/// `struct.pack("<d", x).hex()`: little-endian bytes, restored to the exact bit pattern.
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

fn number(value: &Value, key: &str, what: &str) -> u64 {
    value
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("{what}.{key} must be an unsigned integer"))
}

fn usage_of(value: &Value, what: &str) -> Usage {
    let usage = object(
        value.get("usage").unwrap_or_else(|| panic!("{what}.usage")),
        &format!("{what}.usage"),
    );
    let get = |key: &str| {
        usage
            .get(key)
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("{what}.usage.{key}"))
    };
    Usage {
        input: get("input"),
        cached: get("cached"),
        written: get("written"),
        output: get("output"),
    }
}

fn reported_cost(entry: &Value) -> Option<f64> {
    entry.get("reported_cost_usd").and_then(Value::as_f64)
}

fn model_of<'a>(entry: &'a Value, what: &str) -> &'a str {
    entry
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{what}.model must be a string"))
}

fn case<'a>(doc: &'a Value, list: &str, name: &str) -> &'a Value {
    array(doc.get(list).unwrap_or_else(|| panic!("missing {list}")), list)
        .iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("{list} has no case {name}"))
}

fn harbor_case<'a>(doc: &'a Value, name: &str) -> &'a Value {
    case(doc, "harbor_cases", name)
}

#[test]
fn legacy_harbor_constants_remain_at_their_v0_1_5_values() {
    let doc = fixture();
    let prices = object(
        doc.get("legacy_flat_pricing_v0_1_5").unwrap(),
        "legacy_flat_pricing_v0_1_5",
    );
    // Kept for source compatibility with the crate's re-exports. 0.1.6 Harbor no longer bills with them.
    assert_eq!(
        HARBOR_INPUT.to_bits(),
        float_bits(&prices["input"], "legacy_flat_pricing.input")
    );
    assert_eq!(
        HARBOR_CACHED_INPUT.to_bits(),
        float_bits(&prices["cached_input"], "legacy_flat_pricing.cached_input")
    );
    assert_eq!(
        HARBOR_OUTPUT.to_bits(),
        float_bits(&prices["output"], "legacy_flat_pricing.output")
    );
    assert_eq!(HARBOR_CACHE_WRITE.to_bits(), HARBOR_INPUT.to_bits());
    assert!(HARBOR.long.is_none());

    // The removal is behavioural too: 300k gpt-6-astra input is $6 at the model's long tier, not $3 at the old flat
    // rate ($10/M) and not any other pinned rate.
    let long = Usage {
        input: 300_000,
        ..Usage::default()
    };
    let cost = harbor_cost("gpt-6-astra", &long, None);
    assert_eq!(round6(cost.usd), 6.0);
    assert_ne!(round6(cost.usd), 3.0, "must not use the legacy $10/M flat rate");
}

#[test]
fn harbor_cases_match_upstream_field_by_field() {
    let doc = fixture();
    let cases = array(doc.get("harbor_cases").unwrap(), "harbor_cases");
    assert!(
        cases.len() >= 7,
        "the fixture must cover model, long, unknown and reported-cost cases"
    );
    for entry in cases {
        let name = entry["name"].as_str().unwrap();
        let model = model_of(entry, name);
        let usage = usage_of(entry, name);
        let cost = harbor_cost(model, &usage, reported_cost(entry));

        assert_eq!(cost.known, entry["cost_known"].as_bool().unwrap(), "{name}.cost_known");
        if cost.known {
            let expected = float_bits(&entry["cost_usd"], name);
            assert_eq!(
                round6(cost.usd).to_bits(),
                expected,
                "{name}: ${} != upstream {}",
                round6(cost.usd),
                entry["cost_usd"]["repr"].as_str().unwrap_or("?")
            );
        } else {
            // Unknown cost: the runtime's running total stays at 0.0 while meta.cost_known is false; Harbor's
            // _refresh replaces cost_usd with None.
            assert!(
                entry["cost_usd"].is_null(),
                "{name}: unknown cost must report null cost_usd"
            );
            let meta = float_bits(&entry["meta_cost_usd"], &format!("{name}.meta_cost_usd"));
            assert_eq!(cost.usd.to_bits(), meta, "{name}: runtime meta cost stays 0.0");
        }

        // The token totals upstream accumulated for this single call.
        assert_eq!(usage.input, number(entry, "input_tokens", name), "{name}.input_tokens");
        assert_eq!(
            usage.cached,
            number(entry, "cached_tokens", name),
            "{name}.cached_tokens"
        );
        assert_eq!(
            usage.written,
            number(entry, "cache_write_tokens", name),
            "{name}.cache_write_tokens"
        );
        assert_eq!(
            usage.output,
            number(entry, "output_tokens", name),
            "{name}.output_tokens"
        );
        assert_eq!(
            usage.plain(),
            entry["input_tokens"].as_u64().unwrap()
                - entry["cached_tokens"].as_u64().unwrap()
                - entry["cache_write_tokens"].as_u64().unwrap()
        );
    }
}

#[test]
fn harbor_bills_model_specific_rates_including_cache_writes() {
    let doc = fixture();
    let entry = harbor_case(&doc, "model_rates_include_cache_writes");
    let usage = usage_of(entry, "model_rates_include_cache_writes");
    // claude-opus-5-5: 5000 plain * $4/M + 80000 cached * $0.20/M + 15000 written * $5/M + 2000 out * $20/M = 0.151
    let cost = harbor_cost("claude-opus-5-5", &usage, reported_cost(entry));
    assert!(cost.known);
    assert_eq!(round6(cost.usd), 0.151);
    // The service-reported $1 is ignored when the model has a built-in price.
    assert_eq!(reported_cost(entry), Some(1.0));
    assert_eq!(
        round6(cost.usd).to_bits(),
        float_bits(&entry["cost_usd"], "model_rates_include_cache_writes")
    );

    // Cache writes bill at each model's own cache_write rate ($5/M), never the legacy flat input fallback ($4/M).
    let per_million_4 = 4.0 / 1e6;
    assert_ne!(
        round6(cost.usd),
        round6(5000.0 * per_million_4 + 80000.0 * (0.20 / 1e6) + 15000.0 * per_million_4 + 2000.0 * (20.0 / 1e6))
    );
}

#[test]
fn harbor_applies_the_long_context_tier_to_the_whole_request() {
    let doc = fixture();
    let above = doc["source"]["long_context_above"].as_u64().unwrap();
    assert_eq!(above, LONG_CONTEXT_ABOVE);

    for name in [
        "long_context_prices_apply_to_the_whole_request",
        "over_long_threshold_with_cache",
    ] {
        let entry = harbor_case(&doc, name);
        let model = model_of(entry, name);
        let usage = usage_of(entry, name);
        assert!(usage.input > above, "{name}: fixture must actually exceed {above}");
        let cost = harbor_cost(model, &usage, reported_cost(entry));
        assert!(cost.known);
        assert_eq!(
            round6(cost.usd).to_bits(),
            float_bits(&entry["cost_usd"], name),
            "{name}: upstream agrees"
        );
    }

    // At the threshold itself nothing is upgraded, matching `inp > long_above` upstream.
    let at = harbor_case(&doc, "exactly_at_long_threshold");
    let usage = usage_of(at, "exactly_at_long_threshold");
    assert_eq!(usage.input, above);
    assert_eq!(harbor_cost("gpt-6-astra", &usage, None).usd, 2.72);
}

#[test]
fn harbor_unpriced_models_distinguish_unknown_from_reported_zero() {
    let doc = fixture();

    let unknown = harbor_case(&doc, "unpriced_model_unknown_cost");
    let usage = usage_of(unknown, "unpriced_model_unknown_cost");
    assert_eq!(
        harbor_cost(model_of(unknown, "unpriced_model_unknown_cost"), &usage, None),
        Cost { usd: 0.0, known: false }
    );

    for (name, expected) in [
        ("unpriced_model_reported_zero", 0.0),
        ("unpriced_model_reported_cost", 0.42),
    ] {
        let entry = harbor_case(&doc, name);
        let usage = usage_of(entry, name);
        let cost = harbor_cost(model_of(entry, name), &usage, reported_cost(entry));
        assert_eq!(
            cost,
            Cost {
                usd: expected,
                known: true
            },
            "{name}"
        );
        assert_eq!(
            round6(cost.usd).to_bits(),
            float_bits(&entry["cost_usd"], name),
            "{name}: upstream agrees"
        );
    }
}

#[test]
fn ordinary_models_still_use_their_long_tier() {
    let doc = fixture();
    for name in ["table_base", "table_long"] {
        let entry = case(&doc, "table_cases", name);
        let model = entry["model"].as_str().unwrap();
        let usage = usage_of(entry, name);
        let cost = table_cost(model, &usage).unwrap_or_else(|| panic!("{name}: {model} must have a built-in price"));
        assert!(cost.known);
        assert_eq!(
            round6(cost.usd).to_bits(),
            float_bits(&entry["cost_usd"], name),
            "{name}: built-in table cost must be unchanged"
        );
    }

    // gpt-6-astra crosses 272_000 in `table_long`: $20/M instead of $10/M (2x).
    let long_usage = Usage {
        input: 400_000,
        cached: 0,
        written: 0,
        output: 0,
    };
    let long_cost = table_cost("gpt-6-astra", &long_usage).unwrap();
    assert_eq!(long_cost.usd, 8.0, "$20/M x 0.4M");

    // At the threshold itself nothing is upgraded, matching `inp > long_above` upstream.
    let at = Usage {
        input: 272_000,
        ..Usage::default()
    };
    assert_eq!(table_cost("gpt-6-astra", &at).unwrap().usd, 2.72);
    let entry = case(&doc, "table_cases", "table_at_threshold_stays_base");
    assert_eq!(
        round6(table_cost("gpt-6-astra", &usage_of(entry, "at")).unwrap().usd).to_bits(),
        float_bits(&entry["cost_usd"], "table_at_threshold_stays_base")
    );
}

#[test]
fn the_pricing_table_itself_is_untouched() {
    // Harbor must not have been smuggled into the shared table, and no existing row may move.
    assert_eq!(PRICING.len(), 52);
    assert!(PRICING.iter().all(|(name, _)| *name != "harbor"));

    let astra = PRICING.iter().find(|(name, _)| *name == "gpt-6-astra").unwrap().1;
    assert_eq!(astra.base.input, 10.0 / 1e6);
    assert_eq!(astra.base.cached_input, 1.0 / 1e6);
    assert_eq!(astra.base.cache_write, 12.5 / 1e6);
    assert_eq!(astra.base.output, 50.0 / 1e6);
    let astra_long = astra.long.expect("gpt-6-astra keeps its long tier");
    assert_eq!(astra_long.input, 20.0 / 1e6);
    assert_eq!(astra.long_above, LONG_CONTEXT_ABOVE);

    // Unknown models still fall through instead of silently borrowing the legacy Harbor rates.
    assert!(table_cost("totally-unknown-model", &Usage::default()).is_none());
    assert_eq!(
        harbor_cost("totally-unknown-model", &Usage::default(), None),
        Cost { usd: 0.0, known: false }
    );
    // The legacy constants stay distinct from the model table they replaced.
    assert_ne!(astra.base, HARBOR.base);
}
