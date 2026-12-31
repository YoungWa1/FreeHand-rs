//! Usage accounting, pricing and cache keep-alive state.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// One reply's usage counters, read out of the service's `usage` object once (`agent.Agent.call_model`).
///
/// [`ModelReply::usage`] stays the wire [`Value`]: the journal, the status line and the provider layer all carry it
/// unmodified. The parsing happens here and nowhere else — a missing field is `0` (`usage.get(k, 0)`), and the
/// `as_f64` step keeps Python's `int()`-of-a-float conversion (`123.0` -> `123`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ReportedUsage {
    /// `usage.input_tokens`.
    pub(super) input: i64,
    /// `usage.input_tokens_details.cached_tokens`.
    pub(super) cached: i64,
    /// `usage.input_tokens_details.cache_write_tokens`.
    pub(super) written: i64,
    /// `usage.output_tokens`.
    pub(super) output: i64,
    /// `usage.output_tokens_details.reasoning_tokens`.
    pub(super) reasoning: i64,
}

impl ReportedUsage {
    /// The counters of a reply's `usage` object, with a missing object or field reading as `0`.
    pub(super) fn from_wire(usage: Option<&Map<String, Value>>) -> Self {
        let number = |key: &str| {
            usage
                .and_then(|map| map.get(key))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as i64
        };
        let nested = |outer: &str, inner: &str| {
            usage
                .and_then(|map| map.get(outer))
                .and_then(Value::as_object)
                .and_then(|map| map.get(inner))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as i64
        };
        Self {
            input: number("input_tokens"),
            cached: nested("input_tokens_details", "cached_tokens"),
            written: nested("input_tokens_details", "cache_write_tokens"),
            output: number("output_tokens"),
            reasoning: nested("output_tokens_details", "reasoning_tokens"),
        }
    }
}

/// `account()` (`agent.Agent.journal`): usage counters, the cost, and the `model_call` journal line.
pub(super) fn account(ctx: &mut TurnCtx<'_>, reply: &ModelReply) {
    let reported = ReportedUsage::from_wire(reply.usage.as_object());

    let priced = crate::agent::py_str(ctx.env.cfg.get(k::MODEL));
    let (cost, known) = usage_cost(ctx.env.cfg, &priced, &reported, reply.usage.as_object());

    bump(ctx.state.meta, meta::MODEL_CALLS, 1);
    bump(ctx.state.meta, meta::INPUT_TOKENS, reported.input);
    bump(ctx.state.meta, meta::CACHED_TOKENS, reported.cached);
    bump(ctx.state.meta, meta::CACHE_WRITE_TOKENS, reported.written);
    bump(ctx.state.meta, meta::OUTPUT_TOKENS, reported.output);
    bump(ctx.state.meta, meta::REASONING_TOKENS, reported.reasoning);
    let total = round6(meta_f64(ctx.state.meta, meta::COST_USD) + cost);
    set_f64(ctx.state.meta, meta::COST_USD, total);
    if !known {
        set(ctx.state.meta, meta::COST_KNOWN, Value::Bool(false));
    }
    // `agent.Agent.account` (0.1.6): Copilot reports its active prompt window and the imported context size.
    if compaction::provider_name(ctx.env.cfg) == "copilot" {
        if let Some(limit) = reply.provider_context_window.filter(|limit| *limit > 0) {
            if let Some(model) = ctx.env.cfg.get(k::MODEL).cloned() {
                set(
                    ctx.state.meta,
                    meta::COPILOT_WINDOW,
                    json!({"model": model, "limit": limit}),
                );
            }
        }
    }
    ctx.state.cache_tokens = (reported.cached.max(0) + reported.written.max(0)) as u64;
    let context = if compaction::provider_name(ctx.env.cfg) == "copilot" {
        let reported = reply
            .provider_context_tokens
            .filter(|tokens| *tokens > 0)
            .map(|tokens| tokens as f64);
        reported.unwrap_or(reported_input(reply))
    } else {
        reported_input(reply)
    };
    set(ctx.state.meta, meta::LAST_CONTEXT_TOKENS, json!(context as u64));
    // `agent.Agent.account`: real usage replaces the post-edit estimate.
    ctx.state.context_est = None;
    // `agent.Agent.account`: the session accumulator is rounded to one decimal after every call, like `latency_s`.
    let latency = round1(ctx.state.last_latency_s);
    set_f64(
        ctx.state.meta,
        meta::MODEL_LATENCY_S,
        round1(meta_f64(ctx.state.meta, meta::MODEL_LATENCY_S) + latency),
    );

    let answered = reply.model.clone().map(Value::String).unwrap_or(Value::Null);
    let mut fields = Map::new();
    fields.insert("request".to_string(), json!(ctx.state.last_request.unwrap_or(0)));
    fields.insert("model".to_string(), answered);
    fields.insert("request_model".to_string(), Value::String(priced.clone()));
    if ctx.state.compacting {
        fields.insert("purpose".to_string(), json!("compaction"));
    }
    fields.insert("status".to_string(), Value::String(reply.status.clone()));
    fields.insert("input_tokens".to_string(), json!(reported.input));
    fields.insert("cached_tokens".to_string(), json!(reported.cached));
    fields.insert("cache_write_tokens".to_string(), json!(reported.written));
    fields.insert("output_tokens".to_string(), json!(reported.output));
    fields.insert("reasoning_tokens".to_string(), json!(reported.reasoning));
    fields.insert(
        "cost_usd".to_string(),
        if known { json!(round6(cost)) } else { Value::Null },
    );
    fields.insert("latency_s".to_string(), json!(latency));
    fields.insert(
        "incomplete".to_string(),
        reply.incomplete_details.clone().unwrap_or(Value::Null),
    );
    journal_event(ctx, "model_call", Value::Object(fields));
}

/// The input size the service reported for this call (`usage.input_tokens`), as the Python float `int(...)`.
pub(super) fn reported_input(reply: &ModelReply) -> f64 {
    reply
        .usage
        .get("input_tokens")
        .and_then(freehand_core::jsonnum::to_u64)
        .unwrap_or(0) as f64
}

/// `cfg["cache_keepalive_s"]` when it is a usable interval (`0 < value < 300`, not a bool).
pub(super) fn keepalive_interval(cfg: &Value) -> Option<f64> {
    match cfg.get(k::CACHE_KEEPALIVE_S) {
        Some(Value::Number(number)) => number.as_f64().filter(|seconds| *seconds > 0.0 && *seconds < 300.0),
        _ => None,
    }
}

/// The read/write cache rates for a model at this input size, from the same tables `usage_cost` uses.
pub(super) fn keepalive_rates(cfg: &Value, model: &str, input: u64) -> Option<(f64, f64)> {
    let rates = rates_for(cfg, model, input as i64, true, false)?;
    (rates.cached_input > 0.0 && rates.cached_input < rates.cache_write)
        .then_some((rates.cached_input, rates.cache_write))
}

/// `_rates(inp, table=True, byok=False)` (`agent.Agent._rates`, 0.2.2): `pricing_per_token` if configured, else the
/// built-in table (unless `table` is false for a reported bring-your-own-key total), else the catalogue cache.
/// A dotted Claude slug such as `claude-sonnet-5.5` finds the table's hyphenated key only on a BYOK call.
pub(super) fn rates_for(cfg: &Value, model: &str, input: i64, table: bool, byok: bool) -> Option<Rates> {
    let pricing = CfgSettings::new(cfg)
        .pricing_per_token()
        .filter(|pricing| !pricing.is_empty());
    if pricing.is_none() && table {
        let base = base_model(model);
        if let Some(found) = lookup_pricing(&base) {
            return Some(match found.long {
                Some(long) if input > found.long_above as i64 => long,
                _ => found.base,
            });
        }
        if let Some(found) = cached_pricing(model) {
            return Some(rates_at(&found, input));
        }
        if byok && base.starts_with("claude-") && base.contains('.') {
            if let Some(found) = lookup_pricing(&base.replace('.', "-")) {
                return Some(match found.long {
                    Some(long) if input > found.long_above as i64 => long,
                    _ => found.base,
                });
            }
        }
        return None;
    }
    pricing.map(|pricing| rates_at(pricing, input))
}

/// The long-context tier of one map-shaped price table (`pricing_per_token` or `models.json`).
pub(super) fn rates_at(pricing: &Map<String, Value>, input: i64) -> Rates {
    if let Some(long) = pricing
        .get("long")
        .and_then(Value::as_object)
        .filter(|long| !long.is_empty())
    {
        let above = pricing
            .get("long_above")
            .and_then(Value::as_f64)
            .filter(|value| *value != 0.0)
            .map(|value| value as i64)
            .unwrap_or(LONG_CONTEXT_ABOVE as i64);
        if input > above {
            return rates_from(long);
        }
    }
    rates_from(pricing)
}

/// After a call: remember the exact Anthropic prefix for cache keep-alive while tools run (0.1.6).
pub(super) fn prepare_keepalive(ctx: &mut TurnCtx<'_>, reply: &ModelReply) {
    ctx.state.keepalive_wire = None;
    ctx.state.keepalive_t0 = None;
    if compaction::provider_name(ctx.env.cfg) != "anthropic" {
        return;
    }
    if keepalive_interval(ctx.env.cfg).is_none() || reply.stop_reason.as_deref() != Some("tool_use") {
        return;
    }
    let usage = ReportedUsage::from_wire(reply.usage.as_object());
    let tokens = (usage.cached.max(0) + usage.written.max(0)) as u64;
    ctx.state.cache_tokens = tokens;
    if tokens == 0 {
        return;
    }
    if let Some(wire) = ctx.env.client.anthropic_wire() {
        ctx.state.keepalive_wire = Some(wire);
        ctx.state.keepalive_t0 = ctx.state.request_started.or_else(|| Some(now(ctx)));
        ctx.state.keepalive_tokens = tokens;
    }
}

/// One keep-alive outcome collected while a command ran; applied to the session counters after it finishes.
pub(super) enum KeepaliveEvent {
    Ok {
        usage: Value,
        hit: bool,
        cost: f64,
        known: bool,
    },
    Failed {
        status: Option<u16>,
    },
}

pub(super) fn apply_keepalive(ctx: &mut TurnCtx<'_>, event: KeepaliveEvent) {
    match event {
        KeepaliveEvent::Ok {
            usage,
            hit,
            cost,
            known,
        } => {
            let reported = ReportedUsage::from_wire(usage.as_object());
            bump(ctx.state.meta, meta::INPUT_TOKENS, reported.input);
            bump(ctx.state.meta, meta::CACHED_TOKENS, reported.cached);
            bump(ctx.state.meta, meta::CACHE_WRITE_TOKENS, reported.written);
            bump(ctx.state.meta, meta::OUTPUT_TOKENS, reported.output);
            bump(ctx.state.meta, meta::REASONING_TOKENS, reported.reasoning);
            let total = round6(meta_f64(ctx.state.meta, meta::COST_USD) + if known { cost } else { 0.0 });
            set_f64(ctx.state.meta, meta::COST_USD, total);
            if !known {
                set(ctx.state.meta, meta::COST_KNOWN, Value::Bool(false));
            }
            bump(ctx.state.meta, "cache_keepalives", 1);
            let cp = round6(meta_f64(ctx.state.meta, "cache_keepalive_cost_usd") + if known { cost } else { 0.0 });
            set_f64(ctx.state.meta, "cache_keepalive_cost_usd", cp);
            if !hit {
                ctx.state.keepalive_wire = None;
                ctx.state.keepalive_t0 = None;
            } else {
                // A hit kept the cached prefix alive; the next refresh is due one interval after this one.
                ctx.state.keepalive_t0 = Some(now(ctx));
            }
            journal_event(
                ctx,
                "cache_keepalive",
                json!({
                    "ok": true, "hit": hit, "input_tokens": reported.input, "cached_tokens": reported.cached,
                    "cache_write_tokens": reported.written, "output_tokens": reported.output,
                    "cost_usd": if known { json!(round6(cost)) } else { Value::Null },
                }),
            );
        }
        KeepaliveEvent::Failed { status } => {
            ctx.state.keepalive_wire = None;
            ctx.state.keepalive_t0 = None;
            journal_event(ctx, "cache_keepalive", json!({"ok": false, "status": status}));
        }
    }
}

/// The cost of one call: `pricing_per_token` if configured, else the built-in table, else the price the service
/// reported. `None` cost with `known = false` drops the cost segment from the status line (`agent.Agent.account`).
///
/// 0.2.2: when the usage carries `byok_cost_usd` (even `null`), that reported total replaces the price table unless
/// `pricing_per_token` is configured; `byok_cost_usd: null` falls back to the table (with the dotted-Claude slug).
pub(super) fn usage_cost(
    cfg: &Value,
    model: &str,
    usage: &ReportedUsage,
    usage_map: Option<&Map<String, Value>>,
) -> (f64, bool) {
    // `agent.Agent.account` computes `max(input - cached - written, 0)` in integers; negative wire values (which no
    // service sends) clamp to zero before the `u64` conversion, so `Usage::plain`'s `saturating_sub` sees the same
    // buckets the Python subtraction did. The long-tier thresholds below still compare the *unclamped* `i64`
    // counts, which is the comparison `agent.Agent.account` makes.
    let tokens = Usage {
        input: usage.input.max(0) as u64,
        cached: usage.cached.max(0) as u64,
        written: usage.written.max(0) as u64,
        output: usage.output.max(0) as u64,
    };

    let byok = usage_map.is_some_and(|map| map.contains_key("byok_cost_usd"));
    let reported_cost = usage_map.and_then(|map| map.get(if byok { "byok_cost_usd" } else { "cost_usd" }));
    // Python `isinstance(reported_cost, (int, float))`: booleans are integers there.
    let reported = reported_cost.and_then(|value| match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    });
    let table = !byok || reported_cost.is_none_or(Value::is_null);
    if let Some(rates) = rates_for(cfg, model, usage.input, table, byok) {
        return (cost_at(&rates, &tokens), true);
    }
    if let Some(cost) = reported {
        return (cost, true);
    }
    (0.0, false)
}

/// `agent.cached_pricing`: per-token pricing from `$FREEHAND_HOME/models.json`, looked up by the exact model, its
/// base name, then the lower-cased base name.
pub(super) fn cached_pricing(model: &str) -> Option<Map<String, Value>> {
    let text = freehand_core::fsutil::read_text(freehand_session::paths::models_json()).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let models = data.get("models")?.as_object()?;
    let base = base_model(model);
    for key in [model.to_string(), base.clone(), base.to_lowercase()] {
        if let Some(pricing) = models
            .get(&key)
            .and_then(|entry| entry.get("pricing"))
            .and_then(Value::as_object)
        {
            return Some(pricing.clone());
        }
    }
    None
}

pub(super) fn rates_from(map: &Map<String, Value>) -> Rates {
    let number = |key: &str| map.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let input = number("input");
    Rates {
        input,
        cached_input: if map.contains_key("cached_input") {
            number("cached_input")
        } else {
            input
        },
        cache_write: if map.contains_key("cache_write") {
            number("cache_write")
        } else {
            input
        },
        output: number("output"),
    }
}
