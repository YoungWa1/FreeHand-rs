//! The meter: what the person sees about usage, and what it deliberately does not do.
//!
//! Ported from `meter.py`. Two rules from `A-M8-06` shape it: the meter never participates in cost calculation
//! (it displays what `account()` decided), and `cost_known` only ever goes from true to false, never back.
//!
//! # Division of labour
//!
//! Upstream separates three things and the port keeps them apart:
//!
//! * `agent.account()` (`agent.cached_pricing`) is the only place that prices a call. It reads the price table
//!   (`PRICING` / `pricing_per_token` / `cached_pricing`), accumulates `meta.cost_usd` and, when neither a price
//!   nor `usage.cost_usd` is available, sets `meta.cost_known = False` (`agent.cached_pricing`). It is ported in
//!   `freehand-agent`.
//! * This module is a **reader**. [`reading`] copies five values out of `meta` — the context size, the configured
//!   window, the cost, whether that cost is known, and the stored elapsed time — and nothing else. There is no
//!   price table, no model lookup, no multiplication here; a missing price is *not* turned into `0.0`, because the
//!   meter has no way to know a price is missing and must not invent one.
//! * Rendering those values as one line of text is `freehand_agent::statusline` (the `[harness] turn … | context …
//!   | total in … | $x.xx | N.N min elapsed` line). The meter does not format, and importing the status line here
//!   would create the second cost dialect `docs/06-impl-extras.md` §4.2 warns about.
//!
//! Upstream `meter.py` itself draws the TUI context bar and the "the model is editing its own context" stage;
//! that animation has no usage fields in it at all (`meter.footer`). The reading below is the human-side data the
//! rest of the interface (footer, status line, web header) reads from.
//!
//! # Where each field comes from
//!
//! | Field | Upstream | Written by |
//! |---|---|---|
//! | [`Reading::context_tokens`] | `meta["last_context_tokens"]` | `account()` (`agent.Agent.account`) |
//! | [`Reading::window`] | `cfg["context_window"]`, `0` when unset | caller, same rule as `statusline` |
//! | [`Reading::cost_usd`] | `meta["cost_usd"]` | `account()` (`agent.Agent.account`, `round(…, 6)`) |
//! | [`Reading::cost_known`] | `meta.get("cost_known", True)` | `account()` sets it `False` only (`agent.Agent.account`) |
//! | [`Reading::elapsed_s`] | `meta["elapsed_s"]` | `save_meta()` (`agent.Agent.account`, `round(…, 1)`) |

use serde_json::Value;

/// One meter reading.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// The input size of the most recent request (`meta.last_context_tokens`, `agent.Agent.account`). Total input,
    /// cache reads and writes included — not "new content".
    pub context_tokens: u64,
    /// The configured context window (`cfg.context_window`); `0` means "not configured", which is how the
    /// status line knows to drop its `" / N"` segment (`agent.Agent.account`).
    pub window: u64,
    /// The session's accumulated cost, exactly as `account()` accumulated it (`meta.cost_usd`, `agent.Agent.account`).
    ///
    /// This is a pass-through even when [`Reading::cost_known`] is `false`: the meter is not allowed to turn an
    /// unknown price into a known-looking zero.
    pub cost_usd: f64,
    /// `meta.get("cost_known", True)` (`agent.Agent._outcome`). `false` means "some call in this session could not be
    /// priced", and it never returns to `true` — see [`merge_known`].
    pub cost_known: bool,
    /// `meta.elapsed_s`, which `save_meta()` already rounded to one decimal (`agent.Agent._outcome`).
    ///
    /// The meter does not re-read the clock: live elapsed time is `now() - meta.t0`, which belongs to the status
    /// line (`agent.Agent._outcome`), not to a pure reading.
    pub elapsed_s: f64,
}

/// Build the reading the interface shows. `None` cost means the price table had no entry.
pub fn reading(meta: &Value, context_window: u64) -> Reading {
    Reading {
        context_tokens: meta_u64(meta, "last_context_tokens"),
        window: context_window,
        // No pricing happens here on purpose: whatever `account()` stored is what the person sees. A model that
        // is absent from the price table still reads back its accumulated `cost_usd` instead of a computed `0.0`.
        cost_usd: meta_f64(meta, "cost_usd"),
        cost_known: meta.get("cost_known").and_then(Value::as_bool).unwrap_or(true),
        elapsed_s: round_1(meta_f64(meta, "elapsed_s")),
    }
}

/// `cost_known` is one-way: once the runtime could not price a call, later readings stay unknown.
///
/// Upstream achieves this by never resetting the flag: `account()` assigns `meta["cost_known"] = False` and no
/// other statement writes `True` (`agent.now`; `docs/02-runtime-agent-loop.md` §8.1 "cost_known: 只置 False").
/// `previous && now` is the same rule stated as a fold, so a caller that keeps readings across turns cannot
/// resurrect a known cost by pricing a later model.
pub fn merge_known(previous: bool, now: bool) -> bool {
    previous && now
}

fn meta_u64(meta: &Value, key: &str) -> u64 {
    meta.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn meta_f64(meta: &Value, key: &str) -> f64 {
    meta.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// `round(value, 1)` as `save_meta()` writes it (`agent.Agent.save_meta`): Python's `round` on a float, i.e. the exact
/// binary value expanded and rounded half-to-even. `format!` uses the same rule, so `12.25 -> 12.2` and
/// `12.35 -> 12.3` rather than `12.4` (the `f64` nearest `12.35` is just below it).
///
/// Non-finite values are left alone: Python would raise, and a broken meta should not produce a NaN that then
/// renders as a cost or a duration.
fn round_1(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{value:.1}").parse::<f64>().unwrap_or(value)
}
