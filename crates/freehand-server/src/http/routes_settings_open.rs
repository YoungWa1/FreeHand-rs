//! `POST /api/settings/open` (`server.open_settings_file`, 0.2.1): open `config.json` in the system's editor.
//!
//! The file is created with exclusive creation when missing, so a concurrent save is never overwritten, and an
//! existing malformed file is opened as it is so the person can repair it. `config.json` is a `.json` file, which
//! `linked_file_action(..., "open")` allows; a directory or a path that cannot be created is a 409.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use crate::control::RouteError;
use crate::http::auth::AllowedPost;
use crate::http::blocking;
use crate::http::reply;
use crate::http::routes_misc::{action_with, ActionExecutor, SystemExecutor};
use crate::hub::Hub;

/// `POST /api/settings/open`: `{"ok": true}` once the system accepted the open request.
pub(crate) async fn p_settings_open(_: AllowedPost, State(hub): State<Arc<Hub>>) -> Result<Response, RouteError> {
    let path = hub
        .settings_path
        .clone()
        .unwrap_or_else(freehand_session::paths::settings_path);
    // Creating the file and starting the editor are blocking file/process work.
    blocking::run(move || open_settings_file_with(&path, &SystemExecutor)).await?;
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `open_settings_file` with an injected executor (the real one is [`SystemExecutor`]).
pub fn open_settings_file_with<E: ActionExecutor>(path: &Path, executor: &E) -> Result<(), RouteError> {
    ensure_settings_file(path)?;
    // `linked_file_action(path.resolve(), "open")`.
    let resolved = crate::control::resolve_path(path);
    action_with(&resolved, "open", "", "code", executor)
}

/// Create `config.json` with exclusive creation when it does not exist; leave an existing file untouched.
pub fn ensure_settings_file(path: &Path) -> Result<(), RouteError> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            if let Err(_error) = file.write_all(b"{}\n") {
                return Err(RouteError::api(
                    StatusCode::CONFLICT,
                    "Could not create config.json. Check the settings folder permissions.",
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => {
            return Err(RouteError::api(
                StatusCode::CONFLICT,
                "Could not create config.json. Check the settings folder permissions.",
            ))
        }
    }
    if !path.is_file() {
        return Err(RouteError::api(
            StatusCode::CONFLICT,
            "The settings path is not a regular file.",
        ));
    }
    Ok(())
}
