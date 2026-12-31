//! Settings validation and session-config helpers (`configure`, `session.model_changes`, `Hub.folder`).

use super::*;

/// `configure`'s validators, in the source's order (`control.Controller.configure`). The messages are shown to the person
/// who typed the value, so they are verbatim.
///
/// The reasoning effort's own check is not here: it depends on the model and its service (`control.Controller.configure`), so
/// [`Controller::configure`] makes it where the config and the pending model are both known.
pub(super) fn validate_setting(key: &str, value: Value) -> Result<Value, RouteError> {
    if key == "progress_updates" || key == "request_user_input" || key == "next_question" {
        if !matches!(value, Value::Bool(_)) {
            return Err(control_error(format!("{key} must be true or false.")));
        }
    } else if key == "compaction" {
        return validate_compaction(&value).map_err(control_error);
    } else if !matches!(key, "model" | "reasoning_effort")
        || !value.as_str().map(|text| !text.is_empty()).unwrap_or(false)
    {
        return Err(control_error(format!("{key} cannot be set here.")));
    }
    Ok(value)
}

/// `ui.effort_label`: "none" is thinking off, and a model that only turns thinking on or off
/// calls its high level "on".
pub(super) fn effort_label(effort: &str, offered: &[String]) -> String {
    if effort == "none" {
        return "off".to_string();
    }
    if offered == ["none", "high"] && effort == "high" {
        return "on".to_string();
    }
    effort.to_string()
}

/// `ui.efforts_text`: "low, medium or high".
pub(super) fn efforts_text(offered: &[String]) -> String {
    let names: Vec<String> = offered.iter().map(|level| effort_label(level, offered)).collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}

/// `compaction.validate`, including its four messages. `None` is `{}`: the runtime's whole
/// schema was ported (`freehand_agent::compaction`), so the "not validated here" note in [`read_settings`] no longer
/// applies to this route.
pub(super) fn validate_compaction(value: &Value) -> Result<Value, String> {
    let Some(object) = value.as_object() else {
        if value.is_null() {
            return Ok(json!({}));
        }
        return Err("compaction must be a JSON object".to_string());
    };
    let defaults = freehand_core::config::compaction_defaults();
    let known: HashSet<&str> = defaults
        .as_object()
        .map(|map| map.keys().map(String::as_str).collect())
        .unwrap_or_default();
    if object
        .keys()
        .any(|key| !known.contains(key.as_str()) && key != "model_overrides")
    {
        return Err("unknown compaction setting".to_string());
    }
    if object.get("enabled").is_some_and(|flag| !flag.is_boolean()) {
        return Err("compaction.enabled must be true or false".to_string());
    }
    check_budgets(object)?;
    // `value.get("model_overrides", {})`: absent is an empty object, not an error.
    let empty = Value::Object(Map::new());
    let overrides = object.get("model_overrides").unwrap_or(&empty);
    let Some(overrides) = overrides.as_object() else {
        return Err("compaction.model_overrides must be an object".to_string());
    };
    for (key, entry) in overrides {
        let Some(entry) = entry.as_object() else {
            return Err("compaction.model_overrides uses provider/model keys and object values".to_string());
        };
        if !key.contains('/') {
            return Err("compaction.model_overrides uses provider/model keys and object values".to_string());
        }
        if entry.keys().any(|name| {
            !matches!(
                name.as_str(),
                "threshold_tokens" | "reserve_tokens" | "keep_recent_tokens"
            )
        }) {
            return Err("model compaction overrides only accept token budgets".to_string());
        }
        check_budgets(entry)?;
    }
    Ok(value.clone())
}

/// `compaction.validate`'s inner `budgets()`.
pub(super) fn check_budgets(object: &Map<String, Value>) -> Result<(), String> {
    for key in ["threshold_tokens", "reserve_tokens", "keep_recent_tokens"] {
        let Some(number) = object.get(key) else {
            continue;
        };
        if key == "threshold_tokens" && number.is_null() {
            continue;
        }
        let ok = number
            .as_i64()
            .map(|n| {
                let low = if key == "threshold_tokens" { 1 } else { 0 };
                n >= low && n < (1i64 << 53)
            })
            .unwrap_or(false);
        if !ok {
            let label = if key == "threshold_tokens" {
                "positive"
            } else {
                "non-negative"
            };
            return Err(format!("compaction.{key} must be a {label} safe integer"));
        }
    }
    Ok(())
}

/// `session.gateway_route`: the provider settings a model name picks through a gateway.
pub(super) fn gateway_route(model: &str, gateway: &Map<String, Value>) -> Map<String, Value> {
    let base = gateway
        .get("api_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let mut route = Map::new();
    route.insert(
        "api_key_env".to_string(),
        gateway.get("api_key_env").cloned().unwrap_or(Value::Null),
    );
    route.insert("auth".to_string(), json!("api_key"));
    route.insert(
        "accounts".to_string(),
        gateway.get("accounts").cloned().unwrap_or(Value::Null),
    );
    let (provider, api_base) = if model.contains("claude-") {
        let strip = |text: &str| {
            text.strip_suffix("/v1")
                .unwrap_or(text)
                .trim_end_matches('/')
                .to_string()
        };
        let named = gateway
            .get("anthropic_api_base")
            .and_then(Value::as_str)
            .map(str::to_string);
        ("anthropic", named.unwrap_or_else(|| strip(&base)))
    } else if model.contains("gemini-") {
        ("openai-chat", base)
    } else {
        ("openai-responses", base)
    };
    route.insert("provider".to_string(), json!(provider));
    route.insert("api_base".to_string(), json!(api_base));
    route
}

/// `session.model_changes`.
///
/// **Difference from the source**: the last fallback is this session's own `context_window` instead of a catalog
/// lookup (`session.context_window`), because the model catalog is not ported into this crate.
pub(super) fn model_changes(config: &Map<String, Value>, model: &str) -> Map<String, Value> {
    let mut changed = Map::new();
    let options = config
        .get("model_options")
        .and_then(Value::as_object)
        .filter(|options| !options.is_empty());
    let Some(options) = options else {
        let window = config
            .get("model_defaults")
            .and_then(|defaults| defaults.get("context_window"))
            .filter(|window| truthy(Some(window)))
            .or_else(|| config.get(k::CONTEXT_WINDOW))
            .cloned()
            .unwrap_or(Value::Null);
        changed.insert("context_window".to_string(), window);
        return changed;
    };
    let defaults = config
        .get("model_defaults")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in ["context_window", "max_output_tokens", "request_extra"] {
        changed.insert(key.to_string(), defaults.get(key).cloned().unwrap_or(Value::Null));
    }
    changed.insert(
        "reasoning_effort".to_string(),
        defaults
            .get("reasoning_effort")
            .cloned()
            .unwrap_or_else(|| json!(DEFAULT_EFFORT)),
    );
    if let Some(entry) = options.get(model).and_then(Value::as_object) {
        for (key, value) in entry {
            if !value.is_null() {
                changed.insert(key.clone(), value.clone());
            }
        }
    }
    if !changed
        .get("context_window")
        .map(|window| truthy(Some(window)))
        .unwrap_or(false)
    {
        changed.insert(
            "context_window".to_string(),
            config.get(k::CONTEXT_WINDOW).cloned().unwrap_or(Value::Null),
        );
    }
    changed
}

/// `session.save_session_setting`: a model picked in an older connection must not overwrite a
/// different new-session default. `connections.identity` is ported as [`setting_identity`].
pub(super) fn save_session_setting(path: &Path, config: &Value, key: &str, value: Value) -> Result<(), RouteError> {
    let mut data = read_settings(Some(path))?;
    let active = data
        .get("active_connection")
        .filter(|active| truthy(Some(active)))
        .cloned();
    if active.is_some() && get_or_null(config, "connection_id") != active.unwrap_or(Value::Null) {
        return Ok(());
    }
    let data_gateway = get_or_null(&Value::Object(data.clone()), "gateway");
    if get_or_null(config, "gateway") != data_gateway {
        return Ok(());
    }
    if !truthy(Some(&get_or_null(config, "gateway"))) {
        let settings = Value::Object(data.clone());
        if setting_identity(config) != setting_identity(&settings) {
            return Ok(());
        }
    }
    data.insert(key.to_string(), value);
    write_settings(path, &data)
}

pub(super) fn get_or_null(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

/// `connections.identity`: the five fields that say which connection a config names.
pub(super) fn setting_identity(config: &Value) -> (String, String, String, String, Value) {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_PROVIDER)
        .to_string();
    let provider = freehand_providers::provider::Provider::parse(&name)
        .unwrap_or(freehand_providers::provider::Provider::Responses);
    let default_base = provider.api_base().trim_end_matches('/').to_string();
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(&default_base)
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto")
        .to_string();
    if mode == "auto" && (name != DEFAULT_PROVIDER || base != default_base) {
        mode = "api_key".to_string();
    }
    let env = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(provider.api_key_env())
        .to_string();
    (name, base, env, mode, get_or_null(config, "gateway"))
}

/// `Hub.ready` (`server.Hub.ready`): whether a new session has something to sign its calls with.
pub(super) fn ready(hub: &Hub, settings: &Map<String, Value>, fresh: &Map<String, Value>) -> bool {
    if truthy(settings.get(k::GATEWAY)) {
        return true;
    }
    // `session.credentials_problem`'s Copilot arm is `copilot.ready()`, and
    // `connections.credential`'s is the same answer, so the two upstream branches below
    // collapse into one question here: is the official runtime signed in under this hub's home?
    let provider = fresh
        .get("provider")
        .or_else(|| settings.get(k::PROVIDER))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty());
    if provider == Some(COPILOT) {
        return freehand_core::copilot::ready(&hub.freehand_home());
    }
    // `Hub::auth_json` is `None` for the real home; tests inject a file of their own.
    let auth_json = hub.auth_json.clone().unwrap_or_else(freehand_session::paths::auth_json);
    if truthy(settings.get(k::ACTIVE_CONNECTION)) {
        // Upstream asks `connections.credential(settings)["ready"]`. The active profile's key is the one the
        // environment or the same `auth.json` carries, which `credentials_problem` checks below.
        return credentials_problem(fresh, &auth_json).is_none();
    }
    let checked = fresh
        .iter()
        .filter(|(key, _)| matches!(key.as_str(), "provider" | "api_base" | "api_key_env" | "auth") && !key.is_empty())
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect::<Map<_, _>>();
    credentials_problem(&checked, &auth_json).is_none()
}

/// The `config.json` a session started in *cwd* now would get (`session.context_window`), cut to the keys this slice
/// reads back (`model`, `reasoning_effort`, `provider`, `context_window`, `project_instructions`).
/// `session.new_config(cwd, interactive=True)` (`session.context_window`) followed by `session.create`'s
/// `config.setdefault("project_instructions", …)`.
///
/// This delegates to [`freehand_session::config::new_config_with`] rather than building the skeleton here. The
/// previous hand-written version hard-coded `auth: "auto"` and `api_key_env: "OPENAI_API_KEY"` and never copied
/// `api_base`, so a session created through the web/desktop path lost the active connection's address: its first turn
/// answered `HTTP 400: openai-chat needs api_base`. The session crate's builder has the `same` gate (`session.credentials_problem`)
/// and inherits the provider settings in the settings' own order.
pub fn new_config(cwd: &Path, settings: &Map<String, Value>, project_instructions: bool) -> Value {
    let cache = freehand_session::models::models_cache_under(&freehand_session::paths::home());
    let mut config = freehand_session::config::new_config_with(cwd, true, None, settings, &cache);
    config
        .entry("project_instructions".to_string())
        .or_insert(Value::Bool(project_instructions));
    Value::Object(config)
}

/// `Hub.folder` (`server.Hub.folder`): an existing folder, resolved; the two 400s name the path as it was given.
pub fn folder(hub: &Hub, raw: Option<&str>) -> Result<PathBuf, RouteError> {
    let expanded = match raw.filter(|text| !text.is_empty()) {
        Some(text) => expand_user(text, &home_dir()),
        None => hub.cwd.clone(),
    };
    let shown = expanded.to_string_lossy().into_owned();
    if !expanded.exists() {
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            format!("{shown} does not exist."),
        ));
    }
    if !expanded.is_dir() {
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            format!("{shown} is not a folder."),
        ));
    }
    Ok(resolve_path(&expanded))
}

/// `Hub.location` (`server.Hub.location`): No project is an explicit choice, distinct from an omitted `cwd`.
pub fn location(hub: &Hub, no_project: bool, body: &Map<String, Value>) -> Result<Option<PathBuf>, RouteError> {
    if no_project || (body.contains_key("project") && body.get("project") == Some(&Value::Null)) {
        return Ok(None);
    }
    let raw = body.get("cwd").and_then(Value::as_str);
    folder(hub, raw).map(Some)
}
