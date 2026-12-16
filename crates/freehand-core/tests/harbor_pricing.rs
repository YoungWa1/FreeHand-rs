//! A-M3-12: harbor's flat pricing.
//!
//! Source of truth is the Python runtime, not the ticket text:
//! - `harbor.FreehandAgent._config` pins `pricing_per_token={"input": 1e-5, "cached_input": 1e-6, "output": 5e-5}`,
//!   i.e. `$10 / $1 / $50` per million tokens (the ticket's numbers, confirmed against source).
//! - `agent.Agent.call_model` only picks a "long" tier when `pr.get("long")` is truthy; harbor's dict has no such key,
//!   so the threshold is never read and even a 2M-token request is billed flat.
//! - `agent.Agent.call_model` sets `cost_known = False` only when there is no price list *and* no reported cost;
//!   with harbor's pinned dict the `if pr:` arm always wins, so `cost_known` is always `true`.
//!
//! Expected values come from `tests/fixtures/harbor_cost.json`, produced by driving the upstream
//! `Agent.account()` (see the fixture's `source` block). Nothing here hand-writes a cost.

use std::path::PathBuf;

use freehand_core::pricing::{
    harbor_cost, table_cost, Cost, Rates, Usage, HARBOR, HARBOR_CACHED_INPUT, HARBOR_CACHE_WRITE, HARBOR_INPUT,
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

fn case<'a>(doc: &'a Value, list: &str, name: &str) -> &'a Value {
    array(doc.get(list).unwrap_or_else(|| panic!("missing {list}")), list)
        .iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("{list} has no case {name}"))
}

fn harbor_case<'a>(doc: &'a Value, name: &str) -> &'a Value {
    case(doc, "harbor_cases", name)
}

fn rates() -> Rates {
    HARBOR.base
}

#[test]
fn harbor_rates_are_the_python_literals() {
    let doc = fixture();
    let prices = object(doc.get("pricing_per_token").unwrap(), "pricing_per_token");

    // `$10 / $1 / $50` per million, quoted as per-token doubles, mirroring `harbor.FreehandAgent._config` key for key.
    assert_eq!(
        rates().input.to_bits(),
        float_bits(&prices["input"], "pricing_per_token.input"),
        "input rate must be the harbour literal"
    );
    assert_eq!(
        rates().cached_input.to_bits(),
        float_bits(&prices["cached_input"], "pricing_per_token.cached_input")
    );
    assert_eq!(
        rates().output.to_bits(),
        float_bits(&prices["output"], "pricing_per_token.output")
    );

    // Values a human can check, independently of the fixture.
    assert_eq!(HARBOR_INPUT, 10.0 / 1e6);
    assert_eq!(HARBOR_CACHED_INPUT, 1.0 / 1e6);
    assert_eq!(HARBOR_OUTPUT, 50.0 / 1e6);

    // Harbor's dict has no `cache_write`; `agent.Agent.sending` falls back to the input rate.
    assert!(
        !prices.contains_key("cache_write"),
        "harbor.py must not pin a cache_write rate"
    );
    assert_eq!(HARBOR_CACHE_WRITE.to_bits(), HARBOR_INPUT.to_bits());
    assert_eq!(rates().cache_write.to_bits(), rates().input.to_bits());
}

#[test]
fn harbor_charges_ten_one_and_fifty_per_million() {
    let doc = fixture();
    for (name, field, expected) in [
        ("input_1m", "input", 10.0),
        ("cached_1m", "cached", 1.0),
        ("output_1m", "output", 50.0),
    ] {
        let entry = harbor_case(&doc, name);
        let usage = usage_of(entry, name);
        let cost = harbor_cost(&usage);
        assert_eq!(
            cost.usd, expected,
            "{name}: one million {field} tokens must cost ${expected}"
        );
        assert_eq!(
            cost.usd.to_bits(),
            float_bits(&entry["cost_usd"], name),
            "{name}: must equal what upstream billed"
        );
        assert_eq!(usage.written, 0, "sanity: {name} leaves written at zero");
    }
}

#[test]
fn harbor_ignores_the_long_context_tier() {
    let doc = fixture();
    let above = doc["source"]["long_context_above"].as_u64().unwrap();
    assert_eq!(above, LONG_CONTEXT_ABOVE);
    assert!(HARBOR.long.is_none(), "harbor must not define a long tier");
    assert_eq!(
        HARBOR.long_above, LONG_CONTEXT_ABOVE,
        "the (inert) threshold is still recorded"
    );

    for name in [
        "over_long_threshold",
        "far_over_long_threshold",
        "just_over_long_threshold",
    ] {
        let entry = harbor_case(&doc, name);
        let usage = usage_of(entry, name);
        assert!(usage.input > above, "{name}: fixture must actually exceed {above}");
        let cost = harbor_cost(&usage);
        // Flat formula, spelled out: any long-context tier would multiply this by 2x or more.
        let flat = usage.plain() as f64 * HARBOR_INPUT
            + usage.cached as f64 * HARBOR_CACHED_INPUT
            + usage.written as f64 * HARBOR_CACHE_WRITE
            + usage.output as f64 * HARBOR_OUTPUT;
        assert_eq!(cost.usd.to_bits(), flat.to_bits(), "{name}: must stay on the flat rate");
        assert_eq!(
            freehand_core::pricing::round6(cost.usd).to_bits(),
            float_bits(&entry["cost_usd"], name),
            "{name}: upstream agrees"
        );
    }

    // A model whose built-in table *does* have a long tier is still priced flat when harbor pins the dict.
    let entry = harbor_case(&doc, "flat_price_wins_over_table");
    let usage = usage_of(entry, "flat_price_wins_over_table");
    assert_eq!(
        freehand_core::pricing::round6(harbor_cost(&usage).usd).to_bits(),
        float_bits(&entry["cost_usd"], "flat_price_wins_over_table")
    );

    // Exactly at the threshold the flat rate also holds (and the fixture proves upstream did not branch).
    let at = harbor_case(&doc, "exactly_at_long_threshold");
    let usage = usage_of(at, "exactly_at_long_threshold");
    assert_eq!(usage.input, above);
    assert_eq!(harbor_cost(&usage).usd, 2.72);
}

#[test]
fn harbor_cost_is_always_known() {
    let doc = fixture();
    for entry in array(doc.get("harbor_cases").unwrap(), "harbor_cases") {
        let name = entry["name"].as_str().unwrap();
        let cost = harbor_cost(&usage_of(entry, name));
        assert!(
            cost.known,
            "{name}: harbor's pinned price list always yields a known cost"
        );
        assert!(
            entry["cost_known"].as_bool().unwrap(),
            "{name}: upstream meta.cost_known must be true"
        );
    }

    // Even an absurd context: the price list is a constant, so nothing can make the cost unknown.
    let absurd = Usage {
        input: u64::from(u32::MAX),
        cached: 1,
        written: 0,
        output: 1,
    };
    assert!(harbor_cost(&absurd).known);
    assert_eq!(harbor_cost(&Usage::default()), Cost { usd: 0.0, known: true });
}

#[test]
fn harbor_cost_matches_the_python_fixture_field_by_field() {
    let doc = fixture();
    let cases = array(doc.get("harbor_cases").unwrap(), "harbor_cases");
    assert!(
        cases.len() >= 6,
        "the fixture must carry at least the six required scenarios"
    );
    for entry in cases {
        let name = entry["name"].as_str().unwrap();
        let usage = usage_of(entry, name);
        let cost = harbor_cost(&usage);

        // Money: exact double equality against `meta.cost_usd` (already rounded to 6 dp upstream).
        let expected = float_bits(&entry["cost_usd"], name);
        assert_eq!(
            freehand_core::pricing::round6(cost.usd).to_bits(),
            expected,
            "{name}: ${} != upstream {}",
            freehand_core::pricing::round6(cost.usd),
            entry["cost_usd"]["repr"].as_str().unwrap_or("?")
        );

        // `known` and the four running token totals upstream accumulated for this single call.
        assert_eq!(cost.known, entry["cost_known"].as_bool().unwrap(), "{name}.cost_known");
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
fn ordinary_models_still_use_their_long_tier() {
    let doc = fixture();
    for name in ["table_base", "table_long"] {
        let entry = case(&doc, "table_cases", name);
        let model = entry["model"].as_str().unwrap();
        let usage = usage_of(entry, name);
        let cost = table_cost(model, &usage).unwrap_or_else(|| panic!("{name}: {model} must have a built-in price"));
        assert!(cost.known);
        assert_eq!(
            freehand_core::pricing::round6(cost.usd).to_bits(),
            float_bits(&entry["cost_usd"], name),
            "{name}: built-in table cost must be unchanged"
        );
    }

    // gpt-6-astra crosses 272_000 in `table_long`: $20/M instead of $10/M (2x), which harbor never does.
    let long_usage = Usage {
        input: 400_000,
        cached: 0,
        written: 0,
        output: 0,
    };
    let long_cost = table_cost("gpt-6-astra", &long_usage).unwrap();
    assert_eq!(long_cost.usd, 8.0, "$20/M x 0.4M");
    assert_eq!(harbor_cost(&long_usage).usd, 4.0, "harbor keeps $10/M");
    assert!(
        long_cost.usd > harbor_cost(&long_usage).usd,
        "the long tier must be the expensive one"
    );

    // At the threshold itself nothing is upgraded, matching `inp > long_above` upstream.
    let at = Usage {
        input: 272_000,
        ..Usage::default()
    };
    assert_eq!(table_cost("gpt-6-astra", &at).unwrap().usd, 2.72);
    let entry = case(&doc, "table_cases", "table_at_threshold_stays_base");
    assert_eq!(
        freehand_core::pricing::round6(table_cost("gpt-6-astra", &usage_of(entry, "at")).unwrap().usd).to_bits(),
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

    // Unknown models still fall through instead of silently borrowing harbor's rates.
    assert!(table_cost("totally-unknown-model", &Usage::default()).is_none());
    // Harbor reuses the model name but never the long tier, so the two must stay distinct values.
    assert_ne!(astra.base, HARBOR.base);
    assert_ne!(astra.long.is_some(), HARBOR.long.is_some());
}
