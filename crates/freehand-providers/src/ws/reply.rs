//! The finished data of one WebSocket reply: its items, its token counts and the final response's terminal fields.
//!
//! `providers.read_stream` hands the caller the whole final response object; the HTTPS path keeps `status`,
//! `incomplete_details`, `refusal`, `stop_reason` and `model` from it (`send.rs`). The socket path reads the same
//! object off its terminal `response.completed`/`response.incomplete` frame, so these fields must travel with the
//! reply too: dropping them turned an `incomplete` response into a `completed` one and skipped the turn's
//! context-exhaustion handling.

use serde_json::Value;

/// One completed model reply: the items the response produced, the tokens it spent, and the final response's
/// terminal fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub items: Vec<String>,
    pub usage: Usage,
    /// `response.status` of the final response: `completed` unless the service said otherwise (for example
    /// `incomplete`).
    pub status: String,
    /// `response.incomplete_details`, e.g. `{"reason": "max_output_tokens"}` or
    /// `{"reason": "model_context_window_exceeded"}`.
    pub incomplete_details: Option<Value>,
    /// `response.refusal`, when the service refused the turn.
    pub refusal: Option<Value>,
    /// `response.stop_reason`, when the service carries one on this provider.
    pub stop_reason: Option<Value>,
    /// `response.model`: the model id the service reports for the final response.
    pub model: Option<Value>,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            usage: Usage::default(),
            status: "completed".to_string(),
            incomplete_details: None,
            refusal: None,
            stop_reason: None,
            model: None,
        }
    }
}

/// The token counts a reply reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// The reply's items, usage and terminal fields, from the last response of the chain (`providers.Chat.usage`).
pub(super) fn reply_from(last: Option<&Value>, items: &crate::responses_stream::ResponseItems) -> Reply {
    let ordered: Vec<Value> = match last
        .and_then(|response| response.get("output"))
        .and_then(Value::as_array)
    {
        Some(output) => output.clone(),
        None => items.ordered(),
    };
    let usage = last.and_then(|response| response.get("usage"));
    let field = |key: &str| {
        last.and_then(|response| response.get(key))
            .filter(|value| !value.is_null())
            .cloned()
    };
    let status = last
        .and_then(|response| response.get("status"))
        .and_then(Value::as_str)
        .filter(|status| !status.is_empty())
        .unwrap_or("completed")
        .to_string();
    Reply {
        items: ordered.iter().map(crate::jsonpy::dumps_ascii).collect(),
        usage: Usage {
            input_tokens: token_count(usage.and_then(|usage| usage.get("input_tokens"))),
            output_tokens: token_count(usage.and_then(|usage| usage.get("output_tokens"))),
        },
        status,
        incomplete_details: field("incomplete_details"),
        refusal: field("refusal"),
        stop_reason: field("stop_reason"),
        model: field("model"),
    }
}

pub(super) fn token_count(value: Option<&Value>) -> u64 {
    // `int(u.get("input_tokens") or 0)` upstream: `1.0`, `1e3` and `" 12 "` count as 1, 1000 and 12. Reading the
    // number with `as_u64` here used to turn the float spellings into zero (the pitfall the core matrix pins).
    value.and_then(freehand_core::jsonnum::to_u64).unwrap_or(0)
}
