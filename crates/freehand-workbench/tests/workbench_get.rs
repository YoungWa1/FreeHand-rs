//! The seventeen GET actions and the twenty-two Git sub-operations, driven through a fake host and real temporary
//! directories. The Git cases use a real repository: the contract is the command, not a mock of it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};

use freehand_workbench::workbench::get::{self, GET_ACTIONS};
use freehand_workbench::workbench::gitops;
use freehand_workbench::workbench::{ActionError, GetHost, Live, Params, SessionCtx, TerminalRef};

mod common;

use common::{failure, run_git, Scratch};

// ---------------------------------------------------------------------------------------------------------------
// The fake host: only what the GET actions ask for, and what each case needs to answer.

#[derive(Default)]
struct FakeHost {
    home: PathBuf,
    cwd: PathBuf,
    started: f64,
    build: String,
    busy: bool,
    contexts: HashMap<String, SessionCtx>,
    controllers: Vec<SessionCtx>,
    listed: Vec<Value>,
    rows: HashMap<String, Value>,
    terminals: Vec<TerminalRef>,
    terminal_data: HashMap<String, Value>,
    projects: Vec<PathBuf>,
    credentials: Vec<Value>,
    events: Mutex<Vec<String>>,
}

impl FakeHost {
    fn new(home: PathBuf) -> Self {
        Self {
            home,
            started: 1_700_000_000.5,
            ..Self::default()
        }
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
}

impl GetHost for FakeHost {
    fn home(&self) -> PathBuf {
        self.home.clone()
    }

    fn started(&self) -> f64 {
        self.started
    }

    fn build(&self) -> String {
        self.build.clone()
    }

    fn busy(&self) -> bool {
        self.busy
    }

    fn cwd(&self) -> PathBuf {
        self.cwd.clone()
    }

    fn context(&self, sid: &str) -> Option<SessionCtx> {
        self.contexts.get(sid).cloned()
    }

    fn controllers(&self) -> Vec<SessionCtx> {
        self.controllers.clone()
    }

    fn idle(&self, cwd: &Path) -> Result<(), freehand_workbench::workbench::ActionError> {
        self.events.lock().unwrap().push(format!("idle:{}", cwd.display()));
        Ok(())
    }

    fn projects(&self) -> Vec<PathBuf> {
        self.projects.clone()
    }

    fn list_project(&self, path: &str) {
        self.events.lock().unwrap().push(format!("list:{path}"));
    }

    fn listed_sessions(&self) -> Vec<Value> {
        self.listed.clone()
    }

    fn row(&self, record: &Value) -> Value {
        record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| self.rows.get(id))
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    fn credentials(&self) -> Vec<Value> {
        self.credentials.clone()
    }

    fn terminals(&self) -> Vec<TerminalRef> {
        self.terminals.clone()
    }

    fn terminal_read(&self, id: &str, after: i64) -> Value {
        self.events.lock().unwrap().push(format!("read:{id}:{after}"));
        self.terminal_data.get(id).cloned().unwrap_or(Value::Null)
    }
}

fn query(pairs: &[(&str, &str)]) -> Params {
    Params {
        query: pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        body: Value::Null,
    }
}

fn call(host: &FakeHost, action: &str, pairs: &[(&str, &str)]) -> Result<Value, ActionError> {
    get::handle(host, action, &query(pairs))
}

// ---------------------------------------------------------------------------------------------------------------
// The table and the routing rules.

#[test]
fn the_table_has_nineteen_actions_in_source_order() {
    assert_eq!(GET_ACTIONS.len(), 19);
    let names: Vec<&str> = GET_ACTIONS.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        vec![
            "connections",
            "state",
            "health",
            "trash",
            "workspaces",
            "usage",
            "tasks",
            "limits",
            "model-metadata",
            "advanced",
            "skills",
            "git-summary",
            "scripts",
            "files",
            "git",
            "git-commit",
            "git-diff",
            "terminals",
            "csv",
        ]
    );
}

#[test]
fn an_unknown_action_is_a_404_with_the_workbench_envelope() {
    let scratch = Scratch::new("unknown");
    let host = FakeHost::new(scratch.path("home"));
    let error = failure(call(&host, "nope", &[]));
    assert_eq!(error.status, 404);
    assert_eq!(error.message, "Not found.");
    assert_eq!(error.code, "workbench");
}

#[test]
fn the_six_context_actions_refuse_without_a_session() {
    let scratch = Scratch::new("nosession");
    let host = FakeHost::new(scratch.path("home"));
    for action in ["files", "git", "git-commit", "git-diff", "terminals", "csv"] {
        let error = failure(call(&host, action, &[]));
        assert_eq!(error.status, 409, "{action}");
        assert_eq!(error.message, "Open or create a conversation first.", "{action}");
    }
}

#[test]
fn an_unknown_session_is_an_api_404() {
    let scratch = Scratch::new("nosuchsid");
    let host = FakeHost::new(scratch.path("home"));
    let error = failure(call(&host, "git", &[("session", "missing")]));
    assert_eq!(error.status, 404);
    assert_eq!(error.message, "No such session.");
    assert_eq!(error.code, "error");
}

#[test]
fn git_summary_and_scripts_need_a_sidebar_project_without_a_session() {
    let scratch = Scratch::new("nofolder");
    let host = FakeHost::new(scratch.path("home"));
    for action in ["git-summary", "scripts"] {
        let error = failure(call(&host, action, &[]));
        assert_eq!(error.status, 409, "{action}");
        assert_eq!(error.message, "Choose a project first.", "{action}");
    }
    let error = failure(call(&host, "git-summary", &[("folder", "/definitely/not/listed")]));
    assert_eq!(error.status, 404);
    assert_eq!(error.message, "That folder is not a project of the sidebar.");
}

// ---------------------------------------------------------------------------------------------------------------
// G1 connections, G2 state, G3 health.

#[test]
fn connections_materializes_the_active_profile_and_presets() {
    let scratch = Scratch::new("connections");
    let home = scratch.dir("home");
    fs::write(
        home.join("config.json"),
        r#"{"provider":"openai-responses","model":"gpt-6.1-sol"}"#,
    )
    .unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "connections", &[]).expect("overview");
    assert_eq!(value["active"], "current");
    assert_eq!(value["items"].as_array().unwrap().len(), 1);
    assert_eq!(value["items"][0]["name"], "OpenAI");
    assert_eq!(value["items"][0]["default_model"], "gpt-6.1-sol");
    // Five built-in rows (`custom`, `copilot`, `chatgpt`, `ollama`, `lmstudio`) then all 24 `session.SERVICES` rows of
    // 0.1.6, the hosted services included.
    assert_eq!(value["presets"].as_array().unwrap().len(), 29);
    assert_eq!(value["presets"][0]["id"], "custom");
    assert_eq!(value["presets"][1]["id"], "copilot");
    assert_eq!(value["presets"][5]["id"], "openai");
}

#[test]
fn connections_show_a_valid_icon_and_ignore_an_invalid_saved_one() {
    let scratch = Scratch::new("connectionsicon");
    let home = scratch.dir("home");
    fs::write(
        home.join("config.json"),
        json!({
            "active_connection": "c1",
            "connections": {
                "c1": {
                    "name": "Work",
                    "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v1", "model": "m"},
                    "icon": {"text": "LP", "color": "#7744ee"}
                },
                "c2": {
                    "name": "Other",
                    "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v2", "model": "m"},
                    "icon": {"text": "too long", "color": "#123456"}
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "connections", &[]).expect("overview");
    let items = value["items"].as_array().expect("items");
    let first = items.iter().find(|item| item["id"] == "c1").expect("c1");
    let second = items.iter().find(|item| item["id"] == "c2").expect("c2");
    assert_eq!(first["icon"], json!({"text": "LP", "color": "#7744ee"}));
    assert_eq!(second["icon"], Value::Null, "an invalid saved icon reads as null");
}

/// `connections.service_preset`: the six 0.1.3 hosted services come with the places their
/// addresses leave open, the template in `address`, Azure's `deployment` flag and Vertex's sign-in notice. Upstream's
/// own tests assert the same shapes (`test_bedrock.test_a_bedrock_connection_is_named_for_its_service_in_any_region_and_only_on_amazons_host`, `test_azure.test_an_azure_connection_is_named_for_its_service_and_openais_own_address_is_still_openai`).
#[test]
fn connections_offers_the_hosted_services_with_their_places_and_flags() {
    let scratch = Scratch::new("connectionshosted");
    let home = scratch.dir("home");
    fs::write(home.join("config.json"), "{}").unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "connections", &[]).expect("overview");
    let presets = value["presets"].as_array().expect("presets");
    let find = |id: &str| presets.iter().find(|preset| preset["id"] == id).cloned().expect(id);

    // Bedrock fills its region from the AWS tools' setting when one is set, else the preset's own `us-east-1`.
    let bedrock = find("bedrock");
    assert_eq!(bedrock["name"], "Amazon Bedrock");
    assert_eq!(
        bedrock["address"],
        "https://bedrock-runtime.{region}.amazonaws.com/anthropic"
    );
    assert_eq!(bedrock["places"]["region"]["pattern"], r"[a-z]{2}(?:-[a-z]+)+-\d{1,2}");
    assert_eq!(bedrock["places"]["region"]["what"], "a region name like us-east-1");
    assert_eq!(bedrock["config"]["auth"], "api_key");
    assert_eq!(bedrock["config"]["api_key_env"], "AWS_BEARER_TOKEN_BEDROCK");
    assert!(
        !bedrock["config"]["api_base"].as_str().unwrap().contains('{'),
        "the region is filled in: {bedrock}"
    );
    assert_eq!(bedrock["config"]["model"], "global.anthropic.claude-opus-5-5");

    // Azure names a resource only the person knows: the template stays, and the page is told to ask for it.
    let azure = find("azure");
    assert_eq!(azure["places"]["resource"]["value"], "");
    assert_eq!(azure["deployment"], true);
    assert_eq!(azure["address"], "https://{resource}.openai.azure.com/openai/v1");
    assert_eq!(azure["config"]["api_base"], azure["address"]);
    assert_eq!(azure["config"]["model"], "gpt-6.1-sol");

    // Vertex is signed by the Google Cloud sign-in, so it comes with that notice and that auth mode.
    let vertex = find("vertex");
    assert_eq!(vertex["config"]["auth"], "google");
    assert!(vertex.get("signin").is_some(), "a sign-in notice: {vertex}");
    assert_eq!(
        vertex["places"]["project"]["what"],
        "a Google Cloud project ID like my-project"
    );

    // A plain service keeps the old shape: no places, no address, no deployment flag.
    let deepseek = find("deepseek");
    assert!(deepseek.get("places").is_none());
    assert!(deepseek.get("address").is_none());
    assert!(deepseek.get("deployment").is_none());
}

#[test]
fn connections_refuses_a_config_that_is_not_json() {
    let scratch = Scratch::new("connectionsbad");
    let home = scratch.dir("home");
    fs::write(home.join("config.json"), "{ nope").unwrap();
    let host = FakeHost::new(home);
    let error = failure(call(&host, "connections", &[]));
    assert_eq!(error.status, 409);
    assert_eq!(error.code, "refused");
    assert!(error.message.contains("is not valid JSON"), "{}", error.message);
}

#[test]
fn state_reads_the_ui_table_through_sqlite() {
    let scratch = Scratch::new("state");
    let home = scratch.dir("home");
    let db = rusqlite::Connection::open(home.join("workbench.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE ui (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO ui VALUES ('theme', 'dark'), ('sidebar', 'wide');",
    )
    .unwrap();
    drop(db);
    let host = FakeHost::new(home);
    let value = call(&host, "state", &[]).expect("state");
    assert_eq!(value["theme"], "dark");
    assert_eq!(value["sidebar"], "wide");
}

#[test]
fn health_reports_the_runtime_and_a_usable_config() {
    let scratch = Scratch::new("health");
    let home = scratch.dir("home");
    fs::write(home.join("config.json"), "{}").unwrap();
    let mut host = FakeHost::new(home.clone());
    host.build = "build-7".into();
    host.busy = true;
    host.terminals = vec![TerminalRef {
        id: "t1".into(),
        owner: "s".into(),
    }];
    let value = call(&host, "health", &[]).expect("health");
    assert_eq!(value["version"], freehand_core::APP_VERSION);
    assert_eq!(value["pid"], std::process::id());
    assert_eq!(value["started"], 1_700_000_000.5);
    assert_eq!(value["busy"], true);
    assert_eq!(value["build"], "build-7");
    assert_eq!(value["home"], home.to_string_lossy().as_ref());
    assert_eq!(value["terminals"], 1);
    assert_eq!(value["config_ok"], true);
    assert_eq!(value["config_error"], Value::Null);
    assert!(value["ui_bytes"].as_u64().is_some());
    assert!(value["disk_free"].as_u64().is_some());
    assert!(value["git"].is_boolean());
}

#[test]
fn health_reports_a_broken_config_as_text() {
    let scratch = Scratch::new("healthbad");
    let home = scratch.dir("home");
    fs::write(home.join("config.json"), "[]").unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "health", &[]).expect("health");
    assert_eq!(value["config_ok"], false);
    assert!(value["config_error"]
        .as_str()
        .unwrap()
        .contains("must hold a JSON object"));
}

// ---------------------------------------------------------------------------------------------------------------
// G4 trash, G5 workspaces, G6/G7 usage and tasks.

#[test]
fn trash_lists_the_deleted_sessions() {
    let scratch = Scratch::new("trash");
    let home = scratch.dir("home");
    let session = home.join("trash").join("old1");
    fs::create_dir_all(&session).unwrap();
    fs::write(session.join("session.json"), r#"{"title":"Old work","cwd":"/tmp/old"}"#).unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "trash", &[]).expect("trash");
    let items = value["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "old1");
    assert_eq!(items[0]["title"], "Old work");
    assert_eq!(items[0]["cwd"], "/tmp/old");
}

#[test]
fn workspaces_reports_inventory_and_owning_sessions() {
    let scratch = Scratch::new("workspaces");
    let home = scratch.dir("home");
    let workspace = home.join("workspaces").join("ws1");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("a.txt"), "hello").unwrap();
    let session = home.join("sessions").join("s1");
    fs::create_dir_all(&session).unwrap();
    fs::write(
        session.join("session.json"),
        format!(
            r#"{{"title":"In workspace","cwd":{}}}"#,
            serde_json::to_string(&workspace.to_string_lossy()).unwrap()
        ),
    )
    .unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "workspaces", &[]).expect("workspaces");
    let items = value["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "ws1");
    assert_eq!(items[0]["bytes"], 5);
    assert_eq!(items[0]["files"], 1);
    assert_eq!(items[0]["partial"], false);
    assert_eq!(items[0]["owners"][0]["id"], "s1");
    assert!(value["free"].as_u64().is_some());
}

#[test]
fn usage_and_tasks_share_the_activity_fields_and_differ_in_usage_columns() {
    let scratch = Scratch::new("usage");
    let home = scratch.dir("home");
    let session = scratch.dir("session");
    fs::create_dir_all(session.join(".state")).unwrap();
    fs::write(session.join("config.json"), r#"{"model":"gpt-6.1-sol"}"#).unwrap();
    fs::write(
        session.join(".state").join("workbench.json"),
        r#"{"outcome":"done","summary":"all good"}"#,
    )
    .unwrap();
    let db = rusqlite::Connection::open(home.join("workbench.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE ui (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO ui VALUES ('freehand.seen', '{\"s1\": 123}');",
    )
    .unwrap();
    drop(db);
    let mut host = FakeHost::new(home);
    host.listed = vec![json!({
        "id": "s1",
        "path": session.to_string_lossy(),
        "title": "T",
        "updated": 1.0,
        "asked": 0.0,
        "interactive": true,
        "meta": {"status": "running", "cost_usd": 0.5, "model_calls": 3, "bash_calls": 2},
    })];
    host.rows
        .insert("s1".into(), json!({"id": "s1", "busy": true, "pinned": false}));
    host.controllers = vec![SessionCtx {
        id: "s1".into(),
        dir: session.clone(),
        cwd: session.clone(),
        project: None,
        live: Some(Live {
            busy: true,
            doing: Some(json!({"kind": "writing", "label": "Writing a reply"})),
            asked_at: Some(2.0),
            elsewhere_since: None,
            meta: Some(json!({"model_calls": 3, "bash_calls": 2})),
        }),
    }];
    let usage = call(&host, "usage", &[]).expect("usage");
    let tasks = call(&host, "tasks", &[]).expect("tasks");
    let row = &usage["items"][0];
    assert_eq!(row["busy"], true);
    assert_eq!(row["status"], "done");
    assert_eq!(row["summary"], "all good");
    assert_eq!(row["seen"], 123);
    assert_eq!(row["cost"], 0.5);
    assert_eq!(row["cost_known"], true);
    assert_eq!(row["model"], "gpt-6.1-sol");
    assert_eq!(row["service"], "OpenAI API");
    assert_eq!(row["plan"], false);
    assert_eq!(row["since"], 2.0);
    assert_eq!(row["doing"], json!({"kind": "writing", "label": "Writing a reply"}));
    assert_eq!(row["steps"], 3);
    assert_eq!(row["commands"], 2);
    assert!(usage["note"].as_str().unwrap().starts_with("Local session estimates"));
    let task = &tasks["items"][0];
    for key in [
        "id", "busy", "status", "summary", "seen", "model", "since", "doing", "steps", "commands",
    ] {
        assert_eq!(task[key], row[key], "Activity keeps {key}");
    }
    for key in ["cost", "cost_known", "service", "plan", "input", "output"] {
        assert!(task.get(key).is_none(), "Activity has no usage column {key}: {task}");
    }
    assert!(
        tasks.get("note").is_none(),
        "only usage carries the estimate note: {tasks}"
    );
}

#[test]
fn tasks_skips_headless_histories_but_usage_still_counts_them() {
    let scratch = Scratch::new("tasks-headless");
    let home = scratch.dir("home");
    let batch = scratch.dir("batch");
    let chat = scratch.dir("chat");
    for dir in [&batch, &chat] {
        fs::create_dir_all(dir.join(".state")).unwrap();
        fs::write(
            dir.join(".state").join("meta.json"),
            r#"{"turn": 1, "status": "running", "model_calls": 7}"#,
        )
        .unwrap();
    }
    fs::write(batch.join("transcript.json"), r#"[{"role":"user","content":"first"}]"#).unwrap();
    let listed = vec![
        json!({
            "id": "batch",
            "path": batch.to_string_lossy(),
            "updated": 2.0,
            "interactive": false,
            "meta": {"status": "running", "model_calls": 7},
        }),
        json!({
            "id": "chat",
            "path": chat.to_string_lossy(),
            "updated": 1.0,
            "interactive": true,
            "meta": {"status": "running", "model_calls": 7},
        }),
    ];
    let mut host = FakeHost::new(home);
    host.listed = listed.clone();
    host.rows.insert("chat".into(), json!({"id": "chat", "busy": false}));
    host.rows.insert("batch".into(), json!({"id": "batch", "busy": true}));
    let tasks = call(&host, "tasks", &[]).expect("tasks");
    let rows = tasks["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], "chat");
    assert_eq!(rows[0]["status"], "interrupted");
    // `meta` is absent: Activity takes the counters from the sidebar's `progress` object instead.
    let mut progress_host = FakeHost::new(session_home(&scratch));
    progress_host.listed = vec![json!({
        "id": "chat",
        "path": chat.to_string_lossy(),
        "updated": 1.0,
        "interactive": true,
        "progress": {"status": "running", "model_calls": 7},
    })];
    progress_host
        .rows
        .insert("chat".into(), json!({"id": "chat", "busy": true}));
    let row = &call(&progress_host, "tasks", &[]).expect("tasks")["items"][0];
    assert_eq!(row["busy"], true);
    assert_eq!(row["steps"], 7);
    let usage = call(&host, "usage", &[]).expect("usage");
    let ids: std::collections::BTreeSet<String> = usage["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["batch", "chat"].into_iter().map(String::from).collect());
}

fn session_home(scratch: &Scratch) -> PathBuf {
    scratch.dir("progress-home")
}

#[test]
fn tasks_refreshes_changed_files_and_reports_the_card_fields() {
    let scratch = Scratch::new("tasks-refresh");
    let home = scratch.dir("home");
    let chat = scratch.dir("chat");
    let state = chat.join(".state");
    fs::create_dir_all(&state).unwrap();
    fs::write(chat.join("config.json"), r#"{"model":"first"}"#).unwrap();
    fs::write(state.join("workbench.json"), r#"{"outcome":"replied"}"#).unwrap();
    fs::write(state.join("meta.json"), r#"{"turn":1,"status":"done"}"#).unwrap();
    let mut host = FakeHost::new(home);
    host.listed = vec![json!({
        "id": "chat",
        "path": chat.to_string_lossy(),
        "updated": 1.0,
        "interactive": true,
        "meta": {"status": "done"},
    })];
    host.rows.insert("chat".into(), json!({"id": "chat", "busy": false}));
    let row = &call(&host, "tasks", &[]).expect("tasks")["items"][0];
    assert_eq!(
        (row["status"].as_str(), row["model"].as_str()),
        (Some("replied"), Some("first"))
    );
    fs::write(
        state.join("workbench.json"),
        r#"{"outcome":"error","summary":"failed build"}"#,
    )
    .unwrap();
    fs::write(chat.join("config.json"), r#"{"model":"changed-longer"}"#).unwrap();
    let row = &call(&host, "tasks", &[]).expect("tasks")["items"][0];
    assert_eq!(row["status"], "error");
    assert_eq!(row["summary"], "failed build");
    assert_eq!(row["model"], "changed-longer");
    host.listed[0]["meta"] = json!({"status": "running"});
    let row = &call(&host, "tasks", &[]).expect("tasks")["items"][0];
    assert_eq!(row["status"], "interrupted");
    // A deleted conversation drops out of a complete Activity scan.
    host.listed.clear();
    assert_eq!(call(&host, "tasks", &[]).expect("tasks")["items"], json!([]));
}

/// `ui.service_text`, the hidden dependency of the plan ring: every branch the page can show.
#[test]
fn usage_names_the_plan_service_the_way_the_limits_ring_expects() {
    let scratch = Scratch::new("service");
    let home = scratch.dir("home");
    let session = scratch.dir("session");
    std::fs::create_dir_all(session.join(".state")).unwrap();
    let mut host = FakeHost::new(home);
    host.listed = vec![json!({
        "id": "s1",
        "path": session.to_string_lossy(),
        "updated": 1.0,
        "meta": {"auth": "chatgpt"},
    })];
    host.rows.insert("s1".into(), json!({"id": "s1", "busy": false}));
    fs::write(
        session.join("config.json"),
        r#"{"provider":"openai-responses","auth":"auto"}"#,
    )
    .unwrap();
    let value = call(&host, "usage", &[]).expect("usage");
    let row = &value["items"][0];
    // `meta.auth == "chatgpt"` is the credential the last call was signed with: the plan sign-in.
    assert_eq!(row["service"], "ChatGPT plan");
    assert_eq!(row["plan"], true, "ChatGPT plan is one of ui.PLAN_SERVICES");
}

#[test]
fn usage_reads_the_service_from_the_sessions_config() {
    let scratch = Scratch::new("service-config");
    let home = scratch.dir("home");
    let session = scratch.dir("session");
    std::fs::create_dir_all(session.join(".state")).unwrap();
    let mut host = FakeHost::new(home);
    host.listed = vec![json!({
        "id": "s1",
        "path": session.to_string_lossy(),
        "updated": 1.0,
        "meta": {},
    })];
    host.rows.insert("s1".into(), json!({"id": "s1", "busy": false}));
    let cases = [
        (r#"{"provider":"openai-responses"}"#, "OpenAI API", false),
        (r#"{"provider":"anthropic"}"#, "Anthropic API", false),
        (
            r#"{"provider":"openai-chat","api_base":"https://openrouter.ai/api/v1"}"#,
            "OpenRouter API",
            false,
        ),
        (
            r#"{"provider":"openai-responses","api_base":"https://gw.example/v1"}"#,
            "gw.example",
            false,
        ),
        (r#"{"provider":"copilot"}"#, "GitHub Copilot", true),
    ];
    for (config, service, plan) in cases {
        fs::write(session.join("config.json"), config).unwrap();
        let value = call(&host, "usage", &[]).expect("usage");
        assert_eq!(value["items"][0]["service"], service, "{config}");
        assert_eq!(value["items"][0]["plan"], plan, "{config}");
    }
}

#[test]
fn tasks_reads_the_model_from_the_sessions_config() {
    let scratch = Scratch::new("tasks-service");
    let home = scratch.dir("home");
    let session = scratch.dir("session");
    std::fs::create_dir_all(session.join(".state")).unwrap();
    fs::write(session.join("config.json"), r#"{"provider":"copilot","model":"auto"}"#).unwrap();
    let mut host = FakeHost::new(home);
    host.listed = vec![json!({
        "id": "s1",
        "path": session.to_string_lossy(),
        "updated": 1.0,
        "interactive": true,
        "meta": {},
    })];
    host.rows.insert("s1".into(), json!({"id": "s1", "busy": false}));
    let value = call(&host, "tasks", &[]).expect("tasks");
    assert_eq!(value["items"][0]["model"], "auto");
    assert!(value["items"][0].get("service").is_none());
}

#[test]
fn usage_marks_a_running_session_that_is_not_busy_as_interrupted() {
    let scratch = Scratch::new("interrupted");
    let home = scratch.dir("home");
    let session = scratch.dir("session");
    std::fs::create_dir_all(session.join(".state")).unwrap();
    let mut host = FakeHost::new(home);
    host.listed = vec![json!({
        "id": "s1",
        "path": session.to_string_lossy(),
        "updated": 1.0,
        "meta": {"status": "running"},
    })];
    host.rows.insert("s1".into(), json!({"id": "s1", "busy": false}));
    let value = call(&host, "usage", &[]).expect("usage");
    assert_eq!(value["items"][0]["status"], "interrupted");
    assert_eq!(value["items"][0]["busy"], false);
}

// ---------------------------------------------------------------------------------------------------------------
// G8 advanced, G9 skills, G11 scripts.

#[test]
fn advanced_returns_only_the_allowlisted_settings() {
    let scratch = Scratch::new("advanced");
    let home = scratch.dir("home");
    fs::write(
        home.join("config.json"),
        r#"{"provider":"openai-chat","model":"x","gateway":{"api_base":"https://a"},"secret":"no"}"#,
    )
    .unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "advanced", &[]).expect("advanced");
    assert_eq!(value["values"]["provider"], "openai-chat");
    assert_eq!(value["values"]["model"], "x");
    assert!(value["values"].get("secret").is_none());
    assert_eq!(value["defaults"]["reasoning_effort"], "high");
    assert_eq!(value["defaults"]["models"]["openai-responses"], "gpt-6.1-sol");
    assert_eq!(value["defaults"]["models"]["openai-chat"], Value::Null);
    assert_eq!(
        value["defaults"]["models"]["copilot"], "auto",
        "session.DEFAULT_MODELS 0.1.3"
    );
    assert_eq!(
        value["providers"],
        json!(["openai-responses", "openai-chat", "anthropic", "copilot"])
    );
}

// ---------------------------------------------------------------------------------------------------------------
// G8b limits and model-metadata (0.1.3)

/// GET `limits` (`workbench.Workbench.get`): only credentials with `present: true` get a row, and this machine has no
/// Codex CLI, so the row is the upstream `missing` shape — never a made-up `ok` with estimated numbers.
#[test]
fn limits_reports_the_missing_codex_branch_and_skips_absent_services() {
    let scratch = Scratch::new("limits");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    host.credentials = vec![
        json!({"id": "chatgpt", "name": "ChatGPT", "present": true}),
        json!({"id": "openai", "name": "OpenAI", "present": false}),
        json!({"id": "anthropic", "name": "Anthropic", "present": false}),
    ];
    freehand_workbench::limits::clear_cache();
    let value = call(&host, "limits", &[]).expect("limits");
    let items = value["items"].as_array().unwrap();
    if freehand_workbench::limits::find_codex().is_some() {
        // A machine with Codex installed must not be asserted as `missing`; the deterministic branch is covered in
        // `tests/limits.rs` through `chatgpt_with(None, …)`.
        assert_eq!(items.len(), 1, "only `chatgpt` is present");
        return;
    }
    assert_eq!(
        items.len(),
        1,
        "a service without a reader or without `present` never gets a row"
    );
    let row = &items[0];
    assert_eq!(row["id"], "chatgpt");
    assert_eq!(row["name"], "ChatGPT");
    assert_eq!(row["source"], "Codex CLI");
    assert_eq!(row["manage"], "https://chatgpt.com/settings/usage");
    assert_eq!(row["service"], "ChatGPT plan");
    assert_eq!(row["state"], "missing");
    assert_eq!(row["install"], "npm install -g @openai/codex");
    assert_eq!(row["login"], "codex login");
    assert_eq!(row["can_install"], freehand_workbench::limits::find_npm().is_some());
    assert!(row["checked"].is_f64(), "`checked` is a float timestamp: {row}");
    assert!(
        row.get("windows").is_none(),
        "missing must not carry usage windows: {row}"
    );
    assert!(row.get("plan").is_none(), "missing must not carry a plan: {row}");
}

/// GET `model-metadata` (`workbench.Workbench.get`): the bundled table, the `models.json` cache on top, no network.
#[test]
fn model_metadata_reads_the_bundled_table_and_the_cache() {
    let scratch = Scratch::new("metadata");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    // No models.json: the vendored snapshot answers (`session.model_metadata("gpt-6.1-sol", cache={})` upstream).
    let value = call(&host, "model-metadata", &[("model", "gpt-6.1-sol")]).expect("metadata");
    assert_eq!(value["model"], "gpt-6.1-sol");
    let expected = json!({
        "context_window": 500000,
        "max_output_tokens": 128000,
        "input_modalities": ["text"],
        "reasoning": true,
    });
    assert_eq!(value["metadata"], expected);

    // A cache entry beats the bundled suggestion, field by field (`session.model_metadata`).
    fs::write(
        home.join("models.json"),
        r#"{"models":{"gpt-5":{"context_window":999000,"max_output_tokens":64000,
             "input_modalities":["text"],"reasoning":false}}}"#,
    )
    .unwrap();
    let value = call(&host, "model-metadata", &[("model", "gpt-5")]).expect("metadata");
    assert_eq!(
        value["metadata"],
        json!({"context_window": 999000, "max_output_tokens": 64000,
               "input_modalities": ["text"], "reasoning": false})
    );

    // The cache's window alone still overrides the snapshot's, the rest of the snapshot stays.
    fs::write(
        home.join("models.json"),
        r#"{"models":{"gpt-5.6-sol":{"context_window":999000}}}"#,
    )
    .unwrap();
    let value = call(&host, "model-metadata", &[("model", "gpt-5.6-sol")]).expect("metadata");
    assert_eq!(value["metadata"]["context_window"], 999000);
    assert_eq!(value["metadata"]["max_output_tokens"], 128000);
    assert_eq!(value["metadata"]["reasoning"], true);
}

#[test]
fn model_metadata_answers_empty_for_an_unknown_model_and_refuses_a_long_id() {
    let scratch = Scratch::new("metadatabad");
    let home = scratch.dir("home");
    let host = FakeHost::new(home);
    let value = call(&host, "model-metadata", &[("model", "no-such-model-xyz")]).expect("metadata");
    assert_eq!(value, json!({"model": "no-such-model-xyz", "metadata": {}}));
    // A missing `model` is the empty string upstream (`data.get("model", "")`), not a refusal.
    let value = call(&host, "model-metadata", &[]).expect("metadata");
    assert_eq!(value, json!({"model": "", "metadata": {}}));

    let long = "a".repeat(501);
    let error = failure(call(&host, "model-metadata", &[("model", &long)]));
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "Invalid model ID.");
    assert_eq!(error.code, "workbench");
}

#[test]
fn skills_lists_skill_files_and_skips_the_oversized() {
    let scratch = Scratch::new("skills");
    let home = scratch.dir("home");
    let demo = home.join("skills").join("demo");
    fs::create_dir_all(&demo).unwrap();
    fs::write(demo.join("SKILL.md"), "# Demo\n").unwrap();
    let huge = home.join("skills").join("huge");
    fs::create_dir_all(&huge).unwrap();
    fs::write(huge.join("SKILL.md"), vec![b'x'; 1_000_001]).unwrap();
    let host = FakeHost::new(home);
    let value = call(&host, "skills", &[]).expect("skills");
    let items = value["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "demo");
    assert_eq!(items[0]["text"], "# Demo\n");
}

#[test]
fn scripts_come_from_the_settings_and_the_sidebar_project() {
    let scratch = Scratch::new("scripts");
    let home = scratch.dir("home");
    let project = scratch.dir("project");
    fs::write(
        home.join("config.json"),
        format!(
            r#"{{"project_scripts":{{{:?}:[{{"name":"Run","command":"make run"}},3]}}}}"#,
            project.to_string_lossy()
        ),
    )
    .unwrap();
    let mut host = FakeHost::new(home);
    host.projects = vec![project.clone()];
    let value = call(&host, "scripts", &[("folder", &project.to_string_lossy())]).expect("scripts");
    assert_eq!(value["items"].as_array().unwrap().len(), 1);
    assert_eq!(value["items"][0]["name"], "Run");
    assert_eq!(value["project"], project.to_string_lossy().as_ref());
}

// ---------------------------------------------------------------------------------------------------------------
// G12 files.

#[test]
fn files_lists_folders_first_and_hides_dot_git() {
    let scratch = Scratch::new("files");
    let home = scratch.dir("home");
    let work = scratch.dir("work");
    fs::create_dir_all(work.join(".git")).unwrap();
    fs::create_dir_all(work.join("a_dir")).unwrap();
    fs::write(work.join("B.txt"), "x").unwrap();
    let session_dir = scratch.dir("session");
    let mut host = FakeHost::new(home);
    host.contexts.insert(
        "s1".into(),
        SessionCtx {
            id: "s1".into(),
            dir: session_dir,
            cwd: work.clone(),
            project: None,
            live: None,
        },
    );
    let value = call(&host, "files", &[("session", "s1")]).expect("files");
    let names: Vec<&str> = value["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["a_dir", "B.txt"]);
    assert_eq!(value["cut"], false);
    assert_eq!(value["folder"], work.to_string_lossy().as_ref());
}

#[test]
fn files_refuses_a_path_outside_the_folder() {
    let scratch = Scratch::new("filesescape");
    let home = scratch.dir("home");
    let work = scratch.dir("work");
    let outside = scratch.dir("outside");
    fs::write(outside.join("secret.txt"), "no").unwrap();
    let mut host = FakeHost::new(home);
    host.contexts.insert(
        "s1".into(),
        SessionCtx {
            id: "s1".into(),
            dir: work.clone(),
            cwd: work.clone(),
            project: None,
            live: None,
        },
    );
    let error = failure(call(&host, "files", &[("session", "s1"), ("path", "../outside")]));
    assert_eq!(error.status, 403);
    assert_eq!(error.message, "That path is outside this working folder.");
}

// ---------------------------------------------------------------------------------------------------------------
// Real Git repositories for G10 and G13-G15.

fn git_available() -> bool {
    freehand_workbench::workbench::which("git")
}

fn git_repo(scratch: &Scratch, name: &str) -> PathBuf {
    let root = scratch.dir(name);
    run_git(&root, &["init", "-q", "-b", "main"]);
    run_git(&root, &["config", "user.email", "test@example.com"]);
    run_git(&root, &["config", "user.name", "Test"]);
    fs::write(root.join("tracked.txt"), "one\n").unwrap();
    run_git(&root, &["add", "--", "tracked.txt"]);
    run_git(&root, &["commit", "-q", "-m", "init"]);
    root
}

fn session_at(host: &mut FakeHost, cwd: &Path) {
    host.contexts.insert(
        "s1".into(),
        SessionCtx {
            id: "s1".into(),
            dir: cwd.to_path_buf(),
            cwd: cwd.to_path_buf(),
            project: None,
            live: None,
        },
    );
}

#[test]
fn git_summary_reports_the_repository_and_the_next_action() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("summary");
    let home = scratch.dir("home");
    let repo = git_repo(&scratch, "repo");
    let mut host = FakeHost::new(home);
    session_at(&mut host, &repo);
    let value = call(&host, "git-summary", &[("session", "s1")]).expect("summary");
    assert_eq!(value["repo"], true);
    assert_eq!(value["branch"], "main");
    assert_eq!(value["changes"], 0);
    assert_eq!(value["default"], "main");
    assert_eq!(value["quick"]["label"], "Commit");
    assert_eq!(value["quick"]["action"], Value::Null);
    assert_eq!(value["quick"]["hint"], "Nothing to commit, and no remote to push to.");
}

#[test]
fn git_status_lists_a_changed_file() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("status");
    let home = scratch.dir("home");
    let repo = git_repo(&scratch, "repo");
    fs::write(repo.join("tracked.txt"), "two\n").unwrap();
    let mut host = FakeHost::new(home);
    session_at(&mut host, &repo);
    let value = call(&host, "git", &[("session", "s1")]).expect("git status");
    assert_eq!(value["branch"], "main");
    let files = value["files"].as_array().unwrap();
    assert_eq!(files[0]["worktree"], "M");
    assert_eq!(files[0]["path"], "tracked.txt");
    assert_eq!(value["branches"], json!(["main"]));
}

#[test]
fn git_commit_refuses_a_revision_that_is_not_hex() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("commitbad");
    let home = scratch.dir("home");
    let repo = git_repo(&scratch, "repo");
    let mut host = FakeHost::new(home);
    session_at(&mut host, &repo);
    let error = failure(call(&host, "git-commit", &[("session", "s1"), ("commit", "zz")]));
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "Invalid commit ID.");
}

#[test]
fn git_commit_shows_the_patch() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("commitshow");
    let home = scratch.dir("home");
    let repo = git_repo(&scratch, "repo");
    let head = String::from_utf8(
        freehand_core::win::command("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let mut host = FakeHost::new(home);
    session_at(&mut host, &repo);
    let value = call(&host, "git-commit", &[("session", "s1"), ("commit", head.trim())]).expect("show");
    assert!(value["patch"].as_str().unwrap().contains("tracked.txt"));
    assert_eq!(value["cut"], false);
}

#[test]
fn git_diff_shows_an_untracked_file_as_added_lines() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("diff");
    let home = scratch.dir("home");
    let repo = git_repo(&scratch, "repo");
    fs::write(repo.join("new.txt"), "hello\nworld\n").unwrap();
    let mut host = FakeHost::new(home);
    session_at(&mut host, &repo);
    let value = call(
        &host,
        "git-diff",
        &[("session", "s1"), ("path", "new.txt"), ("untracked", "1")],
    )
    .expect("diff");
    assert_eq!(value["patch"], "+hello\n+world");
    assert_eq!(value["path"], "new.txt");
    assert_eq!(value["cut"], false);

    let staged = call(
        &host,
        "git-diff",
        &[("session", "s1"), ("path", "tracked.txt"), ("staged", "1")],
    )
    .expect("staged diff");
    assert_eq!(staged["patch"], "");
}

// ---------------------------------------------------------------------------------------------------------------
// G16 terminals, G17 csv.

#[test]
fn terminals_filter_by_owner_and_id_and_pass_after() {
    let scratch = Scratch::new("terminals");
    let home = scratch.dir("home");
    let session_dir = scratch.dir("sess1");
    let mut host = FakeHost::new(home);
    host.contexts.insert(
        "s1".into(),
        SessionCtx {
            id: "s1".into(),
            dir: session_dir,
            cwd: scratch.dir("work"),
            project: None,
            live: None,
        },
    );
    host.terminals = vec![
        TerminalRef {
            id: "t1".into(),
            owner: "sess1".into(),
        },
        TerminalRef {
            id: "t2".into(),
            owner: "sess1".into(),
        },
        TerminalRef {
            id: "t3".into(),
            owner: "other".into(),
        },
    ];
    host.terminal_data
        .insert("t1".into(), json!({"id": "t1", "data": "hello"}));
    host.terminal_data
        .insert("t2".into(), json!({"id": "t2", "data": "world"}));
    let value = call(&host, "terminals", &[("session", "s1"), ("after", "7")]).expect("terminals");
    assert_eq!(value["items"].as_array().unwrap().len(), 2);
    assert_eq!(value["items"][0]["data"], "hello");
    assert!(host.events().contains(&"read:t1:7".to_string()));

    let filtered = call(&host, "terminals", &[("session", "s1"), ("id", "t2")]).expect("terminals");
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["items"][0]["data"], "world");

    let error = failure(call(&host, "terminals", &[("session", "s1"), ("after", "abc")]));
    assert_eq!(error.status, 500);
}

#[test]
fn csv_previews_rows_cuts_at_a_thousand_and_parses_quotes() {
    let scratch = Scratch::new("csv");
    let home = scratch.dir("home");
    let work = scratch.dir("work");
    let body: String = (0..1001).map(|index| format!("{index},value\n")).collect();
    fs::write(work.join("data.csv"), body).unwrap();
    fs::write(work.join("quoted.csv"), "\"a,b\",\"say \"\"hi\"\"\"\n").unwrap();
    let mut host = FakeHost::new(home);
    session_at(&mut host, &work);
    let value = call(&host, "csv", &[("session", "s1"), ("path", "data.csv")]).expect("csv");
    assert_eq!(value["rows"].as_array().unwrap().len(), 1000);
    assert_eq!(value["cut"], true);
    assert_eq!(value["rows"][0], json!(["0", "value"]));

    let quoted = call(&host, "csv", &[("session", "s1"), ("path", "quoted.csv")]).expect("csv");
    assert_eq!(quoted["rows"][0], json!(["a,b", "say \"hi\""]));
}

#[test]
fn csv_refuses_a_file_that_is_not_utf8() {
    let scratch = Scratch::new("csvbad");
    let home = scratch.dir("home");
    let work = scratch.dir("work");
    fs::write(work.join("bad.csv"), [0xff, 0xfe, 0x00]).unwrap();
    let mut host = FakeHost::new(home);
    session_at(&mut host, &work);
    let error = failure(call(&host, "csv", &[("session", "s1"), ("path", "bad.csv")]));
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "CSV must be UTF-8 encoded.");
}

// ---------------------------------------------------------------------------------------------------------------
// The Git sub-operations: the checks, and the commands against a real repository.

fn git_body(host: &FakeHost, body: Value) -> Result<Value, ActionError> {
    let cwd = host.contexts.get("s1").expect("session").cwd.clone();
    gitops::run(
        host,
        &Params {
            query: Vec::new(),
            body,
        },
        &cwd,
    )
}

#[test]
fn all_twenty_two_git_operations_are_known() {
    assert_eq!(gitops::OPERATIONS.len(), 22);
    let mut sorted = gitops::OPERATIONS.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 22);
    let scratch = Scratch::new("gitunknown");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = scratch.dir("work");
    // The engine resolves the repository before it looks at the operation (`workbench.git`), exactly like the
    // source; in a plain folder the git error would answer first, so the case runs in a real repository.
    run_git(&repo, &["init", "-b", "main"]);
    session_at(&mut host, &repo);
    let error = failure(git_body(&host, json!({"action": "nope"})));
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "Unknown Git operation.");
}

#[test]
fn git_paths_must_be_a_list_of_strings_and_at_least_one() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitpaths");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    let error = failure(git_body(&host, json!({"action": "stage", "paths": "tracked.txt"})));
    assert_eq!(error.message, "Invalid paths.");
    let error = failure(git_body(&host, json!({"action": "stage", "paths": [3]})));
    assert_eq!(error.message, "Invalid paths.");
    let error = failure(git_body(&host, json!({"action": "stage", "paths": []})));
    assert_eq!(error.message, "Select at least one file.");
}

#[test]
fn git_confirms_accept_only_a_real_boolean() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitconfirm");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    let cases: [(&str, Value, &str); 9] = [
        (
            "discard",
            json!({"action": "discard", "paths": ["tracked.txt"], "confirm": "true"}),
            "Confirm discarding these unstaged changes.",
        ),
        (
            "commit-push",
            json!({"action": "commit-push", "message": "m", "confirm": "true"}),
            "Confirm the push.",
        ),
        (
            "push-auto",
            json!({"action": "push-auto", "confirm": "true"}),
            "Confirm the push.",
        ),
        (
            "create-pr",
            json!({"action": "create-pr", "confirm": "true"}),
            "Confirm the push.",
        ),
        (
            "merge-back",
            json!({"action": "merge-back", "confirm": "true"}),
            "Confirm the push.",
        ),
        (
            "remote-add",
            json!({"action": "remote-add", "name": "origin", "url": "https://github.com/u/r.git", "confirm": "true"}),
            "Confirm the remote configuration change.",
        ),
        (
            "remote-remove",
            json!({"action": "remote-remove", "name": "origin", "confirm": "true"}),
            "Confirm the remote configuration change.",
        ),
        (
            "fetch",
            json!({"action": "fetch", "confirm": "true"}),
            "Confirm the remote operation.",
        ),
        (
            "push",
            json!({"action": "push", "confirm": "true"}),
            "Confirm the remote operation.",
        ),
    ];
    for (name, body, message) in cases {
        let error = failure(git_body(&host, body));
        assert_eq!(error.status, 400, "{name}");
        assert_eq!(error.message, message, "{name}");
    }
    // `confirm: 1` is a number, not a boolean; the same refusal.
    let error = failure(git_body(&host, json!({"action": "fetch", "confirm": 1})));
    assert_eq!(error.message, "Confirm the remote operation.");
}

#[test]
fn git_stage_unstage_and_discard_change_the_worktree() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitstage");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    fs::write(repo.join("new.txt"), "new\n").unwrap();
    git_body(&host, json!({"action": "stage", "paths": ["new.txt"]})).expect("stage");
    let status = call(&host, "git", &[("session", "s1")]).expect("status");
    assert_eq!(status["files"][0]["index"], "A");

    git_body(&host, json!({"action": "unstage", "paths": ["new.txt"]})).expect("unstage");
    let status = call(&host, "git", &[("session", "s1")]).expect("status");
    assert_eq!(status["files"][0]["worktree"], "?");

    fs::write(repo.join("tracked.txt"), "changed\n").unwrap();
    git_body(
        &host,
        json!({"action": "discard", "paths": ["tracked.txt"], "confirm": true}),
    )
    .expect("discard");
    assert_eq!(fs::read_to_string(repo.join("tracked.txt")).unwrap().trim(), "one");
}

#[test]
fn unstaging_a_rename_with_both_paths_clears_the_index() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitrename");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    run_git(&repo, &["mv", "tracked.txt", "moved.txt"]);
    // The page sends the old and the new path for a staged rename (`workbench.js`: `paths.push(file.from)`).
    git_body(
        &host,
        json!({"action": "unstage", "paths": ["tracked.txt", "moved.txt"]}),
    )
    .expect("unstage rename");
    let out = freehand_core::win::command("git")
        .args(["status", "--porcelain=v1"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(status.contains(" D tracked.txt"), "{status}");
    assert!(status.contains("?? moved.txt"), "{status}");
    assert!(!status.contains("R "), "{status}");
}

#[test]
fn git_commit_and_commit_all_take_a_message() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitcommitops");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    fs::write(repo.join("tracked.txt"), "two\n").unwrap();
    let error = failure(git_body(&host, json!({"action": "commit", "message": "  "})));
    assert_eq!(error.message, "Write a commit message.");
    run_git(&repo, &["add", "--", "tracked.txt"]);
    git_body(&host, json!({"action": "commit", "message": "second"})).expect("commit");
    let log = String::from_utf8(
        freehand_core::win::command("git")
            .args(["log", "-1", "--format=%s"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(log.trim(), "second");

    fs::write(repo.join("another.txt"), "x").unwrap();
    git_body(&host, json!({"action": "commit-all", "message": "everything"})).expect("commit-all");
    let log = String::from_utf8(
        freehand_core::win::command("git")
            .args(["log", "-1", "--format=%s"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(log.trim(), "everything");
}

#[test]
fn git_remote_add_and_remove_validate_the_url() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitremote");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    let error = failure(git_body(
        &host,
        json!({"action": "remote-add", "name": "-bad", "url": "https://x", "confirm": true}),
    ));
    assert_eq!(error.message, "Choose a valid remote name.");
    let error = failure(git_body(
        &host,
        json!({"action": "remote-add", "name": "origin", "url": "ftp://x", "confirm": true}),
    ));
    assert_eq!(error.message, "Use an HTTPS or user@host:repository Git URL.");
    git_body(
        &host,
        json!({"action": "remote-add", "name": "origin", "url": "https://github.com/u/r.git", "confirm": true}),
    )
    .expect("remote add");
    let remotes = String::from_utf8(
        freehand_core::win::command("git")
            .args(["remote"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(remotes.trim(), "origin");
    git_body(
        &host,
        json!({"action": "remote-remove", "name": "origin", "confirm": true}),
    )
    .expect("remote remove");
    let remotes = String::from_utf8(
        freehand_core::win::command("git")
            .args(["remote"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(remotes.trim().is_empty());
}

#[test]
fn git_branch_switch_merge_and_branch_delete() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitbranch");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    git_body(&host, json!({"action": "branch", "branch": "feature"})).expect("create branch");
    let branch = String::from_utf8(
        freehand_core::win::command("git")
            .args(["branch", "--show-current"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(branch.trim(), "feature");
    fs::write(repo.join("feature.txt"), "f\n").unwrap();
    git_body(&host, json!({"action": "commit-all", "message": "feature work"})).expect("commit");
    git_body(&host, json!({"action": "switch", "branch": "main"})).expect("switch");
    git_body(&host, json!({"action": "merge", "branch": "feature"})).expect("merge");
    assert!(repo.join("feature.txt").is_file());
    let error = failure(git_body(&host, json!({"action": "branch", "branch": "-bad"})));
    assert_eq!(error.status, 409, "git itself refuses the ref first, as upstream does");
    git_body(
        &host,
        json!({"action": "branch-delete", "branch": "feature", "confirm": true}),
    )
    .expect("delete");
    let branches = String::from_utf8(
        freehand_core::win::command("git")
            .args(["branch"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(!branches.contains("feature"));
}

#[test]
fn git_stash_and_stash_pop_round_trip() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitstash");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    fs::write(repo.join("tracked.txt"), "stashed\n").unwrap();
    git_body(&host, json!({"action": "stash"})).expect("stash");
    assert_eq!(fs::read_to_string(repo.join("tracked.txt")).unwrap().trim(), "one");
    git_body(&host, json!({"action": "stash-pop"})).expect("stash pop");
    assert_eq!(fs::read_to_string(repo.join("tracked.txt")).unwrap().trim(), "stashed");
}

#[test]
fn git_worktree_add_and_remove() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitworktree");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    let added = git_body(&host, json!({"action": "worktree-add", "branch": "wt"})).expect("worktree add");
    let path = added["path"].as_str().unwrap().to_string();
    assert!(Path::new(&path).is_dir());
    assert!(host.events().iter().any(|event| event == &format!("list:{path}")));
    git_body(
        &host,
        json!({"action": "worktree-remove", "path": path, "confirm": true}),
    )
    .expect("worktree remove");
    assert!(!Path::new(&path).is_dir());
    let error = failure(git_body(&host, json!({"action": "worktree-remove", "path": "/nope"})));
    assert_eq!(error.message, "Unknown worktree.");
}

#[test]
fn git_push_auto_and_create_pr_reach_the_remote_checks() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitpush");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    let error = failure(git_body(&host, json!({"action": "push-auto", "confirm": true})));
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "Add a remote in the Git panel before pushing.");
    let error = failure(git_body(
        &host,
        json!({"action": "create-pr", "confirm": true, "title": "t"}),
    ));
    assert_eq!(
        error.message,
        "Create a branch for this work first: pull requests go into main."
    );
    let error = failure(git_body(&host, json!({"action": "merge-back", "confirm": true})));
    assert_eq!(error.message, "This conversation is not in a linked worktree.");
}

#[test]
fn git_operations_idle_the_folder_first() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("gitidle");
    let mut host = FakeHost::new(scratch.dir("home"));
    let repo = git_repo(&scratch, "repo");
    session_at(&mut host, &repo);
    host.controllers = vec![SessionCtx {
        id: "s1".into(),
        dir: repo.clone(),
        cwd: repo.clone(),
        project: None,
        live: None,
    }];
    let _ = git_body(&host, json!({"action": "stash"}));
    assert!(host
        .events()
        .iter()
        .any(|event| event == &format!("idle:{}", repo.display())));
}

// ---------------------------------------------------------------------------------------------------------------
// GET has no `confirm` of its own, but the Git engine this slice shares must keep the strict-boolean rule; the
// `git_confirms_accept_only_a_real_boolean` case is the A-M8-02 evidence. `Params::is_true` is asserted directly
// too, so the rule is pinned where it lives.

#[test]
fn params_is_true_requires_a_real_boolean() {
    let string_true = Params {
        query: Vec::new(),
        body: json!({"confirm": "true"}),
    };
    assert!(!string_true.is_true("confirm"));
    let number_one = Params {
        query: Vec::new(),
        body: json!({"confirm": 1}),
    };
    assert!(!number_one.is_true("confirm"));
    let yes = Params {
        query: Vec::new(),
        body: json!({"confirm": true}),
    };
    assert!(yes.is_true("confirm"));
}

// ---------------------------------------------------------------------------------------------------------------
// 0.2.0: `workbench.git_entry`, the untracked link as a patch, and a folder outside any repository.

#[test]
fn a_folder_outside_any_repository_answers_that_there_is_none() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("norepo");
    let home = scratch.dir("home");
    let plain = scratch.dir("plain");
    let mut host = FakeHost::new(home);
    session_at(&mut host, &plain);
    let value = call(&host, "git", &[("session", "s1")]).expect("no repository is not an error");
    assert_eq!(value, json!({"repo": false}));
    // Inside a repository the panel's state is what it always was.
    let repo = git_repo(&scratch, "repo");
    let mut host = FakeHost::new(scratch.dir("home2"));
    session_at(&mut host, &repo);
    let value = call(&host, "git", &[("session", "s1")]).expect("git status");
    assert!(value.get("repo").is_none(), "{value}");
    assert!(value["files"].is_array(), "{value}");
}

#[test]
fn git_entry_keeps_the_link_and_refuses_what_is_not_inside_the_repository() {
    let scratch = Scratch::new("entry");
    let root = scratch.dir("repo");
    // A plain path inside is returned as it stands, and so is the root itself.
    let inside_entry = freehand_workbench::workbench::git_entry(&root, "src/main.rs").expect("inside");
    assert!(
        inside_entry.ends_with("src/main.rs") || inside_entry.ends_with("src\\main.rs"),
        "{inside_entry:?}"
    );
    assert!(
        freehand_workbench::workbench::git_entry(&root, ".").is_ok(),
        "the root itself"
    );
    // A link's target may be missing or outside the repository: the entry is never resolved.
    assert!(
        freehand_workbench::workbench::git_entry(&root, "dangling-link").is_ok(),
        "a dangling link is still an entry Git tracks"
    );

    for refused in ["../outside", "a/../../b"] {
        let error = failure(freehand_workbench::workbench::git_entry(&root, refused).map(|_| Value::Null));
        assert_eq!(error.status, 403, "{refused}");
        assert_eq!(error.message, "That path is outside this working folder.", "{refused}");
    }
    // An absolute path outside the root replaces it, as `Path.__truediv__` does.
    let outside = scratch.dir("elsewhere").join("x.txt");
    let error =
        failure(freehand_workbench::workbench::git_entry(&root, &outside.to_string_lossy()).map(|_| Value::Null));
    assert_eq!(error.status, 403, "{outside:?}");
    // A control character is not a path at all.
    let error = failure(freehand_workbench::workbench::git_entry(&root, "a\u{1}b").map(|_| Value::Null));
    assert_eq!(error.status, 400);
    assert_eq!(error.message, "Invalid path.");
}

#[cfg(unix)]
#[test]
fn git_entry_refuses_a_folder_that_is_itself_a_link() {
    let scratch = Scratch::new("entrylink");
    let root = scratch.dir("repo");
    let outside = scratch.dir("elsewhere");
    let link = root.join("linked");
    std::os::unix::fs::symlink(&outside, &link).expect("symlink");
    let error = failure(freehand_workbench::workbench::git_entry(&root, "linked/file.txt").map(|_| Value::Null));
    assert_eq!(error.status, 403);
    assert_eq!(error.message, "Git does not traverse symbolic links.");
}

#[test]
fn a_changed_link_is_shown_as_the_link_and_not_as_its_target() {
    if !git_available() {
        return;
    }
    let scratch = Scratch::new("linkdiff");
    let home = scratch.dir("home");
    let repo = git_repo(&scratch, "repo");
    let link = repo.join("shortcut");
    if !make_symlink(Path::new("tracked.txt"), &link) {
        return; // a platform that will not create one has nothing to show here
    }
    let mut host = FakeHost::new(home);
    session_at(&mut host, &repo);
    let value = call(
        &host,
        "git-diff",
        &[("session", "s1"), ("path", "shortcut"), ("untracked", "1")],
    )
    .expect("the link as a diff");
    assert_eq!(value["patch"], json!("+tracked.txt"), "{value}");
    assert_eq!(value["path"], json!("shortcut"));
}

/// Create a link to *target* at *link*, or answer `false` where the account may not (`docs/06` X E5).
fn make_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}
