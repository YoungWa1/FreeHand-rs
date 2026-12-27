//! Upstream 0.2.0 behaviour in `freehand-session`: the effort fitting, the catalogue prices and their daily sync,
//! `--model`/`--effort` overrides on a resumed session, the additional search folders of `/add-dir`, and the skill
//! roots with their source and scan budget.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_session::models::{
    apply_run_overrides, catalog_due_with, catalog_prices, fit_effort, merge_refreshed_models, sync_catalog_from_json,
    CATALOG_RETRY_S, CATALOG_TTL_S,
};
use freehand_session::paths;
use freehand_session::settings::{
    additional_directories, file_search_roots_with, set_additional_directory_under, SettingsError,
};
use freehand_session::skills::{parse_header, skill_roots, skills};

// ---- harness ------------------------------------------------------------------------------------------------------- //

struct Temp {
    path: PathBuf,
}

impl Temp {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("fh-020-{tag}-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Temp { path }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn strings(levels: &[&str]) -> Vec<String> {
    levels.iter().map(|level| level.to_string()).collect()
}

/// A price as a number: `models.json` keeps Python's spelling of the float, so the text is not compared.
fn price_of(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or(f64::NAN)
}

/// `Path.resolve()` without the `\\?\` prefix Windows canonicalises with.
fn resolved(path: &Path) -> PathBuf {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match target.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => target,
    }
}

// ---- fit_effort (#1041) ---------------------------------------------------------------------------------------------- //

#[test]
fn a_long_running_mode_is_never_a_nearby_level_of_fixed_effort() {
    // `session.fit_effort`: "persistent" is not a level of the scale, so it is never the fit of a fixed effort.
    assert_eq!(
        fit_effort(&json!("high"), &strings(&["low", "medium", "high", "persistent"])),
        json!("high")
    );
    assert_eq!(
        fit_effort(&json!("none"), &strings(&["low", "persistent"])),
        json!("low")
    );
    // Nothing fixed is on offer: thinking off when that is an option, else the effort as it was.
    assert_eq!(
        fit_effort(&json!("high"), &strings(&["none", "persistent"])),
        json!("none")
    );
    assert_eq!(fit_effort(&json!("high"), &strings(&["persistent"])), json!("high"));
}

// ---- catalogue prices (#1039) ---------------------------------------------------------------------------------------- //

#[test]
fn the_makers_own_price_wins_over_resellers() {
    // The maker lists `gpt-x` at 1/2 per million; two resellers ask more, and one asks less than the maker.
    let raw = json!({
        "openai": {"models": {"gpt-x": {"cost": {"input": 1, "output": 2, "cache_read": 0.5}, "canonical_model_id": "openai/gpt-x"}}},
        "reseller": {"models": {"gpt-x": {"cost": {"input": 9, "output": 9}, "canonical_model_id": "openai/gpt-x"}}},
        "cheap": {"models": {"gpt-x": {"cost": {"input": 0.1, "output": 0.2}, "canonical_model_id": "openai/gpt-x"}}}
    });
    let prices = catalog_prices(raw.as_object().unwrap());
    let price = &prices["gpt-x"];
    assert_eq!(price_of(price, "input"), 1e-6);
    assert_eq!(price_of(price, "cached_input"), 5e-7);
    assert_eq!(price_of(price, "cache_write"), 1e-6);
    assert_eq!(price_of(price, "output"), 2e-6);
    // The written order is upstream's: input, cached_input, cache_write, output.
    let keys: Vec<&String> = price.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["input", "cached_input", "cache_write", "output"]
            .iter()
            .collect::<Vec<_>>()
    );
}

#[test]
fn without_the_maker_the_price_most_providers_ask_is_used() {
    let raw = json!({
        "one": {"models": {"m": {"cost": {"input": 3, "output": 3}}}},
        "two": {"models": {"m": {"cost": {"input": 4, "output": 4}}}},
        "three": {"models": {"m": {"cost": {"input": 4, "output": 4}}}}
    });
    let prices = catalog_prices(raw.as_object().unwrap());
    assert_eq!(price_of(&prices["m"], "input"), 4e-6);
}

#[test]
fn a_context_tier_becomes_the_long_price() {
    let raw = json!({
        "openai": {"models": {"gpt-x": {"canonical_model_id": "openai/gpt-x", "cost": {
            "input": 1, "output": 2,
            "tiers": [{"tier": {"type": "context", "size": 272000}, "input": 2, "output": 3}]
        }}}}
    });
    let prices = catalog_prices(raw.as_object().unwrap());
    let price = &prices["gpt-x"];
    assert_eq!(price["long_above"], json!(272000));
    assert_eq!(price_of(&price["long"], "input"), 2e-6);
    assert_eq!(price_of(&price["long"], "output"), 3e-6);
}

#[test]
fn the_catalogue_does_not_stand_in_for_the_services_own_list() {
    // `session.sync_catalog`: "fetched" stays what the service's list wrote; the catalogue adds `catalog_synced`.
    let mut previous = Map::new();
    previous.insert("fetched".to_string(), json!(1000.0));
    previous.insert(
        "models".to_string(),
        json!({"openai/gpt-x": {"context_window": 128000, "pricing": {"input": 1e-6}}}),
    );
    let raw = json!({
        "openai": {"models": {"openai/gpt-x": {
            "name": "GPT X", "cost": {"input": 5, "output": 6}, "canonical_model_id": "openai/gpt-x"
        }}}
    });
    let (count, cache) = sync_catalog_from_json(&previous, &raw, 5000.0).expect("an update");
    assert_eq!(count, 2, "the exact id and its bare alias");
    assert_eq!(
        cache["fetched"],
        json!(1000.0),
        "the service's list is when its models were read"
    );
    assert_eq!(cache["catalog_synced"], json!(5000.0));
    let entry = cache["models"]["openai/gpt-x"].as_object().unwrap();
    assert_eq!(entry["display_name"], json!("GPT X"));
    assert_eq!(entry["context_window"], json!(128000), "the other fields are kept");
    assert_eq!(price_of(&entry["pricing"], "input"), 5e-6);
    // Both the exact id and its bare alias carry the price.
    assert_eq!(
        price_of(&cache["models"]["gpt-x"]["pricing"], "output"),
        6e-6,
        "the bare alias of the id gets the same entry"
    );
}

#[test]
fn refreshing_a_service_list_keeps_the_catalogues_own_stamps() {
    let mut previous = Map::new();
    previous.insert("efforts".to_string(), json!({"gpt-x": {"low": "x"}}));
    previous.insert("catalog_synced".to_string(), json!(1000.0));
    previous.insert("catalog_tried".to_string(), json!(900.0));
    let models = vec![json!({"slug": "gpt-x", "context_window": 200000})];
    let cache = merge_refreshed_models(&previous, &models, 6000.0);
    assert_eq!(cache["fetched"], json!(6000.0));
    assert_eq!(cache["efforts"], json!({"gpt-x": {"low": "x"}}));
    assert_eq!(cache["catalog_synced"], json!(1000.0));
    assert_eq!(cache["catalog_tried"], json!(900.0));
}

// ---- the daily catalogue sync (#1039) -------------------------------------------------------------------------------- //

#[test]
fn the_catalogue_is_due_once_a_day_and_an_hour_after_a_failed_attempt() {
    let settings = Map::new();
    let now = 1_000_000.0;
    // Never synced, never tried: due.
    assert!(catalog_due_with(&settings, &Map::new(), now));
    // A day old: not due yet, due one second past it.
    let mut cache = Map::new();
    cache.insert("catalog_synced".to_string(), json!(now - CATALOG_TTL_S));
    assert!(!catalog_due_with(&settings, &cache, now));
    cache.insert("catalog_synced".to_string(), json!(now - CATALOG_TTL_S - 1.0));
    assert!(catalog_due_with(&settings, &cache, now));
    // A failed attempt an hour ago is not asked again; an older one is.
    cache.insert("catalog_tried".to_string(), json!(now - CATALOG_RETRY_S));
    assert!(!catalog_due_with(&settings, &cache, now));
    cache.insert("catalog_tried".to_string(), json!(now - CATALOG_RETRY_S - 1.0));
    assert!(catalog_due_with(&settings, &cache, now));
    // `model_catalog_url` null turns the catalog off for good.
    let mut off = Map::new();
    off.insert("model_catalog_url".to_string(), Value::Null);
    assert!(!catalog_due_with(&off, &Map::new(), now));
}

// ---- --model / --effort on a resumed session (#221) ------------------------------------------------------------------ //

#[test]
fn a_new_model_on_the_command_line_brings_its_own_limits() {
    let mut config = Map::new();
    config.insert("model".to_string(), json!("gpt-6.1-sol"));
    config.insert("reasoning_effort".to_string(), json!("high"));
    config.insert("context_window".to_string(), json!(400000));
    let mut overrides = Map::new();
    overrides.insert("model".to_string(), json!("claude-sonnet-4-5"));
    apply_run_overrides(&mut config, &overrides);
    assert_eq!(config["model"], json!("claude-sonnet-4-5"));
    assert_ne!(
        config["context_window"],
        json!(400000),
        "the window follows the model in use, not the one the session was saved with"
    );
}

#[test]
fn repeating_the_saved_model_keeps_the_sessions_own_settings() {
    let mut config = Map::new();
    config.insert("model".to_string(), json!("gpt-6.1-sol"));
    config.insert("reasoning_effort".to_string(), json!("low"));
    config.insert("context_window".to_string(), json!(123));
    let mut overrides = Map::new();
    overrides.insert("model".to_string(), json!("gpt-6.1-sol"));
    apply_run_overrides(&mut config, &overrides);
    assert_eq!(config["reasoning_effort"], json!("low"));
    assert_eq!(config["context_window"], json!(123));
    // An explicit `--effort` is applied as given, not fitted to the model.
    let mut overrides = Map::new();
    overrides.insert("reasoning_effort".to_string(), json!("xhigh"));
    apply_run_overrides(&mut config, &overrides);
    assert_eq!(config["reasoning_effort"], json!("xhigh"));
}

// ---- /add-dir and /remove-dir (#968) -------------------------------------------------------------------------------- //

#[test]
fn an_added_folder_is_saved_under_the_project_and_removed_again() {
    let temp = Temp::new("add-dir");
    let home = temp.path.join("home");
    let project = temp.path.join("project");
    let extra = temp.path.join("extra");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&extra).unwrap();

    let saved = set_additional_directory_under(&home, &project, &project, extra.to_str().unwrap(), false)
        .expect("the folder is added");
    assert_eq!(saved, vec![extra.clone()]);
    let settings = freehand_session::settings::read_settings_under(&home).unwrap();
    assert_eq!(additional_directories(&settings, &project), vec![extra.clone()]);
    // The picker looks there too, after the folder it already had.
    let roots = file_search_roots_with(&settings, &project, Some(&project));
    assert_eq!(roots, vec![project.clone(), extra.clone()]);

    // A folder that is not there is refused, and the project itself is not an "additional" folder.
    let missing = temp.path.join("missing");
    let error =
        set_additional_directory_under(&home, &project, &project, missing.to_str().unwrap(), false).unwrap_err();
    assert!(error.0.contains("Cannot resolve"), "{error}");
    let error =
        set_additional_directory_under(&home, &project, &project, project.to_str().unwrap(), false).unwrap_err();
    assert_eq!(error.0, "That is already the project folder.");
    // An empty answer is refused.
    assert!(matches!(
        set_additional_directory_under(&home, &project, &project, "  ", false),
        Err(SettingsError(message)) if message == "Which folder?"
    ));

    // Removing takes it out of the settings again, and the key disappears with the last folder.
    let saved = set_additional_directory_under(&home, &project, &project, extra.to_str().unwrap(), true)
        .expect("the folder is removed");
    assert!(saved.is_empty());
    let settings = freehand_session::settings::read_settings_under(&home).unwrap();
    let saved = settings["additional_directories"].as_object().unwrap();
    assert!(!saved.contains_key(&project.to_string_lossy().into_owned()));
}

#[test]
fn a_quoted_or_tilde_path_is_resolved_against_the_folder_the_person_typed_in() {
    let temp = Temp::new("add-dir-quote");
    let home = temp.path.join("home");
    let project = temp.path.join("project");
    let typed_in = temp.path.join("typed");
    let inside = typed_in.join("docs");
    for dir in [&home, &project, &typed_in, &inside] {
        fs::create_dir_all(dir).unwrap();
    }
    let saved = set_additional_directory_under(&home, &project, &typed_in, "\"docs\"", false).unwrap();
    assert_eq!(saved, vec![resolved(&inside)]);
}

#[test]
fn a_deleted_added_folder_stays_saved_but_is_not_searched() {
    let temp = Temp::new("add-dir-gone");
    let project = temp.path.join("project");
    let gone = temp.path.join("gone");
    for dir in [&project, &gone] {
        fs::create_dir_all(dir).unwrap();
    }
    let mut settings = Map::new();
    settings.insert(
        "additional_directories".to_string(),
        json!({ project.to_string_lossy(): [gone.to_string_lossy()] }),
    );
    assert_eq!(additional_directories(&settings, &project), vec![gone.clone()]);
    fs::remove_dir(&gone).unwrap();
    assert_eq!(
        file_search_roots_with(&settings, &project, Some(&project)),
        vec![project.clone()],
        "a folder that is gone is not silently pointed at somewhere else"
    );
}

// ---- skills: source, header completeness, scan budget (#770/#851) --------------------------------------------------- //

#[test]
fn a_header_that_never_closes_is_incomplete_and_keeps_the_model_invocation() {
    // `session._parse_header`: a header that runs past the scan budget cannot say `disable-model-invocation`, so the
    // skill keeps its slash command and stays available to the model.
    let open = "---\nname: review\ndescription: careful\ndisable-model-invocation: true\n";
    let (meta, complete) = parse_header(open.split('\n'));
    assert_eq!(meta["name"], "review");
    assert!(!complete);
    let closed = format!("{open}---\nbody\n");
    let (meta, complete) = parse_header(closed.split('\n'));
    assert!(complete);
    assert_eq!(meta["disable-model-invocation"], "true");
    // No header at all counts as complete: there is nothing that was cut short.
    let (meta, complete) = parse_header("just a body".split('\n'));
    assert!(meta.is_empty());
    assert!(complete);
}

#[test]
fn skills_name_the_folder_they_came_from_and_a_cut_header_keeps_the_model_invocation() {
    let temp = Temp::new("skills");
    let project = temp.path.join("project");
    let folder = project.join(".agents").join("skills").join("review");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: review\ndescription: a careful read\ndisable-model-invocation: true\n",
    )
    .unwrap();

    let roots = skill_roots(&project, true);
    let project_roots: Vec<&PathBuf> = roots
        .iter()
        .filter(|(_, source)| *source == "project")
        .map(|(path, _)| path)
        .collect();
    assert_eq!(
        project_roots,
        vec![
            &resolved(&project).join(".agents").join("skills"),
            &resolved(&project).join(".freehand").join("skills")
        ]
    );
    // The person's own folders are always there, and the shared `~/.agents/skills` only when FreeHand's home is
    // `~/.freehand` (an isolated profile keeps to its own directory).
    assert!(roots
        .iter()
        .any(|(path, source)| *source == "freehand" && *path == freehand_session::paths::home().join("skills")));
    let isolated = paths::home() != paths::user_home().join(".freehand");
    assert_eq!(
        roots.iter().any(|(_, source)| *source == "shared"),
        !isolated,
        "the shared ~/.agents/skills is the person's own only for the default home"
    );

    let found = skills(&project, true);
    let review = found
        .iter()
        .find(|skill| skill.name == "review")
        .expect("the project's skill");
    assert_eq!(review.source, "project");
    assert!(
        !review.model_invocation,
        "a header that never closed keeps the slash command only: the model does not get it"
    );

    // Closed header: `disable-model-invocation` is read, and the model does not get the skill either.
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: review\ndescription: a careful read\ndisable-model-invocation: true\n---\nbody\n",
    )
    .unwrap();
    let found = skills(&project, true);
    let review = found
        .iter()
        .find(|skill| skill.name == "review")
        .expect("the project's skill");
    assert!(!review.model_invocation);
    // A closed header without the field leaves the skill available to the model.
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: review\ndescription: a careful read\n---\nbody\n",
    )
    .unwrap();
    let found = skills(&project, true);
    let review = found
        .iter()
        .find(|skill| skill.name == "review")
        .expect("the project's skill");
    assert!(review.model_invocation);
}

#[test]
fn a_skill_header_past_the_scan_budget_is_left_out_rather_than_renamed() {
    // `session._skill_lines`: the read stops at 64 KiB, and a line cut short is dropped, so a name that runs past the
    // budget cannot become a different (shorter) name.
    let temp = Temp::new("skills-budget");
    let project = temp.path.join("project");
    let folder = project.join(".agents").join("skills").join("huge");
    fs::create_dir_all(&folder).unwrap();
    let huge = format!("---\nname: huge\ndescription: {}", "x".repeat(70_000));
    fs::write(folder.join("SKILL.md"), &huge).unwrap();
    let found = skills(&project, true);
    let huge = found
        .iter()
        .find(|skill| skill.name == "huge")
        .expect("the skill is still listed");
    assert!(huge.description.len() <= 500);
    assert!(
        !huge.model_invocation,
        "a header cut short by the scan budget keeps the slash command only"
    );
}
