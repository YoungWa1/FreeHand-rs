//! `agent.supports_persistent` / `agent.plan_signs` for `session.model_efforts` (0.2.1), without the provider crate.
//!
//! `freehand-session` cannot depend on `freehand-providers` (the provider crate depends on this one). These are the
//! same rules as `providers.Responses.PERSISTENT_MODELS`, `agent.supports_persistent` and `agent.plan_signs`,
//! written against JSON so `model_efforts` matches the runtime's answer.
//!
//! Upstream `session.py` imports `supports_persistent` from `freehand.runtime.agent`; `agent.supports_persistent`
//! reads `auth.Store().has_login()` through `plan_signs`, which is `$FREEHAND_HOME/auth.json` unless a caller injects
//! another path.

use super::*;
use freehand_core::keys as k;
use std::path::Path;

const RESPONSES: &str = "openai-responses";
const API_BASE: &str = "https://api.openai.com/v1";
const API_KEY_ENV: &str = "OPENAI_API_KEY";
/// `providers.Responses.PERSISTENT_MODELS` (0.2.0/0.2.1).
const PERSISTENT_MODELS: [&str; 1] = ["gpt-6.3-astra"];

/// `agent.supports_persistent({**config, "model": name})` reading the machine's own `auth.json`.
pub(super) fn supports_persistent(config: &Map<String, Value>, model: &str) -> bool {
    supports_persistent_with(config, model, Some(&crate::paths::auth_json()))
}

/// [`supports_persistent`] with the sign-in document injected (`None`: no home, hence no sign-in).
pub(super) fn supports_persistent_with(config: &Map<String, Value>, model: &str, auth_json: Option<&Path>) -> bool {
    let provider = config
        .get(k::PROVIDER)
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_else(|| RESPONSES.to_string());
    if provider != RESPONSES || !PERSISTENT_MODELS.contains(&model) {
        return false;
    }
    if config.get(k::GATEWAY).is_some_and(truthy) {
        return false;
    }
    let base = config
        .get(k::API_BASE)
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_else(|| API_BASE.to_string());
    if base.trim_end_matches('/') != API_BASE {
        return false;
    }
    let auth = config
        .get(k::AUTH)
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_else(|| "auto".to_string());
    if auth != "auto" && auth != "api_key" {
        return false;
    }
    !plan_signs(config, auth_json)
}

/// `agent.plan_signs(cfg)`: whether the ChatGPT sign-in would sign this config's calls.
pub(super) fn plan_signs(config: &Map<String, Value>, auth_json: Option<&Path>) -> bool {
    let provider = config
        .get(k::PROVIDER)
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_else(|| RESPONSES.to_string());
    if provider != RESPONSES {
        return false;
    }
    let mode = config
        .get(k::AUTH)
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_else(|| "auto".to_string());
    if mode != "auto" {
        return mode == "chatgpt";
    }
    let base = config
        .get(k::API_BASE)
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_else(|| API_BASE.to_string());
    if base.trim_end_matches('/') != API_BASE {
        return false;
    }
    if let Some(env) = config.get(k::API_KEY_ENV).filter(|value| truthy(value)) {
        let env = py_str(env);
        if env != API_KEY_ENV && api_key(&env, auth_json).is_some() {
            return false;
        }
    }
    has_login(auth_json)
}

/// `providers.api_key(env_name)`: the key named *env_name*, from the environment else `auth.json`'s `api_keys`.
fn api_key(env_name: &str, auth_json: Option<&Path>) -> Option<String> {
    if let Ok(value) = std::env::var(env_name) {
        if !value.is_empty() {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    let data = read_auth(auth_json)?;
    let value = data
        .get("api_keys")
        .and_then(Value::as_object)
        .and_then(|keys| keys.get(env_name))
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `auth.Store.has_login`: the active account has a refresh token and the plan scope.
fn has_login(auth_json: Option<&Path>) -> bool {
    let Some(data) = read_auth(auth_json) else {
        return false;
    };
    data.get("active")
        .and_then(Value::as_str)
        .and_then(|subject| {
            data.get("accounts")
                .and_then(Value::as_object)
                .and_then(|accounts| accounts.get(subject))
        })
        .is_some_and(|account| {
            account.get("refresh_token").is_some_and(truthy) && account.get("plan_usage").is_some_and(truthy)
        })
}

fn read_auth(auth_json: Option<&Path>) -> Option<Value> {
    let text = freehand_core::fsutil::read_text(auth_json?).ok()?;
    serde_json::from_str::<Value>(&text).ok().filter(Value::is_object)
}
