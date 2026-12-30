//! `connections.py` for the session picker (`server.Hub.create` 0.2.2): resolve the connection and model the page
//! showed when Send was pressed, without changing the saved settings.
//!
//! The server's Settings routes and the workbench each carry their own connection helpers; this module is the small
//! part the control plane needs so a first message and its new session use the exact connection the picker showed.

use super::*;

/// `session.CONNECTION_SETTINGS` (0.2.2): the keys a connection profile owns, in upstream's order.
pub const CONNECTION_SETTINGS: [&str; 13] = [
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
    "image_max_bytes",
    "model_options",
    "service_tier",
];

fn connection_error(message: impl Into<String>, status: u16) -> RouteError {
    RouteError::api_with(
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        message,
        "workbench",
        json!({}),
    )
}

/// `connections.clean_models`: the model list a connection saves — nonempty IDs without control characters,
/// de-duplicated in order, within the same bounds as the rest of a connection.
pub fn clean_models(models: Option<&Value>) -> Result<Vec<String>, RouteError> {
    let Some(Value::Array(items)) = models else {
        return Err(connection_error("models is a list of model IDs.", 400));
    };
    let mut clean: Vec<String> = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(connection_error("models is a list of model IDs.", 400));
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let length = text.chars().count();
        if length > 1000 {
            return Err(connection_error(
                format!("Each model ID is 1-1000 characters (got {length})."),
                400,
            ));
        }
        if text.chars().any(|ch| (ch as u32) < 32 || ch == '\u{7f}') {
            return Err(connection_error(
                "Each model ID must be a single line without control characters.",
                400,
            ));
        }
        if !clean.iter().any(|known| known == text) {
            clean.push(text.to_string());
        }
    }
    if clean.len() > 1000 {
        return Err(connection_error(
            format!("models is a list of up to 1000 model IDs (got {}).", clean.len()),
            400,
        ));
    }
    let serialised =
        serde_json::to_string(&clean.iter().cloned().map(Value::String).collect::<Vec<Value>>()).unwrap_or_default();
    let size = serialised.chars().count();
    if size > 100_000 {
        return Err(connection_error(
            format!("models is a list whose JSON is up to 100000 characters (got {size})."),
            400,
        ));
    }
    Ok(clean)
}

/// `connections.config_of`: the connection-shaped keys as they stand.
fn config_of(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = settings.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    out
}

fn provider_default(name: &str) -> &'static str {
    match name {
        "openai-responses" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com",
        "openai-chat" => "",
        "copilot" => "https://api.githubcopilot.com",
        _ => "",
    }
}

/// `connections.label`: the service's own label where its address and key match a preset, else the generic name.
fn label(config: &Map<String, Value>) -> String {
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses");
    if provider == "copilot" {
        return "GitHub Copilot".to_string();
    }
    if truthy(config.get("gateway")) {
        return "Gateway".to_string();
    }
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| provider_default(provider))
        .trim_end_matches('/');
    let env = freehand_session::presets::key_env(config, provider).unwrap_or_default();
    if let Some(found) = freehand_session::presets::service_of(provider, base) {
        if let Some(spec) = freehand_session::presets::SERVICES.iter().find(|spec| spec.id == found) {
            if env == spec.api_key_env.unwrap_or("") {
                return spec.label.to_string();
            }
        }
    }
    "Current connection".to_string()
}

/// `session.sync_connection`: keep the active profile in step with older CLI and Advanced settings writers.
fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let config = config_of(data);
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        if let Some(profile) = profiles.get_mut(&cid).and_then(Value::as_object_mut) {
            profile.insert("config".to_string(), Value::Object(config));
        }
    }
}

/// `connections.materialize`: the profile structure exists on an explicit write only.
pub fn materialize(settings: &Map<String, Value>) -> Result<Map<String, Value>, RouteError> {
    let mut data = settings.clone();
    let mut profiles = match data.get("connections") {
        None => Map::new(),
        Some(Value::Object(profiles)) if profiles.len() <= 100 => profiles.clone(),
        _ => return Err(connection_error("Invalid connection profiles.", 400)),
    };
    for (cid, profile) in &profiles {
        let valid = profile
            .as_object()
            .map(|profile| {
                profile.get("name").and_then(Value::as_str).is_some()
                    && profile.get("config").and_then(Value::as_object).is_some()
            })
            .unwrap_or(false);
        if !valid || cid.is_empty() {
            return Err(connection_error(
                "Each saved connection needs an ID, a name and a configuration object.",
                400,
            ));
        }
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .filter(|cid| profiles.contains_key(*cid))
        .map(str::to_string);
    let cid = match active {
        Some(cid) => cid,
        None => {
            if profiles.len() >= 100 {
                return Err(connection_error(
                    "Choose an active connection in config.json before adding another.",
                    400,
                ));
            }
            let cid = if profiles.contains_key("current") {
                format!("{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff)
            } else {
                "current".to_string()
            };
            let config = config_of(&data);
            profiles.insert(
                cid.clone(),
                json!({ "name": label(&config), "config": Value::Object(config) }),
            );
            data.insert("active_connection".to_string(), Value::String(cid.clone()));
            cid
        }
    };
    data.insert("connections".to_string(), Value::Object(profiles));
    sync_connection(&mut data);
    data.insert("active_connection".to_string(), Value::String(cid));
    Ok(data)
}

/// `connections.activate`: drop the outgoing connection's keys, take the profile's, and point at it.
pub fn activate(data: &mut Map<String, Value>, cid: &str) -> Result<(), RouteError> {
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some(profile) = profiles.get(cid).and_then(Value::as_object) else {
        return Err(connection_error("Connection not found.", 404));
    };
    let config = profile
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if data.get("active_connection").and_then(Value::as_str) != Some(cid) {
        sync_connection(data);
    }
    for key in CONNECTION_SETTINGS {
        data.remove(key);
    }
    for (key, value) in config {
        data.insert(key, value);
    }
    data.entry("provider".to_string())
        .or_insert_with(|| json!("openai-responses"));
    data.insert("active_connection".to_string(), Value::String(cid.to_string()));
    Ok(())
}

/// `server.Hub.create`'s picker block (0.2.2): the exact config of the connection and model the page displayed.
///
/// `None` when there is no picker. The saved settings are not touched: another window can change the default between
/// the last overview and Send, and the session must still use what this page showed.
pub fn picker_config(
    picker: Option<&Value>,
    cwd: &Path,
    settings: &Map<String, Value>,
    cache: &Map<String, Value>,
) -> Result<Option<Map<String, Value>>, RouteError> {
    let Some(picker) = picker else {
        return Ok(None);
    };
    let object = picker
        .as_object()
        .filter(|object| object.get("connection").is_some_and(Value::is_string));
    let Some(object) = object else {
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            "Invalid connection selection.",
        ));
    };
    let selected = object.get("connection").and_then(Value::as_str).unwrap_or("");
    let mut selected_settings = settings.clone();
    let active = selected_settings
        .get("active_connection")
        .and_then(Value::as_str)
        .filter(|cid| !cid.is_empty())
        .unwrap_or("current");
    if selected != active {
        selected_settings = materialize(&selected_settings)?;
        activate(&mut selected_settings, selected)?;
    }
    if let Some(model) = object.get("model").filter(|value| !value.is_null()) {
        let models = clean_models(Some(&Value::Array(vec![model.clone()])))?;
        let Some(model) = models.into_iter().next() else {
            return Err(RouteError::api(StatusCode::BAD_REQUEST, "Choose a model."));
        };
        selected_settings.insert("model".to_string(), Value::String(model));
    }
    let config = freehand_session::config::new_config_with(cwd, true, None, &selected_settings, cache);
    let scope = models_scope(&config);
    if object.get("models_scope").cloned().unwrap_or(Value::Null) != scope {
        return Err(RouteError::api(
            StatusCode::CONFLICT,
            "The connection changed. Check the model picker and try again.",
        ));
    }
    Ok(Some(config))
}
