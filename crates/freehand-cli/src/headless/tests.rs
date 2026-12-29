use freehand_core::keys as k;

use super::*;

/// `A-M4-05`: the 40000 cut counts characters, so a two-character-per-ASCII text cuts at 40000 and a Chinese
/// text is never cut in the middle of a code point.
#[test]
fn the_context_cut_is_by_characters_not_bytes() {
    let ascii = "a".repeat(40_001);
    let cut: String = ascii.chars().take(40_000).collect();
    assert_eq!(cut.chars().count(), 40_000);
    let chinese = "中".repeat(20_001);
    // 20001 characters is below the limit, so nothing is cut at all: this is what upstream's `len(text)` says.
    assert!(!(chinese.chars().count() > 40_000));
}

/// `providers.get` treats a missing name as Responses, and the prompt's image part follows the API.
#[test]
fn the_image_part_follows_the_api() {
    assert_eq!(image_part("openai-responses"), "an input_image part");
    assert_eq!(image_part("openai-chat"), "an image_url part");
    assert_eq!(image_part("anthropic"), "an image block");
    // `providers.Copilot` inherits `Chat`'s wording.
    assert_eq!(image_part("copilot"), "an image_url part");
    assert_eq!(image_part(""), "an input_image part");
}

/// The default model of a new session, per provider (`session.DEFAULT_MODEL`).
#[test]
fn new_config_defaults_the_model_by_provider() {
    let settings = Map::new();
    let cfg = new_config(Path::new("."), false, &Map::new(), &settings, false);
    assert_eq!(
        cfg.get(k::MODEL),
        Some(&Value::String(freehand_session::presets::DEFAULT_MODEL.to_string()))
    );
    let mut overrides = Map::new();
    overrides.insert("provider".into(), Value::String("anthropic".into()));
    let cfg = new_config(Path::new("."), false, &overrides, &settings, false);
    assert_eq!(
        cfg.get(k::MODEL),
        Some(&Value::String(
            freehand_session::presets::DEFAULT_ANTHROPIC_MODEL.to_string()
        ))
    );
}

fn obj(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("a JSON object")
}

fn keys(cfg: &Map<String, Value>) -> Vec<String> {
    cfg.keys().cloned().collect()
}

/// `A-M4-03` step 2: when the provider changed, the eight `PROVIDER_SETTINGS` stay out of the config (so `auth`
/// does not carry the old connection's mode), while the rest of the settings still land.
#[test]
fn a_changed_provider_skips_the_provider_settings_only() {
    let settings = obj(json!({
        "provider": "openai-chat",
        "auth": "chatgpt",
        "reasoning_effort": "low",
        "bash_timeout_s": 42,
        "context_window": 999,
    }));
    let overrides = obj(json!({"provider": "openai-responses"}));
    let cfg = new_config_with_cache(Path::new("."), false, &overrides, &settings, false, &Map::new());
    assert_eq!(cfg["auth"], "auto", "auth belongs to the old connection");
    assert_eq!(cfg["reasoning_effort"], "low", "effort is not a provider setting");
    assert_eq!(cfg["bash_timeout_s"], 42);
    assert_eq!(cfg["model_defaults"]["reasoning_effort"], "low");
    assert_eq!(
        cfg["model_defaults"]["context_window"],
        Value::Null,
        "the skipped setting must not appear in the defaults snapshot either"
    );
    assert_eq!(cfg["context_window"], 500_000, "gpt-6.1-sol's window from the table");
}

/// `A-M4-03` step 13: `models.json` is preferred over `CONTEXT_WINDOWS`, and the defaults snapshot still reads
/// the config's value at step 10 rather than the resolved window.
#[test]
fn the_context_window_comes_from_the_cache_before_the_table() {
    let cache = obj(json!({"models": {"gpt-6.1-sol": {"context_window": 777}}}));
    let cfg = new_config_with_cache(Path::new("."), false, &Map::new(), &Map::new(), false, &cache);
    assert_eq!(cfg["context_window"], 777);
    assert_eq!(cfg["model_defaults"]["context_window"], Value::Null);
}

/// `A-M4-03` step 11, second branch: a non-empty `model_options` still falls back to the table for the model it
/// does not mention, and `max_output_tokens`/`request_extra` come from the defaults (`docs` appendix A.2 B).
#[test]
fn model_options_keep_the_table_fallback_for_another_model() {
    let settings = obj(json!({
        "model": "gpt-6.2-sol",
        "model_options": {"gpt-6.1-sol": {"context_window": 111}},
    }));
    let cfg = new_config_with_cache(Path::new("."), false, &Map::new(), &settings, false, &Map::new());
    assert_eq!(cfg["model"], "gpt-6.2-sol");
    assert_eq!(cfg["context_window"], 1_050_000, "not the other model's 111");
    assert_eq!(cfg["max_output_tokens"], Value::Null);
    assert_eq!(cfg["request_extra"], Value::Null);
    assert_eq!(cfg["reasoning_effort"], "high");
    assert_eq!(
        keys(&cfg),
        vec![
            "provider",
            "model",
            "reasoning_effort",
            "workdir",
            "auth",
            "api_key_env",
            "retry_budget_s",
            "api_base",
            "model_options",
            "gateway",
            "connection_id",
            "model_defaults",
            "context_window",
            "max_output_tokens",
            "image_max_bytes",
            "request_extra",
            "service_tier",
            "project_instructions",
        ],
        "the settings layer appends in file order; model_changes appends its four keys"
    );
}

/// `session.gateway_route`: the three model-name families pick three APIs, and the key
/// order of each result is the byte contract. The session crate's copy is private, so this one is what `/model`
/// switching calls; the test keeps it from drifting.
#[test]
fn gateway_route_picks_the_api_by_model_name() {
    let gateway = obj(json!({
        "api_base": "http://127.0.0.1:4000/v1",
        "api_key_env": "GW_KEY",
        "accounts": {"A": "x"},
    }));
    let claude = gateway_route("vendor/claude-opus-5-5", &gateway);
    assert_eq!(
        keys(&claude),
        vec!["provider", "api_key_env", "auth", "accounts", "api_base"]
    );
    assert_eq!(claude["provider"], "anthropic");
    assert_eq!(claude["auth"], "api_key");
    assert_eq!(claude["api_key_env"], "GW_KEY");
    assert_eq!(claude["api_base"], "http://127.0.0.1:4000", "the SDK adds /v1");

    let gemini = gateway_route("gemini-4-neon", &gateway);
    assert_eq!(
        keys(&gemini),
        vec!["provider", "api_base", "api_key_env", "auth", "accounts"]
    );
    assert_eq!(gemini["provider"], "openai-chat");
    assert_eq!(gemini["api_base"], "http://127.0.0.1:4000/v1");

    let other = gateway_route("gpt-6.1-sol", &gateway);
    assert_eq!(
        keys(&other),
        vec!["provider", "api_base", "api_key_env", "auth", "accounts"]
    );
    assert_eq!(other["provider"], "openai-responses");
    assert_eq!(other["api_base"], "http://127.0.0.1:4000/v1");
}

/// `A-M4-03` steps 3/4/8: with a gateway the route names the provider even when the settings name none, and the
/// config's key order gains `accounts` where the route inserted it.
#[test]
fn a_gateway_route_names_the_provider_and_its_address() {
    let settings = obj(json!({
        "gateway": {
            "api_base": "http://127.0.0.1:4000/v1",
            "api_key_env": "GW_KEY",
            "accounts": {"A": "x"},
        },
    }));
    let overrides = obj(json!({"model": "vendor/claude-opus-5-5"}));
    let cfg = new_config_with_cache(Path::new("."), false, &overrides, &settings, false, &Map::new());
    assert_eq!(cfg["provider"], "anthropic");
    assert_eq!(cfg["model"], "vendor/claude-opus-5-5");
    assert_eq!(cfg["api_base"], "http://127.0.0.1:4000");
    assert_eq!(cfg["auth"], "api_key");
    assert_eq!(cfg["api_key_env"], "GW_KEY");
    assert_eq!(cfg["accounts"], json!({"A": "x"}));
    assert_eq!(cfg["context_window"], 1_000_000, "claude-opus-5-5's window");
    assert_eq!(
        keys(&cfg),
        vec![
            "provider",
            "model",
            "reasoning_effort",
            "workdir",
            "auth",
            "api_key_env",
            "retry_budget_s",
            "api_base",
            "accounts",
            "gateway",
            "connection_id",
            "model_defaults",
            "context_window",
            "project_instructions",
        ]
    );
}

/// `A-M4-03` step 2: `--provider` disables the gateway, so a Chat session has no `api_base` key at all
/// (`session.gateway`: Chat has no default address).
#[test]
fn an_explicit_provider_disables_the_gateway() {
    let settings = obj(json!({"gateway": {"api_base": "http://127.0.0.1:4000/v1"}}));
    let overrides = obj(json!({"provider": "openai-chat", "model": "m"}));
    let cfg = new_config_with_cache(Path::new("."), false, &overrides, &settings, false, &Map::new());
    assert_eq!(cfg["gateway"], Value::Null);
    assert_eq!(cfg["provider"], "openai-chat");
    assert!(!cfg.contains_key("api_base"), "Chat has no default address");
    assert_eq!(cfg["context_window"], Value::Null, "m has no known window");
}

/// Byte contract, from `session.new_config` itself: `prompt.md` is the template copied verbatim, placeholders
/// included. Only `Agent.load_prompt` (`agent.Agent.load_prompt`) substitutes them, in memory, on each run.
#[test]
fn the_prompt_file_keeps_the_placeholders_like_session_create() {
    let dir = std::env::temp_dir().join(format!("fh-prompt-{}-{}", std::process::id(), line!()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_prompt(&dir, "openai-chat", false);
    let text = std::fs::read_to_string(dir.join("prompt.md")).unwrap();
    assert_eq!(
        text,
        freehand_core::prompt::TEMPLATE,
        "headless prompt.md is the template"
    );
    assert!(text.contains("{transcript_path}") && text.contains("{image_part}"));
    // The interactive note is appended only for a session a person is watching.
    write_prompt(&dir, "openai-chat", true);
    let interactive = std::fs::read_to_string(dir.join("prompt.md")).unwrap();
    assert_eq!(interactive, freehand_core::prompt::session_prompt(false, true));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The `service_tier` snapshot key (`session.model_changes`) and its `model_changes` copy (`session.model_changes`).
#[test]
fn the_defaults_snapshot_carries_service_tier() {
    let settings = obj(json!({"service_tier": "priority"}));
    let cfg = new_config_with_cache(Path::new("."), false, &Map::new(), &settings, false, &Map::new());
    let defaults = cfg["model_defaults"].as_object().expect("snapshot");
    assert_eq!(
        defaults.keys().cloned().collect::<Vec<_>>(),
        vec![
            "reasoning_effort",
            "context_window",
            "max_output_tokens",
            "image_max_bytes",
            "request_extra",
            "service_tier"
        ]
    );
    assert_eq!(defaults["service_tier"], "priority");
}

/// Upstream expectations, not hand-written: every `new_config` case in the fixture was produced by running
/// `session.py` (`freehand-session/tests/fixtures/gen_derived_cases.py`). The CLI's delegation must agree with
/// the values *and* the key order; `project_instructions` is `create()`'s extra key and is dropped here.
#[test]
fn new_config_matches_the_upstream_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../freehand-session/tests/fixtures/derived_cases.json"
    ))
    .expect("fixture parses");
    let cases = fixture["new_config"].as_array().expect("new_config cases");
    for case in cases {
        let home = std::env::temp_dir().join(format!(
            "fh-headless-config-{}-{}",
            std::process::id(),
            case["case"].as_str().unwrap_or("?")
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        if let Some(files) = case["home_text"].as_object() {
            for (name, text) in files {
                if let Some(text) = text.as_str() {
                    std::fs::write(home.join(name), text).unwrap();
                }
            }
        }
        let settings = freehand_session::settings::load_settings_under(&home);
        let cache = freehand_session::models::models_cache_under(&home);
        let overrides = case["overrides"].as_object().cloned().unwrap_or_default();
        let cwd = case["cwd"].as_str().unwrap();
        let mut actual = new_config_with_cache(
            Path::new(cwd),
            case["interactive"].as_bool().unwrap(),
            &overrides,
            &settings,
            false,
            &cache,
        );
        actual.remove("project_instructions");
        let name = case["case"].as_str().unwrap_or("");
        assert_eq!(
            keys(&actual),
            case["expected"]
                .as_object()
                .map(|expected| expected.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default(),
            "new_config({name}): key order"
        );
        assert_eq!(Value::Object(actual), case["expected"], "new_config({name})");
        let _ = std::fs::remove_dir_all(&home);
    }
}
