//! M6 third slice: settings, models and credential routing.
//!
//! `GET /api/settings` (G11), `GET /api/models` (G7), `POST /api/settings` (P7), `/api/login` (P8),
//! `/api/provider` (P9) and `/api/logout` (P10), plus the two 403s (no cookie) and the 400s.
//!
//! Every fixture is under one temporary root: the settings file, the sessions directory and the FreeHand home (the
//! `auth.json`/`models.json` the routes read) are all injected, so a test never touches the machine's `~/.freehand`.

use std::collections::BTreeSet;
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

const PORT: u16 = 47831;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47831";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m6set-{token}"));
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

    /// `auth.json` in the injected home: what `Store` would read.
    fn write_auth(&self, body: &Value) {
        fs::write(
            self.home().join("auth.json"),
            serde_json::to_vec_pretty(body).expect("auth"),
        )
        .expect("auth.json");
    }

    fn auth_json(&self) -> Value {
        let text = fs::read_to_string(self.home().join("auth.json")).expect("auth.json");
        serde_json::from_str(&text).expect("auth json")
    }

    /// `models.json`: the catalog `session.refresh_models` leaves behind, which `GET /api/models` reads.
    fn write_models(&self, models: &Value) {
        fs::write(
            self.home().join("models.json"),
            serde_json::to_vec(&json!({ "fetched": 1.0, "models": models })).expect("models"),
        )
        .expect("models.json");
    }

    fn settings_json(&self) -> Value {
        let text = fs::read_to_string(&self.settings).expect("settings file");
        serde_json::from_str(&text).expect("settings json")
    }
}

fn request(method: Method, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request")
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

fn post_without_cookie(path: &str, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request")
}

fn keys(value: &Value) -> BTreeSet<String> {
    value.as_object().expect("object").keys().cloned().collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| item.to_string()).collect()
}

// ---- G11 /api/settings -----------------------------------------------------------------------------------------

#[tokio::test]
async fn settings_document_has_every_documented_field() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let path = format!("/api/settings?cwd={}", encode_path(&fixture.workspace));
    let response = send(&app, signed(Method::GET, &path, &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;

    // §4.5 of `docs/03-interfaces-server.md`, every top-level key.
    assert_eq!(
        keys(&body),
        set(&[
            "credentials",
            "signin",
            "provider",
            "model",
            "current",
            "gateway",
            "api_base",
            "connection_name",
            "connection_credential",
            "values",
            "global_conversation_settings",
            "mcp",
            "skills",
            "instructions",
            "home",
            "version",
            "paths",
        ])
    );
    assert_eq!(
        keys(&body["signin"]),
        set(&["url", "error", "done", "code", "service"]),
        "the sign-in row keeps the source's five keys, all empty until asked"
    );
    assert_eq!(body["signin"]["url"], Value::Null);
    assert_eq!(
        body["signin"]["done"],
        Value::Null,
        "upstream's `Hub.signin` starts as {{}}, so the initial row reports `done: null`"
    );
    assert_eq!(
        keys(&body["connection_credential"]),
        set(&["source", "variable", "ready", "saved"])
    );
    assert_eq!(
        keys(&body["values"]),
        set(&[
            "show_thinking",
            "web_theme",
            "notify",
            "progress_updates",
            "request_user_input",
            "next_question",
            "context_prompt",
            "custom_context",
        ])
    );
    assert_eq!(keys(&body["paths"]), set(&["config", "sessions"]));
    assert_eq!(body["version"], freehand_core::APP_VERSION);
    assert_eq!(body["home"], fixture.home().to_string_lossy().as_ref());
    assert_eq!(body["paths"]["config"], fixture.settings.to_string_lossy().as_ref());
    assert_eq!(
        body["paths"]["sessions"],
        fixture.hub.sessions_root().to_string_lossy().as_ref()
    );

    // ChatGPT, Copilot, the key services and two Google sign-ins (`session.SERVICES`, 0.1.6 adds AI/ML API).
    let rows = body["credentials"].as_array().expect("rows");
    assert_eq!(rows.len(), 26);
    assert_eq!(rows[0]["id"], "chatgpt");
    assert_eq!(
        keys(&rows[0]),
        set(&["id", "label", "name", "present", "source", "detail", "primary"])
    );
    assert_eq!(rows[0]["label"], "ChatGPT");
    assert_eq!(rows[0]["present"], false);
    assert_eq!(rows[0]["source"], "");
    assert_eq!(rows[0]["primary"], true);
    let ids: Vec<&str> = rows[1..].iter().map(|row| row["id"].as_str().expect("id")).collect();
    assert_eq!(ids.first().copied(), Some("copilot"));
    // `rows[1..]` starts at Copilot, so its index 1 is the first key service: OpenAI (`server.Hub.overview`).
    assert_eq!(ids[1], "openai");
    assert_eq!(ids[2], "anthropic");
    assert_eq!(ids.last().copied(), Some("vertex-claude"));
    assert_eq!(ids.len(), 25);
    for row in &rows[1..] {
        assert_eq!(
            keys(row),
            set(&["id", "label", "name", "present", "source", "detail", "provider", "primary",])
        );
        // The two Google rows follow the *machine's* Application Default Credentials file, which a fixture cannot
        // inject (upstream reads it from the environment too); assert the documented rule rather than a fixed value,
        // so a developer with `gcloud auth application-default login` sees the suite pass.
        if matches!(row["id"].as_str(), Some("vertex") | Some("vertex-claude")) {
            let ready = freehand_providers::google::problem().is_none();
            assert_eq!(row["present"], ready, "{}", row["id"]);
            assert_eq!(row["source"], if ready { "sign-in" } else { "" }, "{}", row["id"]);
            assert_eq!(row["detail"], "Google Cloud sign-in", "{}", row["id"]);
            continue;
        }
        assert_eq!(row["present"], false);
        assert_eq!(row["source"], "");
    }
    assert_eq!(rows[1]["provider"], "copilot");
    assert_eq!(rows[2]["provider"], "openai-responses");
    assert_eq!(rows[3]["provider"], "anthropic");
    assert_eq!(rows[4]["provider"], "openai-chat");
    assert_eq!(rows[2]["label"], "OpenAI API key");

    // §4.4's `model` and this one are the same document: the model a new session here would start with.
    let state = send(&app, signed(Method::GET, "/api/state?no_project=1", &fixture.hub)).await;
    assert_eq!(state.status(), StatusCode::OK);
    let overview = json_of(state).await;
    assert_eq!(body["model"], overview["model"]);
    assert_eq!(body["model"], "gpt-6.1-sol");
    assert_eq!(overview["efforts"], json!(["low", "medium", "high", "xhigh", "max"]));
}

#[tokio::test]
async fn a_custom_address_without_a_named_key_variable_does_not_fall_back_to_openai() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.settings,
        serde_json::to_vec(&json!({
            "provider": "openai-responses",
            "api_base": "https://gateway.example/v1",
            "auth": "api_key"
        }))
        .expect("settings"),
    )
    .expect("settings");
    let app = fixture.app();
    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let body = json_of(response).await;
    // 0.1.5 `providers.key_env`: the provider's own variable belongs to the provider's own address.
    assert_eq!(body["connection_credential"]["variable"], "");
    assert_eq!(body["connection_credential"]["ready"], false);
}

#[tokio::test]
async fn settings_values_and_defaults_come_from_the_settings_file() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let body = json_of(response).await;
    assert_eq!(body["provider"], "openai-responses", "the documented default");
    assert_eq!(body["current"], "openai");
    assert_eq!(body["gateway"], false);
    assert_eq!(body["api_base"], Value::Null);
    assert_eq!(body["connection_name"], Value::Null);
    assert_eq!(body["instructions"], Value::Null);
    assert_eq!(body["mcp"], json!([]));
    assert_eq!(body["skills"], json!([]));
    assert_eq!(body["connection_credential"]["variable"], "OPENAI_API_KEY");
    assert_eq!(body["connection_credential"]["ready"], false);
    assert_eq!(body["values"]["web_theme"], "dark", "the file's own value");
    assert_eq!(body["values"]["show_thinking"], Value::Null);
    assert_eq!(body["values"]["notify"], Value::Null);
    assert_eq!(body["values"]["progress_updates"], Value::Null);
    assert_eq!(body["values"]["next_question"], Value::Null);
}

#[tokio::test]
async fn settings_credentials_follow_saved_keys_and_the_sign_in() {
    let fixture = Fixture::new();
    fixture.write_auth(&json!({
        "active": "subject-1",
        "accounts": {
            "subject-1": { "email": "person@example.com", "refresh_token": "rt", "plan_usage": true }
        },
        "api_keys": { "OPENCODEGO_API_KEY": "sk-test" },
    }));
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let body = json_of(response).await;
    let rows = body["credentials"].as_array().expect("rows");
    assert_eq!(rows[0]["present"], true);
    assert_eq!(rows[0]["source"], "sign-in");
    assert_eq!(rows[0]["detail"], "person@example.com");
    let opencode = rows
        .iter()
        .find(|row| row["id"] == "opencode-go")
        .expect("opencode-go row");
    assert_eq!(opencode["present"], true);
    assert_eq!(opencode["source"], "saved");
    assert_eq!(opencode["detail"], "OPENCODEGO_API_KEY");
    // A sign-in signs OpenAI's own address, so that is the row new sessions use.
    assert_eq!(body["current"], "chatgpt");
    assert_eq!(body["connection_credential"]["source"], "sign-in");
    assert_eq!(body["connection_credential"]["ready"], true);
}

#[tokio::test]
async fn settings_rejects_a_folder_that_does_not_exist() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let missing = fixture.root.join("nope");
    let path = format!("/api/settings?cwd={}", encode_path(&missing));
    let response = send(&app, signed(Method::GET, &path, &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["code"], "error");
    assert!(
        body["error"].as_str().expect("message").ends_with("does not exist."),
        "{body}"
    );
}

// ---- P7 POST /api/settings -------------------------------------------------------------------------------------

#[tokio::test]
async fn set_settings_writes_a_legal_value_and_returns_the_whole_document() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            "/api/settings",
            &fixture.hub,
            &json!({ "key": "show_thinking", "value": "titles" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["values"]["show_thinking"], "titles");
    assert_eq!(fixture.settings_json()["show_thinking"], "titles");

    // A boolean key takes a JSON boolean, and the document comes back whole.
    let response = send(
        &app,
        signed_post(
            "/api/settings",
            &fixture.hub,
            &json!({ "key": "progress_updates", "value": false }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["values"]["progress_updates"], false);
    assert_eq!(fixture.settings_json()["progress_updates"], false);
}

#[tokio::test]
async fn set_settings_null_removes_the_key() {
    let fixture = Fixture::new();
    let app = fixture.app();
    assert_eq!(fixture.settings_json()["web_theme"], "dark");

    let response = send(
        &app,
        signed_post(
            "/api/settings",
            &fixture.hub,
            &json!({ "key": "web_theme", "value": null }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["values"]["web_theme"], Value::Null);
    assert!(
        fixture.settings_json().get("web_theme").is_none(),
        "`value: null` deletes the key rather than storing null"
    );
}

#[tokio::test]
async fn set_settings_rejects_an_unknown_key_and_every_illegal_value() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let cases = [
        (json!({ "key": "bogus", "value": "x" }), "bogus"),
        (json!({ "key": "show_thinking", "value": "shout" }), "show_thinking"),
        (json!({ "key": "web_theme", "value": "sepia" }), "web_theme"),
        (json!({ "key": "notify", "value": true }), "notify"),
        (json!({ "key": "progress_updates", "value": 1 }), "progress_updates"),
        (
            json!({ "key": "progress_updates", "value": "true" }),
            "progress_updates",
        ),
        (json!({ "key": "next_question", "value": "yes" }), "next_question"),
        (json!({ "value": "full" }), "None"),
    ];
    for (body, named) in cases {
        let response = send(&app, signed_post("/api/settings", &fixture.hub, &body)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        let reply = json_of(response).await;
        assert_eq!(reply["code"], "error", "{body}");
        assert_eq!(
            reply["error"],
            json!(format!("{named} cannot be set to that here.")),
            "{body}"
        );
    }
    // Nothing was written by any refusal.
    assert_eq!(fixture.settings_json(), json!({ "web_theme": "dark" }));
}

// ---- G7 /api/models --------------------------------------------------------------------------------------------

#[tokio::test]
async fn models_lists_the_cached_catalog_and_the_current_model() {
    let fixture = Fixture::new();
    fixture.write_models(&json!({
        "gpt-6-astra": { "display_name": "GPT-6 Astra" },
        "gpt-6.1-sol": { "display_name": "GPT-6.1 Sol" },
    }));
    fs::write(&fixture.settings, br#"{"model":"gpt-6-astra"}"#).expect("settings");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/models?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(
        keys(&body),
        set(&["models", "current", "models_scope", "efforts"]),
        "ui.models_reply's four keys (`ui.models_reply`)"
    );
    let models: BTreeSet<String> = body["models"]
        .as_array()
        .expect("models")
        .iter()
        .map(|model| model.as_str().expect("slug").to_string())
        .collect();
    assert_eq!(models, set(&["gpt-6-astra", "gpt-6.1-sol"]));
    assert_eq!(body["current"], "gpt-6-astra");
    // `models_scope` is the same digest `/api/state` sends for this config; `efforts` is per listed model.
    assert_eq!(body["models_scope"].as_str().expect("scope").len(), 64);
    assert_eq!(
        body["efforts"]["gpt-6-astra"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
}

/// **Was a 502.** A fresh install has no `models.json`; the route now answers with the price table's model names
/// instead of the documented 502. The sync is disabled here so the test never reaches the network (the real sync is
/// covered by `models_catalog.rs` against a local server).
#[tokio::test]
async fn models_without_a_cached_catalog_falls_back_to_the_price_table() {
    let fixture = Fixture::new();
    fs::write(&fixture.settings, br#"{"model_catalog_url":""}"#).expect("settings");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/models?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(keys(&body), set(&["models", "current", "models_scope", "efforts"]));
    let models: BTreeSet<String> = body["models"]
        .as_array()
        .expect("models")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    assert_eq!(
        models,
        freehand_workbench::catalog::fallback_slugs().into_iter().collect()
    );
}

/// **Was a 502.** No Anthropic key no longer hides the list: the models come from the public catalogue, not from
/// the provider's `/v1/models`, so a key is not needed to answer.
#[tokio::test]
async fn models_do_not_need_an_anthropic_key() {
    let fixture = Fixture::new();
    fs::write(&fixture.settings, br#"{"provider":"anthropic","model_catalog_url":""}"#).expect("settings");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/models?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert!(!body["models"].as_array().expect("models").is_empty(), "{body}");
}

/// `GET /api/models?connection=<cid>` answers for a saved connection without activating it
/// (`connections.picker_config`), and a connection that is not saved is upstream's 404.
#[tokio::test]
async fn models_can_answer_for_a_saved_connection_without_activating_it() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.settings,
        serde_json::to_vec(&json!({
            "web_theme": "dark",
            "connections": {
                "conn1": {
                    "name": "Anthropic",
                    "config": { "provider": "anthropic", "model": "claude-opus-5-5", "auth": "api_key" },
                }
            }
        }))
        .expect("settings"),
    )
    .expect("settings");
    let app = fixture.app();

    let response = send(
        &app,
        signed(Method::GET, "/api/models?connection=conn1&no_project=1", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(keys(&body), set(&["models", "current", "models_scope", "efforts"]));
    assert_eq!(body["current"], "claude-opus-5-5");
    assert_eq!(body["models_scope"].as_str().expect("scope").len(), 64);
    // The active connection did not change.
    assert_eq!(fixture.settings_json()["active_connection"], Value::Null);
    assert_eq!(fixture.settings_json()["provider"], Value::Null);

    let response = send(
        &app,
        signed(Method::GET, "/api/models?connection=nope&no_project=1", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = json_of(response).await;
    assert_eq!(body["error"], "Connection not found.");
    // `connections.picker_config` raises `workbench.require(..., 404)`: the code is the WorkbenchError one.
    assert_eq!(body["code"], "workbench");
}

#[tokio::test]
async fn settings_reports_mcp_servers_skills_and_instructions() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.settings,
        serde_json::to_vec(&json!({
            "mcp_servers": {
                "pointy": { "command": "npx", "args": ["-y", "pointy"] },
                "web": { "url": "https://example.com/mcp" },
                "broken": { "other": 1 },
            }
        }))
        .expect("settings"),
    )
    .expect("settings");
    let skill = fixture.home().join("skills").join("demo");
    fs::create_dir_all(&skill).expect("skill dir");
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: demo\ndescription: A demo skill\n---\nbody\n",
    )
    .expect("SKILL.md");
    fs::write(fixture.home().join("AGENTS.md"), "be brief\n").expect("AGENTS.md");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;

    let mcp = body["mcp"].as_array().expect("mcp rows");
    assert_eq!(mcp.len(), 2, "a server without a command or url is not one");
    let pointy = mcp.iter().find(|row| row["name"] == "pointy").expect("pointy");
    assert_eq!(pointy["target"], "npx -y pointy");
    assert_eq!(pointy["kind"], "command");
    let web = mcp.iter().find(|row| row["name"] == "web").expect("web");
    assert_eq!(web["target"], "https://example.com/mcp");
    assert_eq!(web["kind"], "url");

    let skills = body["skills"].as_array().expect("skills");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0]["name"], "demo");
    assert_eq!(skills[0]["description"], "A demo skill");
    assert!(
        skills[0]["path"].as_str().expect("path").ends_with("SKILL.md"),
        "{skills:?}"
    );
    assert_eq!(
        body["instructions"],
        fixture.home().join("AGENTS.md").to_string_lossy().as_ref()
    );
}

// ---- P8 POST /api/login ----------------------------------------------------------------------------------------

#[tokio::test]
async fn login_with_a_key_saves_it_and_switches_the_provider() {
    let _plaintext = PlaintextEnv::new();
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "opencode-go", "key": "sk-test", "default": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["provider"], "openai-chat");
    assert_eq!(body["current"], "opencode-go");
    assert_eq!(body["api_base"], "https://opencode.ai/inference/go/openai/v1");
    assert_eq!(body["connection_name"], "OpenCode Go");
    assert_eq!(body["connection_credential"]["variable"], "OPENCODEGO_API_KEY");
    assert_eq!(body["connection_credential"]["source"], "saved");
    assert_eq!(body["connection_credential"]["saved"], true);
    assert_eq!(body["connection_credential"]["ready"], true);

    let saved = fixture.auth_json();
    assert_eq!(saved["api_keys"]["OPENCODEGO_API_KEY"], "sk-test");
    assert_eq!(fixture.settings_json()["provider"], "openai-chat");
    assert_eq!(
        fixture.settings_json()["api_base"],
        "https://opencode.ai/inference/go/openai/v1"
    );
    assert_eq!(
        fixture.settings_json()["model"],
        "deepseek-v4.1-flash",
        "the preset's own default model"
    );

    // The same document a fresh GET returns: one state, not a copy.
    let again = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    assert_eq!(again.status(), StatusCode::OK);
    let body = json_of(again).await;
    assert_eq!(body["current"], "opencode-go");
    let opencode = body["credentials"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["id"] == "opencode-go")
        .expect("row")
        .clone();
    assert_eq!(opencode["source"], "saved");
    assert_eq!(opencode["present"], true);
}

#[tokio::test]
async fn login_with_chatgpt_starts_the_oauth_flow_and_answers_the_signin_shape() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post("/api/login", &fixture.hub, &json!({ "service": "chatgpt" })),
    )
    .await;
    // Not 501: the page renders the sign-in row by structure.
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(keys(&body), set(&["signin"]));
    assert_eq!(
        keys(&body["signin"]),
        set(&["url", "error", "done", "code", "service"]),
        "upstream's own shape (`server.Handler.get`, `549`)"
    );
    // The shared OAuth flow has an authorize URL for the page to open; it is not the old "not implemented" stub.
    let url = body["signin"]["url"].as_str().expect("authorize url");
    assert!(url.contains("/api/accounts/authorize?"), "{url}");
    assert!(url.contains("code_challenge_method=S256"), "{url}");
    assert_eq!(body["signin"]["error"], Value::Null, "{body}");
    assert_eq!(
        body["signin"]["done"], false,
        "the browser callback has not happened yet (`server.Hub.sign_in`)"
    );

    // `settings()` reports the same sign-in, as upstream's `self.signin` does.
    let settings = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let settings = json_of(settings).await;
    assert_eq!(settings["signin"]["url"], body["signin"]["url"]);
    assert_eq!(settings["signin"]["done"], false);
}

#[tokio::test]
async fn login_without_a_usable_service_or_key_is_400() {
    let fixture = Fixture::new();
    let app = fixture.app();

    for body in [
        json!({ "service": "nope", "key": "sk" }),
        json!({ "service": "deepseek", "key": "   " }),
        json!({ "service": "deepseek" }),
        json!({}),
    ] {
        let response = send(&app, signed_post("/api/login", &fixture.hub, &body)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        let reply = json_of(response).await;
        assert_eq!(reply["error"], "No key was given.", "{body}");
    }
    assert!(
        !fixture.home().join("auth.json").exists(),
        "a refused login writes nothing"
    );
}

/// `KEYS` (`server.KEYS`) holds only the presets that save an API key; the two Google sign-in services are not
/// rows of it, so saving a key for them is upstream's 400 "No key was given." rather than a write under an empty
/// variable name.
#[tokio::test]
async fn login_to_a_google_service_is_refused() {
    let fixture = Fixture::new();
    let app = fixture.app();
    for service in ["vertex", "vertex-claude"] {
        let response = send(
            &app,
            signed_post(
                "/api/login",
                &fixture.hub,
                &json!({ "service": service, "key": "sk-test" }),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{service}");
        let reply = json_of(response).await;
        assert_eq!(reply["error"], "No key was given.", "{service}");
    }
    assert!(
        !fixture.home().join("auth.json").exists(),
        "a refused login writes nothing"
    );
}

/// `preset("azure")` needs a resource name (`session.service_settings`, `session.service_settings`); without one upstream
/// answers 400 with the place's sentence and the "Add it in Settings → Models." hint.
#[tokio::test]
async fn login_to_azure_without_a_resource_is_the_400_with_the_place_sentence() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "azure", "key": "sk-test", "default": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let reply = json_of(response).await;
    assert_eq!(
        reply["error"],
        "Enter a resource name like my-resource. Add it in Settings → Models."
    );
}

/// A preset whose places all have values (`bedrock`'s region is part of the preset) writes the full address, the
/// key variable and the model.
#[tokio::test]
async fn login_to_bedrock_writes_the_preset_address_and_model() {
    let _plaintext = PlaintextEnv::new();
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "bedrock", "key": "aws-token", "default": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["provider"], "anthropic");
    assert_eq!(body["current"], "bedrock");
    assert_eq!(
        body["api_base"],
        "https://bedrock-runtime.us-east-1.amazonaws.com/anthropic"
    );
    assert_eq!(body["connection_credential"]["variable"], "AWS_BEARER_TOKEN_BEDROCK");
    assert_eq!(fixture.settings_json()["model"], "global.anthropic.claude-opus-5-5");
    let saved = fixture.auth_json();
    assert_eq!(saved["api_keys"]["AWS_BEARER_TOKEN_BEDROCK"], "aws-token");
}

/// The four 0.1.3 hosted services are ordinary rows of `KEYS`/`credentials()` (`server.KEYS`, server.Hub.overview): a key
/// saved under their variable makes the row present with `source: "saved"` and the variable as `detail`. The row new
/// sessions use is decided from the configured address, whose region/resource place `service_of` matches
/// (`session.service_of`), and `connection_credential` reports that same variable — never the key itself.
#[tokio::test]
async fn hosted_service_rows_and_current_service_follow_the_configured_address() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.settings,
        json!({
            "provider": "openai-responses",
            "api_base": "https://contoso-ai.openai.azure.com/openai/v1",
            "api_key_env": "AZURE_OPENAI_API_KEY",
            "model": "prod-gpt",
        })
        .to_string(),
    )
    .expect("settings");
    fixture.write_auth(&json!({"api_keys": {"AZURE_OPENAI_API_KEY": "azure-key-never-shown"}}));
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["current"], "azure", "the resource-filled address is the Azure row");
    let rows = body["credentials"].as_array().expect("rows");
    let azure = rows.iter().find(|row| row["id"] == "azure").expect("azure row");
    assert_eq!(azure["label"], "Azure OpenAI API key");
    assert_eq!(azure["name"], "Azure OpenAI");
    assert_eq!(azure["provider"], "openai-responses");
    assert_eq!(azure["present"], true);
    // The environment wins over `auth.json` (`server.Handler.json`), and a developer machine may carry either.
    let azure_source = if std::env::var_os("AZURE_OPENAI_API_KEY").is_some() {
        "environment"
    } else {
        "saved"
    };
    assert_eq!(azure["source"], azure_source);
    assert_eq!(azure["detail"], "AZURE_OPENAI_API_KEY");
    assert_eq!(azure["primary"], false);
    assert_eq!(
        body["connection_credential"],
        json!({
            "source": azure_source,
            "variable": "AZURE_OPENAI_API_KEY",
            "ready": true,
            "saved": true,
        })
    );
    assert!(
        !serde_json::to_string(&body).unwrap().contains("azure-key-never-shown"),
        "a credential is never sent to the page: {body}"
    );

    // Bedrock's Chat route: the same key variable for its two APIs, and the region in the address is the one that
    // decides the row (not a fixed preset address).
    let fixture = Fixture::new();
    fs::write(
        &fixture.settings,
        json!({
            "provider": "openai-chat",
            "api_base": "https://bedrock-runtime.eu-north-1.amazonaws.com/openai/v1",
            "api_key_env": "AWS_BEARER_TOKEN_BEDROCK",
            "model": "openai.gpt-oss-120b-1:0",
        })
        .to_string(),
    )
    .expect("settings");
    fixture.write_auth(&json!({"api_keys": {}}));
    let app = fixture.app();
    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let body = json_of(response).await;
    assert_eq!(body["current"], "bedrock-openai");
    let row = body["credentials"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["id"] == "bedrock-openai")
        .expect("bedrock-openai row")
        .clone();
    assert_eq!(row["detail"], "AWS_BEARER_TOKEN_BEDROCK");
    // No saved key: only an environment variable a developer machine happens to carry could make it present.
    let bedrock_present = std::env::var_os("AWS_BEARER_TOKEN_BEDROCK").is_some();
    assert_eq!(row["present"], bedrock_present);
    assert_eq!(row["source"], if bedrock_present { "environment" } else { "" });
    assert_eq!(body["connection_credential"]["variable"], "AWS_BEARER_TOKEN_BEDROCK");
    assert_eq!(body["connection_credential"]["ready"], bedrock_present);
}

/// Copilot: this build has no official runtime, so the provider can still be selected (upstream's
/// `set_default_provider(providers.COPILOT)`), while its sign-in and sign-out are the honest 400.
#[tokio::test]
async fn copilot_provider_selects_the_provider_and_its_signin_is_the_install_sentence() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post("/api/provider", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["provider"], "copilot");
    assert_eq!(body["current"], "copilot", "server.Handler.body");
    assert_eq!(fixture.settings_json()["provider"], "copilot");

    let response = send(
        &app,
        signed_post("/api/login", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let reply = json_of(response).await;
    assert_eq!(
        reply["error"],
        "Install Copilot support with Python 3.11+: uv tool install --python 3.12 \"freehand-ai[copilot]\"."
    );

    let response = send(
        &app,
        signed_post("/api/logout", &fixture.hub, &json!({ "service": "copilot" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let reply = json_of(response).await;
    // `server.ApiError` raises `ApiError(400, str(exc))`, and `copilot.invoke("logout")` without an interpreter is
    // `runtime/copilot.py`'s `INSTALL` sentence — no extra wording is invented.
    assert_eq!(
        reply["error"],
        "Install Copilot support with Python 3.11+: uv tool install --python 3.12 \"freehand-ai[copilot]\"."
    );
}

/// The Copilot row reads the runtime's two answers: `present` is `copilot.ready()` (false without the optional
/// Python SDK), while `detail` is the GitHub login the last sign-in remembered (`server.Hub.ready`). The status file
/// comes from the hub's own home, never the machine's, and a remembered sign-in is not presented as present when the
/// runtime itself is missing.
#[tokio::test]
async fn copilot_credentials_row_reports_the_remembered_login_without_pretending_it_is_ready() {
    // Pin the probe cache: an installed Copilot runtime would otherwise make `ready()` true here.
    freehand_core::copilot::set_available_cache(Some(false));
    let fixture = Fixture::new();
    fs::write(
        fixture.home().join("copilot-status.json"),
        r#"{"authenticated": true, "login": "octocat"}"#,
    )
    .expect("copilot-status.json");
    let app = fixture.app();

    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let body = json_of(response).await;
    let copilot = body["credentials"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["id"] == "copilot")
        .expect("the Copilot row");
    assert_eq!(copilot["detail"], "octocat", "server.Hub.overview");
    assert_eq!(
        copilot["present"], false,
        "`ready()` is available() and signed in; the runtime is not installed here"
    );
    assert_eq!(copilot["source"], "");
    assert_eq!(copilot["provider"], "copilot");
    assert_eq!(copilot["primary"], true);

    // `connections.credential`: no saved key, one variable, ready only with the sign-in.
    fs::write(&fixture.settings, br#"{"provider":"copilot"}"#).expect("settings");
    let response = send(&app, signed(Method::GET, "/api/settings?no_project=1", &fixture.hub)).await;
    let body = json_of(response).await;
    assert_eq!(body["provider"], "copilot");
    assert_eq!(body["current"], "copilot");
    assert_eq!(body["connection_credential"]["variable"], "COPILOT_GITHUB_TOKEN");
    assert_eq!(body["connection_credential"]["ready"], false);
    assert_eq!(body["connection_credential"]["saved"], false);
    assert_eq!(body["connection_credential"]["source"], "");
    freehand_core::copilot::set_available_cache(None);
}

// ---- P9 POST /api/provider -------------------------------------------------------------------------------------

#[tokio::test]
async fn provider_switches_to_a_known_service_and_rejects_an_unknown_one() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(
        &app,
        signed_post("/api/provider", &fixture.hub, &json!({ "service": "anthropic" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["provider"], "anthropic");
    assert_eq!(body["current"], "anthropic");
    assert_eq!(body["connection_name"], "Anthropic");
    assert_eq!(body["connection_credential"]["variable"], "ANTHROPIC_API_KEY");
    assert_eq!(fixture.settings_json()["provider"], "anthropic");

    // ChatGPT is a service too, even though it has no key of its own.
    let response = send(
        &app,
        signed_post("/api/provider", &fixture.hub, &json!({ "service": "chatgpt" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["provider"], "openai-responses");
    assert_eq!(body["current"], "openai", "no sign-in, so the key row");

    let response = send(
        &app,
        signed_post("/api/provider", &fixture.hub, &json!({ "service": "nope" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["error"], "Unknown service 'nope'.");
}

// ---- P10 POST /api/logout --------------------------------------------------------------------------------------

#[tokio::test]
async fn logout_removes_the_saved_key_and_rejects_an_unknown_credential() {
    let fixture = Fixture::new();
    let app = fixture.app();
    login_first(&app, &fixture).await;

    let response = send(
        &app,
        signed_post("/api/logout", &fixture.hub, &json!({ "service": "opencode-go" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let opencode = body["credentials"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["id"] == "opencode-go")
        .expect("row")
        .clone();
    assert_eq!(opencode["present"], false, "the key is gone from the document");
    assert_ne!(opencode["source"], "saved");
    assert!(
        fixture
            .auth_json()
            .get("api_keys")
            .and_then(|keys| keys.get("OPENCODEGO_API_KEY"))
            .is_none(),
        "the key is gone from auth.json"
    );

    // ChatGPT's logout clears the tokens and keeps the account record.
    fixture.write_auth(&json!({
        "active": "subject-1",
        "accounts": {
            "subject-1": { "email": "person@example.com", "refresh_token": "rt", "plan_usage": true }
        },
    }));
    let response = send(
        &app,
        signed_post("/api/logout", &fixture.hub, &json!({ "service": "chatgpt" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["credentials"][0]["present"], false);
    let account = fixture.auth_json();
    assert_eq!(account["active"], "subject-1", "the account record stays");
    assert_eq!(account["accounts"]["subject-1"]["email"], "person@example.com");
    assert!(account["accounts"]["subject-1"].get("refresh_token").is_none());

    // A Google sign-in row is not a key row (`KEYS`), so it has no credential to forget.
    for service in ["nope", "vertex"] {
        let response = send(
            &app,
            signed_post("/api/logout", &fixture.hub, &json!({ "service": service })),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{service}");
        assert_eq!(
            json_of(response).await["error"],
            "There is no such credential.",
            "{service}"
        );
    }
}

async fn login_first(app: &Router, fixture: &Fixture) {
    let response = send(
        app,
        signed_post(
            "/api/login",
            &fixture.hub,
            &json!({ "service": "opencode-go", "key": "sk-test", "default": true }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

// ---- authorisation ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn settings_and_login_without_credentials_are_403() {
    let fixture = Fixture::new();
    let app = fixture.app();

    let response = send(&app, request(Method::GET, "/api/settings")).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = send(
        &app,
        post_without_cookie("/api/login", &json!({ "service": "chatgpt" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = json_of(response).await;
    assert_eq!(body["code"], "forbidden");
    assert_eq!(body["error"], "This request did not come from Freehand's own page.");
}
