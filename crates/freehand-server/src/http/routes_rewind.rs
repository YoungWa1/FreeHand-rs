//! The three actions that edit the past: `undo` (P16), `revert-files` (P15) and `rewind` (P17).
//!
//! Ported from `server.Hub.files` and `control.Controller`. This file owns what `server.py` owns — the order of
//! the checks, the exact status and the exact envelope — and [`crate::control::Controller`] owns the checkpoint and
//! transcript work, so the ownership rules of `A-M8-03` stay in one place.
//!
//! Three shapes come straight from the source and are easy to get subtly wrong:
//!
//! * **`undo` refuses a busy folder first.** `server.Hub.folder` calls `idle_folder` *before* `c.undo()`, so another
//!   conversation working in the same folder is a 409 `refused` — not a `folder_busy` 409, which is `rewind`'s.
//! * **`rewind` checks the folder before the message number.** `server.Hub.folder` checks `folder_busy` and only
//!   then parses `n`; a bad `n` therefore answers after the folder does.
//! * **`pictures` only come back when the conversation did.** `server.Hub.folder`: their images stay in the
//!   session's folder, so `what:"code"` does not hand the input a list of names it should not attach.
//!
//! None of the three emits an SSE event upstream: the page redraws from `state`/`history` in the reply
//! (`web/app.js:4512-4532`, `:4696-4704`). That is why the replies here carry them and the event log stays untouched.

use super::routes_extras::open_store;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Value};

use freehand_workbench::export::{timeline, TimelineEntry};
use freehand_workbench::workbench::gitops;
use freehand_workbench::ExtrasError;

use crate::control::{self, control_error, RouteError};
use crate::http::auth::AllowedPost;
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::http::routes_workbench::HubHost;
use crate::hub::Hub;

/// `POST /api/sessions/{sid}/undo` (P16, `server.Handler.events`, `control.Controller.undo`).
///
/// `{}` in, `{label, files, state}` out. The refusals are **409 `refused`** throughout: a busy folder, a busy
/// session, undo being off in this folder, nothing to undo, and a checkpoint that cannot prove authorship (no `end`
/// boundary, or files changed after its turn).
pub(crate) async fn p_undo(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let session = controller.dir().to_path_buf();
    let workdir = control::session_workdir(&session, controller.cwd());
    // `server.Hub.folder`: `idle_folder` idles every conversation in the folder and `c.idle()` raises for a running
    // turn, so this session is refused too — with the sentence `idle()` uses, not the folder one.
    let _idle = controller.idle_guard()?;
    // Another conversation in this folder refuses before anything is restored.
    if let Some(message) = folder_in_use(&hub, &workdir, &sid) {
        return Err(control_error(message));
    }
    idle_folder(&hub, &workdir).await?;
    let home = hub.freehand_home();
    let store_dir = workdir.clone();
    let store_session = session.clone();
    let store = blocking::run(move || open_store(&home, &store_dir, &store_session).map_err(refusal)).await?;
    let undo_controller = Arc::clone(&controller);
    let done = blocking::run(move || undo_controller.undo(&store)).await?;
    Ok(reply::json(
        StatusCode::OK,
        merge(done, json!({ "state": controller.state() })),
    ))
}

/// `POST /api/sessions/{sid}/put-back` (0.1.4, `server.Hub.files`): restore the files a forced rewind replaced —
/// or, with `recovery`, the files one single-file `revert-files` replaced (`control.Controller.put_back`, 0.2.0).
pub(crate) async fn p_put_back(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let session = controller.dir().to_path_buf();
    let workdir = control::session_workdir(&session, controller.cwd());
    let _idle = controller.idle_guard()?;
    if let Some(message) = folder_in_use(&hub, &workdir, &sid) {
        return Err(control_error(message));
    }
    idle_folder(&hub, &workdir).await?;
    // `str(data["recovery"]) if "recovery" in data else None`: the key's *presence* is what asks for a file
    // recovery, so a `recovery: null` is the text `None` and is refused as an unknown recovery rather than falling
    // back to the forced rewind's own slot.
    let recovery: Option<String> = data.get("recovery").map(|value| match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    });
    let home = hub.freehand_home();
    let store_dir = workdir.clone();
    let store_session = session.clone();
    let store = blocking::run(move || open_store(&home, &store_dir, &store_session).map_err(refusal)).await?;
    let put_controller = Arc::clone(&controller);
    let done = blocking::run(move || put_controller.put_back(&store, recovery.as_deref())).await?;
    Ok(reply::json(
        StatusCode::OK,
        merge(done, json!({ "state": controller.state() })),
    ))
}

/// `POST /api/sessions/{sid}/revert-files` (P15, `server.Hub.files`, `control.Controller.changes`).
///
/// `{"paths": [str, …], "commit": str, "to": str}` in, `{label, files, recovery}` out — no `state`, exactly as the
/// source. `paths` that is not a non-empty array of strings is a **400** with `Choose the files to put back.`; a
/// `to` that is not a 40–64 digit lowercase hex commit is a 400 `That is not a checkpoint.`; the rest of the
/// refusals are 409.
pub(crate) async fn p_revert_files(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    // `server.Handler.events`: the session is looked up first (a 404 for an unknown one), then `paths` is checked.
    let controller = hub.controller_async(&sid).await?;
    let paths: Vec<String> = match data.get("paths") {
        Some(Value::Array(items)) if !items.is_empty() && items.iter().all(Value::is_string) => {
            items.iter().filter_map(Value::as_str).map(str::to_string).collect()
        }
        _ => {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Choose the files to put back.",
            ))
        }
    };
    let session = controller.dir().to_path_buf();
    let workdir = control::session_workdir(&session, controller.cwd());
    // 0.2.0: another conversation in this folder refuses before anything is restored, the same check `undo` makes.
    idle_folder(&hub, &workdir).await?;
    // `to`: the snapshot the person reviewed. `re.fullmatch(r"[0-9a-f]{40,64}", to)` — anything else is not a
    // checkpoint, and a caller that sends one gets a 400 before the store is even opened.
    let to: Option<String> = match data.get("to") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if is_checkpoint_name(text) => Some(text.clone()),
        Some(_) => return Err(RouteError::api(StatusCode::BAD_REQUEST, "That is not a checkpoint.")),
    };
    // `data.get("commit")`: the checkpoint the review was made from. Upstream compares it with the newest one as it
    // is, so a value that is not a string is a mismatch and not a silent "no commit".
    let commit: Option<String> = match data.get("commit") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(control_error(
                "The checkpoint changed. Review the latest changes and try again.",
            ))
        }
    };
    let home = hub.freehand_home();
    let store_dir = workdir.clone();
    let store_session = session.clone();
    let store = blocking::run(move || open_store(&home, &store_dir, &store_session).map_err(refusal)).await?;
    let done = blocking::run(move || controller.revert_files(&store, &paths, commit.as_deref(), to.as_deref())).await?;
    Ok(reply::json(StatusCode::OK, done))
}

/// `re.fullmatch(r"[0-9a-f]{40,64}", text)`: a git object name (SHA-1 or SHA-256), as `revert-files`'s `to` must be.
fn is_checkpoint_name(text: &str) -> bool {
    (40..=64).contains(&text.len()) && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// `POST /api/sessions/{sid}/rewind` (P17, `server.Handler.events`, `control.Controller.rewind`).
///
/// `{"n": int, "what": "conversation"|"code"|"both"}` in, `{text, files, conversation, pictures, state, history}` out.
/// `what` containing `code` while another conversation works in the folder is a **409** `code:"folder_busy"` with the
/// source's sentence; everything else is a 409 `refused`.
pub(crate) async fn p_rewind(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    // `server.Hub.folder`: `c.idle()` before the folder check.
    let _idle = controller.idle_guard()?;
    let session = controller.dir().to_path_buf();
    let workdir = control::session_workdir(&session, controller.cwd());
    let what = data.get("what").and_then(Value::as_str).unwrap_or("").to_string();
    if matches!(what.as_str(), "code" | "both") {
        // `server.Hub.folder`: the folder is checked before `n` is even read.
        let busy = folder_in_use(&hub, &workdir, &sid).is_some() || idle_folder(&hub, &workdir).await.is_err();
        if busy {
            return Err(RouteError::Api {
                status: StatusCode::CONFLICT,
                payload: json!({
                    "error": "Another conversation is working in this folder. Uncheck ‘Revert file changes’ to \
                              undo the conversation only, or stop that conversation first.",
                    "code": "folder_busy",
                }),
            });
        }
    }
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
    let home = hub.freehand_home();
    let store_dir = workdir.clone();
    let store_session = session.clone();
    // A store that cannot be opened still answers: the conversation half is what the person asked for, and
    // `snaps.disabled` is the source's own "only the conversation can go back" case.
    let store = blocking::run(move || Ok::<_, RouteError>(open_store(&home, &store_dir, &store_session).ok())).await?;
    // `server.Hub.sign_in.opened`: the message's images are read from the history **before** the rewind runs — a `rewind`
    // event truncates the timeline, so asking afterwards would lose the very message being gone back to.
    let asked_pictures = if matches!(what.as_str(), "conversation" | "both") && n >= 0 {
        // `pictures_for` reads the session's `images/` folder and its timeline: file IO, so it goes to the blocking
        // pool like the store above.
        let read_session = session.clone();
        blocking::run(move || Ok::<_, RouteError>(pictures_for(&read_session, n as usize))).await?
    } else {
        Vec::new()
    };
    let force = data.get("force") == Some(&Value::Bool(true));
    let rewind_controller = Arc::clone(&controller);
    let done = blocking::run(move || rewind_controller.rewind(store.as_ref(), n, &what, force)).await?;
    let conversation = done.get("conversation").and_then(Value::as_bool).unwrap_or(false);
    let pictures = if conversation { json!(asked_pictures) } else { json!([]) };
    let state = controller.state();
    let history = {
        // `control.history` reads the session's transcript files off the disk.
        let read_session = session.clone();
        blocking::run(move || Ok::<_, RouteError>(control::history(&read_session))).await?
    };
    let mut reply_body = done;
    if let Value::Object(map) = &mut reply_body {
        map.insert("pictures".into(), pictures);
        map.insert("state".into(), state);
        map.insert("history".into(), history);
    }
    Ok(reply::json(StatusCode::OK, reply_body))
}

// ---------------------------------------------------------------------------------------------------------------------
// Helpers shared by the three routes.

/// `idle_folder`'s in-process half (`workbench.Workbench.idle_folder`): `c.idle()` raises when that conversation is running a
/// turn, so a file restore has to refuse rather than quietly clear the flag. The on-disk lock is
/// [`idle_folder`]'s own; on Windows it cannot be taken (`locked_session` is always `false`), which is why this
/// check is what makes the folder rule observable here.
fn folder_in_use(hub: &Hub, workdir: &Path, sid: &str) -> Option<String> {
    let wanted = control::resolve_path(workdir);
    for (other, controller) in hub.controller_snapshot() {
        if other == sid || !controller.busy() {
            continue;
        }
        let theirs = control::session_workdir(controller.dir(), controller.cwd());
        if control::resolve_path(&theirs) == wanted {
            // `ControlError("This waits until the model is done.")` from `c.idle()` (`control.ControlError`).
            return Some("This waits until the model is done.".to_string());
        }
    }
    None
}

/// `hub.workbench.idle_folder(...)` (`workbench.Workbench.idle_folder`): no other conversation may be working in a folder whose
/// files are about to be put back. The error is the source's 409 `refused` wording.
async fn idle_folder(hub: &Arc<Hub>, workdir: &Path) -> Result<(), RouteError> {
    let idle_hub = Arc::clone(hub);
    let idle_dir = workdir.to_path_buf();
    blocking::run(move || {
        let host = HubHost { hub: &idle_hub };
        gitops::idle_folder(&host, &idle_dir, false).map_err(|error| control_error(error.message))
    })
    .await
}

/// The images of the person's message number `n`, in the order they were sent (`server.Hub.folder`,
/// `control.history`). They stay in the session's folder; this only names them for the input.
fn pictures_for(dir: &Path, n: usize) -> Vec<String> {
    let mut stored = freehand_workbench::export::stored_images(dir).into_iter();
    let mut asked = 0usize;
    for entry in timeline(dir) {
        if let TimelineEntry::User {
            queued, images: count, ..
        } = entry
        {
            let mut these: Vec<String> = Vec::new();
            for _ in 0..count {
                let Some(path) = stored.next() else { break };
                these.push(
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
            if !queued {
                if asked == n {
                    return these;
                }
                asked += 1;
            }
        }
    }
    Vec::new()
}

/// `{**done, "state": …}` without rebuilding the map.
fn merge(done: Value, extra: Value) -> Value {
    match (done, extra) {
        (Value::Object(mut done), Value::Object(extra)) => {
            for (key, value) in extra {
                done.insert(key, value);
            }
            Value::Object(done)
        }
        (done, _) => done,
    }
}

/// A module failure: a refused checkpoint or a git error is what the page shows as "could not be read" (409).
fn refusal(error: ExtrasError) -> RouteError {
    control_error(error.to_string())
}
