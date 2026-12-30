//! Upstream 0.2.2 behaviour in `freehand-session`: `session.local_path` (only the user's own home is expanded),
//! `session.new_config(settings=…)`, `session.create(config=…)`, the sidebar `progress` summary,
//! `session.context_block` without `custom_context`, and `session_search` previews keeping a long match whole.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_session::settings::{self, SettingsError};
use freehand_session::sidebar::SidebarIndex;
use freehand_session::{config, models, paths, session_search, skills};

struct Temp {
    path: PathBuf,
}

impl Temp {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("fh-022-{tag}-{}-{nanos}", std::process::id()));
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

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
}

fn resolved(path: &Path) -> PathBuf {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match target.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => target,
    }
}

// ---- local_path / set_additional_directory -------------------------------------------------------- //

#[test]
fn local_path_expands_only_the_current_users_home() {
    let home = paths::user_home();
    assert_eq!(settings::local_path("docs").unwrap(), PathBuf::from("docs"));
    assert_eq!(settings::local_path("~").unwrap(), home);
    assert_eq!(settings::local_path("~/").unwrap(), home);
    assert_eq!(settings::local_path("~/docs").unwrap(), home.join("docs"));
    let error = settings::local_path("~other/docs").unwrap_err();
    assert_eq!(
        error,
        "Use ~ for only your own home directory, or give an explicit path."
    );
    assert!(settings::local_path("~other").is_err());
}

#[test]
fn the_directory_picker_rejects_another_account_and_keeps_the_saved_folders() {
    let temp = Temp::new("picker");
    let home = temp.path.join("home");
    let project = temp.path.join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    let error = settings::set_additional_directory_under(&home, &project, &project, "~other/docs", false)
        .expect_err("another account must not be expanded");
    let SettingsError(message) = error;
    assert_eq!(
        message,
        "Cannot resolve ~other/docs: Use ~ for only your own home directory, or give an explicit path."
    );
    let saved = settings::read_settings_under(&home).unwrap();
    assert!(saved.get("additional_directories").is_none(), "{saved:?}");

    // `~/` is the person's own home, as upstream's 0.2.2 test expects.
    if paths::user_home().is_absolute() {
        let added = settings::set_additional_directory_under(&home, &project, &project, "~/", false).unwrap();
        assert_eq!(added, vec![resolved(&paths::user_home())]);
    }
}

// ---- new_config(settings=…) / create(config=…) ---------------------------------------------------- //

#[test]
fn new_config_from_settings_uses_the_in_memory_settings() {
    let mut settings_map = Map::new();
    settings_map.insert("provider".into(), json!("openai-responses"));
    settings_map.insert("model".into(), json!("gpt-6.1-sol"));
    settings_map.insert("progress_updates".into(), json!(false));
    settings_map.insert("request_user_input".into(), json!(false));
    settings_map.insert("next_question".into(), json!(true));
    let cwd = Path::new("/work/demo");
    let actual = config::new_config_from_settings(cwd, true, None, &settings_map);
    let expected = config::new_config_with(cwd, true, None, &settings_map, &models::models_cache());
    assert_eq!(actual, expected);
    assert_eq!(actual["model"], "gpt-6.1-sol");
    assert_eq!(actual["progress_updates"], false);
    assert_eq!(actual["request_user_input"], false);
    assert_eq!(actual["next_question"], true);
    assert_eq!(actual["workdir"], "/work/demo");
}

#[test]
fn a_supplied_create_config_only_gets_the_real_workdir_and_missing_trust_default() {
    let mut supplied = Map::new();
    supplied.insert("provider".into(), json!("openai-responses"));
    supplied.insert("workdir".into(), json!("/before/worktree"));
    supplied.insert("model".into(), json!("picked-model"));
    supplied.insert("project_instructions".into(), json!(true));
    let config = config::create_config(Path::new("/real/worktree"), true, None, Some(&supplied), true, false);
    assert_eq!(config["workdir"], "/real/worktree");
    assert_eq!(config["model"], "picked-model");
    assert_eq!(
        config["project_instructions"], true,
        "a supplied value is kept even when trust is false"
    );
    let keys: Vec<&String> = config.keys().collect();
    assert_eq!(
        keys,
        ["provider", "workdir", "model", "project_instructions"]
            .iter()
            .collect::<Vec<_>>()
    );

    // Without the key, the project's trust decides.
    let mut bare = Map::new();
    bare.insert("workdir".into(), json!("/old"));
    let trusted = config::create_config(Path::new("/new"), true, None, Some(&bare), true, true);
    assert_eq!(trusted["workdir"], "/new");
    assert_eq!(trusted["project_instructions"], true);
    let untrusted = config::create_config(Path::new("/new"), true, None, Some(&bare), true, false);
    assert_eq!(untrusted["project_instructions"], false);

    // A session without a project never loads project instructions, whatever was supplied.
    let mut project = Map::new();
    project.insert("workdir".into(), json!("/old"));
    project.insert("project_instructions".into(), json!(true));
    let scratch = config::create_config(Path::new("/scratch/ws"), true, None, Some(&project), false, true);
    assert_eq!(scratch["workdir"], "/scratch/ws");
    assert_eq!(scratch["project_instructions"], false);
}

#[test]
fn create_config_builds_a_fresh_config_when_none_was_supplied() {
    let mut settings_map = Map::new();
    settings_map.insert("provider".into(), json!("openai-responses"));
    settings_map.insert("model".into(), json!("gpt-6.1-sol"));
    let config = config::create_config_with(
        Path::new("/work/fresh"),
        true,
        None,
        None,
        true,
        true,
        &settings_map,
        &Map::new(),
    );
    assert_eq!(config["model"], "gpt-6.1-sol");
    assert_eq!(config["workdir"], "/work/fresh");
    assert_eq!(config["project_instructions"], true);
}

// ---- sidebar progress ----------------------------------------------------------------------------- //

#[test]
fn the_sidebar_summary_carries_only_the_progress_subset_of_meta() {
    let temp = Temp::new("sidebar-progress");
    let root = temp.path.join("sessions");
    let dir = root.join("20261230-000000-bbbbbb");
    fs::create_dir_all(paths::state_dir(&dir)).unwrap();
    write_json(
        &paths::session_json(&dir),
        &json!({"id":"s","cwd":"/tmp","created":"","interactive":true}),
    );
    write_json(
        &paths::meta_json(&dir),
        &json!({
            "turn": 2,
            "status": "running",
            "model_calls": 3,
            "bash_calls": 1,
            "cost_usd": 0.5,
            "auth": "auto"
        }),
    );
    let index = SidebarIndex::new();
    let rows = index.read_in(&root, None);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert!(
        row.get("meta").is_none(),
        "the full run metadata stays out of the summary"
    );
    let progress = row["progress"].as_object().expect("progress object");
    assert_eq!(
        progress.keys().map(String::as_str).collect::<Vec<_>>(),
        ["status", "model_calls", "bash_calls"]
    );
    assert_eq!(
        Value::Object(progress.clone()),
        json!({"status": "running", "model_calls": 3, "bash_calls": 1})
    );

    // Missing progress fields are simply left out, and the cached summary is rebuilt when meta.json changes.
    write_json(&paths::meta_json(&dir), &json!({"turn": 2}));
    let rows = index.read_in(&root, None);
    assert_eq!(rows[0]["progress"], json!({}));
}

// ---- context_block: custom_context is gone -------------------------------------------------------- //

#[test]
fn context_block_no_longer_injects_custom_context() {
    let temp = Temp::new("context");
    let workspace = temp.path.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let mut settings_map = Map::new();
    settings_map.insert("custom_context".into(), json!("Always answer in French."));
    settings_map.insert("mcp_servers".into(), json!({"tools": {"command": "echo"}}));
    let block = skills::context_block_with_settings(&workspace, 40_000, false, None, "freehand mcp", &settings_map);
    assert!(!block.contains("<custom_context>"), "{block}");
    assert!(!block.contains("Always answer in French"), "{block}");
    assert!(block.starts_with("<context>\n<environment>"), "{block}");
    assert!(block.contains("<mcp_servers>"), "{block}");
    assert!(block.contains("- tools"), "{block}");
}

// ---- session_search preview keeps the whole match ------------------------------------------------ //

#[test]
fn a_search_preview_keeps_the_full_match_for_highlighting() {
    let temp = Temp::new("search-preview");
    let home = temp.path.join("home");
    let dir = home.join("sessions").join("s1");
    fs::create_dir_all(dir.join("log")).unwrap();
    let reference = format!("{}XY", "Abc123".repeat(33));
    let record = json!({"kind": "user", "text": format!("Ref: {reference} extra text"), "ts": 1});
    fs::write(paths::journal_jsonl(&dir), format!("{record}\n")).unwrap();
    write_json(&paths::session_json(&dir), &json!({"id": "s1", "cwd": "/work"}));
    let summary = json!({"id": "s1", "cwd": "/work", "path": dir});
    let index = session_search::Index::with_path(move || vec![summary.clone()], home.join("search.sqlite3"));
    for (length, expected) in [(62usize, 80usize), (80, 80), (81, 81), (114, 114), (200, 200)] {
        let needle = reference[..length].to_lowercase();
        let hit = index.lookup(&needle, 40);
        assert_eq!(
            hit.1.get("s1").map(String::as_str),
            Some(format!("Ref: {}", &reference[..expected]).as_str()),
            "needle length {length}"
        );
    }
    // A multi-byte match counts characters, not bytes: the whole match stays in the preview.
    let chinese = "汉".repeat(81);
    let dir2 = home.join("sessions").join("s2");
    fs::create_dir_all(dir2.join("log")).unwrap();
    let record2 = json!({"kind": "user", "text": format!("注: {chinese} 尾"), "ts": 1});
    fs::write(paths::journal_jsonl(&dir2), format!("{record2}\n")).unwrap();
    write_json(&paths::session_json(&dir2), &json!({"id": "s2", "cwd": "/work"}));
    let summary2 = json!({"id": "s2", "cwd": "/work", "path": dir2});
    let index2 = session_search::Index::with_path(move || vec![summary2.clone()], temp.path.join("search2.sqlite3"));
    let hit = index2.lookup(&chinese, 40);
    assert_eq!(
        hit.1.get("s2").map(String::as_str),
        Some(format!("注: {chinese}").as_str())
    );
}
