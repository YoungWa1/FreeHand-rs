//! Credential lookup helpers shared by `send_client` and `plan_signs` (R7-12/R7-02 read-through).

use std::path::Path;

use serde_json::Value;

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
