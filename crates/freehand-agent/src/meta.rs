//! The `meta` dictionary of `agent.Agent.__init__`: its key names, its insertion order, and a typed view of it.
//!
//! `meta` stays a plain JSON object: `TurnCtx::state.meta` is `&mut Value` and every accessor
//! (`meta_u64`, `meta_f64`, `bump`, `set`, …) works on `Value`, so this module does not change any of that. What it
//! adds is the part the compiler can check:
//!
//! * [`TURN`] … [`AUTH`]: the 30 keys, so a misspelt key is now a compile error at the call site instead of a
//!   silently-missing field in `meta.json`.
//! * [`MetaSnapshot`]: all 30 keys read at once with a declared type, for the few places that read many of them.
//!   [`snapshot`] reads a `Value`, [`MetaSnapshot::apply`] writes it back.
//! * [`backfill`]: the "fill in the defaults" pass `ensure_meta` does, moved here so its set and order are testable
//!   against the algorithm it replaced.
//!
//! `meta.json` is written with `serde_json`'s `preserve_order`, so the order keys are *first inserted* in is the
//! order on disk. [`initial_meta`](crate::agent) inserts them in the order the constants are declared below, and
//! [`MetaSnapshot`]'s fields are declared in that same order, so applying a snapshot to an empty object reproduces
//! `meta.json` byte for byte (see the tests).

use serde_json::{json, Value};

use crate::journal;

/// `meta["rejected_compaction"]`: fingerprint of the summary the service rejected (0.2.0), so the
/// same summary is never paid for twice.
pub const REJECTED_COMPACTION: &str = "rejected_compaction";
/// `meta["turn"]`: model turns this session has run (`agent.Agent.__init__`).
pub const TURN: &str = "turn";
/// `meta["t0"]`: the wall clock the session started at.
pub const T0: &str = "t0";
/// `meta["status"]`: `running`, `idle`, `done`, `error`, … (`agent.Agent.__init__`).
pub const STATUS: &str = "status";
/// `meta["finish_summary"]`: the summary a stop condition leaves behind, `null` otherwise.
pub const FINISH_SUMMARY: &str = "finish_summary";
/// `meta["model_calls"]`: completed model calls.
pub const MODEL_CALLS: &str = "model_calls";
/// `meta["input_tokens"]`: input tokens the service reported, summed over calls.
pub const INPUT_TOKENS: &str = "input_tokens";
/// `meta["cached_tokens"]`: cached input tokens, summed over calls.
pub const CACHED_TOKENS: &str = "cached_tokens";
/// `meta["cache_write_tokens"]`: input tokens written to the cache, summed over calls.
pub const CACHE_WRITE_TOKENS: &str = "cache_write_tokens";
/// `meta["output_tokens"]`: output tokens, summed over calls.
pub const OUTPUT_TOKENS: &str = "output_tokens";
/// `meta["reasoning_tokens"]`: reasoning tokens, summed over calls.
pub const REASONING_TOKENS: &str = "reasoning_tokens";
/// `meta["cost_usd"]`: the money spent, rounded to six decimals per call.
pub const COST_USD: &str = "cost_usd";
/// `meta["last_context_tokens"]`: the last prompt size, which drives compaction.
pub const LAST_CONTEXT_TOKENS: &str = "last_context_tokens";
/// `meta["model_latency_s"]`: time spent waiting for model calls, rounded to one decimal per call.
pub const MODEL_LATENCY_S: &str = "model_latency_s";
/// `meta["throttle_waits"]`: 429/503 waits.
pub const THROTTLE_WAITS: &str = "throttle_waits";
/// `meta["throttle_wait_s"]`: seconds spent in those waits.
pub const THROTTLE_WAIT_S: &str = "throttle_wait_s";
/// `meta["tool_calls"]`: tool calls that were answered.
pub const TOOL_CALLS: &str = "tool_calls";
/// `meta["bash_calls"]`: of those, the ones that ran `bash`.
pub const BASH_CALLS: &str = "bash_calls";
/// `meta["patches"]`: applied `apply_patch` calls.
pub const PATCHES: &str = "patches";
/// `meta["images"]`: images attached to person messages.
pub const IMAGES: &str = "images";
/// `meta["restarts"]`: in-process restarts (config/prompt reloads that rebuilt the client).
pub const RESTARTS: &str = "restarts";
/// `meta["crashes"]`: crash reports written for this session.
pub const CRASHES: &str = "crashes";
/// `meta["transcript_edits"]`: edits adopted from disk.
pub const TRANSCRIPT_EDITS: &str = "transcript_edits";
/// `meta["config_reloads"]`: `config.json` hot reloads.
pub const CONFIG_RELOADS: &str = "config_reloads";
/// `meta["prompt_reloads"]`: `prompt.md` hot reloads.
pub const PROMPT_RELOADS: &str = "prompt_reloads";
/// `meta["src_hash"]`: the fingerprint of the sources the session started on.
pub const SRC_HASH: &str = "src_hash";
/// `meta["transcript_sha"]`: the SHA-256 of the `transcript.json` this session last wrote.
pub const TRANSCRIPT_SHA: &str = "transcript_sha";
/// `meta["version"]`: the runtime version string.
pub const VERSION: &str = "version";
/// `meta["cost_known"]`: `false` once a call reported a usage the pricing table cannot price.
pub const COST_KNOWN: &str = "cost_known";
/// `meta["session_id"]`: 32 lowercase hex characters (`uuid.uuid4().hex`).
pub const SESSION_ID: &str = "session_id";
/// `meta["auth"]`: how the provider authenticated (`"chatgpt"`, `"api_key"`, `"google"`, `"none"`), or `null`.
pub const AUTH: &str = "auth";
/// `meta["copilot_window"]`: the Copilot usage window snapshot written by the account step (0.2.0).
pub const COPILOT_WINDOW: &str = "copilot_window";
/// `meta["transcript_edit_tail"]`: the tail kept for a pending transcript edit across a crash (0.2.0).
pub const TRANSCRIPT_EDIT_TAIL: &str = "transcript_edit_tail";
/// `meta["compaction_usage"]`: the transient checkpoint of the request in flight (`compaction.estimate`).
///
/// Not one of the 30 dictionary keys: it is a nested object the loop attaches after a call and removes at the start
/// of the next one (`turn.rs`), so it has a name here but no [`MetaSnapshot`] field.
pub const COMPACTION_USAGE: &str = "compaction_usage";

/// Every key of the `meta` dictionary, in `meta.json` insertion order.
///
/// The order is `agent.Agent.__init__`'s, i.e. what `initial_meta` writes; `preserve_order` makes it observable on disk,
/// so this array is also what the tests compare against.
pub const KEYS: [&str; 30] = [
    TURN,
    T0,
    STATUS,
    FINISH_SUMMARY,
    MODEL_CALLS,
    INPUT_TOKENS,
    CACHED_TOKENS,
    CACHE_WRITE_TOKENS,
    OUTPUT_TOKENS,
    REASONING_TOKENS,
    COST_USD,
    LAST_CONTEXT_TOKENS,
    MODEL_LATENCY_S,
    THROTTLE_WAITS,
    THROTTLE_WAIT_S,
    TOOL_CALLS,
    BASH_CALLS,
    PATCHES,
    IMAGES,
    RESTARTS,
    CRASHES,
    TRANSCRIPT_EDITS,
    CONFIG_RELOADS,
    PROMPT_RELOADS,
    SRC_HASH,
    TRANSCRIPT_SHA,
    VERSION,
    COST_KNOWN,
    SESSION_ID,
    AUTH,
];

/// The whole `meta` dictionary in one typed value, in `meta.json` key order.
///
/// The types are the ones upstream actually stores: counts are `u64`, the four money/latency fields are `f64`, the
/// identity and state fields are strings (or `null`, for the two that start out unset), and `cost_known` is a bool.
/// A missing key reads as that type's zero value; `cost_known` is the one exception (see [`snapshot`]), because every
/// reader in this crate already defaults it to `true`.
///
/// `Default` is the all-zero value, useful for constructing a snapshot in a test; it is not the missing-key default:
/// its `cost_known` is `false`, where [`snapshot`] deliberately reads `true`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MetaSnapshot {
    pub turn: u64,
    pub t0: f64,
    pub status: String,
    pub finish_summary: Option<String>,
    pub model_calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_usd: f64,
    pub last_context_tokens: u64,
    pub model_latency_s: f64,
    pub throttle_waits: u64,
    pub throttle_wait_s: f64,
    pub tool_calls: u64,
    pub bash_calls: u64,
    pub patches: u64,
    pub images: u64,
    pub restarts: u64,
    pub crashes: u64,
    pub transcript_edits: u64,
    pub config_reloads: u64,
    pub prompt_reloads: u64,
    pub src_hash: String,
    pub transcript_sha: String,
    pub version: String,
    pub cost_known: bool,
    pub session_id: String,
    pub auth: Option<String>,
}

/// Read all [`KEYS`] out of `meta` with their declared types; a missing key reads as its type's default.
///
/// This is the same conversion the free functions in `turn.rs`/`agent.rs` do (`as_u64` then `as_f64` for counts,
/// `as_f64` for the money, `as_str`/`as_bool` for the rest), so it reads exactly what they read: `turn` stored as
/// `3.0` is still `3`, and `cost_known` missing is still `true`.
pub fn snapshot(meta: &Value) -> MetaSnapshot {
    MetaSnapshot {
        turn: u64_field(meta, TURN),
        t0: f64_field(meta, T0),
        status: str_field(meta, STATUS),
        finish_summary: opt_str_field(meta, FINISH_SUMMARY),
        model_calls: u64_field(meta, MODEL_CALLS),
        input_tokens: u64_field(meta, INPUT_TOKENS),
        cached_tokens: u64_field(meta, CACHED_TOKENS),
        cache_write_tokens: u64_field(meta, CACHE_WRITE_TOKENS),
        output_tokens: u64_field(meta, OUTPUT_TOKENS),
        reasoning_tokens: u64_field(meta, REASONING_TOKENS),
        cost_usd: f64_field(meta, COST_USD),
        last_context_tokens: u64_field(meta, LAST_CONTEXT_TOKENS),
        model_latency_s: f64_field(meta, MODEL_LATENCY_S),
        throttle_waits: u64_field(meta, THROTTLE_WAITS),
        throttle_wait_s: f64_field(meta, THROTTLE_WAIT_S),
        tool_calls: u64_field(meta, TOOL_CALLS),
        bash_calls: u64_field(meta, BASH_CALLS),
        patches: u64_field(meta, PATCHES),
        images: u64_field(meta, IMAGES),
        restarts: u64_field(meta, RESTARTS),
        crashes: u64_field(meta, CRASHES),
        transcript_edits: u64_field(meta, TRANSCRIPT_EDITS),
        config_reloads: u64_field(meta, CONFIG_RELOADS),
        prompt_reloads: u64_field(meta, PROMPT_RELOADS),
        src_hash: str_field(meta, SRC_HASH),
        transcript_sha: str_field(meta, TRANSCRIPT_SHA),
        version: str_field(meta, VERSION),
        // Every reader in this crate writes `meta.get("cost_known").unwrap_or(true)`, so a missing key is "known".
        cost_known: meta.get(COST_KNOWN).and_then(Value::as_bool).unwrap_or(true),
        session_id: str_field(meta, SESSION_ID),
        auth: opt_str_field(meta, AUTH),
    }
}

impl MetaSnapshot {
    /// Write all 30 keys back into `meta`, in [`KEYS`] order.
    ///
    /// Unlike [`backfill`] this does not only fill gaps: it writes every key, which is what a caller holding a
    /// snapshot of a *complete* `meta` means. On an empty object that reproduces `initial_meta`'s key set and order;
    /// on an existing object `preserve_order` keeps each key where it already was, so a read-modify-write round trip
    /// leaves `meta.json` byte-identical.
    pub fn apply(&self, meta: &mut Value) {
        if !meta.is_object() {
            *meta = json!({});
        }
        let Some(map) = meta.as_object_mut() else {
            return;
        };
        map.insert(TURN.to_string(), json!(self.turn));
        map.insert(T0.to_string(), Value::from(self.t0));
        map.insert(STATUS.to_string(), Value::String(self.status.clone()));
        map.insert(FINISH_SUMMARY.to_string(), opt_str_value(&self.finish_summary));
        map.insert(MODEL_CALLS.to_string(), json!(self.model_calls));
        map.insert(INPUT_TOKENS.to_string(), json!(self.input_tokens));
        map.insert(CACHED_TOKENS.to_string(), json!(self.cached_tokens));
        map.insert(CACHE_WRITE_TOKENS.to_string(), json!(self.cache_write_tokens));
        map.insert(OUTPUT_TOKENS.to_string(), json!(self.output_tokens));
        map.insert(REASONING_TOKENS.to_string(), json!(self.reasoning_tokens));
        map.insert(COST_USD.to_string(), Value::from(self.cost_usd));
        map.insert(LAST_CONTEXT_TOKENS.to_string(), json!(self.last_context_tokens));
        map.insert(MODEL_LATENCY_S.to_string(), Value::from(self.model_latency_s));
        map.insert(THROTTLE_WAITS.to_string(), json!(self.throttle_waits));
        map.insert(THROTTLE_WAIT_S.to_string(), Value::from(self.throttle_wait_s));
        map.insert(TOOL_CALLS.to_string(), json!(self.tool_calls));
        map.insert(BASH_CALLS.to_string(), json!(self.bash_calls));
        map.insert(PATCHES.to_string(), json!(self.patches));
        map.insert(IMAGES.to_string(), json!(self.images));
        map.insert(RESTARTS.to_string(), json!(self.restarts));
        map.insert(CRASHES.to_string(), json!(self.crashes));
        map.insert(TRANSCRIPT_EDITS.to_string(), json!(self.transcript_edits));
        map.insert(CONFIG_RELOADS.to_string(), json!(self.config_reloads));
        map.insert(PROMPT_RELOADS.to_string(), json!(self.prompt_reloads));
        map.insert(SRC_HASH.to_string(), Value::String(self.src_hash.clone()));
        map.insert(TRANSCRIPT_SHA.to_string(), Value::String(self.transcript_sha.clone()));
        map.insert(VERSION.to_string(), Value::String(self.version.clone()));
        map.insert(COST_KNOWN.to_string(), Value::Bool(self.cost_known));
        map.insert(SESSION_ID.to_string(), Value::String(self.session_id.clone()));
        map.insert(AUTH.to_string(), opt_str_value(&self.auth));
    }
}

/// The "fill in the defaults" pass of `ensure_meta` (`agent.Agent.__init__`), kept byte-for-byte equivalent.
///
/// For every [`journal::COUNTERS`] entry that is missing, insert its initial value (`0`, or `0.0` for
/// [`COST_USD`]); then [`COST_KNOWN`] as `true`; then [`T0`] as `now`. That is exactly the pre-refactor inline loop,
/// set and order included: counters first (in [`journal::COUNTERS`] order), then the flag, then `t0`. Non-objects are
/// replaced by an empty object first, as before.
///
/// `now` is passed in rather than read here because the loop's caller owns the clock (tests inject one, and a session
/// that already has `t0` must not read the clock again).
pub(crate) fn backfill(meta: &mut Value, now: f64) {
    if !meta.is_object() {
        *meta = json!({});
    }
    for key in journal::COUNTERS {
        let key = *key;
        if meta.get(key).is_none() {
            let value = if key == COST_USD {
                Value::from(0.0)
            } else {
                Value::from(0)
            };
            insert(meta, key, value);
        }
    }
    if meta.get(COST_KNOWN).is_none() {
        insert(meta, COST_KNOWN, Value::Bool(true));
    }
    if meta.get(T0).is_none() {
        insert(meta, T0, Value::from(now));
    }
}

fn insert(meta: &mut Value, key: &str, value: Value) {
    if let Some(map) = meta.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

fn u64_field(meta: &Value, key: &str) -> u64 {
    meta.get(key)
        .and_then(Value::as_u64)
        .or_else(|| meta.get(key).and_then(Value::as_f64).map(|value| value.max(0.0) as u64))
        .unwrap_or(0)
}

fn f64_field(meta: &Value, key: &str) -> f64 {
    meta.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn str_field(meta: &Value, key: &str) -> String {
    meta.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn opt_str_field(meta: &Value, key: &str) -> Option<String> {
    meta.get(key).and_then(Value::as_str).map(str::to_string)
}

fn opt_str_value(value: &Option<String>) -> Value {
    match value {
        Some(text) => Value::String(text.clone()),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::initial_meta;
    use crate::journal;
    use serde_json::{json, Value};

    #[test]
    fn snapshot_of_missing_keys_reads_the_reader_defaults() {
        let snap = snapshot(&json!({}));
        assert_eq!(snap.turn, 0);
        assert_eq!(snap.t0, 0.0);
        assert_eq!(snap.status, "");
        assert_eq!(snap.finish_summary, None);
        assert_eq!(snap.cost_usd, 0.0);
        assert_eq!(snap.model_latency_s, 0.0);
        assert_eq!(snap.src_hash, "");
        assert_eq!(snap.auth, None);
        // Not `MetaSnapshot::default()`: `false` would make `status_line`/`cost_text` say "cost unknown" where
        // upstream's `meta.get("cost_known", True)` says "known".
        assert!(snap.cost_known);
        assert_eq!(snap, snapshot(&json!({"turn": 0})));
    }

    #[test]
    fn apply_writes_every_key_and_reproduces_the_meta_json_bytes() {
        let mut sample = initial_meta();
        // A run's worth of movement, so the round trip is not just the initial zeroes.
        let map = sample.as_object_mut().expect("initial_meta is an object");
        for key in [TURN, MODEL_CALLS, INPUT_TOKENS, BASH_CALLS, CRASHES] {
            map.insert(key.to_string(), json!(7));
        }
        map.insert(COST_USD.to_string(), json!(0.123456));
        map.insert(STATUS.to_string(), json!("done"));
        map.insert(FINISH_SUMMARY.to_string(), json!("all tests pass"));

        let snap = snapshot(&sample);
        let mut written = json!({});
        snap.apply(&mut written);

        // Key order is part of `meta.json`: `preserve_order` writes insertion order, so compare the serialised forms.
        assert_eq!(
            serde_json::to_string(&written).unwrap(),
            serde_json::to_string(&sample).unwrap()
        );
        assert_eq!(written.as_object().unwrap().len(), KEYS.len());
        for key in KEYS {
            assert!(written.get(key).is_some(), "apply dropped {key}");
        }
        assert_eq!(snapshot(&written), snap);
    }

    #[test]
    fn backfill_matches_the_inline_ensure_meta_algorithm() {
        // The pre-refactor body of `ensure_meta`, copied into the test as the oracle for set and order.
        fn legacy_ensure_meta(meta: &mut Value, now: f64) {
            if !meta.is_object() {
                *meta = json!({});
            }
            for key in journal::COUNTERS {
                if meta.get(*key).is_none() {
                    let value = if *key == "cost_usd" {
                        Value::from(0.0)
                    } else {
                        Value::from(0)
                    };
                    if let Some(map) = meta.as_object_mut() {
                        map.insert(key.to_string(), value);
                    }
                }
            }
            if meta.get("cost_known").is_none() {
                if let Some(map) = meta.as_object_mut() {
                    map.insert("cost_known".to_string(), Value::Bool(true));
                }
            }
            if meta.get("t0").is_none() {
                if let Some(map) = meta.as_object_mut() {
                    map.insert("t0".to_string(), Value::from(now));
                }
            }
        }

        for sample in [
            json!({}),
            json!({"turn": 7, "auth": "api_key"}),
            json!({"t0": 12.5, "cost_usd": 0.5, "extra": {"kept": true}}),
        ] {
            let mut legacy = sample.clone();
            let mut moved = sample.clone();
            legacy_ensure_meta(&mut legacy, 42.5);
            backfill(&mut moved, 42.5);
            assert_eq!(
                serde_json::to_string(&moved).unwrap(),
                serde_json::to_string(&legacy).unwrap()
            );
        }

        // A complete `meta` is left untouched: `backfill` never overwrites an existing value.
        let mut complete = initial_meta();
        let before = serde_json::to_string(&complete).unwrap();
        backfill(&mut complete, 42.5);
        assert_eq!(serde_json::to_string(&complete).unwrap(), before);
    }
}
