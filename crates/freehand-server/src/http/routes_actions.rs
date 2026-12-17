//! The session actions that used to answer 501: `delete` (P20), `branch` (P19), `config` (P24) and `suggestion`
//! (P23).
//!
//! Ported from `server.Hub.folder`, `control.Controller.configure` (`branch`), `control.Controller.configure` (`configure`) and
//! `control.Controller.configure` with `suggestions.py` (`suggestion`), with the folder work in
//! [`crate::hub::Hub::remove`] and [`crate::control::Controller::branch`].
//!
//! Three details are the source's and easy to get wrong:
//!
//! * **`delete` emits `deleted`** (`server.Hub`) before the folder moves, so a page open on the session elsewhere
//!   moves on; `branch` and `config` emit nothing (the reply carries the new id / the state).
//! * **`branch`'s `n` is `int(data.get("n", -1))`**: a missing `n` is `-1` and therefore out of range, a string that
//!   is not an integer is the generic 500 (Python's `int()` raises), and a float is truncated.
//! * **`config`'s key is `str(data.get("key"))`**: a missing key is the text `None`, which then fails the key check
//!   with `None cannot be set here.` rather than a 400 about the body.
//! * **`suggestion`'s cancel is `is True`**: only the JSON boolean cancels; `1` and `"true"` do not. The answer is
//!   always 200 with `{"turn", "status", "text"}`, the status being `stale`, `cancelled`, `disabled` or the
//!   `Suggestions` store's own (`pending`, `ready`, `empty`, `failed`) — a model failure is not an HTTP error.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use serde_json::{json, Value};

use crate::control::RouteError;
use crate::http::auth::AllowedPost;
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::hub::Hub;

/// Attach the suggestion route to `router` (`Router<Arc<Hub>>`). `server.rs` owns the main table; this exists so the
/// route can be tested (and wired) as one unit, the same way `routes_misc::register` does it.
pub fn register_suggestion(router: Router<Arc<Hub>>) -> Router<Arc<Hub>> {
    router.route("/api/sessions/:sid/suggestion", post(p_suggestion)).route(
        "/api/sessions/:sid/put-back",
        post(crate::http::routes_rewind::p_put_back),
    )
}

/// `POST /api/sessions/{sid}/suggestion` (P23, `server.Handler.post`, `control.Controller.turn`): `{"turn", "cancel"}` in,
/// `{"turn", "status", "text"}` out.
///
/// 404 for an unknown session; 403 without the cookie. Every other outcome is a 200 whose `status` says what
/// happened, because the suggestion is optional and the page's composer just shows nothing.
pub(crate) async fn p_suggestion(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    // `server.Handler.body` resolves the session before the body is looked at, so an unknown one is a 404 first.
    let controller = hub.controller_async(&sid).await?;
    // `str(data.get("turn") or "")`: a missing, null or otherwise falsy turn is the empty string, which no turn
    // matches and therefore answers `stale`.
    let turn = turn_of(&data);
    // `data.get("cancel") is True`: Python's `is` compares the singleton, not truthiness.
    let cancel = data.get("cancel") == Some(&Value::Bool(true));
    // `suggest` reads and writes the session's suggestion state on disk (X D8).
    let suggestion = blocking::run(move || Ok::<_, RouteError>(controller.suggest(&turn, cancel))).await?;
    Ok(reply::json(StatusCode::OK, suggestion))
}

/// `str(value or "")` for the turn: an empty string, `0`, `false`, `null`, `[]` and `{}` all become `""`.
fn turn_of(data: &serde_json::Map<String, Value>) -> String {
    match data.get("turn") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Bool(false)) => String::new(),
        Some(Value::Number(number)) if number.as_f64() == Some(0.0) => String::new(),
        Some(Value::String(text)) if text.is_empty() => String::new(),
        Some(Value::Array(items)) if items.is_empty() => String::new(),
        Some(Value::Object(map)) if map.is_empty() => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "True".to_string(),
        Some(other) => other.to_string(),
    }
}

/// `POST /api/sessions/{sid}/delete` (P20, `server.Handler.do_POST`): `{}` in, `{"ok": true}` out.
///
/// 404 for an unknown session, 409 `refused` while a turn runs here, 409 plain `error` while another process holds
/// the session's lock; the folder is **moved to `trash/`**, never deleted (`store::trash_under`).
pub(crate) async fn p_delete(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    // Locking, trashing and git identity checks are blocking file work (X D8).
    let hub = Arc::clone(&hub);
    blocking::run(move || hub.remove(&sid)).await?;
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `POST /api/sessions/{sid}/branch` (P19, `server.Hub.folder`, `control.Controller.branch`): `{"n": int}` in,
/// `{"id": sid}` out, where `sid` is the **new** session's folder name.
///
/// 404 for an unknown session; 409 `refused` for a running turn ("This waits until the model is done.") and for an
/// `n` outside the person's messages ("There is no such reply to branch from."); an `n` that is not an integer is
/// the source's generic 500.
pub(crate) async fn p_branch(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    // `server.py` reaches `c` through `parts[2]` first, so an unknown session answers 404 before `n` is read.
    let controller = hub.controller_async(&sid).await?;
    let n = match data.get("n") {
        None | Some(Value::Null) => -1i64,
        Some(Value::Number(number)) => number
            .as_i64()
            .unwrap_or_else(|| number.as_f64().unwrap_or(-1.0) as i64),
        Some(Value::String(text)) => match text.trim().parse::<i64>() {
            Ok(n) => n,
            // `int("…")` is not a planned failure upstream: it is the generic 500, and this keeps that shape.
            Err(_) => {
                return Err(reply::unexpected_error(format!(
                    "ValueError: invalid literal for int() with base 10: '{text}'"
                )))
            }
        },
        Some(_) => -1i64,
    };
    let root = hub.sessions_root();
    let fresh = blocking::run(move || controller.branch(&root, n)).await?;
    let id = fresh
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(reply::json(StatusCode::OK, json!({ "id": id })))
}

/// `POST /api/sessions/{sid}/config` (P24, `server.Handler.post`, `control.Controller.state`): `{"key", "value"}` in,
/// `{"state": …}` out.
///
/// The key set and every refusal are `configure`'s: `reasoning_effort` must be one of [`crate::control::EFFORTS`],
/// `progress_updates`/`next_question` a bool, `compaction` the runtime's schema, and `model` a non-empty string;
/// anything else is 409 `refused` with the source's sentence. A running turn parks the value in `pending` instead.
pub(crate) async fn p_config(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let key = python_str(data.get("key"));
    let value = data.get("value").cloned().unwrap_or(Value::Null);
    let settings_path = hub.settings_path.clone();
    // `configure` may write config.json; `state` reads the session and settings from disk (X D8).
    let state = blocking::run(move || {
        controller.configure(&key, value, settings_path.as_deref())?;
        Ok::<_, RouteError>(controller.state())
    })
    .await?;
    Ok(reply::json(StatusCode::OK, json!({ "state": state })))
}

/// Python's `str(value)` for the key: a missing key is `None`, booleans are capitalised, and a container is its JSON
/// spelling — enough that a wrong shape fails the key check with the same text as the source.
fn python_str(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "None".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "True".to_string(),
        Some(Value::Bool(false)) => "False".to_string(),
        Some(other) => other.to_string(),
    }
}
