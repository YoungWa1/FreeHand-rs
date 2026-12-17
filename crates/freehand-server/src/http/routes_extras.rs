//! The routes that sit on the other M6 modules: PDF (G4), MCP tools (G14), the snapshot views (G22 `changes`,
//! G23 `rewind-preview`), export (G25), and the session operations that are only a file write (P18 `flag`,
//! P21 `interrupt`, P22 `unqueue`, P25 `title`).
//!
//! Each handler is a thin adapter: the work is `freehand-workbench`'s (`snapshots`, `export`, `mcp`), which is
//! tested there. What this file owns is the part the backend owns in `server.py`: the order of the checks, the
//! exact status and the exact envelope.
//!
//! The two snapshot views open the session's store through [`open_store`]. `snapshots::begin_under` is the crate's
//! only constructor and it records a checkpoint, so the read-only caller puts `snapshots.json` back afterwards:
//! opening a store to *look* at checkpoints must not add one. The private git directory does get one extra commit
//! from that constructor; it is invisible in every answer and is recorded as a difference in the report.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Map, Value};

use freehand_workbench::export::py_truthy;
use freehand_workbench::snapshots::{self, Checkpoint};
use freehand_workbench::workbench::gitops;
use freehand_workbench::{export, mcp, ExtrasError};

use crate::control::{self, RouteError};
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::http::routes_files::{self, linked_file};
use crate::http::routes_workbench::HubHost;
use crate::hub::Hub;

/// `GET /api/sessions/{sid}/pdf?path=` (G4, `server.Handler.log_message`): the PDF bytes, `inline` with a sandbox CSP.
pub(crate) async fn g_pdf(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = crate::server::query_first(&uri)
        .get("path")
        .cloned()
        .unwrap_or_default();
    let file = linked_file(&controller, &raw)?;
    let preview_path = file.clone();
    let info = blocking::run(move || routes_files::file_preview(&preview_path)).await?;
    if info.get("kind").and_then(Value::as_str) != Some("pdf") {
        return Err(RouteError::api(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Not a PDF."));
    }
    // Check the size before reading (X D15): the old order read an arbitrarily large file into memory and only then
    // answered 413. The post-read check stays for a file that grew between the two.
    let body = blocking::run(move || {
        let length = std::fs::metadata(&file)
            .map(|meta| meta.len())
            .map_err(|error| reply::unexpected_error(format!("OSError: {error}")))?;
        if length > 30_000_000 {
            return Err(RouteError::api(StatusCode::PAYLOAD_TOO_LARGE, "PDF is too large."));
        }
        std::fs::read(&file).map_err(|error| reply::unexpected_error(format!("OSError: {error}")))
    })
    .await?;
    if body.len() > 30_000_000 {
        return Err(RouteError::api(StatusCode::PAYLOAD_TOO_LARGE, "PDF is too large."));
    }
    Ok(reply::reply(
        StatusCode::OK,
        axum::body::Bytes::from(body),
        "application/pdf",
        &[
            ("Content-Disposition", "inline".to_string()),
            ("Content-Security-Policy", "sandbox; frame-ancestors 'self'".to_string()),
        ],
        false,
    ))
}

/// `GET /api/mcp/{name}/tools` (G14, `server.Handler.json`).
///
/// 404 when the settings have no such server (an entry without a `command` or a `url` does not count, as `mcp.servers`
/// filters it out); 502 with `"<name>: <why>"` when the server cannot be reached. The 400-character description
/// limit and the trim are the source's.
pub(crate) async fn g_mcp_tools(
    _: AllowedGet,
    AxumPath(name): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    let settings = control::load_settings(hub.settings_path.as_deref());
    let spec = settings
        .get("mcp_servers")
        .and_then(Value::as_object)
        .and_then(|servers| servers.get(&name))
        .and_then(Value::as_object);
    let Some(spec) = spec else {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "No such MCP server."));
    };
    let url = spec.get("url").and_then(Value::as_str).filter(|url| !url.is_empty());
    let command = spec
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty());
    let mut server = if let Some(url) = url {
        mcp::Server::http(name.clone(), url)
    } else if let Some(command) = command {
        let mut argv = vec![command.to_string()];
        argv.extend(
            spec.get("args")
                .and_then(Value::as_array)
                .map(|args| args.iter().map(export::py_str_value).collect::<Vec<_>>())
                .unwrap_or_default(),
        );
        mcp::Server::stdio(name.clone(), argv)
    } else {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "No such MCP server."));
    };
    server.env = string_map(spec.get("env"));
    server.headers = string_map(spec.get("headers"));
    if let Some(cwd) = spec.get("cwd").and_then(Value::as_str).filter(|cwd| !cwd.is_empty()) {
        server.cwd = Some(PathBuf::from(cwd));
    }

    let tools = blocking::mapped(
        move || mcp::list_tools(&server),
        move |error| RouteError::Api {
            status: StatusCode::BAD_GATEWAY,
            payload: json!({ "error": format!("{name}: {error}"), "code": "error" }),
        },
    )
    .await?;
    let tools: Vec<Value> = tools
        .iter()
        .filter_map(|tool| {
            let tool_name = tool.get("name").and_then(Value::as_str)?;
            let description = tool.get("description").map(export::py_str_value).unwrap_or_default();
            let description: String = description.trim().chars().take(400).collect();
            Some(json!({ "name": tool_name, "description": description }))
        })
        .collect();
    Ok(reply::json(StatusCode::OK, json!({ "tools": tools })))
}

/// `GET /api/sessions/{sid}/changes?commit=&to=` (G22, `server.Handler.do_GET`).
///
/// `commit` and `to` are lowercase hex ids of 7..=64 characters; anything else is the page's 400
/// `"That is not a checkpoint."` before git runs. With no `commit`, the last checkpoint of this session is used,
/// and a session with none answers the empty report rather than failing.
pub(crate) async fn g_changes(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let query = crate::server::query_first(&uri);
    let commit = query.get("commit").cloned();
    let to = query.get("to").cloned();
    for value in [commit.as_deref(), to.as_deref()].into_iter().flatten() {
        if !is_checkpoint(value) {
            return Err(RouteError::api(StatusCode::BAD_REQUEST, "That is not a checkpoint."));
        }
    }
    let session = controller.dir().to_path_buf();
    let workdir = control::session_workdir(&session, controller.cwd());
    if let Some(reason) = disabled_reason(&workdir, &control::home_dir()) {
        return Ok(reply::json(
            StatusCode::OK,
            json!({ "off": reason, "files": [], "patch": "", "label": "" }),
        ));
    }
    let entries = {
        // `snapshots.json` is a file read; like the store below, it leaves the runtime's thread.
        let read_session = session.clone();
        blocking::run(move || Ok::<_, RouteError>(read_entries(&read_session))).await?
    };
    let label = match commit {
        Some(_) => String::new(),
        None => match entries.last() {
            Some(entry) => entry.label.clone(),
            None => {
                return Ok(reply::json(
                    StatusCode::OK,
                    json!({ "files": [], "patch": "", "label": "" }),
                ))
            }
        },
    };
    let chosen = commit.or_else(|| entries.last().map(|entry| entry.commit.clone()));
    let Some(chosen) = chosen else {
        return Ok(reply::json(
            StatusCode::OK,
            json!({ "files": [], "patch": "", "label": "" }),
        ));
    };
    let home = hub.freehand_home();
    let report = blocking::mapped(
        move || -> Result<Value, ExtrasError> {
            let store = open_store(&home, &workdir, &session)?;
            let mut report = snapshots::changes(&store, Some(&chosen), to.as_deref())?;
            if let Value::Object(map) = &mut report {
                map.insert("label".into(), Value::String(label));
            }
            Ok(report)
        },
        extras_refusal,
    )
    .await?;
    Ok(reply::json(StatusCode::OK, report))
}

/// `GET /api/sessions/{sid}/rewind-preview?n=` (G23, `server.Handler.do_GET`, `control.Controller.rewind`).
///
/// The preview is only a read: it says which files a rewind to message `n` would put back, or why it cannot say.
/// The three "off" answers are the source's wording; a missing `n` is `-1`, which is the 409.
pub(crate) async fn g_rewind_preview(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = crate::server::query_first(&uri).get("n").cloned();
    let n = match raw.as_deref() {
        None => -1i64,
        Some(text) => match text.trim().parse::<i64>() {
            Ok(n) => n,
            // `int("…")` is not a planned failure upstream: it is the generic 500, and this keeps that shape.
            Err(_) => {
                return Err(reply::unexpected_error(format!(
                    "ValueError: invalid literal for int() with base 10: '{text}'"
                )))
            }
        },
    };
    if controller.busy() {
        return Err(refused("This waits until the model is done."));
    }
    let session = controller.dir().to_path_buf();
    let workdir = control::session_workdir(&session, controller.cwd());

    let asked = {
        // `export::timeline` reads the session's history files; it is file IO like the store below.
        let read_session = session.clone();
        blocking::run(move || {
            Ok::<_, RouteError>(
                export::timeline(&read_session)
                    .iter()
                    .filter(|entry| matches!(entry, export::TimelineEntry::User { queued: false, .. }))
                    .count() as i64,
            )
        })
        .await?
    };
    if n < 0 || n >= asked {
        return Err(refused("There is no such message to go back to."));
    }
    let records = {
        // `messages.json`, read for the checkpoint of message `n`: the same rule as `asked` above.
        let read_session = session.clone();
        blocking::run(move || Ok::<_, RouteError>(read_records(&read_session))).await?
    };
    let at = n - (asked - records.len() as i64);
    let record = if at >= 0 && (at as usize) < records.len() {
        records.get(at as usize)
    } else {
        None
    };
    let disabled = disabled_reason(&workdir, &control::home_dir());
    let commit = record
        .and_then(|record| record.get("commit"))
        .and_then(Value::as_str)
        .filter(|commit| !commit.is_empty())
        .map(str::to_string);
    let Some(commit) = commit.filter(|_| disabled.is_none()) else {
        let off = disabled.unwrap_or_else(|| "No saved file checkpoint for this message.".to_string());
        return Ok(reply::json(StatusCode::OK, json!({ "files": [], "off": off })));
    };

    let home = hub.freehand_home();
    let store_dir = workdir.clone();
    // The module failure is **not** an HTTP error here: it is the "off" sentence this reply carries.
    let preview = blocking::run(move || {
        Ok::<_, RouteError>((|| -> Result<Value, ExtrasError> {
            let store = open_store(&home, &store_dir, &session)?;
            Ok(json!({ "files": snapshots::preview_restore_to(&store, &commit)? }))
        })())
    })
    .await;
    let mut preview = match preview {
        Ok(Ok(preview)) => preview,
        Ok(Err(error)) => json!({ "files": [], "off": error.to_string() }),
        Err(error) => return Err(error),
    };
    // A folder another conversation is working in can only have its conversation undone, not its files
    // (`server.Hub.folder`). `idle_folder(…, terminals=false)` is what makes that decision.
    let idle_hub = Arc::clone(&hub);
    let idle = blocking::run(move || {
        let host = HubHost { hub: &idle_hub };
        Ok::<_, RouteError>(gitops::idle_folder(&host, &workdir, false).is_err())
    })
    .await;
    if let Ok(true) = idle {
        preview = json!({
            "files": [],
            "off": "Another conversation is working in this folder. Only the conversation will be undone.",
        });
    }
    Ok(reply::json(StatusCode::OK, preview))
}

/// `GET /api/sessions/{sid}/export?format=md|html` (G25, `server.Handler.get`).
///
/// `format == "md"` is markdown; anything else is HTML, as upstream. The attachment name comes in two spellings so
/// an old browser shows an ASCII name and a current one the real title, and the CSP is exactly `sandbox`.
pub(crate) async fn g_export(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let markdown = crate::server::query_first(&uri).get("format").map(String::as_str) == Some("md");
    let format = if markdown { "md" } else { "html" };
    let session = controller.dir().to_path_buf();
    let (body, disposition) = blocking::mapped(
        move || {
            let rendered = export::render(&session, format)?;
            Ok::<_, ExtrasError>((rendered.0, export::content_disposition(&session, format)))
        },
        extras_refusal,
    )
    .await?;
    Ok(reply::reply(
        StatusCode::OK,
        axum::body::Bytes::from(body.into_bytes()),
        if markdown {
            "text/markdown; charset=utf-8"
        } else {
            "text/html; charset=utf-8"
        },
        &[
            ("Content-Disposition", disposition),
            ("Content-Security-Policy", "sandbox".to_string()),
        ],
        false,
    ))
}

/// `POST /api/sessions/{sid}/flag` (P18, `server.Handler.json`, `324-337`): pin or archive, kept in `session.json`.
pub(crate) async fn p_flag(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let name = match data.get("name").and_then(Value::as_str) {
        Some(name @ ("pinned" | "archived")) => name.to_string(),
        _ => {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "A session is pinned or archived.",
            ))
        }
    };
    let controller = hub.controller_async(&sid).await?;
    let on = py_truthy(data.get("on"));
    let path = freehand_session::paths::session_json(controller.dir());
    // `server.Handler.json`: a read-modify-write of `session.json`. Both halves are file IO, so the whole cycle stays on
    // one blocking thread; a write failure keeps the fixed 500 with the `OSError` detail.
    blocking::run(move || {
        let mut info = match read_json(&path) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        if on {
            info.insert(name.clone(), Value::Bool(true));
        } else {
            info.remove(&name);
        }
        if name == "archived" && on {
            info.remove("pinned");
        }
        freehand_session::store::atomic_write_json(&path, &Value::Object(info))
            .map_err(|error| reply::unexpected_error(format!("OSError: {error}")))
    })
    .await?;
    controller.emit(json!({ "type": "flags", "state": controller.state() }));
    Ok(reply::json(StatusCode::OK, json!({ "state": controller.state() })))
}

/// `POST /api/sessions/{sid}/interrupt` (P21, `server.Handler.events`, `control.Controller.interrupt`).
///
/// Superseded by `routes_session::p_interrupt`, which has a real turn to stop (`Controller::interrupt` cancels the
/// token and emits `stopping`). This version is kept only as the recorded shape of the slice that had no turn engine;
/// the router mounts the other one.
#[allow(dead_code)]
pub(crate) async fn p_interrupt(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    if controller.busy() {
        controller.set_busy(false);
        controller.emit(json!({ "type": "stopping" }));
    }
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

/// `POST /api/sessions/{sid}/unqueue` (P22, `server.Handler.events`, `control.Controller.unqueue`).
///
/// The source refuses with a settings-style 409 when the message is not (or no longer) queued. This build has no
/// queue at all — a turn cannot start — so every request is exactly that refusal; answering `{"state": …}` would
/// claim something was taken back.
pub(crate) async fn p_unqueue(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let text = data.get("text").and_then(Value::as_str).unwrap_or("");
    let queue_id = data.get("queue_id").and_then(Value::as_str).unwrap_or("");
    match controller.unqueue(text, queue_id) {
        Ok(()) => Ok(reply::json(StatusCode::OK, json!({ "state": controller.state() }))),
        Err(error) => Err(error),
    }
}

/// `POST /api/sessions/{sid}/title` (P25, `server.Handler.events`, `session.info`).
pub(crate) async fn p_title(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = match data.get("title") {
        Some(value) if py_truthy(Some(value)) => export::py_str_value(value),
        _ => String::new(),
    };
    let title: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect();
    // `server.Handler.do_POST` → `session.set_title` → `session._atomic_write_json`: a blocking write
    // in an async handler, so it leaves the runtime like the reads do.
    let dir = controller.dir().to_path_buf();
    blocking::run(move || {
        freehand_session::store::set_title(&dir, &title)
            .map_err(|error| reply::unexpected_error(format!("OSError: {error}")))
    })
    .await?;
    controller.emit(json!({
        "type": "title",
        "title": controller.state().get("title").cloned().unwrap_or(Value::Null),
    }));
    Ok(reply::json(StatusCode::OK, json!({ "state": controller.state() })))
}

// ---------------------------------------------------------------------------------------------------------------
// Helpers shared by the snapshot views.

/// `snapshots::begin_under` is the crate's only constructor and it records a checkpoint; a read-only caller puts
/// `snapshots.json` back so merely looking at the checkpoints does not add one.
pub(crate) fn open_store(home: &Path, workdir: &Path, session: &Path) -> Result<snapshots::Store, ExtrasError> {
    let index = freehand_session::paths::snapshots_json(session);
    let before = std::fs::read(&index).ok();
    let store = snapshots::begin_under(home, &control::home_dir(), workdir, session)?;
    match &before {
        Some(bytes) => {
            // Atomic rollback of the index (X D6): a crash must not leave a half-written snapshots.json.
            let _ = freehand_core::fsutil::write_atomic_unique(&index, bytes);
        }
        None => {
            let _ = std::fs::remove_file(&index);
        }
    }
    Ok(store)
}

/// `Snapshots.disabled` (`snapshots.Snapshots`): undo is off when the folder *is* the person's home or a root.
fn disabled_reason(workdir: &Path, user_home: &Path) -> Option<String> {
    let resolved = control::resolve_path(workdir);
    if resolved == control::resolve_path(user_home) || resolved.parent().is_none() {
        return Some(format!("undo is off when working directly in {}", resolved.display()));
    }
    None
}

/// `<session>/snapshots.json`, an unreadable file counting as none (as `Snapshots.entries` does).
fn read_entries(session: &Path) -> Vec<Checkpoint> {
    let path = freehand_session::paths::snapshots_json(session);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Checkpoint>>(&text).ok())
        .unwrap_or_default()
}

/// `<session>/messages.json`, an unreadable file counting as none (`control.Controller.messages`).
fn read_records(session: &Path) -> Vec<Value> {
    let path = freehand_session::paths::messages_json(session);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// `re.fullmatch(r"[0-9a-f]{7,64}", value)`.
fn is_checkpoint(value: &str) -> bool {
    (7..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `ControlError` / `SettingsError` (`server.Hub.create`, `975-976`): 409, `code:"refused"`.
fn refused(message: impl Into<String>) -> RouteError {
    RouteError::Settings {
        message: message.into(),
    }
}

/// A module failure: a refused checkpoint or a git error is what the page shows as "could not be read".
fn extras_refusal(error: ExtrasError) -> RouteError {
    match error {
        ExtrasError::NotFound(message) => RouteError::api(StatusCode::NOT_FOUND, message),
        other => refused(other.to_string()),
    }
}

/// A JSON object of string values, used for an MCP server's `env`/`headers` (`mcp.Stdio.__init__`, mcp.Stdio.close).
fn string_map(value: Option<&Value>) -> std::collections::BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_string())))
                .collect()
        })
        .unwrap_or_default()
}
