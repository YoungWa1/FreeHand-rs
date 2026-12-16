//! `log/journal.jsonl`, `log/result.md` and the counters in `meta.json`.
//!
//! These three are what a person reads after a run, and what `docs/11-acceptance.md` compares (A-M3-03/04/05). The
//! journal is append-only JSONL with a fixed key set per event; `result.md` is exactly `# {status}\n\n{summary}\n`;
//! the counters are the subset of `meta.json` that does not depend on wall-clock timing.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_providers::jsonpy;
use serde_json::{Map, Value};

/// The journal file inside the session's `log/` directory (`agent.Agent.journal`).
pub const JOURNAL: &str = "journal.jsonl";
/// The human-readable outcome inside the session's `log/` directory (`agent.Agent.journal`).
pub const RESULT: &str = "result.md";

/// The counters of `meta.json` a run leaves behind, in the order `agent.Agent.journal` initialises them.
///
/// Every name here is a number upstream: an increment, a token total, a price. `cost_known` (a boolean flag),
/// `status`/`finish_summary` (state), `src_hash`/`transcript_sha`/`version`/`session_id`/`auth` (identity) and
/// `transcript_edit_pending` (transient) are deliberately not counters, even though they are deterministic.
pub const COUNTERS: &[&str] = &[
    "turn",
    "model_calls",
    "input_tokens",
    "cached_tokens",
    "cache_write_tokens",
    "output_tokens",
    "reasoning_tokens",
    "cost_usd",
    "last_context_tokens",
    "throttle_waits",
    "tool_calls",
    "bash_calls",
    "patches",
    "images",
    "restarts",
    "crashes",
    "transcript_edits",
    "config_reloads",
    "prompt_reloads",
];

/// The `meta.json` fields the acceptance snapshot must ignore (N2/N3 of `docs/11-acceptance.md` §2): the run's start
/// stamp, its elapsed time, and the two latency/duration accumulators. They move with the wall clock, not with the
/// work the run did.
pub const TIME_DEPENDENT: &[&str] = &["t0", "elapsed_s", "model_latency_s", "throttle_wait_s"];

/// One journal line.
///
/// `journal(kind, **fields)` of `agent.now` writes `{"ts": round(now(), 3), "turn": meta["turn"], "kind":
/// kind, **fields}` with `json.dumps(..., ensure_ascii=False)`, one `", "`-separated line and a trailing newline.
/// The Rust signature carries no clock and no `meta`, so the caller passes the turn it owns (and, in tests, a fixed
/// clock) inside `fields`:
///
/// * `"ts"`: a JSON number. When absent, the wall clock is read and rounded to three decimals exactly like
///   `round(now(), 3)`.
/// * `"turn"`: a JSON number. When absent, `0`.
///
/// Both are lifted out of `fields` and placed in their upstream positions, so a line always starts with
/// `ts`, `turn`, `kind`. The remaining keys are emitted in the upstream call-site order for that `kind` (see
/// [`key_order`]) rather than in the order the caller happened to build the object; keys the table does not know are
/// appended in input order so a new upstream field is never silently dropped.
///
/// The `log/` directory and the file are created when missing, like `Agent.__init__` plus `open(..., "a")`
/// (`agent.Agent.__init__`, `884`). One line is written with one `write_all`, then the handle is closed.
pub fn journal_event(dir: &Path, kind: &str, fields: Value) -> io::Result<()> {
    let Value::Object(fields) = fields else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "journal fields must be a JSON object",
        ));
    };

    // Split the clock out without `Map::remove`: under `preserve_order` that is `swap_remove`, which would shuffle
    // the order of every key after the one removed. The input order must survive for the unknown-key tail.
    let (ts, turn, fields) = {
        let mut ts = None;
        let mut turn = None;
        let mut rest = Map::new();
        for (key, value) in fields {
            match key.as_str() {
                "ts" => ts = Some(value),
                "turn" => turn = Some(value),
                _ => {
                    rest.insert(key, value);
                }
            }
        }
        (ts, turn, rest)
    };
    let ts = match ts {
        Some(value @ Value::Number(_)) => value,
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "journal field ts must be a JSON number",
            ))
        }
        None => now_rounded_3(),
    };
    let turn = match turn {
        Some(value @ Value::Number(_)) => value,
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "journal field turn must be a JSON number",
            ))
        }
        None => Value::from(0),
    };

    let mut record = Map::new();
    record.insert("ts".to_string(), ts);
    record.insert("turn".to_string(), turn);
    record.insert("kind".to_string(), Value::String(kind.to_string()));

    let order = key_order(kind);
    for key in order {
        if let Some(value) = fields.get(*key) {
            record.insert((*key).to_string(), value.clone());
        }
    }
    // Python's `**fields` keeps whatever the call site passed even when it is not in the table above, so keep the
    // rest too — after the known keys, in the order they arrived.
    for (key, value) in fields {
        if !order.contains(&key.as_str()) {
            record.insert(key, value);
        }
    }

    let mut line = jsonpy::dumps(&Value::Object(record));
    line.push('\n');

    let log_dir = dir.join("log");
    std::fs::create_dir_all(&log_dir)?;

    // Upstream relies on POSIX `O_APPEND` and takes no lock (`docs/02-runtime-session.md` §1.7). Writes from
    // separate file handles can interleave on Windows, so this port serialises them within the process; between
    // processes the guarantee is still only the one the OS gives a single append write.
    let _guard = append_lock();
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(log_dir.join(JOURNAL))?;
    file.write_all(line.as_bytes())
}

/// The key order of `agent.py`'s call sites for `kind`, after the fixed `ts`/`turn`/`kind` prefix.
///
/// A kind that has several call sites (`user` has four: `submit`, `queued`, `steered`, `context_only`) gets one
/// order that reproduces every one of them, because Python's insertion order is the order the keyword arguments
/// appear at the call site and absent keys simply do not show up.
pub fn key_order(kind: &str) -> &'static [&'static str] {
    match kind {
        // 1642 text, images · 1682 text, queued, images · 841 text, queued, steered · 1627 text, context_only
        "user" => &["text", "queued", "steered", "images", "context_only"],
        "assistant" | "reasoning" => &["text"],
        // 1805
        "tool_call" => &["tool", "args"],
        // 1819
        "tool_error" => &["tool", "error"],
        // 1554
        "tool_result" => &["tool", "exit_code", "killed", "duration_s", "chars", "output"],
        // 1369-1374, with `purpose` spliced in right after `request_model` when compaction made the call.
        // `request` is the session's call-trace number (`calltrace.Trace.request/102`, `agent.Agent.call_model`): 1 on the first
        // request of a session, +1 per attempt actually sent, resumed from `requests.jsonl` — see
        // `turn.rs::TurnState::next_request` and `agent.rs::resumed_requests`.
        "model_call" => &[
            "request",
            "model",
            "request_model",
            "purpose",
            "status",
            "input_tokens",
            "cached_tokens",
            "cache_write_tokens",
            "output_tokens",
            "reasoning_tokens",
            "cost_usd",
            "latency_s",
            "incomplete",
        ],
        // 1589
        "finish" => &["status", "summary"],
        // 1649
        "turn_end" => &["status", "summary"],
        // 1658 has no fields at all
        "interrupt" => &[],
        // 942
        "api_switch" => &["model", "before", "after", "items_before", "items_after"],
        // 1037-1039
        "transcript_edit" => &[
            "when",
            "items_before",
            "items_after",
            "tail",
            "bytes_before",
            "bytes_after",
            "tokens_before",
            "tokens_after_est",
            "images_before",
            "images_after",
            "viewed",
        ],
        // 1714
        "transcript_revert" => &["error"],
        // 1731
        "image_strip" => &["error"],
        // 1740
        "reasoning_strip" => &["error"],
        // 984
        "refusal" => &["details", "discarded_blocks"],
        // 963
        "tool_result_repair" => &["added"],
        // 1693
        "progress_reminder" => &["count"],
        // 1794
        "input_transformations" => &["entries"],
        // 1440 / 1451 / 1456
        "compaction_failed" => &["error"],
        // 1468-1470
        "compaction" => &[
            "tokens_before",
            "estimated_tokens_after",
            "old_items",
            "new_items",
            "archive",
            "reason",
        ],
        // control.Controller.rewind (and ui.Interactive.select)
        "rewind" => &["users"],
        // control.Controller.rewind
        "changes" => &["files", "commit", "to"],
        _ => &[],
    }
}

/// `log/result.md`: `# {status}\n\n{summary}\n`, nothing else.
///
/// `finish()` (`agent.write_json`) writes the string with `Path.write_text`, i.e. truncate-and-write, not the
/// `.tmp`-plus-rename of `write_json`; a reader must never see a half-written result, but neither does upstream
/// guard against it. `status` is one of `done`, `replied`, `error`, `stopped_max_turns`, `stopped_max_cost`,
/// `stopped_refusal`, `stopped_usage_limit`, `context_full` (`docs/02-runtime-agent-loop.md` §1.4); the function
/// itself only formats, so any status string round-trips.
pub fn write_result(dir: &Path, status: &str, summary: &str) -> io::Result<()> {
    let log_dir = dir.join("log");
    std::fs::create_dir_all(&log_dir)?;
    std::fs::write(log_dir.join(RESULT), format!("# {status}\n\n{summary}\n"))
}

/// The counters a run leaves in `meta.json`, minus the ones that depend on time (N2/N3 in the spec).
///
/// The result has exactly [`COUNTERS`] keys, in that order, and the values are copied unchanged (numbers stay
/// numbers). A counter missing from `meta` falls back to the value `agent.Agent.__init__` initialises it with, so a
/// partial `meta` still yields the full, comparable counter set. [`TIME_DEPENDENT`] and the non-counter fields are
/// never present.
pub fn counters(meta: &Value) -> Value {
    let mut out = Map::new();
    for key in COUNTERS {
        let value = meta.get(*key).cloned().unwrap_or_else(|| default_counter(key));
        out.insert((*key).to_string(), value);
    }
    Value::Object(out)
}

/// The initial value of each counter in `agent.Agent.__init__`: `0` for counts, `0.0` for the money.
fn default_counter(key: &str) -> Value {
    match key {
        "cost_usd" => Value::from(0.0),
        _ => Value::from(0),
    }
}

/// Serialises appends inside this process. See [`journal_event`] for why this is a port-side addition.
fn append_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `time.time()`, rounded to three decimals like `round(now(), 3)`, as a JSON number carrying the decimal literal.
fn now_rounded_3() -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    serde_json::from_str(&format!("{now:.3}")).unwrap_or(Value::from(0.0))
}
