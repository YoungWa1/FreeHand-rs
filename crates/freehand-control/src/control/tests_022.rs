//! Regression tests for the 0.2.2 control-plane behaviour: manual retry visibility and `retry_end`, stopped
//! follow-up returns, removed `custom_context`, picker-selected sessions and the preview security policy.

use super::*;
use crate::hub::ping_body;
use crate::ServerConfig;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-ctrl-022-{name}-{}-{}", std::process::id(), random_hex()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn session_fixture(root: &Path) -> (PathBuf, PathBuf) {
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let session_dir = root.join("session");
    fs::create_dir_all(session_dir.join("log")).unwrap();
    fs::write(
        session_dir.join("session.json"),
        json!({
            "id": "s",
            "cwd": work.to_string_lossy(),
            "project": work.to_string_lossy(),
            "created": "2026-12-30T00:00:00+0000",
            "interactive": true,
        })
        .to_string(),
    )
    .unwrap();
    fs::write(session_dir.join("config.json"), "{}").unwrap();
    (work, session_dir)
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
    fs::create_dir_all(hub.sessions_root()).unwrap();
    fs::create_dir_all(hub.freehand_home().join("sessions")).unwrap();
    hub
}

// ---- /api/ping busy reflects running terminals --------------------------------------------------------------------

static TERMINAL_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct TestTerminalHost;

impl crate::terminals::TerminalHost for TestTerminalHost {
    fn running(&self) -> bool {
        TERMINAL_RUNNING.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn running_owned(&self, _owner: &str) -> bool {
        false
    }

    fn close_owned(&self, _owner: &str) {}

    fn close_all(&self) {}
}

struct ResetTerminalRunning;

impl Drop for ResetTerminalRunning {
    fn drop(&mut self) {
        TERMINAL_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn ping_body_reports_a_running_terminal_as_busy() {
    crate::terminals::install(TestTerminalHost);
    let _reset = ResetTerminalRunning;
    let root = scratch("ping");
    let hub = test_hub(&root);
    TERMINAL_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(ping_body(&hub)["busy"], false);
    TERMINAL_RUNNING.store(true, std::sync::atomic::Ordering::SeqCst);
    let body = ping_body(&hub);
    assert_eq!(body["busy"], true);
    assert_eq!(body["build"], "test");
    assert!(body["pid"].is_u64());
    let _ = fs::remove_dir_all(&root);
}

// ---- doing and retry visibility ------------------------------------------------------------------------------------

#[test]
fn doing_022_tracks_retry_and_does_not_carry_a_step_label() {
    assert_eq!(
        doing(&json!({"type": "turn_resume"}), None),
        Some(json!({"kind": "retrying"}))
    );
    let retrying = json!({"kind": "retrying"});
    assert_eq!(
        doing(&json!({"type": "model_call"}), Some(&retrying)),
        Some(retrying.clone()),
        "a manual retry stays visible through the request's start"
    );
    assert_eq!(
        doing(&json!({"type": "retry_end"}), Some(&retrying)),
        Some(json!({"kind": "thinking"}))
    );
    assert_eq!(
        doing(&json!({"type": "retry"}), None),
        Some(json!({"kind": "retrying"}))
    );
    let described = json!({
        "type": "tool_start",
        "name": "bash",
        "args": {"command": "make", "description": "  Build\n the site  "}
    });
    let command = doing(&described, None).unwrap();
    assert_eq!(
        command,
        json!({"kind": "command", "text": "Build the site", "label": "Build the site"})
    );
    assert_eq!(
        doing(&json!({"type": "model_call"}), Some(&command)),
        Some(json!({"kind": "thinking"})),
        "the description belongs only to the running command"
    );
    let plain = doing(
        &json!({"type": "tool_start", "name": "bash", "args": {"command": "  pytest -q\nmore"}}),
        None,
    )
    .unwrap();
    assert_eq!(plain, json!({"kind": "command", "text": "pytest -q"}));
    // Falsy non-string commands become no line; a truthy number keeps Python's `str` text (from `freehand_core`).
    assert_eq!(
        doing(
            &json!({"type": "tool_start", "name": "bash", "args": {"command": 0}}),
            None
        )
        .unwrap()["text"],
        ""
    );
    assert_eq!(
        doing(
            &json!({"type": "tool_start", "name": "bash", "args": {"command": 123}}),
            None
        )
        .unwrap()["text"],
        "123"
    );
    assert_eq!(
        doing(&json!({"type": "tool_start", "name": "read_image", "args": {}}), None),
        Some(json!({"kind": "tool", "text": "read_image"}))
    );
    assert_eq!(
        doing(&json!({"type": "compaction_start"}), Some(&command)),
        Some(json!({"kind": "compacting"}))
    );
    assert_eq!(doing(&json!({"type": "turn_end"}), Some(&command)), None);
    assert_eq!(doing(&json!({"type": "idle"}), Some(&command)), None);
    assert_eq!(doing(&json!({"type": "interrupt"}), Some(&command)), None);
    // An event that says nothing new keeps the previous state.
    let writing = json!({"kind": "writing"});
    assert_eq!(doing(&json!({"type": "unknown"}), Some(&writing)), Some(writing));
}

#[test]
fn manual_retry_stays_resuming_until_the_first_response_event() {
    let root = scratch("retry");
    let (work, session_dir) = session_fixture(&root);
    let controller = controller_for(&root, &session_dir, &work);
    assert_eq!(controller.state()["resuming"], false);
    let start = controller.seq();

    controller.observe("turn_resume", &json!({}));
    controller.observe("model_call", &json!({"turn": 2}));
    assert_eq!(controller.doing(), Some(json!({"kind": "retrying"})));
    assert_eq!(controller.state()["resuming"], true);

    // A stream event with no displayable payload still ends the visible retry once.
    controller.observe("stream", &json!({"event": "response.created", "data": {}}));
    assert_eq!(controller.doing(), Some(json!({"kind": "thinking"})));
    assert_eq!(controller.state()["resuming"], false);

    controller.observe(
        "stream",
        &json!({"event": "response.output_text.delta", "data": {"delta": "Hi"}}),
    );
    assert_eq!(controller.doing(), Some(json!({"kind": "writing"})));
    assert_eq!(controller.state()["resuming"], false);

    let mut subscription = controller.session().subscribe(Some(start));
    let events = subscription.take_missed();
    let types: Vec<&str> = events.iter().filter_map(|event| event["type"].as_str()).collect();
    assert_eq!(types, vec!["turn_resume", "model_call", "retry_end", "text"]);
    assert_eq!(types.iter().filter(|kind| **kind == "retry_end").count(), 1);

    // Automatic retries clear their state on the next progress event as well.
    controller.observe("retry", &json!({"attempt": 1, "reason": "stream cut"}));
    assert_eq!(controller.state()["retry"]["attempt"], 1);
    assert_eq!(controller.state()["resuming"], true);
    controller.observe(
        "stream",
        &json!({"event": "response.output_text.delta", "data": {"delta": "Hi"}}),
    );
    assert_eq!(controller.state()["retry"], Value::Null);
    assert_eq!(controller.state()["resuming"], false);
    let _ = fs::remove_dir_all(&root);
}

// ---- stopped follow-ups are kept for a tab that reloads --------------------------------------------------------------

#[test]
fn interrupted_turn_end_give_back_is_kept_for_a_later_page_load() {
    let root = scratch("giveback");
    let (work, session_dir) = session_fixture(&root);
    let controller = controller_for(&root, &session_dir, &work);
    let returned_images = vec![json!({"name": "image", "data": "aGk=", "url": null})];
    let seq = controller.emit(json!({
        "type": "turn_end",
        "status": "interrupted",
        "summary": "",
        "not_sent": [],
        "give_back": ["look"],
        "returned_images": returned_images.clone(),
        "kept": false,
    }));
    assert!(seq > 0);

    let mut subscription = controller.session().subscribe(Some(seq - 1));
    let events = subscription.take_missed();
    let end = events
        .iter()
        .find(|event| event["type"] == "turn_end")
        .expect("turn_end event");
    let return_id = end["return_id"].as_str().expect("return id on the turn end");
    assert_eq!(end["seq"], seq);

    let page = controller.opening_history(false).expect("history page");
    assert_eq!(
        page["returned"],
        json!([{
            "type": "returned",
            "texts": ["look"],
            "images": returned_images,
            "return_id": return_id,
            "seq": seq,
        }])
    );

    // A turn that ended in any other way, or returned nothing, gets no return id and adds no pending return.
    let error_seq = controller.emit(json!({
        "type": "turn_end",
        "status": "error",
        "summary": "boom",
        "give_back": ["look"],
    }));
    let empty_seq = controller.emit(json!({
        "type": "turn_end",
        "status": "interrupted",
        "summary": "",
        "give_back": [],
        "returned_images": [],
    }));
    let mut later = controller.session().subscribe(Some(error_seq - 1));
    let events = later.take_missed();
    assert!(events.iter().all(|event| event.get("return_id").is_none()));
    let page = controller.opening_history(false).expect("history page");
    assert_eq!(
        page["returned"].as_array().map(Vec::len),
        Some(1),
        "{}",
        page["returned"]
    );
    assert!(empty_seq > error_seq);
    let _ = fs::remove_dir_all(&root);
}

// ---- settings and the removed custom_context -----------------------------------------------------------------------

#[test]
fn prepared_message_does_not_prepend_custom_context() {
    let root = scratch("context");
    let (work, session_dir) = session_fixture(&root);
    fs::write(
        root.join("config.json"),
        json!({"custom_context": "Be concise."}).to_string(),
    )
    .unwrap();
    let controller = controller_for(&root, &session_dir, &work);
    controller.fresh.store(false, Ordering::SeqCst);
    let agent = {
        let mut runtime = controller.lock_runtime();
        runtime.agent.take().expect("agent")
    };
    assert_eq!(controller.prepared_message(&agent, "hello".to_string()), "hello");
    *controller.mcp_refresh.lock().unwrap() = Some("NOTE".to_string());
    assert_eq!(
        controller.prepared_message(&agent, "hello".to_string()),
        "NOTE\n\nhello"
    );
    controller.fresh.store(true, Ordering::SeqCst);
    let first = controller.prepared_message(&agent, "hello".to_string());
    assert!(first.starts_with("<context>"), "{first}");
    assert!(!first.contains("custom_context"), "{first}");
    assert!(!first.contains("Be concise."), "{first}");
    controller.lock_runtime().agent = Some(agent);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn local_path_expands_only_the_current_users_home() {
    assert!(local_path("~other/notes.md").is_err());
    assert_eq!(
        local_path("relative/notes.md").unwrap(),
        PathBuf::from("relative/notes.md")
    );
    assert!(local_path("~").unwrap().is_absolute());
}

// ---- picker-selected new sessions ----------------------------------------------------------------------------------

#[test]
fn connections_materialize_syncs_and_activates_profiles() {
    let settings = json!({
        "provider": "anthropic",
        "auth": "api_key",
        "api_key_env": "TEAM_KEY",
        "model": "old",
        "context_window": 64000
    });
    let mut data = materialize(settings.as_object().unwrap()).unwrap();
    assert_eq!(data["active_connection"], "current");
    assert_eq!(data["connections"]["current"]["config"]["model"], "old");
    assert_eq!(data["connections"]["current"]["config"]["api_key_env"], "TEAM_KEY");

    data.insert("model".to_string(), json!("new"));
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        profiles.insert(
            "b".to_string(),
            json!({
                "name": "Desk B",
                "config": {
                    "provider": "openai-chat",
                    "api_base": "https://b.example/v1",
                    "model": "m",
                    "auth": "none"
                }
            }),
        );
    }
    activate(&mut data, "b").unwrap();
    assert_eq!(data["active_connection"], "b");
    assert_eq!(data["provider"], "openai-chat");
    assert_eq!(data["model"], "m");
    assert!(data.get("api_key_env").is_none());
    assert_eq!(
        data["connections"]["current"]["config"]["model"], "new",
        "the outgoing active profile is brought in step before switching"
    );
    match activate(&mut data, "missing").unwrap_err() {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(payload["error"], "Connection not found.");
        }
        other => panic!("unexpected {other:?}"),
    }
}

fn picker_settings(cwd: &Path) -> Value {
    json!({
        "connections": {
            "a": {
                "name": "Desk A",
                "config": {
                    "provider": "openai-responses",
                    "api_base": "https://a.example/v1",
                    "model": "shared",
                    "auth": "none"
                }
            },
            "b": {
                "name": "Desk B",
                "config": {
                    "provider": "openai-chat",
                    "api_base": "https://b.example/v1",
                    "model": "other",
                    "auth": "none"
                }
            }
        },
        "active_connection": "a",
        "provider": "openai-responses",
        "api_base": "https://a.example/v1",
        "model": "shared",
        "auth": "none",
        "projects": { (project_key(cwd)): "trusted" }
    })
}

fn expected_scope(root: &Path, selected: &Map<String, Value>) -> Value {
    let cache = freehand_session::models::models_cache_under(&root.join("home"));
    let cwd = root.join("work");
    let config = freehand_session::config::new_config_with(&cwd, true, None, selected, &cache);
    models_scope(&config)
}

fn selected_settings(base: &Value, cid: &str, model: Option<&str>) -> Map<String, Value> {
    let mut selected = base.as_object().unwrap().clone();
    for key in super::connections::CONNECTION_SETTINGS {
        selected.remove(key);
    }
    let profile = base["connections"][cid]["config"].as_object().unwrap().clone();
    for (key, value) in profile {
        selected.insert(key, value);
    }
    selected.insert("active_connection".to_string(), json!(cid));
    if let Some(model) = model {
        selected.insert("model".to_string(), json!(model));
    }
    selected
}

#[test]
fn create_with_picker_uses_the_displayed_connection_and_model_without_saving_it() {
    let root = scratch("picker");
    let hub = test_hub(&root);
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let settings = picker_settings(&work);
    fs::write(hub.settings_path.as_ref().unwrap(), settings.to_string()).unwrap();
    let chosen = selected_settings(&settings, "b", Some("custom-model"));
    let scope = expected_scope(&root, &chosen);
    let picker = json!({"connection": "b", "model": "custom-model", "models_scope": scope});
    let controller = hub
        .create_with_picker(Some(work.clone()), None, Some(&picker))
        .expect("created session");
    let config = read_json(&freehand_session::paths::config_json(controller.dir())).unwrap();
    assert_eq!(config["provider"], "openai-chat");
    assert_eq!(config["api_base"], "https://b.example/v1");
    assert_eq!(config["model"], "custom-model");
    assert_eq!(config["connection_id"], "b");
    assert_eq!(config["workdir"], work.to_string_lossy().as_ref());
    assert_eq!(config["project_instructions"], true);
    // The saved settings are untouched: resolving the picker happens in memory only.
    assert_eq!(
        read_json(hub.settings_path.as_ref().unwrap()).unwrap(),
        settings,
        "picker resolution must not rewrite settings"
    );

    // Scope mismatch is refused before any session directory is created.
    let before = fs::read_dir(hub.sessions_root()).unwrap().count();
    let stale = json!({"connection": "b", "model": "custom-model", "models_scope": "stale"});
    let refused = hub
        .create_with_picker(Some(work.clone()), None, Some(&stale))
        .unwrap_err();
    match refused {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(
                payload["error"],
                "The connection changed. Check the model picker and try again."
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(fs::read_dir(hub.sessions_root()).unwrap().count(), before);

    let invalid = hub
        .create_with_picker(Some(work.clone()), None, Some(&json!({"connection": 4})))
        .unwrap_err();
    match invalid {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(payload["error"], "Invalid connection selection.");
        }
        other => panic!("unexpected {other:?}"),
    }
    let missing = hub
        .create_with_picker(Some(work.clone()), None, Some(&json!({"connection": "missing"})))
        .unwrap_err();
    match missing {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(payload["error"], "Connection not found.");
        }
        other => panic!("unexpected {other:?}"),
    }
    let empty_model = hub
        .create_with_picker(
            Some(work.clone()),
            None,
            Some(&json!({"connection": "a", "model": "   "})),
        )
        .unwrap_err();
    match empty_model {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(payload["error"], "Choose a model.");
        }
        other => panic!("unexpected {other:?}"),
    }

    // With no picker the ordinary path still builds the config from the settings already in memory.
    let plain = hub.create(Some(work.clone()), None).expect("plain session");
    let default = read_json(&freehand_session::paths::config_json(plain.dir())).unwrap();
    assert_eq!(default["provider"], "openai-responses");
    assert_eq!(default["model"], "shared");
    assert_eq!(default["connection_id"], "a");
    assert_eq!(default["workdir"], work.to_string_lossy().as_ref());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn create_with_picker_overrides_the_model_on_the_current_connection() {
    let root = scratch("picker-model");
    let hub = test_hub(&root);
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let settings = picker_settings(&work);
    fs::write(hub.settings_path.as_ref().unwrap(), settings.to_string()).unwrap();
    let chosen = selected_settings(&settings, "a", Some("new-model"));
    let scope = expected_scope(&root, &chosen);
    let picker = json!({"connection": "a", "model": "new-model", "models_scope": scope});
    let controller = hub
        .create_with_picker(Some(work.clone()), None, Some(&picker))
        .expect("created session");
    let config = read_json(&freehand_session::paths::config_json(controller.dir())).unwrap();
    assert_eq!(config["provider"], "openai-responses");
    assert_eq!(config["model"], "new-model");
    assert_eq!(config["connection_id"], "a");
    assert_eq!(config["api_base"], "https://a.example/v1");
    let _ = fs::remove_dir_all(&root);
}
