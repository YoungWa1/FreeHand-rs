//! G7 `GET /api/models` and G26 `GET /api/sessions/{sid}/models` on a **fresh install**: no `models.json`, no cache.
//!
//! The defect these cover: both routes answered **502** because they only read the cache and upstream's fetch had
//! never run. They now sync `models.dev/api.json` (throttled) and fall back to the price-table names. Every test
//! points `model_catalog_url` at a local server on `127.0.0.1:0` or disables the sync, so none reaches the network.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47839;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47839";

// ----------------------------------------------------------------------------------------------------------------------
// A catalogue server on a port the OS picks

struct FakeCatalog {
    port: u16,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeCatalog {
    fn start(status: u16, body: String) -> FakeCatalog {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let port = listener.local_addr().expect("local addr").port();
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let counter = Arc::clone(&requests);
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                serve(stream, status, &body);
            }
        });
        FakeCatalog {
            port,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/api.json", self.port)
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

fn serve(mut stream: TcpStream, status: u16, body: &str) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            if status == 200 { "OK" } else { "Error" },
            body.len()
        )
        .as_bytes(),
    );
    let _ = stream.flush();
}

impl Drop for FakeCatalog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// Fixtures

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    settings: PathBuf,
}

fn catalog_fixture() -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../freehand-workbench/tests/fixtures/models.dev.catalog.json"),
    )
    .expect("catalog fixture")
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("freehand-models-{name}-{}-{nanos}", std::process::id()));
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
            root,
            workspace,
            settings,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn home(&self) -> PathBuf {
        self.hub.freehand_home()
    }

    /// Point the sync at `url`, or disable it with an empty string.
    fn set_catalog_url(&self, url: &str) {
        fs::write(
            &self.settings,
            serde_json::to_vec(&json!({ "model_catalog_url": url })).expect("settings"),
        )
        .expect("config.json");
    }

    /// Replace the home settings wholesale (the source `new_config` reads for `GET /api/models`).
    fn set_settings(&self, value: &Value) {
        fs::write(&self.settings, serde_json::to_vec(value).expect("settings")).expect("config.json");
    }

    /// The layout `Hub::controller` lists a session by: `session.json`, `.state/meta.json`, `log/journal.jsonl`
    /// and `transcript.json` (the same seeding `search_routes` uses).
    fn seed_session(&self, sid: &str, name: &str, config: &Value) {
        let dir = self.hub.sessions_root().join(sid);
        fs::create_dir_all(dir.join(".state")).expect("state");
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": sid,
                "title": name,
                "cwd": self.workspace.to_string_lossy(),
                "project": Value::Null,
                "created": "2026-12-04T16:00:00+0800",
                "interactive": true,
                "archived": false,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(dir.join(".state").join("meta.json"), br#"{"turn":1}"#).expect("meta");
        fs::write(dir.join("transcript.json"), "{\"items\":[]}\n").expect("transcript");
        fs::write(dir.join("config.json"), serde_json::to_vec(config).expect("config")).expect("config");
        fs::write(
            dir.join("log").join("journal.jsonl"),
            "{\"kind\":\"user\",\"text\":\"hi\"}\n",
        )
        .expect("journal");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn signed(hub: &Hub, path: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

async fn get(app: &Router, hub: &Hub, path: &str) -> (StatusCode, Value) {
    let response: Response = app.clone().oneshot(signed(hub, path)).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

fn slugs(body: &Value) -> Vec<String> {
    body["models"]
        .as_array()
        .expect("models")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

// ----------------------------------------------------------------------------------------------------------------------
// G7

/// The defect: no cache and a failed sync used to be a 502 forever on a new installation.
#[tokio::test]
async fn g7_syncs_the_public_catalogue_when_the_cache_is_missing() {
    let fixture = Fixture::new("g7-sync");
    let server = FakeCatalog::start(200, catalog_fixture());
    fixture.set_catalog_url(&server.url());

    let (status, body) = get(&fixture.app(), &fixture.hub, "/api/models?no_project=1").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let models = slugs(&body);
    assert_eq!(models.len(), 16, "{body}");
    assert!(models.iter().any(|slug| slug == "gpt-5"), "{body}");
    assert!(
        fixture.home().join("models.json").is_file(),
        "the sync writes the cache"
    );
    assert_eq!(server.requests(), 1);
}

#[tokio::test]
async fn g7_falls_back_to_the_price_table_when_the_sync_fails() {
    let fixture = Fixture::new("g7-fail");
    let server = FakeCatalog::start(500, "{}".to_string());
    fixture.set_catalog_url(&server.url());

    let (status, body) = get(&fixture.app(), &fixture.hub, "/api/models?no_project=1").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let models = slugs(&body);
    assert_eq!(models, freehand_workbench::catalog::fallback_slugs(), "{body}");
    assert!(!fixture.home().join("models.json").exists(), "no cache is invented");
}

#[tokio::test]
async fn g7_serves_a_cached_catalogue_without_contacting_the_catalogue() {
    let fixture = Fixture::new("g7-cache");
    let server = FakeCatalog::start(200, catalog_fixture());
    fixture.set_catalog_url(&server.url());
    fs::write(
        fixture.home().join("models.json"),
        serde_json::to_vec(&json!({ "fetched": 1.0, "models": { "cached-a": {}, "cached-b": {} } })).expect("models"),
    )
    .expect("models.json");

    let (status, body) = get(&fixture.app(), &fixture.hub, "/api/models?no_project=1").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(slugs(&body), vec!["cached-a", "cached-b"], "{body}");
    assert_eq!(server.requests(), 0, "a warm cache must not reach the network");
}

#[tokio::test]
async fn g7_disabled_sync_still_answers_with_the_price_table() {
    let fixture = Fixture::new("g7-disabled");
    fixture.set_catalog_url("");

    let (status, body) = get(&fixture.app(), &fixture.hub, "/api/models?no_project=1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(slugs(&body), freehand_workbench::catalog::fallback_slugs(), "{body}");
}

/// `ui.offered_models` → `models_now` → `_fetch_models`: a Chat Completions session with an
/// address asks the service for `GET {api_base}/models` (the `{"data": [{"id": …}]}` shape `auth.list_models`
/// reads) instead of answering the catalogue. The expectations here are the source's code path, exercised against
/// a local server on `127.0.0.1:0`.
#[tokio::test]
async fn g7_discovers_an_openai_compatible_service_list() {
    let fixture = Fixture::new("g7-discovery");
    let server = FakeCatalog::start(
        200,
        json!({ "data": [{ "id": "parity-model" }, { "id": "parity-mini" }] }).to_string(),
    );
    fixture.set_settings(&json!({
        "provider": "openai-chat",
        "api_base": server.url(),
        "api_key_env": "PARITY_FAKE_KEY",
        "model": "parity-model",
        "model_catalog_url": "",
    }));

    let (status, body) = get(&fixture.app(), &fixture.hub, "/api/models?no_project=1").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(slugs(&body), vec!["parity-model", "parity-mini"], "{body}");
    assert_eq!(server.requests(), 1, "the service itself is asked");
    // `session.model_efforts` for a model the cache says nothing about is `DEFAULT_EFFORTS`.
    assert_eq!(
        body["efforts"]["parity-model"],
        json!(["low", "medium", "high", "xhigh", "max"]),
        "{body}"
    );
    assert!(
        !fixture.home().join("models.json").exists(),
        "a discovered list must not fall back to the catalogue"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// G26

#[tokio::test]
async fn g26_does_not_502_on_a_fresh_install() {
    let fixture = Fixture::new("g26-fresh");
    fixture.set_catalog_url("");
    fixture.seed_session(
        "20261204-160000-fresh",
        "Fresh",
        &json!({ "provider": "openai-responses", "model": "gpt-6.1-sol" }),
    );

    let (status, body) = get(
        &fixture.app(),
        &fixture.hub,
        "/api/sessions/20261204-160000-fresh/models",
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current"], "gpt-6.1-sol");
    assert_eq!(slugs(&body), freehand_workbench::catalog::fallback_slugs(), "{body}");
}

#[tokio::test]
async fn g26_syncs_the_catalogue_exactly_like_g7() {
    let fixture = Fixture::new("g26-sync");
    let server = FakeCatalog::start(200, catalog_fixture());
    fixture.set_catalog_url(&server.url());
    fixture.seed_session(
        "20261204-160001-sync",
        "Sync",
        &json!({ "provider": "openai-responses", "model": "gpt-6.1-sol" }),
    );

    let (status, body) = get(
        &fixture.app(),
        &fixture.hub,
        "/api/sessions/20261204-160001-sync/models",
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(slugs(&body).len(), 16, "{body}");
    assert_eq!(server.requests(), 1);
}

#[tokio::test]
async fn g26_still_404s_for_an_unknown_session() {
    let fixture = Fixture::new("g26-404");
    let (status, body) = get(&fixture.app(), &fixture.hub, "/api/sessions/nope/models").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "No such session.");
}

// ----------------------------------------------------------------------------------------------------------------------
// Both routes, one shared sync

#[tokio::test]
async fn g7_and_g26_share_one_sync() {
    let fixture = Fixture::new("shared-sync");
    let server = FakeCatalog::start(200, catalog_fixture());
    fixture.set_catalog_url(&server.url());
    fixture.seed_session(
        "20261204-160002-shared",
        "Shared",
        &json!({ "provider": "openai-responses", "model": "gpt-6.1-sol" }),
    );

    let app = fixture.app();
    let (g7_status, g7_body) = get(&app, &fixture.hub, "/api/models?no_project=1").await;
    let (g26_status, g26_body) = get(&app, &fixture.hub, "/api/sessions/20261204-160002-shared/models").await;

    assert_eq!(g7_status, StatusCode::OK, "{g7_body}");
    assert_eq!(g26_status, StatusCode::OK, "{g26_body}");
    assert_eq!(slugs(&g7_body), slugs(&g26_body));
    assert_eq!(
        server.requests(),
        1,
        "the second route finds the cache the first one wrote"
    );
}
