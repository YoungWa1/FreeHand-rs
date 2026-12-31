//! The model-call retry skeleton shared by turns and compaction summaries.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// `call_model()` for the turn's own transcript and config.
///
/// The transcript is passed to the retry skeleton as a borrow of `state.store.items` (see [`CallItems::Turn`]), so
/// there is no move-out/move-back: the loop reads the list in place and the state stays where it is.
pub(super) async fn call_model(ctx: &mut TurnCtx<'_>) -> Result<ModelReply, RunErr> {
    let cfg = ctx.env.cfg;
    // `agent.Agent.call_model` (0.2.0): `persistent` needs a supported model and an OpenAI Responses API key. The
    // check happens before the first request is built, so an unsupported connection fails once with the sentence
    // instead of retrying a 400 the account can never make work.
    if crate::agent::persistent_requested(cfg) && !crate::agent::supports_persistent(cfg) {
        return Err(RunErr::Failed(ModelFailure::new(crate::agent::PERSISTENT_UNAVAILABLE)));
    }
    let observer = ctx.io.observer.clone();
    call_model_with(ctx, CallItems::Turn, cfg, observer).await
}

/// Which transcript one model call sends.
///
/// The turn's own items are read in place out of `state.store`; a compaction summary request is a body that is not
/// part of the transcript and is passed as an owned slice. The two cases used to be expressed by moving the
/// transcript out of the context and putting it back, which is exactly the borrow dance this variant replaces.
#[derive(Clone, Copy)]
pub(super) enum CallItems<'a> {
    /// `TurnState::store.items` — the turn's own transcript.
    Turn,
    /// A request body built elsewhere (the compaction summary requests).
    External(&'a [Value]),
}

/// `call_model()` (`agent.Agent.call_model`) over an explicit transcript and config.
///
/// The two are parameters because `compact_context` sends its summary requests through the same retry skeleton
/// (`compaction.SummaryRequest` shares "cancellation, transports and accounting with the real agent"), and those
/// request bodies are not the turn's own items.
pub(super) async fn call_model_with(
    ctx: &mut TurnCtx<'_>,
    items: CallItems<'_>,
    cfg: &Value,
    observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
) -> Result<ModelReply, RunErr> {
    // 0.2.2.3: the Anthropic keep-alive prefix belongs to the response whose tools are running. Every model call
    // (the next turn, a compaction summary, a retry) ends that lifetime; `prepare_keepalive` arms it again after
    // the reply. `run_bash` no longer clears it, so it now lives across every tool call of one response.
    ctx.state.keepalive_wire = None;
    ctx.state.keepalive_t0 = None;
    // Settings → Context prompt (`docs/07` 253): free text injected with every turn's request as a trailing
    // note (developer message on Responses, user message on Chat), built on the side so the transcript on disk
    // never grows with it. Compaction summary requests are left alone.
    let context_note: Option<Value> = match &items {
        CallItems::Turn => cfg
            .get("context_prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| ctx.env.client.note(text)),
        CallItems::External(_) => None,
    };
    // `compaction.Context` keeps its own `request_ends = []`: the summary request carries no explicit prompt-cache
    // breakpoints and does not advance the session's history. Built beside the retry loop so the borrow outlives the
    // awaited request future.
    let summary_cfg: Option<Value> = if let CallItems::External(_) = &items {
        let mut guarded = cfg.clone();
        if let Value::Object(map) = &mut guarded {
            map.insert(
                freehand_providers::send::SUMMARY_REQUEST_KEY.to_string(),
                Value::Bool(true),
            );
        }
        Some(guarded)
    } else {
        None
    };
    let policy = RetryPolicy::new(cfg);
    let mut waited = 0.0f64;
    let mut attempts: HashMap<Layer, u32> = HashMap::new();
    loop {
        if is_cancelled(ctx) {
            return Err(RunErr::Cancelled);
        }
        // `agent.now` (`_send_once`): `t1` before the send, `_latency_s = now() - t1` after it, and the
        // request number taken when the body is about to go out (`agent.now`). A failed attempt sets neither.
        ctx.state.next_request();
        ctx.env.client.set_turn(meta_u64(ctx.state.meta, meta::TURN) as i64);
        let started = now(ctx);
        // Dropping the pending future is this port's `resp.fp.raw._sock.shutdown` (`agent.now`): a real
        // client aborts the request when its future is dropped, so the stop button is not deferred to the reply.
        // The token is also handed to the client itself, because the Copilot adapter is a child process that only a
        // polled `check` (`providers.Copilot`) can stop; every other client ignores it.
        let request = match items {
            CallItems::External(items) => {
                let guarded = summary_cfg.as_ref().unwrap_or(cfg);
                ctx.env
                    .client
                    .call_streaming_cancellable(items, guarded, observer.clone(), ctx.io.cancel.clone())
            }
            CallItems::Turn => ctx.env.client.call_streaming_cancellable_with_note(
                &ctx.state.store.items,
                context_note.clone(),
                cfg,
                observer.clone(),
                ctx.io.cancel.clone(),
            ),
        };
        let result = match &ctx.io.cancel {
            Some(token) => tokio::select! {
                result = request => result,
                _ = token.cancelled() => return Err(RunErr::Cancelled),
            },
            None => request.await,
        };
        let latency = now(ctx) - started;
        // `agent.Agent.call_model`/…: every exception branch re-checks the stop button before deciding anything, so a
        // transport that was cancelled while it reported an error ends the turn as cancelled, never as that error.
        if is_cancelled(ctx) {
            return Err(RunErr::Cancelled);
        }
        let mut failure = match result {
            Ok(reply) => {
                ctx.state.last_latency_s = latency;
                // `agent.steered(texts)` (`agent.Agent.steered`): text the live socket took in mid-turn left the
                // inbox and is journaled as delivered, which is what puts it on the page.
                let steered = ctx.env.client.take_steered();
                if !steered.is_empty() {
                    if let Some(inbox) = ctx.env.inbox {
                        let mut inbox = inbox.lock().unwrap_or_else(|error| error.into_inner());
                        for text in &steered {
                            if let Some(index) = inbox
                                .iter()
                                .position(|message| message.text == *text && message.images.is_empty())
                            {
                                inbox.remove(index);
                            }
                        }
                    }
                    for text in &steered {
                        journal_event(ctx, "user", json!({"text": text, "queued": true, "steered": true}));
                        observe(ctx, "delivered", json!({"text": text, "steered": true}));
                    }
                }
                return Ok(reply);
            }
            Err(failure) => failure,
        };
        // `_gave_up` stamps how long the call had already waited, whether or not this attempt retries again.
        failure.retried_s = waited;
        let mut layer = Layer::of(&failure);
        // Call-layer classification (F88/F19/F18): the request layer owns 5xx only; 408/409/429 use the stream
        // budget; timeouts are bounded like stream failures; 4xx validation errors fail immediately.
        if layer == Layer::Request && failure.status < 500 {
            layer = Layer::Stream;
        }
        if layer == Layer::Connection && failure.code.as_deref() == Some("timeout") {
            layer = Layer::Stream;
        }
        // The client is the only part that sees reply headers: ask it before judging, because a stream failure's
        // retryability depends on whether the service said when to come back (`agent.Agent._gave_up`).
        let retry_after = ctx.env.client.retry_after(&failure);
        // `agent.image_input_error` — R-10/R-11: a failure that arrived inside a successful stream is **not retried**
        // when it would only be refused again: an image rejection (`image_input_error`) or a rejection of the
        // edited transcript while an edit is pending. Retrying first would spend the whole retry budget and hide
        // the recovery branch in `run_turn` behind a different error.
        if (layer == Layer::Stream || failure.status == 200)
            && (image_input_error(&failure.body)
                || (ctx.state.store.edited_pending && failure.rejects_transcript_edit()))
        {
            return Err(RunErr::Failed(failure));
        }
        if !retryable(&failure, layer, retry_after) {
            return Err(RunErr::Failed(failure));
        }
        // `agent.Agent.call_model`: when the request layer's own retries are gone, a server that said when to come
        // back (408/409, a rate-limit 429, or any 429/5xx with `Retry-After`) earns one batch of stream retries.
        // Without this a long rate limit gives up far earlier than upstream.
        let limit = policy.limit(layer);
        let mut used = attempts.get(&layer).copied().unwrap_or(0);
        if limit.is_some_and(|limit| used >= limit) {
            if layer == Layer::Request && server_advises_another_batch(&failure, retry_after) {
                let stream_limit = policy.limit(Layer::Stream);
                let stream_used = attempts.get(&Layer::Stream).copied().unwrap_or(0);
                if stream_limit.is_some_and(|limit| stream_used >= limit) {
                    if ctx.env.client.fallback_http(&failure.message) {
                        attempts.clear();
                        continue;
                    }
                    return Err(RunErr::Failed(failure));
                }
                layer = Layer::Stream;
                used = stream_used;
            } else if ctx.env.client.fallback_http(&failure.message) {
                // The WebSocket budget is spent: the next attempt goes over HTTPS with a fresh budget (F11).
                attempts.clear();
                continue;
            } else {
                return Err(RunErr::Failed(failure));
            }
        }
        let delay = policy.delay(layer, used, retry_after, wait_jitter(ctx));
        // `_backoff` (`agent.Agent._backoff`): the budget is an additional cap on waits, shared by every layer, and
        // it is consulted *before* sleeping — a refusal must not cost the person another wait.
        if let Some(budget) = policy.budget {
            if waited + delay > budget {
                return Err(RunErr::Failed(failure));
            }
        }
        log(
            ctx,
            &format!(
                "model call failed ({}); retrying in {}s ({} retry {})",
                failure.message,
                fmt_g(delay),
                layer.as_str(),
                used + 1
            ),
        );
        observe(
            ctx,
            "retry",
            json!({
                "reason": failure.message,
                "status": failure.status,
                "wait_s": delay,
                "attempt": used + 1,
                "detail": truncate_chars(&failure.body, 2000),
                "layer": layer.as_str(),
                "max_retries": limit,
                "waiting_for_network": layer == Layer::Connection,
            }),
        );
        if sleep_cancellable(ctx, delay).await {
            return Err(RunErr::Cancelled);
        }
        waited += delay;
        *attempts.entry(layer).or_insert(0) += 1;
        if failure.status == 429 || failure.status >= 500 {
            bump(ctx.state.meta, meta::THROTTLE_WAITS, 1);
            bump_f64(ctx.state.meta, meta::THROTTLE_WAIT_S, delay);
        }
    }
}
