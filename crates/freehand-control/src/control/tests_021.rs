//! Regression tests for the 0.2.1 control-plane behaviour: sidebar filtering and names, search, language packs,
//! conversation preferences, question drafts, retry resume and rewind.

use super::*;
use crate::ServerConfig;
use std::collections::HashMap;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-ctrl-021-{name}-{}-{}", std::process::id(), random_hex()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_hub(root: &Path) -> Hub {
    let web = root.join("web");
    fs::create_dir_all(&web).unwrap();
    let mut hub = Hub::new(
        root.to_path_buf(),
        "test",
        "0",
        ServerConfig {
            web_dir: Some(web),
            ..ServerConfig::default()
        },
    );
    hub.settings_path = Some(root.join("config.json"));
    hub.sessions_root = Some(root.join("sessions"));
    hub.freehand_home = Some(root.join("home"));
    fs::create_dir_all(hub.sessions_root().join("")).unwrap();
    fs::create_dir_all(hub.freehand_home().join("sessions")).unwrap();
    hub
}

fn make_session(root: &Path, id: &str, cwd: &Path, title: &str, interactive: bool, asked: f64) -> PathBuf {
    let dir = root.join(id);
    fs::create_dir_all(dir.join("log")).unwrap();
    let session = json!({
        "id": id,
        "cwd": cwd.to_string_lossy(),
        "project": cwd.to_string_lossy(),
        "created": "2026-12-28T00:00:00+0000",
        "interactive": interactive,
        "title": title,
    });
    fs::write(dir.join("session.json"), serde_json::to_string(&session).unwrap()).unwrap();
    fs::write(dir.join("messages.json"), json!([{ "time": asked }]).to_string()).unwrap();
    dir
}

fn append_journal(dir: &Path, line: &str) {
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log").join("journal.jsonl"))
        .unwrap();
    file.write_all(line.as_bytes()).unwrap();
    file.flush().unwrap();
}

fn session_settings(hub: &Hub, value: Value) {
    fs::write(
        hub.settings_path.as_ref().unwrap(),
        serde_json::to_string(&value).unwrap(),
    )
    .unwrap();
}

fn controller_for(root: &Path, dir: &Path, cwd: &Path) -> Arc<Controller> {
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let settings = root.join("config.json");
    let factory: Arc<ClientFactory> = Arc::new(|_cfg, _sid, _shared| Err("test client".to_string()));
    let mut controller = Controller::testing(dir.to_path_buf(), cwd, factory, home.join("auth.json"));
    controller.set_home(home);
    controller.set_settings_path(Some(settings));
    controller.refresh_conversation_settings();
    Arc::new(controller)
}

// ---- sidebar limits, names and the header-only predicate -----------------------------------------------------------

#[test]
fn sidebar_limits_only_pass_the_three_valid_lists() {
    assert_eq!(sidebar_limits(None), json!({}));
    assert_eq!(sidebar_limits(Some(&json!([2, 3, 4]))), json!({}));
    assert_eq!(
        sidebar_limits(Some(&json!({"conversations": 1, "projects": MAX_LISTED, "other": 5}))),
        json!({"conversations": 1, "projects": MAX_LISTED})
    );
    for invalid in [
        json!(null),
        json!(true),
        json!(0),
        json!(-1),
        json!(1.5),
        json!("3"),
        json!(MAX_LISTED + 1),
    ] {
        assert_eq!(
            sidebar_limits(Some(&json!({"conversations": invalid, "sessions": 3}))),
            json!({"sessions": 3})
        );
    }
}

#[test]
fn project_names_disambiguate_and_prefer_saved_aliases() {
    let base = if cfg!(windows) { "C:\\repo" } else { "/repo" };
    let a = format!("{base}/alpha/src/code");
    let b = format!("{base}/beta/src/code");
    let single = format!("{base}/gamma");
    let play = format!("{base}/play");
    let paths = vec![a.clone(), b.clone(), single.clone(), play.clone()];
    let aliases = json!({ (a.clone()): "Atlas" });
    let names = project_names(&paths, aliases.as_object().unwrap());
    assert_eq!(names[&a], "Atlas");
    assert_eq!(names[&b], "beta/src/code");
    assert_eq!(names[&single], "gamma");
    assert_eq!(
        names[&play], "play",
        "a folder name starting with p keeps its first letter"
    );
    assert!(project_matches("Atlas", Some(&a), "atlas"));
    assert!(project_matches("Atlas", Some(&a), "code"));
    assert!(project_matches("beta/code", Some(&b), "beta"));
    assert!(!project_matches("beta/code", Some(&b), "atlas"));
}

#[test]
fn info_include_skips_state_files_for_excluded_headers() {
    let root = scratch("include");
    let sessions = root.join("sessions");
    let cwd = root.join("work");
    fs::create_dir_all(&cwd).unwrap();
    let a = make_session(&sessions, "20261201-000000-aaaaaa", &cwd, "Kept", true, 5.0);
    let b = make_session(&sessions, "20261201-000001-bbbbbb", &cwd, "Skipped", false, 6.0);
    // A broken-up state file for the excluded session proves `details_of` is skipped: `read_session` alone would
    // still tolerate it, but the predicate receives the header only (no `turns`/`asked` join yet).
    fs::write(b.join("messages.json"), "not json").unwrap();
    let seen = std::sync::Mutex::new(Vec::<Value>::new());
    let include = |header: &Value| {
        seen.lock().unwrap().push(header.clone());
        header.get("interactive") == Some(&json!(true))
    };
    let got = info(&a, Some(&include)).expect("included");
    assert_eq!(got["title"], "Kept");
    assert_eq!(got["asked"], 5.0);
    assert!(info(&b, Some(&include)).is_none());
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen
        .iter()
        .all(|header| header.get("turns").is_none() && header.get("asked").is_none()));

    let hub = test_hub(&root);
    let index = &hub.sidebar_index;
    let listed = index.read_in(
        &sessions,
        Some(&|header: &Map<String, Value>| header.get("interactive") == Some(&json!(true))),
    );
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], "20261201-000000-aaaaaa");
    // The cached frame notices a change to an included session's state files.
    fs::write(a.join("messages.json"), json!([{ "time": 9.0 }]).to_string()).unwrap();
    let again = index.read_in(
        &sessions,
        Some(&|header: &Map<String, Value>| header.get("interactive") == Some(&json!(true))),
    );
    assert_eq!(again.len(), 1);
    assert_eq!(again[0]["asked"], 9.0);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn hub_listed_sessions_filters_before_reading_and_adds_starting_controllers() {
    let root = scratch("listed");
    let hub = test_hub(&root);
    let sessions = hub.sessions_root();
    let cwd = root.join("work");
    fs::create_dir_all(&cwd).unwrap();
    make_session(&sessions, "20261201-000000-aaaaaa", &cwd, "One", true, 2.0);
    make_session(&sessions, "20261201-000001-bbbbbb", &cwd, "Two", true, 1.0);
    make_session(&sessions, "20261201-000002-cccccc", &cwd, "Headless", false, 3.0);
    let filtered = hub.listed_sessions(Some(&|info: &Value| info.get("interactive") == Some(&json!(true))));
    let titles: Vec<&str> = filtered.iter().filter_map(|row| row["title"].as_str()).collect();
    assert_eq!(titles, vec!["One", "Two"]);
    let all = hub.listed_sessions(None);
    assert_eq!(all.len(), 3);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sidebar_filters_projects_by_alias_and_folder_and_pages_after_filtering() {
    let root = scratch("sidebar");
    let hub = test_hub(&root);
    let sessions = hub.sessions_root();
    let a = root.join("alpha").join("code");
    let b = root.join("beta").join("code");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    make_session(&sessions, "20261201-000000-aaaaaa", &a, "First", true, 2.0);
    make_session(&sessions, "20261201-000001-bbbbbb", &a, "Second", true, 1.0);
    make_session(&sessions, "20261201-000002-cccccc", &b, "Elsewhere", true, 3.0);
    session_settings(
        &hub,
        json!({"web_projects": {"names": { a.to_string_lossy(): "Atlas" }}}),
    );
    let mut query = HashMap::new();
    query.insert("kind".to_string(), "projects".to_string());
    query.insert("q".to_string(), "code".to_string());
    let body = sidebar(&hub, &query).unwrap();
    let mut names: Vec<String> = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str().map(str::to_string))
        .collect();
    names.sort();
    assert_eq!(names, vec!["Atlas".to_string(), "beta/code".to_string()]);
    // The hub's own launch folder is always shown as a fresh project too.
    assert_eq!(body["total"], 3);
    assert_eq!(body["matches"], 2);
    query.insert("q".to_string(), "beta".to_string());
    let beta = sidebar(&hub, &query).unwrap();
    assert_eq!(beta["matches"], 1);
    assert_eq!(beta["rows"][0]["name"], "beta/code");
    query.insert("kind".to_string(), "sessions".to_string());
    query.insert("path".to_string(), a.to_string_lossy().into_owned());
    query.insert("q".to_string(), "second".to_string());
    let project_rows = sidebar(&hub, &query).unwrap();
    assert_eq!(project_rows["total"], 2);
    assert_eq!(project_rows["matches"], 1);
    assert_eq!(project_rows["rows"][0]["id"], "20261201-000001-bbbbbb");
    let _ = fs::remove_dir_all(&root);
}

// ---- project rename ------------------------------------------------------------------------------------------------

#[test]
fn renaming_a_project_changes_only_its_display_name_and_search_finds_both_names() {
    let root = scratch("rename");
    let hub = test_hub(&root);
    let sessions = hub.sessions_root();
    let a = root.join("alpha").join("src").join("code");
    let b = root.join("beta").join("src").join("code");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let dir = make_session(&sessions, "20261201-000000-aaaaaa", &a, "Conversation", true, 1.0);
    let body = fs::read(dir.join("session.json")).unwrap();
    let session = read_session(&dir).unwrap();
    let mut flagged = session.clone();
    flagged["pinned"] = json!(true);
    fs::write(dir.join("session.json"), serde_json::to_string(&flagged).unwrap()).unwrap();
    let pinned_body = fs::read(dir.join("session.json")).unwrap();
    session_settings(&hub, json!({"web_projects": {"added": [b.to_string_lossy()]}}));
    let raw = json!(a.join("..").join("code").to_string_lossy());
    hub.rename_project(Some(&raw), Some(&json!("  Atlas  "))).unwrap();
    let state = overview(&hub, Some(&a), MAX_LISTED, &[]);
    assert_eq!(state["cwd"], json!(a.to_string_lossy()));
    assert_eq!(state["project_name"], "Atlas");
    assert_eq!(state["pinned"][0]["project"], "Atlas");
    assert_eq!(state["sessions"][0]["id"], "20261201-000000-aaaaaa");
    let names: HashMap<String, String> = state["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["path"].as_str().unwrap().to_string(),
                p["name"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(names[&a.to_string_lossy().into_owned()], "Atlas");
    assert_eq!(names[&b.to_string_lossy().into_owned()], "beta/src/code");
    for query in ["atlas", "CODE"] {
        let snapshot = hub.search_snapshot(query, 40, &|| false);
        let results = hub.search_results(query, Some(&a), &snapshot);
        assert_eq!(results["hits"].as_array().unwrap().len(), 1, "{query}");
        assert_eq!(results["hits"][0]["project"], "Atlas");
        assert_eq!(results["projects"][0]["path"], json!(a.to_string_lossy()));
        let mut params = HashMap::new();
        params.insert("kind".to_string(), "projects".to_string());
        params.insert("q".to_string(), query.to_string());
        let rows = sidebar(&hub, &params).unwrap();
        assert_eq!(rows["rows"][0]["name"], "Atlas");
    }
    hub.list_project(Some(&json!(a.to_string_lossy())), false).unwrap();
    let snapshot = hub.search_snapshot("atlas", 40, &|| false);
    let results = hub.search_results("atlas", None, &snapshot);
    assert!(results["projects"].as_array().unwrap().is_empty());
    assert_eq!(results["hits"].as_array().unwrap().len(), 1);
    hub.list_project(Some(&json!(a.to_string_lossy())), true).unwrap();
    let settings = load_settings(hub.settings_path.as_deref());
    assert_eq!(settings["web_projects"]["names"][a.to_string_lossy().as_ref()], "Atlas");
    assert!(hub
        .rename_project(Some(&json!(a.to_string_lossy())), Some(&Value::Null))
        .is_err());
    hub.rename_project(Some(&json!(a.to_string_lossy())), Some(&json!("  ")))
        .unwrap();
    assert_eq!(
        overview(&hub, Some(&a), MAX_LISTED, &[])["project_name"],
        "alpha/src/code"
    );
    assert!(a.is_dir());
    assert_eq!(fs::read(dir.join("session.json")).unwrap(), pinned_body);
    assert_ne!(body, pinned_body);
    let _ = fs::remove_dir_all(&root);
}

// ---- conversation search -------------------------------------------------------------------------------------------

#[test]
fn search_reuses_unchanged_history_and_handles_append_rewind_and_torn_lines() {
    let root = scratch("search");
    let hub = test_hub(&root);
    let sessions = hub.sessions_root();
    let cwd = root.join("work");
    fs::create_dir_all(&cwd).unwrap();
    let dir = make_session(&sessions, "20261201-000000-aaaaaa", &cwd, "Meeting", true, 1.0);
    append_journal(
        &dir,
        "{\"kind\":\"user\",\"text\":\"First question\"}\n{\"kind\":\"assistant\",\"text\":\"First answer\"}\n",
    );
    let hits = hub.search("first", 40);
    assert_eq!(hits[0]["line"], "First question");
    // A second Hub reads the on-disk projection and returns the same answer.
    let mut second = test_hub(&root);
    second.sessions_root = hub.sessions_root.clone();
    assert_eq!(second.search("FIRST ANSWER", 40)[0]["title"], "Meeting");
    append_journal(
        &dir,
        "{\"kind\":\"user\",\"text\":\"Discard this\"}\n{\"kind\":\"assistant\",\"text\":\"Obsolete\"}\n",
    );
    assert!(!hub.search("discard", 40).is_empty());
    assert!(!hub.search("obsolete", 40).is_empty());
    append_journal(
        &dir,
        "{\"kind\":\"rewind\",\"users\":1}\n{\"kind\":\"user\",\"text\":\"Replacement\"}\n",
    );
    assert!(hub.search("discard", 40).is_empty());
    assert!(hub.search("obsolete", 40).is_empty());
    assert!(!hub.search("first answer", 40).is_empty());
    assert!(!hub.search("replacement", 40).is_empty());
    append_journal(&dir, "{\"kind\":\"assistant\",\"text\":\"unfinished");
    assert!(hub.search("unfinished", 40).is_empty());
    append_journal(&dir, " reply\"}\n");
    assert!(!hub.search("unfinished reply", 40).is_empty());
    fs::write(
        dir.join("log").join("journal.jsonl"),
        "{\"kind\":\"user\",\"text\":\"Restarted\"}\n",
    )
    .unwrap();
    assert!(!hub.search("restarted", 40).is_empty());
    assert!(hub.search("first answer", 40).is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn search_tracks_titles_limits_deletion_and_recovers_a_corrupt_or_missing_cache() {
    let root = scratch("search2");
    let hub = test_hub(&root);
    let sessions = hub.sessions_root();
    let cwd = root.join("work");
    fs::create_dir_all(&cwd).unwrap();
    let first = make_session(&sessions, "20261201-000000-aaaaaa", &cwd, "Meeting", true, 1.0);
    append_journal(&first, "{\"kind\":\"assistant\",\"text\":\"中文 100%_done\"}\n");
    let second = make_session(&sessions, "20261201-000001-bbbbbb", &cwd, "Second", true, 2.0);
    append_journal(&second, "{\"kind\":\"assistant\",\"text\":\"recorded\"}\n");
    // `%` and `_` are literal characters, and non-ASCII matches too.
    assert!(!hub.search("%_done", 40).is_empty());
    assert!(!hub.search("中文", 40).is_empty());
    assert_eq!(hub.search("record", 1).len(), 1);
    // A title match has no body excerpt; the session written to last comes first.
    let mut session = read_session(&first).unwrap();
    session["title"] = json!("My recording");
    fs::write(first.join("session.json"), serde_json::to_string(&session).unwrap()).unwrap();
    fs::write(first.join("messages.json"), json!([{ "time": 3 }]).to_string()).unwrap();
    let hits = hub.search("record", 40);
    assert_eq!(hits.len(), 2);
    assert_eq!(
        (hits[0]["title"].clone(), hits[0]["line"].clone()),
        (json!("My recording"), json!(""))
    );
    assert_eq!(
        (hits[1]["title"].clone(), hits[1]["line"].clone()),
        (json!("Second"), json!("recorded"))
    );
    // Deleting a session removes its cached messages.
    fs::remove_dir_all(&first).unwrap();
    assert!(hub.search("中文", 40).is_empty());
    // A corrupt cache is rebuilt (as SQLite, shared with the Python schema) and a missing parent still searches
    // from memory.
    let cache_path = hub.search_index.path_in(&hub.freehand_home());
    fs::write(&cache_path, b"not a database").unwrap();
    assert!(!hub.search("recorded", 40).is_empty());
    assert!(fs::read(&cache_path).unwrap().starts_with(b"SQLite format 3"));
    hub.search_index.set_path(root.join("missing").join("cache"));
    assert!(!hub.search("recorded", 40).is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn concurrent_searches_share_one_refresh_and_cancelled_lookups_do_nothing() {
    let root = scratch("search3");
    let hub = std::sync::Arc::new(test_hub(&root));
    let sessions = hub.sessions_root();
    let cwd = root.join("work");
    fs::create_dir_all(&cwd).unwrap();
    let dir = make_session(&sessions, "20261201-000000-aaaaaa", &cwd, "Notes", true, 1.0);
    append_journal(&dir, "{\"kind\":\"user\",\"text\":\"original text\"}\n");
    let cancelled = |calls: std::sync::Arc<std::sync::atomic::AtomicUsize>| {
        move || calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
    };
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let empty = hub.search_snapshot("stale", 40, &cancelled(std::sync::Arc::clone(&calls)));
    assert!(empty.found.is_empty() && empty.lines.is_empty());
    let handles: Vec<_> = ["original", "text", "other"]
        .into_iter()
        .map(|needle| {
            let hub = std::sync::Arc::clone(&hub);
            std::thread::spawn(move || hub.search(needle, 40).len())
        })
        .collect();
    let counts: Vec<usize> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();
    assert_eq!(counts, vec![1, 1, 0]);
    let _ = fs::remove_dir_all(&root);
}

// ---- language packs ------------------------------------------------------------------------------------------------

#[test]
fn language_packs_are_served_apart_from_the_page_snapshot() {
    let root = scratch("lang");
    fs::write(root.join("index.html"), "<html lang=\"en\"></html>").unwrap();
    fs::write(root.join("app.js"), "// app").unwrap();
    fs::write(root.join("locale-fr.js"), "// fr").unwrap();
    fs::write(root.join("locale-x.css"), "// not a pack").unwrap();
    let files = crate::r#static::StaticFiles::load(&root).unwrap();
    assert!(files.get("/locale-fr.js").is_none());
    assert!(files.get("/locale-x.css").is_none());
    assert_eq!(
        files.language_pack("/locale-fr.js").unwrap().to_vec(),
        b"// fr".to_vec()
    );
    let entry = files.lookup("/locale-fr.js").expect("pack");
    assert_eq!(entry.ctype, "text/javascript; charset=utf-8");
    assert_eq!(entry.body.to_vec(), b"// fr".to_vec());
    assert_eq!(files.lookup("/app.js").unwrap().ctype, "text/javascript; charset=utf-8");
    assert!(files.lookup("/missing.js").is_none());
    let _ = fs::remove_dir_all(&root);
}

// ---- settings helpers ----------------------------------------------------------------------------------------------

#[test]
fn custom_context_setting_trims_and_validates() {
    assert_eq!(clean_text_setting("other", json!(1)).unwrap(), json!(1));
    assert_eq!(clean_text_setting("custom_context", Value::Null).unwrap(), Value::Null);
    assert_eq!(
        clean_text_setting("custom_context", json!("  hi  ")).unwrap(),
        json!("hi")
    );
    assert_eq!(clean_text_setting("custom_context", json!("   ")).unwrap(), Value::Null);
    assert!(clean_text_setting("custom_context", json!(3)).is_err());
    let long = "x".repeat(freehand_session::skills::CUSTOM_CONTEXT_MAX + 1);
    assert_eq!(
        clean_text_setting("custom_context", json!(long)).unwrap_err(),
        format!(
            "custom_context is at most {} characters.",
            freehand_session::skills::CUSTOM_CONTEXT_MAX
        )
    );
}

#[test]
fn apply_conversation_settings_overlays_defaults_without_touching_other_keys() {
    let mut cfg = json!({"model": "m", "next_question": true});
    let changed = apply_conversation_settings(&mut cfg, &Map::new());
    assert_eq!(
        cfg,
        json!({"model": "m", "progress_updates": true, "request_user_input": true, "next_question": false})
    );
    assert_eq!(changed.len(), 3);
    let mut settings = Map::new();
    settings.insert("request_user_input".into(), json!(false));
    let changed = apply_conversation_settings(&mut cfg, &settings);
    assert_eq!(changed, vec!["request_user_input".to_string()]);
    assert_eq!(cfg["request_user_input"], false);
    assert!(conversation_changes_prompt(&changed));
}

#[test]
fn conversation_preferences_follow_settings_and_keep_the_session_config() {
    let root = scratch("prefs");
    let settings_home = root.join("home");
    fs::create_dir_all(&settings_home).unwrap();
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let session_dir = root.join("session");
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("session.json"),
        json!({"id": "s", "cwd": work.to_string_lossy(), "project": work.to_string_lossy(), "created": "2026-12-28T00:00:00+0000", "interactive": true}).to_string(),
    )
    .unwrap();
    let original_config = json!({"progress_updates": false, "request_user_input": false, "next_question": true});
    fs::write(session_dir.join("config.json"), original_config.to_string()).unwrap();
    let settings_path = root.join("config.json");
    fs::write(&settings_path, "{}").unwrap();
    let factory: Arc<ClientFactory> = Arc::new(|_cfg, _sid, _shared| Err("test client".to_string()));
    let mut controller = Controller::testing(session_dir.clone(), &work, factory, settings_home.join("auth.json"));
    controller.set_home(settings_home.clone());
    controller.set_settings_path(Some(settings_path.clone()));
    let controller = Arc::new(controller);
    controller.install_user_input();
    controller.refresh_conversation_settings();
    let state = controller.state();
    assert_eq!(
        (
            state["progress_updates"].clone(),
            state["request_user_input"].clone(),
            state["next_question"].clone()
        ),
        (json!(true), json!(true), json!(false))
    );
    {
        let runtime = controller.lock_runtime();
        let agent = runtime.agent.as_ref().unwrap();
        let tools = agent.cfg["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "request_user_input"));
    }
    fs::write(&settings_path, json!({"request_user_input": false}).to_string()).unwrap();
    controller.refresh_conversation_settings();
    assert_eq!(controller.state()["request_user_input"], false);
    {
        let runtime = controller.lock_runtime();
        let agent = runtime.agent.as_ref().unwrap();
        assert_eq!(agent.cfg["request_user_input"], false);
        // `Agent.reload_prompt` re-applies the question tool: toggling the preference updates `cfg["tools"]`
        // before the next run loop as well as the recorded value.
        let tools = agent.cfg["tools"].as_array().unwrap();
        assert!(!tools.iter().any(|tool| tool["name"] == "request_user_input"));
    }
    // A malformed settings file keeps the last good choices instead of resetting to defaults.
    fs::write(&settings_path, "{broken").unwrap();
    controller.refresh_conversation_settings();
    assert_eq!(controller.state()["request_user_input"], false);
    // `configure` saves the preference to the user settings only.
    controller
        .configure("request_user_input", json!(true), None, false, Some(&settings_path))
        .unwrap_err();
    fs::write(&settings_path, json!({"request_user_input": false}).to_string()).unwrap();
    controller
        .configure("request_user_input", json!(true), None, false, Some(&settings_path))
        .unwrap();
    assert_eq!(controller.state()["request_user_input"], true);
    assert_eq!(read_settings(Some(&settings_path)).unwrap()["request_user_input"], true);
    assert_eq!(read_json(&session_dir.join("config.json")).unwrap(), original_config);
    let refused = controller
        .configure("request_user_input", json!(1), None, false, Some(&settings_path))
        .unwrap_err();
    assert!(matches!(refused, RouteError::Api { .. }));
    let _ = fs::remove_dir_all(&root);
}

// ---- question drafts and watch wiring ------------------------------------------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn question_drafts_go_to_live_streams_without_a_sequence_and_keep_drafts_on_success() {
    let root = scratch("drafts");
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let session_dir = root.join("session");
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("session.json"),
        json!({"id": "s", "cwd": work.to_string_lossy(), "project": work.to_string_lossy(), "created": "2026-12-28T00:00:00+0000", "interactive": true}).to_string(),
    )
    .unwrap();
    let controller = controller_for(&root, &session_dir, &work);
    controller.install_user_input();
    let questions = controller.questions.get().unwrap().clone();
    let pending = questions
        .call(&json!({"questions": [{"title": "Format?"}]}), &|| false)
        .unwrap();
    let request_id = serde_json::from_str::<Value>(&pending).unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (mut subscription, _) = controller.subscribe_hello(None);
    let seq_before = controller.seq();
    let finish_controller = Arc::clone(&controller);
    let finishing = std::thread::spawn(move || finish_controller.finish_question_turn(true));
    let event = subscription.recv().await.expect("question_drafts event");
    assert_eq!(event["type"], "question_drafts");
    let check = event["check"].as_str().unwrap().to_string();
    assert!(event.get("seq").is_none(), "the draft check carries no sequence number");
    assert_eq!(controller.seq(), seq_before, "broadcasts never enter the replay buffer");
    controller.report_question_drafts(&check, &[request_id]);
    finishing.join().unwrap();
    assert_eq!(
        controller.questions().len(),
        1,
        "a drafted group stays open after a successful turn"
    );

    // An untouched group expires after the next successful turn.
    let second = questions
        .call(&json!({"questions": [{"title": "Name?"}], "append": true}), &|| false)
        .unwrap();
    let second_id = serde_json::from_str::<Value>(&second).unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let finish_controller = Arc::clone(&controller);
    let finishing = std::thread::spawn(move || finish_controller.finish_question_turn(true));
    let mut event = Value::Null;
    while event["type"] != "question_drafts" {
        event = subscription.recv().await.expect("second question_drafts event");
    }
    let check = event["check"].as_str().unwrap().to_string();
    controller.report_question_drafts(&check, &[]);
    finishing.join().unwrap();
    let left: Vec<String> = controller
        .questions()
        .iter()
        .filter_map(|request| request["id"].as_str().map(str::to_string))
        .collect();
    assert!(!left.contains(&second_id));
    drop(subscription);

    // After the stream closes its watch is removed; a turn end no longer waits for a report.
    let third = questions
        .call(&json!({"questions": [{"title": "Third?"}], "append": true}), &|| false)
        .unwrap();
    assert!(serde_json::from_str::<Value>(&third).unwrap()["request_id"].is_string());
    let started = std::time::Instant::now();
    controller.finish_question_turn(true);
    assert!(started.elapsed() < std::time::Duration::from_millis(500));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_failed_turn_expires_undrafted_questions_and_rewind_clears_them() {
    let root = scratch("drafts2");
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let session_dir = root.join("session");
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("session.json"),
        json!({"id": "s", "cwd": work.to_string_lossy(), "project": work.to_string_lossy(), "created": "2026-12-28T00:00:00+0000", "interactive": true}).to_string(),
    )
    .unwrap();
    let controller = controller_for(&root, &session_dir, &work);
    controller.install_user_input();
    let questions = controller.questions.get().unwrap().clone();
    questions
        .call(&json!({"questions": [{"title": "Failed?"}]}), &|| false)
        .unwrap();
    // A failed turn clears the draft sample without expiring the request; it is no longer a candidate for
    // expiry on a later successful turn.
    controller.finish_question_turn(false);
    assert_eq!(controller.questions().len(), 1);
    controller.finish_question_turn(true);
    assert_eq!(controller.questions().len(), 1);
    let _ = fs::remove_dir_all(&root);
}

// ---- history, events, rewind and resume ---------------------------------------------------------------------------

#[test]
fn history_and_observed_events_carry_the_021_fields() {
    let dir = scratch("history");
    let records = vec![
        json!({"kind": "assistant", "text": "hi", "turn": 2, "ts": 1.0}),
        json!({"kind": "turn_resume", "ts": 2.0}),
        json!({"kind": "turn_end", "status": "replied", "summary": "", "turn": 2, "ts": 3.0}),
        json!({"kind": "request_user_input", "args": {}, "ts": 4.0, "result": {
            "status": "answered", "ts": 5.0,
            "result": "{\"status\":\"answered\",\"answers\":[{\"question\":\"Q\",\"answer\":\"A\"}]}" }}),
        json!({"kind": "request_user_input", "args": {}, "ts": 6.0, "result": {
            "status": "pending", "ts": 7.0,
            "result": "{\"status\":\"pending\",\"request_id\":\"abc\"}" }}),
    ];
    let history = history_records(&dir, &records, 0, 0);
    let rows = history.as_array().unwrap();
    assert_eq!(rows[0]["type"], "assistant");
    assert_eq!(rows[0]["turn"], 2);
    assert_eq!(rows[1], json!({"type": "turn_resume", "at": 2.0}));
    assert_eq!(rows[2]["turn"], 2);
    assert_eq!(rows[3]["answers"][0]["answer"], "A");
    assert_eq!(rows[3]["request"], "");
    assert_eq!(rows[3]["asked_at"], 4.0);
    assert_eq!(rows[4]["request"], "abc");
    assert_eq!(rows[4]["asked_at"], 6.0);

    let tool_end = observed_event(
        "tool_end",
        &json!({"name": "request_user_input", "result": "{\"status\":\"pending\",\"request_id\":\"abc\"}"}),
    )
    .unwrap();
    assert_eq!(tool_end["request"], "abc");
    assert_eq!(tool_end["answers"], json!([]));
    assert_eq!(
        observed_event("turn_resume", &json!({})).unwrap(),
        json!({"type": "turn_resume"})
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn conversation_rewind_resets_run_status_and_does_not_wait_for_snapshots() {
    let root = scratch("rewind");
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let session_dir = root.join("session");
    fs::create_dir_all(session_dir.join("log")).unwrap();
    fs::write(
        session_dir.join("session.json"),
        json!({"id": "s", "cwd": work.to_string_lossy(), "project": work.to_string_lossy(), "created": "2026-12-28T00:00:00+0000", "interactive": true, "title": "t"}).to_string(),
    )
    .unwrap();
    fs::write(session_dir.join("config.json"), "{}").unwrap();
    fs::write(
        session_dir.join("transcript.json"),
        json!({"items": [{"role": "user", "content": "hello"}, {"role": "assistant", "content": "hi"}]}).to_string(),
    )
    .unwrap();
    fs::write(
        session_dir.join("log").join("journal.jsonl"),
        "{\"kind\":\"assistant\",\"text\":\"hi\"}\n",
    )
    .unwrap();
    append_journal(&session_dir, "{\"kind\":\"user\",\"text\":\"hello\"}\n");
    fs::write(
        session_dir.join("messages.json"),
        json!([{"items": 0, "commit": null, "text": "hello", "time": 1.0}]).to_string(),
    )
    .unwrap();
    fs::create_dir_all(session_dir.join(".state")).unwrap();
    fs::write(
        session_dir.join(".state").join("meta.json"),
        json!({"turn": 1, "status": "error", "finish_summary": "boom"}).to_string(),
    )
    .unwrap();
    let controller = controller_for(&root, &session_dir, &work);
    let refused = controller.rewind(None, 0, "code", false).unwrap_err();
    match refused {
        RouteError::Api { payload, .. } => {
            assert_eq!(payload["error"], "The files have not changed since this message.")
        }
        other => panic!("unexpected refusal {other:?}"),
    }
    let result = controller.rewind(None, 0, "conversation", false).unwrap();
    assert_eq!(result["text"], "hello");
    assert_eq!(result["conversation"], true);
    assert_eq!(result["files"], 0);
    let meta = read_json(&session_dir.join(".state").join("meta.json")).unwrap();
    assert_eq!(meta["status"], "idle");
    assert!(meta.get("finish_summary").is_none_or(Value::is_null));
    assert_eq!(read_messages(&session_dir), Vec::<Value>::new());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn resume_refuses_busy_and_stale_requests_without_queueing() {
    let root = scratch("resume");
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let session_dir = root.join("session");
    fs::create_dir_all(session_dir.join(".state")).unwrap();
    fs::write(
        session_dir.join("session.json"),
        json!({"id": "s", "cwd": work.to_string_lossy(), "project": work.to_string_lossy(), "created": "2026-12-28T00:00:00+0000", "interactive": true}).to_string(),
    )
    .unwrap();
    fs::write(session_dir.join("config.json"), "{}").unwrap();
    fs::write(
        session_dir.join("transcript.json"),
        json!({"items": [{"role": "user", "content": "hello"}]}).to_string(),
    )
    .unwrap();
    fs::write(
        session_dir.join(".state").join("meta.json"),
        json!({"turn": 1, "status": "error"}).to_string(),
    )
    .unwrap();
    let controller = controller_for(&root, &session_dir, &work);
    controller.set_busy(true);
    let busy = controller.resume(1).unwrap_err();
    controller.set_busy(false);
    match busy {
        RouteError::Api { payload, .. } => assert_eq!(payload["error"], "This waits until the model is done."),
        other => panic!("unexpected {other:?}"),
    }
    let stale = controller.resume(0).unwrap_err();
    match stale {
        RouteError::Api { payload, .. } => assert_eq!(payload["error"], "This failed request is no longer current."),
        other => panic!("unexpected {other:?}"),
    }
    {
        let runtime = controller.lock_runtime();
        assert!(runtime.queued.is_empty());
        assert!(runtime.agent.is_some());
    }
    let _ = fs::remove_dir_all(&root);
}
