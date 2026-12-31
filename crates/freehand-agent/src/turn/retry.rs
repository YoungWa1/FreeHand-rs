//! Retry policy, layer classification and the recovery-candidate table.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// `RETRY_DELAY_S` — `agent.RETRY_DELAY_S`: the base of every exponential wait.
pub(super) const RETRY_DELAY_S: f64 = 0.2;

/// `CONNECTION_RETRY_DELAY_S` — `agent.CONNECTION_RETRY_DELAY_S`: the connection layer waits 5, 10, 20, 40, 60, 60, … s
/// (`agent.CONNECTION_RETRY_DELAY_S`), independent of the stream layer's 0.2 s base.
pub(super) const CONNECTION_RETRY_DELAY_S: f64 = 5.0;

/// `retry_delay()` (`agent.CONNECTION_RETRY_DELAY_S`): `RETRY_DELAY_S * 2 ** min(attempt, 32) * random.uniform(0.9, 1.1)`.
///
/// The multiplier is passed in rather than sampled here: the budget is a sum of these values, so a test that
/// asserts an exact wait sequence must own the randomness (see `TurnCtx::io.jitter`, A-M3-11).
pub(super) fn retry_delay(attempt: u32, jitter: f64) -> f64 {
    RETRY_DELAY_S * 2f64.powi(attempt.min(32) as i32) * jitter
}

/// The connection layer's wait: `min(5 * 2 ** min(n, 4), 60)` (`agent.retry_delay`).
pub(super) fn connection_delay(attempt: u32) -> f64 {
    (CONNECTION_RETRY_DELAY_S * 2f64.powi(attempt.min(4) as i32)).min(60.0)
}

/// `_retry_limit` (`agent.Agent._retry_limit`): `min(100, max(0, value))`, with the default when the key is null.
pub(super) fn retry_limit(cfg: &Value, key: &str, default: u32) -> u32 {
    let value = cfg.get(key).and_then(Value::as_f64).unwrap_or(default as f64);
    value.clamp(0.0, 100.0) as u32
}

/// Which retry budget an attempt belongs to: the three layers `agent.py` keeps separate.
///
/// A type rather than a `&str`: the layer name used to be a string literal repeated in the limit, the wait, the log
/// line and a `HashMap<String, u32>` key, so a typo changed behaviour silently. It is also the L3 contract's
/// vocabulary — the per-layer budgets, the batch hop from request to stream, and the connection layer's unbounded
/// wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Layer {
    /// `_send_request`'s own retries (`agent.Agent._send_request`, `request_max_retries`).
    Request,
    /// The `call_model` loop (`agent.Agent._send_request`, `stream_max_retries`).
    Stream,
    /// The connection branch (`agent.Agent._send_request`); unbounded by default.
    Connection,
}

impl Layer {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Stream => "stream",
            Self::Connection => "connection",
        }
    }

    /// The layer a [`ModelFailure`] names; a failure that named none is a stream failure (`agent.Agent.call_model`).
    pub(super) fn of(failure: &ModelFailure) -> Self {
        match failure.layer.as_str() {
            "request" => Self::Request,
            "connection" => Self::Connection,
            _ => Self::Stream,
        }
    }
}

/// The three per-layer budgets and the shared wait budget, read from the config once (`agent.Agent.load_state`).
pub(super) struct RetryPolicy<'a> {
    pub(super) cfg: &'a Value,
    /// `retry_budget_s`: an additional cap on the sum of waits, shared by every layer and consulted *before*
    /// sleeping, so a refusal costs the person no wait.
    pub(super) budget: Option<f64>,
}

impl<'a> RetryPolicy<'a> {
    pub(super) fn new(cfg: &'a Value) -> Self {
        Self {
            budget: CfgSettings::new(cfg).retry_budget_s(),
            cfg,
        }
    }

    /// How many attempts a layer gets before it gives up, or `None` for "until the budget or the stop button":
    ///
    /// * `request` — `request_max_retries` (default 4), `agent.Agent._send_once`;
    /// * `connection` — unbounded while `unbounded_connection_retries` is true (the default, `agent.Agent._send_once`); it is
    ///   a lost network, not a bad request, and waiting is the fix (`agent.Agent._send_once`). With the flag off it falls back
    ///   to the stream limit, since it no longer has a budget of its own;
    /// * `stream` — `stream_max_retries` (default 5, `agent.Agent._send_once`).
    pub(super) fn limit(&self, layer: Layer) -> Option<u32> {
        match layer {
            Layer::Request => Some(retry_limit(self.cfg, "request_max_retries", 4)),
            Layer::Connection if py_bool(self.cfg.get(k::UNBOUNDED_CONNECTION_RETRIES), true) => None,
            _ => Some(retry_limit(self.cfg, "stream_max_retries", 5)),
        }
    }

    /// The wait the chosen layer would sleep before its next attempt, given the service's own advice.
    ///
    /// `Retry-After` wins outright and carries no jitter (`agent.Agent._send_once`, `agent.Agent.call_model`): the service named the
    /// moment, and spreading load around it is not this port's business.
    pub(super) fn delay(&self, layer: Layer, attempt: u32, retry_after: Option<f64>, jitter: f64) -> f64 {
        if let Some(seconds) = retry_after {
            return seconds;
        }
        match layer {
            Layer::Connection => connection_delay(attempt),
            _ => retry_delay(attempt, jitter),
        }
    }
}

/// Which repairs a failed model call may be given, in the order upstream tries them (`agent.Agent.interrupted`).
///
/// The order *is* the policy: an effort error is final; a forced compaction comes before anything else; a transcript
/// roll back beats repairing calls; and a usage limit or an explicit context-length error ends the turn before any
/// transcript is rewritten. Branches whose repair changes nothing (no call to pair, no image to strip) fall through
/// to the next candidate, which is why this is a list and not a single verdict — the original code expressed the same
/// fact by falling out of an `if`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recovery {
    /// An effort validation error: nothing is repairable, report it.
    EffortInvalid,
    /// A context overflow: compact once and continue.
    OverflowCompaction,
    /// The overflow already had its forced compaction: `context_full`.
    OverflowExhausted,
    /// A 413 that is not an overflow is a byte limit: report it without trying any repair.
    TooLarge,
    /// An edited transcript the API rejected, with a last good copy to restore.
    RollBack,
    /// Calls without results: pair them with an error result and retry.
    PairMissingCalls,
    /// A rejected image: strip every image and retry.
    StripImages,
    /// Rejected reasoning items: strip them and retry.
    StripReasoning,
    /// The service rejected the compacted history: restore the original and stop.
    RevertCompaction,
    /// The plan's usage limit: a terminal state.
    UsageLimit,
    /// An explicit context-length error: `context_full`.
    ContextLength,
    /// Nothing recognised: report the failure.
    Report,
}

/// The facts [`classify_recovery`] needs, read once so the decision is a pure function of them.
#[derive(Debug, Clone, Copy)]
pub(super) struct RecoveryInputs {
    /// A transcript edit is pending (`TranscriptStore::edited_pending`).
    pub(super) edited_pending: bool,
    /// The last accepted transcript exists and can be restored.
    pub(super) last_good_exists: bool,
    /// The forced compaction after an overflow already ran this turn.
    pub(super) overflow_compacted: bool,
    /// A compaction is in effect (`rollback` is held). 0.2.0: only a *manual* edit reverts immediately; a compacted
    /// tail gets the repair branches first, so the summary is not paid for twice.
    pub(super) rollback: bool,
}

/// The ordered candidates for repairing `failure` (`agent.Agent.interrupted`).
pub(super) fn classify_recovery(failure: &ModelFailure, inputs: RecoveryInputs) -> Vec<Recovery> {
    let mut candidates = Vec::with_capacity(4);
    // `agent.Agent.interrupted`: an effort validation error cannot be repaired by rewriting the transcript.
    if failure.status == 400 && body_matches(&failure.body, &["effort", "reasoning_effort"]) {
        candidates.push(Recovery::EffortInvalid);
    }
    // `agent.Agent.interrupted`: a context overflow gets one forced compaction; if that cannot help (or already ran), the
    // run ends as `context_full` instead of retrying a request that cannot fit.
    if failure.is_context_overflow() {
        candidates.push(if inputs.overflow_compacted {
            Recovery::OverflowExhausted
        } else {
            Recovery::OverflowCompaction
        });
    }
    // `agent.Agent.run_turn` (0.2.1): a 413 that is not an overflow is a byte limit; report it as an error without
    // trying transcript edits, pair repair, image or reasoning stripping.
    if failure.status == 413 {
        candidates.push(Recovery::TooLarge);
    }
    // `agent.Agent.run_turn` — A-M3-08 / R-10: only an *edited* transcript whose failure rejects the edit and whose
    // last good copy exists can be rolled back. 0.2.0: a compaction in effect (`rollback`) is not a manual edit, so
    // it goes to the compaction revert instead, after every repair has had its turn.
    if inputs.edited_pending && !inputs.rollback && failure.rejects_transcript_edit() && inputs.last_good_exists {
        candidates.push(Recovery::RollBack);
    }
    // `agent.Agent.run_turn`: the API found calls without results.
    if failure.status == 400 && freehand_core::tools::unpaired_regex().is_match(&failure.body) {
        candidates.push(Recovery::PairMissingCalls);
    }
    // `agent.Agent.run_turn` — R-11: a rejected image poisons every later request.
    if image_rejected(failure) {
        candidates.push(Recovery::StripImages);
    }
    // `agent.Agent.run_turn`: a rejected reasoning item only verifies for the model that wrote it.
    if failure.status == 400
        && body_matches(
            &failure.body,
            &["reasoning", "encrypted", "thinking", "signature", "thought"],
        )
    {
        candidates.push(Recovery::StripReasoning);
    }
    // `agent.Agent.run_turn` (0.2.0): the service rejected the compacted history. This sits after every repair
    // branch (a compacted tail may only need the same image, tool-pair or reasoning repair) and before the
    // terminal usage-limit/context-length answers, as upstream's if-chain orders it.
    if inputs.rollback && failure.rejects_transcript_edit() {
        candidates.push(Recovery::RevertCompaction);
    }
    // `agent.Agent.run_turn`: the plan's usage limit is a terminal state, not a generic error.
    if failure.code.as_deref() == Some(freehand_providers::retry::USAGE_LIMIT_CODE) {
        candidates.push(Recovery::UsageLimit);
    }
    // `agent.Agent.run_turn`: an explicit context-length error is `context_full` even when compaction never ran (the
    // overflow detector is broader than the message patterns).
    if failure.code.as_deref() == Some("context_length_exceeded") || context_length_error(&failure.body) {
        candidates.push(Recovery::ContextLength);
    }
    candidates.push(Recovery::Report);
    candidates
}

/// Whether this failure is worth another attempt, decided by the provider crate's ported gates rather than a
/// second copy of the tables (`freehand_providers::retry`).
///
/// * a transport failure that never got a response has no status to gate on, and the connection layer exists to
///   retry it (`agent.StreamFailure`);
/// * a stream failure is an event, not a status, and follows `StreamFailure`'s rule (`agent.StreamFailure`);
/// * everything else is an HTTP status plus the service's code: every 5xx, 408/409/429, unless the code is one of
///   the 18 that retrying cannot fix (`agent.StreamFailure`, `agent.StreamFailure`).
pub(super) fn retryable(failure: &ModelFailure, layer: Layer, retry_after: Option<f64>) -> bool {
    // Auth and TLS failures are final (F7/F18): retrying cannot refresh a missing sign-in or trust a bad certificate.
    if matches!(
        failure.code.as_deref(),
        Some("need_login" | "auth_refresh" | "ssl_cert")
    ) {
        return false;
    }
    // `agent.StreamFailure`: the transport already spent its three local attempts and wrote the sentence that says
    // what to start. Retrying it at the call layer would undo that limit and hide the answer.
    if failure.status == 0 && failure.code.as_deref() == Some(freehand_providers::transport::LOCAL_REFUSED_CODE) {
        return false;
    }
    // 0.1.4 (`agent.Agent.start`) / 0.2.2 (`ModelError::is_context_overflow`): some servers report an overflow as a
    // 5xx; resending cannot make it fit, even when `Retry-After` advises another batch.
    if failure.is_context_overflow() {
        return false;
    }
    match layer {
        // The request layer only ever re-sends 5xx (`_send_request`: `exc.status < 500` raises, F19).
        Layer::Request => freehand_providers::retry::request_retryable(failure.status, failure.code.as_deref()),
        // Call-layer failures: a stream/transport event uses StreamFailure's rule; a real HTTP status uses
        // call_model's stricter advice rule (408/409, rate-limit or Retry-After 429, Retry-After 5xx — F88).
        Layer::Stream if failure.status == 0 || failure.status == 200 => {
            provider_retry::stream_failure_parts_retryable(failure.code.as_deref(), retry_after)
        }
        Layer::Stream => provider_retry::call_layer_retryable(failure.status, failure.code.as_deref(), retry_after),
        Layer::Connection => failure.status == 0,
    }
}

/// `agent.Agent.call_model`: which failures let the call layer open another batch after the request layer gave up.
pub(super) fn server_advises_another_batch(failure: &ModelFailure, retry_after: Option<f64>) -> bool {
    let rate_limit = matches!(
        failure.code.as_deref(),
        Some("rate_limit_exceeded" | "rate_limit_error")
    );
    failure.status == 408
        || failure.status == 409
        || (failure.status == 429 && rate_limit)
        || ((failure.status == 429 || failure.status >= 500) && retry_after.is_some())
}

/// `random.uniform(0.9, 1.1)` (`agent._innermost`), from the injected sampler when a test installed one.
pub(super) fn wait_jitter(ctx: &TurnCtx<'_>) -> f64 {
    match ctx.io.jitter {
        Some(sample) => sample(),
        None => default_jitter(),
    }
}

/// A `[0.9, 1.1)` sample from splitmix64 over a clock seed and a process-wide counter.
///
/// Upstream uses `random.uniform`, i.e. the Mersenne Twister; only the distribution matters here, so this avoids a
/// dependency. Two samples taken in the same nanosecond still differ because of the counter, which is what keeps
/// two concurrent turns from marching in lockstep.
pub(super) fn default_jitter() -> f64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let seed = nanos ^ COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let unit = (z >> 11) as f64 / (1u64 << 53) as f64;
    0.9 + 0.2 * unit
}
