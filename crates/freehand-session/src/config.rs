//! `session.new_config`: the `config.json` a session started now would get.
//!
//! Ported from `session.new_config` (0.1.3, which adds `service_tier` to the per-model defaults snapshot and fits
//! the reasoning effort to what the model's service publishes at the end). The order of the steps is a byte
//! contract: `docs/06-impl-session.md` §1.3 records the thirteen steps, their six order-sensitive points and the
//! baseline key order, and the tests in `tests/derived.rs` compare the whole object *and* its key order against
//! fixtures produced by the Python function.
//!
//! One difference, recorded in `docs/18` L-107:
//!
//! * A `model_options` value that is truthy but not an object crashes upstream (`model_changes` calls `.get` on a
//!   list); this port falls back to the no-options branch rather than panicking.
//!
//! (`load_settings` here delegates to [`crate::settings`], which does validate `compaction` like upstream's
//! `read_settings`; the earlier note about skipping that check was stale.)

use freehand_core::keys as k;

use std::path::Path;

use serde_json::{Map, Value};

use crate::models::{fit_effort, model_changes_with, model_efforts_with, models_cache};
use crate::presets;
use crate::py::{first_truthy, py_str, py_str_or_empty, truthy};
use crate::settings::{load_settings, PROVIDER_SETTINGS, USER_SETTINGS};

/// `DEFAULT_CONFIG["reasoning_effort"]` (`agent.DEFAULT_CONFIG`, value "high"), read from the core port so the two
/// cannot drift.
fn default_reasoning_effort() -> Value {
    freehand_core::default_config()
        .get("reasoning_effort")
        .cloned()
        .unwrap_or_else(|| Value::String("high".to_string()))
}

/// The overrides entry, or `Null`: `overrides.get(key)` on a missing dict.
fn override_value<'a>(overrides: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    overrides.and_then(|overrides| overrides.get(key))
}

/// `overrides.get(key) or default`, keeping Python's truthiness for the "explicit provider/model" checks.
fn override_truthy(overrides: Option<&Map<String, Value>>, key: &str) -> bool {
    override_value(overrides, key).is_some_and(truthy)
}

/// `session.new_config`, reading `config.json` and `models.json` from `$FREEHAND_HOME`.
pub fn new_config(cwd: &Path, interactive: bool, overrides: Option<&Map<String, Value>>) -> Map<String, Value> {
    new_config_with(cwd, interactive, overrides, &load_settings(), &models_cache())
}

/// `session.new_config(..., settings=…)` (0.2.2): build the config from *settings* already in memory, while the
/// model catalogue still comes from `models.json` as usual.
pub fn new_config_from_settings(
    cwd: &Path,
    interactive: bool,
    overrides: Option<&Map<String, Value>>,
    settings: &Map<String, Value>,
) -> Map<String, Value> {
    new_config_with(cwd, interactive, overrides, settings, &models_cache())
}

/// `session.create(..., config=…)` (0.2.2): the `config.json` a new session gets when the caller had already chosen
/// one (for example the web picker's connection and model before the worktree or scratch folder existed).
///
/// The folder the session really runs in (`cwd`) replaces `workdir`; `project_instructions` is filled with *trusted*
/// only when the supplied config lacks it, and a session without a project (`project` false) always has project
/// instructions off. *trusted* is whether the project folder is explicitly trusted (`trust(...) is True`).
pub fn create_config(
    cwd: &Path,
    interactive: bool,
    overrides: Option<&Map<String, Value>>,
    supplied: Option<&Map<String, Value>>,
    project: bool,
    trusted: bool,
) -> Map<String, Value> {
    let config = match supplied {
        Some(config) => config.clone(),
        None => new_config(cwd, interactive, overrides),
    };
    finish_create_config(cwd, config, project, trusted)
}

/// [`create_config`] with the settings and the model cache injected, so the path that builds the config is a pure
/// function of its inputs. It mirrors `session.create`'s config block over `new_config`.
pub fn create_config_with(
    cwd: &Path,
    interactive: bool,
    overrides: Option<&Map<String, Value>>,
    supplied: Option<&Map<String, Value>>,
    project: bool,
    trusted: bool,
    settings: &Map<String, Value>,
    cache: &Map<String, Value>,
) -> Map<String, Value> {
    let config = match supplied {
        Some(config) => config.clone(),
        None => new_config_with(cwd, interactive, overrides, settings, cache),
    };
    finish_create_config(cwd, config, project, trusted)
}

fn finish_create_config(
    cwd: &Path,
    mut config: Map<String, Value>,
    project: bool,
    trusted: bool,
) -> Map<String, Value> {
    // `config = dict(config, workdir=str(cwd))`: the worktree or scratch folder now exists.
    config.insert("workdir".to_string(), Value::String(cwd.to_string_lossy().into_owned()));
    if !project {
        config.insert("project_instructions".to_string(), Value::Bool(false));
    } else {
        config
            .entry("project_instructions".to_string())
            .or_insert(Value::Bool(trusted));
    }
    config
}

/// [`new_config`] with the settings and the model cache injected, so the result is a pure function of its inputs.
pub fn new_config_with(
    cwd: &Path,
    interactive: bool,
    overrides: Option<&Map<String, Value>>,
    settings: &Map<String, Value>,
    cache: &Map<String, Value>,
) -> Map<String, Value> {
    // (1) `session.gateway`: a gateway only counts when it is an object with a non-empty `api_base`.
    let mut gateway = settings
        .get("gateway")
        .and_then(Value::as_object)
        .filter(|gateway| gateway.get("api_base").is_some_and(truthy))
        .cloned();
    // (2) `session.gateway`: an explicit `--provider` names another connection, never the gateway's.
    if override_truthy(overrides, "provider") {
        gateway = None;
    }
    // (3) `session.gateway`: the route's model candidates are the override, the settings, the built-in default.
    let route = gateway.as_ref().map(|gateway| {
        let model = py_str(&first_truthy(vec![
            override_value(overrides, "model").cloned().unwrap_or(Value::Null),
            settings.get(k::MODEL).cloned().unwrap_or(Value::Null),
            Value::String(presets::DEFAULT_MODEL.to_string()),
        ]));
        let mut route = Map::new();
        route.insert("model".to_string(), Value::String(model.clone()));
        route.extend(gateway_route(&model, gateway));
        route
    });
    // (4) `session.credentials_problem`: the route's provider wins, then `--provider`, then settings, then Responses.
    let name = py_str(&first_truthy(vec![
        route
            .as_ref()
            .and_then(|route| route.get("provider"))
            .cloned()
            .unwrap_or(Value::Null),
        override_value(overrides, "provider").cloned().unwrap_or(Value::Null),
        settings.get(k::PROVIDER).cloned().unwrap_or(Value::Null),
        Value::String(presets::RESPONSES.to_string()),
    ]));
    // (5) `session.credentials_problem`: these keys and their order are the config.json skeleton.
    let mut config = Map::new();
    config.insert("provider".to_string(), Value::String(name.clone()));
    config.insert("model".to_string(), presets::default_model(&name));
    config.insert("reasoning_effort".to_string(), default_reasoning_effort());
    config.insert("workdir".to_string(), Value::String(cwd.to_string_lossy().into_owned()));
    config.insert("auth".to_string(), Value::String("auto".to_string()));
    config.insert("api_key_env".to_string(), Value::Null);
    config.insert("retry_budget_s".to_string(), Value::Null);
    // A provider with a default address gets one; Chat's is empty, so a Chat session has no `api_base` key.
    let api_base = presets::provider_api_base(&name);
    if !api_base.is_empty() {
        config.insert("api_base".to_string(), Value::String(api_base.to_string()));
    }
    // (6) `session.credentials_problem`: whether the settings describe the same connection as this session.
    let settings_provider = py_str(&first_truthy(vec![
        settings.get(k::PROVIDER).cloned().unwrap_or(Value::Null),
        Value::String(presets::RESPONSES.to_string()),
    ]));
    let same = route.is_some() || settings_provider == name;
    // (7) `session.credentials_problem`: settings in *their* insertion order; a changed provider skips the provider-level keys.
    for (key, value) in settings {
        if USER_SETTINGS.contains(&key.as_str()) && (same || !PROVIDER_SETTINGS.contains(&key.as_str())) {
            config.insert(key.clone(), value.clone());
        }
    }
    // (8) `session.credentials_problem`: the route overwrites what the settings said about the connection, keeping key positions.
    if let Some(route) = &route {
        for (key, value) in route {
            config.insert(key.clone(), value.clone());
        }
    }
    // (9) `session.credentials_problem`: an interactive session has no turn cap and shows progress unless told not to.
    if interactive {
        config.insert("max_turns".to_string(), Value::Null);
        config.insert("reasoning_summary".to_string(), Value::String("auto".to_string()));
        config
            .entry("progress_updates".to_string())
            .or_insert(Value::Bool(true));
    }
    // (10) `session.gateway`: the gateway it used, its connection, and the per-model defaults snapshot -- taken
    // *before* the overrides land, because it records what the connection had, not what this run asks for.
    config.insert("gateway".to_string(), gateway.map(Value::Object).unwrap_or(Value::Null));
    config.insert(
        "connection_id".to_string(),
        settings
            .get("active_connection")
            .filter(|value| truthy(value))
            .cloned()
            .unwrap_or_else(|| Value::String("current".to_string())),
    );
    let mut defaults = Map::new();
    for key in [
        "reasoning_effort",
        "context_window",
        "max_output_tokens",
        "image_max_bytes",
        "request_extra",
        "service_tier",
    ] {
        // Python's `(overrides or {}).get(k, config.get(k))`: a missing override falls back, an explicit null does not.
        let value = match override_value(overrides, key) {
            Some(value) => value.clone(),
            None => config.get(key).cloned().unwrap_or(Value::Null),
        };
        defaults.insert(key.to_string(), value);
    }
    config.insert("model_defaults".to_string(), Value::Object(defaults));
    // (11) `session.context_window`: `model_changes` may add context_window/max_output_tokens/request_extra/
    // service_tier and may fit the reasoning effort.
    let model = py_str_or_empty(&first_truthy(vec![
        override_value(overrides, "model").cloned().unwrap_or(Value::Null),
        config.get(k::MODEL).cloned().unwrap_or(Value::Null),
        Value::String(String::new()),
    ]));
    for (key, value) in model_changes_with(&config, &model, cache) {
        config.insert(key, value);
    }
    // (12) `session.refresh_models`: the command line has the last word.
    if let Some(overrides) = overrides {
        for (key, value) in overrides {
            config.insert(key.clone(), value.clone());
        }
    }
    // (13) `session.refresh_models`: a window known for the model, unless something above already set one.
    let fallback = match config.get(k::MODEL) {
        Some(model) if truthy(model) => {
            // `new_config_with` promises to be a pure function of its inputs: an injected cache without a
            // `models` bucket means "no cache", not "read the person's models.json". Passing `None` here made the
            // result depend on `$FREEHAND_HOME/models.json`, which is exactly what a pure function must not do.
            let empty = Map::new();
            let models = cache.get("models").and_then(Value::as_object).unwrap_or(&empty);
            crate::models::context_window_with(&py_str(model), Some(models))
                .map(Value::from)
                .unwrap_or(Value::Null)
        }
        _ => Value::Null,
    };
    config.entry("context_window".to_string()).or_insert(fallback);
    // (14) `session.new_config`: the effort has to be one this model's service publishes. A long-running mode is
    // not refitted (`session.new_config`, 0.2.0).
    let effort = config.get(k::REASONING_EFFORT).cloned().unwrap_or(Value::Null);
    if effort.as_str() != Some("persistent") {
        let fitted = fit_effort(&effort, &model_efforts_with(&config, None, cache));
        config.insert("reasoning_effort".to_string(), fitted);
    }
    // (15) `session.new_config`: last, once the address is settled — the provider's own key only goes to its own address.
    let provider_name = config
        .get("provider")
        .map(py_str)
        .unwrap_or_else(|| presets::RESPONSES.to_string());
    let env = presets::key_env(&config, &provider_name);
    config.insert("api_key_env".to_string(), env.map(Value::String).unwrap_or(Value::Null));
    config
}

/// `session.gateway_route`: the API a model name picks through one gateway, and the address
/// that API wants. The key order is a byte contract.
fn gateway_route(model: &str, gateway: &Map<String, Value>) -> Map<String, Value> {
    let base = gateway
        .get("api_base")
        .map(py_str)
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    let mut route = Map::new();
    route.insert(
        "api_key_env".to_string(),
        gateway.get("api_key_env").cloned().unwrap_or(Value::Null),
    );
    route.insert("auth".to_string(), Value::String("api_key".to_string()));
    route.insert(
        "accounts".to_string(),
        gateway.get("accounts").cloned().unwrap_or(Value::Null),
    );
    if model.contains("claude-") {
        // The Messages API takes the base without `/v1` (the SDK adds it), or an explicit `anthropic_api_base`.
        let named = gateway.get("anthropic_api_base").filter(|value| truthy(value)).cloned();
        let api_base = named.unwrap_or_else(|| {
            Value::String(match base.strip_suffix("/v1") {
                Some(stripped) => stripped.to_string(),
                None => base.clone(),
            })
        });
        let mut out = Map::new();
        out.insert("provider".to_string(), Value::String(presets::ANTHROPIC.to_string()));
        out.extend(route);
        out.insert("api_base".to_string(), api_base);
        out
    } else if model.contains("gemini-") {
        // Some gateways serve Gemini only through Chat Completions.
        let mut out = Map::new();
        out.insert("provider".to_string(), Value::String(presets::CHAT.to_string()));
        out.insert("api_base".to_string(), Value::String(base));
        out.extend(route);
        out
    } else {
        let mut out = Map::new();
        out.insert("provider".to_string(), Value::String(presets::RESPONSES.to_string()));
        out.insert("api_base".to_string(), Value::String(base));
        out.extend(route);
        out
    }
}
