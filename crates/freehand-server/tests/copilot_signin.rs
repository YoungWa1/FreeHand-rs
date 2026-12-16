//! The Copilot sign-in state machine of the web backend (`server.Hub.use_service`), driven end to end against a fake
//! `freehand.copilot_bridge` process.
//!
//! `freehand_core::copilot` spawns `python -u -m freehand.copilot_bridge`; this test puts a fake module of that name on
//! `PYTHONPATH` together with a stub `copilot.py`, so the same `import copilot, freehand.copilot_bridge` probe the real
//! optional SDK satisfies passes here too. Nothing is mocked inside the Rust code: `POST /api/login` really starts the
//! bridge, really listens for the device code, really remembers the result, and the assertions read the same
//! `GET /api/settings` document the page reads.
//!
//! Skipped with a `SKIP` line when no Python interpreter can be found, exactly like the provider/agent Copilot tests.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};

use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47832;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47832";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    python_root: PathBuf,
    counter: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6copilot-{token}"));
        let workspace = root.join("workspace");
        for dir in [
            &root,
            &workspace,
            &root.join("sessions"),
            &root.join("home"),
            &root.join("web"),
        ] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");
        let python_root = root.join("pysrc");
        let package = python_root.join("freehand");
        fs::create_dir_all(&package).expect("fake package dir");
        fs::write(package.join("__init__.py"), "").expect("freehand/__init__.py");
        fs::write(python_root.join("copilot.py"), "").expect("copilot.py stub");
        fs::write(
            package.join("copilot_bridge.py"),
            include_str!("fixtures/fake_copilot_adapter.py"),
        )
        .expect("fake adapter");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: Some(root.join("web")),
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace, "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings.clone());
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(root.join("home"));
        hub.auth_json = Some(root.join("home").join("auth.json"));
        Self {
            hub: Arc::new(hub),
            counter: root.join("starts.log"),
            root,
            python_root,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn home(&self) -> PathBuf {
        self.hub.freehand_home()
    }

    fn starts(&self) -> usize {
        fs::read_to_string(&self.counter)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// One process-wide lock: `FREEHAND_COPILOT_PYTHON`, `PYTHONPATH` and the `available()` cache are shared state.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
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

fn copy_tree(source: &Path, target: &Path) -> std::io::Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let dest = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// An interpreter the fake `freehand.copilot_bridge` can be imported and spawned from.
///
/// An ordinary CPython honours `PYTHONPATH`, so a `FREEHAND_TEST_PYTHON` (or one on `PATH`) is used as it is. The
/// repository's bundled embeddable distribution drives `sys.path` from its own `python<version>._pth` and ignores
/// `PYTHONPATH`, so it is copied to the fixture root and the fake package is appended to that file instead — the same
/// slot a `site-packages` install of `freehand-ai[copilot]` occupies on a real installation.
fn prepare_interpreter(root: &Path, pysrc: &Path) -> Option<PathBuf> {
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
    let source = bundled.parent()?;
    if !bundled.is_file() {
        return None;
    }
    let target = root.join("python-runtime");
    copy_tree(source, &target).ok()?;
    let pth = fs::read_dir(&target).ok()?.find_map(|entry| {
        let path = entry.ok()?.path();
        let name = path.file_name()?.to_string_lossy().into_owned();
        (name.starts_with("python") && name.ends_with("._pth")).then_some(path)
    })?;
    let mut text = fs::read_to_string(&pth).ok()?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&pysrc.to_string_lossy());
    text.push('\n');
    fs::write(&pth, text).ok()?;
    Some(target.join("python.exe"))
}

fn signed(method: Method, path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

fn signed_post(path: &str, hub: &Hub, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request")
}

async fn settings(app: &Router, hub: &Hub) -> Value {
    let response = send(app, signed(Method::GET, "/api/settings?no_project=1", hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    json_of(response).await
}

/// Wait (bounded) for the worker thread to publish its terminal state through `GET /api/settings`.
async fn wait_for_signin(app: &Router, hub: &Hub, done: bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let body = settings(app, hub).await;
        let signin = &body["signin"];
        let finished = signin["done"] == json!(done) || signin["error"].is_string();
        if finished {
            return body;
        }
        assert!(Instant::now() < deadline, "sign-in did not finish: {signin}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn copilot_row(body: &Value) -> Value {
    body["credentials"]
        .as_array()
        .expect("credentials")
        .iter()
        .find(|row| row["id"] == "copilot")
        .expect("the Copilot row")
        .clone()
}

/// The whole flow: `available()` passes because the fake interpreter imports both modules; `POST /api/login` returns
/// the device code the bridge emitted; `GET /api/settings` then reports `done`; the remembered sign-in makes the
/// Copilot credential present and the connection ready; `POST /api/logout` clears it; and a second sign-in while one is
/// running returns the running state instead of starting another adapter.
#[tokio::test]
async fn copilot_sign_in_publishes_the_device_code_then_done_and_logout_clears_it() {
    let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let fixture = Fixture::new();
    let Some(python) = prepare_interpreter(&fixture.root, &fixture.python_root) else {
        eprintln!(
            "SKIP copilot_sign_in_publishes_the_device_code_then_done_and_logout_clears_it: no Python interpreter"
        );
        return;
    };
    let app = fixture.app();

    // The interpreter and the fake module are exactly what `copilot.available()` probes; drop the cached answer so
    // this process asks the configured interpreter rather than a previous test's `false`.
    let _python_env = EnvGuard::set(freehand_core::copilot::ENV_PYTHON, &python);
    let mut path_value = fixture.python_root.clone().into_os_string();
    if let Some(existing) = std::env::var_os("PYTHONPATH") {
        path_value.push(";");
        path_value.push(existing);
    }
    let _path_env = EnvGuard::set("PYTHONPATH", path_value);
    let _counter_env = EnvGuard::set("FAKE_COPILOT_COUNTER", &fixture.counter);
    freehand_core::copilot::set_available_cache(None);
    if !freehand_core::copilot::available() {
        eprintln!(
            "SKIP copilot_sign_in_publishes_the_device_code_then_done_and_logout_clears_it: \
             the interpreter cannot import the fake adapter"
        );
        return;
    }

    // 1a. Without `allow_plaintext` the page is only told where the runtime would keep the credential
    // (`server.Hub.sign_in_copilot`, 0.1.4): no device code is issued and no adapter is started yet.
    let response = send(
        &app,
        signed_post("/api/login", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "the consent answer is not an error");
    let body = json_of(response).await;
    let signin = &body["signin"];
    assert_eq!(signin["service"], "copilot");
    assert_eq!(signin["url"], Value::Null, "no device code before consent");
    assert_eq!(signin["code"], Value::Null);
    assert_eq!(signin["error"], Value::Null);
    assert!(
        signin["consent"].as_str().unwrap_or("").ends_with("copilot-sdk"),
        "the answer names the folder the credential would live in: {signin}"
    );
    assert_eq!(fixture.starts(), 0, "consent alone starts no adapter");

    // 1b. The agreeing POST starts the runtime and answers the device-code state (`server.Hub.preset`).
    let response = send(
        &app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "copilot", "allow_plaintext": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "copilot.available() is true here");
    let body = json_of(response).await;
    let signin = &body["signin"];
    assert_eq!(signin["service"], "copilot");
    assert_eq!(signin["url"], "https://github.com/login/device");
    assert_eq!(signin["code"], "ABCD-1234");
    assert_eq!(signin["error"], Value::Null);
    assert_eq!(fixture.starts(), 1, "one adapter process for one sign-in");

    // 2. The worker finishes and `GET /api/settings` reports the same state (`server.Hub.settings`).
    let body = wait_for_signin(&app, &fixture.hub, true).await;
    assert_eq!(body["signin"]["done"], true);
    assert_eq!(body["signin"]["error"], Value::Null);
    assert_eq!(body["signin"]["url"], "https://github.com/login/device");
    assert_eq!(body["signin"]["code"], "ABCD-1234");
    let status =
        fs::read_to_string(fixture.home().join(freehand_core::copilot::STATUS_FILE)).expect("copilot-status.json");
    let status: Value = serde_json::from_str(&status).expect("status json");
    assert_eq!(status, json!({"authenticated": true, "login": "octocat"}));

    // 3. The remembered sign-in makes the credential present and, once Copilot is the provider, the connection ready.
    let response = send(
        &app,
        signed_post("/api/provider", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["provider"], "copilot");
    assert_eq!(body["current"], "copilot");
    let row = copilot_row(&body);
    assert_eq!(row["present"], true);
    assert_eq!(row["source"], "sign-in");
    assert_eq!(row["detail"], "octocat");
    assert_eq!(
        body["connection_credential"],
        json!({
            "source": "sign-in",
            "variable": "COPILOT_GITHUB_TOKEN",
            "ready": true,
            "saved": false,
        })
    );

    // 4. `POST /api/logout` runs the runtime's logout and clears the remembered sign-in (`server.Hub.save_key`).
    let response = send(
        &app,
        signed_post("/api/logout", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let row = copilot_row(&body);
    assert_eq!(row["present"], false);
    assert_eq!(row["source"], "");
    assert_eq!(row["detail"], "", "the runtime's logout remembers an empty login");
    let status =
        fs::read_to_string(fixture.home().join(freehand_core::copilot::STATUS_FILE)).expect("copilot-status.json");
    let status: Value = serde_json::from_str(&status).expect("status json");
    assert_eq!(status, json!({"authenticated": false, "login": ""}));

    // 5. A slow sign-in answered twice starts one adapter: the second POST sees the running state and returns it.
    let _ = fs::remove_file(&fixture.counter);
    let _delay_env = EnvGuard::set("FAKE_COPILOT_LOGIN_DELAY", "2");
    // The page has already shown the consent text by this point, so both attempts carry the agreement.
    let response = send(
        &app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "copilot", "allow_plaintext": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let running = json_of(response).await;
    assert_eq!(running["signin"]["done"], false, "still signing in after one second");
    assert_eq!(running["signin"]["service"], "copilot");
    let response = send(
        &app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "copilot", "allow_plaintext": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let again = json_of(response).await;
    assert_eq!(
        again["signin"], running["signin"],
        "server.Hub.sign_out returns the running state"
    );
    assert_eq!(fixture.starts(), 1, "the second POST did not start another adapter");
    let body = wait_for_signin(&app, &fixture.hub, true).await;
    assert_eq!(body["signin"]["done"], true);
    freehand_core::copilot::set_available_cache(None);
}

/// A machine without the optional SDK answers `400` with `copilot.INSTALL` before any state exists — the same sentence
/// the CLI prints, and no `signin` payload (upstream raises before creating it).
#[tokio::test]
async fn copilot_sign_in_without_the_runtime_is_the_install_sentence() {
    let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _python_env = EnvGuard::set(
        freehand_core::copilot::ENV_PYTHON,
        PathBuf::from(r"E:\nope\no-python.exe"),
    );
    freehand_core::copilot::set_available_cache(None);
    assert!(!freehand_core::copilot::available());

    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post("/api/login", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["error"], freehand_core::copilot::INSTALL);
    let body = settings(&app, &fixture.hub).await;
    assert_eq!(
        body["signin"],
        json!({
            "url": null,
            "error": null,
            "done": null,
            "code": null,
            "service": null,
        })
    );
    freehand_core::copilot::set_available_cache(None);
}
