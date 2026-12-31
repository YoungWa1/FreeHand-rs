//! Small shared helpers of the turn loop: status line, persistence, logging and JSON/meta utilities.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// `handle_refusal(resp)` (`agent.Agent.handle_refusal`): the response's refusal marker, including the older shape where the
/// marker is a `refusal` content part rather than a top-level field. `None` means a normal reply.
pub(super) fn refusal_details(reply: &ModelReply) -> Option<Value> {
    if let Some(details) = &reply.refusal {
        return Some(details.clone());
    }
    for item in &reply.items {
        if ItemKind::of(item) != ItemKind::Message {
            continue;
        }
        let parts = item.get(ik::CONTENT).and_then(Value::as_array);
        if parts.is_some_and(|parts| parts.iter().any(|part| ItemKind::of(part) == ItemKind::Refusal)) {
            return Some(json!({"type": "refusal"}));
        }
    }
    None
}
/// `cfg.get(k::PROGRESS_UPDATES) is True` (`agent.Agent.submit`): only the JSON boolean enables the reminder, so `1`,
/// `"true"` and a missing key all leave it off.
pub(super) fn progress_enabled(cfg: &Value) -> bool {
    CfgSettings::new(cfg).progress_updates()
}

/// `append_note()` (`agent.Agent.append_note`): a harness note straight into the provider, bypassing the `notes` queue.
pub(super) fn append_note(ctx: &mut TurnCtx<'_>, text: &str) {
    let note = ctx.env.client.note(text);
    ctx.state.store.items.push(note);
}

/// `agent.Agent.submit`: drain the inbox into `user` items, in delivery order, before the turn counter moves.
///
/// Journal and observer differ on purpose: the journal records the image *count* (`images=len(images)`), the
/// observer the image parts themselves, because the interface redraws them.
pub(super) fn consume_pending(ctx: &mut TurnCtx<'_>, rollback: Option<&mut Vec<Value>>) -> Result<(), ModelFailure> {
    let Some(inbox) = ctx.env.inbox else {
        return Ok(());
    };
    let pending = {
        let mut guard = inbox.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut *guard)
    };
    if pending.is_empty() {
        return Ok(());
    }
    let mut rollback = rollback;
    for message in &pending {
        let item = append_user(ctx, &message.text, &message.images);
        if let Some(items) = rollback.as_deref_mut() {
            // `rollback[0].append(message.copy())` (0.2.0): a message that arrived while the forced summary was
            // running belongs to the history a rejected compaction puts back.
            items.push(item);
        }
    }
    // `if pending: self.save_transcript(); self.save_meta()` (0.2.1): once a message is shown as delivered it
    // must be resumable even after a restart.
    if !pending.is_empty() {
        save_transcript_now(ctx, true)?;
        save_meta_now(ctx)?;
    }
    for message in &pending {
        journal_event(
            ctx,
            "user",
            json!({"text": message.text, "queued": true, "images": message.images.len()}),
        );
        observe(
            ctx,
            "delivered",
            json!({"text": message.text, "images": message.images}),
        );
    }
    Ok(())
}

/// `_append_user(text, images)` (`agent.Agent._append_user`, 0.2.0): the user message every path appends.
///
/// Two things make it more than an append: while an edit is pending, the item joins the edit tail (so a rejected
/// edit restores it), and an image it carries is captured first, so the transcript and the tail share the snapshot
/// rather than the inline attachment.
pub(super) fn append_user(ctx: &mut TurnCtx<'_>, text: &str, images: &[Value]) -> Value {
    let mut item = ctx.env.client.user_parts(text, images);
    if ctx.state.store.edited_pending && !images.is_empty() {
        if let Some(captured) =
            crate::agent::capture_transcript_images(ctx.env.cfg, ctx.env.dir, std::slice::from_ref(&item))
                .into_iter()
                .next()
        {
            item = captured;
        }
    }
    ctx.state.store.items.push(item.clone());
    if ctx.state.store.edited_pending {
        let mut tail = edit_tail(ctx.state.meta);
        tail.push(item.clone());
        set_edit_tail(ctx.state.meta, Some(&tail));
    }
    item
}

/// `status_line()` (`agent.Agent.status_line`).
pub(super) fn status_line(ctx: &TurnCtx<'_>) -> String {
    // One typed read of the nine `meta` fields the line shows, in place of nine separate lookups: the defaults
    // (`0`, `0.0`, `cost_known = true`) are the ones the free accessors used, so the rendered line cannot move.
    let counters = meta::snapshot(ctx.state.meta);
    let meter = statusline::Meter {
        turns: counters.turn,
        bash_calls: counters.bash_calls,
        input_tokens: counters.input_tokens,
        cached_tokens: counters.cached_tokens,
        output_tokens: counters.output_tokens,
        context_tokens: counters.last_context_tokens,
        context_window: ctx
            .env
            .cfg
            .get("context_window")
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0)
            .map(|value| value as u64)
            .unwrap_or(0),
        cost: counters.cost_known.then_some(counters.cost_usd),
        elapsed_s: now(ctx) - counters.t0,
    };
    let model = CfgSettings::new(ctx.env.cfg).model().unwrap_or("");
    let provider = CfgSettings::new(ctx.env.cfg).provider().unwrap_or("");
    let mut meter = meter;
    // 0.1.6: Copilot shows its tool-loop estimate until the next call reports usage.
    if provider == freehand_providers::COPILOT {
        if let Some(estimate) = ctx.state.context_est {
            meter.context_tokens = estimate;
        }
    }
    statusline::status_line(&meter, model, provider)
}

/// The `status_line` config: `cfg.get("status_line", True)`, i.e. missing means on and `null` means off.
pub(super) fn status_line_enabled(cfg: &Value) -> bool {
    match cfg.get(k::STATUS_LINE) {
        None => true,
        Some(value) => py_truthy(value),
    }
}

/// `int(self.cfg.get(k::MAX_TURNS) or 10**9)` (`agent.Agent.run_turn`): the loop budget of **one run**, not of the session.
/// The comparison that uses it subtracts the turn the run started on (`run_turn`), so `meta["turn"]` may keep
/// accumulating while every `-c/--resume` gets the full budget again.
pub(super) fn max_turns(cfg: &Value) -> u64 {
    match cfg.get(k::MAX_TURNS).and_then(int_float) {
        Some(value) if value > 0 => value as u64,
        _ => 1_000_000_000,
    }
}

/// `if self.cfg.get(k::MAX_COST_USD) and m["cost_usd"] >= float(...)` (`agent.Agent.submit`).
/// `agent.Agent._budget_stop` (0.1.6): the person-facing reason to stop for `max_cost_usd`, if any.
pub(super) fn budget_stop(meta: &Value, cfg: &Value) -> Option<String> {
    let limit = CfgSettings::new(cfg).max_cost_usd()?;
    let limit_text = freehand_core::py::py_str(limit);
    if !meta.get("cost_known").map(py_truthy).unwrap_or(true) {
        return Some(format!(
            "Cannot enforce max_cost_usd={limit_text}: past spending is unknown. Start a new session with known pricing (pricing_per_token) and a remaining budget. Setting prices now cannot recover past costs."
        ));
    }
    let limit_value = limit.as_f64().unwrap_or(0.0);
    let cost = meta.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
    if cost >= limit_value {
        return Some(format!("max_cost_usd={limit_text} reached"));
    }
    None
}

pub(super) fn out_path(ctx: &TurnCtx<'_>, k: usize) -> PathBuf {
    let turn = meta_u64(ctx.state.meta, meta::TURN);
    ctx.env
        .dir
        .join("log")
        .join("outputs")
        .join(format!("t{turn:03}_c{k}.txt"))
}

/// `_wincompat.default_workdir`: the configured workdir, or `dir/work` when the config has none (the Python
/// default `/app` is container-only).
pub(super) fn workdir(ctx: &TurnCtx<'_>) -> PathBuf {
    match CfgSettings::new(ctx.env.cfg).workdir() {
        Some(text) if !text.is_empty() && text != "/app" => PathBuf::from(text),
        _ => ctx.env.dir.join("work"),
    }
}

/// The counters `agent.Agent.__init__` starts from, so a caller that passes only a partial `meta` still gets the same
/// numbers and a full `meta.json`.
pub(super) fn ensure_meta(ctx: &mut TurnCtx<'_>) {
    // The set and its order live in [`meta::backfill`], where a unit test pins them against the loop this replaced.
    // The clock is read only when `t0` is actually about to be written: tests inject a clock and count its calls.
    let t0 = if ctx.state.meta.get(meta::T0).is_none() {
        now(ctx)
    } else {
        0.0
    };
    meta::backfill(ctx.state.meta, t0);
}

pub(super) fn journal_event(ctx: &TurnCtx<'_>, kind: &str, fields: Value) {
    // `journal(kind, **fields)` always writes `meta["turn"]` (`agent.now`), so every call site carries the turn
    // the loop is on now — the loop owns `meta`, and the journal signature only accepts plain fields.
    let fields = match fields {
        Value::Object(mut fields) => {
            if !fields.contains_key("turn") {
                fields.insert("turn".to_string(), json!(meta_u64(ctx.state.meta, meta::TURN)));
            }
            Value::Object(fields)
        }
        other => other,
    };
    // The journal is an audit log: a full disk must not change what the model sees, and upstream's main() would
    // turn an OSError here into a crash report. The bytes on stdout/stderr are not part of this port's contract.
    let _ = journal::journal_event(ctx.env.dir, kind, fields);
}

pub(super) fn observe(ctx: &TurnCtx<'_>, kind: &str, data: Value) {
    if let Some(observer) = &ctx.io.observer {
        // `agent.Agent.observe`: a display problem must never stop the agent.
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| observer(kind, data)));
    }
}

/// `log()` (`agent.Agent.observe`): append one stamped line to `log/harness.log` and tell the observer.
pub(super) fn log(ctx: &TurnCtx<'_>, message: &str) {
    use std::io::Write;
    let log_dir = ctx.env.dir.join("log");
    let _ = std::fs::create_dir_all(&log_dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("harness.log"))
    {
        let _ = writeln!(file, "{} {message}", crate::agent::clock_hms());
    }
    observe(ctx, "log", json!({"message": message}));
}

pub(super) fn is_cancelled(ctx: &TurnCtx<'_>) -> bool {
    ctx.io.cancel.as_ref().is_some_and(|token| token.is_cancelled())
}

/// The gate wait `tool_bash` does before it reads the command (`agent.Agent.tool_bash`): `true` when the snapshot is
/// done, `false` when the person cancelled while waiting.
///
/// Upstream polls with `Event.wait(0.2)` and calls `_check_cancel()` between polls, i.e. a cancel is noticed at the
/// end of the current 200 ms slice. The loop here is async, so the same 200 ms granularity is a `sleep` that
/// `Cancelled` can interrupt: a stop takes effect immediately instead of up to 200 ms later. Nothing spins — every
/// iteration either returns or sleeps — and the gate's own blocking [`crate::agent::ToolsGate::wait`] (which callers
/// outside the runtime use) still reports `false` exactly when its timeout expires.
///
/// The already-open case returns before the first sleep, so the second and later commands of a turn wait zero
/// (`docs/04-modules-extras.md` §4.7: the gate is per turn, not per command).
pub(super) async fn wait_for_tools_gate(ctx: &TurnCtx<'_>, gate: &crate::agent::ToolsGate) -> bool {
    loop {
        if gate.is_open() {
            return true;
        }
        if is_cancelled(ctx) {
            return false;
        }
        match &ctx.io.cancel {
            Some(token) => tokio::select! {
                _ = token.cancelled() => return false,
                _ = tokio::time::sleep(TOOLS_GATE_POLL) => {}
            },
            None => tokio::time::sleep(TOOLS_GATE_POLL).await,
        }
    }
}

/// `_sleep` (`agent.Agent._sleep`): a cancelled sleep returns immediately and ends the turn.
pub(super) async fn sleep_cancellable(ctx: &TurnCtx<'_>, seconds: f64) -> bool {
    let duration = Duration::from_secs_f64(seconds.max(0.0));
    match &ctx.io.cancel {
        Some(token) => tokio::select! {
            _ = token.cancelled() => true,
            _ = tokio::time::sleep(duration) => false,
        },
        None => {
            tokio::time::sleep(duration).await;
            false
        }
    }
}

pub(super) fn now(ctx: &TurnCtx<'_>) -> f64 {
    if let Some(clock) = ctx.io.clock {
        clock()
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs_f64())
            .unwrap_or(0.0)
    }
}

pub(super) fn io_failure(context: &str, error: std::io::Error) -> ModelFailure {
    ModelFailure::new(format!("{context}: {error}"))
}

/// `json.loads(call["arguments"])`, defaulting to `{}` for the empty string (`agent.Agent.run_turn`).
pub(super) fn parse_arguments(value: Option<&Value>) -> Result<Value, String> {
    match value {
        None => Ok(json!({})),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(json!({})),
        Some(Value::String(text)) => serde_json::from_str(text).map_err(|error| error.to_string()),
        Some(other) => Ok(other.clone()),
    }
}

/// `int(float(value))`, as `tool_bash` parses `timeout_s` (`agent.Agent.tool_bash`).
pub(super) fn int_float(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_f64().map(|float| float as i64),
        Value::String(text) => text.trim().parse::<f64>().ok().map(|float| float as i64),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

pub(super) fn meta_u64(meta: &Value, key: &str) -> u64 {
    meta.get(key)
        .and_then(Value::as_u64)
        .or_else(|| meta.get(key).and_then(Value::as_f64).map(|value| value.max(0.0) as u64))
        .unwrap_or(0)
}

pub(super) fn meta_f64(meta: &Value, key: &str) -> f64 {
    meta.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

pub(super) fn bump(meta: &mut Value, key: &str, delta: i64) {
    // Same rule as `agent::bump` (X C9): integral floats count and overflow saturates instead of panicking.
    let current = match meta.get(key) {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .map(|value| value as i64)
            })
            .unwrap_or(0),
        _ => 0,
    };
    set(meta, key, json!(current.saturating_add(delta)));
}

pub(super) fn bump_f64(meta: &mut Value, key: &str, delta: f64) {
    let next = meta_f64(meta, key) + delta;
    set_f64(meta, key, next);
}

pub(super) fn set(meta: &mut Value, key: &str, value: Value) {
    if let Some(map) = meta.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

pub(super) fn set_f64(meta: &mut Value, key: &str, value: f64) {
    set(meta, key, Value::from(value));
}

pub(super) fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// Python's `round(x, 1)`, which is ties-to-even on the value's *exact* decimal expansion.
///
/// `(x * 10.0).round_ties_even() / 10.0` looks equivalent but is not: multiplying by ten introduces its own
/// rounding error before the tie is resolved, so `0.15` (stored just below 0.15) came out `0.2` where Python says
/// `0.1`. The fixed-precision formatter rounds the exact binary value with ties to even, which is the same rule
/// `freehand_core::pricing::round6` uses for the cost counter, and reproduces `2.25 -> 2.2`.
pub(super) fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

pub(super) fn py_bool(value: Option<&Value>, default: bool) -> bool {
    value.map(py_truthy).unwrap_or(default)
}

/// The recovery regexes of `agent.Agent.interrupted` as plain case-insensitive word checks; the branch only needs "does the
/// body mention effort", not the exact group boundaries.
pub(super) fn body_matches(body: &str, words: &[&str]) -> bool {
    let lower = body.to_lowercase();
    words.iter().any(|word| {
        let mut start = 0;
        while let Some(index) = lower[start..].find(word) {
            let at = start + index;
            let before_ok = at == 0
                || !lower[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
            let after = at + word.len();
            let after_ok = after >= lower.len()
                || !lower[after..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
            if before_ok && after_ok {
                return true;
            }
            start = at + word.len();
        }
        false
    })
}

/// Python's `f"{value:g}"` for the retry log lines (`agent.Agent.credentials`, `1779`).
pub(super) fn fmt_g(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        let mut text = format!("{value}");
        if text.contains('.') {
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        text
    }
}

/// Python slicing by characters, not bytes (`shown[:1500]` in the revert note).
pub(super) fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    text.chars().take(limit).collect()
}
