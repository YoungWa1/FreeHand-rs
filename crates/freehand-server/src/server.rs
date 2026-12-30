//! Router assembly; the middleware order is part of the contract.
//!
//! The order of a request, exactly as `server.py` performs it (`do_GET` 726-763, `do_POST` 960-978):
//!
//! 1. record activity (`hub.active`);
//! 2. `GET /` with a `token` in the query → the 303 sign-in redirect, **before authorisation**;
//! 3. authorise (`Host`, `Origin`, `Content-Type`, cookie/`Bearer`);
//! 4. static files, then the routes, then the 404.
//!
//! Step 2 is why the root handler does not take [`AllowedGet`](crate::http::auth::AllowedGet): a browser opening
//! the address the terminal printed has no cookie yet, and authorising first would kill the only way back in.
//! Routed handlers take the authorising extractor first, so a refused request's body is never read.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{middleware, Router};
use serde_json::json;
use tower::{Layer, Service};

use crate::http::auth::{self, AllowedGet};
use crate::http::blocking;
use crate::http::reply;
use crate::http::routes_actions as actions;
use crate::http::routes_extras as extras;
use crate::http::routes_files as files;
use crate::http::routes_misc as misc;
use crate::http::routes_rewind as rewind;
use crate::http::routes_search as search;
use crate::http::routes_session as sessions;
use crate::http::routes_settings as settings;
use crate::http::routes_settings_open as settings_open;
use crate::http::routes_terminal as terminal;
use crate::http::routes_workbench as workbench;
use crate::hub::{self, Hub};
use crate::r#static as page;

pub fn router(hub: Hub) -> Router {
    router_shared(Arc::new(hub))
}

/// The same router, sharing the hub: tests need the handle to emit events while the server is running.
pub fn router_shared(hub: Arc<Hub>) -> Router {
    let activity = Arc::clone(&hub);
    let inner: Router<Arc<Hub>> = Router::new()
        .merge(core_routes())
        .merge(session_routes())
        .merge(settings_routes())
        .merge(listing_routes())
        .merge(workbench_routes())
        .merge(file_routes())
        .merge(session_action_routes());
    // Routes owned by `routes_misc` are folded in here rather than listed above: a workstream could add them without
    // editing this table, and the two tables cannot drift.
    let inner = misc::register(inner);
    // The terminal routes own their own paths (shell, the workbench terminal actions); folding them in here keeps
    // this table from growing a second copy.
    let inner = terminal::register(inner);
    let inner = inner
        .fallback(fallback)
        // Activity is recorded for every request, including a refused one and the sign-in redirect.
        .layer(middleware::from_fn_with_state(activity, record_activity))
        .with_state(hub);
    // Normalisation must wrap the *matching*, not each matched route: `server.unexpected` splits the path and drops
    // empty segments before dispatch, so `/api/ping/` and `//api//ping` reach the same handler.
    Router::new().fallback_service(NormalizePath.layer(inner))
}

/// The page's own two endpoints: liveness and the address the terminal prints.
fn core_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/ping", get(ping))
        .route("/api/ticket", get(ticket))
}

/// Opening a session and the reading loop (`G1`, `G5`-`G8`, `G17`).
fn session_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/state", get(sessions::g_state))
        .route("/api/sessions", post(sessions::p_sessions))
        .route("/api/sessions/:sid", get(sessions::g_session))
        .route("/api/sessions/:sid/context", get(sessions::g_context))
        .route("/api/sessions/:sid/events", get(sessions::g_events))
        .route("/api/projects", post(sessions::p_projects))
        // 0.2.1 `POST /api/projects/rename`: a saved sidebar label, without moving the folder.
        .route("/api/projects/rename", post(sessions::p_projects_rename))
        .route("/api/trust", post(sessions::p_trust))
        // 0.2.0 `POST /api/warm-snapshot`: prepare a project's shared snapshot store (`snapshots.warm_async`).
        .route("/api/warm-snapshot", post(sessions::p_warm_snapshot))
        .route("/api/shutdown", post(sessions::p_shutdown))
        .route("/api/sessions/:sid/message", post(sessions::p_message))
        .route("/api/sessions/:sid/resume", post(sessions::p_resume))
        .route("/api/sessions/:sid/interrupt", post(sessions::p_interrupt))
}

/// Settings, models and credentials (`G3`, `P4`-`P9`).
fn settings_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/models", get(settings::g_models))
        .route("/api/settings", get(settings::g_settings).post(settings::p_settings))
        // 0.2.1 `POST /api/settings/open`: open `config.json` in the system's editor.
        .route("/api/settings/open", post(settings_open::p_settings_open))
        .route("/api/login", post(settings::p_login))
        .route("/api/provider", post(settings::p_provider))
        .route("/api/logout", post(settings::p_logout))
}

/// Listing and discovery (M6, G9/G10/G12/G13/G26): archived sessions, the `/` menu, search, `@` files, models, and
/// the MCP tool list of a server named in the settings.
fn listing_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/archived", get(search::g_archived))
        .route("/api/commands", get(search::g_commands))
        .route("/api/search", get(search::g_search))
        // 0.2.0: one sidebar list, paged on its own (`server.Hub.sidebar`).
        .route("/api/sidebar", get(search::g_sidebar))
        .route(
            "/api/additional-directories",
            get(search::g_additional_directories).post(search::p_additional_directories),
        )
        .route("/api/files", get(search::g_files))
        .route("/api/sessions/:sid/models", get(search::g_session_models))
        // `model-icons` and `POST /api/mcp` belong to `routes_misc`, which registers its own table and is folded in
        // below so that a second workstream could own them without touching this one.
        .route("/api/mcp/:name/tools", get(extras::g_mcp_tools))
}

/// Workbench (M6, G2/G3/P2): the actions are `freehand-workbench`'s; `bootstrap.js` is a static segment and must
/// win over `:action` (matchit prefers it, and the acceptance test asserts it).
fn workbench_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/workbench/bootstrap.js", get(workbench::g_bootstrap))
        .route(
            "/api/workbench/:action",
            get(workbench::g_workbench).post(workbench::p_workbench),
        )
}

/// Files, images and the checkpoint views (M6, G4, G16-G25).
fn file_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/sessions/:sid/pdf", get(extras::g_pdf))
        .route("/api/sessions/:sid/images/:file", get(files::g_image))
        .route("/api/sessions/:sid/queued-images/:file", get(files::g_queued_image))
        .route("/api/sessions/:sid/file", get(files::g_file))
        .route("/api/sessions/:sid/file-info", get(files::g_file_info))
        .route("/api/sessions/:sid/file-preview", get(files::g_file_preview))
        .route("/api/sessions/:sid/download", get(files::g_download))
        .route("/api/sessions/:sid/changes", get(extras::g_changes))
        .route("/api/sessions/:sid/rewind-preview", get(extras::g_rewind_preview))
        .route("/api/sessions/:sid/export", get(extras::g_export))
}

/// The session operations (`P15`-`P25`): undo, rewind, their flag, branch, delete, config and title.
fn session_action_routes() -> Router<Arc<Hub>> {
    Router::new()
        .route("/api/sessions/:sid/revert-files", post(rewind::p_revert_files))
        .route("/api/sessions/:sid/undo", post(rewind::p_undo))
        .route("/api/sessions/:sid/rewind", post(rewind::p_rewind))
        // 0.1.4 `POST /api/sessions/{sid}/put-back`: restore the person's files a forced rewind replaced. It lived
        // in `routes_actions::register_suggestion` (only ever called by tests), so the production table served 404
        // (F44). Register it here with the other rewind routes.
        .route("/api/sessions/:sid/put-back", post(rewind::p_put_back))
        .route("/api/sessions/:sid/flag", post(extras::p_flag))
        .route("/api/sessions/:sid/branch", post(actions::p_branch))
        .route("/api/sessions/:sid/delete", post(actions::p_delete))
        .route("/api/sessions/:sid/unqueue", post(extras::p_unqueue))
        .route("/api/sessions/:sid/suggestion", post(actions::p_suggestion))
        .route("/api/sessions/:sid/config", post(actions::p_config))
        .route("/api/sessions/:sid/title", post(extras::p_title))
        // 0.2.0 `POST /api/sessions/{sid}/answer`: resolve one `request_user_input` request (`questions.py`).
        .route("/api/sessions/:sid/answer", post(actions::p_answer))
        // 0.2.1 `POST /api/sessions/{sid}/question-draft`: a form reports the drafts it holds.
        .route("/api/sessions/:sid/question-draft", post(actions::p_question_draft))
}

/// `[p for p in path.split("/") if p]`, joined back: `/api/ping/` and `//api//ping` become `/api/ping`.
fn normalize_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        out.push('/');
        out.push_str(segment);
    }
    if out.is_empty() {
        "/".to_string()
    } else {
        out
    }
}

/// The path exactly as it arrived. Static lookup uses it (`url.path in STATIC` upstream), so `/app.js/` stays a
/// 404 even though `/api/ping/` is normalised to a route.
#[derive(Debug, Clone)]
pub struct OriginalPath(pub String);

#[derive(Clone, Copy)]
pub struct NormalizePath;

impl<S> tower::Layer<S> for NormalizePath {
    type Service = NormalizePathService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        NormalizePathService { inner }
    }
}

#[derive(Clone)]
pub struct NormalizePathService<S> {
    inner: S,
}

impl<S> Service<Request> for NormalizePathService<S>
where
    S: Service<Request, Response = Response, Error = Infallible>,
{
    type Response = Response;
    type Error = Infallible;
    type Future = S::Future;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request) -> Self::Future {
        let original = request.uri().path().to_string();
        let normalized = normalize_path(&original);
        if normalized != original {
            let path_and_query = match request.uri().query() {
                Some(query) => format!("{normalized}?{query}"),
                None => normalized,
            };
            if let Ok(path_and_query) = path_and_query.parse() {
                let mut parts = request.uri().clone().into_parts();
                parts.path_and_query = Some(path_and_query);
                if let Ok(uri) = Uri::from_parts(parts) {
                    *request.uri_mut() = uri;
                }
            }
        }
        request.extensions_mut().insert(OriginalPath(original));
        self.inner.call(request)
    }
}

async fn record_activity(State(hub): State<Arc<Hub>>, request: Request, next: middleware::Next) -> Response {
    hub.touch();
    // `FREEHAND_WEB_LOG=1` traces one line per request to stderr, which the background daemon redirects into
    // web.log. Needed to tell "the page is polling" from "the page is reloading": the symptom looks the same from
    // outside, and guessing at it is how a working server gets "fixed".
    // Always on. "The window flashes" is nearly always a page calling something on a timer, and the only way to see
    // which call that is, is to look: the log has to be there before the person reproduces it, not after. One line
    // per request, and the background daemon puts it in web.log.
    let line = format!("{} {}", request.method(), log_target(request.uri()));
    let response = next.run(request).await;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    // Milliseconds included: a call repeating on a timer has a rhythm, and the rhythm is what identifies it.
    // Only when asked: upstream keeps stderr clean, and a benchmark that times the command out must see nothing.
    if std::env::var_os("FREEHAND_WEB_LOG").is_some() {
        eprintln!("[web] {stamp} {} -> {}", line, response.status().as_u16());
    }
    response
}

/// `GET /api/ping` (`server.Handler.own_host`): the desktop shell's heartbeat and build-replacement check.
async fn ping(_: AllowedGet, State(hub): State<Arc<Hub>>) -> Response {
    reply::json(StatusCode::OK, hub::ping_body(&hub))
}

/// `GET /api/ticket` (`server.Handler.get`, 0.1.4): a short-lived value for one GET scope.
async fn ticket(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Response {
    let query = query_first(&uri);
    let scope = query.get("scope").cloned().unwrap_or_default();
    let session_scope = scope
        .strip_prefix("/api/sessions/")
        .and_then(|rest| rest.strip_suffix('/'))
        .is_some_and(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        });
    if !(scope == "/api/workbench/bootstrap.js" || session_scope) {
        return reply::json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "That scope cannot receive a ticket.", "code": "error" }),
        );
    }
    // A `held` parameter from older pages is ignored: tickets are no longer extended (H5).
    reply::json(
        StatusCode::OK,
        json!({ "ticket": hub.issue_ticket(&scope), "expires_in": hub.config.ticket_ttl }),
    )
}

/// Every request the routes did not claim. This is also how static files are served: registering `/{name}` would
/// make `POST /anything` a 405, where the source answers 404 (`server.Hub.files`).
async fn fallback(State(hub): State<Arc<Hub>>, request: Request) -> Response {
    let method = request.method().clone();
    let uri = request.uri().clone();
    let headers = request.headers().clone();
    // Static files are looked up at the address that was asked for, before normalisation.
    let original = request
        .extensions()
        .get::<OriginalPath>()
        .map(|path| path.0.clone())
        .unwrap_or_else(|| uri.path().to_string());

    // `server.Handler.body` (0.1.4): the Host header is checked before anything else in the fallback.
    if !auth::host_is_own(&headers, &hub) {
        return reply::reply(
            StatusCode::FORBIDDEN,
            Bytes::from_static(auth::HOST_DENIED),
            reply::TEXT_PLAIN,
            &[],
            false,
        );
    }

    // `server.address` (0.1.4): static files are served before authorisation, behind the Host check. The page
    // at `/` gets the token from the address once; `web/auth.js` stores it and strips it from the URL.
    if method == Method::GET && auth::host_is_own(&headers, &hub) {
        // 0.2.1: `STATIC` plus `LANGUAGE_PACKS` — both come from the startup snapshot (`StaticFiles::lookup`).
        if let Some(entry) = hub.static_files.lookup(&original) {
            if original == "/" {
                if let Some(token) = query_first(&uri).get("token") {
                    if !auth::constant_time_eq(token.as_bytes(), hub.token.as_bytes()) {
                        return reply::reply(
                            StatusCode::FORBIDDEN,
                            Bytes::from_static(auth::BAD_LINK),
                            reply::TEXT_PLAIN,
                            &[],
                            false,
                        );
                    }
                }
            }
            let body = if original == "/" {
                let settings = hub.settings_path.clone();
                // One small file read; a panic inside it is the same fixed 500 as anywhere else.
                let theme = match blocking::run(move || {
                    Ok::<_, crate::control::RouteError>(page::theme_for(settings.as_deref()))
                })
                .await
                {
                    Ok(theme) => theme,
                    Err(error) => return error.into_response(),
                };
                page::themed(&entry.body, theme.as_deref())
            } else {
                entry.body.clone()
            };
            let desktop_page = original == "/" && query_first(&uri).get("desktop").is_some_and(|value| value == "1");
            // Only the page document needs a frame origin: the exact port of the separate HTML preview listener
            // (M3). Starting it here also means the iframe URL minted later uses the same port this CSP names.
            let preview_origin = if original == "/" {
                hub.html_previews.origin()
            } else {
                None
            };
            let csp = page::csp(desktop_page, preview_origin.as_deref());
            return reply::reply(
                StatusCode::OK,
                body,
                entry.ctype,
                &[("Content-Security-Policy", csp.to_string())],
                false,
            );
        }
    }

    // Authorisation. A changing request that fails is refused as JSON and closes the connection: its body is not
    // read, so the connection cannot carry another request.
    let changing = method == Method::POST;
    let authorized = if changing {
        auth::allowed(&headers, &hub, true)
    } else {
        auth::allowed_read(&headers, &uri, &hub)
    };
    if !authorized {
        return if changing {
            // `server.Handler._discard_refused_body` (0.2.0): closing with pending input can reset the socket on
            // Windows before the client receives the 403. The body is discarded first — a bounded amount, without
            // parsing it and without waiting for a slow sender — and only then is the refusal sent.
            discard_refused_body(request).await;
            reply::json_with_close(
                StatusCode::FORBIDDEN,
                json!({ "error": auth::POST_DENIED, "code": "forbidden" }),
                true,
            )
        } else {
            reply::reply(
                StatusCode::FORBIDDEN,
                Bytes::from_static(auth::GET_DENIED),
                reply::TEXT_PLAIN,
                &[],
                false,
            )
        };
    }
    not_found()
}

/// `server.Handler._discard_refused_body` (0.2.0): reply first, then discard a bounded amount of the refused
/// request's body — without parsing it and without waiting for a slow sender.
///
/// Closing a connection with pending input can reset the socket on Windows, so the client may see a connection error
/// instead of the 403 the server sent. `Content-Length` bounds the read (at most 64 KiB) and 250 ms bounds the
/// time; an invalid length, a timeout or a peer that has already gone are all fine — the connection will not be
/// reused anyway.
async fn discard_refused_body(request: Request) {
    const MAX_BYTES: usize = 64 * 1024;
    const MAX_WAIT: std::time::Duration = std::time::Duration::from_millis(250);
    let declared = request
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let left = declared.min(MAX_BYTES);
    if left == 0 {
        return;
    }
    let body = request.into_body();
    // `to_bytes` reads at most the declared, bounded amount; a body over the cap or a sender that goes away are both
    // the same non-event (`except (OSError, ValueError): pass`).
    let _ = tokio::time::timeout(MAX_WAIT, axum::body::to_bytes(body, left)).await;
}

/// `raise ApiError(404, "Not found.")` (`server.ApiError`). Deliberately not an SPA fallback: the desktop shell uses
/// a static-file 404 as the signal that the server is older than the files on disk.
fn not_found() -> Response {
    reply::json(StatusCode::NOT_FOUND, json!({ "error": "Not found.", "code": "error" }))
}

/// `parse_qs` with `keep_blank_values=False`, first value wins (`server.Hub.pictures`). Hand-written so a repeated key
/// does not silently become the last value and `?token=` stays "no token".
pub(crate) fn query_first(uri: &Uri) -> HashMap<String, String> {
    let mut query = HashMap::new();
    let Some(raw) = uri.query() else {
        return query;
    };
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = percent_decode(value);
        if value.is_empty() {
            continue;
        }
        query.entry(percent_decode(key)).or_insert(value);
    }
    query
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let pair = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match pair.and_then(|pair| u8::from_str_radix(pair, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The request line `web.log` records: the path, and the query with every credential-bearing value hidden.
///
/// Both `ticket` and `token` are bearer values in the query string (`/` is opened as `/?token=…`, image and page
/// URLs carry a ticket); writing either to `web.log` leaves a usable credential on disk, and the background daemon
/// keeps that file (with a `.1` rotation beside it). The path and the shape of the query are what the log is for.
/// Percent-decode a query key for comparison (`%74icket` -> `ticket`).
fn decoded_key(key: &str) -> String {
    let bytes = key.as_bytes();
    let mut out = String::with_capacity(key.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8 as char);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index] as char);
        index += 1;
    }
    out
}

fn log_target(uri: &axum::http::Uri) -> String {
    let mut target = uri.path().to_string();
    if let Some(query) = uri.query() {
        let redacted: Vec<String> = query
            .split('&')
            .map(|pair| {
                // Compare the percent-decoded, case-folded key (X D13): `%74icket=` and `TOKEN=` were written to
                // web.log verbatim. The original key spelling is kept; only the value is hidden.
                let (key, _) = pair.split_once('=').unwrap_or((pair, ""));
                let decoded = decoded_key(key).to_ascii_lowercase();
                if decoded == "ticket" || decoded == "token" {
                    return format!("{key}=…");
                }
                pair.to_string()
            })
            .collect();
        target.push('?');
        target.push_str(&redacted.join("&"));
    }
    target
}

#[cfg(test)]
mod log_tests {
    use super::log_target;

    #[test]
    fn a_ticket_is_not_written_to_the_log() {
        let uri: axum::http::Uri = "/api/sessions/s/images/a.png?ticket=SECRET&scope=x".parse().unwrap();
        let target = log_target(&uri);
        assert!(!target.contains("SECRET"), "{target}");
        assert!(target.contains("ticket=…"), "{target}");
        assert!(target.contains("scope=x"), "{target}");
    }

    #[test]
    fn the_page_token_is_not_written_to_the_log() {
        let uri: axum::http::Uri = "/?token=SECRETTOKEN".parse().unwrap();
        let target = log_target(&uri);
        assert!(!target.contains("SECRETTOKEN"), "{target}");
        assert!(target.contains("token=…"), "{target}");
    }
}
