use freehand_core::keys as k;

use super::*;

// ---------------------------------------------------------------------------------------------------------------
// P1 `connection`, P2 `connection-models` (`connections.py`).

pub(crate) fn connection<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    mutate(host, params)
}

pub(crate) fn connection_models<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let home = host.home();
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let data = materialize(&settings)?;
    let cid = params.body.get("id").and_then(Value::as_str);
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some(cid) = cid.filter(|cid| profiles.contains_key(*cid)) else {
        return Err(ActionError::not_found("Connection not found."));
    };
    let config = profiles
        .get(cid)
        .and_then(|profile| profile.get("config"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let (models, current) = host.models(&host.cwd(), &config)?;
    Ok(json!({"models": models, "current": current}))
}

/// POST `limits-install` (`workbench.Workbench.get`): install the program that reports a plan's limits. Minutes of npm,
/// so it runs outside the workbench lock (see [`is_unguarded`]); the command is fixed and nothing the page sends
/// becomes part of it.
pub(crate) fn limits_install<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let _ = host;
    // `require(data.get("confirm") is True, "Confirm the installation first.")`
    if !params.is_true("confirm") {
        return Err(ActionError::bad("Confirm the installation first."));
    }
    Ok(crate::limits::install(params.str("service").unwrap_or("")))
}

pub(crate) fn unique_id() -> String {
    format!("{:012x}", now_ns() % 0xffff_ffff_ffff)
}

pub(crate) fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(|cid| cid.to_string())
    else {
        return;
    };
    let config = config_of(data);
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        if let Some(profile) = profiles.get_mut(&cid).and_then(Value::as_object_mut) {
            profile.insert("config".into(), Value::Object(config));
        }
    }
}

pub(crate) fn materialize(settings: &Map<String, Value>) -> Result<Map<String, Value>, ActionError> {
    let mut data = settings.clone();
    let mut profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if profiles.len() > 100 {
        return Err(py_bad("Invalid connection profiles."));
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
            return Err(py_bad(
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
                return Err(py_bad(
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
    data.insert("connections".into(), Value::Object(profiles));
    sync_connection(&mut data);
    data.insert("active_connection".into(), Value::String(cid));
    Ok(data)
}

pub(crate) fn activate(data: &mut Map<String, Value>, cid: &str) -> Result<(), ActionError> {
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some(profile) = profiles.get(cid).and_then(Value::as_object) else {
        return Err(ActionError::not_found("Connection not found."));
    };
    let config = profile
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    sync_connection(data);
    for key in CONNECTION_SETTINGS {
        data.remove(*key);
    }
    for (key, value) in config {
        data.insert(key, value);
    }
    data.entry("provider".to_string())
        .or_insert_with(|| Value::String("openai-responses".to_string()));
    data.insert("active_connection".into(), Value::String(cid.to_string()));
    Ok(())
}

pub(crate) fn vertex_address(base: &str) -> bool {
    // `providers.VERTEX`: `https?://<host>/v1/projects/<project>/locations/<location>`, with
    // one optional trailing slash and no segment may be empty.
    let rest = match base.strip_prefix("https://") {
        Some(rest) => rest,
        None => match base.strip_prefix("http://") {
            Some(rest) => rest,
            None => return false,
        },
    };
    let Some((host, tail)) = rest.split_once('/') else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    let tail = tail.strip_suffix('/').unwrap_or(tail);
    let Some(tail) = tail.strip_prefix("v1/projects/") else {
        return false;
    };
    let Some((project, location)) = tail.split_once("/locations/") else {
        return false;
    };
    !project.is_empty() && !location.is_empty() && !location.contains('/')
}

pub(crate) fn validate_connection(config: Option<&Value>) -> Result<Map<String, Value>, ActionError> {
    let Some(config) = config.and_then(Value::as_object) else {
        return Err(py_bad("Unknown connection setting."));
    };
    if config.keys().any(|key| !CONNECTION_SETTINGS.contains(&key.as_str())) {
        return Err(py_bad("Unknown connection setting."));
    }
    if serde_json::to_string(&Value::Object(config.clone()))
        .map(|text| text.len())
        .unwrap_or(usize::MAX)
        > 100_000
    {
        return Err(py_bad("Connection is too large."));
    }
    validate_advanced(config)?;
    let mut config: Map<String, Value> = config
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    config
        .entry("provider".to_string())
        .or_insert_with(|| Value::String("openai-responses".to_string()));
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("openai-responses");
    let auth = config.get(k::AUTH).and_then(Value::as_str).unwrap_or("auto");
    if auth == "none" && provider == "anthropic" {
        return Err(py_bad(
            "Anthropic Messages currently requires an API key; use an API-key connection.",
        ));
    }
    // `connections.validate`: Copilot is the official SDK sign-in, not an API of the
    // person's own. Every clause is checked, because each one is a setting that would turn it into such an API.
    if provider == "copilot" {
        let mode = config.get(k::AUTH).and_then(Value::as_str);
        let official_base = config
            .get("api_base")
            .and_then(Value::as_str)
            .unwrap_or("https://api.githubcopilot.com")
            .trim_end_matches('/')
            == "https://api.githubcopilot.com";
        let clean = matches!(mode, None | Some("auto"))
            && !py_truthy(config.get(k::GATEWAY))
            && !py_truthy(config.get(k::REQUEST_EXTRA))
            && !py_truthy(config.get(k::MAX_OUTPUT_TOKENS))
            && official_base;
        if !clean {
            return Err(py_bad("Copilot uses the official SDK sign-in, not a custom API."));
        }
    }
    // Vertex AI: signed by the Google Cloud sign-in, and Claude there lives at a project/location address
    // (`connections.validate`).
    if auth == "google" {
        if !matches!(provider, "openai-chat" | "anthropic") || py_truthy(config.get(k::GATEWAY)) {
            return Err(py_bad(
                "The Google Cloud sign-in is for Vertex AI's Chat Completions or Claude.",
            ));
        }
        let base = config.get(k::API_BASE).and_then(Value::as_str).unwrap_or_default();
        if provider == "anthropic" && !vertex_address(base) {
            return Err(py_bad(
                "Claude on Vertex AI is reached at https://aiplatform.googleapis.com/v1/projects/<project>/\
                 locations/<location>.",
            ));
        }
    }
    if auth == "chatgpt" {
        let official = !py_truthy(config.get(k::GATEWAY))
            && config
                .get("api_base")
                .and_then(Value::as_str)
                .unwrap_or("https://api.openai.com/v1")
                .trim_end_matches('/')
                == "https://api.openai.com/v1";
        if provider != "openai-responses" || !official {
            return Err(py_bad(
                "ChatGPT sign-in requires the official OpenAI Responses endpoint.",
            ));
        }
    }
    if let Some(base) = config.get(k::API_BASE).cloned() {
        // `connections.validate`: an address still carrying `{region}`/`{resource}`/`{project}` is refused before it
        // is stored, because only the person knows what fills it.
        if base.as_str().is_some_and(|text| text.contains('{')) {
            return Err(py_bad(
                "Fill in the region, resource or project in the service's address.",
            ));
        }
        let trimmed = endpoint(&base)?;
        config.insert("api_base".into(), Value::String(trimmed));
    }
    Ok(config)
}

pub(crate) fn check_flags(params: &Params) -> Result<(), ActionError> {
    for flag in ["default", "remove_key", "confirm"] {
        if let Some(value) = params.body.get(flag) {
            if !value.is_boolean() {
                return Err(py_bad(format!("{flag} must be true or false.")));
            }
        }
    }
    Ok(())
}

pub(crate) fn mutate<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let operation = match params.body.get("operation") {
        None | Some(Value::Null) => "save".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => String::new(),
    };
    if !matches!(operation.as_str(), "save" | "activate" | "delete" | "models" | "icon") {
        return Err(py_bad("Unknown connection operation."));
    }
    check_flags(params)?;
    let cid = match params.body.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(text))
            if !text.is_empty()
                && text.chars().count() <= 80
                && text
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')) =>
        {
            Some(text.clone())
        }
        Some(_) => return Err(py_bad("Invalid connection ID.")),
    };
    let config = if operation == "save" {
        Some(validate_connection(params.body.get("config"))?)
    } else {
        None
    };
    if operation == "save" {
        let name = match params.body.get("name") {
            Some(Value::String(text)) if !text.trim().is_empty() && text.trim().chars().count() <= 80 => {
                text.trim().to_string()
            }
            _ => return Err(py_bad("Name the connection (1–80 characters).")),
        };
        let key = match params.body.get("key") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.trim().is_empty() && text.trim().chars().count() <= 20_000 => {
                Some(text.trim().to_string())
            }
            _ => return Err(py_bad("Invalid API key.")),
        };
        if key.is_some() && py_truthy(params.body.get("remove_key")) {
            return Err(py_bad("Choose either replacing or removing the key."));
        }
        let config = config.expect("save has a validated config");
        return save_connection(host, params, cid, name, key, config, params.body.get("preset"));
    }
    // `connections.mutate`: the model list a connection saves. It is cleaned before the lock is taken, and the ID is
    // required (`connections.mutate`), exactly as upstream orders those two checks.
    let models = if operation == "models" {
        Some(clean_models(params.body.get("models"))?)
    } else {
        None
    };
    if matches!(operation.as_str(), "models" | "icon") && cid.is_none() {
        return Err(py_bad("Choose a connection."));
    }
    if operation == "icon" {
        let valid = match params.body.get("icon") {
            None => false,
            Some(Value::Null) => true,
            Some(icon) => crate::workbench::valid_icon(icon),
        };
        if !valid {
            return Err(py_bad("Choose one or two characters and a background color."));
        }
    }
    let home = host.home();
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let mut data = materialize(&settings)?;
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    match operation.as_str() {
        "activate" => {
            let Some(id) = cid.as_deref() else {
                return Err(py_bad("Choose a connection."));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            let mut config = profiles
                .get(id)
                .and_then(|profile| profile.get("config"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            // `connections.mutate`: a pick from the grouped picker for a connection without a default model sets
            // only the model on the stored profile, never a config snapshot from the client (edits made elsewhere
            // survive).
            if let Some(model) = params.body.get("model") {
                // `connections.mutate` (0.2.0): the model goes through `clean_models`, so a pick up to 1000
                // characters is accepted and a control character or a non-string is refused the same way the
                // `models` list refuses it.
                let models = clean_models(Some(&Value::Array(vec![model.clone()])))
                    .map_err(|_| py_bad("Choose a model (1–1000 characters)."))?;
                let Some(text) = models.first().cloned() else {
                    return Err(py_bad("Choose a model (1–1000 characters)."));
                };
                config.insert("model".into(), Value::String(text.clone()));
                if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                    if let Some(profile) = profiles.get_mut(id).and_then(Value::as_object_mut) {
                        let mut stored = profile
                            .get("config")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default();
                        stored.insert("model".into(), Value::String(text));
                        profile.insert("config".into(), Value::Object(stored));
                    }
                }
            }
            let provider = config
                .get("provider")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty());
            if !config_model(&config, provider) {
                return Err(py_bad(
                    "Choose a default model before using this connection for new conversations.",
                ));
            }
            activate(&mut data, id)?;
        }
        "models" => {
            let Some(id) = cid.as_deref() else {
                return Err(py_bad("Choose a connection."));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            // `connections.mutate`: saving none removes the key; with a list and without one are the only states.
            let models: Vec<Value> = models.unwrap_or_default().into_iter().map(Value::String).collect();
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                if let Some(profile) = profiles.get_mut(id).and_then(Value::as_object_mut) {
                    if models.is_empty() {
                        profile.remove("models");
                    } else {
                        profile.insert("models".into(), Value::Array(models));
                    }
                }
            }
        }
        "icon" => {
            let Some(id) = cid.as_deref() else {
                return Err(py_bad("Choose a connection."));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            match params.body.get("icon") {
                Some(Value::Null) => {
                    if let Some(profile) = data
                        .get_mut("connections")
                        .and_then(Value::as_object_mut)
                        .and_then(|profiles| profiles.get_mut(id))
                        .and_then(Value::as_object_mut)
                    {
                        profile.remove("icon");
                    }
                }
                Some(icon) => {
                    if let Some(profile) = data
                        .get_mut("connections")
                        .and_then(Value::as_object_mut)
                        .and_then(|profiles| profiles.get_mut(id))
                        .and_then(Value::as_object_mut)
                    {
                        profile.insert("icon".into(), icon.clone());
                    }
                }
                None => {}
            }
        }
        _ => {
            let Some(id) = cid.as_deref() else {
                return Err(ActionError::conflict(
                    "Choose another default connection before deleting this one.",
                ));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            let active = data
                .get("active_connection")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if id == active {
                return Err(ActionError::conflict(
                    "Choose another default connection before deleting this one.",
                ));
            }
            if !params.is_true("confirm") {
                return Err(py_bad("Confirm connection removal."));
            }
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                profiles.remove(id);
            }
        }
    }
    validate_compaction_setting(&data)?;
    if write_settings(&home, &data).is_err() {
        return Err(ActionError {
            status: 500,
            message: "Could not save the connection. A submitted credential change may already be saved; check disk \
                      permissions and try again."
                .to_string(),
            code: "workbench",
        });
    }
    Ok(json!({"id": cid, "ok": true, "check_required": false}))
}

pub(crate) fn config_model(config: &Map<String, Value>, provider: Option<&str>) -> bool {
    if config
        .get("model")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .is_some()
    {
        return true;
    }
    let provider = provider.unwrap_or("openai-responses");
    DEFAULT_MODELS
        .iter()
        .any(|(name, model)| *name == provider && model.is_some())
}

/// `config.get(k::PROVIDER) or providers.RESPONSES`.
pub(crate) fn config_provider(config: &Map<String, Value>) -> String {
    config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses")
        .to_string()
}

/// `connections.clean_models`: the model list a connection saves -- nonempty IDs without
/// control characters, de-duplicated in order, within the same bounds as the rest of a connection.
///
/// The 100 000-character bound is measured on this crate's own serialisation (no spaces between elements), which is
/// never longer than Python's `json.dumps` default: the bound is therefore reached only slightly later than upstream's.
pub(crate) fn clean_models(models: Option<&Value>) -> Result<Vec<String>, ActionError> {
    let Some(Value::Array(items)) = models else {
        return Err(py_bad("models is a list of model IDs."));
    };
    let mut clean: Vec<String> = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(py_bad("models is a list of model IDs."));
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let length = text.chars().count();
        if length > 1000 {
            return Err(py_bad(format!("Each model ID is 1-1000 characters (got {length}).")));
        }
        if text.chars().any(|ch| (ch as u32) < 32 || ch == '\u{7f}') {
            return Err(py_bad(
                "Each model ID must be a single line without control characters.",
            ));
        }
        if !clean.iter().any(|known| known == text) {
            clean.push(text.to_string());
        }
    }
    if clean.len() > 1000 {
        return Err(py_bad(format!(
            "models is a list of up to 1000 model IDs (got {}).",
            clean.len()
        )));
    }
    let serialised =
        serde_json::to_string(&clean.iter().cloned().map(Value::String).collect::<Vec<Value>>()).unwrap_or_default();
    let size = serialised.chars().count();
    if size > 100_000 {
        return Err(py_bad(format!(
            "models is a list whose JSON is up to 100000 characters (got {size})."
        )));
    }
    Ok(clean)
}

pub(crate) fn save_connection<H: PostHost + ?Sized>(
    host: &H,
    params: &Params,
    cid: Option<String>,
    mut name: String,
    key: Option<String>,
    mut config: Map<String, Value>,
    preset: Option<&Value>,
) -> Result<Value, ActionError> {
    let home = host.home();
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let mut data = materialize(&settings)?;
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(existing) = &cid {
        if !profiles.contains_key(existing) {
            return Err(ActionError::not_found("Connection not found."));
        }
    }
    if let Some(preset) = preset {
        // Add connection can finish an existing profile long after the form opened (0.2.2): apply the preset to the
        // current profile, keeping edits made in the meantime, before writing any key.
        let preset = match (cid.as_deref(), preset.as_object()) {
            (Some(_), Some(preset)) => preset,
            _ => return Err(py_bad("Choose an existing connection and a service preset.")),
        };
        let id = cid.as_deref().unwrap_or_default();
        let stored = profiles.get(id).and_then(Value::as_object).cloned().unwrap_or_default();
        let current = stored
            .get("config")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if identity(&current) != identity(&config) {
            return Err(ActionError {
                status: 409,
                message: "Connection changed. Reopen Models and try again.".to_string(),
                code: "workbench",
            });
        }
        name = stored
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let mut merged = current.clone();
        for (key, value) in preset {
            if current.get(key) == config.get(key) {
                merged.insert(key.clone(), value.clone());
            }
        }
        config = validate_connection(Some(&Value::Object(merged)))?;
    }
    // `connections.credential`: Copilot signs in through its SDK, so a saved key would be a second, unused credential.
    // Checked after a preset merge (0.2.2), which can change the provider the profile names.
    if (key.is_some() || py_truthy(params.body.get("remove_key"))) && config_provider(&config) == "copilot" {
        return Err(py_bad("Use GitHub Copilot sign-in instead of saving an API key."));
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("openai-responses")
        .to_string();
    if (cid.as_deref() == Some(active.as_str()) || params.body.get("default") == Some(&Value::Bool(true)))
        && !config_model(&config, Some(&provider))
    {
        return Err(py_bad(
            "Choose a default model before using this connection for new conversations.",
        ));
    }
    if cid.is_none() && profiles.len() >= 100 {
        return Err(py_bad("At most 100 connections may be saved."));
    }
    let cid = cid.unwrap_or_else(unique_id);
    // `connections.saved_models`: the profile as it stood, for `check_required` and for keeping its saved model list.
    let previous = profiles.get(&cid).and_then(Value::as_object).cloned();
    let shares_variable = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .is_some()
        || py_truthy(config.get(k::GATEWAY));
    // Custom connections get isolated credentials unless the person explicitly shares a variable (and those signed
    // by a sign-in, Copilot's or Google's, take none).
    if !shares_variable
        && cid != "current"
        && provider != "copilot"
        && config.get(k::AUTH).and_then(Value::as_str) != Some("google")
    {
        config.insert(
            "api_key_env".into(),
            Value::String(format!("FREEHAND_CONNECTION_{}_API_KEY", cid.to_uppercase())),
        );
    }
    // `connections.credential`: a new profile, a changed identity, or a credential change asks the page to check the
    // connection again; renaming or editing a model alone does not.
    let check_required = previous.is_none()
        || previous
            .as_ref()
            .and_then(|profile| profile.get("config"))
            .and_then(Value::as_object)
            .map(|old| identity(old) != identity(&config))
            .unwrap_or(true)
        || key.is_some()
        || py_truthy(params.body.get("remove_key"));
    if key.is_some() || py_truthy(params.body.get("remove_key")) {
        let (_, provider_env) = provider_defaults(&provider);
        let env = config
            .get("gateway")
            .and_then(Value::as_object)
            .and_then(|gateway| gateway.get("api_key_env"))
            .and_then(Value::as_str)
            .or_else(|| config.get(k::API_KEY_ENV).and_then(Value::as_str))
            .unwrap_or(provider_env)
            .to_string();
        set_api_key(&home, &env, key.as_deref())?;
    }
    if cid == active {
        for setting in CONNECTION_SETTINGS {
            data.remove(*setting);
        }
        for (key, value) in &config {
            data.insert(key.clone(), value.clone());
        }
    }
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        // `connections.mutate`: a rename or model save keeps a saved list; any other hand-edited value drops it.
        let mut profile = json!({"name": name, "config": Value::Object(config)});
        if let Some(models) = previous
            .as_ref()
            .and_then(|profile| profile.get("models"))
            .filter(|models| models.as_array().is_some_and(|models| !models.is_empty()))
        {
            profile["models"] = models.clone();
        }
        if let Some(icon) = previous
            .as_ref()
            .and_then(|profile| profile.get("icon"))
            .filter(|icon| crate::workbench::valid_icon(icon))
        {
            profile["icon"] = icon.clone();
        }
        profiles.insert(cid.clone(), profile);
    }
    if params.body.get("default") == Some(&Value::Bool(true)) {
        activate(&mut data, &cid)?;
    }
    validate_compaction_setting(&data)?;
    if write_settings(&home, &data).is_err() {
        return Err(ActionError {
            status: 500,
            message: "Could not save the connection. A submitted credential change may already be saved; check disk \
                      permissions and try again."
                .to_string(),
            code: "workbench",
        });
    }
    Ok(json!({"id": cid, "ok": true, "check_required": check_required}))
}
