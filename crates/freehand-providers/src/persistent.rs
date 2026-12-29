//! Persistent reasoning: which config may ask for it, and where its deadline item sits in a transcript.
//!
//! Ported from `agent.supports_persistent` / `agent.latest_deadline` and the two sentences the agent loop returns
//! when the mode is refused (`agent.PERSISTENT_UNAVAILABLE`, `agent.DEADLINE_EXPIRED`). They live next to the request
//! builder because the answer depends on this crate's own facts: the Responses address, the models that have the
//! hosted clock ([`crate::responses::PERSISTENT_MODELS`]), and whether the ChatGPT sign-in would sign the call.
//!
//! The `Agent` class keeps its own half (refusing the turn, keeping the deadline across a compaction, treating
//! `reasoning_deadline_exceeded` as the end of the mode); a caller in `freehand-agent` asks [`supports_persistent`]
//! before the first send and [`latest_deadline`] when it needs the cutoff that is already in the transcript.

use freehand_core::keys as k;

use std::path::Path;

use serde_json::Value;

use crate::chat::py_truthy;
use crate::provider::Provider;
use crate::responses::PERSISTENT_EFFORT;

/// `agent.PERSISTENT_UNAVAILABLE`: what a session is told when `persistent` cannot be honoured.
pub const PERSISTENT_UNAVAILABLE: &str = "Persistent requires a supported model and an OpenAI Responses API key.";

/// `agent.DEADLINE_EXPIRED`: what a session is told when the service ended the mode, or its cutoff passed.
pub const DEADLINE_EXPIRED: &str = "The Persistent reasoning deadline expired.";

/// Whether `cfg` may run `reasoning_effort: "persistent"` (`agent.supports_persistent`).
///
/// The model name alone does not establish hosted clock support on a gateway or on a ChatGPT plan: the call must go
/// to OpenAI's own Responses address, with a model that has the clock, no gateway in between, an API-key-shaped
/// `auth`, and no ChatGPT sign-in that would sign it instead.
///
/// `auth_json` is the `auth.json` the sign-in check reads (`agent.plan_signs` → `auth.Store().has_login()`); `None`
/// is a caller with no home directory, where there is no sign-in to find.
pub fn supports_persistent(cfg: &Value, auth_json: Option<&Path>) -> bool {
    let api = Provider::Responses;
    let name = cfg
        .get("provider")
        .filter(|value| py_truthy(value))
        .and_then(Value::as_str)
        .unwrap_or_else(|| api.name());
    if name != api.name() {
        return false;
    }
    if !cfg
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|model| crate::responses::PERSISTENT_MODELS.contains(&model))
    {
        return false;
    }
    if cfg.get(k::GATEWAY).is_some_and(py_truthy) {
        return false;
    }
    let base = cfg
        .get("api_base")
        .filter(|value| py_truthy(value))
        .map(text_value)
        .unwrap_or_else(|| api.api_base().to_string());
    if base.trim_end_matches('/') != api.api_base() {
        return false;
    }
    let mode = cfg
        .get("auth")
        .filter(|value| py_truthy(value))
        .and_then(Value::as_str)
        .unwrap_or("auto");
    if !matches!(mode, "auto" | "api_key") {
        return false;
    }
    !plan_signs(cfg, auth_json)
}

/// `agent.plan_signs`: whether the ChatGPT sign-in would sign this config's calls.
///
/// Duplicated from `freehand-agent::send_client`'s private copy on purpose: asking "would the sign-in be used" is the
/// only question [`supports_persistent`] needs from it, and the two must agree.
fn plan_signs(cfg: &Value, auth_json: Option<&Path>) -> bool {
    let api = Provider::Responses;
    let name = cfg
        .get("provider")
        .filter(|value| py_truthy(value))
        .and_then(Value::as_str)
        .unwrap_or_else(|| api.name());
    if name != api.name() {
        return false;
    }
    let mode = cfg
        .get("auth")
        .filter(|value| py_truthy(value))
        .and_then(Value::as_str)
        .unwrap_or("auto");
    if mode != "auto" {
        return mode == "chatgpt";
    }
    let base = cfg
        .get("api_base")
        .filter(|value| py_truthy(value))
        .map(text_value)
        .unwrap_or_else(|| api.api_base().to_string());
    if base.trim_end_matches('/') != api.api_base() {
        return false;
    }
    if let Some(env) = cfg.get(k::API_KEY_ENV).filter(|value| py_truthy(value)) {
        let env = text_value(env);
        if env != api.api_key_env() && api_key(&env, auth_json).is_some() {
            return false;
        }
    }
    auth_json.map(crate::chatgpt::has_login).unwrap_or(false)
}

/// `providers.api_key(env_name)`: the key named *env_name*, from the environment else `auth.json`'s `api_keys`.
fn api_key(env_name: &str, auth_json: Option<&Path>) -> Option<String> {
    if let Some(value) = std::env::var(env_name).ok().filter(|value| !value.is_empty()) {
        return Some(value);
    }
    let auth_json = auth_json?;
    let data = crate::chatgpt::read_document(auth_json).ok()?;
    data.get("api_keys")?
        .get(env_name)
        .filter(|value| py_truthy(value))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// `agent.latest_deadline`: the last `reasoning_deadline` item of a transcript that carries one.
///
/// The cutoff is the newest one recorded: a compaction replays the original, and only the last one the service issued
/// is still the mode's.
pub fn latest_deadline(items: &[Value]) -> Option<&Value> {
    items.iter().rev().find(|item| {
        item.get("type").and_then(Value::as_str) == Some("reasoning_deadline")
            && item.get("deadline").is_some_and(py_truthy)
    })
}

/// `str(value)` for the `api_base` / `api_key_env` comparisons: a non-string base is not the provider's own.
fn text_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// Whether `cfg` selects the mode at all (`cfg.get(k::REASONING_EFFORT) == "persistent"`).
pub fn is_persistent(cfg: &Value) -> bool {
    cfg.get(k::REASONING_EFFORT).and_then(Value::as_str) == Some(PERSISTENT_EFFORT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SUPPORTED: &str = "gpt-6.3-astra";

    fn config(value: Value) -> Value {
        let mut base = json!({
            "provider": "openai-responses",
            "model": SUPPORTED,
            "api_base": "https://api.openai.com/v1",
            "reasoning_effort": "persistent",
        });
        for (key, entry) in value.as_object().expect("an object") {
            match entry {
                Value::Null => {
                    base.as_object_mut().unwrap().remove(key);
                }
                other => {
                    base.as_object_mut().unwrap().insert(key.clone(), other.clone());
                }
            }
        }
        base
    }

    /// The one config the mode is for: OpenAI's own Responses address, a model with the hosted clock, an API key.
    #[test]
    fn a_supported_model_at_openais_own_address_may_run_persistent() {
        assert!(supports_persistent(&config(json!({})), None));
        assert!(is_persistent(&config(json!({}))));
        // A trailing slash on `api_base` is the same address (`rstrip("/")` on the config side only).
        assert!(supports_persistent(
            &config(json!({"api_base": "https://api.openai.com/v1/"})),
            None
        ));
        // `auth` "api_key" is the explicit form of the same thing.
        assert!(supports_persistent(&config(json!({"auth": "api_key"})), None));
    }

    /// Every way the mode is refused: another model, another provider, a gateway, another address, a ChatGPT sign-in.
    #[test]
    fn every_other_shape_is_refused() {
        // Another model, even a supported-looking one.
        assert!(!supports_persistent(&config(json!({"model": "gpt-6.1-sol"})), None));
        assert!(!supports_persistent(&config(json!({"model": null})), None));
        // Another provider.
        assert!(!supports_persistent(&config(json!({"provider": "openai-chat"})), None));
        assert!(!supports_persistent(&config(json!({"provider": "anthropic"})), None));
        // Another address — a gateway or a local server.
        assert!(!supports_persistent(
            &config(json!({"api_base": "https://gateway.example.com/v1"})),
            None
        ));
        // A gateway object, even with the right address.
        assert!(!supports_persistent(
            &config(json!({"gateway": {"api_base": "https://api.openai.com/v1"}})),
            None
        ));
        // `auth: "chatgpt"` (and any other mode) means the plan signs it.
        assert!(!supports_persistent(&config(json!({"auth": "chatgpt"})), None));
        assert!(!supports_persistent(&config(json!({"auth": "none"})), None));
    }

    /// A ChatGPT sign-in at OpenAI's own address takes the call away from the API key, so the mode is refused — and
    /// a named key of the person's own stops the sign-in, which makes the mode available again.
    #[test]
    fn a_chatgpt_sign_in_refuses_the_mode_until_a_named_key_is_set() {
        let dir = std::env::temp_dir().join(format!("freehand-persistent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let auth = dir.join("auth.json");
        let document = json!({
            "active": "sub",
            "accounts": {"sub": {"refresh_token": "r", "plan_usage": true}},
            "api_keys": {"MY_GATEWAY_KEY": "sk-test"},
        });
        std::fs::write(&auth, serde_json::to_string(&document).unwrap()).unwrap();
        assert!(crate::chatgpt::has_login(&auth), "the fixture is a sign-in");
        assert!(!supports_persistent(&config(json!({})), Some(&auth)));

        // An explicit key variable with a key in `auth.json` means the sign-in does not sign the call.
        assert!(supports_persistent(
            &config(json!({"api_key_env": "MY_GATEWAY_KEY"})),
            Some(&auth)
        ));
        // A variable that is set but has no key leaves the sign-in in charge.
        assert!(!supports_persistent(
            &config(json!({"api_key_env": "FREEHAND_TEST_ABSENT_KEY"})),
            Some(&auth)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `latest_deadline`: the last deadline item that carries one, `None` when the transcript has none, and an item
    /// whose `deadline` is empty or absent does not count.
    #[test]
    fn latest_deadline_is_the_last_one_that_carries_a_deadline() {
        let items = vec![
            json!({"type": "reasoning_deadline", "deadline": "2027-01-01T00:00:00Z"}),
            json!({"type": "message", "role": "user", "content": []}),
            json!({"type": "reasoning_deadline", "deadline": "2027-01-02T00:00:00Z"}),
            json!({"type": "reasoning_deadline", "deadline": ""}),
            json!({"type": "reasoning_deadline"}),
        ];
        let found = latest_deadline(&items).expect("there is a deadline");
        assert_eq!(found["deadline"], "2027-01-02T00:00:00Z");
        assert!(latest_deadline(&items[..2]).is_some());
        assert!(
            latest_deadline(&items[3..]).is_none(),
            "an empty deadline is no deadline"
        );
        assert!(latest_deadline(&[]).is_none());
    }
}
