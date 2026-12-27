//! Management panel (§7.1/§8.2): loopback-only JSON API plus one static page.
//!
//! Request validation follows `freehand-server/src/http/auth.rs:38-72`: exact loopback `Host`, same-origin
//! `Origin` when present, `Content-Type: application/json` for state-changing requests, and a constant-time
//! `Authorization: Bearer <token>` (the page may also pass `?token=` once and moves it to sessionStorage).
//! Every response carries CSP, nosniff, no-store and no-referrer headers.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use crate::config::{self, SuperAgentConfig};
use crate::engine::Engine;
use crate::model::random_hex;

const PAGE_HTML: &str = include_str!("panel_assets/index.html");
const PANEL_JS: &str = include_str!("panel_assets/panel.js");
const PANEL_PAGES_JS: &str = include_str!("panel_assets/panel_pages.js");
const PANEL_CSS: &str = include_str!("panel_assets/panel.css");
const CSP: &str = "default-src 'self'; frame-ancestors 'none'; base-uri 'none'";

#[derive(Clone)]
pub struct PanelState {
    pub engine: Arc<Engine>,
    pub token: Arc<String>,
    pub port: u16,
}

pub struct PanelHandle {
    pub url: String,
    pub token: String,
    pub port: u16,
    pub task: tokio::task::JoinHandle<()>,
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn header_text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// `Host` must be exactly `127.0.0.1:<port>` or `localhost:<port>` (no `[::1]`, no case variants).
pub fn host_ok(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = header_text(headers, header::HOST) else {
        return false;
    };
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// An `Origin`, when sent, must equal one of our two loopback origins.
pub fn origin_ok(headers: &HeaderMap, port: u16) -> bool {
    match header_text(headers, header::ORIGIN) {
        None => true,
        Some(origin) => origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}"),
    }
}

pub fn content_type_json(headers: &HeaderMap) -> bool {
    header_text(headers, header::CONTENT_TYPE)
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    header_text(headers, header::AUTHORIZATION).and_then(|value| value.strip_prefix("Bearer "))
}

fn query_token(query: Option<&str>) -> Option<&str> {
    for pair in query?.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == "token" && !value.is_empty() {
            return Some(value);
        }
    }
    None
}

fn is_changing(method: &str) -> bool {
    matches!(method, "POST" | "PUT" | "PATCH" | "DELETE")
}

/// The four checks in order: Host → Origin → Content-Type (changing) → Bearer. The page `GET /` may carry
/// `?token=`, everything under `/api/` needs the Bearer header. Refused before any body is read.
pub fn request_allowed(
    method: &str,
    path: &str,
    query: Option<&str>,
    headers: &HeaderMap,
    port: u16,
    token: &str,
) -> Result<(), &'static str> {
    if !host_ok(headers, port) {
        return Err("host");
    }
    if !origin_ok(headers, port) {
        return Err("origin");
    }
    let changing = is_changing(method);
    if changing && !content_type_json(headers) {
        return Err("content-type");
    }
    let needs_token = path == "/" || path.starts_with("/api/");
    if needs_token {
        let mut given = bearer(headers);
        if given.is_none() && path == "/" && !changing && matches!(method, "GET" | "HEAD") {
            given = query_token(query);
        }
        let ok = given
            .map(|value| constant_time_eq(value.as_bytes(), token.as_bytes()))
            .unwrap_or(false);
        if !ok {
            return Err("authorization");
        }
    }
    Ok(())
}

fn with_security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

fn text_response(status: StatusCode, body: &'static str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response()
}

fn asset_response(content_type: &'static str, body: &'static str) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, content_type)], body).into_response()
}

fn json_response(status: StatusCode, value: Value) -> Response {
    (status, Json(value)).into_response()
}

fn error_response(status: StatusCode, message: &str) -> Response {
    json_response(status, json!({"error": message}))
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

async fn guard(State(state): State<PanelState>, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let method = parts.method.as_str().to_string();
    let path = parts.uri.path().to_string();
    let query = parts.uri.query().map(str::to_string);
    if request_allowed(
        &method,
        &path,
        query.as_deref(),
        &parts.headers,
        state.port,
        &state.token,
    )
    .is_err()
    {
        // Refused before any handler or body read.
        return with_security_headers(text_response(StatusCode::FORBIDDEN, "Forbidden.\n"));
    }
    let response = next.run(Request::from_parts(parts, body)).await;
    with_security_headers(response)
}

/// The panel router; `start` binds it on loopback and returns the one-time URL with its token.
pub fn router(state: PanelState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/panel.js", get(panel_js))
        .route("/panel-pages.js", get(panel_pages_js))
        .route("/panel.css", get(panel_css))
        .route("/api/superagent/ping", get(ping))
        .route("/api/superagent/overview", get(overview))
        .route("/api/superagent/tickets", get(tickets))
        .route("/api/superagent/tickets/:id", get(ticket_detail))
        .route("/api/superagent/tickets/:id/stop", post(stop_ticket))
        .route("/api/superagent/tickets/:id/retry", post(retry_ticket))
        .route("/api/superagent/triggers", get(triggers))
        .route("/api/superagent/triggers/:id/reevaluate", post(reevaluate))
        .route("/api/superagent/decisions", get(decisions))
        .route("/api/superagent/sources", get(sources))
        .route("/api/superagent/settings", get(settings))
        .route("/api/superagent/settings/:block", put(put_settings))
        .route("/api/superagent/settings-history", get(settings_history))
        .route("/api/superagent/executor/pause", post(pause))
        .route("/api/superagent/threads", get(threads))
        .route("/api/superagent/thread", get(thread))
        .route("/api/superagent/search", get(search))
        .route("/api/superagent/decisions/:id/dismiss", post(dismiss_decision))
        .route("/api/superagent/triggers/:id/requeue", post(requeue_trigger))
        .route("/api/superagent/policy-sync/:id", post(policy_sync))
        .route("/api/superagent/setup/check", post(setup_check))
        .route("/api/superagent/prompts", get(prompts))
        .route("/api/superagent/prompts/preview", post(prompts_preview))
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

/// Bind `127.0.0.1:<port>` (port 0 = random) and serve the panel until the task is aborted.
pub async fn start(engine: Arc<Engine>, port: u16) -> Result<PanelHandle, String> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("panel cannot listen on 127.0.0.1:{port} ({error})"))?;
    let bound = listener
        .local_addr()
        .map_err(|error| format!("panel address: {error}"))?;
    let token = random_hex(32);
    let state = PanelState {
        engine,
        token: Arc::new(token.clone()),
        port: bound.port(),
    };
    let app = router(state);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(PanelHandle {
        url: format!("http://127.0.0.1:{}/?token={}", bound.port(), token),
        token,
        port: bound.port(),
        task,
    })
}

async fn index() -> Response {
    asset_response("text/html; charset=utf-8", PAGE_HTML)
}
async fn panel_js() -> Response {
    asset_response("application/javascript; charset=utf-8", PANEL_JS)
}
async fn panel_pages_js() -> Response {
    asset_response("application/javascript; charset=utf-8", PANEL_PAGES_JS)
}
async fn panel_css() -> Response {
    asset_response("text/css; charset=utf-8", PANEL_CSS)
}
async fn not_found() -> Response {
    text_response(StatusCode::NOT_FOUND, "Not found.\n")
}

/// Run blocking SQLite/file work off the Tokio worker threads. The Engine serialises every read and write
/// behind one `std::sync::Mutex<Store>` and rusqlite is synchronous, so a slow query or an `icacls` call in a
/// handler would otherwise block an entire runtime thread (review R9).
async fn engine_call<T, F>(engine: Arc<Engine>, job: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Engine) -> T + Send + 'static,
{
    tokio::task::spawn_blocking(move || job(&engine))
        .await
        .map_err(|error| format!("panel task failed: {error}"))
}

async fn ping(State(state): State<PanelState>) -> Json<Value> {
    let policy_version = engine_call(Arc::clone(&state.engine), |engine| engine.policy_version())
        .await
        .unwrap_or_default();
    Json(json!({
        "ok": true,
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "build": config::build_label(),
        "policyVersion": policy_version,
    }))
}

async fn overview(State(state): State<PanelState>) -> Json<Value> {
    let now = unix_now();
    let mut value = engine_call(Arc::clone(&state.engine), move |engine| engine.overview_at(now))
        .await
        .unwrap_or_else(|error| json!({"error": error}));
    if let Some(object) = value.as_object_mut() {
        object.insert("serverNow".to_string(), json!(now));
    }
    Json(value)
}

async fn tickets(State(state): State<PanelState>, Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    let filter = query.get("state").cloned().unwrap_or_else(|| "all".to_string());
    let now = unix_now();
    Json(
        engine_call(Arc::clone(&state.engine), move |engine| {
            engine.tickets_filtered(&filter, now)
        })
        .await
        .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn ticket_detail(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    match engine_call(Arc::clone(&state.engine), move |engine| engine.ticket_view(&id)).await {
        Ok(Some(view)) => json_response(StatusCode::OK, view),
        Ok(None) => error_response(StatusCode::NOT_FOUND, "no such ticket"),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn triggers(State(state): State<PanelState>) -> Json<Value> {
    Json(
        engine_call(
            Arc::clone(&state.engine),
            |engine| json!({"triggers": engine.triggers_view(200)}),
        )
        .await
        .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn decisions(State(state): State<PanelState>, Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    let kind = query
        .get("kind")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_default();
    let window_24h = query.get("window").map(String::as_str) == Some("24h");
    let now = unix_now();
    Json(
        engine_call(Arc::clone(&state.engine), move |engine| {
            let kind = Some(kind.as_str()).filter(|value| !value.is_empty());
            json!({"decisions": engine.decisions_filtered(200, kind, window_24h, now)})
        })
        .await
        .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn sources(State(state): State<PanelState>) -> Json<Value> {
    let now = unix_now();
    Json(
        engine_call(
            Arc::clone(&state.engine),
            move |engine| json!({"sources": engine.sources_view_at(now)}),
        )
        .await
        .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn settings(State(state): State<PanelState>) -> Json<Value> {
    Json(
        engine_call(Arc::clone(&state.engine), |engine| engine.settings_view())
            .await
            .unwrap_or_else(|error| json!({"error": error})),
    )
}

fn engine_error(message: &str) -> Response {
    if message.starts_with("no ticket")
        || message.starts_with("no trigger")
        || message.starts_with("no decision")
        || message.starts_with("no source")
    {
        error_response(StatusCode::NOT_FOUND, message)
    } else if message.contains("cannot begin") || message.contains("cannot commit") {
        error_response(StatusCode::INTERNAL_SERVER_ERROR, message)
    } else {
        error_response(StatusCode::BAD_REQUEST, message)
    }
}

async fn stop_ticket(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    let now = unix_now();
    let ticket = id.clone();
    match engine_call(Arc::clone(&state.engine), move |engine| {
        engine.stop_ticket(&ticket, now)
    })
    .await
    {
        Ok(Ok(())) => json_response(StatusCode::OK, json!({"ok": true, "ticket": id})),
        Ok(Err(message)) => engine_error(&message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn retry_ticket(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    let now = unix_now();
    let ticket = id.clone();
    match engine_call(Arc::clone(&state.engine), move |engine| {
        engine.retry_ticket(&ticket, now)
    })
    .await
    {
        Ok(Ok(assignment)) => json_response(
            StatusCode::OK,
            json!({"ok": true, "ticket": id, "assignment": assignment}),
        ),
        Ok(Err(message)) => engine_error(&message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn reevaluate(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    let now = unix_now();
    let trigger = id.clone();
    match engine_call(Arc::clone(&state.engine), move |engine| {
        engine.reevaluate_trigger(&trigger, now)
    })
    .await
    {
        Ok(Ok(outcome)) => json_response(StatusCode::OK, json!({"ok": true, "trigger": id, "outcome": outcome})),
        Ok(Err(message)) => engine_error(&message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn threads(State(state): State<PanelState>, Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    let filter = query.get("filter").cloned().unwrap_or_else(|| "all".to_string());
    let now = unix_now();
    Json(
        engine_call(
            Arc::clone(&state.engine),
            move |engine| json!({"filter": filter, "threads": engine.threads_view(&filter, now)}),
        )
        .await
        .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn thread(State(state): State<PanelState>, Query(query): Query<HashMap<String, String>>) -> Response {
    let Some(key) = query.get("key").filter(|value| !value.trim().is_empty()).cloned() else {
        return error_response(StatusCode::BAD_REQUEST, "key is required");
    };
    let now = unix_now();
    match engine_call(Arc::clone(&state.engine), move |engine| engine.thread_view(&key, now)).await {
        Ok(Some(view)) => json_response(StatusCode::OK, view),
        Ok(None) => error_response(StatusCode::NOT_FOUND, "no such thread"),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn search(State(state): State<PanelState>, Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    let q = query.get("q").cloned().unwrap_or_default();
    let now = unix_now();
    Json(
        engine_call(Arc::clone(&state.engine), move |engine| engine.search_view(&q, now))
            .await
            .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn dismiss_decision(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    let now = unix_now();
    let decision = id.clone();
    match engine_call(Arc::clone(&state.engine), move |engine| {
        engine.dismiss_decision(&decision, now)
    })
    .await
    {
        Ok(Ok(decision)) => json_response(StatusCode::OK, json!({"ok": true, "decision": decision})),
        Ok(Err(message)) => engine_error(&message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn requeue_trigger(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    let now = unix_now();
    let trigger = id.clone();
    match engine_call(Arc::clone(&state.engine), move |engine| {
        engine.reevaluate_trigger(&trigger, now)
    })
    .await
    {
        Ok(Ok(outcome)) => json_response(
            StatusCode::OK,
            json!({"ok": true, "trigger": id, "queued": true, "outcome": outcome}),
        ),
        Ok(Err(message)) => engine_error(&message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn policy_sync(State(state): State<PanelState>, Path(id): Path<String>) -> Response {
    let now = unix_now();
    let decision = id.clone();
    match engine_call(Arc::clone(&state.engine), move |engine| {
        engine.policy_sync(&decision, now)
    })
    .await
    {
        Ok(Ok(value)) => json_response(StatusCode::OK, value),
        Ok(Err(message)) => engine_error(&message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn setup_check(State(state): State<PanelState>) -> Json<Value> {
    let now = unix_now();
    Json(
        engine_call(Arc::clone(&state.engine), move |engine| engine.setup_check(now))
            .await
            .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn prompts(State(state): State<PanelState>) -> Json<Value> {
    Json(
        engine_call(Arc::clone(&state.engine), |engine| engine.prompts_view())
            .await
            .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn prompts_preview(State(state): State<PanelState>, Json(body): Json<Value>) -> Response {
    let Some(value) = body.get("value").cloned() else {
        return error_response(StatusCode::BAD_REQUEST, "value is required");
    };
    match engine_call(Arc::clone(&state.engine), move |engine| engine.prompts_preview(&value)).await {
        Ok(Ok(view)) => json_response(StatusCode::OK, view),
        Ok(Err(message)) => error_response(StatusCode::BAD_REQUEST, &message),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn settings_history(State(state): State<PanelState>) -> Json<Value> {
    Json(
        engine_call(Arc::clone(&state.engine), |engine| engine.policy_history_view())
            .await
            .unwrap_or_else(|error| json!({"error": error})),
    )
}

async fn pause(State(state): State<PanelState>, Json(body): Json<Value>) -> Response {
    let Some(paused) = body.get("paused").and_then(Value::as_bool) else {
        return error_response(StatusCode::BAD_REQUEST, "paused must be a boolean");
    };
    let now = unix_now();
    let _ = engine_call(Arc::clone(&state.engine), move |engine| {
        engine.set_paused(paused, now);
    })
    .await;
    json_response(StatusCode::OK, json!({"ok": true, "paused": paused}))
}

/// Replace one `superagent.json` block (`eval` | `policy` | `executor` | `sources` | `panel`).
pub fn apply_settings_block(cfg: &SuperAgentConfig, block: &str, value: Value) -> Result<SuperAgentConfig, String> {
    let mut next = cfg.clone();
    match block {
        "eval" => next.eval = serde_json::from_value(value).map_err(|error| format!("eval: {error}"))?,
        "policy" => next.policy = serde_json::from_value(value).map_err(|error| format!("policy: {error}"))?,
        "executor" => next.executor = serde_json::from_value(value).map_err(|error| format!("executor: {error}"))?,
        "sources" => next.sources = serde_json::from_value(value).map_err(|error| format!("sources: {error}"))?,
        "panel" => next.panel = serde_json::from_value(value).map_err(|error| format!("panel: {error}"))?,
        "prompts" => next.prompts = serde_json::from_value(value).map_err(|error| format!("prompts: {error}"))?,
        other => {
            return Err(format!(
                "unknown settings block `{other}` (eval|policy|executor|sources|panel|prompts)"
            ))
        }
    }
    Ok(next)
}

async fn put_settings(State(state): State<PanelState>, Path(block): Path<String>, Json(body): Json<Value>) -> Response {
    let revision = body.get("revision").and_then(Value::as_str).unwrap_or("").to_string();
    let Some(value) = body.get("value").cloned() else {
        return error_response(StatusCode::BAD_REQUEST, "value is required");
    };
    let now = unix_now();
    // Reading the config, validating it, writing `superagent.json` (which may spawn `icacls` on Windows) and
    // applying the change all happen on the blocking pool (review R9).
    let outcome = engine_call(
        Arc::clone(&state.engine),
        move |engine| -> Result<Value, (StatusCode, Value)> {
            let current = engine.config();
            if !constant_time_eq(revision.as_bytes(), current.revision().as_bytes()) {
                return Err((
                    StatusCode::CONFLICT,
                    json!({"error": "revision mismatch", "revision": current.revision()}),
                ));
            }
            let next = apply_settings_block(&current, &block, value)
                .map_err(|message| (StatusCode::BAD_REQUEST, json!({"error": message})))?;
            let problems = config::validate(&next);
            if !problems.is_empty() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    json!({"error": "invalid settings", "problems": problems}),
                ));
            }
            config::save_config(engine.state_dir(), &next)
                .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": error})))?;
            engine
                .set_config(next, now)
                .map_err(|message| (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": message})))?;
            Ok(engine.settings_view())
        },
    )
    .await;
    match outcome {
        Ok(Ok(view)) => json_response(StatusCode::OK, view),
        Ok(Err((status, value))) => json_response(status, value),
        Err(message) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn four_layer_checks_reject_bad_requests() {
        let port = 9999;
        let token = "secret-token";
        let auth = "Bearer secret-token";
        let ok = headers(&[("host", "127.0.0.1:9999"), ("authorization", auth)]);
        assert!(request_allowed("GET", "/api/superagent/ping", None, &ok, port, token).is_ok());
        assert!(request_allowed(
            "GET",
            "/api/superagent/ping",
            None,
            &headers(&[("host", "localhost:9999"), ("authorization", auth)]),
            port,
            token
        )
        .is_ok());
        for bad_host in ["evil.example:9999", "[::1]:9999", "LOCALHOST:9999", "127.0.0.1:1"] {
            let map = headers(&[("host", bad_host), ("authorization", auth)]);
            assert_eq!(
                request_allowed("GET", "/api/superagent/ping", None, &map, port, token),
                Err("host")
            );
        }
        let bad_origin = headers(&[
            ("host", "127.0.0.1:9999"),
            ("origin", "http://evil.example"),
            ("authorization", auth),
        ]);
        assert_eq!(
            request_allowed("GET", "/api/superagent/ping", None, &bad_origin, port, token),
            Err("origin")
        );
        let same_origin = headers(&[
            ("host", "127.0.0.1:9999"),
            ("origin", "http://127.0.0.1:9999"),
            ("authorization", auth),
        ]);
        assert!(request_allowed("GET", "/api/superagent/ping", None, &same_origin, port, token).is_ok());
        let post_no_ct = headers(&[("host", "127.0.0.1:9999"), ("authorization", auth)]);
        assert_eq!(
            request_allowed("POST", "/api/superagent/executor/pause", None, &post_no_ct, port, token),
            Err("content-type")
        );
        let post_ok = headers(&[
            ("host", "127.0.0.1:9999"),
            ("authorization", auth),
            ("content-type", "application/json; charset=utf-8"),
        ]);
        assert!(request_allowed("POST", "/api/superagent/executor/pause", None, &post_ok, port, token).is_ok());
        let no_auth = headers(&[("host", "127.0.0.1:9999")]);
        assert_eq!(
            request_allowed("GET", "/api/superagent/ping", None, &no_auth, port, token),
            Err("authorization")
        );
        let wrong = headers(&[("host", "127.0.0.1:9999"), ("authorization", "Bearer nope")]);
        assert_eq!(
            request_allowed("GET", "/api/superagent/ping", None, &wrong, port, token),
            Err("authorization")
        );
        // The one-time page token is accepted only on `GET /`.
        let page = headers(&[("host", "127.0.0.1:9999")]);
        assert!(request_allowed("GET", "/", Some("token=secret-token"), &page, port, token).is_ok());
        assert_eq!(
            request_allowed(
                "GET",
                "/api/superagent/ping",
                Some("token=secret-token"),
                &page,
                port,
                token
            ),
            Err("authorization")
        );
        let post_page = headers(&[("host", "127.0.0.1:9999"), ("content-type", "application/json")]);
        assert_eq!(
            request_allowed("POST", "/", Some("token=secret-token"), &post_page, port, token),
            Err("authorization")
        );
        // Static assets need only Host/Origin.
        assert!(request_allowed("GET", "/panel.js", None, &page, port, token).is_ok());
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[test]
    fn settings_blocks_replace_one_section_and_reject_unknown() {
        let cfg = SuperAgentConfig::default();
        let next = apply_settings_block(&cfg, "executor", json!({"maxWorkers": 4})).unwrap();
        assert_eq!(next.executor.max_workers, 4);
        assert_eq!(next.eval, cfg.eval);
        let auto = apply_settings_block(&cfg, "eval", json!({"acceptMode": "auto"})).unwrap();
        assert_eq!(auto.eval.accept_mode, crate::model::AcceptMode::Auto);
        assert!(apply_settings_block(&cfg, "nope", json!({})).is_err());
        assert!(apply_settings_block(&cfg, "executor", json!({"maxWorkers": "four"})).is_err());
    }

    /// Mirrors `new-bot-main/conventions.test.ts`: the panel frontend stays within its security and polling
    /// conventions (external script only, no HTML string sinks, no persistent token, confirmed actions).
    #[test]
    fn panel_frontend_keeps_its_security_and_polling_conventions() {
        assert!(
            !PAGE_HTML.contains("onclick=") && !PAGE_HTML.contains("onload="),
            "inline event handler in index.html"
        );
        assert!(
            !PAGE_HTML.contains("<style") && !PAGE_HTML.contains(" style="),
            "inline style in index.html"
        );
        assert_eq!(
            PAGE_HTML.matches("<script").count(),
            2,
            "two external script tags expected"
        );
        assert!(PAGE_HTML.contains("<script src=\"/panel.js\"></script>"));
        assert!(PAGE_HTML.contains("<script src=\"/panel-pages.js\"></script>"));
        for forbidden in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function",
            "localStorage",
            "onclick=",
        ] {
            for (name, source) in [("panel.js", PANEL_JS), ("panel-pages.js", PANEL_PAGES_JS)] {
                assert!(!source.contains(forbidden), "{name} must not contain {forbidden}");
            }
        }
        for required in [
            "textContent",
            "sessionStorage",
            "replaceState",
            "confirm(",
            "AbortController",
            "visibilitychange",
            "Authorization",
            "setInterval",
            "serverNow",
            "showTab",
        ] {
            assert!(PANEL_JS.contains(required), "panel.js must keep {required}");
        }
        for required in [
            "textContent",
            "confirm(",
            "/api/superagent/",
            "openDetail",
            "renderDetail",
            "threads?filter=",
            "tickets?state=",
            "settings/prompts",
            "setup/check",
            "decisions/",
        ] {
            assert!(PANEL_PAGES_JS.contains(required), "panel-pages.js must keep {required}");
        }
        assert!(
            !PANEL_CSS.contains("url("),
            "panel.css must not load external resources"
        );
        assert!(PANEL_CSS.contains("button:disabled"));
        assert!(PANEL_CSS.contains("[hidden]"));
    }
}
