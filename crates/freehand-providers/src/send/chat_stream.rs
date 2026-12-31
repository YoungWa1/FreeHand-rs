//! The Chat stream state machine: the reply path, the buffered assembler and the incremental state.

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use crate::sse;

use crate::chat::{self, py_truthy};
use crate::error::ModelError;
use crate::transport::Response;
use crate::usage::chat_usage;
use freehand_core::event_kind::EventKind;

use super::config::{emit_stream, SendReply};
use super::reply::{check_json_reply, from_stream_failure, interrupted, reply_from_normalised};

/// Chat: `read_stream` when streamed, otherwise `check_json_reply` then `from_json` (`providers.check_json_reply`).
///
/// Both assembled shapes already carry the normalised extras (`Chat.from_json`, `Chat.read_stream`), so they are read
/// back out rather than recomputed: `model`, `refusal` and `incomplete_details` are how a truncated or refused Chat
/// turn is told apart from a finished one.
pub(super) fn chat_reply(
    response: &Response,
    is_sse: bool,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
    used_ids: &HashSet<String>,
) -> Result<SendReply, ModelError> {
    let data = if is_sse {
        chat_assemble_stream_used(&response.body, observer, used_ids)?
    } else {
        let raw = response.json()?;
        let checked = check_json_reply(raw, chat_complete)?;
        chat_from_json(&checked, used_ids)
    };
    Ok(reply_from_normalised(&data))
}

/// `bool(choices) and isinstance(choices[0].message, dict) and choices[0].finish_reason is not None`
/// (`providers.Chat.pair_calls`).
pub(super) fn chat_complete(data: &Value) -> bool {
    let first = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let first = if py_truthy(&first) { first } else { json!({}) };
    first.get("message").is_some_and(Value::is_object)
        && first.get("finish_reason").is_some_and(|reason| !reason.is_null())
}

/// `Chat.from_json` (`providers.Chat.from_json`): a buffered Chat reply in the shape `read_stream` would produce.
fn chat_from_json(data: &Value, used_ids: &HashSet<String>) -> Value {
    let choice = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let choice = if py_truthy(&choice) { choice } else { json!({}) };
    let message = choice
        .get("message")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let mut output = Map::new();
    output.insert("role".into(), Value::String("assistant".into()));
    output.insert(
        "content".into(),
        message
            .get("content")
            .filter(|value| py_truthy(value))
            .cloned()
            .unwrap_or_else(|| Value::String(String::new())),
    );
    if let Some(calls) = message.get("tool_calls").filter(|value| py_truthy(value)) {
        output.insert(
            "tool_calls".into(),
            Value::Array(crate::chat_calls::fill_chat_call_ids(
                calls.as_array().map(Vec::as_slice).unwrap_or(&[]),
                used_ids,
            )),
        );
    }
    let reasoning = message
        .get("reasoning_content")
        .filter(|value| py_truthy(value))
        .or_else(|| message.get("reasoning").filter(|value| py_truthy(value)));
    if let Some(reasoning) = reasoning {
        output.insert("reasoning_content".into(), reasoning.clone());
    }
    if let Some(details) = message.get("reasoning_details").filter(|value| py_truthy(value)) {
        output.insert("reasoning_details".into(), details.clone());
    }

    let finish = choice.get("finish_reason");
    json!({
        "output": Value::Object(output),
        "usage": chat_usage(data.get("usage").unwrap_or(&Value::Null)),
        "model": data.get("model").cloned().unwrap_or(Value::Null),
        "status": if finish == Some(&Value::String("length".into())) { "incomplete" } else { "completed" },
        "refusal": if message.get("refusal").is_some_and(py_truthy)
            || finish == Some(&Value::String("content_filter".into())) {
            json!({"type": "refusal"})
        } else {
            Value::Null
        },
        "incomplete_details": if finish == Some(&Value::String("length".into())) {
            json!({"reason": "length"})
        } else {
            Value::Null
        },
    })
}

/// `Chat.read_stream` (`providers.Chat.read_stream`) as a state machine over the SSE events, so the same code both emits
/// each increment as it arrives and assembles the final reply.
#[derive(Default)]
pub(crate) struct ChatStreamState {
    pub(crate) content: String,
    pub(crate) reasoning: String,
    model: Option<Value>,
    finish: Option<Value>,
    reasoning_details: Vec<Value>,
    calls: crate::chat_calls::ChatCallAssembler,
    used_ids: HashSet<String>,
    usage: Value,
    done: bool,
    refused: bool,
    started_reasoning: bool,
    /// The first failure a frame signalled; a streaming callback cannot return it, so it is held for the caller.
    pub(crate) error: Option<ModelError>,
}

impl ChatStreamState {
    /// The assembler starts knowing the transcript's tool-call ids, so fallback ids never collide.
    pub(crate) fn new(used_ids: HashSet<String>) -> Self {
        Self {
            used_ids,
            ..Self::default()
        }
    }

    /// One SSE event. `Ok(true)` means the stream ended with `[DONE]`.
    pub(crate) fn feed(
        &mut self,
        event: &crate::sse::SseEvent,
        observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
    ) -> Result<bool, ModelError> {
        if self.done {
            return Ok(true);
        }
        if chat::is_done(event) {
            self.done = true;
            return Ok(true);
        }
        let Some(chunk) = event.json() else {
            return Ok(false);
        };
        if chunk.get("error").is_some_and(py_truthy) {
            if let Some(failure) = chat::stream_failure(event) {
                return Err(from_stream_failure(&failure));
            }
        }
        if let Some(name) = chunk.get("model").filter(|value| py_truthy(value)) {
            self.model = Some(name.clone());
        }
        if let Some(counts) = chunk.get("usage").filter(|value| py_truthy(value)) {
            self.usage = counts.clone();
        }
        let choices = chunk
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for choice in &choices {
            let delta = choice.get("delta").cloned().unwrap_or_else(|| json!({}));
            self.refused |= delta.get("refusal").is_some_and(py_truthy);
            if let Some(details) = delta.get("reasoning_details").filter(|value| py_truthy(value)) {
                chat::merge_stream_list(&mut self.reasoning_details, details);
            }
            let piece = delta
                .get("reasoning_content")
                .filter(|value| py_truthy(value))
                .or_else(|| delta.get("reasoning").filter(|value| py_truthy(value)));
            if let Some(Value::String(piece)) = piece {
                // `providers.Chat.normalize_parts.part`: the first reasoning piece announces the summary block, every piece is a
                // delta; the done event comes after the loop.
                if !self.started_reasoning {
                    self.started_reasoning = true;
                    emit_stream(observer, "response.reasoning_summary_part.added", json!({}));
                }
                self.reasoning.push_str(piece);
                emit_stream(
                    observer,
                    EventKind::ResponseReasoningSummaryTextDelta.as_str(),
                    json!({ "delta": piece }),
                );
            }
            if let Some(Value::String(piece)) = delta.get("content").filter(|value| py_truthy(value)) {
                self.content.push_str(piece);
                emit_stream(
                    observer,
                    EventKind::ResponseOutputTextDelta.as_str(),
                    json!({ "delta": piece }),
                );
            }
            for call in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                self.calls.add(&call).map_err(interrupted)?;
            }
            if let Some(reason) = choice.get("finish_reason").filter(|value| py_truthy(value)) {
                self.finish = Some(reason.clone());
            }
        }
        Ok(false)
    }

    /// The checks and block-level done events that only make sense once the whole stream is in (`providers.Chat.normalize_parts`).
    pub(crate) fn finish(&mut self, observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>) -> Result<(), ModelError> {
        if !self.done && self.finish.is_none() {
            return Err(interrupted("the stream ended before its final chunk".into()));
        }
        if self.started_reasoning {
            emit_stream(observer, "response.reasoning_summary_part.done", json!({}));
        }
        emit_stream(observer, EventKind::ResponseOutputItemDone.as_str(), json!({}));
        emit_stream(observer, EventKind::ResponseCompleted.as_str(), json!({}));
        Ok(())
    }

    /// The provider's normalised reply (`providers.Chat.body`).
    pub(crate) fn into_value(mut self) -> Value {
        let mut message = Map::new();
        message.insert("role".into(), Value::String("assistant".into()));
        let tool_calls = std::mem::take(&mut self.calls).finish(&self.used_ids);
        message.insert(
            "content".into(),
            if !self.content.is_empty() {
                Value::String(self.content)
            } else if tool_calls.is_empty() {
                Value::Null
            } else {
                Value::String(String::new())
            },
        );
        if !tool_calls.is_empty() {
            message.insert("tool_calls".into(), Value::Array(tool_calls));
        }
        if !self.reasoning.is_empty() {
            message.insert("reasoning_content".into(), Value::String(self.reasoning));
        }
        if !self.reasoning_details.is_empty() {
            message.insert(
                "reasoning_details".into(),
                Value::Array(std::mem::take(&mut self.reasoning_details)),
            );
        }

        let incomplete = self.finish.as_ref() == Some(&Value::String("length".into()));
        json!({
            "output": Value::Object(message),
            "usage": chat_usage(&self.usage),
            "model": self.model.unwrap_or(Value::Null),
            "status": if incomplete { "incomplete" } else { "completed" },
            "refusal": if self.refused || self.finish.as_ref() == Some(&Value::String("content_filter".into())) {
                json!({"type": "refusal"})
            } else {
                Value::Null
            },
            "incomplete_details": if incomplete { json!({"reason": "length"}) } else { Value::Null },
        })
    }
}

/// The buffered form: every event goes through [`ChatStreamState`], which is also what the streaming callback feeds.
///
/// Public because the parity bench drives it directly (`tools/parity_modelcalls.py`): upstream's `Chat.read_stream`
/// is the pure function a streamed reply is assembled with, and comparing the two needs the same entry point here
/// instead of a test-only copy. It is the same assembler the non-streaming `Chat` path returns through.
pub fn chat_assemble_stream(
    body: &str,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
) -> Result<Value, ModelError> {
    chat_assemble_stream_used(body, observer, &HashSet::new())
}

/// [`chat_assemble_stream`] with the transcript's tool-call ids known, so fallback ids never collide.
pub(super) fn chat_assemble_stream_used(
    body: &str,
    observer: Option<&(dyn Fn(&str, Value) + Send + Sync)>,
    used_ids: &HashSet<String>,
) -> Result<Value, ModelError> {
    let mut state = ChatStreamState::new(used_ids.clone());
    for event in sse::iter_sse(body) {
        if state.feed(&event, observer)? {
            break;
        }
    }
    state.finish(observer)?;
    Ok(state.into_value())
}
