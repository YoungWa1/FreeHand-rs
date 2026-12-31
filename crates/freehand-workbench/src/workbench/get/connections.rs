//! `G1 connections`: the connection profiles endpoint.

use super::*;

// ---------------------------------------------------------------------------------------------------------------
// G1 connections

/// `connections.service_preset`: a built-in service as the page offers it.
///
/// The address a preset leaves open (`{region}`, `{resource}`, `{project}`) comes with the places that fill it, their
/// patterns and the sentence a bad value gets, plus the template in `address`; the page asks for the rest and fills
/// the template itself (`validate()` refuses an address left open). `service_settings` raises for an Azure resource,
/// which only the person knows, so its template is what goes out.
fn service_preset(service: &freehand_session::presets::Service) -> Value {
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(service.provider.into()));
    if let Some(env) = service.api_key_env {
        config.insert("api_key_env".into(), Value::String(env.into()));
    }
    if let Some(base) = service.api_base {
        config.insert("api_base".into(), Value::String(base.into()));
    }
    if let Some(model) = service.model {
        config.insert("model".into(), Value::String(model.into()));
    }
    if let Ok(settings) = freehand_session::presets::service_settings(service.id, None, None) {
        for (key, value) in settings {
            config.insert(key, value);
        }
    }
    config.insert("auth".into(), Value::String(service.auth.unwrap_or("api_key").into()));
    let places = freehand_session::presets::service_places(service.id);
    let places: Map<String, Value> = places
        .into_iter()
        .map(|(place, value)| {
            let spec = freehand_session::presets::PLACES
                .iter()
                .find(|known| known.name == place)
                .expect("a place of a preset is one of PLACES");
            (
                place,
                json!({"value": value, "pattern": spec.pattern, "what": spec.what}),
            )
        })
        .collect();
    let mut out = Map::new();
    out.insert("id".into(), Value::String(service.id.into()));
    out.insert("name".into(), Value::String(service.label.into()));
    out.insert("config".into(), Value::Object(config));
    if !places.is_empty() {
        out.insert("places".into(), Value::Object(places));
        out.insert(
            "address".into(),
            Value::String(service.api_base.unwrap_or_default().into()),
        );
    }
    if service.deployment {
        out.insert("deployment".into(), Value::Bool(true));
    }
    if service.auth == Some("google") {
        out.insert(
            "signin".into(),
            Value::String(freehand_core::google_auth::problem().unwrap_or_default()),
        );
    }
    Value::Object(out)
}

/// `auth.json` as `auth.Store` reads it. Never written here.
fn auth_file(home: &Path) -> Map<String, Value> {
    read_json(&home.join("auth.json"))
}

fn has_login(home: &Path) -> bool {
    let data = auth_file(home);
    let Some(subject) = data.get("active").and_then(Value::as_str) else {
        return false;
    };
    let account = data
        .get("accounts")
        .and_then(Value::as_object)
        .and_then(|accounts| accounts.get(subject));
    account
        .map(|account| py_truthy(account.get("refresh_token")) && py_truthy(account.get("plan_usage")))
        .unwrap_or(false)
}

fn saved_keys(home: &Path) -> BTreeMap<String, String> {
    auth_file(home)
        .get("api_keys")
        .and_then(Value::as_object)
        .map(|keys| {
            keys.iter()
                .filter_map(|(name, value)| {
                    value
                        .as_str()
                        .filter(|text| !text.is_empty())
                        .map(|text| (name.clone(), text.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_api_key(home: &Path, env: &str) -> Option<String> {
    match std::env::var_os(env) {
        Some(value) if !value.is_empty() => Some(value.to_string_lossy().into_owned()),
        _ => saved_keys(home).get(env).cloned(),
    }
}

/// `plan_signs` (`agent.plan_signs`).
pub(in crate::workbench) fn plan_signs(home: &Path, config: &Map<String, Value>) -> bool {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses");
    if name != "openai-responses" {
        return false;
    }
    let mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    if !matches!(mode, "auto" | "chatgpt") {
        return false;
    }
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("https://api.openai.com/v1")
        .trim_end_matches('/');
    if base != "https://api.openai.com/v1" {
        return false;
    }
    if mode == "chatgpt" {
        return true;
    }
    if let Some(env) = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        if env != "OPENAI_API_KEY" && resolve_api_key(home, env).is_some() {
            return false;
        }
    }
    has_login(home)
}

/// `connections.credential`.
fn credential(home: &Path, config: &Map<String, Value>) -> Value {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses");
    let (_, default_env) = provider_defaults(name);
    let mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    let env = config
        .get("gateway")
        .and_then(Value::as_object)
        .and_then(|gateway| gateway.get("api_key_env"))
        .and_then(Value::as_str)
        .or_else(|| {
            config
                .get("api_key_env")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        })
        .unwrap_or(default_env)
        .to_string();
    let saved = saved_keys(home).contains_key(&env);
    let source = if mode == "none" {
        "none"
    } else if plan_signs(home, config) {
        if has_login(home) {
            "sign-in"
        } else {
            ""
        }
    } else if std::env::var_os(&env).map(|value| !value.is_empty()).unwrap_or(false) {
        "environment"
    } else if saved {
        "saved"
    } else {
        ""
    };
    json!({"source": source, "variable": env, "ready": !source.is_empty(), "saved": saved})
}

/// `connections.materialize`.
fn materialize(settings: &Map<String, Value>) -> Result<Map<String, Value>, ActionError> {
    let mut data = settings.clone();
    let mut profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if profiles.len() > 100 {
        return Err(ActionError::bad("Invalid connection profiles."));
    }
    for (cid, profile) in &profiles {
        let valid = profile
            .as_object()
            .map(|profile| {
                profile.get("name").and_then(Value::as_str).is_some()
                    && profile.get("config").and_then(Value::as_object).is_some()
            })
            .unwrap_or(false);
        if !valid || cid.is_empty() {
            return Err(ActionError::bad(
                "Each saved connection needs an ID, a name and a configuration object.",
            ));
        }
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .filter(|cid| profiles.contains_key(*cid))
        .map(|cid| cid.to_string());
    let cid = match active {
        Some(cid) => cid,
        None => {
            if profiles.len() >= 100 {
                return Err(ActionError::bad(
                    "Choose an active connection in config.json before adding another.",
                ));
            }
            let cid = if profiles.contains_key("current") {
                unique_id()
            } else {
                "current".to_string()
            };
            let config = config_of(&data);
            profiles.insert(
                cid.clone(),
                json!({"name": label(&config), "config": Value::Object(config)}),
            );
            data.insert("active_connection".into(), Value::String(cid.clone()));
            cid
        }
    };
    sync_connection(&mut data);
    data.insert("connections".into(), Value::Object(profiles));
    data.insert("active_connection".into(), Value::String(cid));
    Ok(data)
}

fn unique_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    format!("{:012x}", nanos % 0xffffffffffff)
}

fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(|cid| cid.to_string())
    else {
        return;
    };
    let Some(profile) = data
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(&cid))
        .and_then(Value::as_object)
        .cloned()
    else {
        return;
    };
    let _ = profile;
    let config = config_of(data);
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        if let Some(profile) = profiles.get_mut(&cid).and_then(Value::as_object_mut) {
            profile.insert("config".into(), Value::Object(config));
        }
    }
}

pub(super) fn connections<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let home = host.home();
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let data = materialize(&settings)?;
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut presets = vec![
        json!({"id": "custom", "name": "Custom compatible service",
               "config": {"provider": "openai-chat", "auth": "api_key"}}),
        json!({"id": "copilot", "name": "GitHub Copilot",
               "config": {"provider": "copilot", "auth": "auto"}}),
        json!({"id": "chatgpt", "name": "ChatGPT sign-in",
               "config": {"provider": "openai-responses", "auth": "chatgpt"}}),
        json!({"id": "ollama", "name": "Ollama (local)",
               "config": {"provider": "openai-chat", "api_base": "http://localhost:11434/v1", "auth": "none"}}),
        json!({"id": "lmstudio", "name": "LM Studio (local)",
               "config": {"provider": "openai-chat", "api_base": "http://localhost:1234/v1", "auth": "none"}}),
    ];
    // `[service_preset(name, spec) for name, spec in session.SERVICES.items()]`: all 23 rows of 0.1.3, the six hosted
    // services included, with the places their addresses leave open.
    for service in freehand_session::presets::SERVICES.iter() {
        presets.push(service_preset(service));
    }
    let mut items = Vec::new();
    for (cid, profile) in &profiles {
        let config = profile
            .get("config")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let provider = config
            .get("provider")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("openai-responses");
        let default_model = DEFAULT_MODELS
            .iter()
            .find(|(name, _)| *name == provider)
            .map(|(_, model)| match model {
                Some(text) => Value::String((*text).to_string()),
                None => Value::Null,
            })
            .unwrap_or(Value::Null);
        items.push(json!({
            "id": cid,
            "name": profile.get("name").and_then(Value::as_str).unwrap_or(""),
            "config": Value::Object(config.clone()),
            "credential": credential(&home, &config),
            "default_model": default_model,
            "icon": profile.get("icon").filter(|icon| crate::workbench::valid_icon(icon)).cloned().unwrap_or(Value::Null),
            // `p.get("models") if isinstance(p.get("models"), list) else None`: the list the page saves with the
            // `models` operation, or null when the connection has none.
            "models": profile
                .get("models")
                .filter(|value| value.is_array())
                .cloned()
                .unwrap_or(Value::Null),
        }));
    }
    Ok(json!({
        "active": data.get("active_connection").cloned().unwrap_or(Value::Null),
        "items": items,
        "presets": presets,
    }))
}
