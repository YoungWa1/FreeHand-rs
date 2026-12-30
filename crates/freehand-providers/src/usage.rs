//! Chat usage normalization and provider-response context-window classification.

use freehand_core::jsonnum;
use freehand_core::py::{py_int, truthy as py_truthy};
use serde_json::{json, Value};

/// `Chat.usage` (`providers.Chat.usage`): Chat's counters in the Responses shape, `cost_usd` when the service bills.
pub(crate) fn chat_usage(usage: &Value) -> Value {
    let details = usage
        .get("prompt_tokens_details")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let cached = details
        .get("cached_tokens")
        .filter(|value| py_truthy(value))
        .or_else(|| usage.get("prompt_cache_hit_tokens").filter(|value| py_truthy(value)))
        .and_then(py_int)
        .unwrap_or(0);
    let written = details.get("cache_write_tokens").and_then(py_int).unwrap_or(0);
    let reasoning = usage
        .get("completion_tokens_details")
        .and_then(Value::as_object)
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(py_int)
        .unwrap_or(0);
    let mut out = json!({
        "input_tokens": usage.get("prompt_tokens").and_then(py_int).unwrap_or(0),
        "input_tokens_details": {"cached_tokens": cached, "cache_write_tokens": written},
        "output_tokens": usage.get("completion_tokens").and_then(py_int).unwrap_or(0),
        "output_tokens_details": {"reasoning_tokens": reasoning},
    });
    if let Some(cost) = usage.get("cost").filter(|value| value.is_number()) {
        out["cost_usd"] = json!(jsonnum::as_f64(cost).unwrap_or(0.0));
    }
    if usage.get("is_byok") == Some(&Value::Bool(true)) {
        let upstream = usage
            .get("cost_details")
            .and_then(Value::as_object)
            .and_then(|details| details.get("upstream_inference_cost"))
            .and_then(jsonnum::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0);
        // The router fee alone is not the total on a bring-your-own-key call. Keep the key and null value when
        // upstream did not report a usable inference cost, as Python's `out["byok_cost_usd"] = None` does.
        out["byok_cost_usd"] = match upstream {
            Some(upstream) => json!(out.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0) + upstream),
            None => Value::Null,
        };
    }
    out
}

/// Whether a provider response stopped because the complete input no longer fits its context window.
///
/// This mirrors `providers.context_exhausted`: continuing output for `max_tokens` is safe, but a context-window
/// stop must not replay the request or run any tool calls that appeared in the partial output.
pub fn context_exhausted(response: &Value) -> bool {
    if response.get("status").and_then(Value::as_str) != Some("incomplete") {
        return false;
    }
    matches!(
        response
            .get("incomplete_details")
            .and_then(Value::as_object)
            .and_then(|details| details.get("reason"))
            .and_then(Value::as_str),
        Some("model_context_window_exceeded" | "context_window_exceeded" | "context_length_exceeded")
    )
}
