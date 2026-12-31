//! Provider switching and connection profiles (`session.set_default_provider`, `connections`).

use super::helpers::{fill_random, load_settings};
use super::*;

/// `session.set_default_provider` → `connections.switch_provider` (`session.set_default_provider`, `connections.switch_provider`):
/// write the provider with its preset keys as the active connection profile, reusing the profile with the same
/// identity, and report the removed provider settings for the CLI notice.
pub(super) fn set_default_provider(
    root: &Path,
    name: &str,
    extra: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    // `config.lock` is the settings lock, ordered before every `Custom` carrier; only the wait budget is spelled
    // out here, the ten-second open budget is the shared default (`LockTimeouts`).
    let _guard = lock::acquire_ordered(
        lock::LockKind::Config,
        &paths::config_lock_under(root),
        lock::LockTimeouts {
            wait: Duration::from_millis(LOCK_TIMEOUT_MS),
            ..lock::DEFAULT_TIMEOUTS
        },
    )
    .map_err(|error| format!("could not lock the settings ({error})"))?;
    let mut data = match load_settings(root) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    materialize(&mut data);
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(name.to_string()));
    for (key, value) in extra {
        config.insert(key.clone(), Value::String(value.clone()));
    }
    let flat = flat_config(&data);
    let changed = identity(&config) != identity(&flat);
    let dropped: Vec<String> = if changed {
        PROVIDER_SETTINGS
            .iter()
            .filter(|key| data.contains_key(**key) && !config.contains_key(**key))
            .map(|key| (*key).to_string())
            .collect()
    } else {
        Vec::new()
    };
    let wanted = identity(&config);
    let found = data.get("connections").and_then(Value::as_object).and_then(|profiles| {
        profiles.iter().find_map(|(cid, profile)| {
            let config = profile.get("config")?.as_object()?;
            (identity(config) == wanted).then(|| cid.clone())
        })
    });
    match found {
        Some(cid) => activate(&mut data, &cid),
        None => {
            let cid = random_connection_id();
            let label = label(&config);
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                profiles.insert(cid.clone(), serde_json::json!({"name": label, "config": config}));
            }
            activate(&mut data, &cid);
        }
    }
    write_settings(root, &Value::Object(data))?;
    Ok(dropped)
}

/// `session.CONNECTION_SETTINGS`.
const CONNECTION_SETTINGS: &[&str] = &[
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
];

/// `session.PROVIDER_SETTINGS`: what a provider switch drops when it changes the connection.
const PROVIDER_SETTINGS: &[&str] = &[
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
];

/// `connections.config_of`: the flat settings that describe the active connection.
fn flat_config(data: &Map<String, Value>) -> Map<String, Value> {
    let mut config = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = data.get(*key) {
            config.insert((*key).to_string(), value.clone());
        }
    }
    config
}

/// `providers.get(name).api_base` / `.api_key_env` (`providers.Copilot`, providers.Anthropic.params): the four providers this
/// build knows answer, Copilot included (its address is the class attribute, never a request URL). A provider this
/// build does not know falls back to empty strings, like upstream's `api_base`/`api_key_env` lookup on an exception.
fn provider_parts(name: &str) -> (String, String) {
    match Provider::parse(name) {
        Some(provider) => (provider.api_base().to_string(), provider.api_key_env().to_string()),
        None => (String::new(), String::new()),
    }
}

/// `connections.identity`.
fn identity(config: &Map<String, Value>) -> (String, String, String, String, Value) {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let (provider_base, provider_env) = provider_parts(&name);
    let base = config
        .get("api_base")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(provider_base.clone())
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    if mode == "auto" && (name != freehand_providers::RESPONSES || base != provider_base.trim_end_matches('/')) {
        mode = "api_key".to_string();
    }
    let env = config
        .get("api_key_env")
        .map(py_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(provider_env);
    (
        name,
        base,
        env,
        mode,
        config.get(k::GATEWAY).cloned().unwrap_or(Value::Null),
    )
}

/// `connections.label`: a saved connection's name.
fn label(config: &Map<String, Value>) -> String {
    if config.get(k::PROVIDER).and_then(Value::as_str) == Some(crate::copilot::PROVIDER) {
        return "GitHub Copilot".to_string();
    }
    if config.get(k::GATEWAY).is_some_and(py_truthy) {
        return "Gateway".to_string();
    }
    let (name, base, env, _, _) = identity(config);
    for (service, _, _) in KEY_SERVICES {
        if let Some(preset) = crate::service::preset(service) {
            if preset.provider == name {
                let preset_base = preset.api_base.unwrap_or("").trim_end_matches('/');
                if !preset_base.is_empty() && preset_base == base && preset.api_key_env == Some(env.as_str()) {
                    return preset.label.to_string();
                }
            }
        }
    }
    "Current connection".to_string()
}

/// `connections.materialize`: the profile structure exists after an explicit write only.
fn materialize(data: &mut Map<String, Value>) {
    if !data.get("connections").map(Value::is_object).unwrap_or(false) {
        data.insert("connections".into(), Value::Object(Map::new()));
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string);
    let known = active
        .as_deref()
        .map(|cid| {
            data.get("connections")
                .and_then(Value::as_object)
                .map(|profiles| profiles.contains_key(cid))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if !known {
        let taken = data
            .get("connections")
            .and_then(Value::as_object)
            .map(|profiles| profiles.contains_key("current"))
            .unwrap_or(false);
        let cid = if taken {
            random_connection_id()
        } else {
            "current".to_string()
        };
        let config = flat_config(data);
        let name = label(&config);
        if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
            profiles.insert(cid.clone(), serde_json::json!({"name": name, "config": config}));
        }
        data.insert("active_connection".into(), Value::String(cid));
    }
    sync_connection(data);
}

/// `connections.activate`: point at one profile and copy it over the flat settings.
fn activate(data: &mut Map<String, Value>, cid: &str) {
    sync_connection(data);
    let config = data
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(cid))
        .and_then(|profile| profile.get("config"))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    for key in CONNECTION_SETTINGS {
        data.remove(*key);
    }
    if let Value::Object(config) = config {
        for (key, value) in config {
            data.insert(key, value);
        }
    }
    data.entry("provider".to_string())
        .or_insert_with(|| Value::String(freehand_providers::RESPONSES.to_string()));
    data.insert("active_connection".into(), Value::String(cid.to_string()));
}

/// `session.sync_connection`: keep the active profile in step with the flat settings.
fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let mut config = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = data.get(*key) {
            config.insert((*key).to_string(), value.clone());
        }
    }
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        if let Some(profile) = profiles.get_mut(&cid).and_then(Value::as_object_mut) {
            profile.insert("config".into(), Value::Object(config));
        }
    }
}

/// `uuid.uuid4().hex[:12]`, the connection ID upstream generates.
fn random_connection_id() -> String {
    let mut bytes = [0u8; 6];
    if !fill_random(&mut bytes) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (nanos >> (index * 8)) as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `session.write_settings`: through a temporary file, so an interrupted write leaves the old
/// settings.
fn write_settings(root: &Path, data: &Value) -> Result<(), String> {
    let path = paths::settings_path_under(root);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let text = store::py_dumps_indent_ascii(data) + "\n";
    // Shared between CLIs and the server, so the temporary name must be unique (`freehand_core::fsutil`).
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
        .map_err(|error| format!("could not write {}: {error}", path.display()))
}
