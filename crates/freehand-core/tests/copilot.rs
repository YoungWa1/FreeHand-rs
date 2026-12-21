//! Behaviour tests for `freehand_core::copilot`, the port of upstream `runtime/copilot.py`.
//!
//! The transport is exercised against a real adapter only (the fake adapters were removed with the Python cleanup,
//! docs/18 L-87): `FREEHAND_COPILOT_PYTHON` must name an interpreter that imports `copilot` and
//! `freehand.copilot_bridge`. Without one the integration tests skip (or fail under FREEHAND_REQUIRE_DEPS=1). The
//! absent-runtime and cache branches below need no interpreter; nothing here touches the network.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Map, Value};

use freehand_core::copilot::{self, Bridge, CopilotError, INSTALL};

/// Environment mutation and the process-wide `available()` cache are shared by every test in this binary.
static SERIAL: Mutex<()> = Mutex::new(());
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A self-removing temporary directory (no external `tempfile` dependency in this crate).
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fh-copilot-{tag}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temporary directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Set (or remove) one process environment variable and restore it when the guard drops.
struct EnvGuard {
    key: String,
    previous: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &str, value: impl Into<OsString>) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value.into());
        Self {
            key: key.to_string(),
            previous,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(&self.key, value),
            None => std::env::remove_var(&self.key),
        }
    }
}

fn one_shot(
    bridge: &mut Bridge,
    operation: &str,
    data: Option<&Map<String, Value>>,
    timeout: Duration,
) -> Result<Value, CopilotError> {
    bridge.request(operation, data, timeout, None, None)
}

// ---------------------------------------------------------------------------------------------------------------------
// available() and metadata
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn without_interpreter_the_transport_reports_install() {
    let _serial = serial();
    let home = TempDir::new("no-interpreter");
    // Pin the interpreter to a missing file: an explicit (missing) `FREEHAND_COPILOT_PYTHON` beats the
    // automatically discovered `freehand-copilot-bridge` / installed Copilot CLI runtime, so this is the
    // "no runtime here" state even on a machine where Copilot is installed.
    let _python = EnvGuard::set(
        copilot::ENV_PYTHON,
        home.path().join("no-such-python.exe").into_os_string(),
    );
    copilot::set_available_cache(None);

    assert!(!copilot::probe_available());
    assert!(!copilot::available_refresh());
    assert!(!copilot::available());

    // Even a status file that says "signed in" cannot make ready() true without the runtime.
    copilot::remember(
        home.path(),
        &Map::from_iter([("authenticated".to_string(), json!(true))]),
    );
    assert!(!copilot::ready(home.path()));

    let mut bridge = Bridge::new(home.path().to_path_buf());
    let error = one_shot(&mut bridge, "status", None, Duration::from_secs(1)).unwrap_err();
    assert_eq!(error.message, INSTALL);
    assert_eq!(error.status, 400);

    let error = copilot::invoke(home.path(), "status", None, Duration::from_secs(1)).unwrap_err();
    assert_eq!(error.message, INSTALL);
    assert_eq!(error.status, 400);
}

#[test]
fn a_missing_interpreter_file_is_not_available() {
    let _serial = serial();
    let dir = TempDir::new("missing-python");
    let _python = EnvGuard::set(copilot::ENV_PYTHON, dir.path().join("python.exe").into_os_string());
    copilot::set_available_cache(None);
    assert!(!copilot::probe_available());
    assert!(!copilot::available_refresh());
}

#[test]
fn remember_writes_only_display_metadata_and_leaves_no_temp_file() {
    let _serial = serial();
    let dir = TempDir::new("remember");
    let home = dir.path().join("home");
    let status = Map::from_iter([
        ("authenticated".to_string(), json!(true)),
        ("login".to_string(), json!("octocat")),
        ("token".to_string(), json!("ghu_secret")),
    ]);
    copilot::remember(&home, &status);

    let text = fs::read_to_string(home.join(copilot::STATUS_FILE)).expect("status file");
    let parsed: Value = serde_json::from_str(&text).expect("valid json");
    let object = parsed.as_object().expect("object");
    assert_eq!(object.len(), 2, "only authenticated and login may be persisted: {text}");
    assert_eq!(object.get("authenticated"), Some(&json!(true)));
    assert_eq!(object.get("login"), Some(&json!("octocat")));
    assert!(!text.contains("secret"));

    let leftovers: Vec<_> = fs::read_dir(&home)
        .expect("home")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left behind: {leftovers:?}");

    // Python truthiness: `authenticated: 1` is true, `login: 0` is empty.
    copilot::remember(
        &home,
        &Map::from_iter([("authenticated".to_string(), json!(1)), ("login".to_string(), json!(0))]),
    );
    let status = copilot::cached_status(&home);
    assert_eq!(status.get("authenticated"), Some(&json!(true)));
    assert_eq!(status.get("login"), Some(&json!("")));
}

#[test]
fn cached_status_ignores_non_objects_and_bad_json() {
    let _serial = serial();
    let dir = TempDir::new("cached-status");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).expect("home");
    assert!(copilot::cached_status(&home).is_empty(), "missing file");

    fs::write(home.join(copilot::STATUS_FILE), "[1, 2, 3]").expect("write");
    assert!(copilot::cached_status(&home).is_empty(), "array is not a dict");

    fs::write(home.join(copilot::STATUS_FILE), "not json").expect("write");
    assert!(copilot::cached_status(&home).is_empty(), "bad json");

    fs::write(
        home.join(copilot::STATUS_FILE),
        r#"{"authenticated": true, "login": "octocat"}"#,
    )
    .expect("write");
    let status = copilot::cached_status(&home);
    assert_eq!(status.get("authenticated"), Some(&json!(true)));
    assert_eq!(status.get("login"), Some(&json!("octocat")));
}

// ---------------------------------------------------------------------------------------------------------------------
// Real Copilot integration: the official Copilot SDK adapter (`freehand.copilot_bridge`) through the interpreter
// named by `FREEHAND_COPILOT_PYTHON`. There is no fake adapter: without a real interpreter + SDK these tests skip.
// ---------------------------------------------------------------------------------------------------------------------

fn skip_without_dependency(test: &str, reason: &str) {
    // One policy for every optional dependency (F97): skip loudly by default, fail when FREEHAND_REQUIRE_DEPS=1
    // asks for a run where every test really executes.
    if std::env::var_os("FREEHAND_REQUIRE_DEPS").is_some() {
        panic!("{test}: {reason} (FREEHAND_REQUIRE_DEPS is set)");
    }
    eprintln!("SKIP {test}: {reason}");
}

/// The interpreter that provides the real Copilot adapter (`copilot` SDK + `freehand.copilot_bridge`):
/// `FREEHAND_COPILOT_PYTHON`, or `FREEHAND_TEST_PYTHON` / `FREEHAND_PYTHON` when one of those probes true.
fn real_python_or_skip(test: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for key in ["FREEHAND_COPILOT_PYTHON", "FREEHAND_TEST_PYTHON", "FREEHAND_PYTHON"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            if path.is_file() && !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    if candidates.is_empty() {
        skip_without_dependency(
            test,
            "no real Copilot interpreter (set FREEHAND_COPILOT_PYTHON to the Python with freehand-ai[copilot])",
        );
        return None;
    }
    for candidate in candidates {
        let restore = EnvGuard::set(copilot::ENV_PYTHON, candidate.as_os_str().to_os_string());
        copilot::set_available_cache(None);
        let available = copilot::available_refresh();
        drop(restore);
        if available {
            return Some(candidate);
        }
    }
    skip_without_dependency(
        test,
        "no candidate interpreter can import copilot, freehand.copilot_bridge",
    );
    None
}

#[test]
fn available_requires_both_imports_to_succeed() {
    let _serial = serial();
    let Some(python) = real_python_or_skip("available_requires_both_imports_to_succeed") else {
        return;
    };
    let _python = EnvGuard::set(copilot::ENV_PYTHON, python.as_os_str().to_os_string());
    copilot::set_available_cache(None);
    assert!(
        copilot::available_refresh(),
        "the configured interpreter must import copilot, freehand.copilot_bridge"
    );
    assert!(copilot::available(), "the probe result is cached");
}

#[test]
fn ready_needs_availability_and_auth() {
    let _serial = serial();
    let Some(python) = real_python_or_skip("ready_needs_availability_and_auth") else {
        return;
    };
    let _python = EnvGuard::set(copilot::ENV_PYTHON, python.as_os_str().to_os_string());
    copilot::set_available_cache(None);
    if !copilot::available_refresh() {
        skip_without_dependency(
            "ready_needs_availability_and_auth",
            "the interpreter cannot import the adapter",
        );
        return;
    }
    let dir = TempDir::new("ready");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).expect("home");
    assert!(!copilot::ready(&home), "no cached status and no token");
    copilot::remember(&home, &Map::from_iter([("authenticated".to_string(), json!(true))]));
    assert!(copilot::ready(&home), "authenticated status file");
    fs::remove_file(home.join(copilot::STATUS_FILE)).expect("remove");
    let _token = EnvGuard::set("GH_TOKEN", "ghu_token");
    assert!(copilot::ready(&home), "an environment token counts");
    std::env::remove_var("GH_TOKEN");
}

#[test]
fn real_status_and_models_through_the_official_adapter() {
    let _serial = serial();
    let Some(python) = real_python_or_skip("real_status_and_models_through_the_official_adapter") else {
        return;
    };
    let _python = EnvGuard::set(copilot::ENV_PYTHON, python.as_os_str().to_os_string());
    copilot::set_available_cache(None);
    if !copilot::available_refresh() {
        skip_without_dependency(
            "real_status_and_models_through_the_official_adapter",
            "the probe failed",
        );
        return;
    }
    let dir = TempDir::new("real-status");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let mut bridge = Bridge::new(home.clone());
    let status = bridge
        .request("status", None, Duration::from_secs(60), None, None)
        .expect("the real adapter must answer status");
    assert!(
        status.get("authenticated").is_some(),
        "status must report `authenticated`: {status}"
    );
    if status.get("authenticated") != Some(&json!(true)) {
        skip_without_dependency(
            "real_status_and_models_through_the_official_adapter",
            "the runtime is not signed in",
        );
        return;
    }
    let models = bridge
        .request("models", None, Duration::from_secs(60), None, None)
        .expect("the real adapter must answer models");
    let rows = models
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        !rows.is_empty(),
        "a signed-in Copilot runtime lists at least one model: {models}"
    );
    drop(bridge);
    let status = copilot::invoke(&home, "status", None, Duration::from_secs(60)).expect("invoke status");
    assert_eq!(status.get("authenticated"), Some(&json!(true)));
}
