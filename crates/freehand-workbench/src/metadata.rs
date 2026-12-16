//! The derived model metadata the `model-metadata` workbench action answers with.
//!
//! This is the `session.py` half of the feature (`session.context_window`), not `modelmetadata.py`: the pure table lives
//! in `freehand_core::modelmetadata`, while this module joins it with the catalogue cache (`models.json`) and the
//! built-in context-window table. The shape is the one the connection editor asks for:
//!
//! ```json
//! {"context_window": 400000, "max_output_tokens": 128000, "input_modalities": ["image", "text"], "reasoning": true}
//! ```
//!
//! It always answers: an unknown model and a missing cache both degrade to `{}`, never to an error or a guessed
//! window. The order of the keys is `clean`'s (context_window, max_output_tokens, input_modalities, reasoning), which
//! is what the page and the tests treat as the contract.
//!
//! `CONTEXT_WINDOWS` is `session.CONTEXT_WINDOWS`: windows reported by `GET /v1/models` on the
//! ChatGPT plan plus the documented ones of the services whose discovery omits them. It is consulted **after** the
//! catalogue cache and **before** the bundled `model-metadata.json`, exactly as the source orders the lookups.

use serde_json::{Map, Value};

use freehand_core::modelmetadata;

/// `session.CONTEXT_WINDOWS`, in source order (the order is not observable; the table is a
/// lookup, and the source's later duplicate keys would be dropped there too).
pub const CONTEXT_WINDOWS: &[(&str, i64)] = &[
    ("gpt-6.2-astra", 1_050_000),
    ("gpt-6.2-sol", 1_050_000),
    ("gpt-6.1-terra", 1_050_000),
    ("gpt-6.1-sol", 500_000),
    ("gpt-6-astra", 272_000),
    ("gpt-6-sol", 272_000),
    ("gpt-6-luna", 272_000),
    ("gpt-5.6-sol", 272_000),
    ("gpt-5.6-terra", 272_000),
    ("gpt-5.6-luna", 272_000),
    ("claude-fable-5-2", 1_000_000),
    ("claude-fable-5-1", 1_000_000),
    ("claude-fable-5", 1_000_000),
    ("claude-opus-5-5", 1_000_000),
    ("claude-opus-5", 1_000_000),
    ("claude-opus-4-8", 1_000_000),
    ("claude-opus-4-7", 1_000_000),
    ("claude-opus-4-6", 1_000_000),
    ("claude-sonnet-4-6", 1_000_000),
    ("claude-sonnet-5-5", 1_000_000),
    ("claude-sonnet-5", 1_000_000),
    ("claude-haiku-5-5", 1_000_000),
    ("claude-haiku-4-5", 200_000),
    ("claude-sonnet-4-5", 200_000),
    ("claude-opus-4-5", 200_000),
    ("gemini-4-neon", 1_048_576),
    ("gemini-4-hydrogen", 1_048_576),
    ("gemini-4-carbon", 1_048_576),
    ("gemini-4-argon", 1_048_576),
    ("gemini-3.8-flash", 1_048_576),
    ("gemini-3.1-pro-preview", 1_048_576),
    ("gemini-2.5-pro", 1_048_576),
    ("gemini-2.5-flash", 1_048_576),
    ("deepseek-v4-pro", 1_048_576),
    ("deepseek-v4.1-flash", 1_048_576),
    ("deepseek-v4-flash", 1_048_576),
    ("deepseek-chat", 128_000),
    ("deepseek-reasoner", 128_000),
    ("kimi-k3.1-pro", 1_048_576),
    ("kimi-k3", 1_048_576),
    ("kimi-k2.7-code", 262_144),
    ("kimi-k2.6", 262_144),
    ("qwen4-max", 1_000_000),
    ("qwen3.8-max", 1_000_000),
    ("qwen3.8-flash", 1_000_000),
    ("glm-5.3", 1_048_576),
    ("glm-5.3-flash", 1_048_576),
    ("glm-5", 200_000),
    ("glm-4.7", 200_000),
    ("MiniMax-M3", 1_000_000),
    ("MiniMax-M3.1-Flash", 1_048_576),
    ("minimax-m3", 1_000_000),
    ("minimax-m3.1-flash", 1_048_576),
    ("mistral-large-4", 1_048_576),
    ("mistral-large-4-0", 1_048_576),
    ("devstral-2512", 262_144),
    ("gpt-oss-120b", 131_072),
    ("grok-4.7", 500_000),
    ("grok-4.6", 500_000),
    ("grok-4.5", 500_000),
    ("grok-4", 256_000),
];

/// `CONTEXT_WINDOWS.get(name)` over [`CONTEXT_WINDOWS`].
fn table_window(name: &str) -> Option<i64> {
    CONTEXT_WINDOWS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, window)| *window)
}

/// `session.context_window`: the catalogue cache's window, then the built-in table (the model,
/// its base name, the lower-cased base name), then the bundled snapshot (the model, its base name).
pub fn context_window(cache: &Map<String, Value>, model: &str) -> Option<i64> {
    let cached = modelmetadata::clean(cache.get(model).unwrap_or(&Value::Null));
    if let Some(window) = cached.get("context_window").and_then(Value::as_i64) {
        return Some(window);
    }
    let base = freehand_core::base_model(model);
    if let Some(window) = table_window(model).or_else(|| table_window(&base)) {
        return Some(window);
    }
    if let Some(window) = table_window(&base.to_lowercase()) {
        return Some(window);
    }
    for name in [model, base.as_str()] {
        if let Some(window) = modelmetadata::lookup(name)
            .get("context_window")
            .and_then(Value::as_i64)
        {
            return Some(window);
        }
    }
    None
}

/// `session.model_metadata`: the bundled suggestion for the model (or its base name), the
/// catalogue cache's cleaned fields on top, the derived window overriding both, and finally `clean`'s canonical order.
pub fn model_metadata(cache: &Map<String, Value>, model: &str) -> Map<String, Value> {
    let mut metadata = modelmetadata::lookup(model);
    if metadata.is_empty() {
        metadata = modelmetadata::lookup(&freehand_core::base_model(model));
    }
    metadata.extend(modelmetadata::clean(cache.get(model).unwrap_or(&Value::Null)));
    if let Some(window) = context_window(cache, model) {
        metadata.insert("context_window".into(), Value::from(window));
    }
    modelmetadata::clean(&Value::Object(metadata))
}

/// `models_cache()["models"]` (`session.py:...`): the cache's raw model records, for the derivation above.
pub fn read_cache(home: &std::path::Path) -> Map<String, Value> {
    crate::catalog::read_models(home)
}

/// The same derivation over a home's own cache, which is what the workbench action calls.
pub fn model_metadata_at(home: &std::path::Path, model: &str) -> Map<String, Value> {
    model_metadata(&read_cache(home), model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cache() -> Map<String, Value> {
        json!({
            "gpt-5": {"context_window": 999_000, "max_output_tokens": 64000,
                      "input_modalities": ["text"], "reasoning": false},
            "gpt-5.6-sol": {"context_window": 1_050_000}
        })
        .as_object()
        .cloned()
        .unwrap_or_default()
    }

    #[test]
    fn the_cache_overrides_the_bundled_suggestion() {
        let metadata = model_metadata(&cache(), "gpt-5");
        assert_eq!(metadata["context_window"], 999_000);
        assert_eq!(metadata["max_output_tokens"], 64_000);
        assert_eq!(metadata["reasoning"], false);
    }

    #[test]
    fn the_builtin_table_fills_a_window_the_bundle_lacks() {
        // `gpt-6.1-terra` is in CONTEXT_WINDOWS; with no cache entry and no bundled record the table wins.
        let metadata = model_metadata(&Map::new(), "gpt-6.1-terra");
        assert_eq!(metadata.get("context_window"), Some(&json!(1_050_000)));
    }

    #[test]
    fn an_unknown_model_is_empty_not_an_error() {
        assert!(model_metadata(&Map::new(), "definitely-not-a-model").is_empty());
        assert_eq!(context_window(&Map::new(), ""), None);
    }
}
