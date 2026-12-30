//! The OpenAI Responses API: request body, stream assembly.
//!
//! Ported from `providers.Responses`. The request body is built here as JSON values rather
//! than typed structs, because the transcript already is JSON and unknown fields must survive.

use freehand_core::py::py_int;
use freehand_core::py::py_str;
use freehand_core::py::truthy as py_truthy;
use serde_json::{Map, Value};

/// Item types whose `id` is dropped before sending: with `store=false` nothing refers to
/// them, and an upstream that pools connections rejects an ID minted on another connection
/// (`providers.Responses.digest`).
const UNSENT_ID: [&str; 3] = ["message", "reasoning", "function_call"];

/// The models the Persistent reasoning mode runs on (`providers.Responses.PERSISTENT_MODELS`, 0.2.0).
pub const PERSISTENT_MODELS: [&str; 1] = ["gpt-6.3-astra"];

/// The hosted-clock items of a Persistent session (`providers.Responses.TIMING`, 0.2.0).
///
/// They belong to the live clock a persistent call runs on: an ordinary request must not carry them, or the service
/// reads a replay of another session's timing. Under `reasoning_effort: "persistent"` they stay.
pub const TIMING: [&str; 4] = [
    "reasoning_deadline",
    "current_time_reminder",
    "clock_call",
    "clock_call_output",
];

/// `reasoning_effort: "persistent"` (`providers.Responses.body`, 0.2.0): the one effort value that is not a level.
pub const PERSISTENT_EFFORT: &str = "persistent";

/// The request body for one call.
///
/// * `items` is the transcript as the runtime holds it (already in Responses format).
/// * `cfg` is the session's `config.json` as a JSON object: `model`, `api_base`, `reasoning_effort`, `stream`,
///   `service_tier`, `prompt_cache_key`, `max_output_tokens`, `parallel_tool_calls`, `request_extra`, `session_id`,
///   `prompt` (the instructions), `accounts`, and `plan` (true for the ChatGPT sign-in route, which replaces
///   `kind == "chatgpt"`).
///
/// Field order matters for byte-level comparison with the Python runtime, so this must be assembled in the same
/// order upstream inserts the keys (`providers.Responses.UNSENT_ID`).
pub fn request_body(items: &[Value], cfg: &Value, tools: &[Value]) -> Value {
    let plan = cfg_get(cfg, "plan").map(py_truthy).unwrap_or(false);
    let effort = cfg_get(cfg, "reasoning_effort")
        .filter(|v| py_truthy(v))
        .cloned()
        .unwrap_or_else(|| Value::String("medium".into()));
    // `persistent = effort == "persistent"` (`providers.Responses.body`, 0.2.0): a mode, not a level.
    let persistent = effort.as_str() == Some(PERSISTENT_EFFORT);

    // `model, instructions, input, tools, parallel_tool_calls, reasoning, store, include, stream`
    let mut body = Map::new();
    body.insert(
        "model".into(),
        deployment(cfg_get(cfg, "model"), cfg_get(cfg, "accounts")),
    );
    body.insert(
        "instructions".into(),
        cfg_get(cfg, "prompt").cloned().unwrap_or(Value::Null),
    );
    body.insert("input".into(), Value::Array(sendable_input(items, persistent)));
    body.insert("tools".into(), Value::Array(tools.to_vec()));
    body.insert(
        "parallel_tool_calls".into(),
        Value::Bool(cfg_get(cfg, "parallel_tool_calls").map(py_truthy).unwrap_or(true)),
    );
    let mut reasoning = Map::new();
    reasoning.insert("effort".into(), effort);
    body.insert("reasoning".into(), Value::Object(reasoning));
    body.insert("store".into(), Value::Bool(false));
    body.insert(
        "include".into(),
        Value::Array(vec![Value::String("reasoning.encrypted_content".into())]),
    );
    body.insert(
        "stream".into(),
        Value::Bool(cfg_get(cfg, "stream").map(py_truthy).unwrap_or(true) || plan),
    );

    // 0.2.1 (`providers.Responses.body`): Astra renders top-level instructions after the last cacheable
    // message. Keep the prefix off the transcript: the prompt becomes a leading developer note and
    // `instructions` goes out empty.
    let default_api_base = crate::provider::Provider::Responses.api_base();
    let api_base_is_default = match cfg_get(cfg, "api_base") {
        None => true,
        Some(Value::String(value)) => value.trim_end_matches('/') == default_api_base,
        Some(_) => false,
    };
    if body.get("model").and_then(Value::as_str) == Some("gpt-6.3-astra")
        && cfg_get(cfg, "prompt").map(py_truthy).unwrap_or(false)
        && !cfg_get(cfg, "gateway").map(py_truthy).unwrap_or(false)
        && api_base_is_default
        && !persistent
        && !cfg_get(cfg, "compacting").map(py_truthy).unwrap_or(false)
    {
        if let (Some(prompt), Some(Value::Array(input))) = (cfg_get(cfg, "prompt").cloned(), body.get_mut("input")) {
            input.insert(
                0,
                serde_json::json!({
                    "type": "message",
                    "role": "developer",
                    "content": [{"type": "input_text", "text": prompt}],
                }),
            );
        }
        body.insert("instructions".into(), Value::String(String::new()));
    }

    if persistent {
        // A separate summary request must not start its own clock. The task replays its original cutoff.
        // `cfg["compacting"]` is the port's `getattr(agent, "_compacting", False)`: the compaction request is built
        // through this same function, one call up.
        if cfg_get(cfg, "compacting").map(py_truthy).unwrap_or(false) {
            body.shift_remove("reasoning");
        } else {
            // A persistent call carries the experimental reasoning block and the hosted clock tool *instead of* a
            // plain effort level.
            body.insert(
                "reasoning".into(),
                serde_json::json!({"experimental": {"persistent": {"deadline": "24h"}}}),
            );
            let mut extended = tools.to_vec();
            extended.push(serde_json::json!({"type": "clock"}));
            body.insert("tools".into(), Value::Array(extended));
        }
    }

    // Conditional keys keep their upstream order: service_tier, reasoning.summary, prompt_cache_key,
    // max_output_tokens (`providers.Responses.sendable`).
    if let Some(tier) = cfg_get(cfg, "service_tier").filter(|v| !v.is_null()) {
        // `if cfg.get("service_tier") is not None` (`providers.Responses.sendable`): only an absent/null key means "do not
        // send it", a value goes through verbatim (e.g. `"priority"`).
        body.insert("service_tier".into(), tier.clone());
    }
    // `and "reasoning" in body` (0.2.0): a compaction request popped the block, so there is nothing to summarise.
    if let Some(summary) = cfg_get(cfg, "reasoning_summary").filter(|v| py_truthy(v)) {
        if let Some(Value::Object(reasoning)) = body.get_mut("reasoning") {
            reasoning.insert("summary".into(), summary.clone());
        }
    }
    if cfg_get(cfg, "prompt_cache_key").map(py_truthy).unwrap_or(true) {
        // The raw session_id, not the normalized UUID the header carries (`providers.Responses.strip_images`, providers.Responses.sendable).
        body.insert(
            "prompt_cache_key".into(),
            cfg_get(cfg, "session_id").cloned().unwrap_or(Value::Null),
        );
    }
    if !plan {
        if let Some(tokens) = cfg_get(cfg, "max_output_tokens")
            .filter(|v| py_truthy(v))
            .and_then(py_int)
        {
            body.insert("max_output_tokens".into(), Value::from(tokens));
        }
    }

    Value::Object(body)
}

/// What of the transcript can go out: a reasoning item verifies only by its encrypted content, so one without it
/// (cut off, or written by hand) would fail every later request; it stays in the transcript (`providers.Anthropic.materialize_images.content`).
///
/// 0.2.0 (`providers.Responses.body`): the hosted-clock items ([`TIMING`]) go out only under `persistent`; on any
/// other effort they are another session's timing and are left behind.
fn sendable_input(items: &[Value], persistent: bool) -> Vec<Value> {
    items
        .iter()
        .filter(|it| {
            !(is_object(it)
                && it.get("type").and_then(Value::as_str) == Some("reasoning")
                && !py_truthy(it.get("encrypted_content").unwrap_or(&Value::Null)))
        })
        .filter(|it| {
            persistent
                || !it
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| TIMING.contains(&kind))
        })
        .map(strip_id)
        .collect()
}

/// Output items go back without their IDs (`providers.Responses.strip_images`). Rebuilding the map keeps the other keys' order;
/// `swap_remove` would not.
fn strip_id(item: &Value) -> Value {
    let Some(map) = item.as_object() else {
        return item.clone();
    };
    let typed = map
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| UNSENT_ID.contains(&t));
    if !typed || !map.contains_key("id") {
        return item.clone();
    }
    let mut rebuilt = map.clone();
    rebuilt.shift_remove("id");
    Value::Object(rebuilt)
}

/// `deployment()` (`providers.deployment`): a gateway prefix with an account becomes
/// `<prefix without its dash>/<model>@<account>`; everything else goes as it is.
fn deployment(model: Option<&Value>, accounts: Option<&Value>) -> Value {
    let name = py_str(model.unwrap_or(&Value::Null));
    if let Some(accounts) = accounts.and_then(Value::as_object) {
        for (prefix, account) in accounts {
            if !py_truthy(&Value::String(prefix.clone())) || !py_truthy(account) {
                continue;
            }
            if name.starts_with(prefix.as_str()) && name.len() > prefix.len() {
                let stripped = prefix.trim_end_matches('-');
                return Value::String(format!("{stripped}/{}@{}", &name[prefix.len()..], py_str(account)));
            }
        }
    }
    Value::String(name)
}

fn is_object(v: &Value) -> bool {
    v.is_object()
}

/// `cfg.get(key)` for a cfg that may not be an object.
fn cfg_get<'a>(cfg: &'a Value, key: &str) -> Option<&'a Value> {
    cfg.as_object()?.get(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_body_keeps_the_upstream_key_order() {
        let cfg = json!({"model": "m", "prompt": "p", "session_id": "s"});
        let body = request_body(&[], &cfg, &[]);
        let keys: Vec<_> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "model",
                "instructions",
                "input",
                "tools",
                "parallel_tool_calls",
                "reasoning",
                "store",
                "include",
                "stream",
                "prompt_cache_key"
            ]
        );
    }

    #[test]
    fn service_tier_lands_between_stream_and_prompt_cache_key() {
        // `providers.Responses.sendable`: inserted right after `stream`, before `reasoning.summary`/`prompt_cache_key`.
        let cfg = json!({
            "model": "m",
            "prompt": "p",
            "session_id": "s",
            "service_tier": "priority",
            "reasoning_summary": "auto"
        });
        let body = request_body(&[], &cfg, &[]);
        let keys: Vec<_> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "model",
                "instructions",
                "input",
                "tools",
                "parallel_tool_calls",
                "reasoning",
                "store",
                "include",
                "stream",
                "service_tier",
                "prompt_cache_key"
            ]
        );
        assert_eq!(body["service_tier"], "priority");

        // A null service_tier is "not set": the key is absent, as upstream's `is not None` decides.
        let null = json!({"model": "m", "prompt": "p", "session_id": "s", "service_tier": null});
        let body = request_body(&[], &null, &[]);
        assert!(body.get("service_tier").is_none());
    }

    #[test]
    fn reasoning_without_encryption_is_not_sent() {
        let cfg = json!({"model": "m", "prompt": "p", "session_id": "s"});
        let items = vec![
            json!({"type": "reasoning", "id": "r1", "summary": []}),
            json!({"type": "message", "role": "user", "id": "m1", "content": []}),
        ];
        let body = request_body(&items, &cfg, &[]);
        assert_eq!(body["input"].as_array().unwrap().len(), 1);
        assert_eq!(body["input"][0]["role"], "user");
        assert!(body["input"][0].get("id").is_none());
    }

    #[test]
    fn a_prefix_with_an_account_renames_the_model() {
        let cfg = json!({"model": "gw-gpt", "accounts": {"gw-": "team"}, "prompt": "p", "session_id": "s"});
        assert_eq!(request_body(&[], &cfg, &[])["model"], "gw/gpt@team");
    }

    /// 0.2.0 (`providers.Responses.body`): `reasoning_effort: "persistent"` sends the experimental reasoning block
    /// with the 24h deadline and the hosted `clock` tool, instead of a plain effort level.
    #[test]
    fn persistent_effort_sends_its_own_reasoning_block_and_the_clock_tool() {
        let cfg = json!({
            "model": "gpt-6.3-astra",
            "prompt": "p",
            "session_id": "s",
            "reasoning_effort": "persistent",
            "reasoning_summary": "auto",
        });
        let tools = vec![json!({"type": "function", "name": "bash"})];
        let body = request_body(&[], &cfg, &tools);
        assert_eq!(
            body["reasoning"],
            json!({"experimental": {"persistent": {"deadline": "24h"}}, "summary": "auto"})
        );
        // The clock tool is appended after the caller's own; the caller's list is not mutated.
        assert_eq!(
            body["tools"],
            json!([{"type": "function", "name": "bash"}, {"type": "clock"}])
        );
        assert_eq!(tools.len(), 1);
        // The key keeps its place in the upstream order (`reasoning` between `parallel_tool_calls` and `store`).
        let keys: Vec<_> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "model",
                "instructions",
                "input",
                "tools",
                "parallel_tool_calls",
                "reasoning",
                "store",
                "include",
                "stream",
                "prompt_cache_key"
            ]
        );
    }

    /// The summary request of a compaction must not start a second clock: upstream pops `reasoning` entirely, and the
    /// `reasoning_summary` that follows only applies when the key is still there.
    #[test]
    fn a_compacting_request_drops_the_reasoning_block_and_its_summary() {
        let cfg = json!({
            "model": "gpt-6.3-astra",
            "prompt": "p",
            "session_id": "s",
            "reasoning_effort": "persistent",
            "reasoning_summary": "auto",
            "compacting": true,
        });
        let tools = vec![json!({"type": "function", "name": "bash"})];
        let body = request_body(&[], &cfg, &tools);
        assert!(body.get("reasoning").is_none(), "{body}");
        // No clock tool either: the summary request is not a persistent call.
        assert_eq!(body["tools"], json!([{"type": "function", "name": "bash"}]));
    }

    /// The clock items of a persistent session stay in the request only under `persistent`; on any other effort
    /// they are timing from another call and are dropped, while ordinary items go out as usual.
    #[test]
    fn timing_items_are_sent_only_under_persistent() {
        let items = vec![
            json!({"type": "reasoning_deadline", "deadline": "2027-01-01T00:00:00Z"}),
            json!({"type": "clock_call", "id": "c1"}),
            json!({"type": "clock_call_output", "call_id": "c1", "output": "now"}),
            json!({"type": "current_time_reminder", "text": "now"}),
            json!({"type": "message", "role": "user", "id": "m1", "content": []}),
        ];
        let high = json!({"model": "m", "prompt": "p", "session_id": "s", "reasoning_effort": "high"});
        let sent = request_body(&items, &high, &[]);
        assert_eq!(sent["input"].as_array().unwrap().len(), 1);
        assert_eq!(sent["input"][0]["role"], "user");

        let persistent = json!({"model": "m", "prompt": "p", "session_id": "s", "reasoning_effort": "persistent"});
        let kept = request_body(&items, &persistent, &[]);
        assert_eq!(kept["input"].as_array().unwrap().len(), 5);
        assert_eq!(kept["input"][0]["type"], "reasoning_deadline");
        assert_eq!(kept["input"][3]["type"], "current_time_reminder");
    }

    #[test]
    fn astra_moves_the_prompt_into_the_cacheable_prefix_and_keeps_the_question_schema() {
        let cfg = json!({
            "model": "gpt-6.3-astra",
            "prompt": "system prompt",
            "session_id": "s",
            "api_base": "https://api.openai.com/v1/",
        });
        let tool = json!({
            "type": "function",
            "name": "request_user_input",
            "strict": false,
            "parameters": {
                "type": "object",
                "properties": {"request_id": {"type": "string"}},
                "additionalProperties": false,
            },
        });
        let items = vec![json!({"type": "message", "role": "user", "content": []})];
        let body = request_body(&items, &cfg, std::slice::from_ref(&tool));

        assert_eq!(body["instructions"], "");
        assert_eq!(
            body["input"][0],
            json!({
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": "system prompt"}],
            })
        );
        assert_eq!(body["input"].as_array().unwrap().len(), 2);
        assert_eq!(items.len(), 1, "the transcript itself is not mutated");
        assert_eq!(
            body["tools"][0], tool,
            "the Responses function schema travels untouched"
        );
        assert!(body.get("previous_response_id").is_none());
    }

    #[test]
    fn astra_keeps_top_level_instructions_outside_the_one_eligible_shape() {
        let base = json!({
            "model": "gpt-6.3-astra",
            "prompt": "p",
            "session_id": "s",
        });
        let mut cases = Vec::new();
        for (key, value) in [
            ("model", json!("other")),
            ("gateway", json!(true)),
            ("api_base", json!("https://gateway.example/v1")),
            ("reasoning_effort", json!("persistent")),
            ("compacting", json!(true)),
            ("prompt", json!("")),
        ] {
            let mut cfg = base.clone();
            cfg[key] = value;
            cases.push(cfg);
        }
        for cfg in cases {
            let body = request_body(&[json!({"type": "message", "role": "user", "content": []})], &cfg, &[]);
            assert_eq!(body["instructions"], cfg["prompt"], "config {cfg}");
            assert_eq!(body["input"].as_array().unwrap().len(), 1, "config {cfg}");
        }
    }
}
