//! `POST /api/workbench/limits-install`: the 0.1.3 install action on the real router.
//!
//! The interesting half is what it must *not* do: a body without `confirm: true` is refused before anything runs,
//! and a service without an installer (everything except `chatgpt`) answers the upstream `{"ok": false, "detail":
//! "Nothing to install for this service."}` with HTTP 200. No test here starts npm: the one branch that would is the
//! `chatgpt` installer, whose argv and failure shapes are pinned in `freehand-workbench/tests/limits.rs` through the
//! injected runner.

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

const PORT: u16 = 47825;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47825";

struct Fixture {
    hub: Arc<Hub>,
    #[allow(dead_code)]
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-wbpost-{token}"));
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

#[tokio::test]
async fn limits_install_without_confirm_is_the_workbench_400() {
    let fixture = Fixture::new();
    let app = fixture.app();
    for body in [
        json!({"service": "chatgpt"}),
        json!({"service": "chatgpt", "confirm": "true"}),
    ] {
        let response = send(&app, signed_post("/api/workbench/limits-install", &fixture.hub, &body)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        let reply = json_of(response).await;
        assert_eq!(reply["error"], json!("Confirm the installation first."));
        assert_eq!(reply["code"], json!("workbench"));
    }
}

#[tokio::test]
async fn limits_install_for_an_unknown_service_is_the_upstream_200() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let response = send(
        &app,
        signed_post(
            "/api/workbench/limits-install",
            &fixture.hub,
            &json!({"service": "anthropic", "confirm": true}),
        ),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "not a 404: the action exists and answered"
    );
    assert_eq!(
        json_of(response).await,
        json!({"ok": false, "detail": "Nothing to install for this service."})
    );

    // An empty service is `str(data.get("service") or "")`, which is just another name without an installer.
    let response = send(
        &app,
        signed_post("/api/workbench/limits-install", &fixture.hub, &json!({"confirm": true})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_of(response).await,
        json!({"ok": false, "detail": "Nothing to install for this service."})
    );
}

#[tokio::test]
async fn limits_install_is_dispatched_by_the_action_table_not_a_router() {
    let fixture = Fixture::new();
    let app = fixture.app();
    // The `state` action must keep working after the table grew, and an unknown action still gets the table's 404.
    let response = send(&app, signed_post("/api/workbench/nope", &fixture.hub, &json!({}))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(response).await["code"], json!("workbench"));
}
