//! Transcript editing, rollback, saving and end-of-turn persistence.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// `self._edit_tail` (0.2.0): the current turn's items that are not part of the provisional (edited) transcript.
///
/// Upstream keeps this in memory and mirrors it into `meta["transcript_edit_tail"]` on every `save_transcript`, so a
/// crash between the edit and the next save can still put those items back. This port keeps one copy — in `meta`,
/// which is saved the same way and read back by `load_state` — so the two can never disagree.
pub(crate) fn edit_tail(meta: &Value) -> Vec<Value> {
    meta.get(meta::TRANSCRIPT_EDIT_TAIL)
        .and_then(Value::as_array)
        .map(|items| {
            // 0.2.2.3: only transcript-item objects of a bounded length may be put back by a rejected edit, even if
            // a tail was forged on disk (see `meta_guard::sanitize_edit_tail` for the load-time check).
            items
                .iter()
                .filter(|item| item.is_object())
                .take(crate::meta_guard::MAX_EDIT_TAIL_ITEMS)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// [`edit_tail`]'s writer. `None` removes the key, which is what upstream does when the edit is no longer pending or
/// the tail is empty.
pub(crate) fn set_edit_tail(meta: &mut Value, tail: Option<&[Value]>) {
    let Some(map) = meta.as_object_mut() else { return };
    match tail {
        Some(tail) if !tail.is_empty() => {
            map.insert(meta::TRANSCRIPT_EDIT_TAIL.to_string(), Value::Array(tail.to_vec()));
        }
        _ => {
            map.remove(meta::TRANSCRIPT_EDIT_TAIL);
        }
    }
}

/// `Agent.save_transcript`'s `transcript_edit_tail` half (0.2.0): kept while an edit is pending and there is a tail,
/// dropped otherwise. Called right after the store's own save, which knows nothing about the tail.
pub(crate) fn sync_edit_tail(meta: &mut Value, edited_pending: bool) {
    let tail = edit_tail(meta);
    set_edit_tail(meta, (edited_pending && !tail.is_empty()).then_some(tail.as_slice()));
}

/// `load_transcript_if_edited(when)`: delegate to the single implementation in
/// `freehand_session::transcript`, which `Agent::switch_api` also uses, and turn the adopted edit into the
/// journal/observe input. Non-adoptions (missing, unchanged, unloadable) need no event here.
pub(super) fn load_transcript_if_edited(
    ctx: &mut TurnCtx<'_>,
    when: &str,
) -> Result<Option<TranscriptEdit>, ModelFailure> {
    let edited = ctx
        .state
        .store
        .load_transcript_if_edited(ctx.env.dir, &mut *ctx.state.meta, &mut *ctx.state.notes, when)
        .map_err(|error| io_failure("read transcript.json", error))?;
    Ok(match edited {
        Edited::Adopted(edit) => Some(edit),
        Edited::Missing | Edited::Unchanged | Edited::Unloadable { .. } => None,
    })
}

/// `load_transcript_if_edited(when)` plus the journal/observe around it (`agent.Agent.load_transcript_if_edited`).
///
/// This wrapper itself never touches `saved_len`/`saved_bytes`: the adoption in [`load_transcript_if_edited`] moves
/// them to what the edited file now holds for a non-append-view adoption (0.2.2), and `save_transcript` is the only
/// other writer. A mid-turn tail starts at `step_len` and is deduplicated from the live view; the raw tail stays in
/// `meta["transcript_edit_tail"]` for a rejected edit.
pub(crate) fn adopt_edits(ctx: &mut TurnCtx<'_>, when: &str) -> Result<(), ModelFailure> {
    let Some(edit) = load_transcript_if_edited(ctx, when)? else {
        return Ok(());
    };

    // `agent.Agent.load_transcript_if_edited`: `t0 = self.context_est or int(self.meta.get("last_context_tokens") or 0)`
    // and the edit's estimate becomes `self.context_est` until the next request reports usage (F93).
    let t0 = ctx
        .state
        .context_est
        .unwrap_or_else(|| meta_f64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS).max(0.0) as u64) as i64;
    let (estimate, images_before, images_after) =
        tokens::estimate_tokens(t0, &Value::Array(edit.old.clone()), &Value::Array(edit.edited.clone()));
    ctx.state.context_est = estimate.map(|value| value.max(0) as u64).or(Some(t0.max(0) as u64));
    // `agent.Agent.sync`: "the model viewing images (adding them, as the prompt says to) rather than editing what it has
    // seen". `between turns` is a sync, never a view, so it stays null.
    let viewed = if when == "between turns" {
        Value::Null
    } else {
        tokens::viewed_images(&Value::Array(edit.old.clone()), &Value::Array(edit.edited.clone()))
            .map_or(Value::Null, Value::Array)
    };
    let fields = json!({
        "when": edit.when,
        "items_before": edit.items_before,
        "items_after": edit.items_after,
        "tail": edit.tail,
        "bytes_before": edit.bytes_before,
        "bytes_after": edit.bytes_after,
        "tokens_before": if t0 > 0 { json!(t0) } else { Value::Null },
        "tokens_after_est": estimate.map_or(Value::Null, |value| json!(value)),
        "images_before": images_before,
        "images_after": images_after,
        "viewed": viewed.clone(),
    });
    journal_event(ctx, "transcript_edit", fields.clone());
    // `agent.Agent.load_transcript_if_edited`: the trace keeps the before/after lists so a repaired transcript can be audited.
    ctx.env.client.trace_edit(
        meta_u64(ctx.state.meta, meta::TURN),
        &edit.when,
        &edit.old,
        &edit.edited,
    );
    observe(
        ctx,
        "transcript_edit",
        json!({
            "when": edit.when,
            "before": edit.items_before,
            "after": edit.items_after,
            "bytes_before": edit.bytes_before,
            "bytes_after": edit.bytes_after,
            "tail": edit.tail,
            "tokens_before": fields.get("tokens_before").cloned().unwrap_or(Value::Null),
            "tokens_after_est": fields.get("tokens_after_est").cloned().unwrap_or(Value::Null),
            "images_before": images_before,
            "images_after": images_after,
            "viewed": viewed,
        }),
    );
    publish_live(ctx);
    Ok(())
}

/// `agent.Agent.save_transcript` — A-M3-08. Upstream restores the last accepted items and calls the *default*
/// `save_transcript()`, i.e. `good=True` (`agent.Agent.save_transcript`, `990`): `edited_pending` was just cleared, so the copy
/// step runs and re-writes `transcript.last_good.json` from what was restored — the same bytes it already held.
/// Keeping `good=false` here (as this port did) was a deviation, not a safety net: with the source and destination
/// identical the only observable difference is a stale `last_good` file that was not re-serialised.
pub(super) fn roll_back_to_last_good(ctx: &mut TurnCtx<'_>, failure: &ModelFailure) -> Result<(), ModelFailure> {
    let path = TranscriptStore::last_good_path(ctx.env.dir);
    let raw = std::fs::read(&path).map_err(|error| io_failure("read transcript.last_good.json", error))?;
    let data: Value = serde_json::from_slice(&raw)
        .map_err(|error| ModelFailure::new(format!("transcript.last_good.json: {error}")))?;
    let mut items = data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| ModelFailure::new("transcript.last_good.json has no items list"))?;
    // `self.items = json.loads(last_good)["items"] + self._edit_tail; self._edit_tail = []` (0.2.0): the items the
    // turn produced after the rejected edit are kept — the message the person just sent, its attachments and any
    // tool results are not what the service rejected.
    items.extend(edit_tail(ctx.state.meta));
    set_edit_tail(ctx.state.meta, None);

    let body = truncate_chars(&failure.body, 1500);
    ctx.state.store.items = items;
    // `agent.Agent.run_turn`: a status-bearing rejection names its status; a 200 stream validation has no status to name.
    let reason = if matches!(failure.status, 400 | 422) {
        format!("HTTP {}", failure.status)
    } else {
        "stream validation".to_string()
    };
    let note = format!(
        "[harness] the API rejected your edited transcript ({reason}); the last accepted transcript was \
         restored. Error: {body}"
    );
    let message = ctx.env.client.note(&note);
    ctx.state.store.items.push(message);
    journal_event(ctx, "transcript_revert", json!({"error": body}));
    ctx.state.store.edited_pending = false;
    save_transcript_now(ctx, true)?;
    save_meta_now(ctx)?;
    Ok(())
}

/// `flush_notes()` (`agent.Agent.flush_notes`): every queued note becomes one provider message, and the queue empties.
pub(crate) fn flush_notes(ctx: &mut TurnCtx<'_>) {
    if ctx.state.notes.is_empty() {
        return;
    }
    let text = std::mem::take(&mut *ctx.state.notes).join("\n");
    let note = ctx.env.client.note(&text);
    ctx.state.store.items.push(note);
}

/// `save_mid_turn()` (`agent.Agent.save_mid_turn`, 0.2.2): write the calls and each tool result to
/// `transcript.json` before the next step runs.
///
/// A process killed mid-turn then resumes knowing which calls ran; calls still without a result get one from
/// `repair_tool_pairs()`. `good=False` keeps this unaccepted state out of `transcript.last_good.json`; writing
/// `meta.json` keeps the transcript hash fresh so the checkpoint is not mistaken for an offline edit on resume.
pub(super) fn save_mid_turn(ctx: &mut TurnCtx<'_>) -> Result<(), ModelFailure> {
    adopt_edits(ctx, "mid-turn")?;
    save_transcript_now(ctx, false)?;
    save_meta_now(ctx)
}

pub(super) fn save_transcript_now(ctx: &mut TurnCtx<'_>, good: bool) -> Result<(), ModelFailure> {
    // `Agent.save_transcript` (0.1.6): freeze local image references before writing the transcript. The fast path
    // leaves the list untouched (no clone) when no item holds a local image reference.
    if let Some(captured) =
        crate::agent::capture_transcript_images_if_needed(ctx.env.cfg, ctx.env.dir, &ctx.state.store.items)
    {
        ctx.state.store.items = captured;
    }
    let edited_pending = ctx.state.store.edited_pending;
    transcript::save_transcript(ctx.state.store, ctx.env.dir, ctx.state.meta, good)
        .map_err(|error| io_failure("save transcript", error))?;
    // `Agent.save_transcript` (0.2.0): the provisional edit's tail rides in `meta` beside `transcript_edit_pending`.
    sync_edit_tail(ctx.state.meta, edited_pending);
    Ok(())
}

pub(super) fn save_meta_now(ctx: &mut TurnCtx<'_>) -> Result<(), ModelFailure> {
    let t0 = meta_f64(ctx.state.meta, meta::T0);
    transcript::save_meta_at(ctx.env.dir, ctx.state.meta, now(ctx), t0)
        .map(|_| ())
        .map_err(|error| io_failure("save meta", error))
}

/// The Copilot session estimate of the items added since `response_start` (0.1.6), used before `adopt_edits`.
///
/// A mid-turn edit adopted while the tools ran may have shortened the transcript below `response_start`; the old
/// direct slice panicked then. Clamping the start to the current length keeps the estimate for whatever is still
/// there (and yields 0 when nothing is).
pub(super) fn copilot_extra_tail(items: &[Value], response_start: usize) -> u64 {
    let start = response_start.min(items.len());
    compaction::estimate(&Value::Array(items[start..].to_vec()))
}

/// The teardown that ends a turn whose reply was digested and whose calls ran.
///
/// The order (adopt an edit made through bash during this turn, notes, the status line, the transcript,
/// then meta) is the one the loop's sequential save has always followed; moving a line of it changes what
/// the next turn reads. See the comments copied from `agent.Agent.save_transcript`.
pub(super) fn persist_turn_end(
    ctx: &mut TurnCtx<'_>,
    calls: &[Value],
    response_start: usize,
    transformations: Option<&Value>,
    new_reasoning_ids: &[String],
) -> Result<(), ModelFailure> {
    let tool_calls = calls.len();
    // ---- the teardown order of docs §2.2; do not move a line of this block ------------------------------ //
    // `agent.Agent.save_transcript` ★ adopt an edit made through bash during this turn. 0.2.2 moves `saved_len` to
    // the adopted file (unless an append-only image edit); the mid-turn tail starts at `step_len` and drops items
    // the edited file already contains, so nothing is appended twice.
    // 0.1.6: the next disposable Copilot session imports the new tool output too; keep this estimate out of billing.
    if !calls.is_empty() && compaction::provider_name(ctx.env.cfg) == "copilot" {
        let extra = copilot_extra_tail(&ctx.state.store.items, response_start);
        ctx.state.context_est = Some(meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS) + extra);
    }
    adopt_edits(ctx, "mid-turn")?;
    // 0.2.1 (`agent.Agent.run_turn`): apply the service's input removals to the transcript, but keep the
    // reasoning items this response just added.
    if let Some(transformations) = transformations {
        let entries = transformations.as_array().map(Vec::as_slice).unwrap_or(&[]);
        ctx.env
            .client
            .prune_transformations(&mut ctx.state.store.items, entries, new_reasoning_ids);
    }
    // `agent.Agent.save_transcript` ★ notes become one provider message, then the status line goes last.
    flush_notes(ctx);
    let status_line = status_line(ctx);
    if status_line_enabled(ctx.env.cfg) {
        // `agent.Agent.save_transcript`
        let note = ctx.env.client.note(&status_line);
        ctx.state.store.items.push(note);
    }
    // `agent.Agent.save_transcript` ★ the transcript first (it updates sha/len and copies last_good) ...
    save_transcript_now(ctx, true)?;
    // `agent.Agent.save_transcript` ★ ... then meta, which persists the sha the transcript just changed.
    save_meta_now(ctx)?;
    // `agent.Agent.save_transcript`
    log(
        ctx,
        &format!(
            "{} | {tool_calls} tool calls | {} items",
            status_line.get(10..).unwrap_or(&status_line),
            ctx.state.store.items.len()
        ),
    );
    // --------------------------------------------------------------------------------------------------- //

    Ok(())
}

/// Record that the service accepted what we sent (`agent.Agent.run_turn`).
///
/// The rejected-summary fingerprint and the pending-edit flag no longer apply, the reply is accounted into the
/// cost/token totals and the keepalive state, and the compaction usage anchor is stored when compaction is enabled.
/// Clearing the rollback/flags is the caller's job after the `context_exhausted` branch (0.2.2), which needs the
/// rollback that was in effect when the request went out.
pub(super) fn accept_model_reply(ctx: &mut TurnCtx<'_>, reply: &ModelReply, checkpoint: Option<Value>) {
    // `agent.Agent.run_turn` (0.2.0): the request was accepted, so the last rejected-summary fingerprint no
    // longer applies — a later compaction may try again.
    if let Some(map) = ctx.state.meta.as_object_mut() {
        map.remove(meta::REJECTED_COMPACTION);
    }
    // `agent.Agent.run_turn`: the API accepted what we sent, so an edit is no longer "pending".
    ctx.state.store.edited_pending = false;
    // `self._edit_tail.clear()` (0.2.0): what the tail was there for — a rejected edit — can no longer happen.
    set_edit_tail(ctx.state.meta, None);
    account(ctx, reply);
    prepare_keepalive(ctx, reply);
    publish_live(ctx);
    // `agent.Agent.run_turn`: the request was accepted, so its real input count anchors the next estimate.
    if let Some(mut checkpoint) = checkpoint {
        if let Some(map) = checkpoint.as_object_mut() {
            map.insert(
                "tokens".to_string(),
                json!(meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS)),
            );
        }
        if let Some(meta) = ctx.state.meta.as_object_mut() {
            meta.insert(crate::meta::COMPACTION_USAGE.to_string(), checkpoint);
        }
    }
}
