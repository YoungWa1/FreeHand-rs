//! The session lifecycle routes: `GET /api/state`, `GET /api/sessions/{sid}` and its `context`/`events`,
//! `POST /api/sessions`, `/api/projects`, `/api/trust`, `/api/shutdown`, and the turn's
//! `POST /api/sessions/{sid}/message`.
//!
//! Every other session route lives in its own module (`shell` in `routes_terminal`, `rewind`/`undo` in
//! `routes_rewind`, `branch`/`delete`/`config` in `routes_actions`, …). Nothing here answers 501: a route that exists
//! upstream is mounted by the module that owns it, and an unknown path is the router's 404.
//!
//! Everything follows the source: the 404 for an unknown session id, the 400s of `hub.folder`, the 409 `needs_trust`
//! envelope with `project`, and the 409 `refused` for a settings file that cannot be read.

use std::fs;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::control::{self, RouteError};
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::hub::Hub;
use crate::sse;
use freehand_core::py::truthy_opt as truthy;

/// `Hub.overview` for `GET /api/state` (`server.Hub.overview`).
///
/// `?projects=<int>` is the sidebar's page size (`isdigit()` only, so `-1` is the default); `?all=<newline
/// separated paths>` and `?all_no_project=1` ask for every session of those projects rather than the first 60.
pub(crate) async fn g_state(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    let limit = query
        .get("projects")
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(control::MAX_LISTED);
    let mut every: Vec<Option<String>> = query
        .get("all")
        .map(|all| {
            all.split('\n')
                .filter(|part| !part.is_empty())
                .map(|part| Some(part.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if query.get("all_no_project").map(String::as_str) == Some("1") {
        every.push(None);
    }

    let no_project = query.get("no_project").map(String::as_str) == Some("1");
    // `hub.location(query)` upstream: on a GET the `cwd` is the query's, and only a POST carries a body.
    let mut data = Map::new();
    if let Some(cwd) = query.get("cwd") {
        data.insert("cwd".to_string(), Value::String(cwd.clone()));
    }
    let location = control::location(&hub, no_project, &data)?;
    // `overview` walks the sessions root and reads one `session.json` per row: disk work for a handler, so it takes
    // the same detour as every other blocking call.
    let state_hub = Arc::clone(&hub);
    let body = blocking::run(move || {
        Ok::<_, RouteError>(crate::http::routes_projects::overview(
            &state_hub,
            location.as_deref(),
            limit,
            &every,
        ))
    })
    .await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `GET /api/sessions/{sid}` (`server.Handler.body`): `{"state": …, "history": […], "previews", "older", "said", "seq"}`.
///
/// `?history=recent` returns the newest page (with previews and an older cursor); `?history=sent&before=…` returns
/// the composer's full messages for an older page. A `before` cursor is `turn:offset`; a malformed one is 400
/// `Invalid history cursor.`, one naming a rewound turn is 409 `history_changed`.
pub(crate) async fn g_session(
    _: AllowedGet,
    Path(sid): Path<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let query = crate::server::query_first(&uri);
    let mode = query.get("history").map(String::as_str);
    let before = if matches!(mode, Some("recent") | Some("sent")) {
        query.get("before").cloned().unwrap_or_default()
    } else {
        String::new()
    };
    let sent_only = mode == Some("sent");
    if (!before.is_empty() || sent_only) && !valid_history_cursor(&before) {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "Invalid history cursor."));
    }
    let recent = mode == Some("recent");
    let history_controller = Arc::clone(&controller);
    let before_query = before.clone();
    let page = blocking::run(move || {
        Ok::<_, RouteError>(if before_query.is_empty() {
            history_controller.opening_history(recent)
        } else {
            history_controller.history_page(&before_query, sent_only)
        })
    })
    .await?;
    let Some(page) = page else {
        return Err(RouteError::api_with(
            StatusCode::CONFLICT,
            "Conversation changed. Reopen it to see earlier messages.",
            "history_changed",
            json!({}),
        ));
    };
    if !before.is_empty() {
        return Ok(reply::json(StatusCode::OK, page));
    }
    let mut body = Map::new();
    body.insert("state".to_string(), controller.state());
    if let Value::Object(page) = page {
        for (key, value) in page {
            body.insert(key, value);
        }
    }
    body.insert(
        "asset_ticket".to_string(),
        json!(hub.issue_ticket(&format!("/api/sessions/{sid}/"))),
    );
    body.insert("asset_ticket_expires_in".to_string(), json!(hub.config.ticket_ttl));
    Ok(reply::json(StatusCode::OK, Value::Object(body)))
}

/// `re.fullmatch(r"[0-9]{1,12}:[0-9]{1,20}", cursor)`.
fn valid_history_cursor(cursor: &str) -> bool {
    let Some((left, right)) = cursor.split_once(':') else {
        return false;
    };
    !left.is_empty()
        && left.len() <= 12
        && left.bytes().all(|byte| byte.is_ascii_digit())
        && !right.is_empty()
        && right.len() <= 20
        && right.bytes().all(|byte| byte.is_ascii_digit())
}

/// `GET /api/sessions/{sid}/context` (`server.Handler.get`, `control.Controller.context`).
pub(crate) async fn g_context(
    _: AllowedGet,
    Path(sid): Path<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    // The live Agent when this process has it, otherwise the files (F92).
    let body = blocking::run(move || Ok::<_, RouteError>(controller.context())).await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `GET /api/sessions/{sid}/events` (`server.Handler.events`): the first slice's SSE, reused.
///
/// `Last-Event-ID` (browser reconnect) wins over `?after=`; a non-numeric value means "no cursor". When `after` is
/// present but the replay gap is too old, a fresh recent-history snapshot is substituted into `hello` (subscribing
/// first, then skipping events at or below the snapshot's seq) instead of dropping the reply that was in flight.
pub(crate) async fn g_events(
    _: AllowedGet,
    Path(sid): Path<String>,
    State(hub): State<Arc<Hub>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let after = after_from(&headers, &uri);
    controller.refresh_state();
    // 0.2.2.4: use the state snapshot taken under the same lock as the subscription's seq, so hello.state and
    // hello.seq describe the same instant (reading `controller.state()` separately could race ahead or behind).
    let (subscription, state) = controller.subscribe_hello(after);
    let snapshot = if after.is_some() && !subscription.resumed() {
        let snapshot_controller = Arc::clone(&controller);
        let found = blocking::run(move || Ok::<_, RouteError>(snapshot_controller.opening_history(true))).await?;
        match found {
            Some(snapshot) => Some(snapshot),
            None => {
                return Err(RouteError::api_with(
                    StatusCode::CONFLICT,
                    "Conversation changed. Reopen it to see new messages.",
                    "history_changed",
                    json!({}),
                ))
            }
        }
    } else {
        None
    };
    Ok(sse::response_with(
        subscription,
        state,
        snapshot,
        hub.config.ping,
        hub.shutdown_receiver(),
    ))
}

/// `POST /api/sessions` (`server.Handler.get`, `621-644`): `{"id": sid}`.
pub(crate) async fn p_sessions(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let no_project = data
        .get("no_project")
        .map(|value| value == &json!(true) || value == &json!("1"))
        .unwrap_or(false);
    let location = control::location(&hub, no_project, &data)?;
    // `Hub::create` makes the session folder, writes `session.json`/`config.json`/`prompt.md` and may run
    // `git worktree add`: directories, files and a child process, all of it off the async runtime like every other
    // blocking call. The refusals are unchanged; only the thread that produces them moves.
    let worktree = data.get("worktree").cloned();
    let picker = data.get("picker").cloned();
    let create_hub = Arc::clone(&hub);
    match blocking::run(move || create_hub.create_with_picker(location, worktree.as_ref(), picker.as_ref())).await {
        Ok(controller) => {
            let id = controller
                .dir()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(reply::json(StatusCode::OK, json!({ "id": id })))
        }
        Err(error) => Err(error),
    }
}

/// `POST /api/projects` (`server.Hub.projects`, `372-382`): put a folder on the sidebar, or take it off.
pub(crate) async fn p_projects(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let listed = !truthy(data.get("remove"));
    // `list_project` reads `config.json` and rewrites it when the folder is added or hidden: file IO, so the same
    // rule as every other blocking call. `data` stays owned by the handler; only the path is cloned in.
    let raw = data.get("path").cloned();
    let project_hub = Arc::clone(&hub);
    let path = blocking::run(move || list_project(&project_hub, raw.as_ref(), listed)).await?;
    Ok(reply::json(StatusCode::OK, json!({ "path": path })))
}

/// `Hub.list_project` (`server.Hub.list_project`).
fn list_project(hub: &Hub, raw: Option<&Value>, listed: bool) -> Result<String, RouteError> {
    let path = if listed {
        control::folder(hub, text_of(raw).as_deref()).map(|path| path.to_string_lossy().into_owned())?
    } else {
        text_of(raw).unwrap_or_default()
    };
    if path.is_empty() {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "Which folder?"));
    }
    let Some(settings_path) = hub.settings_path.as_deref() else {
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            "There is no settings file to remember this project in.",
        ));
    };
    control::edit_settings(settings_path, |settings| {
        // 0.2.1 keeps the other keys of `web_projects` (the saved `names`) while rewriting `added`/`hidden`.
        let entry = settings
            .entry("web_projects".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let saved = entry.as_object_mut().expect("object");
        for key in ["added", "hidden"] {
            let kept: Vec<Value> = saved
                .get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| item.as_str() != Some(path.as_str()))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            saved.insert(key.to_string(), Value::Array(kept));
        }
        let key = if listed { "added" } else { "hidden" };
        if let Some(Value::Array(items)) = saved.get_mut(key) {
            items.push(Value::String(path.clone()));
        }
    })?;
    Ok(path)
}

/// `POST /api/projects/rename` (`server.Handler.post`, `server.Hub.rename_project`, 0.2.1): `{"path", "name"}`
/// in, `{"ok": true}` out. Only the sidebar settings change; the folder stays the project's identity.
pub(crate) async fn p_projects_rename(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let rename_hub = Arc::clone(&hub);
    blocking::run(move || rename_hub.rename_project(data.get("path"), data.get("name"))).await?;
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `POST /api/trust` (`server.Hub.list_project`): `{"ok": true}`.
pub(crate) async fn p_trust(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let folder = control::folder(&hub, text_of(data.get("cwd")).as_deref())?;
    let trusted = truthy(data.get("trusted"));
    if let Some(settings_path) = hub.settings_path.clone() {
        // `set_trust` rewrites `config.json`: a blocking write in an async handler, moved like the read side.
        let trusted_folder = folder.clone();
        blocking::run(move || control::set_trust(&settings_path, &trusted_folder, trusted)).await?;
    }
    // `server.Handler.post` (0.2.0): `if data.get("trusted"): snapshots.warm_async(folder)` — a folder the person
    // just trusted is prepared for its first checkpoint now, so the first turn does not wait for it.
    if trusted {
        warm_snapshot(&hub, &folder);
    }
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `POST /api/warm-snapshot` (`server.Handler.post`, 0.2.0): prepare a project's shared snapshot store without
/// creating a session or an undo point. `snapshots.warm_async(hub.folder(data["cwd"]))`; a missing or empty `cwd`
/// answers `{"ok": true}` without touching anything, exactly as the source's `if data.get("cwd")`.
pub(crate) async fn p_warm_snapshot(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    if let Some(cwd) = text_of(data.get("cwd")).filter(|text| !text.is_empty()) {
        let folder = control::folder(&hub, Some(cwd.as_str()))?;
        warm_snapshot(&hub, &folder);
    }
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `snapshots.warm_async(folder)`: the store is prepared on a thread of its own, so opening a project never waits.
///
/// The workbench's own `warm_async` always uses `~/.freehand`; this one takes the hub's injected home so a test
/// never writes to the machine's store (the reason [`control::Controller`] takes its home the same way).
fn warm_snapshot(hub: &Hub, folder: &std::path::Path) {
    let home = hub.freehand_home();
    let user_home = control::home_dir();
    let workdir = folder.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("freehand-snapshot-warm".to_string())
        .spawn(move || {
            let _ = freehand_workbench::snapshots::warm(&home, &user_home, &workdir);
        });
}

/// `POST /api/shutdown` (`server.Handler.get`): 404 when this server was not started as a daemon, 409 when a turn is
/// running, `{"ok": true}` otherwise. The caller's process exits afterwards; the hook decides how.
pub(crate) async fn p_shutdown(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let Some(hook) = hub.shutdown_hook() else {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "Not found."));
    };
    // 0.2.1: `only_if_idle` also refuses while an integrated terminal is running.
    let only_if_idle = truthy(data.get("only_if_idle"));
    if hub.busy() || (only_if_idle && hub.terminals_running()) {
        return Err(RouteError::api(StatusCode::CONFLICT, "Something is running here."));
    }
    hook();
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `POST /api/sessions/{sid}/message` (P13, `server.Handler.events`, `control.Controller.shell.started`): `{"result": "started"}`
/// or `{"result": "queued"}`.
///
/// The body is `{text, images: [{name, data}], pictures: [name], mode}`. The order of the refusals is the source's:
/// a picture that cannot be read (**400**), one above 4 MB (**413**), a kept picture that is gone (**404**), then the
/// mode check (**400**). `Controller::send` then answers "started" or "queued", or a **409** `refused` when there is
/// nothing to sign a request with.
///
/// **Difference from upstream**: `hub.expand` (a `/review this` slash-command expansion) is not carried — the
/// command module is not ported — so a message is always sent as written. Anything that is not a leading `/` is
/// unaffected.
pub(crate) async fn p_message(
    _: AllowedPost,
    Path(sid): Path<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    // `server.Hub.pictures`: the posted pictures, then the ones already kept with the session.
    let mut images: Vec<(String, Vec<u8>)> = Vec::new();
    let posted = match data.get("images") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    for image in posted.iter().take(IMAGES_MAX) {
        let raw = image.get("data").and_then(Value::as_str).unwrap_or("");
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(raw) else {
            return Err(RouteError::api(StatusCode::BAD_REQUEST, "An image could not be read."));
        };
        let name = image
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or("An image");
        if bytes.len() > hub.config.image_max {
            return Err(RouteError::api(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("{name} is larger than 4 MB."),
            ));
        }
        images.push((name.to_string(), bytes));
    }
    // `server.Hub.pictures`: the posted pictures, then the ones already kept with the session. Reading a kept
    // picture is a file read (up to `image_max` each), so it happens off the runtime; `pictures` is only a list of
    // file names, which `kept_pictures` validates before opening anything.
    let names = data.get("pictures").cloned();
    let images_dir = controller.dir().to_path_buf();
    let image_max = hub.config.image_max;
    images.extend(blocking::run(move || kept_pictures(&images_dir, names.as_ref(), image_max)).await?);
    let mode = data.get("mode").and_then(Value::as_str).unwrap_or("steer");
    if mode != "steer" && mode != "queue" {
        // `server.Handler.events`: checked here, before `send`, exactly as the source does.
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            "Message mode must be steer or queue.",
        ));
    }
    let text = text_of(data.get("text")).unwrap_or_default();
    match controller.send(&text, images, mode) {
        Ok(result) => Ok(reply::json(StatusCode::OK, json!({ "result": result }))),
        Err(error) => Err(error),
    }
}

/// `Hub.pictures` (`server.Hub.pictures`): images kept with the session, by name, to send again.
fn kept_pictures(
    dir: &std::path::Path,
    names: Option<&Value>,
    image_max: usize,
) -> Result<Vec<(String, Vec<u8>)>, RouteError> {
    let Some(Value::Array(names)) = names else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for name in names.iter().take(IMAGES_MAX) {
        let Some(name) = name.as_str() else {
            return Err(no_picture());
        };
        // `PICTURE` (`server.PICTURE`): a plain file name, never a path.
        let safe = !name.is_empty()
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_');
        let path = dir.join("images").join(name);
        if !safe || !path.is_file() {
            return Err(no_picture());
        }
        // The size limit applies to kept pictures too (X D16).
        let length = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        if length > image_max as u64 {
            return Err(RouteError::api(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("{name} is larger than 4 MB."),
            ));
        }
        let bytes = fs::read(&path).map_err(|_| no_picture())?;
        found.push((name.to_string(), bytes));
    }
    Ok(found)
}

fn no_picture() -> RouteError {
    RouteError::api(StatusCode::NOT_FOUND, "An image of that message is no longer there.")
}

/// `POST /api/sessions/{sid}/interrupt` (P21, `server.Handler.events`, `control.Controller.interrupt`): `{"ok": true}`.
///
/// `Controller::interrupt` emits `stopping` once and cancels the turn's token; an idle session answers nothing, which
/// is the source's behaviour too. This replaced `routes_extras::p_interrupt`, which had no turn to stop.
pub(crate) async fn p_interrupt(
    _: AllowedPost,
    Path(sid): Path<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    controller.interrupt();
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `IMAGES_MAX` (`control.IMAGES_MAX`): a message carries at most eight pictures.
const IMAGES_MAX: usize = 8;

/// `Last-Event-ID` first, then `?after=` (`server.Hub.pictures`). `isdigit()` is ASCII digits only: `-1`, `1.5` and an
/// empty value are "no cursor".
fn after_from(headers: &HeaderMap, uri: &Uri) -> Option<u64> {
    let raw = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| crate::server::query_first(uri).get("after").cloned())?;
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// `data.get(key)` as the string `str(raw)` would produce: a number becomes its digits, `null` and a missing key are
/// `None` (so `folder` falls back to the launch directory).
fn text_of(value: Option<&Value>) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
    }
}

/// `POST /api/sessions/{sid}/resume` (`server.Handler.post`, 0.2.1): `{"turn": n}` in, `{"result": "started"}` out.
///
/// A "Try again" for a failed model call: the failed request is retried without adding a user message.
pub(crate) async fn p_resume(
    _: AllowedPost,
    Path(sid): Path<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    // `type(turn) is not int`: a real JSON integer only; a bool, float or string is the 400. A negative integer
    // is still an integer upstream and reaches `can_resume`, which refuses it as no longer current.
    let turn = match data.get("turn") {
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => number.as_u64().unwrap_or(u64::MAX),
        _ => {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Choose a failed request to retry.",
            ))
        }
    };
    match controller.resume(turn) {
        Ok(result) => Ok(reply::json(StatusCode::OK, json!({ "result": result }))),
        Err(error) => Err(error),
    }
}
