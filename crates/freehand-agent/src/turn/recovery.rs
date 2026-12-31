//! Failure-classification helpers for the turn loop: the transcript-edit regexes and the image-input tests.
//!
//! Moved out of `turn.rs` unchanged (same regexes, same order of checks): the loop only calls them.

use super::*;

/// `re.search(r"\b(?:messages|input)(?:\[\d+\]|\.\d+)(?:\.content)?(?=\s|:|$)", message, re.I)`
/// (`agent.ModelError.rejects_transcript_edit`, 0.1.5). The `.content` suffix is optional because gateways also name the message directly.
/// Rust's regex engine has no look-around, so the same trailing boundary is consumed rather than asserted.
pub(super) fn content_path_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:messages|input)(?:\[\d+\]|\.\d+)(?:\.content)?(?:\s|:|$)")
            .expect("the content-path regex is valid")
    })
}

/// `re.search(r"\b(?:missing field|invalid type|unknown variant|unknown field)\b", message, re.I)`
/// (`agent.ModelError.rejects_transcript_edit`).
pub(super) fn schema_error_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:missing field|invalid type|unknown variant|unknown field)\b")
            .expect("the schema-error regex is valid")
    })
}

/// `re.search(r"persistent|clock|reasoning_deadline", body, re.I)` (`agent.Agent.run_turn`, 0.2.0): the service named
/// the Persistent clock while rejecting a request. Alternative substrings, not whole words — "not persistent" and
/// "reasoning_deadline_exceeded" both hit.
pub(super) fn persistent_rejection(body: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)persistent|clock|reasoning_deadline").expect("the persistent regex is valid")
    })
    .is_match(body)
}

/// `image_input_error(body)` (`agent.image_input_error`): some gateways report image validation as an HTTP 200 stream with
/// an unknown error code, so the text is the only signal. Verbatim regex, `re.I`.
pub(super) fn image_input_error(body: &str) -> bool {
    // 0.1.6: a generic processing failure can be transient; only an explicit input rejection is permanent.
    let code = freehand_providers::error::error_code(body);
    if code.as_deref() == Some("invalid_request_error") {
        static DETAIL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let detail_re = DETAIL.get_or_init(|| {
            regex::Regex::new(r"(?i)^could not process (?:the )?image[.!]?$").expect("image detail regex")
        });
        let detail = freehand_core::text::error_detail(body);
        if detail_re.is_match(detail.trim()) {
            return true;
        }
    }
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)input_image image_url normalization error|\binvalid_image(?:_[a-z]+)?\b|\binvalid image\b|\bimage data\b.*\b(?:invalid|valid image|decode)\b",
        )
        .expect("the image-input regex is valid")
    });
    regex.is_match(body)
}

/// The first part of an image-rejection note (`agent.Agent.run_turn`): a 400/422 whose body mentions an image.
pub(super) fn body_mentions_image(body: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:image|vision|multimodal)\b").expect("the image-mention regex is valid")
    });
    regex.is_match(body)
}

/// The whole condition of `agent.image_input_error`: this failure is about an attached image. The 400/422 branch reads
/// the body's words; the 200 branch reads [`image_input_error`].
pub(super) fn image_rejected(failure: &ModelFailure) -> bool {
    // Upstream includes `image_input_error` in the 400/422 branch too (F17): gateways report `invalid_image`
    // on a 400 without the word "image" on a word boundary, and the strip-images recovery must still run.
    (matches!(failure.status, 400 | 422) && (body_mentions_image(&failure.body) || image_input_error(&failure.body)))
        || (failure.status == 200 && image_input_error(&failure.body))
}

// ---- effectful recovery branches (moved out of `turn.rs` unchanged) ----

/// What a failed model call asks [`run_turn`] to do next (`agent.Agent.run_turn`'s recovery branches).
pub(super) enum RepairOutcome {
    /// Perform the repair, then run the loop again from the top (`continue 'turn`).
    Continue,
    /// End the turn with this outcome.
    End(TurnEnd),
}

/// `providers.context_exhausted(resp)` (0.2.2): a full input window cannot be fixed by continuing the answer as for
/// `max_tokens`, so a reply with this reason is never replayed and its partial output never runs.
pub(super) fn context_exhausted(reply: &ModelReply) -> bool {
    freehand_providers::context_exhausted(&json!({
        "status": reply.status,
        "incomplete_details": reply.incomplete_details,
    }))
}

/// Apply the recovery policy of `agent.Agent.run_turn` to a failed model call.
///
/// The decision table lives in [`classify_recovery`]; this function is the effectful half that was
/// extracted from `run_turn`: effort/usage/context terminal states, forced compaction, rollback to the
/// last good copy, pairing missing tool results, stripping rejected images or reasoning items, and the
/// compaction-rejection revert. It does not decide the loop's control flow itself: `Ok(Continue)` means
/// retry from the top of the turn loop, `Ok(End(_))` ends the turn with that outcome, and `Err(_)` is
/// the failure that ends the run.
pub(super) async fn recover_call_failure(
    ctx: &mut TurnCtx<'_>,
    failure: ModelFailure,
    persistent: bool,
    rollback: &mut Option<(Vec<Value>, bool)>,
    overflow_compacted: &mut bool,
) -> Result<RepairOutcome, ModelFailure> {
    // `agent.Agent.run_turn` (0.2.0): the Persistent clock is not something a recovery branch can repair.
    if persistent && failure.code.as_deref() == Some("reasoning_deadline_exceeded") {
        return Err(ModelFailure::new(crate::agent::DEADLINE_EXPIRED));
    }
    if persistent && matches!(failure.status, 200 | 400 | 422) && persistent_rejection(&failure.body) {
        // `self.failure_text(exc)`: the status is 200/400/422, so the sign-in hint this call needs for a
        // 401 is never reached.
        let provider = crate::compaction::provider_name(ctx.env.cfg);
        let rendered = crate::failure_text::failure_text(
            &failure,
            ctx.env.cfg,
            &provider,
            ctx.state.meta.get(meta::AUTH).and_then(Value::as_str),
            crate::failure_text::LOGIN_HINT,
        );
        return Err(ModelFailure::new(format!(
            "Persistent reasoning was rejected: {rendered}"
        )));
    }
    // The recovery table is a value: [`classify_recovery`] decides *which* branches apply and in which
    // order (`agent.Agent.run_turn`); this loop only performs them. A branch that changes nothing falls
    // through to the next candidate, which is how the original if-chain behaved.
    let candidates = classify_recovery(
        &failure,
        RecoveryInputs {
            edited_pending: ctx.state.store.edited_pending,
            last_good_exists: TranscriptStore::last_good_path(ctx.env.dir).exists(),
            overflow_compacted: *overflow_compacted,
            rollback: rollback.is_some(),
        },
    );
    for recovery in candidates {
        match recovery {
            // `agent.Agent.run_turn`: an effort validation error cannot be repaired by rewriting.
            Recovery::EffortInvalid => return Err(failure),
            // `agent.Agent.run_turn` (0.2.1): a plain 413 is reported without any repair.
            Recovery::TooLarge => return Err(failure),
            // `agent.Agent.run_turn`: one forced compaction; if it cannot help, `context_full`.
            Recovery::OverflowCompaction => {
                let compacted = match compact_context(ctx, true, rollback).await {
                    Ok(compacted) => compacted,
                    Err(RunErr::Cancelled) => return Ok(RepairOutcome::End(TurnEnd::Cancelled)),
                    Err(RunErr::Failed(inner)) => return Err(inner),
                };
                if !compacted {
                    return Ok(RepairOutcome::End(TurnEnd::ContextFull(context_full_message(ctx))));
                }
                *overflow_compacted = true;
                return Ok(RepairOutcome::Continue);
            }
            Recovery::OverflowExhausted => {
                return Ok(RepairOutcome::End(TurnEnd::ContextFull(context_full_message(ctx))))
            }
            // `agent.Agent.run_turn` — A-M3-08 / R-10.
            Recovery::RollBack => {
                roll_back_to_last_good(ctx, &failure)?;
                return Ok(RepairOutcome::Continue);
            }
            // `agent.Agent.run_turn`: calls without results; only a real repair continues.
            Recovery::PairMissingCalls => {
                let added = ctx.env.client.pair_calls(
                    &mut ctx.state.store.items,
                    "[harness] this tool call has no result: the agent process stopped before it returned",
                );
                if added == 0 {
                    continue;
                }
                ctx.state.notes.push(format!(
                    "[harness] {added} tool call(s) had no result because the agent process stopped before they returned; each got an error result. Re-run them if still needed."
                ));
                journal_event(ctx, "tool_result_repair", json!({"added": added}));
                save_transcript_now(ctx, true)?;
                save_meta_now(ctx)?;
                return Ok(RepairOutcome::Continue);
            }
            // `agent.Agent.run_turn` — R-11: a rejected image poisons every later request.
            Recovery::StripImages => {
                let removed = ctx.env.client.strip_images(&mut ctx.state.store.items);
                if removed == 0 {
                    continue;
                }
                let body = truncate_chars(&failure.body, 1000);
                // Only a status-bearing 400/422 gets the note; a 200 stream failure has already had
                // its streamed text shown, and upstream writes no note for it (`agent.Agent.run_turn`).
                if matches!(failure.status, 400 | 422) {
                    append_note(
                        ctx,
                        &format!(
                            "[harness] the API rejected an attached image (HTTP {}), so every image \
                             attached so far was removed from your transcript. Inspect such files with \
                             bash before viewing them. Error: {body}",
                            failure.status
                        ),
                    );
                }
                journal_event(ctx, "image_strip", json!({"error": body}));
                save_transcript_now(ctx, true)?;
                save_meta_now(ctx)?;
                return Ok(RepairOutcome::Continue);
            }
            // `agent.Agent.run_turn`: reasoning items only verify for the model that wrote them.
            Recovery::StripReasoning => {
                let removed = ctx.env.client.strip_reasoning(&mut ctx.state.store.items);
                if removed == 0 {
                    continue;
                }
                let body = truncate_chars(&failure.body, 1000);
                append_note(
                    ctx,
                    &format!(
                        "[harness] the API rejected earlier reasoning items (HTTP 400), so they were removed from your transcript. Error: {body}"
                    ),
                );
                journal_event(ctx, "reasoning_strip", json!({"error": body}));
                save_transcript_now(ctx, true)?;
                save_meta_now(ctx)?;
                return Ok(RepairOutcome::Continue);
            }
            // `agent.Agent.run_turn` (0.2.0): restoring the original avoids paying for the same summary again.
            Recovery::RevertCompaction => {
                let Some((items, edited)) = rollback.take() else {
                    continue;
                };
                if let Some(map) = ctx.state.meta.as_object_mut() {
                    map.insert(
                        meta::REJECTED_COMPACTION.to_string(),
                        Value::String(ctx.state.summary_key.clone()),
                    );
                }
                ctx.state.store.items = items;
                ctx.state.store.edited_pending = edited;
                // `if not self.edited_pending: self._edit_tail.clear()` (0.2.0): the restored history is the one
                // without a pending edit, so there is nothing left for a tail to preserve.
                if !edited {
                    set_edit_tail(ctx.state.meta, None);
                }
                ctx.state.context_est = Some(compaction::context_tokens_with(
                    ctx.env.cfg,
                    &ctx.state.store.items,
                    ctx.state.meta,
                    &compaction::provider_name(ctx.env.cfg),
                ));
                journal_event(
                    ctx,
                    "transcript_revert",
                    json!({"reason": "compaction", "error": truncate_chars(&failure.body, 1500)}),
                );
                save_transcript_now(ctx, true)?;
                save_meta_now(ctx)?;
                return Err(ModelFailure::new(format!(
                    "The service rejected the compacted conversation. Restored the original and stopped to avoid repeated summary charges. {}",
                    failure.message
                )));
            }
            // `agent.Agent.run_turn`: the plan's usage limit is a terminal state.
            Recovery::UsageLimit => return Ok(RepairOutcome::End(TurnEnd::StoppedUsageLimit)),
            // `agent.Agent.run_turn`: an explicit context-length error is `context_full`.
            Recovery::ContextLength => return Ok(RepairOutcome::End(TurnEnd::ContextFull(context_full_message(ctx)))),
            // Nothing recognised: report the failure. It leaves the loop rather than returning, so the
            // compaction revert below still gets its turn (0.2.0 tries every repair first).
            Recovery::Report => break,
        }
    }
    Err(failure)
}

/// Handle a completed response that carried neither text nor a tool call (`agent.Agent.run_turn`).
///
/// The items a retry needs are kept (for a Persistent session, its reasoning items too), and the third
/// consecutive empty reply becomes the caller-visible error. `Ok(Some(end))` means the stop button
/// interrupted the wait and the turn ends with that outcome; `Ok(None)` means the loop retries.
pub(super) async fn retry_empty_reply(
    ctx: &mut TurnCtx<'_>,
    new_items: &[Value],
    persistent: bool,
    empty_replies: &mut u32,
    transformations: Option<&Value>,
) -> Result<Option<TurnEnd>, ModelFailure> {
    *empty_replies += 1;
    // `kept_new = [item for item in new_items if persistent or item.get(ik::ROLE) == "user"]`: a Persistent
    // session's reasoning items belong to the retry as much as the user items do.
    ctx.state.store.items.extend(
        new_items
            .iter()
            .filter(|item| persistent || item.get(ik::ROLE).and_then(Value::as_str) == Some("user"))
            .cloned(),
    );
    if let Some(transformations) = transformations {
        // `The retry must honor input removals, but not drop what this response added.`
        let keep_ids: Vec<String> = new_items
            .iter()
            .filter(|item| persistent || item.get(ik::ROLE).and_then(Value::as_str) == Some("user"))
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("reasoning"))
            .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
            .collect();
        let entries = transformations.as_array().map(Vec::as_slice).unwrap_or(&[]);
        ctx.env
            .client
            .prune_transformations(&mut ctx.state.store.items, entries, &keep_ids);
    }
    save_transcript_now(ctx, true)?;
    save_meta_now(ctx)?;
    if *empty_replies >= 3 {
        return Err(ModelFailure::new(
            "the model returned no assistant text or tool calls in 3 consecutive responses; \
             no final answer was received",
        ));
    }
    log(
        ctx,
        &format!(
            "model returned no assistant text or tool calls; retrying in {}s ({}/2)",
            fmt_g(RETRY_DELAY_S),
            *empty_replies
        ),
    );
    observe(
        ctx,
        "retry",
        json!({
            "reason": "the model sent an empty reply",
            "status": Value::Null,
            "wait_s": RETRY_DELAY_S,
            "attempt": *empty_replies,
            "max_retries": 2,
            "layer": "empty",
        }),
    );
    if sleep_cancellable(ctx, RETRY_DELAY_S).await {
        return Ok(Some(TurnEnd::Cancelled));
    }
    Ok(None)
}
