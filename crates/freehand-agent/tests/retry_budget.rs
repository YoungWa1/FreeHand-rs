//! M3: the three retry layers and the one budget they share — `docs/11-acceptance.md` `A-M3-11`.
//!
//! The skeleton under test is `Agent.call_model` (`agent.Agent.call_model`) plus `_send_request`
//! (`agent.Agent.call_model`) and the connection branch (`agent.Agent.call_model`):
//!
//! ```text
//! request layer   request_max_retries attempts, 0.2*2^n                (agent.Agent.call_model, 1157)
//! stream layer    stream_max_retries  attempts, 0.2*2^n                (agent.Agent.call_model, 1320)
//! connection      unbounded attempts, min(5*2^n, 60)                   (agent.Agent.call_model)
//! budget          retry_budget_s caps the *sum* of every wait          (agent.Agent.call_model)
//!               and is zeroed at the top of every call_model            (agent.Agent.call_model)
//! ```
//!
//! Two seams keep this deterministic. `TurnCtx::io.jitter` supplies
//! `random.uniform(0.9, 1.1)` (`agent.Agent.call_model`) from a fixed seed, and `ModelClient::retry_after` supplies the
//! service's `Retry-After` (parsed by `freehand_providers::retry::retry_after`). Nothing here depends on a random
//! number or on wall-clock duration, except the one assertion that a cancelled backoff returns early.

use std::cell::Cell;
use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_agent::transcript::{save_transcript, TranscriptStore};
use freehand_agent::turn::{run_turn, ModelClient, ModelFailure, ModelReply, TurnCtx, TurnEnd};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

const T0: f64 = 1_800_000_000.0;

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-retry-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        // State files live under .state/; Agent::open creates it, a test harness has to as well.
        std::fs::create_dir_all(path.join(".state")).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// One scripted attempt: the result the model reports, and the `Retry-After` the headers carried for it.
type Attempt = (Result<ModelReply, ModelFailure>, Option<f64>);

/// A scripted model. Each `call` pops one attempt; `retry_after` hands the loop the header value the attempt
/// carried, exactly as a provider that parsed the reply headers would.
struct ScriptedClient {
    script: Mutex<VecDeque<Attempt>>,
    seen: Mutex<Vec<Vec<Value>>>,
    pending_retry_after: Mutex<Option<f64>>,
}

impl ScriptedClient {
    fn new(script: Vec<Attempt>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            pending_retry_after: Mutex::new(None),
        }
    }

    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

impl ModelClient for ScriptedClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.seen.lock().unwrap().push(items.to_vec());
        let (result, retry_after) = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("the model script ran out of attempts");
        *self.pending_retry_after.lock().unwrap() = retry_after;
        Box::pin(async move { result })
    }

    fn retry_after(&self, _failure: &ModelFailure) -> Option<f64> {
        self.pending_retry_after.lock().unwrap().take()
    }
}

/// `random.uniform(0.9, 1.1)` from a fixed seed (splitmix64), so a test can predict every wait exactly.
struct SeededJitter {
    state: Cell<u64>,
}

impl SeededJitter {
    fn new(seed: u64) -> Self {
        Self { state: Cell::new(seed) }
    }

    /// The next sample in `[0.9, 1.1)`.
    fn next(&self) -> f64 {
        let mut z = self.state.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.state.set(z);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        0.9 + 0.2 * ((z >> 11) as f64 / (1u64 << 53) as f64)
    }
}

fn usage() -> Value {
    json!({"input_tokens": 10, "output_tokens": 2})
}

fn text_reply(text: &str) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: usage(),
        status: "completed".to_string(),
        ..ModelReply::default()
    }
}

/// A reply the service accepted but cut short: the loop calls the model again, which is how one *turn* produces
/// two `call_model` invocations and can therefore show that the budget was reset for the second one.
fn incomplete_reply(text: &str) -> ModelReply {
    ModelReply {
        status: "incomplete".to_string(),
        ..text_reply(text)
    }
}

fn user(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    })
}

fn base_meta() -> Value {
    json!({
        "turn": 0,
        "model_calls": 0,
        "input_tokens": 0,
        "cached_tokens": 0,
        "cache_write_tokens": 0,
        "output_tokens": 0,
        "reasoning_tokens": 0,
        "cost_usd": 0.0,
        "last_context_tokens": 0,
        "throttle_waits": 0,
        "tool_calls": 0,
        "bash_calls": 0,
        "patches": 0,
        "images": 0,
        "restarts": 0,
        "crashes": 0,
        "transcript_edits": 0,
        "config_reloads": 0,
        "prompt_reloads": 0,
        "cost_known": true,
        "t0": T0,
        "status": "running",
    })
}

fn base_cfg(dir: &Path) -> Value {
    json!({
        "model": "fake-model",
        "provider": "openai-responses",
        "workdir": dir.join("work").display().to_string(),
        "bash_timeout_s": 20,
        "status_line": true,
        "max_turns": 1000,
        "keep_reasoning_items": true,
        "pricing_per_token": {"input": 1e-5, "cached_input": 1e-6, "output": 5e-5},
    })
}

/// A failure as the client reports it: `status`, the service's `code`, and which layer produced it.
fn failure(status: u16, layer: &str, code: Option<&str>) -> ModelFailure {
    ModelFailure {
        message: format!("HTTP {status}: service said no"),
        // The port decides retryability from `status`/`code` through `freehand_providers::retry`; this field is
        // still filled the way a provider fills it, and must not be what the loop trusts.
        status,
        body: "service said no".to_string(),
        code: code.map(str::to_string),
        layer: layer.to_string(),
        retry_after: None,
        retried_s: 0.0,
    }
}

fn failed(status: u16, layer: &str, code: Option<&str>) -> Attempt {
    (Err(failure(status, layer, code)), None)
}

fn ok(reply: ModelReply) -> Attempt {
    (Ok(reply), None)
}

/// What one `run_turn` produced, in the shape these tests assert on.
struct Outcome {
    end: Result<TurnEnd, ModelFailure>,
    calls: usize,
    /// The `retry` events the loop observed, in order: `layer`, `wait_s`, `attempt`, `max_retries`.
    retries: Vec<Value>,
    meta: Value,
    elapsed: Duration,
}

impl Outcome {
    fn layers(&self) -> Vec<String> {
        self.retries
            .iter()
            .map(|event| event["layer"].as_str().unwrap().to_string())
            .collect()
    }

    fn waits(&self) -> Vec<f64> {
        self.retries
            .iter()
            .map(|event| event["wait_s"].as_f64().unwrap())
            .collect()
    }
}

/// Drive one turn with a scripted model.
///
/// `patch` merges into the config (budget and per-layer limits), `jitter` is the injected sampler, and
/// `cancel_on_retry` cancels the token from inside the `retry` observation — i.e. while the backoff is about to
/// sleep, which is the moment `docs/06-impl-agentloop.md` §1.5 says must respond to the stop button.
async fn drive(
    tag: &str,
    patch: Value,
    script: Vec<Attempt>,
    jitter: Option<&dyn Fn() -> f64>,
    cancel_on_retry: bool,
) -> Outcome {
    let dir = TempDir::new(tag);
    let mut meta = base_meta();
    let mut store = TranscriptStore {
        items: vec![user("task")],
        ..Default::default()
    };
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();

    let mut cfg = base_cfg(dir.path());
    for (key, value) in patch.as_object().unwrap() {
        cfg[key] = value.clone();
    }

    let client = ScriptedClient::new(script);
    let mut notes = Vec::new();
    let clock = || T0 + 90.0;
    let retries = Arc::new(Mutex::new(Vec::new()));
    let cancel = CancellationToken::new();
    let observer = {
        let retries = retries.clone();
        let cancel = cancel.clone();
        move |kind: &str, data: Value| {
            if kind == "retry" {
                retries.lock().unwrap().push(data);
                if cancel_on_retry {
                    cancel.cancel();
                }
            }
        }
    };

    let started = Instant::now();
    let end = {
        let mut ctx = TurnCtx::new(&mut store, &mut meta, &cfg, dir.path(), &mut notes, &client);
        let clock_fn: &dyn Fn() -> f64 = &clock;
        ctx.io.clock = Some(clock_fn);
        ctx.io.observer = Some(Arc::new(observer));
        ctx.io.jitter = jitter;
        ctx.io.cancel = Some(cancel.clone());
        run_turn(&mut ctx).await
    };
    let elapsed = started.elapsed();

    let outcome = Outcome {
        end,
        calls: client.calls(),
        retries: retries.lock().unwrap().clone(),
        meta,
        elapsed,
    };
    outcome
}

fn approx(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-9
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. 429 without Retry-After: the `0.2 * 2^min(attempt, 32) * uniform(0.9, 1.1)` skeleton (`agent._innermost`)

#[tokio::test]
async fn a_429_without_retry_after_follows_the_exponential_skeleton() {
    // Predict the waits from a separate sampler started at the same seed: attempt 0 and attempt 1.
    let expectations = SeededJitter::new(7);
    let first = 0.2 * expectations.next();
    let second = 0.4 * expectations.next();

    let sampler = SeededJitter::new(7);
    let jitter = || sampler.next();
    let outcome = drive(
        "skeleton",
        // Attempts 0 and 1 wait; attempt 2 hits `stream_max_retries` and ends the call.
        json!({"stream_max_retries": 2}),
        vec![
            // `agent.retry_delay`: a 429 that says `rate_limit_exceeded` is retried, and with no `Retry-After`
            // the wait comes from `retry_delay()` (`agent.retry_delay`).
            (Err(failure(429, "stream", Some("rate_limit_exceeded"))), None),
            (Err(failure(429, "stream", Some("rate_limit_exceeded"))), None),
            (Err(failure(429, "stream", Some("rate_limit_exceeded"))), None),
        ],
        Some(&jitter),
        false,
    )
    .await;

    assert!(outcome.end.is_err(), "the third 429 must end the call");
    assert_eq!(outcome.calls, 3, "two retries, then the limit");
    assert_eq!(outcome.layers(), vec!["stream", "stream"]);
    let waits = outcome.waits();
    assert_eq!(waits.len(), 2);
    assert!(
        approx(waits[0], first),
        "first wait {} != 0.2 * jitter {}",
        waits[0],
        first
    );
    assert!(
        approx(waits[1], second),
        "second wait {} != 0.4 * jitter {}",
        waits[1],
        second
    );
    // The injected multiplier stays inside the upstream range, so the skeleton is the only variable.
    assert!((0.18..=0.22).contains(&waits[0]), "wait {}", waits[0]);
    assert!((0.36..=0.44).contains(&waits[1]), "wait {}", waits[1]);
    assert_eq!(outcome.retries[0]["attempt"], 1);
    assert_eq!(outcome.retries[1]["attempt"], 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 1b. The request layer's budget is not the last word when the service said when to come back.

#[tokio::test]
async fn a_request_layer_that_ran_out_takes_one_advice_batch() {
    let outcome = drive(
        "advice-batch",
        // The request layer may not retry at all; the stream layer may retry once.
        json!({"request_max_retries": 0, "stream_max_retries": 1}),
        vec![
            // `agent.Agent.call_model`: a rate-limit 429 with `Retry-After` permits another batch.
            (Err(failure(429, "request", Some("rate_limit_exceeded"))), Some(0.0)),
            ok(text_reply("done")),
        ],
        None,
        false,
    )
    .await;
    assert!(outcome.end.is_ok(), "the advice batch must be allowed to answer");
    assert_eq!(
        outcome.calls, 2,
        "one call for the request attempt, one for the advice batch"
    );
}

#[tokio::test]
async fn a_request_layer_that_ran_out_without_advice_gives_up() {
    let outcome = drive(
        "advice-none",
        json!({"request_max_retries": 0, "stream_max_retries": 3}),
        vec![
            // A 500 with no `Retry-After` is retryable in general, but once the request layer is out of budget
            // the source does not open another batch (`agent.Agent.call_model`).
            (Err(failure(500, "request", None)), None),
            ok(text_reply("never")),
        ],
        None,
        false,
    )
    .await;
    assert!(outcome.end.is_err(), "no advice means no second batch");
    assert_eq!(outcome.calls, 1);
}

// 2. 429 with `Retry-After: 0`: the service's advice replaces the delay, and costs no budget

#[tokio::test]
async fn a_429_with_retry_after_zero_retries_immediately() {
    // A zero budget makes the claim sharp: an exponential wait (>= 0.18 s) would be refused outright, so the retry
    // only happens because `Retry-After` — not `retry_delay` — set the wait (`agent.retry_delay`, `agent.retry_delay`).
    let jitter = || 1.0;
    let outcome = drive(
        "retry-after-zero",
        json!({"retry_budget_s": 0.0, "stream_max_retries": 3}),
        vec![(Err(failure(429, "stream", None)), Some(0.0)), ok(text_reply("done"))],
        Some(&jitter),
        false,
    )
    .await;

    assert_eq!(outcome.end.as_ref().unwrap(), &TurnEnd::Replied);
    assert_eq!(outcome.calls, 2, "one retry, then the answer");
    assert_eq!(outcome.waits(), vec![0.0], "Retry-After: 0 means no wait");
    // 0 + 0 <= 0, so the zero budget did not refuse it.
    assert_eq!(outcome.retries[0]["max_retries"], 3);
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. the budget running out stops the retries, and the failure stays visible

#[tokio::test]
async fn an_exhausted_budget_stops_retrying_with_the_error_visible() {
    // 0.2 fits in 0.25; the next wait is 0.4, which would exceed it and must be refused *before* sleeping
    // (`agent.Agent.credentials`). The request layer's own limit is the default 4, so the budget — not the count — is
    // what ends this call.
    let jitter = || 1.0;
    let outcome = drive(
        "budget",
        json!({"retry_budget_s": 0.25}),
        vec![
            failed(500, "request", None),
            failed(500, "request", None),
            failed(500, "request", None),
        ],
        Some(&jitter),
        false,
    )
    .await;

    let failure = outcome.end.as_ref().expect_err("the second wait is over budget");
    assert!(
        failure.message.contains("HTTP 500"),
        "the reason must survive the give-up: {}",
        failure.message
    );
    assert_eq!(outcome.calls, 2, "one retry, then the budget refused");
    assert_eq!(outcome.waits(), vec![0.2], "only the affordable wait happened");
    assert_eq!(outcome.meta["throttle_waits"], 1);
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. A-M3-11 itself: the accumulator is zeroed at the top of every `call_model`

#[tokio::test]
async fn every_call_model_starts_with_a_full_budget() {
    // One turn, two model calls: the first reply is `incomplete`, which makes `run_turn` call again. Each call
    // spends 0.2 of a 0.25 budget. If `_retry_waited` were shared across calls (`agent.Agent.run_turn` missing), the
    // second call would start at 0.2, refuse its 0.2 wait, and the turn would fail with only three model calls.
    let jitter = || 1.0;
    let outcome = drive(
        "reset",
        json!({"retry_budget_s": 0.25}),
        vec![
            failed(500, "request", None),
            ok(incomplete_reply("cut short")),
            failed(500, "request", None),
            ok(text_reply("done")),
        ],
        Some(&jitter),
        false,
    )
    .await;

    assert_eq!(
        outcome.end.as_ref().unwrap(),
        &TurnEnd::Replied,
        "both calls must be able to retry"
    );
    assert_eq!(outcome.calls, 4, "two calls, each retried once");
    assert_eq!(
        outcome.waits(),
        vec![0.2, 0.2],
        "the second call's wait is the first attempt again, not a continuation"
    );
    assert_eq!(outcome.layers(), vec!["request", "request"]);
    assert_eq!(outcome.retries[0]["attempt"], 1);
    assert_eq!(
        outcome.retries[1]["attempt"], 1,
        "the per-layer attempt counter also starts over"
    );
    assert_eq!(outcome.meta["model_calls"], 2);
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. a non-retryable status fails at once (the 18-code gate wins over the status)

#[tokio::test]
async fn a_400_fails_immediately_without_retrying() {
    let jitter = || 1.0;
    let outcome = drive(
        "not-retryable",
        json!({"retry_budget_s": 60.0}),
        vec![failed(400, "request", None), ok(text_reply("unreachable"))],
        Some(&jitter),
        false,
    )
    .await;

    let failure = outcome.end.as_ref().expect_err("400 is final");
    assert_eq!(failure.status, 400);
    assert_eq!(outcome.calls, 1, "a 400 is not sent twice");
    assert!(
        outcome.retries.is_empty(),
        "no backoff may be observed: {:?}",
        outcome.retries
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. cancellation during the backoff sleep returns at once and makes no further request

#[tokio::test]
async fn cancelling_during_the_backoff_returns_immediately() {
    // The wait would be 0.2 s. The observer cancels from inside the `retry` event, which the loop emits just
    // before `_sleep` (`agent.Agent.observe`), so the sleep must observe the token and give up (`agent.Agent.observe`).
    let jitter = || 1.0;
    let outcome = drive(
        "cancel",
        json!({"stream_max_retries": 5}),
        vec![failed(500, "request", None), ok(text_reply("unreachable"))],
        Some(&jitter),
        true,
    )
    .await;

    assert_eq!(
        outcome.end.as_ref().unwrap(),
        &TurnEnd::Cancelled,
        "a cancelled backoff ends the turn, it does not fail it"
    );
    assert_eq!(outcome.calls, 1, "no second request after the stop button");
    assert_eq!(outcome.waits(), vec![0.2]);
    assert!(
        outcome.elapsed < Duration::from_millis(150),
        "the 0.2 s sleep was not completed: {:?}",
        outcome.elapsed
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 7. request-layer and stream-layer waits draw on the same budget

/// One request-layer failure, one stream-layer failure, then another request-layer failure.
fn three_layers_script() -> Vec<Attempt> {
    vec![
        failed(500, "request", None),
        // A 408 is call-layer retryable without Retry-After (F88); a bare 5xx would be final at this layer.
        failed(408, "stream", None),
        failed(500, "request", None),
        ok(text_reply("unreachable")),
    ]
}

#[tokio::test]
async fn request_and_stream_retries_share_one_budget() {
    let jitter = || 1.0;

    // (a) 0.25 s: the request layer spends 0.2, so the stream layer's 0.2 would make 0.4 and must be refused. If each
    // layer kept its own accumulator, the stream layer would be at 0 and allow it, and the call would still be alive.
    let tight = drive(
        "shared-tight",
        json!({"retry_budget_s": 0.25}),
        three_layers_script(),
        Some(&jitter),
        false,
    )
    .await;
    assert!(tight.end.is_err(), "the sum exceeds the budget");
    assert_eq!(tight.calls, 2, "the stream layer may not start from zero");
    assert_eq!(tight.layers(), vec!["request"]);
    assert_eq!(tight.waits(), vec![0.2]);

    // (b) 0.5 s: both 0.2 waits fit (0.4 total), so both layers retry; the third wait is 0.4, and 0.4 + 0.4 > 0.5
    // ends the call. This is the same accumulator read twice, not two budgets.
    let roomy = drive(
        "shared-roomy",
        json!({"retry_budget_s": 0.5}),
        three_layers_script(),
        Some(&jitter),
        false,
    )
    .await;
    assert!(roomy.end.is_err(), "the third wait exceeds what is left");
    assert_eq!(roomy.calls, 3, "both layers got their retry");
    assert_eq!(roomy.layers(), vec!["request", "stream"]);
    assert_eq!(roomy.waits(), vec![0.2, 0.2]);
    // The request layer's second attempt is numbered from its own count, not from the stream layer's.
    assert_eq!(roomy.retries[1]["attempt"], 1);
}
