use freehand_core::keys as k;

use super::*;

// ---------------------------------------------------------------------------------------------------------------
// P7 `endpoint-key` (`workbench.endpoint`).

pub(crate) fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_uppercase() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_') && name.chars().count() <= 101
}

pub(crate) fn endpoint_key<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = match params.body.get("name") {
        Some(Value::String(text)) if valid_env_name(text) => text.clone(),
        _ => {
            return Err(py_bad(
                "Use an uppercase environment-variable name, such as CUSTOM_API_KEY.",
            ))
        }
    };
    let key = match params.body.get("key") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(text)) if !text.trim().is_empty() && text.trim().chars().count() <= 20_000 => {
            Some(text.trim().to_string())
        }
        _ => return Err(py_bad("Invalid API key.")),
    };
    set_api_key(&host.home(), &name, key.as_deref())?;
    Ok(json!({"ok": true}))
}

pub(crate) fn auth_file(home: &Path) -> Result<Map<String, Value>, ActionError> {
    let path = home.join("auth.json");
    let mut value = match freehand_core::fsutil::read_text(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .map_err(|error| ActionError::unexpected(format!("{}: {error}", path.display())))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(ActionError::unexpected(format!("{}: {error}", path.display()))),
    };
    freehand_core::secrets::reveal_document(&mut value);
    if freehand_core::secrets::has_unrevealed_secrets(&value) {
        return Err(ActionError::unexpected(format!(
            "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
            path.display()
        )));
    }
    let mut data = match value {
        Value::Object(map) => map,
        other => {
            return Err(ActionError::unexpected(format!(
                "auth.json must be an object, not {other}"
            )))
        }
    };
    data.entry("active".to_string()).or_insert(Value::Null);
    data.entry("accounts".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    Ok(data)
}

/// `auth.Store.set_api_key`: save or remove one key under `auth.lock`, `indent=1`, `0600`.
pub(crate) fn set_api_key(home: &Path, name: &str, value: Option<&str>) -> Result<(), ActionError> {
    let _guard = lock_file(&home.join("auth.lock"), LockKind::Custom("auth.lock"))?;
    let mut data = auth_file(home)?;
    let mut keys = match data.get("api_keys") {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    if value.is_none() && !keys.contains_key(name) {
        return Ok(());
    }
    match value {
        Some(key) => {
            keys.insert(name.to_string(), Value::String(key.to_string()));
        }
        None => {
            keys.remove(name);
        }
    }
    data.insert("api_keys".to_string(), Value::Object(keys));
    let path = home.join("auth.json");
    let mut stored = Value::Object(data);
    freehand_core::secrets::protect_for_save(&mut stored, Some(&path)).map_err(ActionError::unexpected)?;
    write_private(&path, &freehand_session::store::py_dumps_indent_ascii(&stored))
}

/// `session._settings_lock`: `config.lock` serialises the read-modify-write.
///
/// The credential write (`auth.lock`) shares the helper but is a [`LockKind::Custom`] carrier, so the kind is
/// passed in: it decides both the global acquisition order and the name in a violation report.
pub(crate) fn lock_file(path: &Path, kind: LockKind) -> Result<LockGuard, ActionError> {
    acquire_ordered(kind, path, DEFAULT_TIMEOUTS)
        .map_err(|error| ActionError::unexpected(format!("{}: {error}", path.display())))
}

pub(crate) fn write_private(path: &Path, text: &str) -> Result<(), ActionError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(unexpected_io)?;
    }
    // Atomic (X E18): unique temp + fsync + rename; the file mode is tightened on the destination afterwards.
    freehand_core::fsutil::write_atomic_unique(path, text.as_bytes()).map_err(unexpected_io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// P8 `advanced` (`workbench.Workbench.post`).

pub(crate) fn advanced<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let values = match params.body.get("values") {
        Some(Value::Object(map)) => map.clone(),
        _ => return Err(py_bad("Unknown advanced setting.")),
    };
    if values.keys().any(|key| !ADVANCED.contains(&key.as_str())) {
        return Err(py_bad("Unknown advanced setting."));
    }
    if serde_json::to_string(&Value::Object(values.clone()))
        .map(|text| text.len())
        .unwrap_or(usize::MAX)
        > 100_000
    {
        return Err(py_bad("Settings are too large."));
    }
    validate_advanced(&values)?;
    let home = host.home();
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let mut settings = read_settings(&home).map_err(ActionError::refused)?;
    for (key, value) in &values {
        if value.is_null() {
            settings.remove(key);
        } else {
            settings.insert(key.clone(), value.clone());
        }
    }
    validate_chatgpt_endpoint(&settings)?;
    validate_compaction_setting(&settings)?;
    sync_connection(&mut settings);
    write_settings(&home, &settings).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

/// Re-check the merged settings' `compaction` object right before a write, for the paths that copy an existing
/// value (`active_connection`, a hand-edited `config.json`) rather than a freshly validated one.
pub(crate) fn validate_compaction_setting(settings: &Map<String, Value>) -> Result<(), ActionError> {
    if let Some(value) = settings.get("compaction") {
        freehand_core::config::validate_compaction(value)
            .map_err(|error| py_bad(format!("Invalid compaction setting: {error}.")))?;
    }
    Ok(())
}

pub(crate) fn validate_advanced(values: &Map<String, Value>) -> Result<(), ActionError> {
    for (key, value) in values {
        if value.is_null() {
            continue;
        }
        match key.as_str() {
            // F0 / F25 / F90: the runtime refuses a `config.json` whose compaction object is malformed and then
            // falls back to `{}` for every setting, so a bad value must be refused before it is written.
            "compaction" => {
                freehand_core::config::validate_compaction(value)
                    .map_err(|error| py_bad(format!("Invalid compaction setting: {error}.")))?;
            }
            "api_base" => {
                endpoint(value)?;
            }
            "gateway" => {
                let Some(gateway) = value.as_object() else {
                    return Err(py_bad(
                        "Gateway uses api_base, api_key_env, accounts and optional anthropic_api_base.",
                    ));
                };
                if gateway
                    .keys()
                    .any(|key| !["api_base", "api_key_env", "accounts", "anthropic_api_base"].contains(&key.as_str()))
                {
                    return Err(py_bad(
                        "Gateway uses api_base, api_key_env, accounts and optional anthropic_api_base.",
                    ));
                }
                endpoint(gateway.get("api_base").unwrap_or(&Value::Null))?;
                if let Some(base) = gateway.get("anthropic_api_base") {
                    endpoint(base)?;
                }
                let accounts = gateway.get("accounts").cloned().unwrap_or_else(|| json!({}));
                let valid = accounts
                    .as_object()
                    .map(|map| map.len() <= 100 && map.iter().all(|(key, value)| !key.is_empty() && value.is_string()))
                    .unwrap_or(false);
                if !valid {
                    return Err(py_bad("Gateway accounts must map model prefixes to account names."));
                }
                let key_env = match gateway.get("api_key_env") {
                    None => "OPENAI_API_KEY".to_string(),
                    Some(Value::String(text)) => text.clone(),
                    Some(_) => String::new(),
                };
                if !valid_identifier(&key_env) {
                    return Err(py_bad("Choose the environment variable containing the gateway key."));
                }
            }
            "provider" => {
                // `providers.PROVIDERS` (`workbench.py`): 0.1.3 adds Copilot.
                if !PROVIDER_NAMES.iter().any(|name| Some(*name) == value.as_str()) {
                    return Err(py_bad("Unknown provider."));
                }
            }
            "auth" => {
                // 0.1.3 adds `google` for Vertex AI.
                if !matches!(value.as_str(), Some("auto" | "chatgpt" | "api_key" | "google" | "none")) {
                    return Err(py_bad("Unknown authentication method."));
                }
            }
            "api_key_env" => {
                let text = value.as_str().unwrap_or_default();
                if !valid_identifier(text) {
                    return Err(py_bad("Choose the environment variable containing the API key."));
                }
            }
            "service_tier" => {
                let valid = value.as_str().is_some_and(|tier| {
                    !tier.is_empty() && tier.chars().count() <= 100 && !tier.chars().any(char::is_whitespace)
                });
                if !valid {
                    return Err(py_bad(
                        "Service tier must be a nonempty name, or null to leave it unspecified.",
                    ));
                }
            }
            "context_window" | "max_output_tokens" => {
                let valid = value
                    .as_i64()
                    .filter(|number| (1..=100_000_000).contains(number))
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("Invalid {key} token limit.")));
                }
            }
            "image_max_bytes" => {
                let valid = value
                    .as_i64()
                    .filter(|number| {
                        (freehand_core::attachments::OUTPUT_MIN as i64..=freehand_core::attachments::OUTPUT_MAX as i64)
                            .contains(number)
                    })
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad("Invalid image byte limit."));
                }
            }
            "model_options" => {
                let Some(options) = value.as_object().filter(|map| map.len() <= 200) else {
                    return Err(py_bad("Model options must be an object of model IDs."));
                };
                for (model, options) in options {
                    let allowed = [
                        "context_window",
                        "max_output_tokens",
                        "image_max_bytes",
                        "reasoning_effort",
                        "request_extra",
                        "service_tier",
                    ];
                    let valid = !model.is_empty()
                        && model.chars().count() <= 1000
                        && options
                            .as_object()
                            .map(|map| map.keys().all(|key| allowed.contains(&key.as_str())))
                            .unwrap_or(false);
                    if !valid {
                        return Err(py_bad("Invalid model options."));
                    }
                    if let Value::Object(map) = options {
                        validate_advanced(map)?;
                    }
                }
            }
            "request_extra" | "shell_environment_policy" => {
                if !value.is_object() {
                    return Err(py_bad(format!("{key} must be a JSON object.")));
                }
            }
            "bash_timeout_s" | "retry_budget_s" => {
                let valid = value
                    .as_f64()
                    .filter(|number| (1.0..=86_400.0).contains(number))
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("{key} must be 1–86400 seconds.")));
                }
            }
            "request_max_retries" | "stream_max_retries" => {
                let valid = value.as_i64().filter(|number| (0..=100).contains(number)).is_some() && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("{key} must be 0–100 retries.")));
                }
            }
            "stream_idle_timeout_ms" => {
                let valid = value
                    .as_i64()
                    .filter(|number| (1..=86_400_000).contains(number))
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("{key} must be 1–86400000 milliseconds.")));
                }
            }
            "unbounded_connection_retries" => {
                if !value.is_boolean() {
                    return Err(py_bad(format!("{key} must be true or false.")));
                }
            }
            _ => {
                let valid = value.as_str().map(|text| text.chars().count() <= 1000).unwrap_or(false);
                if !valid {
                    return Err(py_bad(format!("Invalid {key}.")));
                }
            }
        }
    }
    Ok(())
}

/// A ChatGPT plan token is only ever sent to OpenAI's own Responses endpoint. The advanced form writes `provider`,
/// `auth` and `api_base` independently, so validating each field in isolation is not enough: the combination must be
/// checked after the merge (before it is persisted into settings and copied into new sessions).
pub(crate) fn validate_chatgpt_endpoint(settings: &Map<String, Value>) -> Result<(), ActionError> {
    const OFFICIAL: &str = "https://api.openai.com/v1";
    let provider = settings
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses");
    let auth = settings
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    if provider != "openai-responses" || auth != "chatgpt" {
        return Ok(());
    }
    let base = settings
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(OFFICIAL)
        .trim_end_matches('/');
    if base != OFFICIAL.trim_end_matches('/') {
        return Err(py_bad(
            "ChatGPT sign-in (auth \"chatgpt\") can only use https://api.openai.com/v1; choose another auth mode for a custom endpoint.",
        ));
    }
    Ok(())
}

pub(crate) fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

// ---------------------------------------------------------------------------------------------------------------
// P9 `skill` (`workbench.Workbench._post`).

pub(crate) fn skill<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = params.body.get("name").and_then(Value::as_str).unwrap_or_default();
    let allowed = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-');
    let valid_name = !name.is_empty()
        && name.chars().count() <= 81
        && name
            .chars()
            .next()
            .map(|first| first.is_ascii_alphanumeric())
            .unwrap_or(false)
        && name.chars().all(allowed);
    if !valid_name {
        return Err(py_bad(
            "Use letters, numbers, dots, underscores or dashes for the skill name.",
        ));
    }
    let home = host.home();
    let root = home.join("skills");
    let path = inside(&root, name, false)?;
    if SafePath::resolve(&path).parent() != Some(SafePath::resolve(&root)) || path.is_symlink() {
        return Err(py_bad("Invalid skill folder."));
    }
    let target = path.join("SKILL.md");
    if target.is_symlink() {
        return Err(py_bad("A linked skill cannot be edited here."));
    }
    if py_truthy(params.body.get("remove")) {
        if !params.is_true("confirm") {
            return Err(py_bad("Confirm removal."));
        }
        std::fs::remove_file(&target).map_err(unexpected_io)?;
        return Ok(json!({"ok": true}));
    }
    let text = match params.body.get("text") {
        Some(Value::String(text)) if !text.is_empty() && text.len() <= 1_000_000 => text,
        _ => return Err(py_bad("Skill text is empty or too large.")),
    };
    if target.exists() && !params.is_true("replace") {
        return Err(ActionError::conflict("This skill exists. Confirm replacement."));
    }
    std::fs::create_dir_all(&path).map_err(unexpected_io)?;
    let temp = path.join(".SKILL.md.tmp");
    std::fs::write(&temp, text).map_err(unexpected_io)?;
    std::fs::rename(&temp, &target).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P10 `repair-config` (`workbench.Workbench._post`).

pub(crate) fn repair_config<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let home = host.home();
    if !params.is_true("confirm") || read_settings(&home).is_ok() {
        return Err(py_bad("Only an invalid config can be reset here."));
    }
    let path = home.join("config.json");
    let backup = home.join(format!("config.recovery-{}.json", now_ns()));
    std::fs::rename(&path, &backup).map_err(unexpected_io)?;
    write_settings(&home, &Map::new()).map_err(unexpected_io)?;
    Ok(json!({"backup": backup.to_string_lossy()}))
}

pub(crate) fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------------------------
// P11 `scripts` (`workbench.scripts`).

pub(crate) fn scripts<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let (_session, _cwd, project) = place(host, params)?;
    let Some(project) = project else {
        return Err(ActionError::conflict(
            "Project scripts belong to a project; this conversation has none.",
        ));
    };
    let items = save_scripts(&host.home(), &project, params.body.get("items"))?;
    Ok(json!({"items": items, "project": project}))
}

pub(crate) fn python_str_or_empty(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(value) if !py_truthy(Some(value)) => String::new(),
        Some(value) => py_str_value(value),
    }
}

pub(crate) fn save_scripts(home: &Path, project: &str, items: Option<&Value>) -> Result<Vec<Value>, ActionError> {
    let list = match items {
        Some(Value::Array(list)) if list.len() <= 30 => list,
        _ => return Err(py_bad("Save up to 30 scripts.")),
    };
    let mut clean = Vec::with_capacity(list.len());
    for item in list {
        let Some(item) = item.as_object() else {
            return Err(py_bad("Invalid script."));
        };
        let name = python_str_or_empty(item.get("name")).trim().to_string();
        let command = python_str_or_empty(item.get("command")).trim().to_string();
        let valid = !name.is_empty()
            && !command.is_empty()
            && name.chars().count() <= 60
            && command.chars().count() <= 4000
            && !command.contains('\n');
        if !valid {
            return Err(py_bad(
                "Each script needs a name (up to 60 characters) and one command line.",
            ));
        }
        clean.push(json!({
            "name": name,
            "command": command,
            "setup": py_truthy(item.get("setup")),
        }));
    }
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let mut settings = read_settings(home).map_err(ActionError::refused)?;
    let mut saved = match settings.get(k::PROJECT_SCRIPTS) {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    if clean.is_empty() {
        saved.remove(project);
    } else {
        saved.insert(project.to_string(), Value::Array(clean.clone()));
    }
    settings.insert("project_scripts".to_string(), Value::Object(saved));
    sync_connection(&mut settings);
    write_settings(home, &settings).map_err(unexpected_io)?;
    Ok(clean)
}
