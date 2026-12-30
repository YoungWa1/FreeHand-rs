use super::*;

/// A transcript large enough that `prepare` has a safe cut and the replacement really is smaller.
fn long_transcript() -> Vec<Value> {
    let user =
        |text: String| json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]});
    vec![
        user("T".repeat(40000)),
        user("middle ".repeat(40)),
        user("tail ".repeat(10)),
    ]
}

fn cfg() -> Value {
    json!({
        "provider": "openai-responses",
        "model": "fake-model",
        "context_window": 1000,
        "compaction": {"enabled": true, "keep_recent_tokens": 50, "reserve_tokens": 0},
    })
}

/// `force` skips only the threshold test: the same cut, the same estimate, and `reason = "overflow"`.
#[test]
fn a_forced_plan_skips_the_threshold_but_keeps_every_other_decision() {
    let items = long_transcript();
    let cfg = cfg();
    let thresholded = plan(&items, 1000, &cfg).expect("over the threshold");
    let forced = plan_forced(&items, 1000, &cfg).expect("a forced plan exists too");
    assert_eq!(forced.cut, thresholded.cut);
    assert_eq!(forced.estimated_after, thresholded.estimated_after);
    assert_eq!(forced.tokens_before, thresholded.tokens_before);
    assert_eq!(thresholded.reason, "threshold");
    assert_eq!(forced.reason, "overflow");

    // A transcript that fits gets no plan from `plan`, but `force` still plans it — that is the overflow retry.
    let small = vec![json!({"role": "user", "content": "hi"})];
    assert!(plan(&small, 1_000_000, &cfg).is_none());
    // With a million-token window the threshold is above the estimate, so the non-forced path refuses.
    assert!(plan_forced(&items, 1_000_000, &cfg).is_some());
    // Disabled compaction still has a last-resort plan at the window's edge, and a fixed threshold is ignored.
    let mut disabled = cfg.clone();
    disabled["compaction"]["enabled"] = json!(false);
    disabled["compaction"]["threshold_tokens"] = json!(1);
    let fallback = plan(&items, 1000, &disabled).expect("window-edge fallback");
    assert_eq!(fallback.reason, "fallback");
    assert_eq!(fallback.threshold, Some(1000));
    assert!(
        plan(&small, 1_000, &disabled).is_none(),
        "a short context does not fall back"
    );
    assert!(plan_forced(&items, 1000, &disabled).is_some());
}

/// `compaction.overflow`: status, code, the provider spellings, and rate limits first.
#[test]
fn overflow_recognises_the_status_code_and_gateway_spellings_but_not_rate_limits() {
    // HTTP 413 alone is a byte limit, not a context overflow; a 413 whose body names a token limit is.
    assert!(!overflow(413, None, ""));
    assert!(overflow(
        413,
        None,
        "Copilot prompt token limit exceeded (205,000 > 200,000 tokens)."
    ));
    assert!(overflow(400, Some("context_length_exceeded"), ""));
    // The gateway spellings of "the context no longer fits".
    for body in [
        "This model's maximum context length is 128000 tokens, however you requested 140000",
        "context window exceeded",
        "input token count 140000 exceeds the model's maximum",
        "the prompt is too long for this model",
        "maximum prompt length exceeded",
        "exceeded model token limit",
        "reduce the length of the messages",
        "exceeds the available context size",
        "context length limit reached",
    ] {
        assert!(overflow(400, None, body), "should detect overflow in {body:?}");
    }
    // A rate limit is never a context problem, whatever else the body says.
    assert!(!overflow(413, None, "rate limit reached for context length"));
    assert!(!overflow(429, None, "Too Many Requests"));
    assert!(!overflow(500, None, "upstream throttled"));
    // Unrelated failures stay unrelated.
    assert!(!overflow(400, None, "invalid API key"));
    assert!(!overflow(400, None, "the model is overloaded"));
    // Case does not matter.
    assert!(overflow(400, None, "MAXIMUM CONTEXT LENGTH EXCEEDED"));
}

/// `agent.Agent.compact_context`: the summary request is `provider.user([{"type": "input_text", "text": content}])`. Copilot's
/// transcript format is Chat (`providers.Anthropic`, `Provider::transcript_api`), so its summary message is Chat's
/// plain string; only the Responses and Anthropic formats keep the part list.
#[test]
fn copilot_summary_messages_use_the_chat_shape() {
    assert_eq!(
        user_message("copilot", "the summary"),
        json!({"role": "user", "content": "the summary"})
    );
    assert_eq!(
        user_message("copilot", "the summary"),
        user_message("openai-chat", "the summary")
    );
    assert_eq!(
        user_message("anthropic", "the summary"),
        json!({"role": "user", "content": [{"type": "text", "text": "the summary"}]})
    );
    assert_eq!(
        user_message("openai-responses", "the summary"),
        json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "the summary"}]})
    );
}
#[test]
fn the_usage_anchor_replaces_the_estimate_until_the_prefix_or_request_changes() {
    let cfg = json!({"model": "m", "prompt": "p", "tools": [{"type": "function", "name": "bash"}]});
    let items = vec![json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "x"}]})];
    let checkpoint = usage_checkpoint(&items, &cfg, "openai-responses");
    assert_eq!(checkpoint["count"], json!(1));
    let mut meta = json!({"compaction_usage": checkpoint});
    meta["compaction_usage"]["tokens"] = json!(5000);

    // The prefix and the request are unchanged: the service's own count is the estimate.
    assert_eq!(context_tokens_with(&cfg, &items, &meta, "openai-responses"), 5000);

    // A new tail item is estimated on top of the anchor.
    let mut longer = items.clone();
    longer.push(
        json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "0123456789"}]}),
    );
    let tail = estimate(&longer[1]);
    assert_eq!(
        context_tokens_with(&cfg, &longer, &meta, "openai-responses"),
        5000 + tail
    );

    // A changed prefix falls back to the three-part estimate.
    let mut changed = items.clone();
    changed[0] = json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "y"}]});
    assert_eq!(
        context_tokens_with(&cfg, &changed, &meta, "openai-responses"),
        context_tokens(&cfg, &changed)
    );

    // So does a different request (here: another provider).
    assert_eq!(
        context_tokens_with(&cfg, &items, &meta, "anthropic"),
        context_tokens(&cfg, &items)
    );
}
