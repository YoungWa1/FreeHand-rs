//! Unit tests for `Hub::remove` / `Hub::load_controller` interleavings (F5).
//!
//! Loaded from `hub.rs` via `#[cfg(test)] #[path = "hub_remove_tests.rs"] mod remove_tests;` so the production file
//! stays under the IT-13 size limit while the tests can still use the private registry helpers and `test_hooks`.

use super::*;
use crate::control::RouteError;
use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

const SID: &str = "20261204-120000-abc123";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    sessions: PathBuf,
    dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("freehand-hub-remove-{}", Hub::token()));
        let workspace = root.join("workspace");
        let sessions = root.join("sessions");
        let home = root.join("home");
        let web = root.join("web");
        let dir = sessions.join(SID);
        for folder in [
            &root,
            &workspace,
            &sessions,
            &home,
            &home.join("trash"),
            &web,
            &dir,
            &dir.join("log"),
            &dir.join(".state"),
        ] {
            fs::create_dir_all(folder).expect("temp dir");
        }
        fs::write(root.join("settings.json"), br#"{"web_theme":"dark"}"#).expect("settings");
        let config = ServerConfig {
            web_dir: Some(web),
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(47831);
        hub.settings_path = Some(root.join("settings.json"));
        hub.sessions_root = Some(sessions.clone());
        hub.freehand_home = Some(home.clone());
        hub.auth_json = Some(home.join("auth.json"));
        let cwd = workspace.to_string_lossy().into_owned();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "cwd": cwd,
                "project": cwd,
                "created": "2026-12-04T12:00:00+0800",
                "interactive": true,
                "title": "Saved session",
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "reasoning_effort": "high",
                "context_window": 500000,
                "progress_updates": true,
                "next_question": false,
            }))
            .expect("config"),
        )
        .expect("config.json");
        Self {
            hub: Arc::new(hub),
            root,
            sessions,
            dir,
        }
    }

    fn trash_dir(&self) -> PathBuf {
        self.root.join("home").join("trash")
    }

    fn trashed(&self) -> PathBuf {
        self.trash_dir().join(SID)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The trash blocker in the failure test is a file; `remove_dir_all` removes it with the tree.
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn assert_not_found(error: RouteError) {
    match error {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(payload, json!({ "error": "No such session.", "code": "error" }));
        }
        RouteError::Settings { message } => panic!("expected 404, got a settings error: {message}"),
    }
}

/// A loader that already passed its first `session.json` check and built its candidate (the old code checked
/// before the move, built, and inserted after `remove` had evicted) must answer 404 once the folder has moved,
/// and must leave the registry empty. The hook pauses exactly between the build and the insert.
#[test]
fn a_stale_load_cannot_register_a_controller_after_the_folder_was_moved() {
    let fixture = Fixture::new();
    let (built_tx, built_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let first = Arc::new(AtomicBool::new(true));
    {
        let mut hooks = fixture.hub.test_hooks.lock().unwrap_or_else(PoisonError::into_inner);
        let first = Arc::clone(&first);
        hooks.load_after_build = Some(Arc::new(move || {
            // Only the racing loader pauses; `remove`'s own lookup and the later assertions run through.
            if first.swap(false, Ordering::SeqCst) {
                built_tx.send(()).expect("signal build");
                release_rx
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .recv()
                    .expect("wait for the delete");
            }
        }));
    }
    let loader = {
        let hub = Arc::clone(&fixture.hub);
        std::thread::spawn(move || hub.controller(SID))
    };
    built_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the loader built its candidate and is paused before inserting");
    assert!(
        fixture.dir.join("session.json").is_file(),
        "the folder is still in place when the delete starts"
    );

    fixture.hub.remove(SID).expect("delete succeeds");
    assert!(!fixture.dir.exists(), "the folder left the sessions root");
    assert!(fixture.trashed().join("session.json").is_file(), "it is under trash/");
    assert!(fixture.hub.registered(SID).is_none(), "the old controller was evicted");
    assert_eq!(fixture.hub.controller_count(), 0);

    release_tx.send(()).expect("release the stale load");
    let result = loader.join().expect("loader thread");
    assert_not_found(result.expect_err("the stale candidate must be refused"));
    assert!(
        fixture.hub.registered(SID).is_none(),
        "the stale candidate was not inserted into the registry"
    );
    assert_eq!(fixture.hub.controller_count(), 0);
    assert!(
        !fixture.sessions.join(SID).exists(),
        "no registration recreated the moved folder"
    );
    assert_not_found(fixture.hub.controller(SID).expect_err("a later lookup is 404 too"));
}

/// While the delete is between its registry claim and the folder move, the tombstone must refuse a loader
/// even though `session.json` is still on disk, and a second delete must not race the first one's move.
#[test]
fn an_in_progress_delete_blocks_loaders_and_a_second_delete() {
    let fixture = Fixture::new();
    let (claimed_tx, claimed_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    {
        let mut hooks = fixture.hub.test_hooks.lock().unwrap_or_else(PoisonError::into_inner);
        hooks.delete_after_claim = Some(Arc::new(move || {
            claimed_tx.send(()).expect("signal claim");
            release_rx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv()
                .expect("wait before moving");
        }));
    }
    let remover = {
        let hub = Arc::clone(&fixture.hub);
        std::thread::spawn(move || hub.remove(SID))
    };
    claimed_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the first delete claimed the id");
    assert!(
        fixture.dir.join("session.json").is_file(),
        "the folder has not moved yet while the delete is paused"
    );
    assert!(
        fixture.hub.registered(SID).is_none(),
        "the tombstone hides the old controller"
    );
    assert_eq!(fixture.hub.controller_count(), 0);

    // The loader passes its initial is_file check and builds, then the atomic install sees the tombstone.
    assert_not_found(
        fixture
            .hub
            .controller(SID)
            .expect_err("a load during the delete is 404"),
    );
    assert!(
        fixture.hub.registered(SID).is_none(),
        "the tombstone was not overwritten"
    );
    assert_eq!(fixture.hub.controller_count(), 0);

    // A second delete sees the same claim and is refused before it can touch the folder.
    assert_not_found(
        fixture
            .hub
            .remove(SID)
            .expect_err("a second delete during the first is 404"),
    );
    assert!(
        fixture.dir.join("session.json").is_file(),
        "the second delete moved nothing"
    );

    release_tx.send(()).expect("release the first delete");
    remover
        .join()
        .expect("remover thread")
        .expect("the first delete succeeds");
    assert!(!fixture.dir.exists(), "the folder left the sessions root");
    assert!(fixture.trashed().join("session.json").is_file(), "it is under trash/");
    assert_eq!(
        fs::read_dir(fixture.trash_dir()).expect("trash").count(),
        1,
        "exactly one trash entry: the folder moved once"
    );
    assert!(fixture.hub.registered(SID).is_none());
    assert_eq!(fixture.hub.controller_count(), 0);
    assert_not_found(
        fixture
            .hub
            .controller(SID)
            .expect_err("after the delete the session stays gone"),
    );
}

/// A failed move must not leave a tombstone behind, and it must not tell the page the session was deleted (R8):
/// the folder is still on disk, so the controller stays open and registered, and no `deleted` event is emitted.
#[test]
fn a_failed_move_keeps_the_controller_open_and_releases_the_claim() {
    let fixture = Fixture::new();
    let original = fixture.hub.controller(SID).expect("controller");
    assert_eq!(fixture.hub.controller_count(), 1);
    // A plain file where `trash/` belongs makes `trash_under`'s `create_dir_all(parent)` fail before the move.
    fs::remove_dir_all(fixture.trash_dir()).expect("remove the empty trash dir");
    fs::write(fixture.trash_dir(), b"not a directory").expect("blocking file");

    let error = fixture.hub.remove(SID).expect_err("the move fails");
    match error {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(payload["code"], "error");
        }
        other => panic!("expected the 500 envelope, got {other:?}"),
    }
    assert!(!original.closed(), "a failed move must not close the controller");
    let mut events = original.subscribe(Some(0));
    let types: Vec<String> = events
        .take_missed()
        .iter()
        .filter_map(|event| event.get("type").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert!(
        !types.contains(&"deleted".to_string()),
        "a failed move must not tell the page the session was deleted: {types:?}"
    );
    assert!(
        fixture.dir.join("session.json").is_file(),
        "the source folder is still on disk"
    );
    assert!(
        fixture.hub.registered(SID).is_some(),
        "the controller stays registered after a failed move"
    );
    assert_eq!(fixture.hub.controller_count(), 1);
    assert!(!fixture.trashed().exists(), "nothing was moved into trash");

    let again = fixture
        .hub
        .controller(SID)
        .expect("the intact folder still answers after the failed move");
    assert!(
        Arc::ptr_eq(&original, &again),
        "the lookup returns the same, still-open controller"
    );
    assert!(!again.closed(), "the controller is open");
    assert_eq!(fixture.hub.controller_count(), 1);
}

/// Structural check of the atomic install rule: a tombstone refuses a candidate even while the folder is still
/// on disk, and an absent folder refuses it even when no tombstone is present. Nothing is inserted either way.
#[test]
fn install_loaded_refuses_tombstones_and_vanished_folders_without_inserting() {
    let fixture = Fixture::new();
    let candidate = Arc::new(fixture.hub.make_controller(fixture.dir.clone(), &fixture.hub.cwd));
    let mut controllers: HashMap<String, Option<Arc<Controller>>> = HashMap::new();
    controllers.insert(SID.to_string(), None);
    assert_not_found(
        Hub::install_loaded(&mut controllers, SID, &fixture.dir, Arc::clone(&candidate))
            .expect_err("a tombstone refuses a load while the folder is still present"),
    );
    assert!(
        matches!(controllers.get(SID), Some(None)),
        "the tombstone stays in place"
    );
    assert_eq!(controllers.len(), 1);

    let mut controllers: HashMap<String, Option<Arc<Controller>>> = HashMap::new();
    let moved = fixture.root.join("moved-away");
    fs::rename(&fixture.dir, &moved).expect("simulate the folder move");
    assert_not_found(
        Hub::install_loaded(&mut controllers, SID, &fixture.dir, candidate)
            .expect_err("a candidate built before the move is refused after it"),
    );
    assert!(controllers.is_empty(), "the stale candidate was not inserted");
    fs::rename(&moved, &fixture.dir).expect("restore for cleanup");
}

/// Eviction must spare a controller a request is still holding (`strong_count > 1`) and only remove a truly idle
/// one (`strong_count == 1`): otherwise a request that got the `Arc` from the registry but has not entered `send`
/// yet would start a turn on an orphaned instance with its own event log, while a second controller replaces it.
#[test]
fn eviction_spares_a_held_controller_and_evicts_idle_ones() {
    let fixture = Fixture::new();
    let cwd = fixture.hub.cwd.clone();
    let mut controllers: HashMap<String, Option<Arc<Controller>>> = HashMap::new();
    for id in ["held", "idle"] {
        controllers.insert(
            id.to_string(),
            Some(Arc::new(fixture.hub.make_controller(fixture.dir.clone(), &cwd))),
        );
    }
    let held = controllers.get("held").expect("entry").clone().expect("controller");
    crate::hub_evict::evict_idle_controllers_above(&mut controllers, "keep", 1);
    assert!(
        controllers.contains_key("held"),
        "a controller another caller holds must not be evicted"
    );
    assert!(
        !controllers.contains_key("idle"),
        "an idle controller with no other reference is evicted"
    );
    drop(held);
    controllers.insert(
        "fresh".to_string(),
        Some(Arc::new(fixture.hub.make_controller(fixture.dir.clone(), &cwd))),
    );
    crate::hub_evict::evict_idle_controllers_above(&mut controllers, "fresh", 1);
    assert!(
        !controllers.contains_key("held"),
        "once dropped it is idle and evictable"
    );
    assert!(controllers.contains_key("fresh"), "the kept session is never evicted");
    assert_eq!(controllers.len(), 1);
}

/// The eviction loop removes as many idle controllers as needed to get back under the ceiling, not just one.
#[test]
fn eviction_loops_down_to_the_ceiling() {
    let fixture = Fixture::new();
    let cwd = fixture.hub.cwd.clone();
    let mut controllers: HashMap<String, Option<Arc<Controller>>> = HashMap::new();
    for id in ["keep", "a", "b", "c"] {
        controllers.insert(
            id.to_string(),
            Some(Arc::new(fixture.hub.make_controller(fixture.dir.clone(), &cwd))),
        );
    }
    crate::hub_evict::evict_idle_controllers_above(&mut controllers, "keep", 2);
    assert_eq!(controllers.len(), 2);
    assert!(controllers.contains_key("keep"));
    // And a registry of only tombstones stops instead of spinning.
    let mut tombstones: HashMap<String, Option<Arc<Controller>>> = HashMap::new();
    for id in ["t1", "t2", "t3"] {
        tombstones.insert(id.to_string(), None);
    }
    crate::hub_evict::evict_idle_controllers_above(&mut tombstones, "keep", 1);
    assert_eq!(tombstones.len(), 3);
}

/// A running `!command` shell refuses delete and rewind with a 409 before touching the session's files or registry.
#[test]
fn a_running_shell_blocks_delete_and_rewind() {
    let fixture = Fixture::new();
    let controller = fixture.hub.controller(SID).expect("controller");
    let owner = controller.dir().to_string_lossy().into_owned();
    let guard = crate::shells::claim(&owner).expect("claim the shell");
    match fixture.hub.remove(SID).expect_err("delete refuses while a shell runs") {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(payload["code"], "error");
            assert!(
                payload["error"].as_str().unwrap_or_default().contains("shell"),
                "the refusal names the running shell: {payload}"
            );
        }
        other => panic!("expected a 409 envelope, got {other:?}"),
    }
    match controller
        .rewind(None, 0, "conversation", false)
        .expect_err("rewind refuses while a shell runs")
    {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(payload["code"], "refused");
            assert!(
                payload["error"].as_str().unwrap_or_default().contains("shell"),
                "the refusal names the running shell: {payload}"
            );
        }
        other => panic!("expected a 409 refused envelope, got {other:?}"),
    }
    assert!(fixture.hub.registered(SID).is_some(), "the session stays registered");
    assert!(fixture.dir.join("session.json").is_file(), "the folder was not moved");
    drop(guard);
    // Once the shell ended the guard no longer refuses: rewind reaches its own validation (no such message).
    match controller.rewind(None, 0, "conversation", false) {
        Err(RouteError::Api { payload, .. }) => {
            assert!(!payload["error"].as_str().unwrap_or_default().contains("shell"));
        }
        other => panic!("expected the ordinary rewind refusal, got {other:?}"),
    }
}
