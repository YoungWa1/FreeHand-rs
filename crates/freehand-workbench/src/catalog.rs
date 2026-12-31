//! The model catalogue cache: `$FREEHAND_HOME/models.json`, synced from `models.dev/api.json`.
//!
//! Ported from `session.save_session_setting` (FreeHand 0.1.3, including `modelmetadata.build`/`build_efforts`). Three functions
//! matter and each keeps its source's shape:
//!
//! * [`cached_slugs`] is `session.models_cache()`: the `models` object of `models.json`, or nothing.
//! * [`sync_from`] is `session.sync_catalog(url, timeout=15)`: fetch the catalogue, fold each model's capability
//!   suggestion (`modelmetadata.build`), `name` and `cost` into one entry per model, write the per-service effort
//!   levels (`modelmetadata.build_efforts`) into the top-level `efforts` key, merge everything over whatever the file
//!   already holds, and return **how many entries were updated** (not how many models the catalogue lists: each model
//!   is stored under its full id and under its last `/` segment, exactly as the source does at `session.sync_catalog`).
//! * [`ensure_slugs`] is the one addition: upstream's `ui.models_now` fetches the provider list with the user's key,
//!   which this build has no transport for. Instead it syncs the public catalogue when no cache exists, at most once
//!   per [`SYNC_BACKOFF`], and falls back to [`fallback_slugs`] if that fails, so a fresh install is never left with
//!   nothing to show.
//!
//! # The file format (it is a contract: the Python CLI and this build share the file)
//!
//! ```json
//! {
//!  "fetched": 1796372054.495653,
//!  "catalog_synced": 1796372054.4956532,
//!  "models": {
//!   "gpt-4o-mini": {
//!    "context_window": 128000,
//!    "max_output_tokens": 16384,
//!    "input_modalities": ["image", "pdf", "text"],
//!    "reasoning": false,
//!    "display_name": "GPT-4o mini",
//!    "pricing": {"input": 1.5e-07, "cached_input": 7.5e-08, "cache_write": 1.5e-07, "output": 6e-07}
//!   }
//!  },
//!  "efforts": {"openai": {"gpt-5": "low medium high"}}
//! }
//! ```
//!
//! `_atomic_write_json` writes `json.dumps(..., indent=1, ensure_ascii=False) + "\n"`, so the renderer below does
//! the same: one-space steps, UTF-8 as-is, a trailing newline, and Python's `repr` spelling for floats (`1.5e-07`,
//! not Rust's `1.5e-7`). The key order inside an entry is `clean`'s capability order first, then the fields the sync
//! loop appends (`display_name`, `pricing`), which is what the Python writer produces for a fresh cache.
//!
//! # Differences from the source, all deliberate
//!
//! * **The request carries a User-Agent.** `auth.get_json` sends only `Accept`, and models.dev answers that with
//!   `HTTP 403`; the same request with a browser-ish agent returns the catalogue. The cache is identical either way.
//! * **No cache is not an error.** `session.models_cache()` returns `{}` and `ui.models_now` then asks the provider,
//!   which a fresh install cannot do. Here the public catalogue is synced instead, and [`fallback_slugs`] answers
//!   when even that fails. The source has no built-in model table to copy (`session.py` only has `DEFAULT_MODELS`,
//!   which is three `(provider → default model)` pairs, not a list), so the fallback is derived from
//!   `freehand_core::PRICING` and carries `id`/`name` only: no context window and no pricing, because those live in
//!   the price table and inventing them would be worse than leaving them out.
//! * **The fallback is not written to disk.** Only a real catalogue sync writes `models.json`; a failed sync leaves
//!   the file absent, so the next attempt is not mistaken for a cache hit.
//! * **`models` is keyed in dictionary order.** `serde_json`'s map preserves insertion order, so a fresh sync writes
//!   the catalogue's sorted order exactly as the Python writer does. A merge over an older file keeps every value but
//!   re-sorts the ids (the cache is a `BTreeMap` here); readers treat the object as a set of ids.
//! * **One timestamp for both fields.** Python calls `time.time()` twice (`fetched`, then `catalog_synced`).

use freehand_core::keys as k;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use freehand_core::modelmetadata;
use freehand_core::PRICING;

/// `session.DEFAULT_CATALOG_URL`.
pub const DEFAULT_CATALOG_URL: &str = "https://models.dev/api.json";

/// Largest catalogue response accepted (16 MiB): a hostile or broken endpoint must not exhaust memory.
const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;

/// `sync_catalog`'s `timeout` (`session.DEFAULT_CATALOG_URL`).
pub const CATALOG_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a failed sync keeps request handlers from trying again. Upstream has no such gate because a handler
/// never syncs; without one, every picker that opens on a fresh install waits for a 15-second timeout.
pub const SYNC_BACKOFF: Duration = Duration::from_secs(60);

/// `models.dev` rejects the empty agent `auth.get_json` sends; the catalogue is the same one.
pub(crate) const USER_AGENT: &str = "freehand-rs/0.1 (+https://models.dev)";

/// One model's cached record: the capability suggestion from `modelmetadata.build`, plus the fields the sync loop
/// (and `refresh_models`) contributes.
///
/// `extra` keeps fields this build does not interpret (`visibility` and anything a newer writer adds) so a round trip
/// through [`sync_from`] does not drop them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelEntry {
    pub display_name: Option<String>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub input_modalities: Option<Vec<String>>,
    pub reasoning: Option<bool>,
    pub pricing: Option<Pricing>,
    pub extra: BTreeMap<String, Value>,
}

/// Four rates, USD per token, as `sync_catalog` stores them (`session.sync_catalog`: the catalogue's per-million
/// numbers divided by `1e6`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pricing {
    pub input: f64,
    pub cached_input: f64,
    pub cache_write: f64,
    pub output: f64,
}

impl ModelEntry {
    /// `{**prev, **entry}` (`session.set_default_provider`): the new entry wins field by field, an absent field keeps the old one.
    fn merge(&mut self, newer: ModelEntry) {
        if newer.display_name.is_some() {
            self.display_name = newer.display_name;
        }
        if newer.context_window.is_some() {
            self.context_window = newer.context_window;
        }
        if newer.max_output_tokens.is_some() {
            self.max_output_tokens = newer.max_output_tokens;
        }
        if newer.input_modalities.is_some() {
            self.input_modalities = newer.input_modalities;
        }
        if newer.reasoning.is_some() {
            self.reasoning = newer.reasoning;
        }
        if newer.pricing.is_some() {
            self.pricing = newer.pricing;
        }
        for (key, value) in newer.extra {
            self.extra.insert(key, value);
        }
    }

    fn is_empty(&self) -> bool {
        self.display_name.is_none()
            && self.context_window.is_none()
            && self.max_output_tokens.is_none()
            && self.input_modalities.is_none()
            && self.reasoning.is_none()
            && self.pricing.is_none()
            && self.extra.is_empty()
    }

    /// One entry of `modelmetadata.build` (`{context_window, max_output_tokens, input_modalities, reasoning}`).
    fn from_capabilities(info: &Map<String, Value>) -> Self {
        ModelEntry {
            context_window: info.get("context_window").and_then(Value::as_u64),
            max_output_tokens: info.get("max_output_tokens").and_then(Value::as_u64),
            input_modalities: info.get("input_modalities").and_then(Value::as_array).map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            }),
            reasoning: info.get("reasoning").and_then(Value::as_bool),
            ..Default::default()
        }
    }

    /// `entry` from one catalogue model (`session.service_settings`): only the fields `modelmetadata.build` does not carry.
    fn from_catalog(info: &Map<String, Value>) -> Self {
        let mut entry = ModelEntry::default();
        if let Some(name) = info.get("name").and_then(python_str) {
            entry.display_name = Some(name);
        }
        if let Some(cost) = info.get("cost").and_then(Value::as_object) {
            if let (Some(input), Some(output)) = (
                cost.get("input").and_then(Value::as_f64),
                cost.get("output").and_then(Value::as_f64),
            ) {
                let input = input / 1e6;
                let output = output / 1e6;
                let cached_input = cost.get("cache_read").and_then(Value::as_f64).map_or(0.0, |v| v / 1e6);
                let cache_write = cost
                    .get("cache_write")
                    .and_then(Value::as_f64)
                    .map_or(input, |v| v / 1e6);
                entry.pricing = Some(Pricing {
                    input,
                    cached_input,
                    cache_write,
                    output,
                });
            }
        }
        entry
    }

    /// `models_cache()`'s entry, keeping fields this build does not interpret.
    fn from_cache(value: &Value) -> Self {
        let Some(fields) = value.as_object() else {
            return ModelEntry::default();
        };
        let mut entry = ModelEntry::default();
        for (key, value) in fields {
            match key.as_str() {
                "display_name" => entry.display_name = value.as_str().map(str::to_string),
                "context_window" => entry.context_window = value.as_u64(),
                "max_output_tokens" => entry.max_output_tokens = value.as_u64(),
                "input_modalities" => {
                    entry.input_modalities = value.as_array().map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    });
                }
                "reasoning" => entry.reasoning = value.as_bool(),
                "pricing" => {
                    let Some(pricing) = value.as_object() else { continue };
                    let Some(input) = pricing.get("input").and_then(Value::as_f64) else {
                        continue;
                    };
                    let Some(output) = pricing.get("output").and_then(Value::as_f64) else {
                        continue;
                    };
                    entry.pricing = Some(Pricing {
                        input,
                        cached_input: pricing.get("cached_input").and_then(Value::as_f64).unwrap_or(0.0),
                        cache_write: pricing.get("cache_write").and_then(Value::as_f64).unwrap_or(input),
                        output,
                    });
                }
                _ => {
                    entry.extra.insert(key.clone(), value.clone());
                }
            }
        }
        entry
    }
}

/// `str(value)` for a JSON scalar when Python would call it truthy: `""`, `0`, `false` and `null` are not.
fn python_str(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => number.as_f64().filter(|n| *n != 0.0).map(|n| n.to_string()),
        Value::Bool(true) => Some("True".to_string()),
        _ => None,
    }
}

/// `auth.home() / "models.json"` (`session.models_cache`).
pub fn cache_path(home: &Path) -> PathBuf {
    home.join("models.json")
}

/// `session.models_cache()["models"]` as records (`{}` when the file is absent or unreadable).
pub fn read_cache(home: &Path) -> BTreeMap<String, ModelEntry> {
    let Ok(text) = freehand_core::fsutil::read_text(cache_path(home)) else {
        return BTreeMap::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return BTreeMap::new();
    };
    let Some(models) = data.get("models").and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    models
        .iter()
        .map(|(slug, entry)| (slug.clone(), ModelEntry::from_cache(entry)))
        .collect()
}

/// The raw `models` object of `models.json` (`session.models_cache()["models"]`), for the metadata derivation.
pub fn read_models(home: &Path) -> Map<String, Value> {
    let Ok(text) = freehand_core::fsutil::read_text(cache_path(home)) else {
        return Map::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Map::new();
    };
    data.get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The raw `efforts` object of `models.json` (`session.models_cache().get("efforts")`), or nothing when absent.
fn read_efforts(home: &Path) -> Map<String, Value> {
    let Ok(text) = freehand_core::fsutil::read_text(cache_path(home)) else {
        return Map::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Map::new();
    };
    data.get("efforts")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The slugs a previous fetch or sync left in `models.json`, in the key order the cache is read with.
pub fn cached_slugs(home: &Path) -> Vec<String> {
    read_cache(home).into_keys().collect()
}

/// The minimal catalogue a fresh install gets when even the sync fails.
///
/// **Difference from the source**: `session.py` has no built-in model list (`DEFAULT_MODELS` is three
/// `provider → default model` names). This derives `id`/`name` from `freehand_core::PRICING`, which is the set of
/// models this build can price, and leaves `context_window`/`pricing` to the price table rather than copying them
/// into a cache that claims to come from the catalogue.
pub fn fallback_slugs() -> Vec<String> {
    let mut slugs = Vec::with_capacity(PRICING.len());
    let mut seen = std::collections::HashSet::new();
    for (slug, _) in PRICING {
        if seen.insert(*slug) {
            slugs.push((*slug).to_string());
        }
    }
    slugs
}

/// The catalogue URL to sync from: `settings["model_catalog_url"]` when the key is present (`""`/`null` disables
/// the sync, as `sync_catalog` returns 0 for it), else [`DEFAULT_CATALOG_URL`].
pub fn catalog_url(settings: &Map<String, Value>) -> Option<String> {
    match settings.get(k::MODEL_CATALOG_URL) {
        None => Some(DEFAULT_CATALOG_URL.to_string()),
        Some(Value::Null) => None,
        Some(Value::String(text)) if text.is_empty() => None,
        Some(Value::String(text)) => Some(text.clone()),
        // Anything else is a settings type error; `load_settings` would have kept it, so treat it as disabled
        // rather than turning a typo into a request.
        Some(_) => None,
    }
}

/// `session.sync_catalog(url, timeout=15)`: fetch, merge into `models.json`, return the number of updated entries.
///
/// Not callable from a Tokio runtime: `reqwest::blocking` builds and drops its own runtime, and dropping one inside
/// another panics. Request handlers use `spawn_blocking`; the CLI calls [`sync_from_threaded`].
pub fn sync_from(home: &Path, url: &str) -> Result<usize, String> {
    sync_from_timeout(home, url, CATALOG_TIMEOUT)
}

/// [`sync_from`] on a thread of its own, for callers that are already inside a runtime — `models --sync` runs under
/// `#[tokio::main]` (`main.rs`), where a bare [`sync_from`] aborts with "Cannot drop a runtime in a context where
/// blocking is not allowed".
pub fn sync_from_threaded(home: &Path, url: &str) -> Result<usize, String> {
    let home = home.to_path_buf();
    let url = url.to_string();
    std::thread::spawn(move || sync_from(&home, &url))
        .join()
        .unwrap_or_else(|_| Err("the catalogue sync thread panicked".to_string()))
}

/// [`sync_from`] with the timeout named, so a test does not wait fifteen seconds for a stopped server.
pub fn sync_from_timeout(home: &Path, url: &str, timeout: Duration) -> Result<usize, String> {
    let raw = fetch(url, timeout)?;
    let updates = collect_updates(&raw);
    if updates.is_empty() {
        return Ok(0);
    }
    write_cache(home, &raw, &updates)?;
    Ok(updates.len())
}

/// One GET, as `auth.get_json` does it, with the agent models.dev requires.
fn fetch(url: &str, timeout: Duration) -> Result<Value, String> {
    let client = crate::http_client::client(timeout, true)
        .map_err(|error| format!("could not build the HTTP client ({error})"))?;
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .map_err(|error| format!("{error}"))?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    // Bounded read (F91): `json()` would buffer whatever the server sends.
    let mut bytes = Vec::new();
    response
        .take(MAX_CATALOG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read the catalogue ({error})"))?;
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(format!("the catalogue exceeded {MAX_CATALOG_BYTES} bytes"));
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|error| format!("could not read the catalogue ({error})"))
}

/// The `updates` dictionary of `sync_catalog` (`session.sync_catalog`), keeping insertion order.
///
/// The base is `modelmetadata.build(raw)` — one entry per model id, already merged across providers and sorted — and
/// the sync loop then adds `display_name`/`pricing` with `updates.setdefault(key, {}).update(entry)`: for an id the
/// build already knows, those fields are added to it; for an id it does not, the id appears with only those fields.
/// A model contributes two keys — `provider/id` and `id` — so the returned length is the number of *entries* upstream
/// reports, not the number of distinct models.
fn collect_updates(raw: &Value) -> Vec<(String, ModelEntry)> {
    let mut updates: Vec<(String, ModelEntry)> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    let Some(providers) = raw.as_object() else {
        return updates;
    };
    for (name, capabilities) in &modelmetadata::build(providers) {
        let entry = capabilities
            .as_object()
            .map(ModelEntry::from_capabilities)
            .unwrap_or_default();
        positions.insert(name.clone(), updates.len());
        updates.push((name.clone(), entry));
    }
    for provider in providers.values() {
        let Some(models) = provider.get("models").and_then(Value::as_object) else {
            continue;
        };
        for (slug, info) in models {
            let Some(info) = info.as_object() else {
                continue;
            };
            let entry = ModelEntry::from_catalog(info);
            if entry.is_empty() {
                continue;
            }
            for key in [slug.as_str(), slug.rsplit('/').next().unwrap_or(slug.as_str())] {
                match positions.get(key) {
                    Some(index) => updates[*index].1.merge(entry.clone()),
                    None => {
                        positions.insert(key.to_string(), updates.len());
                        updates.push((key.to_string(), entry.clone()));
                    }
                }
            }
        }
    }
    updates
}

/// `modelmetadata.build_efforts(raw)`: `{service: {model: levels}}`, the top-level `efforts` key of the cache.
fn collect_efforts(raw: &Value) -> Map<String, Value> {
    raw.as_object().map(modelmetadata::build_efforts).unwrap_or_default()
}

/// Read, merge, atomically replace: `_settings_lock` is a cross-process lock upstream (`fcntl`), unavailable here;
/// the write is a temporary file plus `rename`, so a concurrent reader sees the old file or the new one.
///
/// `efforts` is `efforts or cache.get("efforts") or {}` (`session._settings_lock`): a catalogue without effort data must
/// not erase what an earlier sync learned.
fn write_cache(home: &Path, raw: &Value, updates: &[(String, ModelEntry)]) -> Result<(), String> {
    // Cross-process lock around the read-merge-write (X E10): two concurrent syncs (CLI + server) used to let the
    // later writer overwrite the models the earlier one had just merged.
    // The lock lives under the home's own `.cache` folder (F91): a shared temp dir is writable by other local
    // accounts, which could pre-create the lock path or redirect it with a link.
    let key = freehand_core::hash::sha256_hex(home.to_string_lossy().as_bytes());
    let lock_dir = home.join(".cache");
    fs::create_dir_all(&lock_dir).map_err(|error| format!("could not create {} ({error})", lock_dir.display()))?;
    let lock_path = lock_dir.join(format!("models-{}.lock", &key[..16]));
    let _guard = freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Custom("models.lock"),
        &lock_path,
        freehand_core::lock::DEFAULT_TIMEOUTS,
    )
    .map_err(|error| format!("cannot lock the model cache: {error}"))?;
    let mut models = read_cache(home);
    for (slug, entry) in updates {
        models.entry(slug.clone()).or_default().merge(entry.clone());
    }
    let efforts = collect_efforts(raw);
    let efforts = if efforts.is_empty() {
        read_efforts(home)
    } else {
        efforts
    };
    let now = now_seconds();
    let text = render(&models, &efforts, now);
    atomic_write(&cache_path(home), text.as_bytes())
}

/// `time.time()`.
fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// `_atomic_write_json` (`session.py:...`): a dot-prefixed temporary beside the target, then `os.replace`.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent).map_err(|error| format!("could not create {} ({error})", parent.display()))?;
    // One implementation for every atomic write (`freehand_core::fsutil`): unique temporary, fsync, rename.
    freehand_core::fsutil::write_atomic_unique(path, bytes)
        .map_err(|error| format!("could not write {} ({error})", path.display()))
}

/// `json.dumps({"fetched": now, "catalog_synced": now, "models": {...}, "efforts": {...}}, indent=1,
/// ensure_ascii=False) + "\n"` (`session.sync_catalog`).
fn render(models: &BTreeMap<String, ModelEntry>, efforts: &Map<String, Value>, now: f64) -> String {
    let mut out = format!(
        "{{\n \"fetched\": {},\n \"catalog_synced\": {},\n",
        python_float(now),
        python_float(now)
    );
    if models.is_empty() {
        out.push_str(" \"models\": {},\n");
    } else {
        let blocks: Vec<String> = models
            .iter()
            .map(|(slug, entry)| {
                let fields: Vec<String> = entry_fields(entry)
                    .into_iter()
                    .map(|(field, value)| format!("   \"{field}\": {value}"))
                    .collect();
                format!("  {}: {{\n{}\n  }}", json_string(slug), fields.join(",\n"))
            })
            .collect();
        out.push_str(" \"models\": {\n");
        out.push_str(&blocks.join(",\n"));
        out.push_str("\n },\n");
    }
    out.push_str(&render_efforts(efforts));
    out.push_str("}\n");
    out
}

/// The `efforts` object at Python's `indent=1` (`"efforts": {"api.deepseek.com": {"model": "low high"}}`).
fn render_efforts(efforts: &Map<String, Value>) -> String {
    if efforts.is_empty() {
        return " \"efforts\": {}\n".to_string();
    }
    let blocks: Vec<String> = efforts
        .iter()
        .filter_map(|(service, models)| {
            let models = models.as_object()?;
            let rows: Vec<String> = models
                .iter()
                .map(|(model, levels)| format!("   {}: {}", json_string(model), render_scalar(levels)))
                .collect();
            Some(format!("  {}: {{\n{}\n  }}", json_string(service), rows.join(",\n")))
        })
        .collect();
    format!(" \"efforts\": {{\n{}\n }}\n", blocks.join(",\n"))
}

/// A JSON value the way `json.dumps(indent=1)` writes it on one line: the efforts table only holds strings, but the
/// helper stays total so a hand-edited cache never makes the writer panic.
fn render_scalar(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

/// One entry's fields in the order the Python writer produces them: `modelmetadata.clean`'s capability order, then
/// the `display_name` / `pricing` the sync loop appends, then the uninterpreted fields by name.
fn entry_fields(entry: &ModelEntry) -> Vec<(&str, String)> {
    let mut fields: Vec<(&str, String)> = Vec::new();
    if let Some(context) = entry.context_window {
        fields.push(("context_window", context.to_string()));
    }
    if let Some(output) = entry.max_output_tokens {
        fields.push(("max_output_tokens", output.to_string()));
    }
    if let Some(modalities) = &entry.input_modalities {
        fields.push(("input_modalities", render_string_array(modalities)));
    }
    if let Some(reasoning) = entry.reasoning {
        fields.push(("reasoning", if reasoning { "true" } else { "false" }.to_string()));
    }
    if let Some(name) = &entry.display_name {
        fields.push(("display_name", json_string(name)));
    }
    if let Some(pricing) = entry.pricing {
        let inner = format!(
            "{{\n    \"input\": {},\n    \"cached_input\": {},\n    \"cache_write\": {},\n    \"output\": {}\n   }}",
            python_float(pricing.input),
            python_float(pricing.cached_input),
            python_float(pricing.cache_write),
            python_float(pricing.output)
        );
        fields.push(("pricing", inner));
    }
    // Fields this build does not interpret (`visibility`, written by `refresh_models`) are emitted as compact JSON on
    // one line: the Python file pretty-prints them, so a cache that mixes both writers differs there in whitespace
    // only, never in a key or a value.
    for (key, value) in &entry.extra {
        fields.push((key, value.to_string()));
    }
    fields
}

/// `json.dumps(["image", "text"], indent=1)` for a field at depth 3: one item per line, closing bracket at depth 3.
fn render_string_array(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let body: Vec<String> = items.iter().map(|item| format!("    {}", json_string(item))).collect();
    format!("[\n{}\n   ]", body.join(",\n"))
}

/// A JSON string literal the way `json.dumps(ensure_ascii=False)` writes it.
fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

/// Python's `repr(float)` — shortest round trip, a `.0` on integral values, and two-digit exponents.
///
/// Rust's own spelling differs (`1.5e-7` against `1.5e-07`, `128000` against `128000.0`), and the file is shared
/// with the Python CLI, so this follows CPython: exponent form when the decimal exponent is below -4 or at least 16.
fn python_float(value: f64) -> String {
    if !value.is_finite() {
        return match value {
            f64::INFINITY => "Infinity".to_string(),
            f64::NEG_INFINITY => "-Infinity".to_string(),
            _ => "NaN".to_string(),
        };
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".to_string()
        } else {
            "0.0".to_string()
        };
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let exponential = format!("{:e}", value.abs());
    let (mantissa, exponent) = exponential.split_once('e').unwrap_or((exponential.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    if (-4..16).contains(&exponent) {
        let point = 1 + exponent;
        if point <= 0 {
            return format!("{sign}0.{}{digits}", "0".repeat((-point) as usize));
        }
        let point = point as usize;
        if point >= digits.len() {
            return format!("{sign}{digits}{}.0", "0".repeat(point - digits.len()));
        }
        format!("{sign}{}.{}", &digits[..point], &digits[point..])
    } else {
        let mantissa = if digits.len() > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits
        };
        format!(
            "{sign}{mantissa}e{}{:02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        )
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// The request path

/// Attempt timestamps, per home: a failed sync backs off for [`SYNC_BACKOFF`] instead of making every request wait.
/// A `Vec` of a handful of homes keeps this `const`-constructible (`HashMap::new` is not `const`).
fn attempts() -> &'static Mutex<Vec<(PathBuf, Instant)>> {
    static ATTEMPTS: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());
    &ATTEMPTS
}

/// Serialises syncs so N concurrent requests do one fetch, not N.
fn sync_lock() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

/// The model list for a request: the cache, else one throttled sync, else [`fallback_slugs`]. Never fails.
///
/// Call it from blocking code (`spawn_blocking` in async handlers): [`sync_from`] uses `reqwest::blocking`, which
/// panics inside a Tokio runtime.
pub fn ensure_slugs(home: &Path, settings: &Map<String, Value>) -> Vec<String> {
    let cached = cached_slugs(home);
    if !cached.is_empty() {
        return cached;
    }
    let Some(url) = catalog_url(settings) else {
        return fallback_slugs();
    };
    // One sync at a time. Whoever finds the cache still empty after the lock does the fetch; the others then see
    // the new cache and make no request at all.
    let _serialised = sync_lock().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let cached = cached_slugs(home);
    if !cached.is_empty() {
        return cached;
    }
    {
        let attempts = attempts().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if attempts
            .iter()
            .any(|(known, at)| known == home && at.elapsed() < SYNC_BACKOFF)
        {
            return fallback_slugs();
        }
    }
    match sync_from(home, &url) {
        Ok(count) if count > 0 => {
            let synced = cached_slugs(home);
            if !synced.is_empty() {
                remember_failure(home, false);
                return synced;
            }
            remember_failure(home, true);
        }
        Ok(_) => remember_failure(home, true),
        Err(_) => remember_failure(home, true),
    }
    fallback_slugs()
}

/// Record when a sync last failed, so [`ensure_slugs`] backs off; a success clears the timestamp.
///
/// Written **after** the attempt, not before: with the timestamp set first, a second caller waiting on the sync lock
/// would find an empty cache and a fresh timestamp and fall back even though the fetch it just waited for succeeded.
fn remember_failure(home: &Path, failed: bool) {
    let mut attempts = attempts().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    attempts.retain(|(known, _)| known != home);
    if failed {
        attempts.push((home.to_path_buf(), Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_float_matches_cpython_repr() {
        assert_eq!(python_float(128_000.0), "128000.0");
        assert_eq!(python_float(1.5e-7), "1.5e-07");
        assert_eq!(python_float(7.5e-8), "7.5e-08");
        assert_eq!(python_float(1.25e-6), "1.25e-06");
        assert_eq!(python_float(1e-5), "1e-05");
        assert_eq!(python_float(0.25), "0.25");
        assert_eq!(python_float(1796372054.495653), "1796372054.495653");
        assert_eq!(python_float(1e16), "1e+16");
        assert_eq!(python_float(0.0), "0.0");
        assert_eq!(python_float(-2.5), "-2.5");
    }
}
