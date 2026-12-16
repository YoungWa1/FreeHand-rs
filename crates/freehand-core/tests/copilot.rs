//! Behaviour tests for `freehand_core::copilot`, the port of upstream `runtime/copilot.py`.
//!
//! The transport is tested against a fake adapter (`tests/fixtures/fake_copilot_bridge.py`) instead of the official
//! Copilot SDK: no test may reach a real service, and the SDK cannot be installed here.
//!
//! Two ways to drive the fake adapter are used:
//!
//! * **Production path** — the fixture is copied into a throw-away `freehand` package, `FREEHAND_COPILOT_PYTHON` is
//!   pointed at a disposable interpreter whose path config includes that package, and [`copilot::available()`] must
//!   really probe it. This exercises the interpreter probe, `-u -m freehand.copilot_bridge`, and the child protocol.
//! * **Injected path** — `Bridge::with_command_for_test` runs the fixture as a plain script. Used for failure modes
//!   that would otherwise need one package per test.
//!
//! The disposable interpreter is built from the embeddable Python shipped on this audit machine
//! (`E:\Agent\.py-embed`): its `._pth` file ignores `PYTHONPATH`, so the test copies `python.exe` and the DLLs into a
//! temporary directory and writes a `pythonXY._pth` that lists the real stdlib, the real install directory and the
//! fake package. If no base interpreter can be found at all, the tests that need one print `SKIP` and return; the
//! interpreter-free branches still run. Nothing here touches the network.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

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

    fn remove(key: &str) -> Self {
        let previous = std::env::var_os(key);
        std::env::remove_var(key);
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

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake_copilot_bridge.py")
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        for candidate in [directory.join(name), directory.join(format!("{name}.exe"))] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The base interpreter: overridable with `FREEHAND_TEST_PYTHON`; on the audit machine only the bundled embeddable
/// distribution is installed.
fn find_base_python() -> Option<PathBuf> {
    for key in ["FREEHAND_TEST_PYTHON", "FREEHAND_TEST_PYTHON_BASE"] {
        if let Some(value) = std::env::var_os(key) {
            let candidate = PathBuf::from(value);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(found) = find_on_path("python").or_else(|| find_on_path("python3")) {
        return Some(found);
    }
    let bundled = PathBuf::from(r"E:\Agent\.py-embed\python.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    None
}

fn write_fake_package(root: &Path) -> Option<()> {
    fs::create_dir_all(root.join("copilot")).ok()?;
    fs::create_dir_all(root.join("freehand")).ok()?;
    fs::write(root.join("copilot").join("__init__.py"), "").ok()?;
    fs::write(root.join("freehand").join("__init__.py"), "").ok()?;
    fs::copy(fixture(), root.join("freehand").join("copilot_bridge.py")).ok()?;
    Some(())
}

/// Build an interpreter that can import the fake package.
///
/// * An embeddable distribution (a `pythonXY.zip` beside `python.exe`) gets a private copy of the launcher plus a
///   `pythonXY._pth` pointing at the real stdlib, the real install and `package_root`.
/// * A regular CPython installation is used directly with `PYTHONPATH`.
fn prepare_interpreter(dir: &Path, package_root: &Path, base: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let base_dir = base.parent()?;
    let entries: Vec<PathBuf> = fs::read_dir(base_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    let zip = entries.iter().find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.starts_with("python") && name.ends_with(".zip"))
            .unwrap_or(false)
    });
    let Some(zip) = zip else {
        return Some((base.to_path_buf(), Some(package_root.to_path_buf())));
    };

    let wrapper = dir.join("python");
    fs::create_dir_all(&wrapper).ok()?;
    for entry in &entries {
        let extension = entry.extension().and_then(|extension| extension.to_str());
        if matches!(extension, Some("exe") | Some("dll")) {
            fs::copy(entry, wrapper.join(entry.file_name().expect("file name"))).ok()?;
        }
    }
    let pth_name = entries
        .iter()
        .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
        .find(|name| name.ends_with("._pth"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}._pth", zip.file_stem().unwrap_or_default().to_string_lossy()));
    let pth = format!(
        "{}\r\n{}\r\n{}\r\n",
        zip.display(),
        base_dir.display(),
        package_root.display()
    );
    fs::write(wrapper.join(pth_name), pth).ok()?;
    Some((wrapper.join(base.file_name()?), None))
}

struct FakeEnvironment {
    #[allow(dead_code)]
    interpreter: PathBuf,
    #[allow(dead_code)]
    guards: Vec<EnvGuard>,
}

/// Point the transport at a fake adapter and force the probe to run against it.
///
/// Returns `None` when there is no Python to run the fixture with, so the caller can print a skip line.
fn fake_environment(tag: &str) -> Option<(TempDir, FakeEnvironment)> {
    let dir = TempDir::new(tag);
    let base = find_base_python()?;
    let package = dir.path().join("fakepkg");
    write_fake_package(&package)?;
    let (program, python_path) = prepare_interpreter(dir.path(), &package, &base)?;
    let mut guards = vec![
        EnvGuard::set(copilot::ENV_PYTHON, program.as_os_str().to_os_string()),
        EnvGuard::remove("COPILOT_GITHUB_TOKEN"),
        EnvGuard::remove("GH_TOKEN"),
        EnvGuard::remove("GITHUB_TOKEN"),
    ];
    if let Some(python_path) = python_path {
        guards.push(EnvGuard::set("PYTHONPATH", python_path.into_os_string()));
    }
    let environment = FakeEnvironment {
        interpreter: program,
        guards,
    };
    copilot::set_available_cache(None);
    if !copilot::available_refresh() {
        eprintln!("SKIP {tag}: fake interpreter probe failed");
        return None;
    }
    Some((dir, environment))
}

fn call_data(prompt: &str) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("model".to_string(), json!("gpt-4o"));
    data.insert("prompt".to_string(), json!(prompt));
    data.insert("items".to_string(), json!([]));
    data.insert("tools".to_string(), json!([]));
    data.insert("effort".to_string(), Value::Null);
    data
}

fn one_shot(
    bridge: &mut Bridge,
    operation: &str,
    data: Option<&Map<String, Value>>,
    timeout: Duration,
) -> Result<Value, CopilotError> {
    bridge.request(operation, data, timeout, None, None)
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn read_env_dump(path: &Path) -> BTreeMap<String, String> {
    read_lines(path)
        .into_iter()
        .filter_map(|line| {
            line.split_once('=')
                .map(|(key, value)| (key.to_string(), value.to_string()))
        })
        .collect()
}

fn injected(python: &Path, dir: &Path) -> Bridge {
    Bridge::with_command_for_test(
        dir.to_path_buf(),
        python,
        vec![fixture().to_string_lossy().into_owned()],
    )
}

fn python_or_skip(test: &str) -> Option<PathBuf> {
    match find_base_python() {
        Some(python) => Some(python),
        None => {
            eprintln!("SKIP {test}: no Python interpreter available");
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// available() and metadata
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn without_interpreter_the_transport_reports_install() {
    let _serial = serial();
    let _python = EnvGuard::remove(copilot::ENV_PYTHON);
    copilot::set_available_cache(None);
    let home = TempDir::new("no-interpreter");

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

#[test]
fn available_requires_both_imports_to_succeed() {
    let _serial = serial();
    let dir = TempDir::new("imports");
    let base = match python_or_skip("available_requires_both_imports_to_succeed") {
        Some(base) => base,
        None => return,
    };
    // A package directory that contains `copilot` but not `freehand.copilot_bridge` must not look available.
    let incomplete = dir.path().join("incomplete");
    fs::create_dir_all(incomplete.join("copilot")).expect("create");
    fs::write(incomplete.join("copilot").join("__init__.py"), "").expect("write");
    let (program, python_path) =
        prepare_interpreter(&dir.path().join("python-incomplete"), &incomplete, &base).expect("interpreter");
    let _python = EnvGuard::set(copilot::ENV_PYTHON, program.as_os_str().to_os_string());
    let _path = python_path
        .clone()
        .map(|path| EnvGuard::set("PYTHONPATH", path.into_os_string()));
    copilot::set_available_cache(None);
    assert!(
        !copilot::available_refresh(),
        "a half-installed package must probe false"
    );

    // The complete fake package probes true, and the result is cached.
    let complete = dir.path().join("complete");
    write_fake_package(&complete).expect("package");
    let (program, python_path) =
        prepare_interpreter(&dir.path().join("python-complete"), &complete, &base).expect("interpreter");
    std::env::set_var(copilot::ENV_PYTHON, program.as_os_str());
    match python_path {
        Some(path) => std::env::set_var("PYTHONPATH", path),
        None => std::env::remove_var("PYTHONPATH"),
    }
    assert!(
        copilot::available_refresh(),
        "the complete fake package must probe true"
    );
    assert!(copilot::available(), "the probe result is cached");
}

#[test]
fn ready_needs_availability_and_auth() {
    let _serial = serial();
    let (dir, _environment) = match fake_environment("ready") {
        Some(setup) => setup,
        None => {
            eprintln!("SKIP ready_needs_availability_and_auth: no Python interpreter available");
            return;
        }
    };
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

// ---------------------------------------------------------------------------------------------------------------------
// Protocol round trips through the production path
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn invoke_status_round_trips_and_remembers_the_status() {
    let _serial = serial();
    let (dir, _environment) = match fake_environment("invoke-status") {
        Some(setup) => setup,
        None => {
            eprintln!("SKIP invoke_status_round_trips_and_remembers_the_status: no Python interpreter available");
            return;
        }
    };
    let home = dir.path().join("home");
    let result = copilot::invoke(&home, "status", None, Duration::from_secs(5)).expect("status");
    assert_eq!(result.get("authenticated"), Some(&json!(true)));

    let status = copilot::cached_status(&home);
    assert_eq!(status.len(), 2, "remember must persist exactly two keys");
    assert_eq!(status.get("login"), Some(&json!("octocat")));
    assert_eq!(status.get("authenticated"), Some(&json!(true)));
}

#[test]
fn invoke_login_forwards_the_device_code_and_records_its_request_shape() {
    let _serial = serial();
    let (dir, _environment) = match fake_environment("invoke-login") {
        Some(setup) => setup,
        None => {
            eprintln!("SKIP invoke_login_forwards_the_device_code_and_records_its_request_shape: no Python interpreter available");
            return;
        }
    };
    let home = dir.path().join("home");
    let log = dir.path().join("requests.log");
    let _log = EnvGuard::set("FAKE_BRIDGE_LOG", log.as_os_str().to_os_string());

    let mut messages: Vec<Value> = Vec::new();
    let mut notify = |value: &Value| messages.push(value.clone());
    let result = copilot::invoke(&home, "login", Some(&mut notify), Duration::from_secs(5)).expect("login");
    assert_eq!(result.get("authenticated"), Some(&json!(true)));
    assert_eq!(messages.len(), 1, "the device-code event is the only notify message");
    assert_eq!(messages[0]["login"]["url"], json!("https://github.com/login/device"));
    assert_eq!(messages[0]["login"]["code"], json!("ABCD-1234"));

    let requests = read_lines(&log);
    assert_eq!(requests.len(), 1, "one request line per operation: {requests:?}");
    let request: Value = serde_json::from_str(requests[0].trim()).expect("request json");
    assert_eq!(request["operation"], json!("login"));
    assert!(copilot::cached_status(&home).get("authenticated") == Some(&json!(true)));
}

#[test]
fn bridge_reuses_the_child_until_the_status_file_changes() {
    let _serial = serial();
    let (dir, _environment) = match fake_environment("reuse") {
        Some(setup) => setup,
        None => {
            eprintln!("SKIP bridge_reuses_the_child_until_the_status_file_changes: no Python interpreter available");
            return;
        }
    };
    let home = dir.path().join("home");
    let counter = dir.path().join("counter.txt");
    let _counter = EnvGuard::set("FAKE_BRIDGE_COUNTER", counter.as_os_str().to_os_string());

    let mut bridge = Bridge::new(home.clone());
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("first");
    assert_eq!(read_lines(&counter).len(), 1, "one child started");
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("second");
    assert_eq!(
        read_lines(&counter).len(),
        1,
        "a live child with an unchanged status file is reused"
    );

    copilot::remember(
        &home,
        &Map::from_iter([
            ("authenticated".to_string(), json!(true)),
            ("login".to_string(), json!("much-longer-login")),
        ]),
    );
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("third");
    assert_eq!(
        read_lines(&counter).len(),
        2,
        "a changed status file restarts the child"
    );

    bridge.close();
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("after close");
    assert_eq!(read_lines(&counter).len(), 3, "a closed bridge starts a fresh child");
}

#[test]
fn bridge_scrubs_provider_environment_variables() {
    let _serial = serial();
    let (dir, _environment) = match fake_environment("scrub") {
        Some(setup) => setup,
        None => {
            eprintln!("SKIP bridge_scrubs_provider_environment_variables: no Python interpreter available");
            return;
        }
    };
    let home = dir.path().join("home");
    let dump = dir.path().join("env.txt");
    let _dump = EnvGuard::set("FAKE_BRIDGE_ENV_OUT", dump.as_os_str().to_os_string());
    let _keep = EnvGuard::set("FREEHAND_KEEP", "1");
    let _provider = EnvGuard::set("COPILOT_PROVIDER", "byok");
    let _provider_any = EnvGuard::set("COPILOT_PROVIDER_ANY", "x");
    let _api_token = EnvGuard::set("GITHUB_COPILOT_API_TOKEN", "secret");
    let _api_url = EnvGuard::set("COPILOT_API_URL", "http://proxy.invalid");

    let mut bridge = Bridge::new(home);
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("status");
    let seen = read_env_dump(&dump);
    for name in [
        "COPILOT_PROVIDER",
        "COPILOT_PROVIDER_ANY",
        "GITHUB_COPILOT_API_TOKEN",
        "COPILOT_API_URL",
    ] {
        assert_eq!(
            seen.get(name),
            Some(&String::new()),
            "{name} must be removed from the child environment"
        );
    }
    assert_eq!(
        seen.get("FREEHAND_KEEP"),
        Some(&"1".to_string()),
        "unrelated variables stay"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// Failure modes through the injected command
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn bridge_streams_events_and_resets_the_call_deadline() {
    let _serial = serial();
    let Some(python) = python_or_skip("bridge_streams_events_and_resets_the_call_deadline") else {
        return;
    };
    let dir = TempDir::new("stream");
    let mut bridge = injected(&python, dir.path());
    let data = call_data("__stream__");
    let mut events: Vec<Value> = Vec::new();
    let mut notify = |value: &Value| events.push(value.clone());
    // The whole call takes ~200 ms, longer than the 150 ms timeout: only the per-event deadline reset can pass it.
    let result = bridge
        .request("call", Some(&data), Duration::from_millis(150), Some(&mut notify), None)
        .expect("streaming call");
    assert_eq!(result.get("status"), Some(&json!("completed")));
    assert_eq!(events.len(), 2, "both deltas are forwarded");
    assert_eq!(events[0]["event"], json!("response.output_text.delta"));
}

#[test]
fn invalid_json_from_the_adapter_is_an_invalid_response() {
    let _serial = serial();
    let Some(python) = python_or_skip("invalid_json_from_the_adapter_is_an_invalid_response") else {
        return;
    };
    let dir = TempDir::new("invalid-json");
    let mut bridge = injected(&python, dir.path());
    let data = call_data("__invalid_json__");
    let error = one_shot(&mut bridge, "call", Some(&data), Duration::from_secs(5)).unwrap_err();
    assert_eq!(error.message, "The Copilot adapter sent an invalid response.");
    assert_eq!(error.status, 400);
    assert!(!bridge.is_running(), "a protocol error closes the child");
}

#[test]
fn a_non_object_json_line_is_an_invalid_response() {
    let _serial = serial();
    let Some(python) = python_or_skip("a_non_object_json_line_is_an_invalid_response") else {
        return;
    };
    let dir = TempDir::new("non-object");
    let mut bridge = injected(&python, dir.path());
    let data = call_data("__non_object__");
    let error = one_shot(&mut bridge, "call", Some(&data), Duration::from_secs(5)).unwrap_err();
    assert_eq!(error.message, "The Copilot adapter sent an invalid response.");
}

#[test]
fn adapter_eof_reports_the_fixed_stopped_message() {
    let _serial = serial();
    let Some(python) = python_or_skip("adapter_eof_reports_the_fixed_stopped_message") else {
        return;
    };
    let dir = TempDir::new("eof");
    let mut bridge = injected(&python, dir.path());
    let data = call_data("__eof__");
    let error = one_shot(&mut bridge, "call", Some(&data), Duration::from_secs(5)).unwrap_err();
    assert_eq!(
        error.message,
        format!("The Copilot adapter stopped. Check its installation. {INSTALL}")
    );
    assert_eq!(error.status, 400);
}

#[test]
fn adapter_errors_pass_text_and_status_through() {
    let _serial = serial();
    let Some(python) = python_or_skip("adapter_errors_pass_text_and_status_through") else {
        return;
    };
    let dir = TempDir::new("error");
    let mut bridge = injected(&python, dir.path());
    let error = one_shot(
        &mut bridge,
        "call",
        Some(&call_data("__error__")),
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(error.message, "adapter says no");
    assert_eq!(error.status, 401);

    let mut bridge = injected(&python, dir.path());
    let error = one_shot(
        &mut bridge,
        "call",
        Some(&call_data("__error_nostatus__")),
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(error.message, "adapter says no");
    assert_eq!(error.status, 400, "a missing status defaults to 400");
}

#[test]
fn timeout_is_408_and_kills_the_child() {
    let _serial = serial();
    let Some(python) = python_or_skip("timeout_is_408_and_kills_the_child") else {
        return;
    };
    let dir = TempDir::new("timeout");
    let mut bridge = injected(&python, dir.path());
    let started = Instant::now();
    let error = one_shot(
        &mut bridge,
        "call",
        Some(&call_data("__hang__")),
        Duration::from_millis(250),
    )
    .unwrap_err();
    assert_eq!(error.message, "Copilot timed out; retry or check your connection.");
    assert_eq!(error.status, 408);
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "timeout must wait for the deadline"
    );
    assert!(!bridge.is_running(), "the child is killed after a timeout");
}

#[test]
fn a_failing_check_cancels_and_closes_the_child() {
    let _serial = serial();
    let Some(python) = python_or_skip("a_failing_check_cancels_and_closes_the_child") else {
        return;
    };
    let dir = TempDir::new("check");
    let mut bridge = injected(&python, dir.path());
    let mut calls = 0;
    let mut check = || {
        calls += 1;
        Err(CopilotError::new("cancelled by the caller"))
    };
    let error = bridge
        .request(
            "call",
            Some(&call_data("__hang__")),
            Duration::from_secs(5),
            None,
            Some(&mut check),
        )
        .unwrap_err();
    assert_eq!(error.message, "cancelled by the caller");
    assert_eq!(calls, 1, "check runs before the first poll");
    assert!(!bridge.is_running(), "cancelling closes the child like any other error");
}

#[test]
fn the_idle_timer_closes_the_child_after_the_configured_delay() {
    let _serial = serial();
    let Some(python) = python_or_skip("the_idle_timer_closes_the_child_after_the_configured_delay") else {
        return;
    };
    let dir = TempDir::new("idle");
    let mut bridge = injected(&python, dir.path());
    bridge.set_idle_seconds_for_test(1);
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("status");
    assert!(bridge.is_running(), "the child is alive right after the response");

    let deadline = Instant::now() + Duration::from_secs(3);
    while bridge.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !bridge.is_running(),
        "the idle timer closes the child after IDLE_SECONDS"
    );
}

#[test]
fn a_large_request_stays_cancellable() {
    let _serial = serial();
    let Some(python) = python_or_skip("a_large_request_stays_cancellable") else {
        return;
    };
    let dir = TempDir::new("large-request");
    let mut bridge = injected(&python, dir.path());
    let _delay = EnvGuard::set("FAKE_BRIDGE_STARTUP_DELAY", "5");
    // The adapter is not reading, so ~2 MB fills the pipe and the writer thread blocks; the request loop must still
    // hit its deadline and kill the child (upstream `test_large_transcript_write_is_cancellable`).
    let mut data = Map::new();
    data.insert("items".to_string(), json!([Value::String("x".repeat(2_000_000))]));
    let started = Instant::now();
    let error = one_shot(&mut bridge, "call", Some(&data), Duration::from_millis(300)).unwrap_err();
    assert_eq!(error.status, 408);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the blocked write must not block the deadline"
    );
    assert!(!bridge.is_running(), "the child is killed");
}

#[test]
fn close_is_idempotent_and_a_closed_bridge_can_be_reused() {
    let _serial = serial();
    let Some(python) = python_or_skip("close_is_idempotent_and_a_closed_bridge_can_be_reused") else {
        return;
    };
    let dir = TempDir::new("close");
    let mut bridge = injected(&python, dir.path());
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("status");
    bridge.close();
    bridge.close();
    assert!(!bridge.is_running());
    one_shot(&mut bridge, "status", None, Duration::from_secs(5)).expect("status after close");
}
