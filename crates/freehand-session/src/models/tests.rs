//! Unit tests for `models` (kept out of the production file, excluded from the 1,000-line limit like
//! `store/tests.rs`).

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

fn temp_home(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-models-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn models_cache_cleans_efforts_once_and_keeps_the_raw_file_for_writers() {
    let home = temp_home("efforts");
    let path = paths::models_json_under(&home);
    fs::write(
        &path,
        r#"{"fetched":1,"models":{},"efforts":{"api.openai.com":{"gpt-6.1-sol":"low bogus high"}}}"#,
    )
    .unwrap();
    let cache = models_cache_under(&home);
    // `clean_efforts` drops model entries carrying an unknown level, keeping the service bucket it filtered.
    assert_eq!(cache["efforts"], json!({"api.openai.com": {}}));
    assert_eq!(
        synced_efforts_with(&cache),
        cache["efforts"].as_object().unwrap().clone()
    );
    // `_read_models` is the writer's copy: raw, uncleaned, and not the cached object.
    let raw = read_models_under(&home);
    assert_eq!(raw["efforts"]["api.openai.com"]["gpt-6.1-sol"], json!("low bogus high"));
    // A rewritten file is a new stamp, so the snapshot is rebuilt.
    fs::write(
        &path,
        r#"{"fetched":2,"models":{},"efforts":{"api.openai.com":{"gpt-6.1-sol":"medium"}}}"#,
    )
    .unwrap();
    let next = models_cache_under(&home);
    assert_eq!(next["fetched"], 2);
    assert_eq!(next["efforts"]["api.openai.com"]["gpt-6.1-sol"], json!("medium"));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn persistent_effort_follows_the_upstream_support_rules() {
    let cache = Map::new();
    let offered = |config: &Value| {
        model_efforts_with(config.as_object().unwrap(), Some("gpt-6.3-astra"), &cache)
            .last()
            .cloned()
    };
    // API-key auth never depends on the machine's auth.json.
    let base = json!({
        "provider": "openai-responses",
        "model": "gpt-6.3-astra",
        "api_base": "https://api.openai.com/v1",
        "auth": "api_key"
    });
    assert_eq!(offered(&base).as_deref(), Some("persistent"));
    let mut gateway = base.clone();
    gateway["gateway"] = json!({"api_base": "http://127.0.0.1:4000/v1"});
    assert_ne!(offered(&gateway).as_deref(), Some("persistent"));
    let mut other_base = base.clone();
    other_base["api_base"] = json!("http://127.0.0.1:4000/v1");
    assert_ne!(offered(&other_base).as_deref(), Some("persistent"));
    let mut chat = base.clone();
    chat["provider"] = json!("openai-chat");
    assert_ne!(offered(&chat).as_deref(), Some("persistent"));
    assert_ne!(
        model_efforts_with(
            json!({"provider": "openai-responses", "model": "gpt-6.1-sol", "auth": "api_key"})
                .as_object()
                .unwrap(),
            None,
            &cache
        )
        .last()
        .cloned()
        .as_deref(),
        Some("persistent")
    );

    // `plan_signs` reads the injected auth.json: a ChatGPT login suppresses persistent, a saved key of its own
    // does not.
    let home = temp_home("persistent");
    let auth = home.join("auth.json");
    let mut auto = base.clone();
    auto["auth"] = json!("auto");
    fs::write(&auth, r#"{"api_keys":{}}"#).unwrap();
    assert!(persistent::supports_persistent_with(
        auto.as_object().unwrap(),
        "gpt-6.3-astra",
        Some(&auth)
    ));
    fs::write(
        &auth,
        r#"{"active":"sub","accounts":{"sub":{"refresh_token":"r","plan_usage":true}}}"#,
    )
    .unwrap();
    assert!(!persistent::supports_persistent_with(
        auto.as_object().unwrap(),
        "gpt-6.3-astra",
        Some(&auth)
    ));
    let mut own_key = auto.clone();
    own_key["api_key_env"] = json!("FREEHAND_TEST_UNUSED_KEY");
    fs::write(&auth, r#"{"api_keys":{"FREEHAND_TEST_UNUSED_KEY":"sk-test"}}"#).unwrap();
    assert!(persistent::supports_persistent_with(
        own_key.as_object().unwrap(),
        "gpt-6.3-astra",
        Some(&auth)
    ));
    let _ = fs::remove_dir_all(&home);
}
