//! Offline model capability table and reasoning-effort levels, ported one-to-one from
//! `src/freehand/modelmetadata.py` (FreeHand 0.1.3, 172 lines).
//!
//! The point of this module is the same as upstream's: the connection editor and catalog sync need *suggestions*
//! for `context_window`, `max_output_tokens`, modalities, reasoning support, and the reasoning-effort levels each
//! service accepts — without asking any network service. Every function here is a pure function of its input; the
//! only I/O is the lazily read bundled snapshot `model-metadata.json`.
//!
//! Faithfulness notes (each one is a place where a careless port drifts):
//!
//! * `clean` takes Python's `type(x) is int`: JSON booleans are not ints, floats are not ints, and the range is
//!   `0 < v <= 100_000_000` inclusive. `serde_json` numbers with `arbitrary_precision` fail `as_i64` for `1.0`
//!   and for out-of-range integers, which matches.
//! * `input_modalities` is `sorted(set(...))`, i.e. a lexicographic (code-point) sort after de-duplication;
//!   `build` intersects all reported modality lists and only then sorts.
//! * `build` uses `min` for the two limits only when at least one entry reports the field (a missing field is not
//!   zero), `all()` for reasoning, and adds a bare alias only when it cannot shadow an exact id.
//! * `build_efforts` keys services by `urlparse(api).hostname` (lower case, see [`hostname_of`]) or, without an
//!   address, by the catalog provider name; two providers on one host keep only the levels both accept.
//! * `efforts` tries `HOST_PROVIDERS` in declaration order (the table has duplicate suffixes on purpose), then the
//!   API host itself, and tries `model`, the part before `@`, its bare name, and `plain@default`.
//! * `Some("")` means "this model's reasoning cannot be set", `None` means "unknown"; they are deliberately
//!   different and [`efforts`] returns `None` vs `Some(vec![])` accordingly.
//!
//! Rust-specific sizing/loading decisions are documented on [`bundled`].
//!
//! Source snapshot: upstream `src/freehand/model-metadata.json` (1 387 897 bytes, 5142 models, 303 effort
//! services), copied byte-for-byte to `crates/freehand-core/data/model-metadata.json`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value};

/// Capability fields the table exposes, in the order `clean` writes them (`modelmetadata.clean`).
pub const LIMITS: [&str; 2] = ["context_window", "max_output_tokens"];

/// FreeHand's reasoning effort levels, in display order (`modelmetadata.clean`).
pub const LEVELS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

/// What a model without published levels is offered (`modelmetadata.clean`).
pub const DEFAULT_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// API host suffix → catalog service name, in lookup order (`modelmetadata.lookup`).
///
/// Several names may serve one host, and duplicate hosts appear on purpose: the first match wins, so de-duplicating
/// this table would change behaviour.
pub const HOST_PROVIDERS: [(&str, &str); 13] = [
    ("api.openai.com", "openai"),
    ("chatgpt.com", "openai"),
    ("api.anthropic.com", "anthropic"),
    ("generativelanguage.googleapis.com", "google"),
    ("api.x.ai", "xai"),
    ("api.groq.com", "groq"),
    ("api.mistral.ai", "mistral"),
    ("amazonaws.com", "amazon-bedrock"),
    ("openai.azure.com", "azure"),
    ("services.ai.azure.com", "azure-cognitive-services"),
    ("services.ai.azure.com", "azure"),
    ("aiplatform.googleapis.com", "google-vertex"),
    ("aiplatform.googleapis.com", "google-vertex-anthropic"),
];

const MODALITIES: &str = "input_modalities";
const REASONING: &str = "reasoning";

/// Only public, well-formed capability fields may reach the connection editor (`clean`, `modelmetadata.clean`).
pub fn clean(value: &Value) -> Map<String, Value> {
    clean_optional(Some(value))
}

/// `clean` with a missing value: Python's `clean(None)` is `{}`.
fn clean_optional(value: Option<&Value>) -> Map<String, Value> {
    let mut result = Map::new();
    let Some(Value::Object(object)) = value else {
        return result;
    };
    for key in LIMITS {
        // `type(value[k]) is int and 0 < value[k] <= 100_000_000`: bool is not int for `type`, NaN/float/str fail
        // `as_i64`, and the upper bound is inclusive.
        let Some(number) = object.get(key).and_then(as_int) else {
            continue;
        };
        if number > 0 && number <= 100_000_000 {
            result.insert(key.to_string(), Value::from(number));
        }
    }
    if let Some(Value::Array(items)) = object.get(MODALITIES) {
        if !items.is_empty()
            && items
                .iter()
                .all(|item| item.as_str().is_some_and(|text| !text.is_empty()))
        {
            let mut sorted: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            sorted.sort_unstable();
            sorted.dedup();
            result.insert(
                MODALITIES.to_string(),
                Value::Array(sorted.into_iter().map(|text| Value::String(text.to_string())).collect()),
            );
        }
    }
    if let Some(Value::Bool(flag)) = object.get(REASONING) {
        result.insert(REASONING.to_string(), Value::Bool(*flag));
    }
    result
}

/// `capabilities`, `modelmetadata.capabilities`: lift a catalog entry's `limit`/`modalities`/`reasoning` into the
/// flat capability object `clean` accepts.
pub fn capabilities(info: &Map<String, Value>) -> Map<String, Value> {
    let limits = info.get("limit").and_then(Value::as_object);
    let modalities = info.get("modalities").and_then(Value::as_object);
    let mut raw = Map::new();
    for (field, source, key) in [
        ("context_window", limits, "context"),
        ("max_output_tokens", limits, "output"),
    ] {
        raw.insert(
            field.to_string(),
            source
                .and_then(|object| object.get(key))
                .cloned()
                .unwrap_or(Value::Null),
        );
    }
    raw.insert(
        MODALITIES.to_string(),
        modalities
            .and_then(|object| object.get("input"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    raw.insert(
        REASONING.to_string(),
        info.get(REASONING).cloned().unwrap_or(Value::Null),
    );
    clean(&Value::Object(raw))
}

/// `build`, `modelmetadata.build`: a model id → conservative capability suggestion, plus bare aliases.
///
/// Output order is sorted by model id, so the result does not depend on catalog iteration order (`build` is
/// deterministic). Exact ids always win over a bare alias.
pub fn build(catalog: &Map<String, Value>) -> Map<String, Value> {
    let mut groups: Map<String, Value> = Map::new();
    for provider in catalog.values() {
        let Value::Object(provider) = provider else {
            continue;
        };
        let Some(Value::Object(models)) = provider.get("models") else {
            continue;
        };
        for (name, info) in models {
            if name.is_empty() {
                continue;
            }
            let Value::Object(info) = info else {
                continue;
            };
            let entry = capabilities(info);
            if entry.is_empty() {
                continue;
            }
            let bucket = groups.entry(name.clone()).or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(entries) = bucket {
                entries.push(Value::Object(entry));
            }
        }
    }

    let mut aliases: Map<String, Value> = Map::new();
    for (name, entries) in &groups {
        let bare = name.rsplit('/').next().unwrap_or("");
        if !bare.is_empty() && !groups.contains_key(bare) {
            let alias = aliases
                .entry(bare.to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let (Value::Array(alias), Value::Array(entries)) = (alias, entries) {
                alias.extend(entries.iter().cloned());
            }
        }
    }

    let mut combined: Vec<(&String, &Value)> = groups.iter().chain(aliases.iter()).collect();
    combined.sort_by(|left, right| left.0.cmp(right.0));

    let mut result = Map::new();
    for (name, entries) in combined {
        let Value::Array(entries) = entries else {
            continue;
        };
        let mut merged = Map::new();
        for key in LIMITS {
            let mut least: Option<i64> = None;
            for entry in entries {
                if let Some(number) = entry.get(key).and_then(as_int) {
                    least = Some(match least {
                        Some(current) => current.min(number),
                        None => number,
                    });
                }
            }
            if let Some(least) = least {
                merged.insert(key.to_string(), Value::from(least));
            }
        }
        let mut intersection: Option<BTreeSet<String>> = None;
        for entry in entries {
            if let Some(Value::Array(items)) = entry.get(MODALITIES) {
                let set: BTreeSet<String> = items.iter().filter_map(Value::as_str).map(str::to_string).collect();
                intersection = Some(match intersection {
                    Some(current) => current.intersection(&set).cloned().collect(),
                    None => set,
                });
            }
        }
        if let Some(intersection) = intersection {
            merged.insert(
                MODALITIES.to_string(),
                Value::Array(intersection.into_iter().map(Value::String).collect()),
            );
        }
        let mut reasoning: Option<bool> = None;
        for entry in entries {
            if let Some(flag) = entry.get(REASONING).and_then(Value::as_bool) {
                reasoning = Some(reasoning.map_or(flag, |current| current && flag));
            }
        }
        if let Some(reasoning) = reasoning {
            merged.insert(REASONING.to_string(), Value::Bool(reasoning));
        }
        result.insert(name.clone(), Value::Object(clean(&Value::Object(merged))));
    }
    result
}

/// `effort_levels`, `modelmetadata.effort_levels`: a model's levels as `"low high max"`.
///
/// `None` when the options are unknown (not a list, or only a token budget, which FreeHand cannot set), `Some("")`
/// when reasoning is on but cannot be set, `"none high"` when the model only toggles thinking.
pub fn effort_levels(options: Option<&Value>) -> Option<String> {
    let Some(Value::Array(options)) = options else {
        return None;
    };
    if options.is_empty() {
        return Some(String::new());
    }
    let mut levels = [false; LEVELS.len()];
    let mut toggle = false;
    let mut known = false;
    for option in options {
        let Value::Object(option) = option else {
            continue;
        };
        let kind = option.get("type").and_then(Value::as_str);
        if kind == Some("effort") {
            // `values` must itself be a list; a string like `{"type": "effort", "values": "low"}` is unknown.
            if let Some(Value::Array(values)) = option.get("values") {
                known = true;
                for value in values {
                    if let Some(index) = level_index(value.as_str()) {
                        levels[index] = true;
                    }
                }
            }
        } else if kind == Some("toggle") {
            known = true;
            toggle = true;
        }
    }
    if !known {
        return None;
    }
    if toggle {
        levels[0] = true; // "none"
        if levels.iter().filter(|present| **present).count() == 1 {
            levels[3] = true; // the default level, "high"
        }
    }
    Some(
        LEVELS
            .iter()
            .enumerate()
            .filter(|(index, _)| levels[*index])
            .map(|(_, level)| *level)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn level_index(level: Option<&str>) -> Option<usize> {
    let level = level?;
    LEVELS.iter().position(|known| *known == level)
}

/// `clean_efforts`, `modelmetadata.clean_efforts`: keep only `{str service: {str model: str levels}}` whose levels
/// are all known. An empty string passes (`all([])`), which is how "cannot be set" is stored.
pub fn clean_efforts(value: Option<&Value>) -> Map<String, Value> {
    let mut result = Map::new();
    let Some(Value::Object(object)) = value else {
        return result;
    };
    for (service, models) in object {
        let Value::Object(models) = models else {
            continue;
        };
        let mut kept = Map::new();
        for (name, levels) in models {
            let Some(levels) = levels.as_str() else {
                continue;
            };
            if py_split_whitespace(levels).iter().all(|level| LEVELS.contains(level)) {
                kept.insert(name.clone(), Value::String(levels.to_string()));
            }
        }
        result.insert(service.clone(), Value::Object(kept));
    }
    result
}

/// `build_efforts`, `modelmetadata.build_efforts`: `{service: {model: levels}}`, the service being an API host or,
/// without an address, the catalog's provider name. Providers are visited in sorted name order; when two of them
/// share a host, only the levels both accept survive (in the first one's order).
pub fn build_efforts(catalog: &Map<String, Value>) -> Map<String, Value> {
    let mut providers: Vec<(&String, &Value)> = catalog.iter().collect();
    providers.sort_by(|left, right| left.0.cmp(right.0));

    let mut result: Map<String, Value> = Map::new();
    for (name, provider) in providers {
        let Value::Object(provider) = provider else {
            continue;
        };
        let Some(Value::Object(models)) = provider.get("models") else {
            continue;
        };
        let api = provider.get("api").and_then(Value::as_str);
        let service_name = api.and_then(hostname_of).unwrap_or_else(|| name.clone());
        let service = result.entry(service_name).or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(service) = service else {
            continue;
        };
        for (model, info) in models {
            let levels = match info {
                Value::Object(info) => effort_levels(info.get("reasoning_options")),
                _ => None,
            };
            let Some(levels) = levels else {
                continue;
            };
            let levels = match service.get(model).and_then(Value::as_str) {
                // `" ".join(v for v in service[model].split() if v in levels.split())`
                Some(existing) => {
                    let accepted = py_split_whitespace(&levels);
                    py_split_whitespace(existing)
                        .into_iter()
                        .filter(|level| accepted.contains(level))
                        .collect::<Vec<_>>()
                        .join(" ")
                }
                None => levels,
            };
            service.insert(model.clone(), Value::String(levels));
        }
    }

    let mut filtered = Map::new();
    for (service, models) in &result {
        if models.as_object().is_some_and(|models| !models.is_empty()) {
            filtered.insert(service.clone(), models.clone());
        }
    }
    filtered
}

/// `efforts`, `modelmetadata.efforts`: the levels the service at `api_base` publishes for `model`.
///
/// `Some(vec![])` means the model's reasoning cannot be set; `None` means the service/model is unknown.
pub fn efforts(tables: &[&Map<String, Value>], api_base: Option<&str>, model: &str) -> Option<Vec<String>> {
    let host = api_base.and_then(hostname_of).unwrap_or_default().to_lowercase();
    if host.is_empty() || model.is_empty() {
        return None;
    }
    let mut services: Vec<&str> = Vec::new();
    for (suffix, name) in HOST_PROVIDERS {
        if host == suffix || host.ends_with(&format!(".{suffix}")) {
            services.push(name);
        }
    }
    services.push(&host);

    let plain = model.split_once('@').map_or(model, |(head, _)| head);
    let bare = plain.rsplit('/').next().unwrap_or("");
    let mut names: Vec<String> = Vec::new();
    for candidate in [model, plain, bare] {
        if !names.iter().any(|known| known == candidate) {
            names.push(candidate.to_string());
        }
    }
    let default_name = format!("{plain}@default");
    if !names.contains(&default_name) {
        names.push(default_name);
    }

    for table in tables {
        for service in &services {
            let Some(Value::Object(found)) = table.get(*service) else {
                continue;
            };
            for name in &names {
                // A non-string value is unreachable through `clean_efforts`; skipping it keeps this infallible.
                if let Some(Value::String(levels)) = found.get(name) {
                    return Some(py_split_whitespace(levels).into_iter().map(str::to_string).collect());
                }
            }
        }
    }
    None
}

/// `urllib.parse.urlparse(...).hostname` for the shapes `api_base` and a catalog's `api` take.
///
/// This is a hand-written subset because pulling in the `url` crate would bring IDNA/validation semantics that
/// differ from `urllib`; the behaviour implemented here is what CPython 3.13 does for these inputs:
///
/// * leading C0 controls/space and trailing `\t`, `\r`, `\n` are stripped;
/// * the scheme is recognised only when it starts with an ASCII letter and uses `[A-Za-z0-9+.-]` (so
///   `"api.anthropic.com"` and `"localhost:4000/v1"` have no host, while `"//host/path"` does);
/// * the fragment (`#`) and query (`?`) are cut before the authority is read;
/// * the authority ends at the first `/`; the userinfo is dropped at the last `@`;
/// * a `[bracketed]` IPv6 host is read up to `]`, otherwise the host ends at the first `:`;
/// * the part before the first `%` is lower-cased (CPython keeps percent-encoded tails verbatim).
///
/// `urlparse` raises `ValueError` for a malformed bracketed host; this returns `None` instead (documented
/// defensive difference: `efforts` must not panic).
pub fn hostname_of(url: &str) -> Option<String> {
    let url = url.trim_start_matches(|character: char| character <= ' ');
    let url = url.trim_end_matches(['\t', '\n', '\r']);
    let url = url.split('#').next().unwrap_or("");
    let url = url.split('?').next().unwrap_or("");

    let url = match split_scheme(url) {
        Some((_scheme, rest)) => rest,
        None => url,
    };
    let authority = url.strip_prefix("//")?;
    let authority = authority.split('/').next().unwrap_or("");

    // `netloc.rpartition('@')[2]`
    let hostinfo = match authority.rsplit_once('@') {
        Some((_userinfo, hostinfo)) => hostinfo,
        None => authority,
    };
    let hostname = if let Some(open) = hostinfo.find('[') {
        // `hostinfo.partition('[')`: anything before the bracket makes CPython raise `Invalid IPv6 URL`, as does a
        // missing `]` or a tail after it that is not a port; all of those become `None` here.
        if open != 0 {
            return None;
        }
        let bracketed = &hostinfo[open + 1..];
        let close = bracketed.find(']')?;
        let after = &bracketed[close + 1..];
        if !after.is_empty() && !after.starts_with(':') {
            return None;
        }
        &bracketed[..close]
    } else {
        match hostinfo.find(':') {
            Some(colon) => &hostinfo[..colon],
            None => hostinfo,
        }
    };
    if hostname.is_empty() {
        return None;
    }
    let hostname = match hostname.find('%') {
        Some(percent) => format!("{}{}", hostname[..percent].to_lowercase(), &hostname[percent..]),
        None => hostname.to_lowercase(),
    };
    Some(hostname)
}

/// CPython 3.13's `_splittype`: a scheme is `[A-Za-z][A-Za-z0-9+.-]*` followed by `:`.
fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let mut characters = scheme.chars();
    let first = characters.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !characters.all(|character| character.is_ascii_alphanumeric() || "+-.".contains(character)) {
        return None;
    }
    Some((scheme, &url[colon + 1..]))
}

/// `json.loads(...)` + the `models`/`efforts` extraction both readers do, without touching the filesystem.
///
/// Any parse failure yields two empty maps, exactly like upstream's `(OSError, ValueError)` guard: a broken or
/// missing snapshot must degrade to "no suggestions", never panic.
pub fn from_document(text: &str) -> (Map<String, Value>, Map<String, Value>) {
    let Ok(Value::Object(document)) = serde_json::from_str::<Value>(text) else {
        return (Map::new(), Map::new());
    };
    let models = match document.get("models") {
        Some(Value::Object(models)) => models
            .iter()
            .map(|(name, info)| (name.clone(), Value::Object(clean(info))))
            .collect(),
        _ => Map::new(),
    };
    let efforts = clean_efforts(document.get("efforts"));
    (models, efforts)
}

/// Read one snapshot file: `Ok` with the parsed document when the file could be read (even if its JSON is broken),
/// `Err(())` when it could not be read and the next candidate should be tried.
fn read_document(path: &Path) -> Result<(Map<String, Value>, Map<String, Value>), ()> {
    let text = std::fs::read_to_string(path).map_err(|_| ())?;
    Ok(from_document(&text))
}

/// Load a snapshot file, returning empty maps when it is missing or malformed (upstream's `bundled`/`bundled_efforts`
/// failure branch). Useful for tests and for callers that carry their own snapshot path.
pub fn from_path(path: &Path) -> (Map<String, Value>, Map<String, Value>) {
    read_document(path).unwrap_or_default()
}

/// The vendored snapshot, compiled into the binary.
///
/// `bundled` is loaded once per process (`lru_cache(maxsize=1)` upstream). Candidates are tried in the order
/// `FREEHAND_MODEL_METADATA`, next to the executable, the crate's `data/` directory, the sidecar build, the upstream
/// checkout; the first *readable* file wins, and if it does not parse the tables are empty (upstream returns `{}`
/// for a broken snapshot; it never silently falls back to the next file).
///
/// The last resort is the snapshot embedded at compile time. Upstream ships it as package data, which cannot go
/// missing; embedding is the Rust equivalent of that guarantee for packaged binaries, so a deployment that forgets
/// to copy the sidecar file still gets correct effort levels instead of silently losing the feature. The cost is
/// ~1.4 MB in every binary that links `freehand-core`.
const EMBEDDED: &str = include_str!("../data/model-metadata.json");

struct Snapshot {
    models: Map<String, Value>,
    efforts: Map<String, Value>,
}

fn snapshot() -> &'static Snapshot {
    static SNAPSHOT: OnceLock<Snapshot> = OnceLock::new();
    SNAPSHOT.get_or_init(|| {
        for path in candidate_paths() {
            if let Ok((models, efforts)) = read_document(&path) {
                return Snapshot { models, efforts };
            }
        }
        let (models, efforts) = from_document(EMBEDDED);
        Snapshot { models, efforts }
    })
}

/// Where a deployed or development checkout may keep the snapshot, in upstream-compatible order.
fn candidate_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os("FREEHAND_MODEL_METADATA") {
        paths.push(PathBuf::from(path));
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            paths.push(directory.join("model-metadata.json"));
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    paths.push(manifest.join("data/model-metadata.json"));
    paths.push(manifest.join("../../build/sidecar/dist/freehand/_internal/freehand/model-metadata.json"));
    paths.push(manifest.join("../../../FreeHand/src/freehand/model-metadata.json"));
    paths
}

/// `bundled`, `modelmetadata.capabilities`: `{model: clean(capabilities)}` from the shipped snapshot.
///
/// Cached for the life of the process; the returned map must not be mutated by callers that want to hand out
/// copies (use [`lookup`] for a fresh one).
pub fn bundled() -> &'static Map<String, Value> {
    &snapshot().models
}

/// `bundled_efforts`, `modelmetadata.bundled_efforts`: `{service: {model: levels}}` from the shipped snapshot.
pub fn bundled_efforts() -> &'static Map<String, Value> {
    &snapshot().efforts
}

/// `lookup`, `modelmetadata.capabilities`: one model's cleaned capabilities, as an independent copy (`{}` when
/// unknown). Mutating the result never changes the cache.
pub fn lookup(model: &str) -> Map<String, Value> {
    clean_optional(bundled().get(model))
}

/// `type(value) is int` for a JSON number: serde parses `1.0` and out-of-range integers as failures, never as ints.
fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(_) => crate::jsonnum::as_i64(value),
        _ => None,
    }
}

/// `str.split()` with no argument: split on runs of Unicode whitespace, dropping the empty ends.
///
/// Python's `str.isspace` additionally treats the four ASCII information separators as whitespace; Rust's
/// `char::is_whitespace` does not, so they are listed explicitly to keep `clean_efforts`/`build_efforts`/`efforts`
/// byte-compatible with the source.
fn py_split_whitespace(text: &str) -> Vec<&str> {
    text.split(|character: char| character.is_whitespace() || ('\x1c'..='\x1f').contains(&character))
        .filter(|part| !part.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    #[test]
    fn hostname_of_matches_urllib_for_common_shapes() {
        assert_eq!(
            hostname_of("https://api.openai.com/v1").as_deref(),
            Some("api.openai.com")
        );
        assert_eq!(
            hostname_of("HTTPS://API.OpenAI.COM/v1").as_deref(),
            Some("api.openai.com")
        );
        assert_eq!(hostname_of("//Foo.Example/x").as_deref(), Some("foo.example"));
        assert_eq!(
            hostname_of("https://user:pw@HOST.Example:8080/x").as_deref(),
            Some("host.example")
        );
        assert_eq!(hostname_of("https://[::1]:80/x").as_deref(), Some("::1"));
        assert_eq!(
            hostname_of("https://[fe80::1%25eth0]/x").as_deref(),
            Some("fe80::1%25eth0")
        );
        assert_eq!(hostname_of("https://a%2Fb.example/x").as_deref(), Some("a%2Fb.example"));
        assert_eq!(hostname_of("api.anthropic.com"), None);
        assert_eq!(hostname_of("localhost:4000/v1"), None);
        assert_eq!(hostname_of(""), None);
        assert_eq!(hostname_of("https://[::1"), None);
    }

    #[test]
    fn broken_document_is_empty_not_a_panic() {
        assert_eq!(from_document("not json"), (Map::new(), Map::new()));
        assert_eq!(from_document("[]"), (Map::new(), Map::new()));
        assert_eq!(from_document("{\"models\": 3}"), (Map::new(), Map::new()));
        let missing = std::env::temp_dir().join("freehand-modelmetadata-definitely-missing.json");
        assert_eq!(from_path(&missing), (Map::new(), Map::new()));
    }

    #[test]
    fn the_compiled_in_snapshot_is_the_same_data_as_the_file_candidate() {
        let (models, efforts) = from_document(EMBEDDED);
        assert_eq!(models.len(), bundled().len());
        assert_eq!(efforts, *bundled_efforts());
        assert!(models.len() > 3900);
    }
}
