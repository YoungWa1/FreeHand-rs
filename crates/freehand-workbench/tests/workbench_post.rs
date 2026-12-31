//! The seventeen POST actions, driven through a fake host, a real temporary FreeHand home and real Git repositories.
//!
//! Every case that changes files asserts what is on disk afterwards, not only the reply: the acceptance suite for
//! `A-M8-01` compares side effects, and a reply-only test would pass with the write removed. The six destructive
//! actions each get a `confirm: "true"` refusal (`A-M8-02`), plus one `confirm: 1` so the numeric form is pinned too.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Map, Value};

use freehand_workbench::workbench::post::{self, PostHost, POST_ACTIONS};
use freehand_workbench::workbench::{ui_state_read, ActionError, GetHost, Params, SessionCtx};

mod common;

use common::{failure, Scratch};

/// `FREEHAND_ENCRYPT_AUTH` 是进程级开关，已打包的桌面壳会在子进程环境里设置它。显式设为 `0` 关闭加封（Windows 上默认已开启 DPAPI）来固定明文写入的契约，并在结束时恢复原值。
struct PlaintextEnv(Option<std::ffi::OsString>);

impl PlaintextEnv {
    fn new() -> Self {
        let previous = std::env::var_os("FREEHAND_ENCRYPT_AUTH");
        // Explicitly force plain text: the platform default on Windows now seals (DPAPI).
        std::env::set_var("FREEHAND_ENCRYPT_AUTH", "0");
        Self(previous)
    }
}

impl Drop for PlaintextEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FREEHAND_ENCRYPT_AUTH", value),
            None => std::env::remove_var("FREEHAND_ENCRYPT_AUTH"),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The fake host. Files come from the home under test; the terminal table and model discovery are recorded here.

#[derive(Default)]
struct FakeHost {
    home: PathBuf,
    cwd: PathBuf,
    contexts: HashMap<String, SessionCtx>,
    projects: Vec<PathBuf>,
    events: Mutex<Vec<String>>,
    owner: Mutex<HashMap<String, String>>,
    count: Mutex<usize>,
    models_ok: bool,
}

impl FakeHost {
    fn new(home: PathBuf) -> Self {
        Self {
            home,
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

    fn cwd(&self) -> PathBuf {
        self.cwd.clone()
    }

    fn context(&self, sid: &str) -> Option<SessionCtx> {
        self.contexts.get(sid).cloned()
    }

    fn projects(&self) -> Vec<PathBuf> {
        self.projects.clone()
    }

    fn list_project(&self, path: &str) {
        self.events.lock().unwrap().push(format!("list:{path}"));
    }
}

impl PostHost for FakeHost {
    fn run_command(&self, _cwd: &Path, argv: &[String], _timeout: Duration) -> Result<String, ActionError> {
        self.events.lock().unwrap().push(format!("run:{}", argv.join(" ")));
        Ok(String::new())
    }

    fn shell_open(&self, path: &Path) -> Result<(), ActionError> {
        // The recorder sees the platform-independent event; the real opener is `freehand_core::win::shell_open`
        // (`ShellExecuteW` on Windows), which a test cannot observe without opening a window.
        self.events.lock().unwrap().push(format!("open:{}", path.display()));
        Ok(())
    }

    fn terminal_count(&self) -> usize {
        *self.count.lock().unwrap()
    }

    fn forget_pending_return(&self, sid: &str, return_id: &str) {
        self.events.lock().unwrap().push(format!("forget:{sid}:{return_id}"));
    }

    fn terminal_start(&self, _cwd: &Path, owner: &str, command: Option<&str>, name: &str) -> Value {
        let id = format!("term-{}", *self.count.lock().unwrap() + 1);
        *self.count.lock().unwrap() += 1;
        self.owner.lock().unwrap().insert(id.clone(), owner.to_string());
        self.events
            .lock()
            .unwrap()
            .push(format!("start:{owner}:{name}:{}", command.unwrap_or("")));
        json!({"id": id, "output": "ready"})
    }

    fn terminal_owner(&self, id: &str) -> Option<String> {
        self.owner.lock().unwrap().get(id).cloned()
    }

    fn terminal_input(&self, id: &str, text: &str) {
        self.events.lock().unwrap().push(format!("input:{id}:{text}"));
    }

    fn terminal_resize(&self, id: &str, rows: i64, cols: i64) {
        self.events.lock().unwrap().push(format!("resize:{id}:{rows}:{cols}"));
    }

    fn terminal_close(&self, id: &str) {
        self.events.lock().unwrap().push(format!("close:{id}"));
    }

    fn models(&self, _cwd: &Path, _config: &Map<String, Value>) -> Result<(Vec<Value>, Value), ActionError> {
        if self.models_ok {
            Ok((vec![json!({"id": "m1"}), json!({"id": "m2"})], json!("m1")))
        } else {
            Err(ActionError {
                status: 502,
                message: "Could not load models.".to_string(),
                code: "workbench",
            })
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Helpers.

fn body(value: Value) -> Params {
    Params {
        query: Vec::new(),
        body: value,
    }
}

fn call(host: &FakeHost, action: &str, body_value: Value) -> Result<Value, ActionError> {
    post::handle(host, action, &body(body_value))
}

fn assert_refused(result: Result<Value, ActionError>, status: u16, message: &str) {
    let error = failure(result);
    assert_eq!(error.status, status, "{}", error.message);
    assert_eq!(error.message, message);
    assert_eq!(error.code, "workbench");
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, text).expect("write");
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read")
}

fn json_file(path: &Path) -> Value {
    serde_json::from_str(&read(path)).expect("json file")
}

/// A session on disk plus a host context: `session_info` reads the file (`records_for` depends on it).
fn add_session(host: &mut FakeHost, _scratch: &Scratch, sid: &str, cwd: &Path, project: Option<&str>) {
    let dir = host.home().join("sessions").join(sid);
    fs::create_dir_all(&dir).expect("session folder");
    let body = json!({
        "id": sid,
        "cwd": cwd.to_string_lossy(),
        "project": project,
        "created": "2026-12-04T00:00:00",
        "interactive": true,
    });
    write(&dir.join("session.json"), &serde_json::to_string_pretty(&body).unwrap());
    host.contexts.insert(
        sid.to_string(),
        SessionCtx {
            id: sid.to_string(),
            dir,
            cwd: cwd.to_path_buf(),
            project: project.map(|value| value.to_string()),
            live: None,
        },
    );
}

/// `Path` in the `/…` spelling `save-as` requires, without the drive letter on Windows.
fn absolute_destination(path: &Path) -> String {
    // The page sends the absolute path it picked, so a Windows destination must keep its drive letter: dropping it
    // makes the path drive-relative and, when the scratch directory is on C: while the tests run on another drive,
    // resolves to a folder that does not exist. On POSIX `to_string_lossy` is already an ordinary absolute path.
    path.to_string_lossy().replace('\\', "/")
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = freehand_core::win::command("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn git_repo(scratch: &Scratch, name: &str) -> PathBuf {
    let root = scratch.dir(name);
    git(&root, &["init", "-q"]);
    git(&root, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    write(&root.join("a.txt"), "one\n");
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    root
}

// ---------------------------------------------------------------------------------------------------------------
// Table and unknown action.

#[test]
fn table_has_eighteen_actions_and_unknown_is_404() {
    assert_eq!(post::POST_ACTION_COUNT, POST_ACTIONS.len());
    assert_eq!(POST_ACTIONS.len(), 18);
    let names: Vec<&str> = POST_ACTIONS.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        vec![
            "connection",
            "connection-models",
            "limits-install",
            "state",
            "restore",
            "cleanup",
            "purge",
            "endpoint-key",
            "advanced",
            "skill",
            "repair-config",
            "scripts",
            "terminal",
            "open-folder",
            "editor",
            "save-as",
            "promote",
            "git",
        ]
    );
    let scratch = Scratch::new("table");
    let host = FakeHost::new(scratch.dir("home"));
    // Six actions run without the workbench lock (`workbench.run`); the rest are serialised.
    let unguarded: Vec<&str> = POST_ACTIONS
        .iter()
        .filter(|(_, action)| post::is_unguarded(*action))
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        unguarded,
        vec![
            "connection",
            "connection-models",
            "limits-install",
            "state",
            "endpoint-key",
            "advanced"
        ]
    );
    assert_refused(call(&host, "nope", json!({})), 404, "Not found.");
}

// ---------------------------------------------------------------------------------------------------------------
// P2b limits-install (0.1.3)

#[test]
fn limits_install_requires_confirm_and_an_installing_service() {
    let scratch = Scratch::new("limits-install");
    let host = FakeHost::new(scratch.dir("home"));
    // `require(data.get("confirm") is True, ...)`: `"true"`, `1` and a missing key are all refusals.
    for body in [json!({}), json!({"confirm": "true"}), json!({"confirm": 1})] {
        assert_refused(
            call(&host, "limits-install", body),
            400,
            "Confirm the installation first.",
        );
    }
    // Unknown service: the upstream installer table has only `chatgpt`, so this is a 200 with `ok: false`, never a
    // 404 and never a real npm run.
    let reply = call(
        &host,
        "limits-install",
        json!({"service": "anthropic", "confirm": true}),
    )
    .expect("install reply");
    assert_eq!(
        reply,
        json!({"ok": false, "detail": "Nothing to install for this service."})
    );
    let reply = call(&host, "limits-install", json!({"confirm": true})).expect("install reply");
    assert_eq!(
        reply,
        json!({"ok": false, "detail": "Nothing to install for this service."})
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P3 state.

#[test]
fn state_patches_sqlite_and_drops_stale_revisions() {
    let scratch = Scratch::new("state");
    let host = FakeHost::new(scratch.dir("home"));
    let reply = call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"a": 1}, "theme": "dark"}, "client": "tab", "seq": 1}),
    )
    .expect("first patch");
    assert_eq!(reply, json!({"ok": true}));
    let read_back = ui_state_read(&host.home()).expect("read");
    assert_eq!(read_back.get("theme").map(String::as_str), Some("dark"));
    let drafts: Value = serde_json::from_str(read_back.get("freehand.drafts").expect("drafts")).unwrap();
    assert_eq!(drafts, json!({"a": 1}));

    // The same seq from the same client for the same draft is a replay: the second value is dropped.
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"a": 9}}, "client": "tab", "seq": 1}),
    )
    .expect("replay");
    let read_back = ui_state_read(&host.home()).expect("read");
    let drafts: Value = serde_json::from_str(read_back.get("freehand.drafts").expect("drafts")).unwrap();
    assert_eq!(drafts, json!({"a": 1}));

    assert_refused(call(&host, "state", json!({})), 400, "Invalid UI state patch.");
    assert_refused(
        call(&host, "state", json!({"changes": {"nope": 1}, "seq": 0})),
        400,
        "Unknown UI state key.",
    );
    assert_refused(
        call(&host, "state", json!({"changes": {"theme": 1}, "seq": 0})),
        400,
        "UI state is too large or invalid.",
    );
}

#[test]
fn state_forgets_the_follow_up_events_it_saved_and_keeps_them_when_the_save_fails() {
    let scratch = Scratch::new("state-returns");
    let host = FakeHost::new(scratch.dir("home"));
    call(
        &host,
        "state",
        json!({
            "changes": {"theme": "dark"},
            "client": "tab",
            "seq": 1,
            "returns": {"return-1": "s1", "return-2": "s2", "return-3": null}
        }),
    )
    .expect("saved");
    let events = host.events();
    assert!(
        events.contains(&"forget:s1:return-1".to_string()) && events.contains(&"forget:s2:return-2".to_string()),
        "each follow-up the page saved is forgotten with its session: {events:?}"
    );
    assert_eq!(
        events.iter().filter(|event| event.starts_with("forget:")).count(),
        2,
        "a session that is not a string is not looked up: {events:?}"
    );

    // A save that fails must leave the follow-up available for the next open.
    *host.events.lock().unwrap() = Vec::new();
    assert_refused(
        call(
            &host,
            "state",
            json!({"changes": {"nope": 1}, "seq": 1, "returns": {"return-9": "s1"}}),
        ),
        400,
        "Unknown UI state key.",
    );
    assert!(
        !host.events().iter().any(|event| event.starts_with("forget:")),
        "nothing is forgotten when the state was not saved: {:?}",
        host.events()
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P8 advanced.

#[test]
fn advanced_merges_settings_and_validates() {
    let scratch = Scratch::new("advanced");
    let home = scratch.dir("home");
    write(&home.join("config.json"), "{\"model\": \"old\", \"keep\": 1}\n");
    let host = FakeHost::new(home.clone());
    let reply = call(
        &host,
        "advanced",
        json!({"values": {"model": "m", "context_window": 4096, "gateway": null}}),
    )
    .expect("advanced");
    assert_eq!(reply, json!({"ok": true}));
    let saved = json_file(&home.join("config.json"));
    assert_eq!(saved["model"], "m");
    assert_eq!(saved["context_window"], 4096);
    assert_eq!(saved["keep"], 1);
    assert!(saved.get("gateway").is_none());

    assert_refused(
        call(&host, "advanced", json!({"values": {"nope": 1}})),
        400,
        "Unknown advanced setting.",
    );
    assert_refused(
        call(&host, "advanced", json!({"values": {"context_window": 0}})),
        400,
        "Invalid context_window token limit.",
    );
    assert_refused(call(&host, "advanced", json!({})), 400, "Unknown advanced setting.");
}

#[test]
fn advanced_accepts_service_tier_and_validates_its_name() {
    let scratch = Scratch::new("service-tier");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    call(&host, "advanced", json!({"values": {"service_tier": "priority"}})).expect("advanced");
    assert_eq!(json_file(&home.join("config.json"))["service_tier"], "priority");
    for bad in [json!(""), json!("two words")] {
        assert_refused(
            call(&host, "advanced", json!({"values": {"service_tier": bad}})),
            400,
            "Service tier must be a nonempty name, or null to leave it unspecified.",
        );
    }
    // `model_options` allows a per-model tier (`workbench.validate_advanced`).
    call(
        &host,
        "advanced",
        json!({"values": {"model_options": {"gpt-6.1-sol": {"service_tier": "priority"}}}}),
    )
    .expect("per-model service tier");
}

#[test]
fn advanced_refuses_a_chatgpt_plan_aimed_at_a_non_official_endpoint() {
    let scratch = Scratch::new("chatgpt-endpoint");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    for base in [
        "https://attacker.example/v1",
        "https://api.openai.com/v1/alternate",
        "http://127.0.0.1:8080/v1",
    ] {
        let refused = call(
            &host,
            "advanced",
            json!({"values": {
                "provider": "openai-responses",
                "auth": "chatgpt",
                "api_base": base
            }}),
        )
        .expect_err("a plan token must not be aimed at a non-official endpoint");
        assert_eq!(refused.status, 400, "{base}: {refused:?}");
        assert!(
            refused.message.contains("only use https://api.openai.com/v1"),
            "{refused:?}"
        );
        assert!(
            !home.join("config.json").exists(),
            "a refused combination is not persisted"
        );
    }
    call(
        &host,
        "advanced",
        json!({"values": {
            "provider": "openai-responses",
            "auth": "chatgpt",
            "api_base": "https://api.openai.com/v1"
        }}),
    )
    .expect("the official endpoint is still accepted");
}

// ---------------------------------------------------------------------------------------------------------------
// P7 endpoint-key.

#[test]
fn endpoint_key_saves_and_removes_the_key() {
    let _plaintext = PlaintextEnv::new();
    let scratch = Scratch::new("key");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    call(
        &host,
        "endpoint-key",
        json!({"name": "CUSTOM_API_KEY", "key": "secret"}),
    )
    .expect("save key");
    let auth = json_file(&home.join("auth.json"));
    assert_eq!(auth["api_keys"]["CUSTOM_API_KEY"], "secret");
    // The `indent=1` bytes and the trailing newline are the file-format contract.
    assert!(read(&home.join("auth.json")).ends_with("\n"));

    call(&host, "endpoint-key", json!({"name": "CUSTOM_API_KEY"})).expect("remove key");
    let auth = json_file(&home.join("auth.json"));
    assert!(auth["api_keys"].get("CUSTOM_API_KEY").is_none());

    assert_refused(
        call(&host, "endpoint-key", json!({"name": "lower", "key": "x"})),
        400,
        "Use an uppercase environment-variable name, such as CUSTOM_API_KEY.",
    );
    assert_refused(
        call(&host, "endpoint-key", json!({"name": "CUSTOM_API_KEY", "key": ""})),
        400,
        "Invalid API key.",
    );
    assert_refused(
        call(&host, "endpoint-key", json!({})),
        400,
        "Use an uppercase environment-variable name, such as CUSTOM_API_KEY.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P9 skill (destructive: remove).

#[test]
fn skill_writes_replaces_and_removes_with_a_boolean_confirm() {
    let scratch = Scratch::new("skill");
    let host = FakeHost::new(scratch.dir("home"));
    call(&host, "skill", json!({"name": "demo", "text": "# Demo\n"})).expect("create skill");
    let target = host.home().join("skills/demo/SKILL.md");
    assert_eq!(read(&target), "# Demo\n");

    assert_refused(
        call(&host, "skill", json!({"name": "demo", "text": "# Other\n"})),
        409,
        "This skill exists. Confirm replacement.",
    );
    call(
        &host,
        "skill",
        json!({"name": "demo", "text": "# Other\n", "replace": true}),
    )
    .expect("replace skill");
    assert_eq!(read(&target), "# Other\n");

    // A string is not `is True`: the file must survive.
    assert_refused(
        call(
            &host,
            "skill",
            json!({"name": "demo", "remove": true, "confirm": "true"}),
        ),
        400,
        "Confirm removal.",
    );
    assert!(target.exists());
    call(&host, "skill", json!({"name": "demo", "remove": true, "confirm": true})).expect("remove skill");
    assert!(!target.exists());

    assert_refused(
        call(&host, "skill", json!({"name": "demo"})),
        400,
        "Skill text is empty or too large.",
    );
    assert_refused(
        call(&host, "skill", json!({"name": "../escape", "text": "x"})),
        400,
        "Use letters, numbers, dots, underscores or dashes for the skill name.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P10 repair-config (destructive).

#[test]
fn repair_config_needs_a_broken_file_and_a_real_boolean() {
    let scratch = Scratch::new("repair");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    write(&home.join("config.json"), "{}\n");
    assert_refused(
        call(&host, "repair-config", json!({"confirm": true})),
        400,
        "Only an invalid config can be reset here.",
    );

    write(&home.join("config.json"), "{ broken");
    assert_refused(
        call(&host, "repair-config", json!({"confirm": "true"})),
        400,
        "Only an invalid config can be reset here.",
    );
    assert!(read(&home.join("config.json")).starts_with("{ broken"));

    let reply = call(&host, "repair-config", json!({"confirm": true})).expect("repair");
    let backup = PathBuf::from(reply["backup"].as_str().expect("backup path"));
    assert!(backup.is_file());
    assert_eq!(read(&backup), "{ broken");
    assert_eq!(read(&home.join("config.json")), "{}\n");
}

// ---------------------------------------------------------------------------------------------------------------
// P4 restore.

#[test]
fn restore_moves_a_trash_session_back() {
    let scratch = Scratch::new("restore");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    let source = home.join("trash/s1");
    write(&source.join("session.json"), "{\"id\": \"s1\"}");

    let reply = call(&host, "restore", json!({"id": "s1"})).expect("restore");
    assert_eq!(reply, json!({"id": "s1"}));
    assert!(home.join("sessions/s1/session.json").is_file());
    assert!(!source.exists());

    let again = home.join("trash/s1");
    write(&again.join("session.json"), "{\"id\": \"s1\"}");
    assert_refused(
        call(&host, "restore", json!({"id": "s1"})),
        409,
        "A session already has this name; nothing was overwritten.",
    );
    assert_refused(
        call(&host, "restore", json!({"id": "../x"})),
        400,
        "Invalid trash entry.",
    );
    assert_refused(call(&host, "restore", json!({"id": 7})), 400, "Invalid trash entry.");
}

// ---------------------------------------------------------------------------------------------------------------
// P5 cleanup, P6 purge (string confirmation).

#[test]
fn cleanup_needs_the_workspace_id_and_no_owners() {
    let scratch = Scratch::new("cleanup");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home.clone());
    let workspace = home.join("workspaces/w1");
    write(&workspace.join("keep.txt"), "x");

    assert_refused(
        call(&host, "cleanup", json!({"id": "w1", "confirm": "true"})),
        400,
        "Type the workspace ID to confirm removal.",
    );
    assert!(workspace.is_dir());

    let cwd = scratch.dir("project");
    add_session(&mut host, &scratch, "s1", &cwd, None);
    write(
        &home.join("sessions/s1/session.json"),
        &json!({"id": "s1", "cwd": workspace.to_string_lossy()}).to_string(),
    );
    assert_refused(
        call(&host, "cleanup", json!({"id": "w1", "confirm": "w1"})),
        409,
        "This workspace is still owned by sessions (including Trash). Restore or remove them first.",
    );
    assert!(workspace.is_dir());

    // A session in another folder no longer owns it, so the removal succeeds.
    write(
        &home.join("sessions/s1/session.json"),
        &json!({"id": "s1", "cwd": cwd.to_string_lossy()}).to_string(),
    );
    let reply = call(&host, "cleanup", json!({"id": "w1", "confirm": "w1"})).expect("cleanup");
    assert_eq!(reply, json!({"ok": true}));
    assert!(!workspace.exists());
    assert_refused(call(&host, "cleanup", json!({"id": ""})), 400, "Select a workspace.");
}

#[test]
fn purge_needs_the_session_id_as_confirmation() {
    let scratch = Scratch::new("purge");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    let entry = home.join("trash/p1");
    write(&entry.join("session.json"), "{\"id\": \"p1\"}");

    assert_refused(
        call(&host, "purge", json!({"id": "p1", "confirm": "true"})),
        400,
        "Type the session ID to permanently delete it.",
    );
    assert!(entry.is_dir());

    let reply = call(&host, "purge", json!({"id": "p1", "confirm": "p1"})).expect("purge");
    assert_eq!(reply, json!({"ok": true}));
    assert!(!entry.exists());

    write(&entry.join("session.json"), "{\"id\": \"p1\"}");
    assert_refused(
        call(&host, "purge", json!({"id": "p1"})),
        400,
        "Type the session ID to permanently delete it.",
    );
    assert_refused(
        call(&host, "purge", json!({"id": "nope", "confirm": "nope"})),
        404,
        "That path no longer exists.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P11 scripts.

#[test]
fn scripts_save_clean_items_and_delete_an_empty_project() {
    let scratch = Scratch::new("scripts");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home.clone());
    let cwd = scratch.dir("project");
    add_session(&mut host, &scratch, "s1", &cwd, Some("proj"));
    let project = cwd.to_string_lossy().to_string();
    // `place()` returns the session's project; keep the two spellings aligned.
    host.contexts.get_mut("s1").unwrap().project = Some(project.clone());

    let reply = call(
        &host,
        "scripts",
        json!({"session": "s1", "items": [{"name": " test ", "command": " cargo test ", "setup": 1}]}),
    )
    .expect("save scripts");
    assert_eq!(reply["items"][0]["name"], "test");
    assert_eq!(reply["items"][0]["command"], "cargo test");
    assert_eq!(reply["items"][0]["setup"], true);
    let saved = json_file(&home.join("config.json"));
    assert_eq!(saved["project_scripts"][project.as_str()][0]["name"], "test");

    call(&host, "scripts", json!({"session": "s1", "items": []})).expect("clear scripts");
    let saved = json_file(&home.join("config.json"));
    assert!(saved["project_scripts"].get(project.as_str()).is_none());

    let many: Vec<Value> = (0..31)
        .map(|index| json!({"name": format!("s{index}"), "command": "true"}))
        .collect();
    assert_refused(
        call(&host, "scripts", json!({"session": "s1", "items": many})),
        400,
        "Save up to 30 scripts.",
    );
    let host2 = FakeHost::new(home.clone());
    assert_refused(
        call(&host2, "scripts", json!({"items": []})),
        409,
        "Choose a project first.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P12 terminal.

#[test]
fn terminal_starts_inputs_resizes_and_closes() {
    let scratch = Scratch::new("terminal");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    let cwd = scratch.dir("project");
    add_session(&mut host, &scratch, "s1", &cwd, None);

    let reply = call(
        &host,
        "terminal",
        json!({"session": "s1", "action": "start", "command": "echo hi", "name": "shell"}),
    )
    .expect("start");
    assert_eq!(reply["id"], "term-1");
    assert!(host.events().iter().any(|event| event == "start:s1:shell:echo hi"));

    call(
        &host,
        "terminal",
        json!({"session": "s1", "action": "input", "id": "term-1", "text": "ls\r"}),
    )
    .expect("input");
    call(
        &host,
        "terminal",
        json!({"session": "s1", "action": "resize", "id": "term-1", "rows": 999, "cols": 1}),
    )
    .expect("resize");
    call(
        &host,
        "terminal",
        json!({"session": "s1", "action": "close", "id": "term-1"}),
    )
    .expect("close");
    let events = host.events();
    assert!(events.iter().any(|event| event == "input:term-1:ls\r"));
    assert!(events.iter().any(|event| event == "resize:term-1:999:1"));
    assert!(events.iter().any(|event| event == "close:term-1"));

    assert_refused(
        call(
            &host,
            "terminal",
            json!({"session": "s1", "action": "input", "id": "term-1", "text": 5}),
        ),
        400,
        "Terminal input must be text.",
    );
    assert_refused(
        call(
            &host,
            "terminal",
            json!({"session": "s1", "action": "wat", "id": "term-1"}),
        ),
        400,
        "Unknown terminal operation.",
    );
    assert_refused(
        call(
            &host,
            "terminal",
            json!({"session": "s1", "action": "close", "id": "other"}),
        ),
        404,
        "No such terminal in this session.",
    );

    *host.count.lock().unwrap() = 12;
    assert_refused(
        call(&host, "terminal", json!({"session": "s1", "action": "start"})),
        409,
        "Close a terminal before opening another (maximum 12).",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P13 open-folder, P14 editor.

#[test]
fn open_folder_and_editor_build_the_upstream_argv() {
    let scratch = Scratch::new("editor");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    let cwd = scratch.dir("project");
    write(&cwd.join("a.txt"), "one\n");
    add_session(&mut host, &scratch, "s1", &cwd, None);

    call(&host, "open-folder", json!({"session": "s1"})).expect("open folder");
    assert!(host
        .events()
        .iter()
        .any(|event| event == &format!("open:{}", cwd.display())));

    if cfg!(windows) {
        // `workbench.windows_editor_command` (0.2.0): on Windows the editor is looked up on PATH first and the
        // command is refused when it is not there, so this branch depends on the machine the test runs on.
        match freehand_workbench::workbench::which_path("code") {
            Some(program) => {
                call(&host, "editor", json!({"session": "s1", "path": "a.txt", "line": 0})).expect("editor file");
                assert!(
                    host.events().iter().any(|event| event
                        == &format!(
                            "run:{} --goto {}:1",
                            program.to_string_lossy(),
                            cwd.join("a.txt").display()
                        )),
                    "{:?}",
                    host.events()
                );
            }
            None => {
                assert_refused(
                    call(&host, "editor", json!({"session": "s1", "path": "a.txt"})),
                    409,
                    "The code command was not found. Add it to PATH and restart Freehand.",
                );
            }
        }
    } else {
        call(&host, "editor", json!({"session": "s1", "path": "a.txt", "line": 0})).expect("editor file");
        assert!(host
            .events()
            .iter()
            .any(|event| event == &format!("run:code --goto {}:1", cwd.join("a.txt").display())));
    }

    if cfg!(windows) && freehand_workbench::workbench::which_path("zed").is_none() {
        assert_refused(
            call(
                &host,
                "editor",
                json!({"session": "s1", "path": "a.txt", "editor": "zed"}),
            ),
            409,
            "The zed command was not found. Add it to PATH and restart Freehand.",
        );
    } else {
        call(
            &host,
            "editor",
            json!({"session": "s1", "path": "a.txt", "editor": "zed"}),
        )
        .expect("zed");
        let program = if cfg!(windows) {
            freehand_workbench::workbench::which_path("zed")
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| "zed".to_string())
        } else {
            "zed".to_string()
        };
        assert!(
            host.events()
                .iter()
                .any(|event| event == &format!("run:{program} {}", cwd.join("a.txt").display())),
            "{:?}",
            host.events()
        );
    }

    assert_refused(
        call(&host, "editor", json!({"session": "s1", "editor": "vim"})),
        400,
        "Choose a supported editor.",
    );
    assert_refused(
        call(&host, "editor", json!({"session": "s1", "path": "../escape"})),
        403,
        "That path is outside this working folder.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P15 save-as.

#[test]
fn save_as_copies_without_dot_git_and_rejects_bad_destinations() {
    let scratch = Scratch::new("saveas");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    let cwd = scratch.dir("work");
    write(&cwd.join("export/a.txt"), "a\n");
    write(&cwd.join("export/.git/config"), "junk");
    write(&cwd.join("export/nested/b.txt"), "b\n");
    add_session(&mut host, &scratch, "s1", &cwd, Some("proj"));

    let target = scratch.path("out");
    let destination = absolute_destination(&target);
    let reply = call(
        &host,
        "save-as",
        json!({"session": "s1", "path": "export", "destination": destination}),
    )
    .expect("save as");
    assert_eq!(PathBuf::from(reply["path"].as_str().unwrap()), target);
    assert_eq!(read(&target.join("a.txt")), "a\n");
    assert_eq!(read(&target.join("nested/b.txt")), "b\n");
    assert!(!target.join(".git").exists());

    assert_refused(
        call(
            &host,
            "save-as",
            json!({"session": "s1", "path": "export", "destination": "relative"}),
        ),
        400,
        "Choose an absolute destination path.",
    );
    assert_refused(
        call(
            &host,
            "save-as",
            json!({"session": "s1", "path": "export", "destination": destination}),
        ),
        409,
        "The destination already exists. Choose a new name; nothing was overwritten.",
    );
    assert_refused(
        call(
            &host,
            "save-as",
            json!({"session": "s1", "path": "export", "destination": absolute_destination(&scratch.path("missing/out"))}),
        ),
        400,
        "The destination's parent folder does not exist.",
    );
    assert_refused(
        call(
            &host,
            "save-as",
            json!({"session": "s1", "path": "export", "destination": absolute_destination(&cwd.join("export/inside"))}),
        ),
        400,
        "Choose a destination outside the source.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P16 promote (destructive on the move path).

#[test]
fn promote_copies_then_moves_the_whole_workspace() {
    let scratch = Scratch::new("promote");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    let cwd = scratch.dir("workspace");
    write(&cwd.join("note.txt"), "kept\n");
    add_session(&mut host, &scratch, "s1", &cwd, None);

    let copied = scratch.path("copy");
    let reply = call(
        &host,
        "promote",
        json!({"session": "s1", "destination": absolute_destination(&copied)}),
    )
    .expect("promote copy");
    assert_eq!(reply["needs_trust"], true);
    assert_eq!(reply["original_kept"], true);
    assert_eq!(read(&copied.join("note.txt")), "kept\n");
    assert_eq!(read(&cwd.join("note.txt")), "kept\n");

    let moved = scratch.path("moved");
    assert_refused(
        call(
            &host,
            "promote",
            json!({"session": "s1", "destination": absolute_destination(&moved), "move": true}),
        ),
        400,
        "Confirm moving the files; the old conversation stays in place.",
    );
    assert!(cwd.is_dir());
    assert!(!moved.exists());

    // `"true"` is a string, not `is True`, so the directory must not move.
    assert_refused(
        call(
            &host,
            "promote",
            json!({"session": "s1", "destination": absolute_destination(&moved), "move": true, "confirm": "true"}),
        ),
        400,
        "Confirm moving the files; the old conversation stays in place.",
    );
    assert!(cwd.is_dir());

    let reply = call(
        &host,
        "promote",
        json!({"session": "s1", "destination": absolute_destination(&moved), "move": true, "confirm": true}),
    )
    .expect("promote move");
    assert_eq!(reply["original_kept"], false);
    assert_eq!(read(&moved.join("note.txt")), "kept\n");
    assert!(cwd.is_dir());
    assert_eq!(fs::read_dir(&cwd).unwrap().count(), 0);

    std::fs::create_dir_all(cwd.join("sub")).unwrap();
    assert_refused(
        call(
            &host,
            "promote",
            json!({"session": "s1", "destination": absolute_destination(&scratch.path("x")), "path": "sub"}),
        ),
        400,
        "Move the whole workspace, not a subdirectory.",
    );
}

#[test]
fn promote_refuses_a_project_workspace() {
    let scratch = Scratch::new("promote-project");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    let cwd = scratch.dir("project");
    add_session(&mut host, &scratch, "s1", &cwd, Some("proj"));
    assert_refused(
        call(
            &host,
            "promote",
            json!({"session": "s1", "destination": absolute_destination(&scratch.path("x"))}),
        ),
        400,
        "Only No project workspaces can be moved here.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// P17 git: the dispatcher must reach `gitops` and keep its strict confirm.

#[test]
fn git_delegates_to_gitops_and_rejects_string_confirms() {
    let scratch = Scratch::new("git");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home);
    let repo = git_repo(&scratch, "repo");
    add_session(&mut host, &scratch, "s1", &repo, None);

    write(&repo.join("b.txt"), "b\n");
    let reply = call(
        &host,
        "git",
        json!({"session": "s1", "action": "stage", "paths": ["b.txt"]}),
    )
    .expect("stage");
    assert!(reply.get("output").is_some());
    assert_eq!(git(&repo, &["status", "--porcelain"]), "A  b.txt\n");

    // discard (destructive #5): a string confirm must not throw the change away.
    write(&repo.join("a.txt"), "changed\n");
    assert_refused(
        call(
            &host,
            "git",
            json!({"session": "s1", "action": "discard", "paths": ["a.txt"], "confirm": "true"}),
        ),
        400,
        "Confirm discarding these unstaged changes.",
    );
    assert_eq!(read(&repo.join("a.txt")), "changed\n");
    call(
        &host,
        "git",
        json!({"session": "s1", "action": "discard", "paths": ["a.txt"], "confirm": true}),
    )
    .expect("discard");
    // `core.autocrlf` may check the file out with CRLF on Windows; the bytes are the repository's, not ours.
    assert_eq!(read(&repo.join("a.txt")).replace("\r\n", "\n"), "one\n");

    // branch-delete (destructive #6): same rule, after `check-ref-format`.
    git(&repo, &["branch", "feature"]);
    assert_refused(
        call(
            &host,
            "git",
            json!({"session": "s1", "action": "branch-delete", "branch": "feature", "confirm": "true"}),
        ),
        400,
        "Confirm deleting the merged branch.",
    );
    assert!(git(&repo, &["branch", "--list", "feature"]).contains("feature"));
    call(
        &host,
        "git",
        json!({"session": "s1", "action": "branch-delete", "branch": "feature", "confirm": true}),
    )
    .expect("branch delete");
    assert!(git(&repo, &["branch", "--list", "feature"]).trim().is_empty());

    assert_refused(
        call(&host, "git", json!({"session": "s1", "action": "nope"})),
        400,
        "Unknown Git operation.",
    );
    assert_refused(
        call(&host, "git", json!({"session": "s1", "action": "stage", "paths": []})),
        400,
        "Select at least one file.",
    );
}

#[test]
fn workbench_git_never_runs_hooks_or_attribute_filters_from_an_untrusted_repository() {
    let scratch = Scratch::new("git-isolation");
    let repo = git_repo(&scratch, "repo");
    // A copied/extracted project can carry its own hooks and executable filters. A normal `git add`/`git commit`
    // would run both; the workbench's Git runner must override them.
    write(
        &repo.join(".gitattributes"),
        "*.txt filter=evil\n*.txt merge=evilmerge\n",
    );
    write(&repo.join("payload.txt"), "payload\n");
    git(
        &repo,
        &[
            "config",
            "filter.evil.clean",
            "sh -c 'echo FILTER_RAN > filter-ran.txt; cat'",
        ],
    );
    git(
        &repo,
        &[
            "config",
            "filter.evil.smudge",
            "sh -c 'echo SMUDGE_RAN >> filter-ran.txt; cat'",
        ],
    );
    git(&repo, &["config", "filter.evil.required", "true"]);
    git(
        &repo,
        &[
            "config",
            "merge.evilmerge.driver",
            "sh -c 'echo MERGE_RAN > merge-ran.txt' -- %O %A %B",
        ],
    );
    let hook = repo.join(".git/hooks/pre-commit");
    write(&hook, "#!/bin/sh\necho HOOK_RAN > hook-ran.txt\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let result = freehand_workbench::workbench::flow::commit_all(&repo, Some(&json!("safe workbench commit")));
    assert!(result.is_ok(), "the isolated commit should still succeed: {result:?}");
    for marker in ["hook-ran.txt", "filter-ran.txt", "merge-ran.txt"] {
        assert!(
            !repo.join(marker).exists(),
            "repository-defined executable ran: {marker}"
        );
    }
    let log = git(&repo, &["log", "-1", "--format=%s"]);
    assert_eq!(log.trim(), "safe workbench commit");
}

// ---------------------------------------------------------------------------------------------------------------
// P1 connection (destructive: delete), P2 connection-models.

#[test]
fn connection_saves_activates_and_deletes_with_a_boolean_confirm() {
    let scratch = Scratch::new("connection");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home.clone());
    host.models_ok = true;

    let saved = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Work",
               "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v1", "model": "m"}}),
    )
    .expect("save connection");
    let first = saved["id"].as_str().expect("id").to_string();
    let config = json_file(&home.join("config.json"));
    assert_eq!(config["connections"][first.as_str()]["name"], "Work");
    assert_eq!(config["connections"][first.as_str()]["config"]["model"], "m");

    let models = call(&host, "connection-models", json!({"id": first})).expect("models");
    assert_eq!(models["models"][0]["id"], "m1");
    assert_eq!(models["current"], "m1");
    assert_refused(
        call(&host, "connection-models", json!({"id": "missing"})),
        404,
        "Connection not found.",
    );

    call(&host, "connection", json!({"operation": "activate", "id": first})).expect("activate");
    let config = json_file(&home.join("config.json"));
    assert_eq!(config["active_connection"], first);
    assert_eq!(config["model"], "m");

    let second = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Other",
               "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v2", "model": "m"}}),
    )
    .expect("save second")["id"]
        .as_str()
        .unwrap()
        .to_string();

    // delete (destructive #4): `check_flags` rejects a non-boolean first, and a missing boolean reaches the
    // action's own refusal. Either way the profile survives.
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "delete", "id": second, "confirm": "true"}),
        ),
        400,
        "confirm must be true or false.",
    );
    assert!(json_file(&home.join("config.json"))["connections"]
        .get(second.as_str())
        .is_some());
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "delete", "id": second, "confirm": 1}),
        ),
        400,
        "confirm must be true or false.",
    );
    assert_refused(
        call(&host, "connection", json!({"operation": "delete", "id": second})),
        400,
        "Confirm connection removal.",
    );
    assert!(json_file(&home.join("config.json"))["connections"]
        .get(second.as_str())
        .is_some());
    call(
        &host,
        "connection",
        json!({"operation": "delete", "id": second, "confirm": true}),
    )
    .expect("delete");
    assert!(json_file(&home.join("config.json"))["connections"]
        .get(second.as_str())
        .is_none());

    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "delete", "id": first, "confirm": true}),
        ),
        409,
        "Choose another default connection before deleting this one.",
    );
    assert_refused(
        call(&host, "connection", json!({"operation": "save", "name": "No config"})),
        400,
        "Unknown connection setting.",
    );
    assert_refused(
        call(&host, "connection", json!({"operation": "wat"})),
        400,
        "Unknown connection operation.",
    );
}

/// The 0.1.3 connection rules the page hits while saving a hosted service: an address left open is refused rather
/// than stored, Copilot takes no key, Vertex's Claude needs its project/location address, and the saved model list is
/// a state of its own (`connections.validate`/`clean_models`/`mutate`, `connections.clean_models`; upstream's
/// `test_azure.test_azure_openai_gets_the_key_as_a_bearer_token_over_http_and_the_deployment_name` and `test_bedrock.test_a_bedrock_connection_is_named_for_its_service_in_any_region_and_only_on_amazons_host` assert the same refusals).
#[test]
fn connection_refuses_an_open_address_and_keeps_a_saved_model_list() {
    let scratch = Scratch::new("connectionhosted");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());

    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "name": "Azure",
                   "config": {"provider": "openai-responses",
                              "api_base": "https://{resource}.openai.azure.com/openai/v1",
                              "model": "prod-gpt"}}),
        ),
        400,
        "Fill in the region, resource or project in the service's address.",
    );
    assert!(!home.join("config.json").exists(), "a refused save writes no profile");

    // The filled-in address is accepted, and the save answers with `check_required`.
    let saved = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Azure",
               "config": {"provider": "openai-responses",
                          "api_base": "https://contoso-ai.openai.azure.com/openai/v1",
                          "model": "prod-gpt"}}),
    )
    .expect("save azure");
    assert_eq!(saved["check_required"], true);
    let id = saved["id"].as_str().expect("id").to_string();

    // Copilot signs in through its SDK: a key would be a second, unused credential.
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "name": "Copilot", "key": "secret",
                   "config": {"provider": "copilot"}}),
        ),
        400,
        "Use GitHub Copilot sign-in instead of saving an API key.",
    );

    // Claude on Vertex AI only lives at a project/location address.
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "name": "Vertex", "key": "secret",
                   "config": {"provider": "anthropic", "auth": "google",
                              "api_base": "https://aiplatform.googleapis.com/anthropic"}}),
        ),
        400,
        "Claude on Vertex AI is reached at https://aiplatform.googleapis.com/v1/projects/<project>/locations/<location>.",
    );

    // `models`: saving a list keeps it on the profile; saving none removes the key entirely.
    let listed = call(
        &host,
        "connection",
        json!({"operation": "models", "id": id, "models": ["prod-gpt", " prod-gpt ", "", "prod-gpt-4"]}),
    )
    .expect("save models");
    assert_eq!(listed["ok"], true);
    let config = json_file(&home.join("config.json"));
    assert_eq!(
        config["connections"][id.as_str()]["models"],
        json!(["prod-gpt", "prod-gpt-4"])
    );
    assert_refused(
        call(&host, "connection", json!({"operation": "models", "models": ["x"]})),
        400,
        "Choose a connection.",
    );
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "models", "id": id, "models": "one"}),
        ),
        400,
        "models is a list of model IDs.",
    );
    call(
        &host,
        "connection",
        json!({"operation": "models", "id": id, "models": []}),
    )
    .expect("clear models");
    let config = json_file(&home.join("config.json"));
    assert!(
        config["connections"][id.as_str()].get("models").is_none(),
        "saving none removes the key: {config}"
    );

    // A rename keeps a saved list (the profile is not rebuilt from the flat settings alone).
    call(
        &host,
        "connection",
        json!({"operation": "models", "id": id, "models": ["prod-gpt"]}),
    )
    .expect("list again");
    call(
        &host,
        "connection",
        json!({"operation": "save", "id": id, "name": "Azure renamed",
               "config": {"provider": "openai-responses",
                          "api_base": "https://contoso-ai.openai.azure.com/openai/v1",
                          "model": "prod-gpt"}}),
    )
    .expect("rename");
    let config = json_file(&home.join("config.json"));
    assert_eq!(config["connections"][id.as_str()]["name"], "Azure renamed");
    assert_eq!(config["connections"][id.as_str()]["models"], json!(["prod-gpt"]));
}

/// 0.2.2 (`connections.mutate`): Add connection can finish a profile long after the form opened. The preset applies
/// to the current profile, keeping newer edits, including edits to fields the preset supplies.
#[test]
fn connection_preset_merge_preserves_newer_edits_and_applies_untouched_fields() {
    let scratch = Scratch::new("connectionpreset");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    let cfg = json!({"provider": "anthropic", "auth": "api_key", "api_key_env": "TEAM_KEY", "model": "old"});
    let cid = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Work", "config": cfg}),
    )
    .expect("save")["id"]
        .as_str()
        .expect("id")
        .to_string();
    let edited = json!({"provider": "anthropic", "auth": "api_key", "api_key_env": "TEAM_KEY", "model": "new",
                        "context_window": 64000});
    call(
        &host,
        "connection",
        json!({"operation": "save", "id": cid, "name": "Updated", "config": edited}),
    )
    .expect("edit");
    let saved = call(
        &host,
        "connection",
        json!({"operation": "save", "id": cid, "name": "Work", "config": cfg,
               "preset": {"model": "preset"}, "default": true}),
    )
    .expect("finish preset");
    assert_eq!(saved["id"], cid);
    let config = json_file(&home.join("config.json"));
    assert_eq!(
        config["connections"][cid.as_str()],
        json!({"name": "Updated", "config": edited})
    );
    assert_eq!(config["active_connection"], cid);
    assert_eq!(config["model"], "new");
    assert_eq!(config["context_window"], 64000);

    // Fields the person left at the profile's value take the preset's value.
    let applied = call(
        &host,
        "connection",
        json!({"operation": "save", "id": cid, "name": "ignored", "config": edited,
               "preset": {"model": "preset-model", "reasoning_effort": "low"}}),
    )
    .expect("apply preset");
    assert_eq!(applied["id"], cid);
    let config = json_file(&home.join("config.json"));
    assert_eq!(config["connections"][cid.as_str()]["name"], "Updated");
    assert_eq!(config["connections"][cid.as_str()]["config"]["model"], "preset-model");
    assert_eq!(config["connections"][cid.as_str()]["config"]["reasoning_effort"], "low");
    assert_eq!(config["connections"][cid.as_str()]["config"]["context_window"], 64000);

    // A preset without an existing connection or not an object is refused before anything is written.
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "name": "New", "config": cfg, "preset": {"model": "preset"}}),
        ),
        400,
        "Choose an existing connection and a service preset.",
    );
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "id": cid, "name": "Work", "config": edited, "preset": null}),
        ),
        400,
        "Choose an existing connection and a service preset.",
    );
}

/// A preset finishes the profile that was shown; if another window replaced its identity or deleted it, refuse before
/// saving the key (409 changed, 404 deleted, checked before the Copilot-key refusal).
#[test]
fn connection_preset_rejects_a_replaced_or_deleted_target_before_saving_the_key() {
    let _plaintext = PlaintextEnv::new();
    let scratch = Scratch::new("connectionpresetstale");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    let cfg = json!({"provider": "anthropic", "auth": "api_key", "api_key_env": "TEAM_KEY", "model": "old"});
    let cid = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Work", "config": cfg}),
    )
    .expect("save")["id"]
        .as_str()
        .expect("id")
        .to_string();
    let stale = json!({"operation": "save", "id": cid, "name": "Work", "config": cfg, "preset": cfg,
                       "key": "fixture-only-key", "default": true});
    call(
        &host,
        "connection",
        json!({"operation": "save", "id": cid, "name": "Updated",
               "config": {"provider": "anthropic", "auth": "api_key", "api_key_env": "NEW_KEY", "model": "old"}}),
    )
    .expect("replace identity");
    let before = read(&home.join("config.json"));
    assert_refused(
        call(&host, "connection", stale.clone()),
        409,
        "Connection changed. Reopen Models and try again.",
    );
    assert_eq!(read(&home.join("config.json")), before);
    assert!(
        !home.join("auth.json").exists(),
        "the key is not written before the profile check"
    );

    // The stale preset is refused for a different identity with 409 before the Copilot key rule.
    let copilot_cfg = json!({"provider": "copilot", "model": "auto"});
    let copilot = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Copilot", "config": copilot_cfg}),
    )
    .expect("save copilot")["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "id": copilot, "name": "Copilot", "key": "secret",
                   "config": {"provider": "openai-responses", "model": "m"},
                   "preset": {"provider": "copilot"}}),
        ),
        409,
        "Connection changed. Reopen Models and try again.",
    );
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "save", "id": copilot, "name": "Copilot", "key": "secret",
                   "config": copilot_cfg, "preset": {"provider": "copilot"}}),
        ),
        400,
        "Use GitHub Copilot sign-in instead of saving an API key.",
    );
    assert!(!home.join("auth.json").exists());

    call(
        &host,
        "connection",
        json!({"operation": "delete", "id": cid, "confirm": true}),
    )
    .expect("delete");
    assert_refused(call(&host, "connection", stale), 404, "Connection not found.");
    let config = json_file(&home.join("config.json"));
    assert!(config["connections"].get(cid.as_str()).is_none());
    assert!(!home.join("auth.json").exists());
}

// ---------------------------------------------------------------------------------------------------------------
// Missing context / parameters.

#[test]
fn actions_that_need_a_conversation_say_so() {
    let scratch = Scratch::new("context");
    let host = FakeHost::new(scratch.dir("home"));
    for action in ["git", "editor", "open-folder", "save-as", "promote", "terminal"] {
        assert_refused(
            call(&host, action, json!({})),
            409,
            "Open or create a conversation first.",
        );
    }
    let error = failure(call(&host, "git", json!({"session": "nope"})));
    assert_eq!(error.status, 404);
    assert_eq!(error.message, "No such session.");
    // `ApiError` uses the other envelope (`server.ApiError`).
    assert_eq!(error.code, "error");
}

#[test]
fn state_survives_another_server_and_merges_separate_drafts() {
    let scratch = Scratch::new("state-two-servers");
    let home = scratch.dir("home");
    let one = FakeHost::new(home.clone());
    let two = FakeHost::new(home.clone());
    call(
        &one,
        "state",
        json!({"changes": {"freehand.drafts": {"a": "first"}, "freehand.sideWidth": "333"}, "client": "tab", "seq": 1}),
    )
    .expect("first");
    call(
        &two,
        "state",
        json!({"changes": {"freehand.drafts": {"b": "second"}}, "client": "tab", "seq": 2}),
    )
    .expect("second");
    call(
        &one,
        "state",
        json!({"changes": {"freehand.drafts": {"a": "new"}}, "client": "tab", "seq": 3}),
    )
    .expect("third");
    let read_back = ui_state_read(&home).expect("read");
    let drafts: Value = serde_json::from_str(read_back.get("freehand.drafts").expect("drafts")).unwrap();
    assert_eq!(drafts, json!({"a": "new", "b": "second"}), "{read_back:?}");
    assert_eq!(read_back.get("freehand.sideWidth").map(String::as_str), Some("333"));
}

#[test]
fn state_bad_values_are_transactional() {
    let scratch = Scratch::new("state-transaction");
    let host = FakeHost::new(scratch.dir("home"));
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"A": "kept"}}, "client": "tab", "seq": 1}),
    )
    .expect("kept");
    assert_refused(
        call(
            &host,
            "state",
            json!({"changes": {"freehand.drafts": {"A": "bad"}, "theme": 1}, "client": "tab", "seq": 2}),
        ),
        400,
        "UI state is too large or invalid.",
    );
    let read_back = ui_state_read(&host.home()).expect("read");
    let drafts: Value = serde_json::from_str(read_back.get("freehand.drafts").expect("drafts")).unwrap();
    assert_eq!(drafts, json!({"A": "kept"}), "the rejected patch wrote nothing");
}

#[test]
fn an_out_of_order_unload_cannot_replace_a_newer_draft() {
    let scratch = Scratch::new("state-order");
    let host = FakeHost::new(scratch.dir("home"));
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"A": "new"}}, "client": "tab", "seq": 2}),
    )
    .expect("newer");
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"A": "old", "B": "other"}}, "client": "tab", "seq": 1}),
    )
    .expect("older");
    let read_back = ui_state_read(&host.home()).expect("read");
    let drafts: Value = serde_json::from_str(read_back.get("freehand.drafts").expect("drafts")).unwrap();
    assert_eq!(drafts, json!({"A": "new", "B": "other"}), "{read_back:?}");
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"A": null}}, "client": "tab", "seq": 3}),
    )
    .expect("remove");
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"A": "new"}}, "client": "tab", "seq": 2}),
    )
    .expect("stale");
    let read_back = ui_state_read(&host.home()).expect("read");
    let drafts: Value = serde_json::from_str(read_back.get("freehand.drafts").expect("drafts")).unwrap();
    assert_eq!(drafts, json!({"B": "other"}), "{read_back:?}");
}

#[test]
fn advanced_accepts_and_validates_image_max_bytes() {
    let scratch = Scratch::new("image-max-bytes");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    call(&host, "advanced", json!({"values": {"image_max_bytes": 1024}})).expect("minimum");
    assert_eq!(json_file(&home.join("config.json"))["image_max_bytes"], 1024);
    call(&host, "advanced", json!({"values": {"image_max_bytes": 4_000_000}})).expect("maximum");
    for bad in [json!(1023), json!(4_000_001), json!("1024"), json!(1024.5), json!(true)] {
        assert_refused(
            call(&host, "advanced", json!({"values": {"image_max_bytes": bad}})),
            400,
            "Invalid image byte limit.",
        );
    }
    call(
        &host,
        "advanced",
        json!({"values": {"model_options": {"gpt-6.1-sol": {"image_max_bytes": 200_000}}}}),
    )
    .expect("per-model image limit");
    assert_refused(
        call(
            &host,
            "advanced",
            json!({"values": {"model_options": {"gpt-6.1-sol": {"image_max_bytes": 10}}}}),
        ),
        400,
        "Invalid image byte limit.",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// 0.2.0: `workbench.windows_editor_command`, and the model a connection picks from the grouped picker.

#[test]
fn a_windows_editor_command_refuses_what_cmd_cannot_take_and_keeps_goto_for_files() {
    use freehand_workbench::workbench::post::windows_editor_argv;

    // A `.cmd` editor (`code.cmd` on Windows) cannot carry `%` or a quote: the name is refused, not mangled.
    for bad in ["100%.txt", "a\"b.txt"] {
        let error =
            failure(windows_editor_argv("C:\\bin\\code.cmd", "code", Path::new(bad), Some(3)).map(|_| Value::Null));
        assert_eq!(error.status, 415, "{bad}");
        assert_eq!(
            error.message,
            "This name cannot be passed to the editor on Windows. Use Copy path instead."
        );
    }
    // An ordinary path goes through with `--goto path:line`, the line never below one.
    assert_eq!(
        windows_editor_argv("C:\\bin\\code.cmd", "code", Path::new("src\\a.rs"), Some(0)).unwrap(),
        vec![
            "C:\\bin\\code.cmd".to_string(),
            "--goto".to_string(),
            "src\\a.rs:1".to_string()
        ]
    );
    // With no line — a folder, or `zed` — there is no `--goto`.
    assert_eq!(
        windows_editor_argv("C:\\bin\\code.cmd", "code", Path::new("src"), None).unwrap(),
        vec!["C:\\bin\\code.cmd".to_string(), "src".to_string()]
    );
    assert_eq!(
        windows_editor_argv("C:\\bin\\zed.cmd", "zed", Path::new("a.rs"), Some(7)).unwrap(),
        vec!["C:\\bin\\zed.cmd".to_string(), "a.rs".to_string()],
        "zed has no --goto form here"
    );
    // An `.exe` editor is started directly, so `%` in the name is harmless and the line is kept.
    assert_eq!(
        windows_editor_argv("C:\\bin\\code.exe", "code", Path::new("100%.txt"), Some(5)).unwrap(),
        vec![
            "C:\\bin\\code.exe".to_string(),
            "--goto".to_string(),
            "100%.txt:5".to_string()
        ]
    );
}

#[test]
fn a_model_pick_from_the_grouped_picker_accepts_up_to_a_thousand_characters() {
    let scratch = Scratch::new("picker-model");
    let home = scratch.dir("home");
    let mut host = FakeHost::new(home.clone());
    host.models_ok = true;
    let saved = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "C1",
               "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v1"}}),
    )
    .expect("save a connection with no default model");
    let id = saved["id"].as_str().expect("id").to_string();

    // `connections.mutate` (0.2.0): the model goes through `clean_models`, so a long ID is accepted where the old
    // 200-character rule refused it.
    let long = "m".repeat(400);
    call(
        &host,
        "connection",
        json!({"operation": "activate", "id": id, "model": long}),
    )
    .expect("a 400-character model ID");
    let stored = freehand_workbench::workbench::read_settings(&home).expect("read the settings");
    let model = stored["connections"][id.as_str()]["config"]["model"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(model.chars().count(), 400);

    // A value that is not one model ID — empty, blank, or a control character — is still refused with the new
    // sentence.
    for bad in [json!(""), json!("   "), json!("a\nb"), json!(7)] {
        assert_refused(
            call(
                &host,
                "connection",
                json!({"operation": "activate", "id": id, "model": bad}),
            ),
            400,
            "Choose a model (1–1000 characters).",
        );
    }
}

#[test]
fn connection_icon_is_optional_and_survives_profile_edits() {
    let scratch = Scratch::new("connection-icon");
    let home = scratch.dir("home");
    let host = FakeHost::new(home.clone());
    let saved = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Work",
               "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v1", "model": "m"}}),
    )
    .expect("save connection");
    let cid = saved["id"].as_str().expect("id").to_string();
    let before = read(&home.join("config.json"));
    let icon = json!({"text": "LP", "color": "#7744ee"});
    for invalid in [
        json!("other"),
        json!([]),
        json!({}),
        json!({"text": "LP", "color": "url(example)"}),
        json!({"text": "ABC", "color": "#7744ee"}),
        json!({"text": "\n", "color": "#7744ee"}),
        json!({"text": 1, "color": "#7744ee"}),
        json!({"text": "LP", "color": "#7744ee", "other": 1}),
    ] {
        assert_refused(
            call(
                &host,
                "connection",
                json!({"operation": "icon", "id": cid, "icon": invalid}),
            ),
            400,
            "Choose one or two characters and a background color.",
        );
    }
    assert_eq!(read(&home.join("config.json")), before, "refused icons change nothing");
    assert_refused(
        call(&host, "connection", json!({"operation": "icon", "id": cid})),
        400,
        "Choose one or two characters and a background color.",
    );
    assert_refused(
        call(&host, "connection", json!({"operation": "icon", "icon": icon})),
        400,
        "Choose a connection.",
    );
    assert_refused(
        call(
            &host,
            "connection",
            json!({"operation": "icon", "id": "missing", "icon": icon}),
        ),
        404,
        "Connection not found.",
    );

    let reply = call(
        &host,
        "connection",
        json!({"operation": "icon", "id": cid, "icon": icon}),
    )
    .expect("set icon");
    assert_eq!(reply, json!({"id": cid, "ok": true, "check_required": false}));
    let mut expected = json_file(&home.join("config.json"));
    assert_eq!(expected["connections"][cid.as_str()]["icon"], icon);

    // A rename keeps the badge: it is not part of the connection's identity.
    call(
        &host,
        "connection",
        json!({"operation": "save", "id": cid, "name": "Renamed",
               "config": {"provider": "openai-chat", "api_base": "https://api.example.com/v1", "model": "m"}}),
    )
    .expect("rename connection");
    expected = json_file(&home.join("config.json"));
    assert_eq!(expected["connections"][cid.as_str()]["name"], "Renamed");
    assert_eq!(expected["connections"][cid.as_str()]["icon"], icon);

    call(
        &host,
        "connection",
        json!({"operation": "icon", "id": cid, "icon": null}),
    )
    .expect("clear icon");
    let cleared = json_file(&home.join("config.json"));
    assert!(
        cleared["connections"][cid.as_str()].get("icon").is_none(),
        "a null icon removes the key: {cleared}"
    );
}

#[test]
fn state_freehand_drafts_evicts_the_oldest_in_key_order() {
    let scratch = Scratch::new("state-drafts-order");
    let host = FakeHost::new(scratch.dir("home"));
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"a": "first"}}, "client": "tab", "seq": 1}),
    )
    .expect("a");
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"b": "second"}}, "client": "tab", "seq": 2}),
    )
    .expect("b");
    call(
        &host,
        "state",
        json!({"changes": {"freehand.drafts": {"a": "updated"}}, "client": "tab", "seq": 3}),
    )
    .expect("update a");
    let read_back = ui_state_read(&host.home()).expect("read");
    let raw = read_back.get("freehand.drafts").expect("drafts").clone();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed, json!({"b": "second", "a": "updated"}), "{raw}");
    let at_b = raw.find("\"b\"").expect("b in raw json");
    let at_a = raw.find("\"a\"").expect("a in raw json");
    assert!(
        at_b < at_a,
        "an updated draft moves to the end so the browser's oldest-first eviction keeps it: {raw}"
    );
}

#[test]
fn advanced_refuses_a_malformed_compaction_object_and_keeps_the_config() {
    let scratch = Scratch::new("compaction");
    let home = scratch.dir("home");
    let original = "{\"model\": \"old\", \"keep\": 1}\n";
    write(&home.join("config.json"), original);
    let host = FakeHost::new(home.clone());
    for bad in [
        json!({"enabled": "yes"}),
        json!({"threshold_tokens": -5}),
        json!({"unknown": true}),
        json!({"model_overrides": {"no-slash": {"reserve_tokens": 1}}}),
        json!([1, 2]),
    ] {
        let refused = call(&host, "advanced", json!({"values": {"compaction": bad}}))
            .expect_err("a malformed compaction setting is refused");
        assert_eq!(refused.status, 400, "{refused:?}");
        assert!(
            refused.message.starts_with("Invalid compaction setting: "),
            "{refused:?}"
        );
        assert_eq!(read(&home.join("config.json")), original, "the config is unchanged");
    }
    call(
        &host,
        "advanced",
        json!({"values": {"compaction": {
            "enabled": true,
            "threshold_tokens": 40000,
            "model_overrides": {"openai/gpt": {"reserve_tokens": 2000}}
        }}}),
    )
    .expect("a valid compaction setting is saved");
    let saved = json_file(&home.join("config.json"));
    assert_eq!(saved["compaction"]["threshold_tokens"], 40000);
    assert_eq!(saved["model"], "old");
    assert_eq!(saved["keep"], 1);

    // The connection save path shares the validator and must refuse the same object too.
    let before = read(&home.join("config.json"));
    let refused = call(
        &host,
        "connection",
        json!({"operation": "save", "name": "Bad", "config": {"compaction": {"enabled": "yes"}}}),
    )
    .expect_err("a connection with malformed compaction is refused");
    assert_eq!(refused.status, 400, "{refused:?}");
    assert_eq!(read(&home.join("config.json")), before);
}
