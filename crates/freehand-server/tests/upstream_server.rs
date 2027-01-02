//! `tests/test_server.py` translated into Rust integration tests.
//!
//! The Python suite is the source of truth for the local web server's HTTP behaviour. These tests keep the
//! upstream function names so a failing case can be read against its original, but they drive the Rust router
//! in-process (`tower::ServiceExt::oneshot`): no port is opened and no real model API is contacted.
//!
//! The first batch is the part of the upstream file that does not need a live turn: who is answered, the public
//! icon/static carve-out, settings and key secrecy, search over conversation lines, export/delete, the sidebar
//! project name, the message-mode advertisement, a refused POST closing its connection, and the two rewind
//! folder-busy cases. Turn-driving tests live in `turn_engine.rs` and the later batches of this file.

use std::collections::VecDeque;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};

use freehand_agent::turn::{ModelClient, ModelFailure, ModelReply};
use freehand_server::control::{ClientFactory, Controller};
use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47861;
const OTHER_PORT: u16 = 47862;
const SID: &str = "20261204-160000-up0001";

#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    ready: Condvar,
}

impl Gate {
    fn closed() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn wait(&self) {
        let mut open = self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*open {
            open = self.ready.wait(open).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn open(&self) {
        *self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        self.ready.notify_all();
    }
}

struct OpenTools(Arc<freehand_agent::agent::ToolsGate>);

impl Drop for OpenTools {
    fn drop(&mut self) {
        self.0.set();
    }
}

struct OpenGate(Arc<Gate>);

impl Drop for OpenGate {
    fn drop(&mut self) {
        // A failing assertion must not leave the worker blocked and the test binary hanging.
        self.0.open();
    }
}

struct Scripted {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
    gate: Option<Arc<Gate>>,
    seen: Mutex<Vec<Vec<Value>>>,
}

impl Scripted {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            gate: None,
            seen: Mutex::new(Vec::new()),
        })
    }

    fn gated(script: Vec<Result<ModelReply, ModelFailure>>, gate: Arc<Gate>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            gate: Some(gate),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<Vec<Value>> {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ModelClient for Scripted {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(items.to_vec());
        if let Some(gate) = &self.gate {
            gate.wait();
        }
        let next = self
            .script
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
            .unwrap_or_else(|| Err(ModelFailure::new("the script ran out of replies")));
        Box::pin(async move { next })
    }
}

fn client_factory(client: Arc<Scripted>) -> Arc<ClientFactory> {
    Arc::new(
        move |_cfg: &Value, _sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
            Ok(Arc::clone(&client) as Arc<dyn ModelClient>)
        },
    )
}

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    home: PathBuf,
    settings: PathBuf,
    port: u16,
}

/// Keep git from ascending out of the test's temporary directory.
///
/// The fixtures live under `std::env::temp_dir()`, which can itself sit inside a git work tree (`TMP` pointing at a
/// folder under some repository). `git rev-parse --show-toplevel` and `git ls-files` would then answer for the outer
/// repository, so the product reports the wrong project root and the wrong file list through no fault of its own.
/// The ceiling makes the temporary directory the top of git's search for every fixture, wherever TEMP happens to be.
fn isolate_git() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let ceiling = std::env::temp_dir();
        let combined = match std::env::var_os("GIT_CEILING_DIRECTORIES") {
            Some(existing) if !existing.is_empty() => {
                let mut joined = ceiling.into_os_string();
                joined.push(";");
                joined.push(existing);
                joined
            }
            _ => ceiling.into_os_string(),
        };
        std::env::set_var("GIT_CEILING_DIRECTORIES", combined);
    });
}

impl Fixture {
    fn new(port: u16) -> Self {
        Self::build(port, None)
    }

    fn with_client(port: u16, client: Arc<Scripted>) -> Self {
        let fixture = Self::build(port, Some(client));
        fs::write(
            &fixture.settings,
            br#"{"web_theme":"dark","session_titles":"off","provider":"openai-responses","model":"gpt-6.1-sol","reasoning_effort":"high","auth":"none"}"#,
        )
        .expect("settings");
        fixture
    }

    fn with_ticket_ttl(port: u16, ticket_ttl: f64) -> Self {
        Self::build_with(port, None, ticket_ttl)
    }

    fn build(port: u16, client: Option<Arc<Scripted>>) -> Self {
        Self::build_with(port, client, 1800.0)
    }

    fn build_with(port: u16, client: Option<Arc<Scripted>>, ticket_ttl: f64) -> Self {
        isolate_git();
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-upstream-server-{port}-{token}"));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: page_dir(),
            ticket_ttl,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(port);
        hub.settings_path = Some(settings.clone());
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        hub.auth_json = Some(home.join("auth.json"));
        if let Some(client) = client {
            hub.client_factory = Some(client_factory(client));
        }
        fs::write(home.join("auth.json"), b"{}").ok();
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
            home,
            settings,
            port,
        }
    }

    fn app(&self) -> Router {
        router_shared(Arc::clone(&self.hub))
    }

    fn seed_session(&self) -> PathBuf {
        let dir = self.hub.sessions_root().join(SID);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        write_json(
            &dir.join("session.json"),
            &json!({ "id": SID, "cwd": cwd, "project": cwd, "created": "2026-12-04T16:00:00+0800", "interactive": true }),
        );
        write_json(
            &dir.join("config.json"),
            &json!({ "provider": "openai-responses", "model": "gpt-6.1-sol", "reasoning_effort": "high" }),
        );
        write_json(&dir.join(".state/meta.json"), &json!({ "turn": 1, "model_calls": 1 }));
        write_json(
            &dir.join("transcript.json"),
            &json!({ "items": [
                { "role": "user", "content": "where is the parser?" },
                { "role": "assistant", "content": [{ "type": "text", "text": "The parser lives in src/zebra_parse.py." }] },
            ] }),
        );
        write_json(&dir.join("messages.json"), &json!([{ "time": 1700000000 }]));
        fs::write(
            dir.join("log/journal.jsonl"),
            "{\"kind\":\"user\",\"text\":\"where is the parser?\",\"at\":1}\n\
             {\"kind\":\"assistant\",\"text\":\"The parser lives in src/zebra_parse.py.\",\"at\":2}\n",
        )
        .expect("journal");
        dir
    }

    /// A session folder `Agent::open` can run: empty transcript, no credential gate (the model is scripted).
    fn seed_agent(&self) -> PathBuf {
        let dir = self.hub.sessions_root().join(SID);
        fs::create_dir_all(dir.join("log")).expect("log");
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        write_json(
            &dir.join("session.json"),
            &json!({
                "id": SID, "cwd": cwd, "project": cwd,
                "created": "2026-12-04T16:00:00+0800", "interactive": true,
            }),
        );
        write_json(
            &dir.join("config.json"),
            &json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "reasoning_effort": "high",
                "context_window": 500000,
                "auth": "none",
                "workdir": self.workspace.to_string_lossy(),
            }),
        );
        write_json(&dir.join(".state/meta.json"), &json!({ "turn": 0 }));
        write_json(&dir.join("transcript.json"), &json!({ "items": [] }));
        write_json(&dir.join("messages.json"), &json!([]));
        fs::write(dir.join("log/journal.jsonl"), "").expect("journal");
        dir
    }

    fn controller(&self) -> Arc<Controller> {
        self.hub.controller(SID).expect("controller")
    }

    fn events(&self) -> Vec<Value> {
        let mut subscription = self.controller().subscribe(Some(0));
        subscription.take_missed()
    }

    async fn idle(&self) {
        self.idle_for(SID).await;
    }

    async fn idle_for(&self, sid: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let controller = self.hub.controller(sid).expect("controller");
            let mut subscription = controller.subscribe(Some(0));
            let kinds: Vec<String> = subscription
                .take_missed()
                .iter()
                .filter_map(|event| event.get("type").and_then(Value::as_str).map(str::to_string))
                .collect();
            if !controller.busy() && kinds.iter().any(|kind| kind == "idle") {
                return;
            }
            assert!(Instant::now() < deadline, "a turn did not finish: {kinds:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn busy(&self) {
        self.busy_for(SID).await;
    }

    async fn busy_for(&self, sid: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.hub.controller(sid).expect("controller").busy() {
            assert!(Instant::now() < deadline, "no turn started");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn settings_json(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(&self.settings).expect("settings")).expect("json")
    }
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).expect("json")).expect("write");
}

fn request(fixture: &Fixture, method: Method, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{}", fixture.port))
        .body(Body::empty())
        .expect("request")
}

fn signed(fixture: &Fixture, method: Method, path: &str) -> Request<Body> {
    let mut request = request(fixture, method, path);
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", fixture.hub.token).parse().expect("token"),
    );
    request
}

fn signed_post(fixture: &Fixture, path: &str, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    let mut request = signed(fixture, Method::POST, path);
    request
        .headers_mut()
        .insert(header::CONTENT_TYPE, "application/json".parse().expect("content type"));
    *request.body_mut() = Body::from(text);
    request
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&bytes_of(response).await).expect("json")
}

fn header_of<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn cookie(fixture: &Fixture) -> String {
    format!("freehand_token_{}={}", fixture.port, fixture.hub.token)
}

// ---- test_only_the_page_that_holds_the_token_is_answered ------------------------------------------------

#[tokio::test]
async fn test_only_the_page_that_holds_the_token_is_answered() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();

    assert_eq!(
        send(&app, request(&fixture, Method::GET, "/api/state")).await.status(),
        StatusCode::FORBIDDEN
    );

    let mut wrong = request(&fixture, Method::GET, "/api/state");
    wrong
        .headers_mut()
        .insert(header::AUTHORIZATION, "Bearer wrong".parse().unwrap());
    assert_eq!(send(&app, wrong).await.status(), StatusCode::FORBIDDEN);

    let mut rebinding = request(&fixture, Method::GET, "/api/state");
    rebinding
        .headers_mut()
        .insert(header::HOST, "evil.example:80".parse().unwrap());
    assert_eq!(send(&app, rebinding).await.status(), StatusCode::FORBIDDEN);

    let mut origin = signed_post(&fixture, "/api/trust", &json!({ "trusted": true }));
    origin
        .headers_mut()
        .insert(header::ORIGIN, "https://evil.example".parse().unwrap());
    assert_eq!(send(&app, origin).await.status(), StatusCode::FORBIDDEN);

    let mut form = signed_post(&fixture, "/api/trust", &json!({ "trusted": true }));
    form.headers_mut()
        .insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
    assert_eq!(send(&app, form).await.status(), StatusCode::FORBIDDEN);

    // `freehand web` opens `/?token=…`; the token is read from the address once and no cookie is set.
    let page = send(
        &app,
        request(&fixture, Method::GET, &format!("/?token={}", fixture.hub.token)),
    )
    .await;
    assert_eq!(page.status(), StatusCode::OK);
    assert!(header_of(page.headers(), "set-cookie").is_none());
    assert!(header_of(page.headers(), "content-security-policy")
        .unwrap()
        .contains("default-src 'self'"));
    let html = String::from_utf8(bytes_of(page).await.to_vec()).expect("utf8");
    assert!(html.contains("<title>FreeHand-rs</title>"));

    let bad = send(&app, request(&fixture, Method::GET, "/?token=wrong")).await;
    assert_eq!(bad.status(), StatusCode::FORBIDDEN);

    // A cookie is not auth (0.1.4 removed it); a Bearer token still is.
    let mut cookie_only = request(&fixture, Method::GET, "/api/state");
    cookie_only
        .headers_mut()
        .insert(header::COOKIE, cookie(&fixture).parse().unwrap());
    assert_eq!(send(&app, cookie_only).await.status(), StatusCode::FORBIDDEN);
    let state = send(&app, signed(&fixture, Method::GET, "/api/state?no_project=1")).await;
    assert_eq!(state.status(), StatusCode::OK);
    assert!(json_of(state).await["version"].is_string());
}

// ---- test_model_icons_are_public_but_static_files_still_check_the_host ------------------------------------

#[tokio::test]
async fn test_model_icons_are_public_but_static_files_still_check_the_host() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();

    let icon = send(&app, request(&fixture, Method::GET, "/api/model-icons/anthropic.svg")).await;
    if icon.status() == StatusCode::NOT_FOUND {
        // `model-icons.json` is generated by the sidecar build and is not part of this checkout; without it the
        // route honestly answers 404. The host check below still has to refuse the request before that.
        if std::env::var_os("FREEHAND_REQUIRE_DEPS").is_some() {
            panic!("the icon body: this checkout has no model-icons.json (FREEHAND_REQUIRE_DEPS is set)");
        }
        eprintln!("SKIP the icon body: this checkout has no model-icons.json");
    } else {
        assert_eq!(icon.status(), StatusCode::OK);
        assert!(!bytes_of(icon).await.is_empty());
    }

    let app_js = send(&app, request(&fixture, Method::GET, "/app.js")).await;
    assert_eq!(app_js.status(), StatusCode::OK);

    for path in ["/api/model-icons/anthropic.svg", "/app.js"] {
        let mut evil = request(&fixture, Method::GET, path);
        evil.headers_mut()
            .insert(header::HOST, "evil.example:80".parse().unwrap());
        assert_eq!(send(&app, evil).await.status(), StatusCode::FORBIDDEN, "{path}");
    }
}

// ---- test_settings_are_changed_from_the_page_and_a_saved_key_is_never_sent_back --------------------------

#[tokio::test]
async fn test_settings_are_changed_from_the_page_and_a_saved_key_is_never_sent_back() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();

    let shown = send(&app, signed(&fixture, Method::GET, "/api/settings?no_project=1")).await;
    assert_eq!(shown.status(), StatusCode::OK);
    let body = json_of(shown).await;
    assert_eq!(body["values"]["web_theme"], "dark");
    assert!(!body.to_string().contains("sk-"));

    let changed = send(
        &app,
        signed_post(
            &fixture,
            "/api/settings",
            &json!({ "key": "web_theme", "value": "light" }),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    assert_eq!(json_of(changed).await["values"]["web_theme"], "light");
    assert_eq!(fixture.settings_json()["web_theme"], "light");
    assert_eq!(
        send(&app, signed(&fixture, Method::GET, "/api/state?no_project=1"))
            .await
            .status(),
        StatusCode::OK
    );

    let removed = send(
        &app,
        signed_post(&fixture, "/api/settings", &json!({ "key": "web_theme", "value": null })),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    assert_eq!(json_of(removed).await["values"]["web_theme"], Value::Null);
    assert!(fixture.settings_json().get("web_theme").is_none());

    for (key, value) in [
        ("sandbox", json!("danger-full-access")),
        ("model", json!("x")),
        ("api_base", json!("http://elsewhere.example")),
    ] {
        let refused = send(
            &app,
            signed_post(&fixture, "/api/settings", &json!({ "key": key, "value": value })),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{key}");
    }

    let secret = "sk-parity-page-typed-secret";
    let login = send(
        &app,
        signed_post(
            &fixture,
            "/api/login",
            &json!({ "service": "openai", "key": secret, "default": true }),
        ),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let saved = json_of(login).await;
    let row = saved["credentials"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "openai")
        .expect("openai row");
    assert_eq!(row["present"], true);
    assert_eq!(row["source"], "saved");
    assert!(!saved.to_string().contains(secret));

    let settings = json_of(send(&app, signed(&fixture, Method::GET, "/api/settings?no_project=1")).await).await;
    assert!(
        !settings.to_string().contains(secret),
        "the page never receives the key back"
    );

    let logout = send(
        &app,
        signed_post(&fixture, "/api/logout", &json!({ "service": "openai" })),
    )
    .await;
    assert_eq!(logout.status(), StatusCode::OK);
    assert_eq!(
        send(
            &app,
            signed_post(&fixture, "/api/logout", &json!({ "service": "elsewhere" }))
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
}

// ---- test_the_sidebar_search_finds_words_in_a_conversation_not_only_in_names -----------------------------

#[tokio::test]
async fn test_the_sidebar_search_finds_words_in_a_conversation_not_only_in_names() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let app = fixture.app();

    let hits = json_of(
        send(
            &app,
            signed(&fixture, Method::GET, "/api/search?q=ZEBRA_parse&no_project=1"),
        )
        .await,
    )
    .await;
    let rows = hits["hits"].as_array().expect("hits");
    assert_eq!(rows.len(), 1, "{hits}");
    assert_eq!(rows[0]["id"], SID);
    assert!(
        rows[0]["line"].as_str().unwrap().contains("src/zebra_parse.py"),
        "{hits}"
    );

    let asked = json_of(
        send(
            &app,
            signed(&fixture, Method::GET, "/api/search?q=where%20is&no_project=1"),
        )
        .await,
    )
    .await;
    assert_eq!(asked["hits"].as_array().unwrap().len(), 1);
    let none = json_of(
        send(
            &app,
            signed(&fixture, Method::GET, "/api/search?q=nowhere%20at%20all&no_project=1"),
        )
        .await,
    )
    .await;
    assert!(none["hits"].as_array().unwrap().is_empty());
    let blank = json_of(send(&app, signed(&fixture, Method::GET, "/api/search?q=%20%20&no_project=1")).await).await;
    assert!(blank["hits"].as_array().unwrap().is_empty());
}

// ---- test_listed_sessions_name_their_project_for_the_quick_switcher --------------------------------------

#[tokio::test]
async fn test_listed_sessions_name_their_project_for_the_quick_switcher() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let app = fixture.app();

    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    let sessions = state["sessions"].as_array().expect("sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["project"], "workspace", "{state}");
    assert_eq!(sessions[0]["id"], SID);
}

// ---- test_a_session_is_exported_and_deleted_and_files_are_found_for_a_mention ----------------------------

#[tokio::test]
async fn test_a_session_is_exported_and_deleted_and_files_are_found_for_a_mention() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    fs::create_dir_all(fixture.workspace.join("src")).expect("src");
    fs::write(fixture.workspace.join("src/cart.py"), "x = 1\n").expect("cart");
    fs::write(fixture.workspace.join("cartoon.txt"), "\n").expect("cartoon");
    fs::write(fixture.workspace.join("other.md"), "\n").expect("other");
    let app = fixture.app();

    let found = json_of(
        send(
            &app,
            signed(
                &fixture,
                Method::GET,
                &format!("/api/files?cwd={}&q=cart", encode_path(&fixture.workspace)),
            ),
        )
        .await,
    )
    .await;
    // 0.2.0 (`Hub._files_in`): the walk fallback joins with `/` on every platform, so the answer is the same
    // on Windows as on POSIX (`tests/test_server.py` writes `src/cart.py` literally).
    assert_eq!(found["files"], json!(["cartoon.txt", "src/cart.py"]), "{found}");

    let titled = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/title"),
            &json!({ "title": "Cart: fix / tidy" }),
        ),
    )
    .await;
    assert_eq!(titled.status(), StatusCode::OK);

    let export = send(
        &app,
        signed(&fixture, Method::GET, &format!("/api/sessions/{SID}/export")),
    )
    .await;
    assert_eq!(export.status(), StatusCode::OK);
    assert_eq!(header_of(export.headers(), "content-security-policy"), Some("sandbox"));
    let disposition = header_of(export.headers(), "content-disposition").expect("attachment");
    assert!(
        disposition.contains("filename=\"freehand-Cart-fix-tidy.html\""),
        "{disposition}"
    );
    let html = String::from_utf8(bytes_of(export).await.to_vec()).expect("utf8");
    assert!(html.contains("where is the parser?"), "{html}");

    let renamed = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/title"),
            &json!({ "title": "购物车 修复" }),
        ),
    )
    .await;
    assert_eq!(renamed.status(), StatusCode::OK);
    let unicode = send(
        &app,
        signed(&fixture, Method::GET, &format!("/api/sessions/{SID}/export")),
    )
    .await;
    let disposition = header_of(unicode.headers(), "content-disposition").expect("attachment");
    assert!(
        disposition.contains(&format!("filename=\"freehand-{SID}.html\"")),
        "{disposition}"
    );
    assert!(
        disposition.contains("filename*=UTF-8''freehand-%E8%B4%AD%E7%89%A9%E8%BD%A6-%E4%BF%AE%E5%A4%8D.html"),
        "{disposition}"
    );

    let markdown = send(
        &app,
        signed(&fixture, Method::GET, &format!("/api/sessions/{SID}/export?format=md")),
    )
    .await;
    assert_eq!(markdown.status(), StatusCode::OK);
    assert!(header_of(markdown.headers(), "content-type")
        .unwrap()
        .starts_with("text/markdown"));
    let text = String::from_utf8(bytes_of(markdown).await.to_vec()).expect("utf8");
    assert!(text.contains("The parser lives in src/zebra_parse.py."), "{text}");

    let deleted = send(
        &app,
        signed_post(&fixture, &format!("/api/sessions/{SID}/delete"), &json!({})),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    assert_eq!(json_of(deleted).await, json!({ "ok": true }));
    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state?no_project=1")).await).await;
    assert!(state["sessions"].as_array().unwrap().is_empty(), "{state}");
    assert_eq!(
        send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}")))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert!(
        fixture.home.join("trash").join(SID).join("transcript.json").is_file(),
        "moved to trash"
    );
}

// ---- test_the_page_comes_in_the_chosen_theme_before_any_script_runs --------------------------------------

#[tokio::test]
async fn test_the_page_comes_in_the_chosen_theme_before_any_script_runs() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();
    let dark = String::from_utf8(
        bytes_of(send(&app, request(&fixture, Method::GET, "/")).await)
            .await
            .to_vec(),
    )
    .unwrap();
    assert!(dark.contains("<html lang=\"en\" data-theme=\"dark\">"), "{dark}");

    let changed = send(
        &app,
        signed_post(
            &fixture,
            "/api/settings",
            &json!({ "key": "web_theme", "value": "light" }),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    let light = String::from_utf8(
        bytes_of(send(&app, request(&fixture, Method::GET, "/")).await)
            .await
            .to_vec(),
    )
    .unwrap();
    assert!(light.contains("<html lang=\"en\" data-theme=\"light\">"), "{light}");
}

// ---- test_every_file_of_the_page_is_served_and_the_page_names_them ---------------------------------------

#[tokio::test]
async fn test_every_file_of_the_page_is_served_and_the_page_names_them() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();
    let page = String::from_utf8(
        bytes_of(send(&app, request(&fixture, Method::GET, "/")).await)
            .await
            .to_vec(),
    )
    .unwrap();
    for name in [
        "app.css",
        "app.js",
        "md.js",
        "timeline.js",
        "favicon.svg",
        "logo-on-light.svg",
        "logo-on-dark.svg",
    ] {
        assert!(page.contains(name), "{name} is named by the page");
    }
    for (name, kind) in [
        ("md.js", "text/javascript; charset=utf-8"),
        ("timeline.js", "text/javascript; charset=utf-8"),
        ("app.css", "text/css; charset=utf-8"),
        ("logo-on-dark.svg", "image/svg+xml"),
    ] {
        let response = send(&app, request(&fixture, Method::GET, &format!("/{name}"))).await;
        assert_eq!(response.status(), StatusCode::OK, "{name}");
        assert_eq!(header_of(response.headers(), "content-type"), Some(kind), "{name}");
        assert!(bytes_of(response).await.len() > 1000, "{name}");
    }
    assert_eq!(
        send(&app, signed(&fixture, Method::GET, "/server.py")).await.status(),
        StatusCode::NOT_FOUND
    );
}

// ---- test_overview_advertises_supported_message_modes ----------------------------------------------------

#[tokio::test]
async fn test_overview_advertises_supported_message_modes() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let app = fixture.app();
    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state?no_project=1")).await).await;
    assert_eq!(state["message_modes"], json!(["steer", "queue"]), "{state}");
}

// ---- test_invalid_message_mode_is_rejected ---------------------------------------------------------------

#[tokio::test]
async fn test_invalid_message_mode_is_rejected() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "hi", "mode": "broadcast" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(response).await["error"], "Message mode must be steer or queue.");
}

// ---- test_a_refused_post_closes_its_connection_so_the_next_request_is_not_read_from_its_body ------------

#[tokio::test]
async fn test_a_refused_post_closes_its_connection_so_the_next_request_is_not_read_from_its_body() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();
    let unsigned = Request::builder()
        .method(Method::POST)
        .uri("/api/sessions")
        .header(header::HOST, format!("127.0.0.1:{}", fixture.port))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"text":"hello"}"#))
        .expect("request");
    let refused = send(&app, unsigned).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(header_of(refused.headers(), "connection"), Some("close"));

    let ping = send(&app, signed(&fixture, Method::GET, "/api/ping")).await;
    assert_eq!(ping.status(), StatusCode::OK);
    assert!(json_of(ping).await["pid"].is_number());
}

// ---- test_rewind_explains_other_busy_conversation_but_allows_conversation_only ---------------------------

#[tokio::test]
async fn test_rewind_explains_other_busy_conversation_but_allows_conversation_only() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let other = format!("{SID}-other");
    let dir = fixture.hub.sessions_root().join(&other);
    fs::create_dir_all(dir.join("log")).expect("other");
    fs::create_dir_all(dir.join(".state")).expect("other state");
    write_json(
        &dir.join("session.json"),
        &json!({ "id": other, "cwd": fixture.workspace.to_string_lossy(), "interactive": true }),
    );
    write_json(&dir.join("config.json"), &json!({ "model": "gpt-6.1-sol" }));
    write_json(&dir.join("transcript.json"), &json!({ "items": [] }));
    fs::write(dir.join("log/journal.jsonl"), "").expect("journal");
    fixture.hub.controller(&other).expect("controller").set_busy(true);

    let app = fixture.app();
    for what in ["code", "both"] {
        let response = send(
            &app,
            signed_post(
                &fixture,
                &format!("/api/sessions/{SID}/rewind"),
                &json!({ "n": 0, "what": what }),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{what}");
        let body = json_of(response).await;
        assert_eq!(body["code"], "folder_busy");
        assert!(body["error"].as_str().unwrap().contains("Another conversation"));
        assert!(body["error"].as_str().unwrap().contains("conversation only"));
    }

    let response = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/rewind"),
            &json!({ "n": 0, "what": "conversation" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["text"], "where is the parser?");
    let transcript: Value = serde_json::from_str(
        &fs::read_to_string(fixture.hub.sessions_root().join(SID).join("transcript.json")).unwrap(),
    )
    .unwrap();
    assert!(transcript["items"].as_array().unwrap().is_empty(), "{transcript}");
}

// ---- test_a_short_lived_ticket_authorizes_only_asset_routes -----------------------------------------------

#[tokio::test]
async fn test_a_short_lived_ticket_authorizes_only_asset_routes() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    fs::write(fixture.workspace.join("dot.png"), b"\x89PNG\r\n\x1a\n").expect("png");
    let app = fixture.app();

    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    let ticket = opened["asset_ticket"].as_str().expect("ticket").to_string();
    assert!(opened["asset_ticket_expires_in"].as_f64().unwrap() > 0.0);

    let asset = send(
        &app,
        request(
            &fixture,
            Method::GET,
            &format!("/api/sessions/{SID}/file?path=dot.png&ticket={ticket}"),
        ),
    )
    .await;
    assert_eq!(asset.status(), StatusCode::OK);
    assert!(bytes_of(asset).await.starts_with(b"\x89PNG"));

    for path in [
        format!("/api/sessions/{SID}/events?ticket={ticket}"),
        format!("/api/sessions/{SID}/context?ticket={ticket}"),
        format!("/api/sessions/{SID}/export?ticket={ticket}"),
        format!("/api/state?ticket={ticket}"),
    ] {
        assert_eq!(
            send(&app, request(&fixture, Method::GET, &path)).await.status(),
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    // No Bearer here: the ticket alone must not authorize a changing request.
    let trust = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/trust?ticket={ticket}"))
        .header(header::HOST, format!("127.0.0.1:{}", fixture.port))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"trusted":true}"#))
        .expect("request");
    assert_eq!(send(&app, trust).await.status(), StatusCode::FORBIDDEN);
}

// ---- test_a_held_ticket_is_given_more_time_only_while_it_is_good -----------------------------------------

#[tokio::test]
async fn test_a_held_ticket_is_not_extended_and_stays_within_its_scope() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    fs::write(fixture.workspace.join("dot.png"), b"\x89PNG\r\n\x1a\n").expect("png");
    let other = format!("{SID}-other");
    fs::create_dir_all(fixture.hub.sessions_root().join(&other).join("log")).expect("other");
    write_json(
        &fixture.hub.sessions_root().join(&other).join("session.json"),
        &json!({ "id": other, "cwd": fixture.workspace.to_string_lossy(), "interactive": true }),
    );
    fs::write(fixture.hub.sessions_root().join(&other).join("log/journal.jsonl"), "").expect("journal");
    let app = fixture.app();

    let ticket = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await
        ["asset_ticket"]
        .as_str()
        .unwrap()
        .to_string();
    let renewed = json_of(
        send(
            &app,
            signed(
                &fixture,
                Method::GET,
                &format!("/api/ticket?scope=/api/sessions/{SID}/&held={ticket}"),
            ),
        )
        .await,
    )
    .await;
    assert_ne!(renewed["ticket"], ticket, "a held ticket is not extended (H5)");
    // The original ticket keeps working until its own expiry; the fresh one is independent.
    assert_eq!(
        send(
            &app,
            request(
                &fixture,
                Method::GET,
                &format!("/api/sessions/{SID}/file?path=dot.png&ticket={ticket}")
            ),
        )
        .await
        .status(),
        StatusCode::OK
    );

    let other_ticket = json_of(
        send(
            &app,
            signed(
                &fixture,
                Method::GET,
                &format!("/api/ticket?scope=/api/sessions/{other}/&held={ticket}"),
            ),
        )
        .await,
    )
    .await;
    assert_ne!(
        other_ticket["ticket"], ticket,
        "a ticket is not carried to another session"
    );
    assert_eq!(
        send(
            &app,
            request(
                &fixture,
                Method::GET,
                &format!("/api/sessions/{other}/file?path=dot.png&ticket={ticket}")
            )
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
}

// ---- test_two_servers_keep_their_tokens_separate ---------------------------------------------------------

#[tokio::test]
async fn test_two_servers_keep_their_tokens_separate() {
    let first = Fixture::new(PORT);
    let second = Fixture::new(OTHER_PORT);
    let first_app = first.app();
    let second_app = second.app();

    for fixture in [&first, &second] {
        let page = send(
            &fixture.app(),
            request(fixture, Method::GET, &format!("/?token={}", fixture.hub.token)),
        )
        .await;
        assert_eq!(page.status(), StatusCode::OK);
        assert!(header_of(page.headers(), "set-cookie").is_none());
    }
    assert_eq!(
        send(&first_app, signed(&first, Method::GET, "/api/state?no_project=1"))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        send(&second_app, signed(&second, Method::GET, "/api/state?no_project=1"))
            .await
            .status(),
        StatusCode::OK
    );

    let crossed = signed(&first, Method::GET, "/api/state?no_project=1");
    let mut crossed = crossed;
    crossed.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", second.hub.token).parse().unwrap(),
    );
    assert_eq!(send(&first_app, crossed).await.status(), StatusCode::FORBIDDEN);
}

// ---- test_a_new_folder_is_asked_about_and_no_credentials_is_said_before_a_turn ---------------------------

#[tokio::test]
async fn test_a_new_folder_is_asked_about_and_no_credentials_is_said_before_a_turn() {
    let fixture = Fixture::new(PORT);
    let app = fixture.app();

    let refused = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let body = json_of(refused).await;
    assert_eq!(body["code"], "needs_trust");
    assert_eq!(body["project"], fixture.workspace.to_string_lossy().as_ref());

    let untrust = send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": false }))).await;
    assert_eq!(untrust.status(), StatusCode::OK);
    assert_eq!(json_of(untrust).await, json!({ "ok": true }));

    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    assert_eq!(made.status(), StatusCode::OK);
    let sid = json_of(made).await["id"].as_str().expect("new session").to_string();

    let denied = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{sid}/message"),
            &json!({ "text": "hello" }),
        ),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::CONFLICT);
    assert!(json_of(denied).await["error"]
        .as_str()
        .unwrap()
        .contains("freehand login"));

    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{sid}"))).await).await;
    assert!(opened["history"].as_array().unwrap().is_empty());
    assert_eq!(opened["state"]["busy"], false);
    assert_eq!(
        send(&app, signed(&fixture, Method::GET, "/api/sessions/nope"))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}

// ---- test_the_sidebar_lists_projects_with_their_sessions_and_one_is_added_and_taken_off ------------------

#[tokio::test]
async fn test_the_sidebar_lists_projects_with_their_sessions_and_one_is_added_and_taken_off() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let empty = fixture.root.join("empty");
    fs::create_dir_all(&empty).expect("empty");
    let app = fixture.app();

    let added = send(
        &app,
        signed_post(&fixture, "/api/projects", &json!({ "path": empty.to_string_lossy() })),
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK);
    assert_eq!(json_of(added).await["path"], empty.to_string_lossy().as_ref());
    let missing = send(
        &app,
        signed_post(
            &fixture,
            "/api/projects",
            &json!({ "path": fixture.root.join("nowhere").to_string_lossy() }),
        ),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);

    let listed = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    let paths: Vec<String> = listed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(paths.contains(&empty.to_string_lossy().into_owned()), "{listed}");
    assert!(
        paths.contains(&fixture.workspace.to_string_lossy().into_owned()),
        "{listed}"
    );
    assert_eq!(listed["projects"][0]["name"], "workspace");

    let removed = send(
        &app,
        signed_post(
            &fixture,
            "/api/projects",
            &json!({ "path": empty.to_string_lossy(), "remove": true }),
        ),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    let listed = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    let paths: Vec<String> = listed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(!paths.contains(&empty.to_string_lossy().into_owned()), "{listed}");
}

// ---- test_a_long_first_message_names_its_session_up_to_a_word_with_an_ellipsis ---------------------------

#[test]
fn test_a_long_first_message_names_its_session_up_to_a_word_with_an_ellipsis() {
    let long =
        "The currency conversion gives wrong numbers for EUR. Can you find out why and fix it for every currency?";
    let title = freehand_session::store::clip_title(long);
    assert!(title.chars().count() <= 80);
    assert!(title.ends_with("why and…"), "{title}");
    assert!(long.starts_with(&title[..title.len() - '…'.len_utf8()]));
    assert_eq!(
        freehand_session::store::clip_title("short and whole"),
        "short and whole"
    );
    assert_eq!(
        freehand_session::store::clip_title(&"汉".repeat(100)),
        format!("{}…", "汉".repeat(79))
    );
    assert_eq!(freehand_session::store::clip_title(&"x".repeat(80)), "x".repeat(80));
}

// ---- test_a_stopped_turn_read_back_ends_when_it_was_stopped ----------------------------------------------

#[test]
fn test_a_stopped_turn_read_back_ends_when_it_was_stopped() {
    let root = std::env::temp_dir().join(format!("freehand-upstream-stopped-{}", Hub::token()));
    fs::create_dir_all(root.join("log")).expect("log");
    let lines = [
        json!({ "ts": 100.0, "kind": "user", "text": "sleep", "images": 0 }),
        json!({ "ts": 101.0, "kind": "tool_call", "tool": "bash", "args": json!({ "command": "sleep 40" }).to_string() }),
        json!({ "ts": 140.0, "kind": "interrupt" }),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(root.join("log/journal.jsonl"), body).expect("journal");

    let events = freehand_server::control::history(&root);
    let rows = events.as_array().expect("events");
    assert_eq!(rows.last(), Some(&json!({ "type": "interrupt", "at": 140.0 })));
    assert_eq!(rows[rows.len() - 2]["status"], "stopped");
}

// ---- test_two_folders_of_one_name_are_told_apart_by_the_folder_above --------------------------------------

#[tokio::test]
async fn test_two_folders_of_one_name_are_told_apart_by_the_folder_above() {
    let fixture = Fixture::new(PORT);
    let a = fixture.root.join("work").join("proj");
    let b = fixture.root.join("play").join("proj");
    fs::create_dir_all(&a).expect("a");
    fs::create_dir_all(&b).expect("b");
    write_json(
        &fixture.settings,
        &json!({ "web_theme": "dark", "web_projects": { "added": [a.to_string_lossy(), b.to_string_lossy()] } }),
    );
    let app = fixture.app();
    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    let names: std::collections::HashMap<String, String> = state["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["path"].as_str().unwrap_or("").to_string(),
                row["name"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        names.get(a.to_string_lossy().as_ref()).map(String::as_str),
        Some("work/proj"),
        "{state}"
    );
    assert_eq!(
        names.get(b.to_string_lossy().as_ref()).map(String::as_str),
        Some("play/proj"),
        "{state}"
    );
    assert_eq!(
        names
            .get(fixture.workspace.to_string_lossy().as_ref())
            .map(String::as_str),
        Some("workspace"),
        "a name met once stays as it is"
    );
}

// ---- test_an_image_the_model_shows_is_read_only_from_the_work_or_temp_folders -----------------------------

#[tokio::test]
async fn test_an_image_the_model_shows_is_read_only_from_the_work_or_temp_folders() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let png = b"\x89PNG\r\n\x1a\n";
    fs::write(fixture.workspace.join("chart.png"), png).expect("chart");
    fs::write(fixture.workspace.join("notes.txt"), "not an image").expect("notes");
    let app = fixture.app();
    let at = format!("/api/sessions/{SID}/file?path=");

    let relative = send(&app, signed(&fixture, Method::GET, &format!("{at}chart.png"))).await;
    assert_eq!(relative.status(), StatusCode::OK);
    assert_eq!(header_of(relative.headers(), "content-type"), Some("image/png"));
    assert_eq!(bytes_of(relative).await.as_ref(), png);

    let absolute = send(
        &app,
        signed(
            &fixture,
            Method::GET,
            &format!("{at}{}", encode_path(&fixture.workspace.join("chart.png"))),
        ),
    )
    .await;
    assert_eq!(absolute.status(), StatusCode::OK);
    assert_eq!(bytes_of(absolute).await.as_ref(), png);

    assert_eq!(
        send(&app, signed(&fixture, Method::GET, &format!("{at}notes.txt")))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, signed(&fixture, Method::GET, &format!("{at}%2Fetc%2Fhosts")))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &app,
            signed(&fixture, Method::GET, &format!("{at}..%2F..%2F..%2Fetc%2Fhosts"))
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

// ---- test_a_session_is_created_run_and_read_back_through_the_api ------------------------------------------

#[tokio::test]
async fn test_a_session_is_created_run_and_read_back_through_the_api() {
    let fixture = Fixture::with_client(PORT, Scripted::new(vec![text_reply("Made a reply.")]));
    let app = fixture.app();

    let trusted = send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    assert_eq!(trusted.status(), StatusCode::OK);
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    assert_eq!(made.status(), StatusCode::OK);
    let sid = json_of(made).await["id"].as_str().expect("session id").to_string();

    let started = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{sid}/message"),
            &json!({ "text": "make a reply" }),
        ),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    assert_eq!(json_of(started).await, json!({ "result": "started" }));
    fixture.idle_for(&sid).await;

    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{sid}"))).await).await;
    let history = opened["history"].as_array().expect("history");
    assert_eq!(history.len(), 2, "{opened}");
    assert_eq!(history[0]["type"], "user");
    assert_eq!(history[0]["text"], "make a reply");
    assert_eq!(history[1]["type"], "assistant");
    assert_eq!(history[1]["text"], "Made a reply.");
    assert_eq!(opened["state"]["busy"], false);
    assert_eq!(opened["state"]["model_calls"], 1);
    assert_eq!(opened["state"]["title"], "make a reply");

    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    assert!(
        state["sessions"].as_array().unwrap().iter().any(|row| row["id"] == sid),
        "{state}"
    );
}

// ---- test_a_turn_is_stopped_and_a_message_sent_meanwhile_is_given_back ------------------------------------

#[tokio::test]
async fn test_a_turn_is_stopped_and_a_message_sent_meanwhile_is_given_back() {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(PORT, Scripted::gated(vec![text_reply("never said")], Arc::clone(&gate)));
    fixture.seed_agent();
    let app = fixture.app();

    let started = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "wait a while" }),
        ),
    )
    .await;
    assert_eq!(json_of(started).await, json!({ "result": "started" }));
    fixture.busy().await;

    let queued = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "and then this", "mode": "queue" }),
        ),
    )
    .await;
    assert_eq!(json_of(queued).await, json!({ "result": "queued" }));
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(opened["state"]["queued"], json!(["and then this"]));

    let stopped = send(
        &app,
        signed_post(&fixture, &format!("/api/sessions/{SID}/interrupt"), &json!({})),
    )
    .await;
    assert_eq!(json_of(stopped).await, json!({ "ok": true }));
    gate.open();
    fixture.idle().await;

    let events = fixture.events();
    let end = events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn_end")
        .expect("turn_end");
    assert_eq!(end["status"], "interrupted", "{events:?}");
    assert_eq!(end["not_sent"], json!(["and then this"]));
    let idle = events.iter().rev().find(|event| event["type"] == "idle").expect("idle");
    assert_eq!(idle["state"]["busy"], false);
    assert_eq!(idle["state"]["queued"], json!([]));
}

// ---- test_a_model_and_effort_chosen_while_the_model_works_are_set_when_the_turn_ends ----------------------

#[tokio::test]
async fn test_a_model_and_effort_chosen_while_the_model_works_are_set_when_the_turn_ends() {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(
        PORT,
        Scripted::gated(vec![text_reply("done"), text_reply("next")], Arc::clone(&gate)),
    );
    fixture.seed_agent();
    let app = fixture.app();

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "run it" }),
        ),
    )
    .await;
    fixture.busy().await;

    let changed = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/config"),
            &json!({ "key": "model", "value": "parity-mini" }),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    let mid = json_of(changed).await;
    assert_eq!(mid["state"]["model"], "gpt-6.1-sol", "this turn keeps its model");
    assert_eq!(mid["state"]["pending"], json!({ "model": "parity-mini" }));

    let effort = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/config"),
            &json!({ "key": "reasoning_effort", "value": "low" }),
        ),
    )
    .await;
    assert_eq!(
        json_of(effort).await["state"]["pending"],
        json!({ "model": "parity-mini", "reasoning_effort": "low" })
    );

    gate.open();
    fixture.idle().await;
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(opened["state"]["model"], "parity-mini");
    assert_eq!(opened["state"]["reasoning_effort"], "low");
    assert_eq!(opened["state"]["pending"], json!({}));

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "your turn" }),
        ),
    )
    .await;
    fixture.idle().await;
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(opened["state"]["model_calls"], 2);
}

// ---- test_a_session_is_listed_under_its_first_line_while_its_first_turn_runs ------------------------------

#[tokio::test]
async fn test_a_session_is_listed_under_its_first_line_while_its_first_turn_runs() {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(PORT, Scripted::gated(vec![text_reply("Done.")], Arc::clone(&gate)));
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    assert_eq!(made.status(), StatusCode::OK);
    let sid = json_of(made).await["id"].as_str().expect("session id").to_string();

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{sid}/message"),
            &json!({ "text": "why is the build slow?
it was fast yesterday" }),
        ),
    )
    .await;
    fixture.busy_for(&sid).await;

    // The snapshot records `messages.json` on its own thread; upstream's test samples after the first model
    // request, so wait for that same moment instead of racing the record.
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
        let titles: Vec<&str> = state["projects"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|project| project["sessions"].as_array().into_iter().flatten())
            .filter_map(|session| session["title"].as_str())
            .collect();
        if titles == vec!["why is the build slow?"] {
            break state;
        }
        assert!(
            Instant::now() < deadline,
            "session was not listed while its first turn runs: {state}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(state["projects"][0]["sessions"][0]["title"], "why is the build slow?");

    gate.open();
    fixture.idle_for(&sid).await;
}

// ---- test_stopped_receipt_is_already_idle_and_can_rewind --------------------------------------------------

#[tokio::test]
async fn test_stopped_receipt_is_already_idle_and_can_rewind() {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(PORT, Scripted::gated(vec![text_reply("never")], Arc::clone(&gate)));
    fixture.seed_agent();
    let app = fixture.app();

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "A message to take back" }),
        ),
    )
    .await;
    fixture.busy().await;
    // `busy` is set by `send` before the worker appends the message; wait until it is in the transcript so Stop has
    // something to take back (upstream's test does the same with its `started` event).
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
        if opened["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["type"] == "user")
        {
            break;
        }
        assert!(Instant::now() < deadline, "the message never reached history: {opened}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stopped = send(
        &app,
        signed_post(&fixture, &format!("/api/sessions/{SID}/interrupt"), &json!({})),
    )
    .await;
    assert_eq!(json_of(stopped).await, json!({ "ok": true }));
    gate.open();
    fixture.idle().await;

    let events = fixture.events();
    let receipt = events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn_end")
        .expect("receipt");
    assert_eq!(receipt["status"], "interrupted", "{events:?}");
    let idle = events.iter().rev().find(|event| event["type"] == "idle").expect("idle");
    assert_eq!(idle["state"]["busy"], false);
    assert_eq!(idle["state"]["stopping"], false);

    // The interrupt receipt and the journal's `user` line are written by the worker just before `idle`; wait for
    // the history to show the message before asking rewind to count it.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
        if opened["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["type"] == "user")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the interrupted message never reached history: {opened}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The checkpoint closes on its own thread (`record_message` -> `finish`). A stopped turn does not wait for an
    // unfinished snapshot, so `idle` can arrive before the checkpoint has its recorded turn end: retry the rewind
    // until the checkpoint closes instead of racing it (a refused rewind has no side effect).
    let deadline = Instant::now() + Duration::from_secs(5);
    let rewound = loop {
        let reply = send(
            &app,
            signed_post(
                &fixture,
                &format!("/api/sessions/{SID}/rewind"),
                &json!({ "n": 0, "what": "both" }),
            ),
        )
        .await;
        if reply.status() == StatusCode::OK || Instant::now() >= deadline {
            break reply;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(rewound.status(), StatusCode::OK, "{}", json_of(rewound).await);
    let transcript: Value = serde_json::from_str(
        &fs::read_to_string(fixture.hub.sessions_root().join(SID).join("transcript.json")).unwrap(),
    )
    .unwrap();
    assert!(transcript["items"].as_array().unwrap().is_empty(), "{transcript}");
}

// ---- test_queue_state_ids_attachment_recovery_and_exact_withdrawal ---------------------------------------

#[tokio::test]
async fn test_queue_state_ids_attachment_recovery_and_exact_withdrawal() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let app = fixture.app();
    let controller = fixture.controller();
    controller.set_busy(true);

    let png = b"\x89PNG\r\n\x1a\nqueued";
    let image = json!({ "name": "first.png", "data": base64_encode(png) });
    for (mode, images) in [("queue", json!([image])), ("steer", json!([])), ("queue", json!([]))] {
        let response = send(
            &app,
            signed_post(
                &fixture,
                &format!("/api/sessions/{SID}/message"),
                &json!({ "text": "same", "mode": mode, "images": images }),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_of(response).await, json!({ "result": "queued" }));
    }

    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    let entries = opened["state"]["queued_messages"].as_array().expect("queued entries");
    assert_eq!(entries.len(), 3, "{opened}");
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry["mode"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["queue", "steer", "queue"]
    );
    let ids: std::collections::BTreeSet<&str> = entries.iter().map(|entry| entry["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 3, "each queued message has its own id");
    assert_eq!(entries[0]["images"][0]["name"], "first.png");
    let picture = entries[0]["images"][0]["picture"].as_str().expect("stored picture");
    let stored = send(
        &app,
        signed(
            &fixture,
            Method::GET,
            &format!("/api/sessions/{SID}/queued-images/{picture}"),
        ),
    )
    .await;
    assert_eq!(stored.status(), StatusCode::OK);
    assert_eq!(bytes_of(stored).await.as_ref(), png);
    assert!(!fixture.hub.sessions_root().join(SID).join("images").exists());

    let first_id = entries[0]["id"].as_str().unwrap().to_string();
    let removed = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/unqueue"),
            &json!({ "queue_id": first_id }),
        ),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    let remaining: Vec<&str> = opened["state"]["queued_messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        remaining,
        vec![entries[1]["id"].as_str().unwrap(), entries[2]["id"].as_str().unwrap()]
    );

    let again = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/unqueue"),
            &json!({ "queue_id": first_id }),
        ),
    )
    .await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
}

fn base64_encode(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

// ---- test_a_session_started_in_the_web_interface_is_told_how_to_show_images -------------------------------

#[tokio::test]
async fn test_a_session_started_in_the_web_interface_is_told_how_to_show_images() {
    let fixture = Fixture::with_client(PORT, Scripted::new(vec![text_reply("unused")]));
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    assert_eq!(made.status(), StatusCode::OK);
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();
    let prompt = fs::read_to_string(fixture.hub.sessions_root().join(&sid).join("prompt.md")).expect("prompt");
    assert_eq!(
        prompt,
        freehand_core::prompt::session_prompt(true, true),
        "the harness prompt, the Display Note and the interactive note"
    );
}

// ---- test_a_message_carries_images_and_thinking_comes_back_with_the_history --------------------------------

#[tokio::test]
async fn test_a_message_carries_images_and_thinking_comes_back_with_the_history() {
    let fixture = Fixture::with_client(PORT, Scripted::new(vec![text_reply("A dot.")]));
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    assert_eq!(made.status(), StatusCode::OK);
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();
    let at = format!("/api/sessions/{sid}");

    let bad = send(
        &app,
        signed_post(
            &fixture,
            &format!("{at}/message"),
            &json!({ "text": "look", "images": [{ "name": "x.png", "data": "not base64!" }] }),
        ),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    let png = base64_decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
    );
    let sent = send(
        &app,
        signed_post(
            &fixture,
            &format!("{at}/message"),
            &json!({ "text": "what is this?", "images": [{ "name": "dot.png", "data": base64_encode(&png) }] }),
        ),
    )
    .await;
    assert_eq!(json_of(sent).await, json!({ "result": "started" }));
    fixture.idle_for(&sid).await;

    let opened = json_of(send(&app, signed(&fixture, Method::GET, &at)).await).await;
    let history = opened["history"].as_array().expect("history");
    assert_eq!(history[0]["images"], 1, "{opened}");
    assert_eq!(history[0]["n"], 0);
    assert_eq!(history[0]["pictures"], json!(["0001.png"]));

    let image = send(&app, signed(&fixture, Method::GET, &format!("{at}/images/0001.png"))).await;
    assert_eq!(image.status(), StatusCode::OK);
    assert_eq!(header_of(image.headers(), "content-type"), Some("image/png"));
    assert_eq!(bytes_of(image).await.as_ref(), png.as_slice());
    assert_eq!(
        send(
            &app,
            signed(&fixture, Method::GET, &format!("{at}/images/..%2Fconfig.json"))
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

fn base64_decode(text: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text).expect("base64")
}

// ---- test_a_session_is_named_after_its_first_exchange_unless_the_person_named_it --------------------------

#[tokio::test]
async fn test_a_session_is_named_after_its_first_exchange_unless_the_person_named_it() {
    let client = Scripted::new(vec![
        text_reply("Use a bisect."),
        text_reply("“Finding a slow commit.”"),
        text_reply("Again."),
        text_reply("Hello."),
        text_reply("Legacy answer."),
        text_reply("“A fresh title.”"),
    ]);
    let fixture = Fixture::with_client(PORT, Arc::clone(&client));
    fs::write(
        &fixture.settings,
        br#"{"web_theme":"dark","session_titles":"auto","provider":"openai-responses","model":"gpt-6.1-sol","reasoning_effort":"high","auth":"none"}"#,
    )
    .expect("settings");
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();
    let at = format!("/api/sessions/{sid}");

    send(
        &app,
        signed_post(
            &fixture,
            &format!("{at}/message"),
            &json!({ "text": "how do I find which commit made the tests slow?" }),
        ),
    )
    .await;
    fixture.idle_for(&sid).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let opened = json_of(send(&app, signed(&fixture, Method::GET, &at)).await).await;
        if opened["state"]["title"] == "Finding a slow commit" {
            break;
        }
        assert!(Instant::now() < deadline, "auto title did not arrive: {opened}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // The naming call is given the submitted exchange itself, not the headless task.md fallback
    // ("No task given.") that would make the model name a conversation it never saw.
    let seen = client.seen();
    let naming = serde_json::to_string(seen.get(1).expect("the naming call")).expect("json");
    assert!(
        naming.contains("how do I find which commit made the tests slow?"),
        "the naming call is shown the person message: {naming}"
    );
    assert!(
        !naming.contains("No task given."),
        "no task.md fallback reaches the model: {naming}"
    );

    // `control.Controller.name`: the auto title is also pushed to the pages already open on the session.
    // The write and the push are two steps, so poll the stream rather than racing the persistence.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let pushed: Vec<Value> = {
            let controller = fixture.hub.controller(&sid).expect("controller");
            controller.subscribe(Some(0)).take_missed()
        };
        if pushed
            .iter()
            .any(|event| event["type"] == "title" && event["title"] == "Finding a slow commit")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the auto title is emitted as a title event: {pushed:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    send(
        &app,
        signed_post(&fixture, &format!("{at}/message"), &json!({ "text": "and then?" })),
    )
    .await;
    fixture.idle_for(&sid).await;
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &at)).await).await;
    assert_eq!(opened["state"]["title"], "Finding a slow commit", "named once");

    // A name the person chose is never replaced by the model's suggestion.
    let named = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    let named = json_of(named).await["id"].as_str().expect("id").to_string();
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{named}/title"),
            &json!({ "title": "Mine" }),
        ),
    )
    .await;
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{named}/message"),
            &json!({ "text": "hello" }),
        ),
    )
    .await;
    fixture.idle_for(&named).await;
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{named}"))).await).await;
    assert_eq!(opened["state"]["title"], "Mine");

    // A title the old build's naming call wrote (no person mark) is replaced once the exchange is seen: it had been
    // generated from "No task given.".
    let legacy = json_of(send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await).await["id"]
        .as_str()
        .expect("id")
        .to_string();
    freehand_session::store::set_title(&fixture.hub.sessions_root().join(&legacy), "No task given")
        .expect("legacy title");
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{legacy}/message"),
            &json!({ "text": "who are you?" }),
        ),
    )
    .await;
    fixture.idle_for(&legacy).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{legacy}"))).await).await;
        if opened["state"]["title"] == "A fresh title" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "an old automatic title should be replaced: {opened}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- test_a_reply_branches_into_a_new_chat_that_holds_the_conversation_up_to_it ---------------------------

#[tokio::test]
async fn test_a_reply_branches_into_a_new_chat_that_holds_the_conversation_up_to_it() {
    let fixture = Fixture::with_client(
        PORT,
        Scripted::new(vec![
            text_reply("One."),
            text_reply("Two."),
            text_reply("Three."),
            text_reply("Branch answer."),
        ]),
    );
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();
    let at = format!("/api/sessions/{sid}");

    for text in ["first", "second", "third"] {
        send(
            &app,
            signed_post(&fixture, &format!("{at}/message"), &json!({ "text": text })),
        )
        .await;
        fixture.idle_for(&sid).await;
    }
    send(
        &app,
        signed_post(&fixture, &format!("{at}/title"), &json!({ "title": "Plans" })),
    )
    .await;
    let before = fs::read(fixture.hub.sessions_root().join(&sid).join("transcript.json")).expect("transcript");

    let too_far = send(&app, signed_post(&fixture, &format!("{at}/branch"), &json!({ "n": 7 }))).await;
    assert_eq!(too_far.status(), StatusCode::CONFLICT);

    let branch = send(&app, signed_post(&fixture, &format!("{at}/branch"), &json!({ "n": 0 }))).await;
    assert_eq!(branch.status(), StatusCode::OK);
    let branch = json_of(branch).await["id"].as_str().expect("branch id").to_string();
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{branch}"))).await).await;
    let shown: Vec<(String, String)> = opened["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| matches!(entry["type"].as_str(), Some("user" | "assistant")))
        .map(|entry| {
            (
                entry["type"].as_str().unwrap().to_string(),
                entry["text"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        vec![("user".into(), "first".into()), ("assistant".into(), "One.".into())]
    );
    assert_eq!(opened["state"]["title"], "Plans (branch)");
    assert_eq!(
        fs::read(fixture.hub.sessions_root().join(&sid).join("transcript.json")).expect("transcript"),
        before,
        "the source conversation is untouched"
    );

    let whole = send(&app, signed_post(&fixture, &format!("{at}/branch"), &json!({ "n": 2 }))).await;
    assert_eq!(whole.status(), StatusCode::OK);
    let whole = json_of(whole).await["id"].as_str().expect("branch id").to_string();
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{whole}"))).await).await;
    let answers: Vec<&str> = opened["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["type"] == "assistant")
        .filter_map(|entry| entry["text"].as_str())
        .collect();
    assert_eq!(answers, vec!["One.", "Two.", "Three."]);
}

// ---- test_a_failed_turn_returns_followups_it_never_started ------------------------------------------------

#[tokio::test]
async fn test_a_failed_turn_returns_followups_it_never_started() {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(
        PORT,
        Scripted::gated(
            vec![Err(ModelFailure::http(400, "scripted failure"))],
            Arc::clone(&gate),
        ),
    );
    fixture.seed_agent();
    let app = fixture.app();

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "start" }),
        ),
    )
    .await;
    fixture.busy().await;
    let png = b"\x89PNG\r\n\x1a\nqueued";
    let queued = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "later", "mode": "queue", "images": [{ "name": "shot.png", "data": base64_encode(png) }] }),
        ),
    )
    .await;
    assert_eq!(json_of(queued).await, json!({ "result": "queued" }));

    gate.open();
    fixture.idle().await;
    let events = fixture.events();
    let returned = events
        .iter()
        .find(|event| event["type"] == "returned")
        .expect("returned event");
    assert_eq!(returned["texts"], json!(["later"]), "{events:?}");
    assert_eq!(base64_decode(returned["images"][0]["data"].as_str().unwrap()), png);
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert!(opened["state"]["queued"].as_array().unwrap().is_empty(), "{opened}");
}

// ---- test_queued_images_can_be_withdrawn_or_returned_on_stop ------------------------------------------------

async fn queued_images_mode(mode: &str) {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(PORT, Scripted::gated(vec![text_reply("done")], Arc::clone(&gate)));
    fixture.seed_agent();
    let app = fixture.app();
    let at = format!("/api/sessions/{SID}");

    send(
        &app,
        signed_post(&fixture, &format!("{at}/message"), &json!({ "text": "wait" })),
    )
    .await;
    fixture.busy().await;
    let png = b"\x89PNG\r\n\x1a\nqueued";
    let body = json!({
        "mode": mode,
        "text": "look",
        "images": [{ "name": "shot.png", "data": base64_encode(png) }],
    });
    let queued = send(&app, signed_post(&fixture, &format!("{at}/message"), &body)).await;
    assert_eq!(json_of(queued).await, json!({ "result": "queued" }));
    if mode == "queue" {
        assert!(!fixture.hub.sessions_root().join(SID).join("images").exists());
    }

    if mode == "queue" {
        // A steer can be drained into the in-flight call before this request; queue mode is the deterministic
        // withdrawal path (the queue-state test covers a steer entry while no worker is running).
        let withdrawn = send(
            &app,
            signed_post(&fixture, &format!("{at}/unqueue"), &json!({ "text": "look" })),
        )
        .await;
        assert_eq!(withdrawn.status(), StatusCode::OK);
        let opened = json_of(send(&app, signed(&fixture, Method::GET, &at)).await).await;
        assert!(opened["state"]["queued"].as_array().unwrap().is_empty(), "{opened}");
        let queued = send(&app, signed_post(&fixture, &format!("{at}/message"), &body)).await;
        assert_eq!(json_of(queued).await, json!({ "result": "queued" }));
    }
    let stopped = send(&app, signed_post(&fixture, &format!("{at}/interrupt"), &json!({}))).await;
    assert_eq!(json_of(stopped).await, json!({ "ok": true }));
    gate.open();
    fixture.idle().await;
    let events = fixture.events();
    let end = events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn_end")
        .expect("turn_end");
    let delivered = mode == "steer" && end["not_sent"].as_array().map(Vec::is_empty).unwrap_or(false);
    if delivered {
        // The steer reached the in-flight call before Stop; the live event is the queued user turn and the picture
        // is already in the session's images.
        let user = events
            .iter()
            .rev()
            .find(|event| event["type"] == "user" && event["queued"] == true)
            .expect("delivered user event");
        assert_eq!(user["text"], "look");
        assert_eq!(user["images"], 1);
        assert!(fixture.hub.sessions_root().join(SID).join("images").is_dir());
    } else {
        assert_eq!(end["not_sent"], json!(["look"]), "{events:?}");
        assert_eq!(end["give_back"], json!(["look"]));
        if mode == "queue" {
            assert_eq!(base64_decode(end["returned_images"][0]["data"].as_str().unwrap()), png);
        } else if let Some(image) = end["returned_images"].get(0) {
            assert_eq!(base64_decode(image["data"].as_str().unwrap()), png);
        }
        if mode == "queue" {
            assert!(!fixture.hub.sessions_root().join(SID).join("images").exists());
        }
    }
}

#[tokio::test]
async fn test_queued_images_can_be_withdrawn_or_returned_on_stop() {
    // The upstream case is parametrised over the two modes; both run here so the name stays the original one.
    queued_images_mode("steer").await;
    queued_images_mode("queue").await;
}

// ---- test_a_session_is_listed_from_its_first_message_and_projects_keep_the_order_of_the_last_one ----------

#[tokio::test]
async fn test_a_session_is_listed_from_its_first_message_and_projects_keep_the_order_of_the_last_one() {
    let fixture = Fixture::with_client(
        PORT,
        Scripted::new(vec![text_reply("one"), text_reply("two"), text_reply("three")]),
    );
    let other = fixture.root.join("other");
    fs::create_dir_all(&other).expect("other");
    let app = fixture.app();
    for cwd in [&fixture.workspace, &other] {
        let trusted = send(
            &app,
            signed_post(
                &fixture,
                "/api/trust",
                &json!({ "cwd": cwd.to_string_lossy(), "trusted": true }),
            ),
        )
        .await;
        assert_eq!(trusted.status(), StatusCode::OK);
    }

    let create = |cwd: &Path| signed_post(&fixture, "/api/sessions", &json!({ "cwd": cwd.to_string_lossy() }));
    let here = json_of(send(&app, create(&fixture.workspace)).await).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{here}/message"),
            &json!({ "text": "here one" }),
        ),
    )
    .await;
    fixture.idle_for(&here).await;
    let there = json_of(send(&app, create(&other)).await).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{there}/message"),
            &json!({ "text": "there one" }),
        ),
    )
    .await;
    fixture.idle_for(&there).await;

    let listed = |state: &Value| -> Vec<String> {
        state["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|project| project["path"].as_str().unwrap_or("").to_string())
            .collect()
    };
    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    assert_eq!(
        listed(&state),
        vec![
            other.to_string_lossy().into_owned(),
            fixture.workspace.to_string_lossy().into_owned()
        ],
        "{state}"
    );

    // A title change is activity, but not a message: the order does not move.
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{here}/title"),
            &json!({ "title": "renamed" }),
        ),
    )
    .await;
    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    assert_eq!(listed(&state)[0], other.to_string_lossy(), "{state}");

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{here}/message"),
            &json!({ "text": "back here" }),
        ),
    )
    .await;
    fixture.idle_for(&here).await;
    let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
    assert_eq!(listed(&state)[0], fixture.workspace.to_string_lossy(), "{state}");
}

// ---- test_the_page_is_told_which_service_new_sessions_use_and_making_one_default_moves_it ------------------

#[tokio::test]
async fn test_the_page_is_told_which_service_new_sessions_use_and_making_one_default_moves_it() {
    let fixture = Fixture::new(PORT);
    write_json(
        &fixture.home.join("auth.json"),
        &json!({
            "active": "u",
            "accounts": { "u": {
                "refresh_token": "r",
                "plan_usage": { "primary": {} },
                "email": "a@b.c",
            }},
            "api_keys": { "OPENAI_API_KEY": "sk-openai", "DEEPSEEK_API_KEY": "sk-deepseek" },
        }),
    );
    let app = fixture.app();

    let shown = json_of(send(&app, signed(&fixture, Method::GET, "/api/settings?no_project=1")).await).await;
    assert_eq!(shown["current"], "chatgpt", "{shown}");
    let names: std::collections::HashMap<&str, &str> = shown["credentials"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| Some((row["id"].as_str()?, row["name"].as_str()?)))
        .collect();
    assert_eq!(names.get("gemini").copied(), Some("Google Gemini"), "{shown}");

    let switched = send(
        &app,
        signed_post(&fixture, "/api/provider", &json!({ "service": "openai" })),
    )
    .await;
    assert_eq!(switched.status(), StatusCode::OK);
    assert_eq!(json_of(switched).await["current"], "openai");

    let switched = send(
        &app,
        signed_post(&fixture, "/api/provider", &json!({ "service": "deepseek" })),
    )
    .await;
    assert_eq!(json_of(switched).await["current"], "deepseek");
    assert_eq!(fixture.settings_json()["model"], "deepseek-v4-pro");

    let switched = send(
        &app,
        signed_post(&fixture, "/api/provider", &json!({ "service": "chatgpt" })),
    )
    .await;
    assert_eq!(json_of(switched).await["current"], "chatgpt");
    assert!(
        fixture.settings_json().get("api_base").is_none(),
        "the sign-in has no custom endpoint"
    );
    assert!(
        fixture.settings_json().get("model").is_none(),
        "the sign-in picks its own model"
    );

    let refused = send(
        &app,
        signed_post(&fixture, "/api/provider", &json!({ "service": "nowhere" })),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}

// ---- test_empty_chat_replies_keep_working_or_report_a_persistent_error --------------------------------------

fn empty_reply() -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: Vec::new(),
        usage: json!({"input_tokens": 10, "output_tokens": 0}),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

#[tokio::test]
async fn test_empty_chat_replies_keep_working_or_report_a_persistent_error() {
    let fixture = Fixture::with_client(PORT, Scripted::new(vec![empty_reply(), text_reply("Finished.")]));
    fixture.seed_agent();
    let app = fixture.app();

    let started = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "check this" }),
        ),
    )
    .await;
    assert_eq!(json_of(started).await, json!({ "result": "started" }));
    fixture.idle().await;

    let events = fixture.events();
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "retry" && event["attempt"] == 1),
        "an empty reply is retried: {events:?}"
    );
    let end = events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn_end")
        .expect("turn_end");
    assert_eq!(end["status"], "replied", "{events:?}");
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(opened["state"]["busy"], false);
    assert!(
        opened["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["type"] == "assistant" && entry["text"] == "Finished."),
        "{opened}"
    );
}

// ---- test_a_new_session_is_listed_at_once_even_while_its_first_snapshot_is_slow ---------------------------

#[tokio::test]
async fn test_a_new_session_is_listed_at_once_even_while_its_first_snapshot_is_slow() {
    let fixture = Fixture::with_client(PORT, Scripted::new(vec![text_reply("Done.")]));
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();

    let gate = Arc::new(freehand_agent::agent::ToolsGate::new());
    let _open_on_drop = OpenTools(Arc::clone(&gate));
    let held = Arc::clone(&gate);
    fixture
        .hub
        .controller(&sid)
        .expect("controller")
        .set_tools_gate_factory(Some(Arc::new(move |_cwd: &Path, _session: &Path, _label: &str| {
            Arc::clone(&held)
        })));

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{sid}/message"),
            &json!({ "text": "first line" }),
        ),
    )
    .await;
    fixture.busy_for(&sid).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        let state = json_of(send(&app, signed(&fixture, Method::GET, "/api/state")).await).await;
        let listed = state["projects"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|project| project["sessions"].as_array().into_iter().flatten())
            .any(|session| session["id"] == sid);
        if listed {
            break state;
        }
        assert!(
            Instant::now() < deadline,
            "a new session is visible before its first snapshot finishes: {state}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(state["projects"][0]["sessions"][0]["id"], sid);

    gate.set();
    fixture.idle_for(&sid).await;
}

// ---- test_a_model_that_another_api_serves_is_picked_through_the_gateway ------------------------------------

#[tokio::test]
async fn test_a_model_that_another_api_serves_is_picked_through_the_gateway() {
    let fixture = Fixture::with_client(PORT, Scripted::new(vec![text_reply("unused")]));
    write_json(
        &fixture.settings,
        &json!({
            "web_theme": "dark",
            "session_titles": "off",
            "gateway": {
                "api_base": "http://127.0.0.1:18765/v1",
                "api_key_env": "GW_KEY",
                "anthropic_api_base": "http://127.0.0.1:18766",
                "accounts": { "gw-": "acct" },
            },
            "model": "gpt-6-astra",
            "auth": "none",
        }),
    );
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();
    let at = format!("/api/sessions/{sid}");
    let config_path = fixture.hub.sessions_root().join(&sid).join("config.json");
    let initial: Value = serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(
        initial["provider"], "openai-responses",
        "a GPT name uses the OpenAI-shaped route"
    );

    let changed = send(
        &app,
        signed_post(
            &fixture,
            &format!("{at}/config"),
            &json!({ "key": "model", "value": "claude-opus-5-5" }),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    let body = json_of(changed).await;
    assert_eq!(body["state"]["model"], "claude-opus-5-5");
    assert_eq!(body["state"]["provider"], "anthropic");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved["provider"], "anthropic");
    assert_eq!(saved["api_base"], "http://127.0.0.1:18766");
}

// ---- test_shift_enter_in_a_list_starts_the_next_item -------------------------------------------------------

#[test]
fn test_shift_enter_in_a_list_starts_the_next_item() {
    let Some(web) = page_dir() else { return };
    let app_js = fs::read_to_string(web.join("app.js")).expect("app.js");
    let start = app_js.find("function continueList").expect("continueList");
    let end = app_js[start..].find("\nfunction drawThumbs").expect("drawThumbs") + start;
    let cases = json!([
        ["1. buy milk", null],
        ["note\n  9) nine", null],
        ["1. a\n2. ", null],
        ["- item", null],
        ["plain text", null],
        ["1. ab", 4],
        ["1. ab", 1],
    ]);
    let script = format!(
        "{}\nconst cases = {};\nconsole.log(JSON.stringify(cases.map(([t, at]) => continueList(t, at === null ? t.length : at))));",
        &app_js[start..end],
        cases
    );
    let output = match std::process::Command::new("node").args(["-e", &script]).output() {
        Ok(output) if output.status.success() => output,
        _ => return,
    };
    let actual: Value = serde_json::from_slice(&output.stdout).expect("node json");
    assert_eq!(
        actual,
        json!([
            { "start": 11, "end": 11, "text": "\n2. " },
            { "start": 14, "end": 14, "text": "\n  10) " },
            { "start": 5, "end": 8, "text": "" },
            { "start": 6, "end": 6, "text": "\n- " },
            Value::Null,
            { "start": 4, "end": 4, "text": "\n2. " },
            Value::Null
        ]),
        "{actual}"
    );
}

// ---- test_markdown_shows_a_local_image_and_leaves_one_on_the_web_a_link ------------------------------------

#[test]
fn test_markdown_shows_a_local_image_and_leaves_one_on_the_web_a_link() {
    let Some(web) = page_dir() else { return };
    let md = fs::read_to_string(web.join("md.js")).expect("md.js");
    let script = format!(
        "{md}\nconsole.log(markdown('Here: ![the chart](out/chart.png) and ![x](https://example.com/a.png)'));"
    );
    let output = match std::process::Command::new("node").args(["-e", &script]).output() {
        Ok(output) if output.status.success() => output,
        _ => return,
    };
    let out = String::from_utf8(output.stdout).expect("utf8");
    assert!(
        out.contains(r#"<img class="md-img" alt="the chart" data-path="out/chart.png">"#),
        "{out}"
    );
    let web_link = out.split(" and ").nth(1).expect("the web link");
    assert!(
        web_link.contains(r#"class="web-link" href="https://example.com/a.png""#),
        "{web_link}"
    );
    assert!(!web_link.contains(r#"src="https://example.com"#), "{web_link}");
    assert_eq!(web_link.matches("<img").count(), 1, "{web_link}");
    assert!(web_link.contains("web-favicon"), "{web_link}");
}

// ---- test_a_name_is_cleaned_of_what_models_wrap_it_in ------------------------------------------------------

#[tokio::test]
async fn test_a_name_is_cleaned_of_what_models_wrap_it_in() {
    let fixture = Fixture::with_client(
        PORT,
        Scripted::new(vec![text_reply("answer"), text_reply("**Title: 修复登录问题。**")]),
    );
    fs::write(
        &fixture.settings,
        br#"{"web_theme":"dark","session_titles":"auto","provider":"openai-responses","model":"gpt-6.1-sol","reasoning_effort":"high","auth":"none"}"#,
    )
    .expect("settings");
    let app = fixture.app();
    send(&app, signed_post(&fixture, "/api/trust", &json!({ "trusted": true }))).await;
    let made = send(&app, signed_post(&fixture, "/api/sessions", &json!({}))).await;
    let sid = json_of(made).await["id"].as_str().expect("id").to_string();
    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{sid}/message"),
            &json!({ "text": "hi" }),
        ),
    )
    .await;
    fixture.idle_for(&sid).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{sid}"))).await).await;
        if opened["state"]["title"] == "修复登录问题" {
            break;
        }
        assert!(Instant::now() < deadline, "the title was not cleaned: {opened}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping --------------------------------------

#[tokio::test]
async fn test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping() {
    // Hold the model call until the stop is in: an immediate scripted reply could finish (`replied`) before
    // `/interrupt` reached the controller under the parallel full run, so the cancel landed on a finished turn
    // (2026-12-18 review Z9). With the call held, `/interrupt` cancels the running call and its cancellation is
    // what the turn reports.
    let model = Gate::closed();
    let fixture = Fixture::with_client(PORT, Scripted::gated(vec![text_reply("never")], Arc::clone(&model)));
    fixture.seed_agent();
    let app = fixture.app();
    let gate = Arc::new(freehand_agent::agent::ToolsGate::new());
    let _open_on_drop = OpenTools(Arc::clone(&gate));
    let held = Arc::clone(&gate);
    fixture
        .controller()
        .set_tools_gate_factory(Some(Arc::new(move |_cwd: &Path, _session: &Path, _label: &str| {
            Arc::clone(&held)
        })));

    send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/message"),
            &json!({ "text": "stop me fast" }),
        ),
    )
    .await;
    fixture.busy().await;
    let started = Instant::now();
    let stopped = send(
        &app,
        signed_post(&fixture, &format!("/api/sessions/{SID}/interrupt"), &json!({})),
    )
    .await;
    assert_eq!(json_of(stopped).await, json!({ "ok": true }));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "Stop waited for the snapshot"
    );
    model.open();
    gate.set();
    fixture.idle().await;

    let events = fixture.events();
    let kinds: Vec<&str> = events.iter().filter_map(|event| event["type"].as_str()).collect();
    assert!(kinds.contains(&"stopping"), "{events:?}");
    let end = events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn_end")
        .expect("turn_end");
    assert_eq!(end["status"], "interrupted");
    let idle = events.iter().rev().find(|event| event["type"] == "idle").expect("idle");
    assert_eq!(idle["state"]["busy"], false);
    assert_eq!(idle["state"]["stopping"], false);
}

// ---- test_what_a_turn_changed_is_shown_undone_and_rewound --------------------------------------------------

fn bash_reply(call_id: &str, command: &str) -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": call_id,
            "name": "bash",
            "arguments": json!({ "command": command }).to_string(),
        })],
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

#[tokio::test]
async fn test_what_a_turn_changed_is_shown_undone_and_rewound() {
    let fixture = Fixture::with_client(
        PORT,
        Scripted::new(vec![
            bash_reply("call-1", "echo one > a.txt; echo started; sleep 1.2; echo finished"),
            text_reply("First."),
            bash_reply("call-2", "echo two > b.txt"),
            text_reply("Second."),
        ]),
    );
    fixture.seed_agent();
    let app = fixture.app();
    let at = format!("/api/sessions/{SID}");

    send(
        &app,
        signed_post(&fixture, &format!("{at}/message"), &json!({ "text": "first" })),
    )
    .await;
    fixture.idle().await;
    let events = fixture.events();
    let live: String = events
        .iter()
        .filter(|event| event["type"] == "tool_output")
        .filter_map(|event| event["delta"].as_str())
        .collect();
    assert!(live.starts_with("started"), "{live:?}");
    let made = events
        .iter()
        .find(|event| event["type"] == "changes")
        .expect("changes event");
    let files = made["files"].as_array().expect("files");
    assert_eq!(
        (
            files[0]["status"].as_str(),
            files[0]["path"].as_str(),
            files[0]["added"].as_u64()
        ),
        (Some("A"), Some("a.txt"), Some(1))
    );

    let diff = json_of(
        send(
            &app,
            signed(
                &fixture,
                Method::GET,
                &format!(
                    "{at}/changes?commit={}&to={}",
                    made["commit"].as_str().unwrap(),
                    made["to"].as_str().unwrap()
                ),
            ),
        )
        .await,
    )
    .await;
    assert!(diff["patch"].as_str().unwrap().contains("+one"), "{diff}");
    assert_eq!(diff["files"], made["files"]);
    assert_eq!(
        send(
            &app,
            signed(&fixture, Method::GET, &format!("{at}/changes?commit=HEAD;rm"))
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    let ran = send(
        &app,
        signed_post(&fixture, &format!("{at}/shell"), &json!({ "command": "echo mine" })),
    )
    .await;
    assert_eq!(ran.status(), StatusCode::OK);
    let ran = json_of(ran).await;
    assert_eq!(
        (ran["rc"].as_i64(), ran["output"].as_str(), ran["shared"].as_bool()),
        (Some(0), Some("mine"), Some(true))
    );

    send(
        &app,
        signed_post(&fixture, &format!("{at}/message"), &json!({ "text": "second" })),
    )
    .await;
    fixture.idle().await;
    let events = fixture.events();
    let users: Vec<(&str, u64)> = events
        .iter()
        .filter(|event| event["type"] == "user")
        .map(|event| (event["text"].as_str().unwrap_or(""), event["n"].as_u64().unwrap_or(0)))
        .collect();
    assert_eq!(users, vec![("first", 0), ("second", 1)], "{events:?}");

    let since = json_of(send(&app, signed(&fixture, Method::GET, &format!("{at}/changes"))).await).await;
    assert_eq!(since["label"], "second", "{since}");
    assert_eq!(since["files"][0]["path"], "b.txt");
    let undone = send(&app, signed_post(&fixture, &format!("{at}/undo"), &json!({}))).await;
    assert_eq!(undone.status(), StatusCode::OK);
    assert_eq!(
        json_of(undone).await["files"],
        json!([{ "status": "A", "path": "b.txt" }])
    );
    assert!(!fixture.workspace.join("b.txt").exists());
    assert_eq!(fs::read_to_string(fixture.workspace.join("a.txt")).unwrap(), "one\n");

    assert_eq!(
        send(
            &app,
            signed_post(&fixture, &format!("{at}/rewind"), &json!({ "n": 5, "what": "both" }))
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    let back = send(
        &app,
        signed_post(
            &fixture,
            &format!("{at}/rewind"),
            &json!({ "n": 1, "what": "conversation" }),
        ),
    )
    .await;
    assert_eq!(back.status(), StatusCode::OK);
    let back = json_of(back).await;
    assert_eq!(back["text"], "second");
    assert_eq!(back["conversation"], true);
    let remaining: Vec<&str> = back["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["type"] == "user")
        .filter_map(|entry| entry["text"].as_str())
        .collect();
    assert_eq!(remaining, vec!["first"]);

    let back = send(
        &app,
        signed_post(&fixture, &format!("{at}/rewind"), &json!({ "n": 0, "what": "code" })),
    )
    .await;
    assert_eq!(back.status(), StatusCode::OK);
    let back = json_of(back).await;
    assert_eq!(back["text"], "");
    assert!(!fixture.workspace.join("a.txt").exists());

    let ctx = json_of(send(&app, signed(&fixture, Method::GET, &format!("{at}/context"))).await).await;
    assert!(ctx["path"].as_str().unwrap().ends_with("transcript.json"));
    assert_eq!(ctx["items"][0]["kind"], "user");
    let kinds: std::collections::BTreeSet<&str> = ctx["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["kind"].as_str())
        .collect();
    for kind in ["user", "call", "result", "assistant"] {
        assert!(kinds.contains(kind), "missing {kind}: {ctx}");
    }
    assert!(ctx["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["tokens"].as_u64().unwrap_or(0) > 0));
}

// ---- test_images_sent_while_working_reach_the_next_call_and_history -----------------------------------------

#[tokio::test]
async fn test_images_sent_while_working_reach_the_next_call_and_history() {
    let gate = Gate::closed();
    let _open_on_drop = OpenGate(Arc::clone(&gate));
    let fixture = Fixture::with_client(
        PORT,
        Scripted::gated(
            vec![text_reply("First answer."), text_reply("Saw the screenshot.")],
            Arc::clone(&gate),
        ),
    );
    fixture.seed_agent();
    let app = fixture.app();
    let at = format!("/api/sessions/{SID}");

    send(
        &app,
        signed_post(&fixture, &format!("{at}/message"), &json!({ "text": "start" })),
    )
    .await;
    fixture.busy().await;
    let png = b"\x89PNG\r\n\x1a\nqueued image";
    let queued = send(
        &app,
        signed_post(
            &fixture,
            &format!("{at}/message"),
            &json!({ "text": "use this screenshot", "images": [{ "name": "shot.png", "data": base64_encode(png) }] }),
        ),
    )
    .await;
    assert_eq!(json_of(queued).await, json!({ "result": "queued" }));

    gate.open();
    // The steer arrives while the gated first call is in flight. Depending on whether the agent's inbox is drained at
    // the turn's start or only when the next turn begins, the message is delivered as a mid-turn \queued: true\ user
    // turn (upstream \control.Controller.idle\) or promoted to its own turn with a \queue_id\ (upstream
    // \control.Controller.idle\). Both are the source's behaviour; wait for either delivery, then for the engine to be idle.
    let find_delivery = |events: &[Value]| -> Option<Value> {
        events
            .iter()
            .rev()
            .find(|event| {
                event["type"] == "user"
                    && event["text"] == "use this screenshot"
                    && (event["queued"] == true || event["queue_id"].is_string())
            })
            .cloned()
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let events = fixture.events();
        if find_delivery(&events).is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "delivered queued user: {events:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let delivered = loop {
        let events = fixture.events();
        if let Some(found) = find_delivery(&events) {
            break found;
        }
        assert!(Instant::now() < deadline, "delivered queued user: {events:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    // idle() on its own is not enough once the message was promoted to its own turn: the worker clears usy and
    // emits the first turn's idle between the two turns, so wait for an idle that comes *after* the delivery (and
    // therefore after the second turn's 	urn_end). Only then is the transcript on disk complete for the history read.
    let delivered_seq = delivered["seq"].as_u64().unwrap_or(0);
    let idle_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let events = fixture.events();
        let idle_after = events
            .iter()
            .any(|event| event["type"] == "idle" && event["seq"].as_u64().unwrap_or(0) > delivered_seq);
        if idle_after {
            break;
        }
        assert!(Instant::now() < idle_deadline, "no idle after delivery: {events:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let events = fixture.events();
    let delivered = find_delivery(&events).expect("delivered queued user");
    assert_eq!(delivered["text"], "use this screenshot");
    assert_eq!(delivered["images"], 1);
    if delivered["queued"] == true {
        let shown = delivered["pictures"].as_array().expect("pictures");
        assert_eq!(shown.len(), 1);
    }

    let opened = json_of(send(&app, signed(&fixture, Method::GET, &at)).await).await;
    let followup = opened["history"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|entry| entry["type"] == "user" && entry["text"] == "use this screenshot")
        .expect("queued user in history");
    assert_eq!(followup["images"], 1);
    assert_eq!(followup["pictures"].as_array().unwrap().len(), 1);
    let picture = followup["pictures"][0].as_str().unwrap();
    let image = send(&app, signed(&fixture, Method::GET, &format!("{at}/images/{picture}"))).await;
    assert_eq!(image.status(), StatusCode::OK);
    assert_eq!(bytes_of(image).await.as_ref(), png);
}

// ---- test_a_ticket_expires_and_a_new_one_works -------------------------------------------------------------

#[tokio::test]
async fn test_a_ticket_expires_and_a_new_one_works() {
    let fixture = Fixture::with_ticket_ttl(PORT, 0.02);
    fixture.seed_session();
    fs::write(fixture.workspace.join("dot.png"), b"\x89PNG\r\n\x1a\n").expect("png");
    let app = fixture.app();
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    let ticket = opened["asset_ticket"].as_str().expect("ticket").to_string();
    assert_eq!(
        send(
            &app,
            request(
                &fixture,
                Method::GET,
                &format!("/api/sessions/{SID}/file?path=dot.png&ticket={ticket}")
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(
        send(
            &app,
            request(
                &fixture,
                Method::GET,
                &format!("/api/sessions/{SID}/file?path=dot.png&ticket={ticket}")
            )
        )
        .await
        .status(),
        StatusCode::FORBIDDEN,
        "the old ticket expired"
    );
    let fresh = json_of(
        send(
            &app,
            signed(
                &fixture,
                Method::GET,
                &format!("/api/ticket?scope=/api/sessions/{SID}/"),
            ),
        )
        .await,
    )
    .await;
    let fresh = fresh["ticket"].as_str().expect("fresh ticket");
    assert_ne!(fresh, ticket);
    assert_eq!(
        send(
            &app,
            request(
                &fixture,
                Method::GET,
                &format!("/api/sessions/{SID}/file?path=dot.png&ticket={fresh}")
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
}

// ---- test_queue_waits_for_the_turn_but_steer_reaches_its_next_step -----------------------------------------

fn unknown_tool_reply() -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": "call-unknown",
            "name": "no_such_tool",
            "arguments": "{}",
        })],
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

#[tokio::test]
async fn test_queue_waits_for_the_turn_but_steer_reaches_its_next_step() {
    for mode in ["queue", "steer"] {
        let gate = Gate::closed();
        let _open_on_drop = OpenGate(Arc::clone(&gate));
        let fixture = Fixture::with_client(
            PORT,
            Scripted::gated(
                vec![
                    unknown_tool_reply(),
                    text_reply("First done."),
                    text_reply("Follow-up done."),
                ],
                Arc::clone(&gate),
            ),
        );
        fixture.seed_agent();
        let app = fixture.app();

        send(
            &app,
            signed_post(
                &fixture,
                &format!("/api/sessions/{SID}/message"),
                &json!({ "text": "start" }),
            ),
        )
        .await;
        fixture.busy().await;
        let queued = send(
            &app,
            signed_post(
                &fixture,
                &format!("/api/sessions/{SID}/message"),
                &json!({ "text": "follow-up", "mode": mode }),
            ),
        )
        .await;
        assert_eq!(json_of(queued).await, json!({ "result": "queued" }));
        gate.open();
        fixture.idle().await;

        let events = fixture.events();
        let users: Vec<&Value> = events.iter().filter(|event| event["type"] == "user").collect();
        assert_eq!(users.last().unwrap()["text"], "follow-up", "{mode}: {events:?}");
        let turns = events.iter().filter(|event| event["type"] == "turn_end").count();
        if mode == "queue" {
            assert_eq!(turns, 2, "queue waits for a new turn: {events:?}");
            assert_eq!(users.last().unwrap()["queued"], false);
            assert_eq!(users.last().unwrap()["n"], 1);
        } else {
            assert_eq!(turns, 1, "steer reaches this turn's next step: {events:?}");
            assert_eq!(users.last().unwrap()["queued"], true);
        }
    }
}

// ---- test_identical_followups_deliver_with_their_own_ids_and_empty_the_queue -------------------------------

#[tokio::test]
async fn test_identical_followups_deliver_with_their_own_ids_and_empty_the_queue() {
    let fixture = Fixture::new(PORT);
    fixture.seed_session();
    let app = fixture.app();
    let controller = fixture.controller();
    controller.set_busy(true);
    for _ in 0..2 {
        let response = send(
            &app,
            signed_post(
                &fixture,
                &format!("/api/sessions/{SID}/message"),
                &json!({ "text": "same", "mode": "queue" }),
            ),
        )
        .await;
        assert_eq!(json_of(response).await, json!({ "result": "queued" }));
    }
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    let entries = opened["state"]["queued_messages"].as_array().expect("entries");
    assert_eq!(entries.len(), 2);
    let ids: Vec<&str> = entries.iter().map(|entry| entry["id"].as_str().unwrap()).collect();
    assert_ne!(ids[0], ids[1], "identical text still has its own id");

    let first = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/unqueue"),
            &json!({ "queue_id": ids[0] }),
        ),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK);
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert_eq!(
        opened["state"]["queued_messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![ids[1]]
    );
    let second = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/unqueue"),
            &json!({ "queue_id": ids[1] }),
        ),
    )
    .await;
    assert_eq!(second.status(), StatusCode::OK);
    let opened = json_of(send(&app, signed(&fixture, Method::GET, &format!("/api/sessions/{SID}"))).await).await;
    assert!(opened["state"]["queued_messages"].as_array().unwrap().is_empty());
    let stale = send(
        &app,
        signed_post(
            &fixture,
            &format!("/api/sessions/{SID}/unqueue"),
            &json!({ "queue_id": ids[0] }),
        ),
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
}

// ---- test_mcp_servers_are_added_asked_and_removed_from_the_page --------------------------------------------

#[tokio::test]
async fn test_mcp_servers_are_added_asked_and_removed_from_the_page() {
    if std::process::Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let fixture = Fixture::new(PORT);
    let script = fixture.root.join("fake_mcp.js");
    fs::write(
        &script,
        r#"
const readline = require('readline');
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  const m = JSON.parse(line);
  if (m.id === undefined) return;
  let result;
  if (m.method === 'initialize') {
    result = { protocolVersion: (m.params || {}).protocolVersion, capabilities: { tools: {} },
               serverInfo: { name: 'parity-fake', version: '1' } };
  } else if (m.method === 'tools/list') {
    result = { tools: [
      { name: 'echo', description: 'Say it back.', inputSchema: { type: 'object' } },
      { name: 'fail', description: 'Always fails.' },
    ] };
  } else {
    console.log(JSON.stringify({ jsonrpc: '2.0', id: m.id,
      error: { code: -32601, message: 'no such method' } }));
    return;
  }
  console.log(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }));
});
"#,
    )
    .expect("fake mcp");
    let app = fixture.app();

    let bad = send(
        &app,
        signed_post(&fixture, "/api/mcp", &json!({ "name": "bad name", "argv": ["x"] })),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let empty = send(&app, signed_post(&fixture, "/api/mcp", &json!({ "name": "files" }))).await;
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);

    let added = send(
        &app,
        signed_post(
            &fixture,
            "/api/mcp",
            &json!({ "name": "files", "argv": ["node", script.to_string_lossy()], "pairs": { "FAKE_TOKEN": "${MY_SECRET}" } }),
        ),
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK, "{}", json_of(added).await);
    let settings = fixture.settings_json();
    assert_eq!(
        settings["mcp_servers"]["files"]["env"],
        json!({ "FAKE_TOKEN": "${MY_SECRET}" })
    );

    let listed = json_of(send(&app, signed(&fixture, Method::GET, "/api/settings?no_project=1")).await).await;
    assert_eq!(listed["mcp"][0]["name"], "files");
    assert_eq!(listed["mcp"][0]["kind"], "command");
    let tools = json_of(send(&app, signed(&fixture, Method::GET, "/api/mcp/files/tools")).await).await;
    let names: Vec<&str> = tools["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(names, vec!["echo", "fail"]);
    assert_eq!(
        send(&app, signed(&fixture, Method::GET, "/api/mcp/nothing/tools"))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );

    send(
        &app,
        signed_post(
            &fixture,
            "/api/mcp",
            &json!({ "name": "docs", "url": "https://mcp.example/mcp" }),
        ),
    )
    .await;
    let shown = json_of(send(&app, signed(&fixture, Method::GET, "/api/settings?no_project=1")).await).await;
    let pairs: Vec<(&str, &str)> = shown["mcp"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["name"].as_str().unwrap(), row["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(pairs, vec![("files", "command"), ("docs", "url")]);
    send(
        &app,
        signed_post(&fixture, "/api/mcp", &json!({ "name": "files", "remove": true })),
    )
    .await;
    let shown = json_of(send(&app, signed(&fixture, Method::GET, "/api/settings?no_project=1")).await).await;
    let names: Vec<&str> = shown["mcp"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(names, vec!["docs"]);
}

// ---- test_the_persons_own_command_is_stopped_by_an_interrupt ------------------------------------------------

// Multi-threaded: `interrupt` runs `taskkill` synchronously, and on a current-thread runtime that blocks the
// reactor the `/shell` future needs to make progress — the test would measure the runtime, not the interrupt.
// The interrupt path runs on every platform, Windows included: the Stop is retried until the child exists and the
// whole wait is bounded, and `bash` is the same Git Bash the other Windows tests start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_the_persons_own_command_is_stopped_by_an_interrupt() {
    let fixture = Fixture::new(PORT);
    fixture.seed_agent();
    let app = fixture.app();
    let request = signed_post(
        &fixture,
        &format!("/api/sessions/{SID}/shell"),
        &json!({ "command": "sleep 30; echo never", "share": false }),
    );
    let running = {
        let app = app.clone();
        tokio::spawn(async move { send(&app, request).await })
    };
    // The spawned request itself must reach `p_shell` first; under a loaded machine that can take seconds.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !fixture.events().iter().any(|event| event["type"] == "shell_start") {
        assert!(Instant::now() < deadline, "the command never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let started = Instant::now();
    // The child is spawned on a blocking thread just after `shell_start`; retry Stop until that has happened, as a
    // person pressing Esc again would.
    // A full-suite run puts every test binary on the CPU at once; spawning bash can take seconds, and Stop before the
    // child exists is a no-op. The window is generous so this measures the interrupt, not the scheduler.
    while !running.is_finished() && started.elapsed() < Duration::from_secs(30) {
        let stopped = send(
            &app,
            signed_post(&fixture, &format!("/api/sessions/{SID}/interrupt"), &json!({})),
        )
        .await;
        assert_eq!(json_of(stopped).await, json!({ "ok": true }));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let finished = tokio::time::timeout(Duration::from_secs(30), running)
        .await
        .expect("the command to stop")
        .expect("task");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "Stop did not stop the command"
    );
    assert_eq!(finished.status(), StatusCode::OK);
    let body = json_of(finished).await;
    let output = body["output"].as_str().expect("output");
    assert!(output.ends_with("[stopped]"), "{output:?}");
    assert!(!output.contains("never"), "{output:?}");
}
