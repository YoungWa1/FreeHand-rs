//! Anthropic prompt-cache breakpoints and the Messages stream relay.
//!
//! Three pieces of the Anthropic path live here, all ported from `providers.py`:
//!
//! * [`cache_points`] — which earlier requests' ends may take an explicit `cache_control` breakpoint
//!   (`providers.Anthropic`);
//! * [`mark_cache_points`] — write those breakpoints onto a request's messages (`calltrace.mark_cache_points`, applied at
//!   `providers.Responses`);
//! * [`Relay`] — turn each streamed Messages event into the Responses event names the display understands
//!   (`providers.Responses`).
//!
//! [`openrouter_cache_control`] is the OpenRouter `anthropic/*` variant of the same idea (`providers.Responses`).
//!
//! **Wired (0.1.5.43, X audit B7):** `send.rs` calls [`cache_points`] on every Anthropic request, rewrites the wire
//! `messages` with [`mark_cache_points`], and passes the points to `trace_request` (the trace keeps the unmarked
//! body). The streaming callback in `send.rs` drives [`Relay::relay_named`] one parsed event at a time; [`Relay`] is
//! the single relay implementation (the older duplicate `AnthropicRelayState` in `send.rs` was folded into it).

use freehand_core::event_kind::EventKind;
use freehand_core::py::py_int;
use freehand_core::py::truthy as py_truthy;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The API's prompt-cache breakpoint limit per request, the top-level automatic breakpoint included
/// (`providers.Chat.body`).
pub const CACHE_BREAKPOINTS: usize = 4;

/// How many earlier request ends upstream keeps in `agent.request_ends` (`providers.Chat.body`: `[-3:]`).
pub const REQUEST_ENDS: usize = 3;

/// Messages that get an explicit prompt-cache breakpoint: where each of the last three requests ended.
///
/// Ported line by line from `providers.get`. The rules, in the order the upstream code applies them:
///
/// * A message is cacheable only when its role is `user` or `assistant`, its `content` is a non-empty list, and its
///   **last** block is a dict whose `type` is neither `thinking` nor `redacted_thinking` (L1146-1149).
/// * An empty text block is not cacheable — a block that reads `{"type": "text", "text": ""}` (or whose `text` is
///   otherwise falsy) is rejected (L1150), because the API refuses it.
/// * A block that already carries `cache_control` is not cacheable (L1150). Those blocks still count against the
///   limit: `used` sums every `cache_control` block in the whole transcript (L1151-1152), and the explicit
///   allowance is `CACHE_BREAKPOINTS - 1 - used` (L1155).
/// * `ends` is de-duplicated and walked newest-first (L1154). For each end, the candidate is
///   `min(end - 1, len(messages) - 2)` (L1157) — the final message keeps the automatic top-level breakpoint — and
///   the scan walks backwards to the nearest cacheable message (L1158-1159). A position is never repeated
///   (L1160), and the result is returned ascending (L1162).
///
/// `ends` is `agent.request_ends`, the message counts of the last three requests. An end past the list is clamped;
/// an empty or one-message list yields no point at all.
pub fn cache_points(ends: &[usize], messages: &[Value]) -> Vec<usize> {
    // `used = sum(1 for m in messages if isinstance(m.get("content"), list) for b in m["content"]
    //            if isinstance(b, dict) and "cache_control" in b)` (L1151-1152).
    let used = messages
        .iter()
        .filter_map(|message| message.get("content").and_then(Value::as_array))
        .flatten()
        .filter(|block| block.as_object().is_some_and(|b| b.contains_key("cache_control")))
        .count();

    // `sorted(set(ends), reverse=True)` (L1154).
    let mut sorted_ends = ends.to_vec();
    sorted_ends.sort_unstable();
    sorted_ends.dedup();

    let allowance = CACHE_BREAKPOINTS as i64 - 1 - used as i64;
    let final_message = messages.len() as i64 - 2;
    let mut points: Vec<usize> = Vec::new();
    for end in sorted_ends.into_iter().rev() {
        if points.len() as i64 >= allowance {
            break;
        }
        // `i = min(end - 1, len(messages) - 2)`: the final message has the automatic breakpoint (L1157).
        let mut i = (end as i64 - 1).min(final_message);
        while i >= 0 && !cacheable(&messages[i as usize]) {
            i -= 1;
        }
        if i >= 0 {
            let index = i as usize;
            if !points.contains(&index) {
                points.push(index);
            }
        }
    }
    points.sort_unstable();
    points
}

/// The per-message test of `cache_points` (`providers.Anthropic.cache_points`).
fn cacheable(message: &Value) -> bool {
    let Some(message) = message.as_object() else {
        return false;
    };
    if message.get("role").and_then(Value::as_str) != Some("user")
        && message.get("role").and_then(Value::as_str) != Some("assistant")
    {
        return false;
    }
    let Some(Value::Array(content)) = message.get("content") else {
        return false;
    };
    if content.is_empty() {
        return false;
    }
    let Some(last) = content.last().and_then(Value::as_object) else {
        return false;
    };
    let kind = last.get("type").and_then(Value::as_str);
    if matches!(kind, Some("thinking") | Some("redacted_thinking")) {
        return false;
    }
    // `not (last.get("type") == "text" and not last.get("text"))`.
    if kind == Some("text") && !last.get("text").is_some_and(py_truthy) {
        return false;
    }
    !last.contains_key("cache_control")
}

/// Add a prompt-cache breakpoint to the **last content block** of each message index in `points`.
///
/// `calltrace.mark_cache_points` writes the breakpoint on the message's last block, never on
/// the message itself; it is what `providers.Anthropic.materialize_images.content` sends as the wire form while the trace keeps the messages
/// unmarked. The block is marked with `{"cache_control": {"type": "ephemeral"}}`.
///
/// An existing `cache_control` is **overwritten**, exactly as the upstream dict merge
/// `{**content[-1], "cache_control": {"type": "ephemeral"}}` does: the later key wins. That matters for the contract
/// even though [`cache_points`] never returns a position whose last block is already marked (L1150): this function is
/// exported, and a caller that marks a breakpoint the API's own limit already reached must get upstream's answer, not
/// a silently kept older value.
///
/// Out-of-range indices are ignored rather than panicking; the runtime never produces them, because `points` comes
/// from `cache_points` over the same list.
pub fn mark_cache_points(messages: &mut [Value], points: &[usize]) {
    for &index in points {
        let Some(message) = messages.get_mut(index) else {
            continue;
        };
        let Some(content) = message.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let Some(Value::Object(last)) = content.last_mut() else {
            continue;
        };
        last.insert("cache_control".into(), json!({"type": "ephemeral"}));
    }
}

/// `_chat_mark_anthropic_cache` (`providers._chat_mark_anthropic_cache`): OpenRouter forwards Anthropic `cache_control`
/// breakpoints on `anthropic/*` models.
///
/// The implementation already lives in [`crate::chat::mark_anthropic_cache`]; this is the same-named entry on the
/// Anthropic side so the two call sites of the rule stay one function. It marks the first message and, when there
/// are two or more, the last one (`L750`):
///
/// * a non-empty **string** content becomes one `{"type": "text", "text": ..., "cache_control": ...}` block
///   (L753-754);
/// * a non-empty **list** whose last block is a dict without `cache_control` gets the mark on that last block
///   (L755-758);
/// * an empty string, an empty list, or a last block that already carries `cache_control` is left as it is.
pub fn openrouter_cache_control(messages: &[Value]) -> Vec<Value> {
    crate::chat::mark_anthropic_cache(messages)
}

/// One thing the relay does with a streamed event.
#[derive(Debug, Clone, PartialEq)]
pub enum RelayEmit {
    /// `agent._on_stream(event, data)`: tell the display about this event.
    Stream { event: &'static str, data: Value },
    /// `agent._check_cancel()`: the only cancellation checkpoint on the Anthropic path.
    CheckCancel,
}

/// `Anthropic.relay` (`providers.Anthropic.relay`): pass streamed events on in the Responses event names the display
/// understands.
///
/// The relay is a translator with exactly one piece of state, `kinds`: the content-block type recorded for each
/// stream index at `content_block_start` (L1356). Nothing is accumulated — the SDK assembles the reply
/// (`get_final_message`), and [`crate::anthropic::assemble_stream`] is the Rust replacement for that.
///
/// | Anthropic event | emits |
/// |---|---|
/// | `content_block_start` | records `kinds[index]`; `thinking` also emits `response.reasoning_summary_part.added` |
/// | `content_block_delta` `text_delta` | `response.output_text.delta` with `{"delta": text}` |
/// | `content_block_delta` `thinking_delta` | `response.reasoning_summary_text.delta` with `{"delta": thinking}` |
/// | `content_block_delta` anything else | only [`RelayEmit::CheckCancel`] |
/// | `content_block_stop` | `response.reasoning_summary_part.done` for a `thinking` block, `response.output_item.done` otherwise |
/// | `message_stop` | `response.completed` |
/// | anything else (`message_start`, `message_delta`, `ping`, …) | only [`RelayEmit::CheckCancel`] |
///
/// Callers forward each [`RelayEmit::Stream`] to the display and run the cancellation check on
/// [`RelayEmit::CheckCancel`]. This is deliberately not folded into the assembler: the two are separate upstream
/// concerns, and the relay's cancel checks are what make cancellation effective mid-stream.
#[derive(Debug, Default, Clone)]
pub struct Relay {
    kinds: BTreeMap<i64, String>,
}

impl Relay {
    pub fn new() -> Self {
        Self::default()
    }

    /// The content-block type seen at each stream index (`providers.Anthropic.materialize_images.content`), the relay's only state.
    pub fn kinds(&self) -> &BTreeMap<i64, String> {
        &self.kinds
    }

    /// Handle one parsed Messages event, returning what the display (and the cancel hook) should see.
    pub fn relay(&mut self, event: &Value) -> Vec<RelayEmit> {
        self.relay_named("", event)
    }

    /// [`Self::relay`] with the SSE `event:` name as the fallback when the payload carries no non-empty `type`.
    ///
    /// This is the one relay implementation: the fixture-driven [`Self::relay`] API passes an empty name, and the
    /// streaming callback in `send.rs` passes the wire event name so an event without `type` still works. A missing
    /// `text`/`thinking` in a delta renders as `""` (the streaming path's long-standing default).
    pub fn relay_named(&mut self, name: &str, event: &Value) -> Vec<RelayEmit> {
        let event_type = match event.get("type").and_then(Value::as_str) {
            Some(kind) if !kind.is_empty() => kind,
            _ => name,
        };
        match EventKind::from_str(event_type) {
            Some(EventKind::ContentBlockStart) => {
                let index = event.get("index").and_then(py_int).unwrap_or(0);
                let block = event.get("content_block").cloned().unwrap_or(Value::Null);
                let block_type = block.get("type").and_then(Value::as_str).unwrap_or("").to_string();
                self.kinds.insert(index, block_type.clone());
                if block_type == "thinking" {
                    return vec![RelayEmit::Stream {
                        event: EventKind::ResponseReasoningSummaryPartAdded.as_str(),
                        data: json!({}),
                    }];
                }
                Vec::new()
            }
            Some(EventKind::ContentBlockDelta) => {
                let delta = event.get("delta").cloned().unwrap_or(Value::Null);
                match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => vec![RelayEmit::Stream {
                        event: EventKind::ResponseOutputTextDelta.as_str(),
                        data: json!({"delta": delta.get("text").cloned().unwrap_or_else(|| json!(""))}),
                    }],
                    "thinking_delta" => vec![RelayEmit::Stream {
                        event: EventKind::ResponseReasoningSummaryTextDelta.as_str(),
                        data: json!({"delta": delta.get("thinking").cloned().unwrap_or_else(|| json!(""))}),
                    }],
                    // `input_json_delta`, `signature_delta`, `citations_delta`: the SDK accumulates them, the relay
                    // only checks for cancellation (L1365-1366).
                    _ => vec![RelayEmit::CheckCancel],
                }
            }
            Some(EventKind::ContentBlockStop) => {
                let index = event.get("index").and_then(py_int).unwrap_or(0);
                let event_name = if self.kinds.get(&index).map(String::as_str) == Some("thinking") {
                    EventKind::ResponseReasoningSummaryPartDone.as_str()
                } else {
                    EventKind::ResponseOutputItemDone.as_str()
                };
                vec![RelayEmit::Stream {
                    event: event_name,
                    data: json!({}),
                }]
            }
            Some(EventKind::MessageStop) => vec![RelayEmit::Stream {
                event: EventKind::ResponseCompleted.as_str(),
                data: json!({}),
            }],
            // `message_start`, `message_delta`, `ping` and anything newer: a cancellation checkpoint only
            // (L1373-1374).
            _ => vec![RelayEmit::CheckCancel],
        }
    }
}
