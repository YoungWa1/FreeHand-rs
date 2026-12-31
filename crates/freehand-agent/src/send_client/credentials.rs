//! Credential lookup helpers shared by `send_client` and `plan_signs` (R7-12/R7-02 read-through).

use std::path::Path;

use serde_json::Value;

use super::*;

/// One key saved in `auth.json:api_keys[env]`, without the provider/key-env indirection.
pub(super) fn saved_key(env: &str, auth_json: Option<&Path>) -> Option<String> {
    let text = freehand_core::fsutil::read_text(auth_json?).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let raw = value
        .get("api_keys")?
        .get(env)?
        .as_str()
        .filter(|key| !key.is_empty())?;
    // R3: a DPAPI-sealed value is unsealed here; legacy plain values come back unchanged.
    freehand_core::secrets::reveal(raw)
}

/// `providers.api_key`: the environment first, then the key `auth.json` saved under that name.
pub(super) fn api_key(env: &str, auth_json: &Path) -> Option<String> {
    if let Some(value) = std::env::var(env).ok().filter(|value| !value.is_empty()) {
        return Some(value);
    }
    let saved = freehand_core::fsutil::read_text(auth_json).ok()?;
    let value: Value = serde_json::from_str(&saved).ok()?;
    let raw = value
        .get("api_keys")?
        .get(env)?
        .as_str()
        .filter(|key| !key.is_empty())?;
    freehand_core::secrets::reveal(raw)
}

// ---- credentials check (moved out of `send_client.rs` unchanged) ----

// ----------------------------------------------------------------------------------------------------------------------
// Credentials (`session.model_changes`)

/// `session.model_changes`: the exact sentence for a present Copilot runtime with no signed-in identity.
const NOT_SIGNED_IN_COPILOT: &str = "Not signed in with GitHub Copilot. Run `freehand login copilot`.";

/// Why a session with this config has nothing to sign its requests with, in the person's words.
///
/// `auth_json` is `~/.freehand/auth.json` (or the injected home's): this crate must not depend on
/// `freehand-session` just to name a path, and both callers already know where their home is.
///
/// `None` for any service but the two public ones: a gateway or a local server may need no key at all. The two
/// sign-ins are credentials too: a ChatGPT login when `auth` is `auto`/`chatgpt` on OpenAI's own address, and the
/// Google Cloud login when `auth == "google"` (`session.gateway`).
pub fn credentials_problem(cfg: &Map<String, Value>, auth_json: &Path) -> Option<String> {
    let name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let provider = Provider::get(Some(&name)).ok()?;
    // `session.credentials_problem`: Copilot's official-SDK sign-in is not an API key and not an endpoint, so its branch sits
    // before the auth-mode and base-address checks. `available()` false is the install sentence; a present runtime
    // that has never signed in is the exact `freehand login copilot` sentence.
    if provider == Provider::Copilot {
        if !freehand_core::copilot::available() {
            return Some(INSTALL.to_string());
        }
        let home = resolve_copilot_home(Some(auth_json));
        return if freehand_core::copilot::ready(&home) {
            None
        } else {
            Some(NOT_SIGNED_IN_COPILOT.to_string())
        };
    }
    let mode = cfg
        .get("auth")
        .and_then(Value::as_str)
        .filter(|mode| !mode.is_empty())
        .unwrap_or("auto")
        .to_string();
    // `session.credentials_problem`: the Google Cloud sign-in is the credential for the two Vertex services, checked before
    // the "no key needed" branch (a Vertex `openai-chat` service has no `api_key_env`, so the order matters).
    if mode == "google" {
        return freehand_providers::google::problem();
    }
    let cfg_value = Value::Object(cfg.clone());
    let env = freehand_providers::send::key_env(&cfg_value, provider).unwrap_or_default();
    if mode == "none" || name == freehand_providers::CHAT {
        return None;
    }
    let base = cfg
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|base| !base.is_empty())
        .unwrap_or(provider.api_base())
        .trim_end_matches('/')
        .to_string();
    if base != provider.api_base().trim_end_matches('/') {
        return None;
    }
    // `session.credentials_problem`: only OpenAI's own address gets the sign-in (`agent.plan_signs`), and a login is a
    // credential even when no API key exists.
    if provider == Provider::Responses
        && (mode == "auto" || mode == "chatgpt")
        && freehand_providers::chatgpt::has_login(auth_json)
    {
        return None;
    }
    if (mode == "auto" || mode == "api_key") && api_key(&env, auth_json).is_some() {
        return None;
    }
    if provider == Provider::Anthropic {
        return Some(format!(
            "No Anthropic API key. Save one with `freehand login anthropic`, or set {env}.\n\
             (Claude subscriptions cannot be used; Claude models need an API key.)"
        ));
    }
    if mode == "chatgpt" {
        return Some("Not signed in with ChatGPT. Run `freehand login`.".to_string());
    }
    Some(format!(
        "Not signed in. One of these sets Freehand up:\n\
         \x20 freehand login             sign in with ChatGPT (uses your Plus or Pro plan)\n\
         \x20 freehand login openai      save an OpenAI API key (or set {env})\n\
         \x20 freehand login anthropic   save an Anthropic API key and use Claude models"
    ))
}
