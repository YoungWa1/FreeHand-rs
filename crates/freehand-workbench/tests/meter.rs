//! M8 meter acceptance: `A-M8-06` — the meter does not calculate cost, and `cost_known` is one-way.
//!
//! The field-by-field cases at the bottom replay `freehand-agent/tests/fixtures/statusline.json`. That fixture is
//! the one the port already trusts for the status-line contract: it was produced by running the real upstream
//! (`agent.Agent`, plus `save_meta`'s `round(now - t0, 1)` at `agent.Agent`) under
//! `E:\Agent\FreeHand\.venv` (Python 3.14.7), and it carries the `meta`, `cfg`, `elapsed_s` and rendered line for
//! each case. Reading it from here rather than duplicating the numbers is deliberate: if upstream drifts, the meter
//! test fails with the status-line test instead of quietly agreeing with a stale copy.

use serde_json::{json, Value};

use freehand_agent::statusline;
use freehand_workbench::meter::{merge_known, reading, Reading};

/// `crates/freehand-agent/tests/fixtures/statusline.json`, relative to this test file.
const STATUSLINE_FIXTURE: &str = include_str!("../../freehand-agent/tests/fixtures/statusline.json");

fn statusline_fixture() -> Value {
    serde_json::from_str(STATUSLINE_FIXTURE).expect("parse the upstream status-line fixture")
}

/// A `meta` the way `account()` + `save_meta()` leave it after one priced call.
fn priced_meta() -> Value {
    json!({
        "last_context_tokens": 1234,
        "cost_usd": 0.0123,
        "cost_known": true,
        "elapsed_s": 45.2,
    })
}

// 1 ─ normal: every field is the value `account()`/`save_meta()` stored, nothing is re-derived.
#[test]
fn reading_carries_the_meta_fields_verbatim() {
    let got = reading(&priced_meta(), 400_000);
    assert_eq!(
        got,
        Reading {
            context_tokens: 1234,
            window: 400_000,
            cost_usd: 0.0123,
            cost_known: true,
            elapsed_s: 45.2,
        }
    );
}

// 2 ─ a zero window stays zero: "not configured" is information, not something to fill in.
#[test]
fn a_zero_window_keeps_the_tokens_and_does_not_invent_a_window() {
    let got = reading(&priced_meta(), 0);
    assert_eq!(got.window, 0);
    assert_eq!(got.context_tokens, 1234);
    assert_eq!(got.cost_usd, 0.0123);
    assert!(got.cost_known);
}

// 3 ─ an unpriced session: the flag is false and the ledger is passed through as stored (0.0 here).
#[test]
fn unknown_cost_keeps_the_flag_and_the_stored_ledger() {
    let meta = json!({
        "last_context_tokens": 45678,
        "cost_usd": 0.0,
        "cost_known": false,
        "elapsed_s": 754.8,
    });
    let got = reading(&meta, 400_000);
    assert!(!got.cost_known);
    assert_eq!(got.cost_usd, 0.0);
    assert_eq!(got.context_tokens, 45678);
    assert_eq!(got.elapsed_s, 754.8);
}

// 4 ─ THE COST TEST: a model with no price entry and an already-accumulated cost. If `reading()` priced anything
//     it would look the model up, miss, and return 0.0. It must instead hand back exactly what `account()` wrote.
#[test]
fn cost_is_passed_through_and_never_repriced() {
    let meta = json!({
        "model": "no-such-model-in-any-price-table",
        "pricing_per_token": null,
        "last_context_tokens": 900,
        "cost_usd": 2.75,          // what `account()` accumulated, e.g. from `usage.cost_usd`
        "cost_known": true,
        "elapsed_s": 10.0,
    });
    let got = reading(&meta, 200_000);
    assert_eq!(
        got.cost_usd, 2.75,
        "the meter re-priced the model: an unknown price must not become 0.0"
    );
    assert_ne!(got.cost_usd, 0.0);
    // A cheap guard against a future "helpful" default: the reading is the same with or without a price table.
    let mut without_table = meta.clone();
    without_table.as_object_mut().unwrap().remove("pricing_per_token");
    assert_eq!(reading(&without_table, 200_000).cost_usd, 2.75);
}

// 5 ─ known → unknown: the flag goes false.
#[test]
fn known_then_unknown_turns_unknown() {
    assert!(!merge_known(true, false));
}

// 6 ─ unknown → known: still unknown. This is the direction that matters — a later priced call must not resurrect
//     a cost that the person already saw as "cost unknown".
#[test]
fn unknown_then_known_stays_unknown() {
    assert!(!merge_known(false, true));
    // The same fold over two actual readings, which is how a caller keeps the flag across turns.
    let mut kept = reading(&priced_meta(), 400_000).cost_known;
    let unknown = json!({"cost_usd": 0.0, "cost_known": false});
    kept = merge_known(kept, reading(&unknown, 400_000).cost_known);
    kept = merge_known(kept, reading(&priced_meta(), 400_000).cost_known);
    assert!(!kept, "cost_known must not come back after one unpriced call");
}

// 7 ─ extremes: u64::MAX tokens, a huge cost, a nine-digit elapsed. Nothing saturates or wraps silently.
#[test]
fn extreme_values_round_trip() {
    let meta = json!({
        "last_context_tokens": u64::MAX,
        "cost_usd": 1.0e300,
        "cost_known": true,
        "elapsed_s": 1_000_000_000.34,
    });
    let got = reading(&meta, u64::MAX);
    assert_eq!(got.context_tokens, u64::MAX);
    assert_eq!(got.window, u64::MAX);
    assert_eq!(got.cost_usd, 1.0e300);
    assert_eq!(got.elapsed_s, 1_000_000_000.3);
}

// 8 ─ elapsed is `round(x, 1)`, exactly as `save_meta()` writes it (`agent.Agent.save_meta`), half to even.
#[test]
fn elapsed_is_rounded_to_one_decimal_like_save_meta() {
    let cases: [(f64, f64); 6] = [
        (45.2, 45.2),
        (12.34, 12.3),
        (12.25, 12.2), // exact binary 12.25, ties to even
        (12.35, 12.3), // nearest f64 is just below 12.35
        (0.05, 0.1),
        (3599.96, 3600.0),
    ];
    for (stored, want) in cases {
        let meta = json!({"elapsed_s": stored, "cost_usd": 0.0, "cost_known": true});
        let got = reading(&meta, 0).elapsed_s;
        assert_eq!(got, want, "round({stored}, 1)");
    }
    // Negative zero keeps its sign, because Python's round does too.
    let meta = json!({"elapsed_s": -0.04, "cost_usd": 0.0, "cost_known": true});
    assert_eq!(reading(&meta, 0).elapsed_s.to_bits(), (-0.0f64).to_bits());
}

// 9 ─ missing fields behave like the Python `meta.get(...)` defaults, not like a panic.
#[test]
fn an_empty_meta_reads_as_zero_with_cost_known() {
    let got = reading(&json!({}), 0);
    assert_eq!(got.context_tokens, 0);
    assert_eq!(got.window, 0);
    assert_eq!(got.cost_usd, 0.0);
    assert_eq!(got.elapsed_s, 0.0);
    assert!(
        got.cost_known,
        "upstream defaults cost_known to True (`meta.get(\"cost_known\", True)`)"
    );
}

// 10 ─ field-by-field against the venv-generated upstream fixture (6 cases: no window, 400k window, unknown
//      cost, all-zero, large cost, near-limit).
#[test]
fn readings_match_the_upstream_fixture_field_by_field() {
    let fixture = statusline_fixture();
    let cases = fixture["cases"].as_array().expect("the fixture cases");
    assert_eq!(cases.len(), 6, "the upstream fixture has six cases");

    for case in cases {
        let name = case["name"].as_str().expect("a case name");
        let mut meta = case["meta"].clone();
        meta.as_object_mut()
            .expect("the fixture meta is an object")
            .insert("elapsed_s".to_string(), case["elapsed_s"].clone());
        let window = case["cfg"]["context_window"].as_u64().unwrap_or(0);

        let got = reading(&meta, window);
        assert_eq!(
            got.context_tokens,
            meta["last_context_tokens"].as_u64().unwrap(),
            "{name}: context tokens"
        );
        assert_eq!(got.window, window, "{name}: window");
        assert_eq!(
            got.cost_usd,
            meta["cost_usd"].as_f64().unwrap(),
            "{name}: cost is the stored value"
        );
        assert_eq!(
            got.cost_known,
            meta["cost_known"].as_bool().unwrap_or(true),
            "{name}: cost_known"
        );
        assert_eq!(got.elapsed_s, case["elapsed_s"].as_f64().unwrap(), "{name}: elapsed");
    }
}

// 11 ─ end to end: the reading feeds `freehand-agent::statusline` unchanged and reproduces the upstream line
//      byte for byte. The formatting lives there; this test only proves the meter hands over the right numbers.
#[test]
fn the_reading_feeds_the_status_line_without_loss() {
    let fixture = statusline_fixture();
    for case in fixture["cases"].as_array().expect("the fixture cases") {
        let name = case["name"].as_str().expect("a case name");
        let mut meta = case["meta"].clone();
        meta.as_object_mut()
            .expect("the fixture meta is an object")
            .insert("elapsed_s".to_string(), case["elapsed_s"].clone());
        let window = case["cfg"]["context_window"].as_u64().unwrap_or(0);

        let reading = reading(&meta, window);
        let meter = statusline::Meter {
            turns: meta["turn"].as_u64().unwrap_or(0),
            bash_calls: meta["bash_calls"].as_u64().unwrap_or(0),
            input_tokens: meta["input_tokens"].as_u64().unwrap_or(0),
            cached_tokens: meta["cached_tokens"].as_u64().unwrap_or(0),
            output_tokens: meta["output_tokens"].as_u64().unwrap_or(0),
            context_tokens: reading.context_tokens,
            context_window: reading.window,
            // The status line renders a cost only when it is known; the known-zero case stays `Some(0.0)`.
            cost: reading.cost_known.then_some(reading.cost_usd),
            elapsed_s: reading.elapsed_s,
        };
        let line = statusline::status_line(&meter, "", "");
        assert_eq!(
            line,
            case["expected"].as_str().expect("the expected line"),
            "{name}: the meter's numbers must render the upstream line"
        );
    }
}

// 12 ─ the full truth table of the fold.
#[test]
fn merge_known_is_a_logical_and() {
    assert!(merge_known(true, true));
    assert!(!merge_known(true, false));
    assert!(!merge_known(false, true));
    assert!(!merge_known(false, false));
}
