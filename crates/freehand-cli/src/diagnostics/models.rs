use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// `models`

/// The provider families the built-in table can be filtered by, and the API names that fold into them.
#[allow(dead_code)] // the alias table the service positional names are checked against
pub(crate) const PROVIDER_ALIASES: &[(&str, &[&str])] = &[
    (
        "openai",
        &["openai", "openai-responses", "openai-chat", "gpt", "responses", "chat"],
    ),
    ("anthropic", &["anthropic", "claude"]),
    ("gemini", &["gemini", "google"]),
    ("deepseek", &["deepseek"]),
    ("kimi", &["kimi", "moonshot"]),
    ("qwen", &["qwen", "dashscope", "aliyun"]),
    ("glm", &["glm", "zai", "zhipu"]),
    ("minimax", &["minimax"]),
    ("mistral", &["mistral"]),
    ("xai", &["xai", "grok"]),
];

/// The family a price-table entry belongs to. `PRICING` has no vendor column, so the name decides; the order
/// matters only for a name that could match two prefixes, and none does.
#[cfg(test)]
pub(crate) fn family_of(slug: &str) -> &'static str {
    for (family, _) in PROVIDER_ALIASES {
        if slug_matches_family(slug, family) {
            return family;
        }
    }
    "other"
}

#[allow(dead_code)]
pub(crate) fn slug_matches_family(slug: &str, family: &str) -> bool {
    match family {
        // `gpt-oss-120b` is OpenAI's open model and starts with `gpt`, so one prefix covers both spellings.
        "openai" => slug.starts_with("gpt"),
        "anthropic" => slug.starts_with("claude-"),
        "glm" => slug.starts_with("glm-"),
        "xai" => slug.starts_with("grok-"),
        other => slug.starts_with(&format!("{other}-")),
    }
}

/// `--provider` as the set of families it selects, or `None` for "all".
#[cfg(test)]
pub(crate) fn provider_filter(raw: &str) -> Result<Option<&'static str>, String> {
    let wanted = raw.trim().to_lowercase();
    if wanted.is_empty() || wanted == "all" {
        return Ok(None);
    }
    for (family, aliases) in PROVIDER_ALIASES {
        if aliases.contains(&wanted.as_str()) {
            return Ok(Some(family));
        }
    }
    let names: Vec<&str> = std::iter::once("all")
        .chain(PROVIDER_ALIASES.iter().map(|(family, _)| *family))
        .collect();
    Err(format!(
        "This build has no model list for {raw:?}; it prints the built-in price table. Choose one of {}.",
        names.join(", ")
    ))
}

/// One table row: base rates, and the long-context tier when the model has one (`agent.PRICING`).
#[cfg(test)]
pub(crate) fn pricing_row(slug: &str, pricing: &Pricing) -> String {
    let base = pricing.base;
    let mut row = format!(
        "{:<28}  {:>8.2}  {:>8.2}  {:>8.2}  {:>8.2}",
        slug,
        base.input * 1e6,
        base.cached_input * 1e6,
        base.cache_write * 1e6,
        base.output * 1e6
    );
    if let Some(long) = pricing.long {
        row.push_str(&format!(
            "  long {:.2}/{:.2}/{:.2}/{:.2} above {}",
            long.input * 1e6,
            long.cached_input * 1e6,
            long.cache_write * 1e6,
            long.output * 1e6,
            pricing.long_above
        ));
    }
    row
}

/// `freehand models [--provider P] [--sync] [--catalog-url URL]` (`cli.cmd_status`): the models of the provider new
/// sessions use (or `--provider`), with whatever credential a session would.
pub fn models(provider: Option<String>, sync: bool, catalog_url: Option<String>) -> Result<i32, String> {
    if sync {
        return sync_models(catalog_url);
    }
    let listed = match live_models(provider.as_deref()) {
        Ok(listed) => listed,
        Err(message) => {
            // `cli.cmd_status,372,402-403`: the sentence is upstream's, on stderr, exit 1.
            eprintln!("{message}");
            return Ok(1);
        }
    };
    // `session.refresh_models`: a live list updates `models.json` (the slugs at least), so
    // context windows/efforts read from the cache afterwards instead of the old table.
    {
        let path = paths::models_json();
        let mut data = freehand_core::fsutil::read_text(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        let mut models = data
            .get("models")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for model in &listed {
            models
                .entry(model.slug.clone())
                .or_insert_with(|| serde_json::json!({}));
        }
        data.insert("models".to_string(), Value::Object(models));
        data.insert(
            "fetched".to_string(),
            serde_json::json!(std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs_f64())
                .unwrap_or(0.0)),
        );
        let _ = freehand_session::store::atomic_write_json(&path, &Value::Object(data));
    }
    for model in listed {
        if model.name == model.slug {
            println!("{}", model.slug);
        } else {
            println!("{}  ({})", model.slug, model.name);
        }
    }
    Ok(0)
}

/// `cmd_models`'s `--sync` half (`cli.cmd_models`).
pub(crate) fn sync_models(catalog_url: Option<String>) -> Result<i32, String> {
    #[cfg(feature = "workbench")]
    {
        let home = paths::home();
        let settings = settings_map(&home);
        let Some(url) = catalog_url.or_else(|| freehand_workbench::catalog::catalog_url(&settings)) else {
            println!("{}", sync_disabled_report());
            return Ok(0);
        };
        let path = paths::models_json_under(&home);
        // The command runs under `#[tokio::main]`, so the sync owns its thread; see `sync_from_threaded`.
        match freehand_workbench::catalog::sync_from_threaded(&home, &url) {
            Ok(0) => {
                println!("{}", sync_disabled_report());
                Ok(0)
            }
            Ok(count) => {
                println!("{}", sync_report(count, &path));
                Ok(0)
            }
            Err(error) => {
                eprintln!("Could not sync model catalog: {error}");
                Ok(1)
            }
        }
    }
    #[cfg(not(feature = "workbench"))]
    {
        let _ = catalog_url;
        eprintln!("`freehand models --sync` was not built into this binary (requires the `workbench` feature)");
        Ok(1)
    }
}

/// The live model list of one provider, resolved the way a session's config would resolve its address and credential
/// (`cli.cmd_status`). `Err` is a sentence ready for stderr.
pub(crate) fn live_models(provider: Option<&str>) -> Result<Vec<crate::auth::ModelEntry>, String> {
    let settings = settings_map(&paths::home());
    let name = provider
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| setting_str(&settings, "provider"))
        .unwrap_or_else(|| freehand_providers::RESPONSES.to_string());
    if name == crate::copilot::PROVIDER {
        // `cli.cmd_models`: the bridge's `models` answer is `{"status", "models": [{"slug", "name"}]}`. It prints the
        // slug only, so the entry's display name is its slug (`name == slug` is what the printer leaves bare).
        let home = paths::home();
        return match crate::copilot::invoke(&home, "models", None, crate::copilot::DEFAULT_TIMEOUT) {
            Ok(result) => {
                crate::copilot::remember(&home, result.get("status").unwrap_or(&Value::Null));
                Ok(result
                    .get("models")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|model| {
                        let slug = model.get("slug")?.as_str()?.to_string();
                        Some(crate::auth::ModelEntry {
                            slug: slug.clone(),
                            name: slug,
                        })
                    })
                    .collect())
            }
            Err(error) => Err(format!("Could not list Copilot models: {error}")),
        };
    }
    let prov = Provider::parse(&name).ok_or_else(|| format!("This build has no model list for {name}."))?;
    // `ui.Interactive.models`: Vertex AI's Chat and Claude routes list no models of their own, and the sign-in problem (or
    // the "enter a model ID" guidance when the sign-in is there) is the sentence the person gets. `cli.cmd_status`
    // has no Google branch; this follows the interface's rule so the command does not send an unauthenticated list
    // request that can only fail. Recorded as a deliberate alignment with the UI.
    let mode = setting_str(&settings, "auth").unwrap_or_else(|| "auto".to_string());
    if mode == "google" && provider.is_none() {
        return Err(freehand_providers::google::problem().unwrap_or_else(|| {
            "Vertex AI does not list its models here; enter a model ID, like google/gemini-4-neon or \
             claude-opus-5-5."
                .to_string()
        }));
    }
    // `mine`: the api_base and the key variable in config.json are this provider's own (`cli.cmd_models`).
    let mine = setting_str(&settings, "provider").unwrap_or_else(|| freehand_providers::RESPONSES.to_string()) == name;
    let gateway = settings
        .get("gateway")
        .and_then(Value::as_object)
        .filter(|gateway| gateway.get("api_base").is_some_and(py_truthy));
    let base = gateway
        .and_then(|gateway| gateway.get("api_base"))
        .map(py_str)
        .filter(|base| !base.is_empty())
        .or_else(|| mine.then(|| setting_str(&settings, "api_base")).flatten())
        .unwrap_or_else(|| prov.api_base().to_string());
    let mut key_cfg = settings.clone();
    key_cfg.insert("api_base".to_string(), Value::String(base.clone()));
    if let Some(gateway) = gateway {
        if let Some(value) = gateway.get("api_key_env").filter(|value| py_truthy(value)) {
            key_cfg.insert("api_key_env".to_string(), value.clone());
        }
    }
    let env = freehand_session::presets::key_env(&key_cfg, &name).unwrap_or_default();
    if base.is_empty() {
        return Err("This provider has no address of its own: set \"api_base\" in config.json.".to_string());
    }
    let store = Store::new();
    if name == freehand_providers::RESPONSES && gateway.is_none() {
        // The server rotates the refresh token before it answers; the list uses the sign-in itself.
        if store.has_login() {
            let token = store
                .access_token(false)
                .map_err(|error| format!("Could not refresh the sign-in: {error}"))?;
            return crate::auth::list_models(&token, &base, &name)
                .map_err(|error| crate::auth::discovery_message(&error));
        }
    }
    let key = crate::auth::request_key(&store, prov, if env.is_empty() { None } else { Some(&env) })?;
    if key.is_none() && base.trim_end_matches('/') == prov.api_base().trim_end_matches('/') {
        return Err(credentials_problem(&settings, &store).unwrap_or_else(|| format!("Set {env}.")));
    }
    // `cli.cmd_models` (#912/#913): the Anthropic SDK falls back to ANTHROPIC_API_KEY or ANTHROPIC_AUTH_TOKEN on its
    // own, so an address that names no key of its own would send the environment's Anthropic key to it. Refuse
    // instead of asking a service with someone else's credential.
    if name == freehand_providers::ANTHROPIC && key.is_none() {
        return Err(anthropic_key_problem(&env));
    }
    crate::auth::list_models(key.as_deref().unwrap_or(""), &base, &name)
        .map_err(|error| crate::auth::discovery_message(&error))
}

/// `cli.cmd_models`'s Anthropic guard: the sentence for an address with no key of its own. With a named variable
/// (`api_key_env`) the answer is that variable; without one, config.json has to name it.
pub(crate) fn anthropic_key_problem(env: &str) -> String {
    if env.is_empty() {
        "Name the variable that holds the key for this address (\"api_key_env\" in config.json).".to_string()
    } else {
        format!("Set {env}.")
    }
}

/// `Synced {count} model entries into {path}.` (`cli.login_copilot.notify`).
pub(crate) fn sync_report(count: usize, path: &Path) -> String {
    format!("Synced {count} model entries into {}.", path.display())
}

/// `cli.login_copilot.notify`: the sentence for both "sync disabled" and "catalogue had no usable entries".
pub(crate) fn sync_disabled_report() -> String {
    "Catalog sync is disabled (`model_catalog_url` is empty/null) or returned no entries.".to_string()
}
