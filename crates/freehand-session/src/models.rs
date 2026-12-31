//! The model-derived layer: `models.json` (what a service or the catalogue said about a model), the reasoning
//! efforts a model offers, the effort fitting, context windows and the cache merges of `refresh_models` /
//! `sync_catalog`.
//!
//! Ported from `session.model_metadata` (`model_efforts`, `fit_effort`, `model_changes`), `session.context_window`
//! (`models_cache`, `refresh_models`, `sync_catalog`, `models_stale`, `context_window`, `model_metadata`) and
//! `modelmetadata.py` (through `freehand_core::modelmetadata`, which is already a one-to-one port and carries the
//! bundled `model-metadata.json`).
//!
//! **Network boundary.** `session.refresh_models` and `session.sync_catalog` also perform the HTTP request
//! (`auth.get_json` / the Anthropic SDK). `freehand-session` has no HTTP dependency and must not grow one, so only
//! the pure halves live here: [`refreshed_models`] turns the JSON body into the model list, [`merge_refreshed_models`]
//! writes the cache shape, [`catalog_updates`] turns the catalogue into the per-model updates, and
//! [`merge_catalog_cache`] produces the `models.json` body. The caller (CLI/server) does the request and then calls
//! [`write_models_cache_under`].
//!
//! Python's `or` chains are copied with truthiness, not `Option`: a cached `context_window: 0` is skipped, an
//! effort of `""` means "cannot be set" and is *not* the same as `None` ("unknown").

use freehand_core::keys as k;

mod persistent;
use persistent::supports_persistent;

#[cfg(test)]
use std::fs;

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_core::modelmetadata;
use serde_json::{json, Map, Value};

use crate::paths;
use crate::presets::DEFAULT_CATALOG_URL;
use crate::py::{first_truthy, py_str, py_str_or_empty, truthy};
use crate::store;

/// `session.MODELS_TTL_S`.
pub const MODELS_TTL_S: f64 = 24.0 * 3600.0;

/// `session.CONTEXT_WINDOWS`: the documented windows `GET /v1/models` may omit.
///
/// The cache in `models.json` is preferred; this table is the second and third fallback in [`context_window`].
pub const CONTEXT_WINDOWS: [(&str, i64); 61] = [
    ("gpt-6.2-astra", 1050000),
    ("gpt-6.2-sol", 1050000),
    ("gpt-6.1-terra", 1050000),
    ("gpt-6.1-sol", 500000),
    ("gpt-6-astra", 272000),
    ("gpt-6-sol", 272000),
    ("gpt-6-luna", 272000),
    ("gpt-5.6-sol", 272000),
    ("gpt-5.6-terra", 272000),
    ("gpt-5.6-luna", 272000),
    ("claude-fable-5-2", 1000000),
    ("claude-fable-5-1", 1000000),
    ("claude-fable-5", 1000000),
    ("claude-opus-5-5", 1000000),
    ("claude-opus-5", 1000000),
    ("claude-opus-4-8", 1000000),
    ("claude-opus-4-7", 1000000),
    ("claude-opus-4-6", 1000000),
    ("claude-sonnet-4-6", 1000000),
    ("claude-sonnet-5-5", 1000000),
    ("claude-sonnet-5", 1000000),
    ("claude-haiku-5-5", 1000000),
    ("claude-haiku-4-5", 200000),
    ("claude-sonnet-4-5", 200000),
    ("claude-opus-4-5", 200000),
    ("gemini-4-neon", 1048576),
    ("gemini-4-hydrogen", 1048576),
    ("gemini-4-carbon", 1048576),
    ("gemini-4-argon", 1048576),
    ("gemini-3.8-flash", 1048576),
    ("gemini-3.1-pro-preview", 1048576),
    ("gemini-2.5-pro", 1048576),
    ("gemini-2.5-flash", 1048576),
    ("deepseek-v4-pro", 1048576),
    ("deepseek-v4.1-flash", 1048576),
    ("deepseek-v4-flash", 1048576),
    ("deepseek-chat", 128000),
    ("deepseek-reasoner", 128000),
    ("kimi-k3.1-pro", 1048576),
    ("kimi-k3", 1048576),
    ("kimi-k2.7-code", 262144),
    ("kimi-k2.6", 262144),
    ("qwen4-max", 1000000),
    ("qwen3.8-max", 1000000),
    ("qwen3.8-flash", 1000000),
    ("glm-5.3", 1048576),
    ("glm-5.3-flash", 1048576),
    ("glm-5", 200000),
    ("glm-4.7", 200000),
    ("MiniMax-M3", 1000000),
    ("MiniMax-M3.1-Flash", 1048576),
    ("minimax-m3", 1000000),
    ("minimax-m3.1-flash", 1048576),
    ("mistral-large-4", 1048576),
    ("mistral-large-4-0", 1048576),
    ("devstral-2512", 262144),
    ("gpt-oss-120b", 131072),
    ("grok-4.7", 500000),
    ("grok-4.6", 500000),
    ("grok-4.5", 500000),
    ("grok-4", 256000),
];

fn table_window(model: &str) -> Option<i64> {
    CONTEXT_WINDOWS
        .iter()
        .find(|(name, _)| *name == model)
        .map(|(_, window)| *window)
}

/// `session.models_cache`: the `models.json` body, `{}` when the file is missing, unreadable
/// or not a JSON object.
pub fn models_cache() -> Map<String, Value> {
    models_cache_under(&paths::home())
}

/// Process-wide snapshot of the last `models.json` read: `(path, stamp, data)`.
///
/// 0.2.1 (`session._models_at` / `_stamp`): the catalogue is multi-megabyte once synced, and several views
/// (creation, history, the greeting) read it on every request. A changed length or mtime/ctime rebuilds it;
/// otherwise the cleaned snapshot is reused, including the `efforts` table `clean_efforts` produces.
type ModelsSnapshot = (std::path::PathBuf, crate::stamp::FileStamp, Map<String, Value>);
static MODELS_SNAPSHOT: std::sync::OnceLock<std::sync::Mutex<Option<ModelsSnapshot>>> = std::sync::OnceLock::new();

/// `session._read_models`: the raw `models.json` body without the cleaned `efforts` table and without touching the
/// read-only catalogue snapshot `models_cache` hands out.
///
/// 0.2.1: `refresh_models` and `sync_catalog` merge into *their own* copy read through this function, under the
/// settings lock; editing the cached snapshot in place would race every reader holding the old object.
pub fn read_models_under(home: &Path) -> Map<String, Value> {
    read_models_at(&paths::models_json_under(home))
}

/// [`read_models_under`] for the machine's own `$FREEHAND_HOME`.
pub fn read_models() -> Map<String, Value> {
    read_models_under(&paths::home())
}

fn read_models_at(path: &Path) -> Map<String, Value> {
    let Ok(text) = freehand_core::fsutil::read_text(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(data)) => data,
        _ => Map::new(),
    }
}

/// `session._models_at`: read once per `(path, stamp)` and clean the `efforts` table on the way in.
fn models_at(path: &Path) -> Map<String, Value> {
    let mut data = read_models_at(path);
    if data.contains_key("efforts") {
        let cleaned = modelmetadata::clean_efforts(data.get("efforts"));
        data.insert("efforts".to_string(), Value::Object(cleaned));
    }
    data
}

pub fn models_cache_under(home: &Path) -> Map<String, Value> {
    let path = paths::models_json_under(home);
    let Some(stamp) = crate::stamp::file_stamp(&path) else {
        return Map::new();
    };
    let snapshot = MODELS_SNAPSHOT.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = snapshot.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((cached_path, cached_stamp, cached)) = guard.as_ref() {
        if cached_path == &path && cached_stamp == &stamp {
            return cached.clone();
        }
    }
    let data = models_at(&path);
    *guard = Some((path, stamp, data.clone()));
    data
}

/// Write `models.json` the way `session._atomic_write_json` does (`indent=1`, `ensure_ascii=False`, trailing
/// newline, through a sibling `.tmp` then `os.replace`). The caller holds the settings lock where upstream does.
pub fn write_models_cache(cache: &Value) -> io::Result<()> {
    write_models_cache_under(&paths::home(), cache)
}

pub fn write_models_cache_under(home: &Path, cache: &Value) -> io::Result<()> {
    store::atomic_write_json(&paths::models_json_under(home), cache)
}

/// The `models` bucket of a cache as a map (`cache.get("models") or {}`); a non-object bucket reads as empty.
fn models_bucket(cache: &Map<String, Value>) -> Map<String, Value> {
    cache
        .get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// One cached model entry (`known.get(model)`), or `None`.
fn cached_entry(model: &str, cache: Option<&Map<String, Value>>) -> Option<Value> {
    match cache {
        Some(models) => models.get(model).cloned(),
        None => models_cache()
            .get("models")
            .and_then(Value::as_object)
            .and_then(|models| models.get(model))
            .cloned(),
    }
}

/// `session.models_stale`: the cache is older than a day (or missing).
pub fn models_stale() -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    models_stale_with(&models_cache(), now)
}

pub fn models_stale_with(cache: &Map<String, Value>, now: f64) -> bool {
    // `float(models_cache().get("fetched") or 0)`: a non-number would raise upstream; a corrupt cache reads as 0
    // here (a recorded difference, it only makes the cache look staler).
    let fetched = cache
        .get("fetched")
        .and_then(|value| match value {
            Value::Number(number) => number.as_f64(),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
            _ => None,
        })
        .unwrap_or(0.0);
    now - fetched > MODELS_TTL_S
}

/// `session.synced_efforts` (0.2.1): the levels a catalog sync stored, validated once per version of the catalogue
/// (the cleaning happens in [`models_cache_under`], so this only hands out the cached table).
pub fn synced_efforts() -> Map<String, Value> {
    synced_efforts_with(&models_cache())
}

/// [`synced_efforts`] over a cache the caller already read.
pub fn synced_efforts_with(cache: &Map<String, Value>) -> Map<String, Value> {
    cache
        .get("efforts")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// `session.model_efforts`: the reasoning efforts to offer for *model* (default: the
/// config's model) at the config's service -- those the service publishes, `[]` when it cannot be set, and every
/// level but "none" when nothing is known (a gateway, say).
pub fn model_efforts(config: &Map<String, Value>) -> Vec<String> {
    model_efforts_with(config, None, &models_cache())
}

pub fn model_efforts_with(config: &Map<String, Value>, model: Option<&str>, cache: &Map<String, Value>) -> Vec<String> {
    // `str(model if model is not None else config.get(k::MODEL) or "")`
    let name = match model {
        Some(model) => model.to_string(),
        None => config.get(k::MODEL).map(py_str_or_empty).unwrap_or_default(),
    };
    let cached = modelmetadata::clean_efforts(cache.get("efforts"));
    let bundled = modelmetadata::bundled_efforts();
    let api_base = config.get(k::API_BASE).map(py_str_or_empty).unwrap_or_default();
    let found = modelmetadata::efforts(&[&cached, bundled], Some(api_base.as_str()), &name);
    let mut levels: Vec<String> = found.unwrap_or_else(|| {
        modelmetadata::DEFAULT_EFFORTS
            .iter()
            .map(|level| (*level).to_string())
            .collect()
    });
    if supports_persistent(config, &name) {
        levels.push("persistent".to_string());
    }
    levels
}

/// `model_efforts_with` for every model of a list, with the two lookup tables built **once**.
///
/// `models_reply` (`GET /api/models`) asks for the levels of every offered model. Calling
/// [`model_efforts_with`] per model re-cleaned the whole `efforts` cache and re-read the bundled table every
/// time, which is O(models × efforts) — on a synced catalogue (thousands of models) that made the first paint
/// take tens of seconds. The result is per model identical to `model_efforts_with(config, Some(name), cache)`;
/// only the shared tables are hoisted out of the loop.
pub fn model_efforts_for(
    config: &Map<String, Value>,
    models: &[String],
    cache: &Map<String, Value>,
) -> Map<String, Value> {
    let cached = modelmetadata::clean_efforts(cache.get("efforts"));
    let bundled = modelmetadata::bundled_efforts();
    let api_base = config.get(k::API_BASE).map(py_str_or_empty).unwrap_or_default();
    let mut efforts = Map::new();
    for name in models {
        let found = modelmetadata::efforts(&[&cached, bundled], Some(api_base.as_str()), name);
        let mut levels: Vec<String> = found.unwrap_or_else(|| {
            modelmetadata::DEFAULT_EFFORTS
                .iter()
                .map(|level| (*level).to_string())
                .collect()
        });
        if supports_persistent(config, name) {
            levels.push("persistent".to_string());
        }
        efforts.insert(name.clone(), json!(levels));
    }
    efforts
}

/// `session.fit_effort`: the offered level nearest to *effort*, a higher one on a tie;
/// thinking is never turned off in its place.
///
/// Returns the input unchanged (including a non-string or `null`) when nothing constrains it.
pub fn fit_effort(effort: &Value, efforts: &[String]) -> Value {
    if efforts.is_empty() {
        return effort.clone();
    }
    if let Some(text) = effort.as_str() {
        if efforts.iter().any(|level| level == text) {
            return effort.clone();
        }
    }
    let levels = modelmetadata::LEVELS;
    let index = |level: &str| levels.iter().position(|known| *known == level);
    // `levels.index(DEFAULT_CONFIG["reasoning_effort"])`, whose value is "high".
    let at = effort
        .as_str()
        .and_then(index)
        .unwrap_or_else(|| index("high").expect("LEVELS carries \"high\""));
    // A long-running mode is never a nearby level of fixed effort (`session.fit_effort`, 0.2.0).
    let choices: Vec<(&str, usize)> = efforts
        .iter()
        .filter(|level| !matches!(level.as_str(), "none" | "persistent"))
        .filter_map(|level| index(level).map(|position| (level.as_str(), position)))
        .collect();
    if choices.is_empty() {
        // Nothing fixed is on offer: thinking off if that is an option, else what was asked for.
        return if efforts.iter().any(|level| level == "none") {
            Value::String("none".to_string())
        } else {
            effort.clone()
        };
    }
    // `min(choices, key=lambda e: (abs(index - at), -index))`: nearest, a higher level on a tie.
    let (level, _) = choices
        .into_iter()
        .min_by_key(|(_, position)| (position.abs_diff(at), std::cmp::Reverse(*position)))
        .expect("choices is non-empty");
    Value::String(level.to_string())
}

/// `session.context_window`: the `models.json` cache first, then the table by exact name,
/// then by `base_model` and its lower-case spelling, then the bundled metadata for the model and its base.
///
/// The `cache` argument is upstream's: the `models` bucket of `models.json` (not the whole file). `None` reads the
/// file. `None` from the function means "not known", exactly like upstream.
pub fn context_window(model: &str) -> Option<i64> {
    context_window_with(model, None)
}

pub fn context_window_with(model: &str, cache: Option<&Map<String, Value>>) -> Option<i64> {
    let cached = cached_entry(model, cache)
        .map(|entry| modelmetadata::clean(&entry))
        .and_then(|entry| entry.get("context_window").and_then(Value::as_i64));
    let base = freehand_core::base_model(model);
    let from_metadata = |name: &str| {
        modelmetadata::lookup(name)
            .get("context_window")
            .and_then(Value::as_i64)
    };
    first_i64(vec![
        cached,
        table_window(model),
        table_window(&base),
        table_window(&base.to_lowercase()),
        from_metadata(model),
        from_metadata(&base),
    ])
}

fn first_i64(values: Vec<Option<i64>>) -> Option<i64> {
    values.into_iter().flatten().find(|value| *value != 0)
}

/// `session.model_metadata`: the bundled metadata for *model* (or its base), overlaid with
/// the cache entry and the resolved context window, filtered through `modelmetadata.clean`.
pub fn model_metadata(model: &str) -> Map<String, Value> {
    model_metadata_with(model, None)
}

pub fn model_metadata_with(model: &str, cache: Option<&Map<String, Value>>) -> Map<String, Value> {
    // Read `models.json` once and pass the `models` bucket down, exactly as upstream passes `known` to
    // `context_window` instead of letting it read the file again.
    let file_cache;
    let cache: Option<&Map<String, Value>> = match cache {
        Some(cache) => Some(cache),
        None => {
            file_cache = models_cache();
            file_cache.get("models").and_then(Value::as_object)
        }
    };
    let base = freehand_core::base_model(model);
    let mut metadata = {
        let own = modelmetadata::lookup(model);
        if own.is_empty() {
            modelmetadata::lookup(&base)
        } else {
            own
        }
    };
    if let Some(entry) = cached_entry(model, cache) {
        for (key, value) in modelmetadata::clean(&entry) {
            metadata.insert(key, value);
        }
    }
    if let Some(window) = context_window_with(model, cache).filter(|window| *window != 0) {
        metadata.insert("context_window".to_string(), Value::from(window));
    }
    modelmetadata::clean(&Value::Object(metadata))
}

/// `session.model_changes`: only explicitly configured per-model options override the
/// connection defaults. An effort the model does not take becomes the nearest one it does.
///
/// `cache` is the whole `models.json` body (`models` and `efforts` buckets), because both `context_window` and
/// `model_efforts` read from it; upstream re-reads the file at each of those call sites.
pub fn model_changes(config: &Map<String, Value>, model: &str) -> Map<String, Value> {
    model_changes_with(config, model, &models_cache())
}

pub fn model_changes_with(config: &Map<String, Value>, model: &str, cache: &Map<String, Value>) -> Map<String, Value> {
    // Copilot auto is a router, not the unrelated model named "auto" in a shared catalog (0.1.6).
    let routed = config.get(k::PROVIDER).and_then(Value::as_str) == Some("copilot") && model == "auto";
    let options = config
        .get("model_options")
        .filter(|value| truthy(value))
        .and_then(Value::as_object);
    let mut changed = Map::new();
    match options {
        None => {
            // `options = … or {}` in Python; a truthy non-object would crash there, and no writer produces one.
            let window = config
                .get("model_defaults")
                .and_then(Value::as_object)
                .and_then(|defaults| defaults.get("context_window"))
                .cloned()
                .unwrap_or(Value::Null);
            changed.insert(
                "context_window".to_string(),
                if routed {
                    window
                } else {
                    first_truthy(vec![window, ctx_or_null(model, cache)])
                },
            );
        }
        Some(options) => {
            let defaults = config.get(k::MODEL_DEFAULTS).and_then(Value::as_object);
            for key in [
                "context_window",
                "max_output_tokens",
                "image_max_bytes",
                "request_extra",
                "service_tier",
            ] {
                changed.insert(
                    key.to_string(),
                    defaults
                        .and_then(|defaults| defaults.get(key))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
            }
            changed.insert(
                "reasoning_effort".to_string(),
                defaults
                    .and_then(|defaults| defaults.get("reasoning_effort"))
                    .cloned()
                    .unwrap_or_else(|| Value::String("high".to_string())),
            );
            if let Some(per_model) = options.get(model).and_then(Value::as_object) {
                // Only `None` is skipped: `false`, `""` and `0` are explicit per-model choices.
                for (key, value) in per_model {
                    if !value.is_null() {
                        changed.insert(key.clone(), value.clone());
                    }
                }
            }
            if !routed && !changed.get("context_window").map(truthy).unwrap_or(false) {
                changed.insert("context_window".to_string(), ctx_or_null(model, cache));
            }
        }
    }
    // `fit_effort(effort, model_efforts({**config, **changed}, model))` -- run for both branches; upstream only
    // writes `reasoning_effort` back when fitting changed it, which for the no-options branch adds the level when
    // the config had none.
    let mut merged = config.clone();
    for (key, value) in &changed {
        merged.insert(key.clone(), value.clone());
    }
    let effort = changed
        .get("reasoning_effort")
        .cloned()
        .or_else(|| config.get(k::REASONING_EFFORT).cloned())
        .unwrap_or(Value::Null);
    // A deliberate model switch can refit the effort. Reopening the same configuration must not silently
    // downgrade Persistent if the connection no longer supports it (`session.model_changes`, 0.2.0).
    if effort.as_str() == Some("persistent") && model == config.get(k::MODEL).map(py_str).unwrap_or_default().as_str() {
        return changed;
    }
    let fitted = fit_effort(&effort, &model_efforts_with(&merged, Some(model), cache));
    if fitted != effort {
        changed.insert("reasoning_effort".to_string(), fitted);
    }
    changed
}

/// `session.apply_run_overrides`: apply `--model` and `--effort` to a resumed session's config for this run.
///
/// A new model brings its own context window and output limits, as `/model` and a new session give it, so the
/// context meter and compaction follow the model in use rather than the one the session was saved with. Repeating
/// the saved model is not a model switch: the session's own settings (such as an explicit effort) stay. Only
/// inherited settings are fitted to the model, not an explicit `--effort`.
pub fn apply_run_overrides(config: &mut Map<String, Value>, overrides: &Map<String, Value>) {
    if overrides.is_empty() {
        return;
    }
    if let Some(model) = overrides.get("model").filter(|model| truthy(model)) {
        let name = py_str(model);
        if config.get(k::MODEL).map(py_str).as_deref() != Some(name.as_str()) {
            let mut merged = config.clone();
            for (key, value) in overrides {
                merged.insert(key.clone(), value.clone());
            }
            for (key, value) in model_changes_with(&merged, &name, &models_cache()) {
                config.insert(key, value);
            }
        }
    }
    for (key, value) in overrides {
        config.insert(key.clone(), value.clone());
    }
}

fn ctx_or_null(model: &str, cache: &Map<String, Value>) -> Value {
    // `context_window(model)` reads the `models` bucket; pass that bucket as upstream's cache argument.
    // An injected cache without a `models` bucket means "empty", not "read the person's models.json": the
    // `*_with` functions are pure in their inputs, and `None` here would silently read the real file.
    let empty = Map::new();
    let models = cache.get("models").and_then(Value::as_object).unwrap_or(&empty);
    context_window_with(model, Some(models))
        .map(Value::from)
        .unwrap_or(Value::Null)
}

// ---------------------------------------------------------------------------------------------------------------------
// refresh_models: the pure half of `session.refresh_models`

/// The model list a `GET {api_base}/models` body carries (`session.refresh_models`), or the explicit `models` list.
///
/// Every entry is `{slug, display_name, context_window}`, with `null` for a field the service did not publish.
/// The Anthropic branch (`client.models.list`) is built by the caller from its own types and never reaches this
/// function.
pub fn refreshed_models(data: &Value) -> Vec<Value> {
    let Some(body) = data.as_object() else {
        return Vec::new();
    };
    if let Some(models) = body.get("models").filter(|models| truthy(models)) {
        // Upstream returns the value verbatim; a non-list would break the merge loop there and reads as empty here.
        return models.as_array().cloned().unwrap_or_default();
    }
    let mut out = Vec::new();
    if let Some(entries) = body.get("data").and_then(Value::as_array) {
        for entry in entries {
            let Some(entry) = entry.as_object() else {
                continue;
            };
            let mut model = Map::new();
            model.insert("slug".to_string(), entry.get("id").cloned().unwrap_or(Value::Null));
            model.insert(
                "display_name".to_string(),
                first_truthy(vec![
                    entry.get("name").cloned().unwrap_or(Value::Null),
                    entry.get("display_name").cloned().unwrap_or(Value::Null),
                ]),
            );
            let top_provider_length = entry
                .get("top_provider")
                .and_then(Value::as_object)
                .and_then(|provider| provider.get("context_length"))
                .cloned()
                .unwrap_or(Value::Null);
            model.insert(
                "context_window".to_string(),
                first_truthy(vec![
                    entry.get("context_window").cloned().unwrap_or(Value::Null),
                    entry.get("context_length").cloned().unwrap_or(Value::Null),
                    entry.get("max_model_len").cloned().unwrap_or(Value::Null),
                    entry.get("input_token_limit").cloned().unwrap_or(Value::Null),
                    top_provider_length,
                ]),
            );
            out.push(Value::Object(model));
        }
    }
    out
}

/// `session.refresh_models`'s cache write: merge the fetched models into the previous cache,
/// keeping the other providers' entries and the catalogue's `efforts` bucket (a service's list does not carry it).
pub fn merge_refreshed_models(previous: &Map<String, Value>, models: &[Value], fetched: f64) -> Map<String, Value> {
    let mut known = models_bucket(previous);
    for model in models {
        let Some(model) = model.as_object() else {
            continue;
        };
        let Some(slug) = model.get("slug").filter(|slug| truthy(slug)) else {
            continue;
        };
        let key = py_str(slug);
        let mut merged = known.get(&key).and_then(Value::as_object).cloned().unwrap_or_default();
        for field in ["display_name", "context_window", "visibility", "input_modalities"] {
            if let Some(value) = model.get(field).filter(|value| !value.is_null()) {
                merged.insert(field.to_string(), value.clone());
            }
        }
        known.insert(key, Value::Object(merged));
    }
    let mut cache = Map::new();
    cache.insert("fetched".to_string(), py_float(fetched));
    cache.insert("models".to_string(), Value::Object(known));
    // `for key in ("efforts", "catalog_synced", "catalog_tried")`: of the catalog, not of a service's list.
    for key in ["efforts", "catalog_synced", "catalog_tried"] {
        if let Some(value) = previous.get(key).filter(|value| truthy(value)) {
            cache.insert(key.to_string(), value.clone());
        }
    }
    cache
}

// ---------------------------------------------------------------------------------------------------------------------
// sync_catalog: the pure half of `session.sync_catalog`

/// `session.sync_catalog`'s catalogue parsing: `modelmetadata.build` plus the catalogue's
/// display name and per-token pricing, with the bare alias added when it cannot shadow an exact id.
///
/// Returns `(updates, efforts)`: `updates` is what merges into the `models` bucket, `efforts` is the whole
/// `efforts` bucket to write.
pub fn catalog_updates(raw: &Map<String, Value>) -> (Map<String, Value>, Map<String, Value>) {
    let mut updates = modelmetadata::build(raw);
    let efforts = modelmetadata::build_efforts(raw);
    for provider in raw.values() {
        let Some(models) = provider
            .as_object()
            .and_then(|provider| provider.get("models"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for (slug, info) in models {
            let Some(name) = info
                .as_object()
                .and_then(|info| info.get("name"))
                .filter(|name| truthy(name))
            else {
                continue;
            };
            for key in catalog_keys(slug) {
                let slot = updates.entry(key).or_insert_with(|| Value::Object(Map::new()));
                if let Some(slot) = slot.as_object_mut() {
                    slot.insert("display_name".to_string(), Value::String(py_str(name)));
                }
            }
        }
    }
    for (key, price) in catalog_prices(raw) {
        let slot = updates.entry(key).or_insert_with(|| Value::Object(Map::new()));
        if let Some(slot) = slot.as_object_mut() {
            slot.insert("pricing".to_string(), price);
        }
    }
    (updates, efforts)
}

/// `dict.fromkeys((str(slug), str(slug).rsplit("/", 1)[-1]))`: the exact id, then its bare alias.
fn catalog_keys(slug: &str) -> Vec<String> {
    let bare = slug.rsplit('/').next().unwrap_or(slug);
    let mut keys: Vec<String> = Vec::new();
    for key in [slug, bare] {
        if !key.is_empty() && !keys.iter().any(|known| known == key) {
            keys.push(key.to_string());
        }
    }
    keys
}

/// `session._catalog_price`: one entry's per-token price, in dollars per token.
///
/// A request over a context size is billed at another rate throughout, as the built-in table has it ("long"): the
/// catalog says so with a single `context` tier, which becomes `long` and `long_above`.
fn catalog_price(cost: Option<&Value>, tiers: bool) -> Option<Map<String, Value>> {
    let cost = cost?.as_object()?;
    let input = number_like(cost.get("input"))?;
    let output = number_like(cost.get("output"))?;
    let inp = input / 1e6;
    // Insertion order is the written order of `models.json`: `input`, `cached_input`, `cache_write`, `output`.
    let mut price = Map::new();
    price.insert("input".to_string(), py_float(inp));
    price.insert(
        "cached_input".to_string(),
        py_float(number_like(cost.get("cache_read")).unwrap_or(0.0) / 1e6),
    );
    price.insert(
        "cache_write".to_string(),
        py_float(match number_like(cost.get("cache_write")) {
            Some(write) => write / 1e6,
            None => inp,
        }),
    );
    price.insert("output".to_string(), py_float(output / 1e6));
    let steps: Vec<&Value> = cost
        .get("tiers")
        .and_then(Value::as_array)
        .map(|tiers| {
            tiers
                .iter()
                .filter(|step| {
                    step.as_object()
                        .and_then(|step| step.get("tier"))
                        .and_then(Value::as_object)
                        .map(|tier| {
                            tier.get("type").and_then(Value::as_str) == Some("context")
                                && tier.get("size").and_then(Value::as_i64).is_some()
                        })
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    if tiers && steps.len() == 1 {
        if let Some(long) = catalog_price(Some(steps[0]), false) {
            let above = steps[0]
                .get("tier")
                .and_then(|tier| tier.get("size"))
                .cloned()
                .unwrap_or(Value::Null);
            price.insert("long".to_string(), Value::Object(long));
            price.insert("long_above".to_string(), above);
        }
    }
    Some(price)
}

/// `session.catalog_prices`: one price for each model name in the catalog.
///
/// Hundreds of providers list the same name, resellers at prices of their own, so the last one read is not the
/// answer: the maker's own listing is (the provider that the entry's `canonical_model_id` names), and where the
/// maker lists no such name, the price most providers ask. Ties go to the price read first.
pub fn catalog_prices(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut offers: Map<String, Value> = Map::new();
    // (is the maker's own listing, one spelling of the price, the price itself)
    let mut kept: BTreeMap<String, Vec<(bool, String, Map<String, Value>)>> = BTreeMap::new();
    for (pid, provider) in raw {
        let Some(models) = provider
            .as_object()
            .and_then(|provider| provider.get("models"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for (slug, info) in models {
            let Some(price) = catalog_price(info.as_object().and_then(|info| info.get("cost")), true) else {
                continue;
            };
            // `str(info.get("canonical_model_id") or "").partition("/")[0] == str(pid)`
            let canonical = info
                .as_object()
                .and_then(|info| info.get("canonical_model_id"))
                .map(py_str)
                .unwrap_or_default();
            let maker = canonical.split('/').next().unwrap_or_default() == pid.as_str();
            let text = sorted_json(&Value::Object(price.clone()));
            for key in catalog_keys(slug) {
                kept.entry(key).or_default().push((maker, text.clone(), price.clone()));
            }
        }
    }
    for (key, found) in kept {
        let mut asked: Vec<&(bool, String, Map<String, Value>)> = found.iter().filter(|(maker, _, _)| *maker).collect();
        if asked.is_empty() {
            asked = found.iter().collect();
        }
        // `max(dict.fromkeys(asked), key=asked.count)`: the price asked most often, the first of those on a tie.
        let mut best: Option<(&String, usize)> = None;
        for (_, text, _) in &asked {
            let count = asked.iter().filter(|(_, other, _)| other == text).count();
            if best.as_ref().is_none_or(|(_, most)| count > *most) {
                best = Some((text, count));
            }
        }
        if let Some((text, _)) = best {
            if let Some((_, _, price)) = asked.iter().find(|(_, other, _)| other == text) {
                offers.insert(key, Value::Object(price.clone()));
            }
        }
    }
    offers
}

/// `json.dumps(value, sort_keys=True)`: one spelling for the same price, whatever order it was built in.
fn sorted_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push_str(": ");
                out.push_str(&sorted_json(&map[*key]));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(sorted_json).collect();
            format!("[{}]", parts.join(", "))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `float(x)` for the JSON scalars `isinstance(x, (int, float))` accepts: numbers, and booleans as 1/0.
fn number_like(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// A JSON number spelled exactly as Python's `json.dumps` spells that float.
///
/// `serde_json`'s `arbitrary_precision` keeps a number as the text it was parsed from, so a price written as
/// `Value::from(1.5e-5)` would be `0.000015` where Python writes `1.5e-05`. Parsing Python's `repr(float)` keeps
/// both the value and the bytes (`models.json` is compared byte for byte).
fn py_float(value: f64) -> Value {
    serde_json::from_str(&freehand_core::tokens::py_repr_f64(value)).unwrap_or_else(|_| Value::from(value))
}

/// `session.sync_catalog`'s cache write: merge the updates into the previous cache and write
/// `fetched`, `catalog_synced`, `models` and `efforts` (the catalogue's, else the previous one, else `{}`).
pub fn merge_catalog_cache(
    previous: &Map<String, Value>,
    updates: &Map<String, Value>,
    efforts: &Map<String, Value>,
    now: f64,
) -> Map<String, Value> {
    let mut known = models_bucket(previous);
    for (slug, entry) in updates {
        let mut merged = known.get(slug).and_then(Value::as_object).cloned().unwrap_or_default();
        if let Some(entry) = entry.as_object() {
            for (field, value) in entry {
                merged.insert(field.clone(), value.clone());
            }
        }
        known.insert(slug.clone(), Value::Object(merged));
    }
    let mut cache = Map::new();
    // `"fetched"` is when a service last listed its models: the catalog does not stand in for that list
    // (`session.sync_catalog`, 0.2.0).
    if let Some(fetched) = previous.get("fetched").filter(|fetched| truthy(fetched)) {
        cache.insert("fetched".to_string(), fetched.clone());
    }
    cache.insert("catalog_synced".to_string(), py_float(now));
    cache.insert("models".to_string(), Value::Object(known));
    let efforts_value = if efforts.is_empty() {
        previous
            .get("efforts")
            .filter(|efforts| truthy(efforts))
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()))
    } else {
        Value::Object(efforts.clone())
    };
    cache.insert("efforts".to_string(), efforts_value);
    cache
}

/// `session.sync_catalog`'s target choice (`session.DEFAULT_CATALOG_URL`): the explicit *url*, else the settings'
/// `model_catalog_url`, else [`DEFAULT_CATALOG_URL`]; `None` means "catalog sync is disabled" (upstream returns 0
/// and does not touch `models.json`).
pub fn catalog_url(url: Option<&str>, settings: &Map<String, Value>) -> Option<String> {
    let target = match url {
        Some(url) => Value::String(url.to_string()),
        None => settings
            .get("model_catalog_url")
            .cloned()
            .unwrap_or_else(|| Value::String(DEFAULT_CATALOG_URL.to_string())),
    };
    if truthy(&target) {
        Some(py_str(&target))
    } else {
        None
    }
}

/// The whole `sync_catalog` write decision: `None` means "do not touch `models.json`" (not a JSON object, or no
/// model entry was updated), which upstream reports as a count of 0. `Some((count, cache))` is the file to write.
pub fn sync_catalog_from_json(
    previous: &Map<String, Value>,
    raw: &Value,
    now: f64,
) -> Option<(usize, Map<String, Value>)> {
    let raw = raw.as_object()?;
    let (updates, efforts) = catalog_updates(raw);
    if updates.is_empty() {
        return None;
    }
    let count = updates.len();
    Some((count, merge_catalog_cache(previous, &updates, &efforts, now)))
}

/// `CATALOG_TTL_S` (`session.CATALOG_TTL_S`, #1039): prices and windows of new models arrive within a day.
pub const CATALOG_TTL_S: f64 = 24.0 * 3600.0;
/// `CATALOG_RETRY_S` (`session.CATALOG_RETRY_S`): offline or blocked, the catalog is not asked again at every start.
pub const CATALOG_RETRY_S: f64 = 3600.0;

/// `session.catalog_due`: whether the catalog is to be read again — it is set (`model_catalog_url` null turns it
/// off), the copy is a day old, and the last attempt that failed is an hour ago.
///
/// The caller that fetches it (`sync_catalog_later`) does so in the background: it never holds up a start, and a
/// failure is silent because the built-in table and the last copy stay in use. A sync that updates nothing
/// records `catalog_tried` so the same failure is not retried at every start.
pub fn catalog_due_with(settings: &Map<String, Value>, cache: &Map<String, Value>, now: f64) -> bool {
    if catalog_url(None, settings).is_none() {
        return false;
    }
    let since = |key: &str| -> f64 {
        match cache.get(key).and_then(Value::as_f64) {
            Some(stamp) if truthy(cache.get(key).unwrap_or(&Value::Null)) => now - stamp,
            _ => now,
        }
    };
    since("catalog_synced") > CATALOG_TTL_S && since("catalog_tried") > CATALOG_RETRY_S
}

/// [`catalog_due_with`] for the machine's own settings and cache.
pub fn catalog_due() -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    catalog_due_with(&crate::settings::load_settings(), &models_cache(), now)
}

#[cfg(test)]
mod tests;
