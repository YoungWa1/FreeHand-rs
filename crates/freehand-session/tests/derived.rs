//! Upstream comparison for the session.py derived layer: every case in `fixtures/derived_cases.json` was produced
//! by running `E:\Agent\FreeHand\src\freehand\session.py` (0.1.3 + docs/13), see
//! `fixtures/gen_derived_cases.py`. Nothing here is hand-written expected data.
//!
//! The home-dependent functions are exercised through their `_under`/`_with` forms with a throwaway
//! `$FREEHAND_HOME`, so the tests never touch the real home and never mutate the process environment (which would
//! race with the other tests in this binary).

use freehand_core::keys as k;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use freehand_session::{config, models, presets, settings};
use serde_json::{json, Map, Value};

static HOME_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/derived_cases.json")).expect("fixture parses")
}

fn cases<'a>(fixture: &'a Value, key: &str) -> &'a [Value] {
    fixture[key].as_array().expect("case list")
}

fn object(value: &Value) -> &Map<String, Value> {
    value.as_object().expect("object")
}

fn opt_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// A throwaway home holding the exact file bytes the generator gave the Python run.
struct TempHome(PathBuf);

impl TempHome {
    fn new(files: &Value) -> TempHome {
        let index = HOME_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fh-derived-{}-{index}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp home");
        for (name, text) in object(files) {
            let Some(text) = text.as_str() else {
                continue;
            };
            fs::write(dir.join(name), text).expect("fixture file");
        }
        TempHome(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn map_of(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn assert_key_order(actual: &Map<String, Value>, expected: &Value, context: &str) {
    let expected: Vec<&String> = object(expected).keys().collect();
    let actual: Vec<&String> = actual.keys().collect();
    assert_eq!(actual, expected, "{context}: key order");
}

// ---------------------------------------------------------------------------------------------------------------------
// constants and the preset table

#[test]
fn constants_are_upstreams() {
    let fixture = fixture();
    let constants = object(&fixture["constants"]);

    assert_eq!(presets::DEFAULT_MODEL, constants["default_model"].as_str().unwrap());
    assert_eq!(
        presets::DEFAULT_CATALOG_URL,
        constants["default_catalog_url"].as_str().unwrap()
    );
    assert_eq!(models::MODELS_TTL_S, constants["models_ttl_s"].as_f64().unwrap());

    let expected_models = object(&constants["default_models"]);
    let actual_models = presets::default_models();
    assert_eq!(
        actual_models.keys().collect::<Vec<_>>(),
        expected_models.keys().collect::<Vec<_>>(),
        "DEFAULT_MODELS key order"
    );
    assert_eq!(
        Value::Object(actual_models),
        constants["default_models"],
        "DEFAULT_MODELS"
    );

    let expected_windows = object(&constants["context_windows"]);
    assert_eq!(models::CONTEXT_WINDOWS.len(), expected_windows.len());
    for (model, window) in expected_windows {
        let found = models::CONTEXT_WINDOWS
            .iter()
            .find(|(name, _)| name == model)
            .map(|(_, window)| *window)
            .unwrap_or_else(|| panic!("CONTEXT_WINDOWS is missing {model}"));
        assert_eq!(Value::from(found), *window, "CONTEXT_WINDOWS[{model}]");
    }

    let expected_user: Vec<&str> = constants["user_settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(settings::USER_SETTINGS.as_slice(), expected_user.as_slice());
    let expected_provider: Vec<&str> = constants["provider_settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(settings::PROVIDER_SETTINGS.as_slice(), expected_provider.as_slice());

    let expected_levels: Vec<&str> = constants["levels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(
        freehand_core::modelmetadata::LEVELS.as_slice(),
        expected_levels.as_slice()
    );
    let expected_efforts: Vec<&str> = constants["default_efforts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(
        freehand_core::modelmetadata::DEFAULT_EFFORTS.as_slice(),
        expected_efforts.as_slice()
    );
}

#[test]
fn services_are_upstreams_data_in_upstream_order() {
    let fixture = fixture();
    let expected = cases(&fixture, "services");
    // `opencode-go` is this project's local patch (0.1.5 removed it upstream); every other row must match.
    assert_eq!(presets::SERVICES.len(), expected.len() + 1);
    let mut rows = expected.iter();
    for spec in presets::SERVICES.iter() {
        if spec.id == "opencode-go" {
            assert_eq!(spec.provider, "openai-chat");
            assert_eq!(spec.api_key_env, Some("OPENCODEGO_API_KEY"));
            continue;
        }
        let row = object(rows.next().expect("one upstream row per non-local service"));
        assert_eq!(spec.id, row["id"].as_str().unwrap());
        assert_eq!(spec.label, row["label"].as_str().unwrap());
        assert_eq!(spec.provider, row["provider"].as_str().unwrap());
        assert_eq!(spec.api_key_env, opt_str(row.get("api_key_env")), "{}", spec.id);
        assert_eq!(spec.api_base, opt_str(row.get("api_base")), "{}", spec.id);
        assert_eq!(spec.model, opt_str(row.get("model")), "{}", spec.id);
        assert_eq!(spec.region, opt_str(row.get("region")), "{}", spec.id);
        assert_eq!(spec.auth, opt_str(row.get("auth")), "{}", spec.id);
        assert_eq!(
            spec.deployment,
            row.get("deployment").and_then(Value::as_bool).unwrap_or(false),
            "{}",
            spec.id
        );
    }
}

#[test]
fn places_are_upstreams_table() {
    let fixture = fixture();
    let expected = object(&fixture["places"]);
    let names: Vec<&str> = expected.keys().map(String::as_str).collect();
    let actual: Vec<&str> = presets::PLACES.iter().map(|place| place.name).collect();
    assert_eq!(actual, names, "PLACES declaration order");
    for place in presets::PLACES.iter() {
        let row = object(&expected[place.name]);
        assert_eq!(place.pattern, row["pattern"].as_str().unwrap(), "{}", place.name);
        assert_eq!(place.what, row["what"].as_str().unwrap(), "{}", place.name);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// the service functions

#[test]
fn service_places_matches_upstream_with_the_same_environment() {
    let fixture = fixture();
    for case in cases(&fixture, "service_places") {
        let service = case["service"].as_str().unwrap();
        let env = object(&case["env"]);
        let actual =
            presets::service_places_with(service, |name| opt_str(env.get(name)).map(|value| value.to_string()));
        assert_eq!(
            Value::Object(actual),
            case["expected"],
            "service_places({service}) with {}",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn place_problem_matches_upstreams_sentences() {
    let fixture = fixture();
    for case in cases(&fixture, "place_problem") {
        let place = case["place"].as_str().unwrap();
        let value = case["value"].as_str().unwrap();
        let expected = case["expected"].as_str().map(str::to_string);
        assert_eq!(
            presets::place_problem(place, value),
            expected,
            "place_problem({place}, {value:?})"
        );
    }
}

#[test]
fn service_settings_fills_places_and_keeps_upstreams_key_order() {
    let fixture = fixture();
    for case in cases(&fixture, "service_settings") {
        let service = case["service"].as_str().unwrap();
        let places = case["places"].as_object().cloned();
        let model = case["model"].as_str();
        let result = presets::service_settings(service, places.as_ref(), model);
        if let Some(error) = case.get("error").and_then(Value::as_str) {
            assert_eq!(result.unwrap_err(), error, "service_settings({service}) error text");
        } else {
            let actual = result.expect("service_settings succeeds");
            assert_key_order(&actual, &case["expected"], service);
            assert_eq!(Value::Object(actual), case["expected"], "service_settings({service})");
        }
    }
}

#[test]
fn service_of_matches_upstreams_preset_lookup() {
    let fixture = fixture();
    for case in cases(&fixture, "service_of") {
        let provider = case["provider"].as_str().unwrap();
        let api_base = case["api_base"].as_str().unwrap();
        assert_eq!(
            presets::service_of(provider, api_base).map(str::to_string),
            case["expected"].as_str().map(str::to_string),
            "service_of({provider}, {api_base:?})"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// efforts, changes, windows

#[test]
fn fit_effort_matches_upstreams_nearest_level() {
    let fixture = fixture();
    for case in cases(&fixture, "fit_effort") {
        let efforts: Vec<String> = case["efforts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|level| level.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            models::fit_effort(&case["effort"], &efforts),
            case["expected"],
            "fit_effort({}, {:?})",
            case["effort"],
            efforts
        );
    }
}

#[test]
fn model_efforts_matches_upstream_with_the_same_cache() {
    let fixture = fixture();
    for case in cases(&fixture, "model_efforts") {
        let home = TempHome::new(&case["home_text"]);
        let cache = models::models_cache_under(home.path());
        let config = object(&case["config"]);
        let model = case["model"].as_str();
        let actual = models::model_efforts_with(config, model, &cache);
        let expected: Vec<String> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|level| level.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            actual,
            expected,
            "model_efforts({})",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn model_changes_matches_upstream_and_fits_the_effort() {
    let fixture = fixture();
    for case in cases(&fixture, "model_changes") {
        let home = TempHome::new(&case["home_text"]);
        let cache = models::models_cache_under(home.path());
        let config = object(&case["config"]);
        let model = case["model"].as_str().unwrap();
        let actual = models::model_changes_with(config, model, &cache);
        if case.get("upstream_error").is_some() {
            // Upstream crashes on a truthy non-object `model_options`; this port answers the no-options branch,
            // which then also fits the effort (a level had to be chosen, and "high" was not in the config).
            assert_eq!(
                actual.keys().collect::<Vec<_>>(),
                vec!["context_window", "reasoning_effort"],
                "{}",
                case["case"].as_str().unwrap()
            );
            continue;
        }
        assert_key_order(&actual, &case["expected"], case["case"].as_str().unwrap());
        assert_eq!(
            Value::Object(actual),
            case["expected"],
            "model_changes({})",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn context_window_matches_upstream_fallback_chain() {
    let fixture = fixture();
    for case in cases(&fixture, "context_window") {
        let home = TempHome::new(&case["home_text"]);
        let file_cache = models::models_cache_under(home.path());
        let empty_models = serde_json::Map::new();
        let cache_arg = case["cache"].as_object();
        let model = case["model"].as_str().unwrap();
        let cache = match cache_arg {
            Some(cache) => Some(cache),
            None => Some(
                file_cache
                    .get("models")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty_models),
            ),
        };
        let actual = models::context_window_with(model, cache);
        let expected = case["expected"].as_i64();
        assert_eq!(
            actual,
            expected,
            "context_window({model}) in {}",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn model_metadata_merges_bundled_cache_and_window_like_upstream() {
    let fixture = fixture();
    for case in cases(&fixture, "model_metadata") {
        let home = TempHome::new(&case["home_text"]);
        let file_cache = models::models_cache_under(home.path());
        let empty_models = serde_json::Map::new();
        let cache_arg = case["cache"].as_object();
        let model = case["model"].as_str().unwrap();
        let cache = match cache_arg {
            Some(cache) => Some(cache),
            None => Some(
                file_cache
                    .get("models")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty_models),
            ),
        };
        let actual = models::model_metadata_with(model, cache);
        assert_key_order(&actual, &case["expected"], case["case"].as_str().unwrap());
        assert_eq!(
            Value::Object(actual),
            case["expected"],
            "model_metadata({model}) in {}",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn models_cache_reads_the_file_like_upstream() {
    let fixture = fixture();
    for case in cases(&fixture, "models_cache") {
        let home = TempHome::new(&case["home_text"]);
        assert_eq!(
            Value::Object(models::models_cache_under(home.path())),
            case["expected"],
            "models_cache ({})",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn models_stale_uses_the_fetched_stamp() {
    let fixture = fixture();
    for case in cases(&fixture, "models_stale") {
        let home = TempHome::new(&case["home_text"]);
        let cache = models::models_cache_under(home.path());
        assert_eq!(
            models::models_stale_with(&cache, 1000.0),
            case["expected"].as_bool().unwrap(),
            "models_stale ({})",
            case["case"].as_str().unwrap_or("")
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// new_config

#[test]
fn new_config_matches_upstream_values_and_key_order() {
    let fixture = fixture();
    for case in cases(&fixture, "new_config") {
        let home = TempHome::new(&case["home_text"]);
        // `load_settings()` swallows SettingsError; the broken-settings case relies on that.
        let settings = settings::load_settings_under(home.path());
        let cache = models::models_cache_under(home.path());
        let overrides = case["overrides"].as_object().cloned().unwrap_or_default();
        let cwd = case["cwd"].as_str().unwrap();
        let actual = config::new_config_with(
            Path::new(cwd),
            case["interactive"].as_bool().unwrap(),
            Some(&overrides),
            &settings,
            &cache,
        );
        let name = case["case"].as_str().unwrap();
        assert_key_order(&actual, &case["expected"], name);
        assert_eq!(Value::Object(actual), case["expected"], "new_config({name})");
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// refresh_models / sync_catalog (the pure halves)

#[test]
fn refreshed_models_and_cache_merge_match_upstream() {
    let fixture = fixture();
    for case in cases(&fixture, "refresh_models") {
        if case.get("upstream_error").is_some() {
            // A truthy non-object `models` bucket crashes upstream; this port reads it as empty and keeps the
            // previous `efforts` bucket, which is the difference recorded in the report.
            let previous = map_of(&case["previous"]);
            let models_list = models::refreshed_models(&case["data"]);
            let cache = models::merge_refreshed_models(&previous, &models_list, 1000.0);
            assert!(cache["models"].is_object(), "models bucket is rewritten as an object");
            assert_eq!(cache["efforts"], previous["efforts"], "efforts are kept");
            continue;
        }
        let name = case["case"].as_str().unwrap();
        let models_list = models::refreshed_models(&case["data"]);
        assert_eq!(
            Value::Array(models_list.clone()),
            case["returned"],
            "refresh_models({name}) returned list"
        );
        let previous = map_of(&case["previous"]);
        let cache = models::merge_refreshed_models(&previous, &models_list, 1000.0);
        assert_eq!(
            Value::Object(cache.clone()),
            case["expected_cache"],
            "refresh_models({name}) cache"
        );
        let home = TempHome::new(&json!({}));
        models::write_models_cache_under(home.path(), &Value::Object(cache)).unwrap();
        let text = fs::read_to_string(home.path().join("models.json")).unwrap();
        assert_eq!(
            text,
            case["expected_text"].as_str().unwrap(),
            "refresh_models({name}) bytes"
        );
    }
}

#[test]
fn catalog_url_chooses_what_upstream_chooses() {
    let fixture = fixture();
    for case in cases(&fixture, "sync_catalog_url") {
        let home = TempHome::new(&case["home_text"]);
        let settings = settings::load_settings_under(home.path());
        let url = case["url"].as_str();
        assert_eq!(
            models::catalog_url(url, &settings),
            case["expected"].as_str().map(str::to_string),
            "sync_catalog target ({})",
            case["case"].as_str().unwrap_or("")
        );
    }
}

#[test]
fn catalog_updates_and_cache_merge_match_upstream() {
    let fixture = fixture();
    for case in cases(&fixture, "sync_catalog") {
        let name = case["case"].as_str().unwrap();
        if case["url"].as_str() == Some("") {
            // `sync_catalog` returns 0 without a request when the target is empty; that decision is
            // `catalog_url` (covered above), so this case only pins the disabled path.
            assert_eq!(models::catalog_url(Some(""), &Map::new()), None);
            continue;
        }
        let previous = map_of(&case["previous"]);
        let result = models::sync_catalog_from_json(&previous, &case["raw"], 1000.0);
        let expected_count = case["expected_count"].as_u64().unwrap();
        match result {
            Some((count, cache)) => {
                assert_eq!(count as u64, expected_count, "sync_catalog({name}) count");
                assert_eq!(
                    Value::Object(cache.clone()),
                    case["expected_cache"],
                    "sync_catalog({name}) cache"
                );
                let home = TempHome::new(&json!({}));
                models::write_models_cache_under(home.path(), &Value::Object(cache)).unwrap();
                let text = fs::read_to_string(home.path().join("models.json")).unwrap();
                assert_eq!(
                    text,
                    case["expected_text"].as_str().unwrap(),
                    "sync_catalog({name}) bytes"
                );
            }
            None => {
                assert_eq!(expected_count, 0, "sync_catalog({name}): expected nothing to update");
                // `None` means the call must not touch `models.json`: upstream either leaves the previous file
                // (`expected_text` is its bytes) or, when there was no previous file, writes nothing at all.
            }
        }
    }
}

/// Regression: a saved connection whose provider is `openai-chat` must keep its `api_base`.
///
/// Chat has no default base, so losing this key makes every message fail with the upstream 400
/// "openai-chat needs api_base, e.g. https://openrouter.ai/api/v1" — which is how this was found
/// (a new session created from the connections panel had `api_base: null` in its config.json).
#[test]
fn a_saved_chat_connection_keeps_its_api_base() {
    let home = TempHome::new(&json!({
        "config.json": "{\n \"provider\": \"openai-chat\",\n \"model\": \"deepseek-v4.1-flash\",\n"
            .to_string()
            + " \"api_base\": \"https://opencode.ai/inference/go/v1\",\n"
            + " \"api_key_env\": \"OPENCODEGO_API_KEY\",\n"
            + " \"auth\": \"api_key\",\n \"active_connection\": \"abc\"\n}\n"
    }));
    let settings = settings::load_settings_under(home.path());
    let cache = models::models_cache_under(home.path());
    let config = config::new_config_with(Path::new(r"C:\work\demo"), true, None, &settings, &cache);
    assert_eq!(
        config.get(k::API_BASE).and_then(Value::as_str),
        Some("https://opencode.ai/inference/go/v1"),
        "the saved Chat connection's base must survive new_config"
    );
    assert_eq!(config.get(k::PROVIDER).and_then(Value::as_str), Some("openai-chat"));
}
