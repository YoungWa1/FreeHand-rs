//! `GET /api/workbench/limits` and `GET /api/workbench/model-metadata`: the 0.1.3 contract on the real router.
//!
//! These routes have no page-side validation of their own, so the contract is the JSON: `limits` is one row per
//! *present* credential and nothing for a service no reader can report on; on a machine without the Codex CLI the
//! ChatGPT row is the upstream `missing` shape (install/login instructions, no windows, no plan) and never a made-up
//! `ok`. `model-metadata` is a pure local table lookup, so its numbers are pinned exactly.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::json;

use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47824;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47824";

struct Fixture {
    hub: Arc<Hub>,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-wbget-{token}"));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = home.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace, "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        Self {
            hub: Arc::new(hub),
            home,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    /// A signed-in ChatGPT account (`auth.json`), which is what makes the `chatgpt` credential row `present: true`.
    fn sign_in(&self) {
        fs::write(
            self.home.join("auth.json"),
            serde_json::to_vec(&json!({
                "active": "subject",
                "accounts": {"subject": {"refresh_token": "r", "plan_usage": true}},
            }))
            .expect("auth"),
        )
        .expect("auth.json");
    }
}

fn request(path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

// ---- GET /api/workbench/limits ---------------------------------------------------------------------------------

#[tokio::test]
async fn limits_without_a_present_credential_has_no_rows() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(&app, request("/api/workbench/limits", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await,
        json!({"items": []}),
        "no made-up row for an absent service"
    );
}

#[tokio::test]
async fn limits_for_a_signed_in_chatgpt_row_is_the_missing_codex_shape() {
    let fixture = Fixture::new();
    fixture.sign_in();
    freehand_workbench::limits::clear_cache();
    let app = fixture.app();
    let response = send(&app, request("/api/workbench/limits?fresh=1", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "one present credential: {body}");
    let row = &items[0];
    assert_eq!(row["id"], "chatgpt");
    assert_eq!(row["name"], "ChatGPT");
    assert_eq!(row["source"], "Codex CLI");
    assert_eq!(row["manage"], "https://chatgpt.com/settings/usage");
    assert_eq!(row["service"], "ChatGPT plan");
    assert!(row["checked"].is_f64(), "`checked` is a float timestamp: {row}");
    if freehand_workbench::limits::find_codex().is_some() {
        // The rows are then whatever the installed CLI reports; the deterministic branches live in
        // `freehand-workbench/tests/limits.rs`.
        assert!(row.get("state").is_some(), "{row}");
        return;
    }
    assert_eq!(row["state"], "missing");
    assert_eq!(row["install"], "npm install -g @openai/codex");
    assert_eq!(row["login"], "codex login");
    assert_eq!(row["can_install"], freehand_workbench::limits::find_npm().is_some());
    assert!(
        row.get("windows").is_none(),
        "missing must not carry usage windows: {row}"
    );
    assert!(row.get("plan").is_none(), "missing must not carry a plan: {row}");
}

#[tokio::test]
async fn limits_refuses_a_missing_cookie_like_the_other_workbench_routes() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let unsigned = Request::builder()
        .method(Method::GET)
        .uri("/api/workbench/limits")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request");
    let response = send(&app, unsigned).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

// ---- GET /api/workbench/model-metadata -------------------------------------------------------------------------

#[tokio::test]
async fn model_metadata_returns_the_bundled_table_for_the_model() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        request("/api/workbench/model-metadata?model=gpt-6.1-sol", &fixture.hub),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_of(response).await;
    assert_eq!(body["model"], "gpt-6.1-sol");
    assert_eq!(
        body["metadata"],
        json!({
            "context_window": 500000,
            "max_output_tokens": 128000,
            "input_modalities": ["text"],
            "reasoning": true,
        }),
        "the values `freehand.modelmetadata` ships, quoted from the Python table"
    );
}

#[tokio::test]
async fn model_metadata_uses_the_catalogue_cache_when_one_exists() {
    let fixture = Fixture::new();
    fs::write(
        fixture.home.join("models.json"),
        r#"{"models":{"gpt-5":{"context_window":999000,"max_output_tokens":64000,
             "input_modalities":["text"],"reasoning":false}}}"#,
    )
    .expect("models.json");
    let app = fixture.app();
    let response = send(&app, request("/api/workbench/model-metadata?model=gpt-5", &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await["metadata"],
        json!({"context_window": 999000, "max_output_tokens": 64000,
               "input_modalities": ["text"], "reasoning": false})
    );
}

#[tokio::test]
async fn model_metadata_refuses_a_too_long_model_id() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let path = format!("/api/workbench/model-metadata?model={}", "a".repeat(501));
    let response = send(&app, request(&path, &fixture.hub)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json_of(response).await;
    assert_eq!(body["error"], json!("Invalid model ID."));
    assert_eq!(body["code"], json!("workbench"));
}
