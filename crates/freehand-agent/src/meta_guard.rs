//! Trust boundary for `meta.json` (0.2.2.3).
//!
//! `meta.json` lives inside the session directory and the model's `bash` tool can write any file there. The
//! counters in it drive `max_turns`, `max_cost_usd` and the audit totals, so a model that edits `.state/meta.json`
//! could zero `cost_usd` or roll `turn` back and keep spending. Nothing cryptographic is possible here (the same
//! process owns both files), so this module applies two cheap, deterministic rules wherever `meta` enters the
//! process:
//!
//! * **Monotonicity against what this process already knew** ([`enforce_monotonic`], used by `Agent::sync`): every
//!   spending/loop counter is non-decreasing; a value on disk that is lower than the in-memory one (or malformed)
//!   is clamped back to the in-memory value. `cost_known` can only go `true -> false`, never back.
//! * **A lower bound from the append-only journal** ([`journal_floor`] + [`enforce_floor`], used by `Agent::open`
//!   and the start of every run): the session's own `log/journal.jsonl` records every accepted model call's turn,
//!   tokens and cost. A freshly loaded `meta.json` may never claim less than the journal proves was already spent.
//!   Cost uses a small per-call tolerance because the journal rounds each call before summing while `meta` rounds
//!   the running total after every call.
//!
//! Residual risk: a process with write access to the session can also rewrite or truncate `log/journal.jsonl`, and
//! a brand-new process has no in-memory history. That is out of scope for a file-based trust boundary; the journal
//! floor still defeats the accidental/hand-edited `meta.json` (the reviewed attack) and every in-process rollback.
//!
//! `last_context_tokens` is deliberately not monotonic (it is the size of the latest prompt). Non-monotonic
//! identity fields (`transcript_sha`, `status`, `auth`, ...) are left alone.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::{json, Value};

use crate::meta;

/// The largest `transcript_edit_tail` accepted from disk: a handful of calls/results/messages, never a transcript.
pub const MAX_EDIT_TAIL_ITEMS: usize = 256;

/// Counters that only ever grow: loop/spend limits and the audit totals.
pub const MONOTONIC_UINT: &[&str] = &[
    meta::TURN,
    meta::MODEL_CALLS,
    meta::INPUT_TOKENS,
    meta::CACHED_TOKENS,
    meta::CACHE_WRITE_TOKENS,
    meta::OUTPUT_TOKENS,
    meta::REASONING_TOKENS,
    meta::THROTTLE_WAITS,
    meta::TOOL_CALLS,
    meta::BASH_CALLS,
    meta::PATCHES,
    meta::IMAGES,
    meta::RESTARTS,
    meta::CRASHES,
    meta::TRANSCRIPT_EDITS,
    meta::CONFIG_RELOADS,
    meta::PROMPT_RELOADS,
];

/// Accumulators that only ever grow. `cost_usd` is the one `max_cost_usd` reads.
pub const MONOTONIC_FLOAT: &[&str] = &[meta::COST_USD, meta::MODEL_LATENCY_S, meta::THROTTLE_WAIT_S];

/// What a guard pass repaired, for the `meta_reverted` journal line (and for tests).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GuardReport {
    /// The keys that were clamped back / repaired.
    pub keys: Vec<String>,
    /// `cost_known` was forced to `false` because the journal proves an unpriced call happened.
    pub cost_unknown: bool,
}

impl GuardReport {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && !self.cost_unknown
    }

    /// The fields of the `meta_reverted` journal event.
    pub fn fields(&self, source: &str) -> Value {
        json!({"source": source, "keys": self.keys, "cost_known_forced_false": self.cost_unknown})
    }
}

/// The lower bounds the session's journal proves. All zero for a session with no journal.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MetaFloor {
    pub turn: u64,
    pub model_calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_usd: f64,
    /// A `model_call` / `cache_keepalive` journal line recorded an unknown (`null`) cost.
    pub cost_unknown: bool,
    pub transcript_edits: u64,
}

/// The lower bounds derived from `log/journal.jsonl` under `dir`.
///
/// Only kinds whose counters are written in lock-step with `meta` are summed: `model_call` (every accepted reply,
/// compaction included) and a successful `cache_keepalive` carry the same token/cost numbers `account` and
/// `apply_keepalive` add to `meta`; `transcript_edit` is the `transcript_edits` bump made by `adopt_edits`.
pub fn journal_floor(dir: &Path) -> MetaFloor {
    let mut floor = MetaFloor::default();
    let path = dir.join("log").join(crate::journal::JOURNAL);
    let Ok(file) = File::open(&path) else {
        return floor;
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(record) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(turn) = record.get("turn").and_then(Value::as_u64) {
            floor.turn = floor.turn.max(turn);
        }
        let count = |key: &str| -> u64 {
            record
                .get(key)
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite() && *value > 0.0)
                .map(|value| value as u64)
                .unwrap_or(0)
        };
        let cost = |floor: &mut MetaFloor| match record.get("cost_usd") {
            Some(Value::Number(_)) => {
                if let Some(value) = record
                    .get("cost_usd")
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite())
                {
                    floor.cost_usd += value.max(0.0);
                }
            }
            _ => floor.cost_unknown = true,
        };
        match record.get("kind").and_then(Value::as_str) {
            Some("model_call") => {
                floor.model_calls += 1;
                floor.input_tokens += count("input_tokens");
                floor.cached_tokens += count("cached_tokens");
                floor.cache_write_tokens += count("cache_write_tokens");
                floor.output_tokens += count("output_tokens");
                floor.reasoning_tokens += count("reasoning_tokens");
                cost(&mut floor);
            }
            Some("cache_keepalive") if record.get("ok").and_then(Value::as_bool) == Some(true) => {
                floor.input_tokens += count("input_tokens");
                floor.cached_tokens += count("cached_tokens");
                floor.cache_write_tokens += count("cache_write_tokens");
                floor.output_tokens += count("output_tokens");
                cost(&mut floor);
            }
            Some("transcript_edit") => floor.transcript_edits += 1,
            _ => {}
        }
    }
    floor
}

/// Clamp `meta` up to the journal's lower bounds and repair malformed / negative counter values.
pub fn enforce_floor(meta: &mut Value, floor: &MetaFloor) -> GuardReport {
    let mut report = GuardReport::default();
    if !meta.is_object() {
        *meta = json!({});
        report.keys.push("*".to_string());
    }
    let lower = [
        (meta::TURN, floor.turn),
        (meta::MODEL_CALLS, floor.model_calls),
        (meta::INPUT_TOKENS, floor.input_tokens),
        (meta::CACHED_TOKENS, floor.cached_tokens),
        (meta::CACHE_WRITE_TOKENS, floor.cache_write_tokens),
        (meta::OUTPUT_TOKENS, floor.output_tokens),
        (meta::REASONING_TOKENS, floor.reasoning_tokens),
        (meta::TRANSCRIPT_EDITS, floor.transcript_edits),
    ];
    for key in MONOTONIC_UINT {
        let min = lower
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| *value)
            .unwrap_or(0);
        match meta.get(*key) {
            None => {
                if min > 0 {
                    insert(meta, key, json!(min));
                    report.keys.push((*key).to_string());
                }
            }
            Some(value) => {
                let current = nonneg_u64(value);
                if current.is_none() || current.unwrap_or(0) < min {
                    let value = min.max(current.unwrap_or(0));
                    insert(meta, key, json!(value));
                    report.keys.push((*key).to_string());
                }
            }
        }
    }
    // `cost_usd`: a per-call rounded journal sum can differ from the running rounded total by less than half a
    // micro-dollar per call; only a larger gap is a tamper and raises the counter to the journal floor.
    let tolerance = 0.5e-6 * (floor.model_calls as f64 + 1.0) + 1e-9;
    match meta.get(meta::COST_USD) {
        Some(value) => {
            let current = nonneg_f64(value);
            if current.is_none() || current.unwrap_or(0.0) + tolerance < floor.cost_usd {
                let value = round6(floor.cost_usd.max(current.unwrap_or(0.0)));
                insert(meta, meta::COST_USD, Value::from(value));
                report.keys.push(meta::COST_USD.to_string());
            }
        }
        None => {
            if floor.cost_usd > 0.0 {
                insert(meta, meta::COST_USD, Value::from(round6(floor.cost_usd)));
                report.keys.push(meta::COST_USD.to_string());
            }
        }
    }
    for key in [meta::MODEL_LATENCY_S, meta::THROTTLE_WAIT_S] {
        if let Some(value) = meta.get(key) {
            if nonneg_f64(value).is_none() {
                insert(meta, key, Value::from(0.0));
                report.keys.push((*key).to_string());
            }
        }
    }
    // `cost_known`: once the journal proves an unpriced call, it can never be `true` again; a non-bool is repaired
    // (readers disagree on its truthiness, so only real booleans are accepted).
    match meta.get(meta::COST_KNOWN) {
        Some(value) if value.is_boolean() => {
            if floor.cost_unknown && value.as_bool() != Some(false) {
                insert(meta, meta::COST_KNOWN, Value::Bool(false));
                report.cost_unknown = true;
                report.keys.push(meta::COST_KNOWN.to_string());
            }
        }
        None => {
            if floor.cost_unknown {
                insert(meta, meta::COST_KNOWN, Value::Bool(false));
                report.cost_unknown = true;
                report.keys.push(meta::COST_KNOWN.to_string());
            }
        }
        Some(_) => {
            insert(meta, meta::COST_KNOWN, Value::Bool(!floor.cost_unknown));
            report.cost_unknown = floor.cost_unknown;
            report.keys.push(meta::COST_KNOWN.to_string());
        }
    }
    report
}

/// Clamp disk-loaded `meta` so it never goes below what this process's in-memory `previous` already recorded.
///
/// `previous` is the trusted in-memory meta from before a `sync()` merge; a legitimate advance by another process
/// (`current > previous`) is kept, a decrease (or a malformed value replacing a number) is reverted.
pub fn enforce_monotonic(meta: &mut Value, previous: &Value) -> GuardReport {
    let mut report = GuardReport::default();
    if !meta.is_object() {
        *meta = json!({});
        report.keys.push("*".to_string());
    }
    for key in MONOTONIC_UINT {
        let prev = meta_u64(previous, key);
        let current = meta.get(*key).and_then(nonneg_u64);
        if current.is_none() || current.unwrap_or(0) < prev {
            let value = prev.max(current.unwrap_or(0));
            insert(meta, key, json!(value));
            report.keys.push((*key).to_string());
        }
    }
    for key in MONOTONIC_FLOAT {
        let prev = previous.get(*key).and_then(nonneg_f64).unwrap_or(0.0);
        let current = meta.get(*key).and_then(nonneg_f64);
        if current.is_none() || current.unwrap_or(0.0) + 1e-9 < prev {
            let value = prev.max(current.unwrap_or(0.0));
            insert(meta, key, Value::from(value));
            report.keys.push((*key).to_string());
        }
    }
    // A previous `cost_known: false` is sticky; a malformed value is restored to the previous boolean.
    let prev_known = previous.get(meta::COST_KNOWN).and_then(Value::as_bool).unwrap_or(true);
    match meta.get(meta::COST_KNOWN).and_then(Value::as_bool) {
        Some(current) if !(!prev_known && current) => {}
        _ => {
            insert(meta, meta::COST_KNOWN, Value::Bool(prev_known));
            if !prev_known {
                report.cost_unknown = true;
            }
            report.keys.push(meta::COST_KNOWN.to_string());
        }
    }
    report
}

/// Shape check for a `transcript_edit_tail` that came from disk: a bounded array of transcript-item objects.
/// An invalid tail is removed. Returns `true` when the tail was invalid and dropped.
pub fn sanitize_edit_tail(meta: &mut Value) -> bool {
    let Some(value) = meta.get(meta::TRANSCRIPT_EDIT_TAIL) else {
        return false;
    };
    let valid = matches!(
        value,
        Value::Array(items) if items.len() <= MAX_EDIT_TAIL_ITEMS && items.iter().all(Value::is_object)
    );
    if !valid {
        if let Some(map) = meta.as_object_mut() {
            map.remove(meta::TRANSCRIPT_EDIT_TAIL);
        }
    }
    !valid
}

/// One pass over a freshly loaded `meta` (`Agent::open`, `switch_api_in_dir`): journal floor, malformed tail removed.
pub fn guard_loaded(meta: &mut Value, dir: &Path) -> GuardReport {
    let mut report = enforce_floor(meta, &journal_floor(dir));
    if sanitize_edit_tail(meta) {
        report.keys.push(meta::TRANSCRIPT_EDIT_TAIL.to_string());
    }
    report
}

fn insert(meta: &mut Value, key: &str, value: Value) {
    if let Some(map) = meta.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

fn nonneg_u64(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return Some(number);
    }
    value
        .as_f64()
        .filter(|float| float.is_finite() && *float >= 0.0)
        .map(|float| float as u64)
}

fn nonneg_f64(value: &Value) -> Option<f64> {
    value.as_f64().filter(|float| float.is_finite() && *float >= 0.0)
}

fn meta_u64(meta: &Value, key: &str) -> u64 {
    meta.get(key).and_then(nonneg_u64).unwrap_or(0)
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_reverts_a_rolled_back_counter_and_keeps_a_legitimate_advance() {
        let previous = json!({
            "turn": 5,
            "model_calls": 4,
            "input_tokens": 1000,
            "cost_usd": 0.25,
            "cost_known": false,
            "transcript_edits": 2,
        });
        // The model wrote a smaller turn and a zeroed cost / cost_known flipped back to true.
        let mut meta = json!({
            "turn": 1,
            "model_calls": 9,
            "input_tokens": 1200,
            "cost_usd": 0.0,
            "cost_known": true,
            "transcript_edits": 0,
            "status": "idle",
        });
        let report = enforce_monotonic(&mut meta, &previous);
        assert_eq!(meta["turn"], json!(5), "a lower turn is clamped back");
        assert_eq!(
            meta["model_calls"],
            json!(9),
            "a legitimate advance by another process is kept"
        );
        assert_eq!(meta["input_tokens"], json!(1200));
        assert_eq!(meta["cost_usd"], json!(0.25), "cost never goes down");
        assert_eq!(meta["cost_known"], json!(false), "false is sticky");
        assert_eq!(meta["transcript_edits"], json!(2));
        assert_eq!(meta["status"], json!("idle"), "non-counters are untouched");
        for key in ["turn", "cost_usd", "cost_known", "transcript_edits"] {
            assert!(report.keys.iter().any(|name| name == key), "{key} reported: {report:?}");
        }
        assert!(!report.keys.iter().any(|name| name == "model_calls"));
    }

    #[test]
    fn monotonic_repairs_negative_and_non_numeric_values() {
        let previous = json!({"turn": 3, "cost_usd": 0.5, "cost_known": true, "model_calls": 2});
        let mut meta = json!({
            "turn": -7,
            "cost_usd": -1.0,
            "cost_known": "false",
            "model_calls": "2",
            "input_tokens": -5,
        });
        let report = enforce_monotonic(&mut meta, &previous);
        assert_eq!(meta["turn"], json!(3));
        assert_eq!(meta["cost_usd"], json!(0.5));
        assert_eq!(meta["cost_known"], json!(true));
        assert_eq!(meta["model_calls"], json!(2));
        assert_eq!(meta["input_tokens"], json!(0));
        assert!(report.keys.contains(&"input_tokens".to_string()));
    }

    #[test]
    fn the_journal_floor_raises_zeroed_counters_and_stays_silent_when_consistent() {
        let floor = MetaFloor {
            turn: 12,
            model_calls: 3,
            input_tokens: 300,
            cached_tokens: 40,
            cache_write_tokens: 5,
            output_tokens: 60,
            reasoning_tokens: 7,
            cost_usd: 0.3,
            transcript_edits: 1,
            ..MetaFloor::default()
        };

        let mut meta = json!({
            "turn": 0,
            "model_calls": 3,
            "input_tokens": 100,
            "cached_tokens": 40,
            "cache_write_tokens": 5,
            "output_tokens": 60,
            "reasoning_tokens": 7,
            "cost_usd": 0.0,
            "cost_known": true,
            "transcript_edits": 1,
            "last_context_tokens": 999,
        });
        let report = enforce_floor(&mut meta, &floor);
        assert_eq!(meta["turn"], json!(12));
        assert_eq!(
            meta["input_tokens"],
            json!(300),
            "tokens are clamped to the journal sum"
        );
        assert_eq!(meta["cost_usd"], json!(0.3));
        assert_eq!(
            meta["last_context_tokens"],
            json!(999),
            "the context size is not monotonic"
        );
        assert!(report.keys.contains(&"turn".to_string()));
        assert!(report.keys.contains(&"cost_usd".to_string()));

        // A meta at or above the floor is left byte-for-byte alone, including the per-call rounding tolerance.
        let mut consistent = json!({
            "turn": 12,
            "model_calls": 3,
            "input_tokens": 300,
            "cached_tokens": 40,
            "cache_write_tokens": 5,
            "output_tokens": 60,
            "reasoning_tokens": 7,
            "cost_usd": 0.300001,
            "cost_known": true,
            "transcript_edits": 1,
        });
        let before = serde_json::to_string(&consistent).unwrap();
        assert!(enforce_floor(&mut consistent, &floor).is_empty());
        assert_eq!(serde_json::to_string(&consistent).unwrap(), before);
    }

    #[test]
    fn an_unpriced_journal_call_forces_cost_known_false() {
        let mut meta = json!({"cost_usd": 0.0, "cost_known": true, "model_calls": 1});
        let floor = MetaFloor {
            model_calls: 1,
            cost_unknown: true,
            ..Default::default()
        };
        let report = enforce_floor(&mut meta, &floor);
        assert_eq!(meta["cost_known"], json!(false));
        assert!(report.cost_unknown);
        assert!(!report.is_empty());
    }

    #[test]
    fn journal_floor_counts_model_calls_beats_and_transcript_edits() {
        let dir = std::env::temp_dir().join(format!(
            "fh-meta-guard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let body = [
            json!({"ts": 1.0, "turn": 2, "kind": "user", "text": "hi"}).to_string(),
            json!({"ts": 1.0, "turn": 2, "kind": "model_call", "input_tokens": 100, "cached_tokens": 10,
                   "cache_write_tokens": 0, "output_tokens": 5, "reasoning_tokens": 0, "cost_usd": 0.01})
            .to_string(),
            json!({"ts": 1.0, "turn": 3, "kind": "cache_keepalive", "ok": true, "hit": true, "input_tokens": 20,
                   "cached_tokens": 100, "cache_write_tokens": 0, "output_tokens": 0, "cost_usd": 0.001})
            .to_string(),
            json!({"ts": 1.0, "turn": 3, "kind": "model_call", "input_tokens": 50, "output_tokens": 5, "cost_usd": null})
                .to_string(),
            json!({"ts": 1.0, "turn": 4, "kind": "transcript_edit"}).to_string(),
            "not json".to_string(),
        ]
        .join("\n");
        std::fs::write(dir.join("log").join(crate::journal::JOURNAL), body).unwrap();
        let floor = journal_floor(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(floor.turn, 4);
        assert_eq!(floor.model_calls, 2);
        assert_eq!(floor.input_tokens, 170);
        assert_eq!(floor.cached_tokens, 110);
        assert_eq!(floor.output_tokens, 10);
        assert_eq!(floor.reasoning_tokens, 0);
        assert!(floor.cost_unknown, "the null-cost model_call is remembered");
        assert!((floor.cost_usd - 0.011).abs() < 1e-9, "{}", floor.cost_usd);
        assert_eq!(floor.transcript_edits, 1);
        // No journal means no floor at all.
        assert_eq!(
            journal_floor(Path::new("/nonexistent-freehand-session")),
            MetaFloor::default()
        );
    }

    #[test]
    fn an_edit_tail_from_disk_must_be_a_bounded_array_of_objects() {
        let mut good = json!({"transcript_edit_tail": [{"role": "user"}, {"type": "function_call"}]});
        assert!(!sanitize_edit_tail(&mut good));
        assert!(good.get("transcript_edit_tail").is_some());

        let mut too_long = json!({"transcript_edit_tail": vec![json!({"role": "user"}); MAX_EDIT_TAIL_ITEMS + 1]});
        assert!(sanitize_edit_tail(&mut too_long));
        assert!(too_long.get("transcript_edit_tail").is_none());

        let mut not_objects = json!({"transcript_edit_tail": [{"role": "user"}, "injected", 3]});
        assert!(sanitize_edit_tail(&mut not_objects));
        assert!(not_objects.get("transcript_edit_tail").is_none());

        let mut not_array = json!({"transcript_edit_tail": {"items": []}});
        assert!(sanitize_edit_tail(&mut not_array));
        assert!(not_array.get("transcript_edit_tail").is_none());

        let mut absent = json!({"turn": 1});
        assert!(!sanitize_edit_tail(&mut absent));
    }
}
