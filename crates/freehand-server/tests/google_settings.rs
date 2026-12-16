//! Vertex AI in the web settings: the two Google sign-in rows, the connection credential, and the model-list
//! guidance (`server.Hub.settings`, `connections.credential`, `ui.Interactive.models`).
//!
//! The ADC file is a temporary `authorized_user` file named by `GOOGLE_APPLICATION_CREDENTIALS`, so nothing here needs
//! a real Google sign-in, and a machine that has one cannot change the answer. The tests share their process's
//! environment, so they take a lock and restore it.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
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

fn serial() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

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

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("fh-google-settings-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).expect("temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    hub: Arc<Hub>,
    settings: PathBuf,
    /// Removed when the fixture goes; held only for that.
    _temp: TempDir,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let temp = TempDir::new(tag);
        let root = temp.0.clone();
        let workspace = root.join("workspace");
        for dir in [&root, &workspace, &root.join("sessions"), &root.join("home")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: page_dir(),
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings.clone());
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(root.join("home"));
        hub.auth_json = Some(root.join("home").join("auth.json"));
        Self {
            hub: Arc::new(hub),
            settings,
            _temp: temp,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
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

fn row<'a>(body: &'a Value, id: &str) -> &'a Value {
    body["credentials"]
        .as_array()
        .expect("credentials")
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("credential row {id}"))
}

/// A `gcloud auth application-default login` file, which is what `login vertex` expects to find.
fn write_adc(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).expect("adc dir");
    let path = dir.join("application_default_credentials.json");
    fs::write(
        &path,
        json!({
            "type": "authorized_user",
            "client_id": "cid.apps.googleusercontent.com",
            "client_secret": "secret",
            "refresh_token": "refresh-token",
        })
        .to_string(),
    )
    .expect("adc file");
    path
}

#[tokio::test]
async fn settings_show_the_google_rows_as_signed_in_when_the_adc_file_is_there() {
    let _lock = serial();
    let temp = TempDir::new("present");
    let adc = write_adc(&temp.0.join("gcloud"));
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    let fixture = Fixture::new("present");
    fs::write(
        &fixture.settings,
        br#"{"provider":"openai-chat","auth":"google",
             "api_base":"https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
             "model":"google/gemini-4-neon"}"#,
    )
    .expect("settings");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;

    // `server.Hub.ready`: `present = auth.google_problem() is None`, source "sign-in", the fixed detail, and no
    // `variable`.
    for id in ["vertex", "vertex-claude"] {
        let row = row(&body, id);
        assert_eq!(row["present"], true, "{id}");
        assert_eq!(row["source"], "sign-in", "{id}");
        assert_eq!(row["detail"], "Google Cloud sign-in", "{id}");
    }
    // `connections.credential` for the active Google connection.
    assert_eq!(
        body["connection_credential"],
        json!({"source": "sign-in", "variable": "", "ready": true, "saved": false}),
        "{body}"
    );
    // The models route cannot list Vertex models; the guidance names the sign-in problem or a model ID.
    let models = send(&app, signed(Method::GET, "/api/models?no_project=1", &fixture.hub)).await;
    assert_eq!(models.status(), StatusCode::BAD_GATEWAY);
    let failure = json_of(models).await;
    assert_eq!(failure["code"], "discovery_credentials");
    assert_eq!(
        failure["error"],
        "Vertex AI does not list its models here; enter a model ID, like google/gemini-4-neon or claude-opus-5-5."
    );
}

#[tokio::test]
async fn settings_show_the_google_rows_as_absent_and_name_the_missing_file() {
    let _lock = serial();
    let temp = TempDir::new("absent");
    let missing = temp.0.join("gcloud").join("missing.json");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &missing);
    let fixture = Fixture::new("absent");
    fs::write(
        &fixture.settings,
        br#"{"provider":"openai-chat","auth":"google",
             "api_base":"https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
             "model":"google/gemini-4-neon"}"#,
    )
    .expect("settings");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    for id in ["vertex", "vertex-claude"] {
        let row = row(&body, id);
        assert_eq!(row["present"], false, "{id}");
        assert_eq!(row["source"], "", "{id}");
        // The detail stays the fixed sentence upstream sends even when the row is absent.
        assert_eq!(row["detail"], "Google Cloud sign-in", "{id}");
    }
    // Without the file the credential is not ready, and the models failure is upstream's sentence for the exported
    // variable that names a path which is not there.
    assert_eq!(body["connection_credential"]["ready"], false);
    assert_eq!(
        body["connection_credential"],
        json!({"source": "", "variable": "", "ready": false, "saved": false})
    );
    let models = send(&app, signed(Method::GET, "/api/models?no_project=1", &fixture.hub)).await;
    assert_eq!(models.status(), StatusCode::BAD_GATEWAY);
    let failure = json_of(models).await;
    assert_eq!(failure["code"], "discovery_credentials");
    assert_eq!(
        failure["error"],
        format!(
            "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.",
            missing.display()
        )
    );
}
