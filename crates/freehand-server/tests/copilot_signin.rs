//! The Copilot sign-in state machine of the web backend (`server.Hub.use_service`), driven end to end against the
//! real `freehand.copilot_bridge` adapter.
//!
//! `freehand_core::copilot` spawns the interpreter named by `FREEHAND_COPILOT_PYTHON` with `-u -m freehand.copilot_bridge`
//! (the official Copilot SDK: `uv tool install --python 3.12 "freehand-ai[copilot]"`). There is no fake adapter in this
//! repository: without a real interpreter that can import `copilot, freehand.copilot_bridge`, the live sign-in test
//! skips (the absent-runtime branch needs no interpreter at all).
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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
            root,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// One process-wide lock: `FREEHAND_COPILOT_PYTHON` and the `available()` cache are shared state.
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

/// A machine without the optional SDK answers `400` with `copilot.INSTALL` before any state exists — the same sentence
/// the CLI prints, and no `signin` payload (upstream raises before creating it).
#[tokio::test]
async fn copilot_sign_in_without_the_runtime_is_the_install_sentence() {
    let _serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _python_env = EnvGuard::set(
        freehand_core::copilot::ENV_PYTHON,
        std::env::temp_dir()
            .join("freehand-nope-no-adapter")
            .join("no-python.exe"),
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
