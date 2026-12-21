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

use std::fs;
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

pub fn models_cache_under(home: &Path) -> Map<String, Value> {
    let text = match fs::read_to_string(paths::models_json_under(home)) {
        Ok(text) => text,
        Err(_) => return Map::new(),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(data)) => data,
        _ => Map::new(),
    }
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

/// `session.model_efforts`: the reasoning efforts to offer for *model* (default: the
/// config's model) at the config's service -- those the service publishes, `[]` when it cannot be set, and every
/// level but "none" when nothing is known (a gateway, say).
pub fn model_efforts(config: &Map<String, Value>) -> Vec<String> {
    model_efforts_with(config, None, &models_cache())
}

pub fn model_efforts_with(config: &Map<String, Value>, model: Option<&str>, cache: &Map<String, Value>) -> Vec<String> {
    // `str(model if model is not None else config.get("model") or "")`
    let name = match model {
        Some(model) => model.to_string(),
        None => config.get("model").map(py_str_or_empty).unwrap_or_default(),
    };
    let cached = modelmetadata::clean_efforts(cache.get("efforts"));
    let bundled = modelmetadata::bundled_efforts();
    let api_base = config.get("api_base").map(py_str_or_empty).unwrap_or_default();
    let found = modelmetadata::efforts(&[&cached, bundled], Some(api_base.as_str()), &name);
    found.unwrap_or_else(|| {
        modelmetadata::DEFAULT_EFFORTS
            .iter()
            .map(|level| (*level).to_string())
            .collect()
    })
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
    let api_base = config.get("api_base").map(py_str_or_empty).unwrap_or_default();
    let mut efforts = Map::new();
    for name in models {
        let found = modelmetadata::efforts(&[&cached, bundled], Some(api_base.as_str()), name);
        let levels = found.unwrap_or_else(|| {
            modelmetadata::DEFAULT_EFFORTS
                .iter()
                .map(|level| (*level).to_string())
                .collect()
        });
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
    let mut choices: Vec<(&str, usize)> = efforts
        .iter()
        .filter(|level| level.as_str() != "none")
        .filter_map(|level| index(level).map(|position| (level.as_str(), position)))
        .collect();
    if choices.is_empty() {
        choices = efforts
            .iter()
            .filter_map(|level| index(level).map(|position| (level.as_str(), position)))
            .collect();
    }
    if choices.is_empty() {
        // Upstream would raise `ValueError` on a level outside LEVELS; the tables cannot hold one, so answer the
        // input rather than panic (a recorded difference for a hand-edited cache).
        return effort.clone();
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
    let routed = config.get("provider").and_then(Value::as_str) == Some("copilot") && model == "auto";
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
            let defaults = config.get("model_defaults").and_then(Value::as_object);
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
        .or_else(|| config.get("reasoning_effort").cloned())
        .unwrap_or(Value::Null);
    let fitted = fit_effort(&effort, &model_efforts_with(&merged, Some(model), cache));
    if fitted != effort {
        changed.insert("reasoning_effort".to_string(), fitted);
    }
    changed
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
    if let Some(efforts) = previous.get("efforts").filter(|efforts| truthy(efforts)) {
        cache.insert("efforts".to_string(), efforts.clone());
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
        let Some(provider) = provider.as_object() else {
            continue;
        };
        let Some(models) = provider.get("models").and_then(Value::as_object) else {
            continue;
        };
        for (slug, info) in models {
            let Some(info) = info.as_object() else {
                continue;
            };
            let mut entry = Map::new();
            if let Some(name) = info.get("name").filter(|name| truthy(name)) {
                entry.insert("display_name".to_string(), Value::String(py_str(name)));
            }
            if let Some(cost) = info
                .get("cost")
                .and_then(Value::as_object)
                .filter(|cost| !cost.is_empty())
            {
                if let (Some(input), Some(output)) = (number_like(cost.get("input")), number_like(cost.get("output"))) {
                    let inp = input / 1e6;
                    let out = output / 1e6;
                    let cached_input = number_like(cost.get("cache_read")).unwrap_or(0.0) / 1e6;
                    let cache_write = match number_like(cost.get("cache_write")) {
                        Some(raw) => raw / 1e6,
                        None => inp,
                    };
                    let mut pricing = Map::new();
                    pricing.insert("input".to_string(), py_float(inp));
                    pricing.insert("cached_input".to_string(), py_float(cached_input));
                    pricing.insert("cache_write".to_string(), py_float(cache_write));
                    pricing.insert("output".to_string(), py_float(out));
                    entry.insert("pricing".to_string(), Value::Object(pricing));
                }
            }
            if entry.is_empty() {
                continue;
            }
            // `for key in dict.fromkeys((str(slug), str(slug).rsplit("/", 1)[-1]))`
            let bare = slug.rsplit('/').next().unwrap_or(slug);
            for key in [slug.as_str(), bare] {
                if key.is_empty() {
                    continue;
                }
                let slot = updates
                    .entry(key.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(slot) = slot.as_object_mut() {
                    for (field, value) in &entry {
                        slot.insert(field.clone(), value.clone());
                    }
                }
            }
        }
    }
    (updates, efforts)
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
    cache.insert("fetched".to_string(), py_float(now));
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fit_effort_never_turns_thinking_off_in_its_place() {
        assert_eq!(fit_effort(&json!("high"), &[]), json!("high"));
        assert_eq!(
            fit_effort(&json!("none"), &["low".into(), "medium".into()]),
            json!("low")
        );
        assert_eq!(fit_effort(&json!("none"), &["none".into()]), json!("none"));
        assert_eq!(
            fit_effort(&json!("xhigh"), &["low".into(), "medium".into(), "high".into()]),
            json!("high")
        );
        // A tie goes to the higher level: "medium" is one away from both "low" and "high".
        assert_eq!(
            fit_effort(&json!("medium"), &["low".into(), "high".into()]),
            json!("high")
        );
        assert_eq!(fit_effort(&json!(null), &[]), Value::Null);
    }

    #[test]
    fn context_window_skips_a_cached_zero_but_keeps_a_real_one() {
        let mut cache = Map::new();
        cache.insert("gpt-6.1-sol".to_string(), json!({"context_window": 0}));
        assert_eq!(context_window_with("gpt-6.1-sol", Some(&cache)), Some(500000));
        cache.insert("gpt-6.1-sol".to_string(), json!({"context_window": 123}));
        assert_eq!(context_window_with("gpt-6.1-sol", Some(&cache)), Some(123));
    }

    #[test]
    fn stale_uses_the_fetched_stamp() {
        let mut cache = Map::new();
        assert!(models_stale_with(&cache, MODELS_TTL_S + 1.0));
        cache.insert("fetched".to_string(), json!(1000));
        assert!(!models_stale_with(&cache, 1001.0));
        assert!(models_stale_with(&cache, 1000.0 + MODELS_TTL_S + 1.0));
    }
}
