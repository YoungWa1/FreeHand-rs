//! Connection profiles and provider defaults behind `POST /api/login`, `POST /api/provider` and
//! `POST /api/logout` (`connections.py`: `switch_provider`, `materialize`, `activate`, `identity`, `label`).

use super::*;

/// `session.set_default_provider` → `connections.switch_provider` (`session.set_default_provider`, `connections.py:...`):
/// write the provider with its preset keys, as the active connection profile.
pub(super) fn set_default_provider(hub: &Hub, name: &str, extra: &Map<String, Value>) -> Result<(), RouteError> {
    let Some(path) = hub.settings_path.clone() else {
        return Ok(());
    };
    let mut config = Map::new();
    config.insert("provider".into(), json!(name));
    for (key, value) in extra {
        if !value.is_null() {
            config.insert(key.clone(), value.clone());
        }
    }
    control::edit_settings(&path, |data| {
        let previous = std::mem::take(data);
        *data = switch_provider(previous, &config);
    })
}

/// `connections.switch_provider`: reuse the profile with the same identity, else add one, then activate it.
fn switch_provider(mut data: Map<String, Value>, config: &Map<String, Value>) -> Map<String, Value> {
    materialize(&mut data);
    let wanted = identity(config);
    let existing = data.get("connections").and_then(Value::as_object).and_then(|profiles| {
        profiles.iter().find_map(|(cid, profile)| {
            let found = profile.get("config").and_then(Value::as_object)?;
            (identity(found) == wanted).then(|| cid.clone())
        })
    });
    let cid = match existing {
        Some(cid) => cid,
        None => {
            let cid = random_id();
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                profiles.insert(cid.clone(), json!({ "name": label(config), "config": config }));
            }
            cid
        }
    };
    activate(&mut data, &cid);
    data
}

/// `connections.materialize` (`connections.py:...`): the profile structure exists on an explicit write only.
pub(super) fn materialize(data: &mut Map<String, Value>) {
    if !data.get("connections").map(Value::is_object).unwrap_or(false) {
        data.insert("connections".into(), json!({}));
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
        let cid = if taken { random_id() } else { "current".to_string() };
        let config = config_of(data);
        let name = label(&config);
        if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
            profiles.insert(cid.clone(), json!({ "name": name, "config": config }));
        }
        data.insert("active_connection".into(), json!(cid));
    }
    sync_connection(data);
}

/// `connections.activate` (`connections.py:...`): drop the old connection's keys, take the profile's, and point at it.
fn activate(data: &mut Map<String, Value>, cid: &str) {
    sync_connection(data);
    let profile = data
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(cid))
        .and_then(|profile| profile.get("config"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in CONNECTION_SETTINGS {
        data.remove(key);
    }
    for (key, value) in profile {
        data.insert(key, value);
    }
    data.entry("provider").or_insert(json!(RESPONSES));
    data.insert("active_connection".into(), json!(cid));
}

/// `session.sync_connection`: keep the active profile in step with the top-level keys.
fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let config = config_of(data);
    if let Some(profile) = data
        .get_mut("connections")
        .and_then(Value::as_object_mut)
        .and_then(|profiles| profiles.get_mut(&cid))
        .and_then(Value::as_object_mut)
    {
        profile.insert("config".into(), Value::Object(config));
    }
}

/// `connections.config_of` (`connections.py:...`): the connection-shaped keys as they stand.
fn config_of(data: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = data.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    out
}

/// `connections.identity` (`connections.py:...`): what makes two configs "the same service".
pub(super) fn identity(config: &Map<String, Value>) -> Vec<String> {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES)
        .to_string();
    let Some((default_base, _default_env)) = provider(&name) else {
        // Upstream raises for a provider it does not know; the profile is then simply its own identity.
        return vec![name];
    };
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto")
        .to_string();
    if mode == "auto" && (name != RESPONSES || base != default_base.trim_end_matches('/')) {
        mode = "api_key".to_string();
    }
    let env = freehand_session::presets::key_env(config, &name).unwrap_or_default();
    let gateway = config
        .get("gateway")
        .filter(|value| truthy(Some(value)))
        .map(Value::to_string)
        .unwrap_or_else(|| "None".to_string());
    vec![name, base, env, mode, gateway]
}

/// `connections.label` (`connections.identity`): the service's own label where its address and key match a
/// preset. Upstream compares `identity(config)[:3]` — provider, address and key variable, *not* the auth mode —
/// so an OpenAI profile that says `auth: "api_key"` is still named "OpenAI".
fn label(config: &Map<String, Value>) -> String {
    if truthy(config.get(k::GATEWAY)) {
        return "Gateway".to_string();
    }
    let provider_name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    if provider_name == "copilot" {
        return "GitHub Copilot".to_string();
    }
    let (default_base, _default_env) = provider(provider_name).unwrap_or(("", ""));
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/');
    let env = freehand_session::presets::key_env(config, provider_name).unwrap_or_default();
    for spec in all_services() {
        let own = spec.api_base.unwrap_or(default_base).trim_end_matches('/');
        if spec.provider == provider_name && spec.api_key_env == Some(env.as_str()) && api_base_matches(own, base) {
            return spec.label.to_string();
        }
    }
    "Current connection".to_string()
}

/// `session.service_of`: a preset address may leave `{region}`, `{resource}` or `{project}`
/// for the person to fill, so compare the fixed parts and accept any single path segment in their place.
fn api_base_matches(pattern: &str, base: &str) -> bool {
    if !pattern.contains('{') {
        return pattern == base;
    }
    let mut rest = pattern;
    let mut tail = base;
    while let Some(start) = rest.find('{') {
        let (prefix, after) = rest.split_at(start);
        if !tail.starts_with(prefix) {
            return false;
        }
        tail = &tail[prefix.len()..];
        let Some(end) = after.find('}') else {
            return false;
        };
        let after_brace = &after[end + 1..];
        let Some(next) = after_brace.find('{') else {
            return tail.ends_with(after_brace)
                && tail.len() > after_brace.len()
                && !tail[..tail.len() - after_brace.len()].contains('/');
        };
        let suffix = &after_brace[..next];
        if !tail.starts_with(suffix) {
            return false;
        }
        tail = &tail[suffix.len()..];
        rest = after_brace;
    }
    tail == rest
}

/// `uuid.uuid4().hex[:12]`, the id `connections.py` gives a new profile.
fn random_id() -> String {
    let bytes: [u8; 6] = rand::random();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
