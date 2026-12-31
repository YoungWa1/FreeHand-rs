//! Compaction orchestration for one turn.
//!
//! Moved out of `turn.rs` unchanged apart from the lazy rollback snapshot.

use super::*;

/// `cfg["context_window"]` as a token count; `0` means "not configured", which [`compaction::threshold`] receives
/// as "no window" the way a missing key does upstream.
pub(super) fn context_window(cfg: &Value) -> u64 {
    cfg.get(k::CONTEXT_WINDOW)
        .and_then(int_float)
        .filter(|value| *value > 0)
        .unwrap_or(0) as u64
}

/// `agent.Agent.run_turn`: the message patterns the API uses for a context that no longer fits.
pub(super) fn context_length_error(body: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)context (length|window)|maximum context|prompt is too long|input token count.*exceeds|exceeded the model's context size",
        )
        .expect("the context-length regex is valid")
    })
    .is_match(body)
}

/// The `context_full` summary (`agent.Agent.run_turn`): the window and the last request's real input size, so the
/// person can see how far over the line the turn was.
pub(super) fn context_full_message(ctx: &TurnCtx<'_>) -> String {
    let window = context_window(ctx.env.cfg);
    let window = if window > 0 {
        format!(" of {}", group_thousands(window as i64))
    } else {
        String::new()
    };
    let last = meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS);
    format!(
        "the context no longer fits the model's window{window} tokens \
         (last request: {} tokens before this turn)",
        group_thousands(last as i64)
    )
}

/// `f"{n:,}"`: GB/T-style three-digit grouping, which is what Python's comma format writes for these counts.
pub(super) fn group_thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// `compaction_event(kind, **fields)` (`agent.Agent.compaction_event`): journal and observer, in that order.
pub(super) fn compaction_event(ctx: &TurnCtx<'_>, kind: &str, fields: Value) {
    journal_event(ctx, kind, fields.clone());
    observe(ctx, kind, fields);
}

/// `compact_context(force=False)` (`agent.Agent.compact_context`): replace the old part of the transcript with a summary.
///
/// `Ok(false)` is upstream's `False` — nothing was done, or the attempt failed in a way that must not end the turn
/// (the failure is journaled as `compaction_failed`). `Ok(true)` means `ctx.state.store.items` was replaced and saved.
/// A summary call is a real model call: it goes through [`call_model_with`], is accounted in `meta`, and its
/// stream events are suppressed exactly like `_on_stream`'s `_compacting` check (`agent.Agent._on_stream`).
pub(super) async fn compact_context(
    ctx: &mut TurnCtx<'_>,
    force: bool,
    rollback: &mut Option<(Vec<Value>, bool)>,
) -> Result<bool, RunErr> {
    let enabled = compaction::settings(ctx.env.cfg).enabled;
    let reason = if force {
        "overflow"
    } else if enabled {
        "threshold"
    } else {
        "fallback"
    };
    let window = context_window(ctx.env.cfg);
    let provider = compaction::provider_name(ctx.env.cfg);
    let plan = if force {
        compaction::plan_forced_with(&ctx.state.store.items, window, ctx.env.cfg, ctx.state.meta, &provider)
    } else {
        compaction::plan_with(&ctx.state.store.items, window, ctx.env.cfg, ctx.state.meta, &provider)
    };
    let Some(plan) = plan else {
        return Ok(false);
    };
    // `agent.Agent.compact_context`: the stop button wins over a compaction that has not sent anything yet.
    if is_cancelled(ctx) {
        return Err(RunErr::Cancelled);
    }
    // `agent.Agent.compact_context` (0.2.0): a follow-up may change the retained tail without changing the paid summary
    // request at all, so the fingerprint is taken over the requests themselves. A compaction the service already
    // rejected is not paid for twice.
    let request = compaction::summary_request(&ctx.state.store.items, &plan);
    let summary_key = compaction::fingerprint(request.get("requests").unwrap_or(&Value::Null));
    if ctx.state.meta.get(meta::REJECTED_COMPACTION).and_then(Value::as_str) == Some(summary_key.as_str()) {
        return Ok(false);
    }

    let before = plan.tokens_before;
    let original_sha = ctx.state.store.transcript_sha.clone();
    // `last_context, context_est = meta["last_context_tokens"], self.context_est` (`agent.Agent.account`). The summary
    // call's `account()` overwrites the first; `finally` puts the real value back and persists it.
    let saved = compaction::snapshot_accounting(ctx.state.meta, ctx.state.context_est);
    observe(
        ctx,
        "compaction_start",
        json!({"tokens_before": before, "reason": reason}),
    );

    // The transcript stays where it is while the summary runs: `summarize` builds its own owned request bodies from
    // it (`compaction::summary_request` clones what it needs) and never mutates the list, so the old move-out /
    // move-back dance bought nothing and is gone. Nothing else can observe the list mid-summary either — the loop
    // is the only holder of `&mut TurnCtx` and it is awaiting here.
    ctx.state.compacting = true;
    let outcome = summarize(ctx, &request).await;
    ctx.state.compacting = false;

    // `finally` (`agent.Agent.cancel`): restore the real counters and save `meta` on success, failure and cancel
    // alike — the summary request leaves its own input size behind otherwise.
    compaction::restore_on_failure(ctx.state.meta, saved);
    ctx.state.context_est = saved.context_est;
    if let Err(error) = save_meta_now(ctx) {
        return Err(RunErr::Failed(error));
    }

    let summary = match outcome {
        Ok(summary) => summary,
        Err(RunErr::Cancelled) => return Err(RunErr::Cancelled),
        Err(RunErr::Failed(failure)) => {
            compaction_event(ctx, "compaction_failed", json!({"error": failure.message}));
            return Ok(false);
        }
    };

    // `agent.Agent.compact_context`: a summary that is empty or does not shrink the context must not be kept.
    let mut replacement_items = compaction::apply(&ctx.state.store.items, &summary, &plan);
    // 0.2.0: signed thinking (Anthropic) and encrypted reasoning (Responses) belong to the prefix the summary
    // replaced, so both providers lose it here. `apply` clones what it keeps, so the rollback history and the
    // archive still hold the original items.
    let strip_reasoning = matches!(
        compaction::provider_name(ctx.env.cfg).as_str(),
        "anthropic" | freehand_providers::RESPONSES
    );
    if strip_reasoning && replacement_items.len() > 1 {
        let mut kept: Vec<Value> = replacement_items.split_off(1);
        ctx.env.client.strip_reasoning(&mut kept);
        replacement_items.extend(kept);
    }
    // `agent.Agent.compact_context` (0.2.0): a Persistent session's clock item is part of the conversation, so the
    // newest deadline goes back right after the summary even when the summarized head held it.
    if crate::agent::persistent_requested(ctx.env.cfg) {
        if let Some(deadline) = crate::agent::latest_deadline(&ctx.state.store.items) {
            if !replacement_items.contains(&deadline) {
                replacement_items.insert(1.min(replacement_items.len()), deadline);
            }
        }
    }
    let replacement = Value::Array(replacement_items);
    let original = Value::Array(ctx.state.store.items.clone());
    if summary.is_empty() || compaction::estimate(&replacement) >= compaction::estimate(&original) {
        compaction_event(
            ctx,
            "compaction_failed",
            json!({"error": "the summary would not reduce the context"}),
        );
        return Ok(false);
    }

    // `agent.Agent.compact_context`: a concurrent edit of transcript.json must beat a summary of the old version.
    adopt_edits(ctx, "before the call")?;
    if ctx.state.store.transcript_sha != original_sha {
        compaction_event(
            ctx,
            "compaction_failed",
            json!({"error": "the transcript changed while summarizing; kept the edit"}),
        );
        return Ok(false);
    }

    // `agent.Agent.compact_context`: archive the pre-compaction items before replacing them.
    let turn = meta_u64(ctx.state.meta, meta::TURN) as u32;
    let archive = match compaction::write_archive(
        &ctx.env.dir.join("log").join("outputs"),
        turn,
        &random_hex8(),
        &ctx.state.store.items,
    ) {
        Ok(path) => path,
        Err(error) => {
            // `write_json` failing is an `OSError` upstream, which `compact_context` catches and reports.
            compaction_event(
                ctx,
                "compaction_failed",
                json!({"error": format!("the archive could not be written: {error}")}),
            );
            return Ok(false);
        }
    };

    let old_items = ctx.state.store.items.len();
    let replacements = match replacement {
        Value::Array(items) => items,
        _ => unreachable!("apply always returns an array"),
    };
    // `agent.Agent.compact_context`: the compaction is a context edit too.
    ctx.env.client.trace_edit(
        turn as u64,
        "compaction",
        original.as_array().map(Vec::as_slice).unwrap_or(&[]),
        &replacements,
    );
    let new_items = replacements.len();
    // Lazy rollback snapshot: only a compaction that is really about to replace the transcript pays for copying it.
    // Every earlier return is `Ok(false)` with the items untouched, so the state saved here is exactly the state at
    // the start of `compact_context` (nothing else mutated `items`/`edited_pending` on the success path).
    *rollback = Some((ctx.state.store.items.clone(), ctx.state.store.edited_pending));
    // `agent.Agent.compact_context`: remember which paid request produced this summary, for the rejection path.
    ctx.state.summary_key = summary_key;
    ctx.state.store.items = replacements;
    // `agent.Agent.compact_context`: the summary is not accepted by the API yet, so the next save must not promote it to
    // `last_good`; the stale usage anchor and the old context estimate go with the old items.
    ctx.state.store.edited_pending = true;
    if let Some(map) = ctx.state.meta.as_object_mut() {
        map.remove(crate::meta::COMPACTION_USAGE);
    }
    save_transcript_now(ctx, true)?;
    save_meta_now(ctx)?;
    // `agent.Agent.compact_context`: the accepted summary resets the prompt-cache history (`self.request_ends = []`).
    ctx.env.client.clear_request_ends();
    // `agent.Agent.compact_context`: `self.context_est = _compaction.context_tokens(self)` (F93).
    let estimated_after = compaction::context_tokens_with(
        ctx.env.cfg,
        &ctx.state.store.items,
        ctx.state.meta,
        &compaction::provider_name(ctx.env.cfg),
    );
    ctx.state.context_est = Some(estimated_after);
    compaction_event(
        ctx,
        "compaction",
        json!({
            "tokens_before": before,
            "estimated_tokens_after": estimated_after,
            "old_items": old_items,
            "new_items": new_items,
            "archive": archive.display().to_string(),
            "reason": reason,
            "fallback": !enabled,
        }),
    );
    publish_live(ctx);
    Ok(true)
}

/// The summary requests of one compaction (`agent.Agent.compact_context`), as the joined text the replacement uses.
///
/// Each request is `{items, cfg, max_output_tokens}` from [`compaction::summary_request`]; the early-messages split
/// is the second request and carries its own heading (`## Current Task (Early Messages)`), exactly as upstream.
///
/// The requests are built by the caller (0.2.0): `compact_context` fingerprints them before anything is sent, so a
/// summary the service already refused is not paid for again.
pub(super) async fn summarize(ctx: &mut TurnCtx<'_>, request: &Value) -> Result<String, RunErr> {
    if let Some(error) = request.get("error").and_then(Value::as_str) {
        return Err(RunErr::Failed(ModelFailure::new(error.to_string())));
    }
    let requests: Vec<Value> = request
        .get("requests")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    for (index, wired) in requests.iter().enumerate() {
        let request_items: Vec<Value> = wired
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let request_cfg = wired.get("cfg").cloned().unwrap_or_else(|| json!({}));
        // 0.1.6: a split summary can have spent the budget on its first part.
        if let Some(reason) = budget_stop(ctx.state.meta, ctx.env.cfg) {
            return Err(RunErr::Failed(ModelFailure::new(reason)));
        }
        // `agent.Agent.compact_context`: the same retry skeleton as a normal call, with the summary request's config.
        let reply = call_model_with(ctx, CallItems::External(&request_items), &request_cfg, None).await?;
        account(ctx, &reply);
        let Digest { calls, reply: text, .. } = ctx.env.client.digest(&reply, false);
        // `agent.Agent.compact_context`: only a completed, refusal-free answer with no tool calls and real text summarises.
        if reply.status != "completed"
            || !calls.is_empty()
            || text.trim().is_empty()
            || reply.refusal.is_some()
            || reply.stop_reason.as_deref() == Some("refusal")
        {
            return Err(RunErr::Failed(ModelFailure::new(
                "the summary was empty, incomplete, refused, or contained tool calls",
            )));
        }
        // The second request is the early-messages split (`agent.Agent.compact_context`).
        let heading = if index > 0 {
            "## Current Task (Early Messages)\n"
        } else {
            ""
        };
        parts.push(format!("{heading}{}", text.trim()));
    }
    Ok(parts.join("\n\n"))
}

/// `uuid.uuid4().hex[:8]`: the archive name's random suffix. Same origin as `Agent::session_id` — the format is
/// what matters, not that Python's UUID4 was used to draw it.
pub(super) fn random_hex8() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let n = COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let seed = nanos ^ n ^ u64::from(std::process::id());
    let mut hasher = sha2::Sha256::new();
    hasher.update(seed.to_le_bytes());
    let digest = hasher.finalize();
    digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect()
}
