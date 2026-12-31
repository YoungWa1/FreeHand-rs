//! The workbench routes: `GET /api/workbench/bootstrap.js` (G2) and the two action routes (G3 GET, P2 POST).
//!
//! The actions themselves are `freehand-workbench`'s (`workbench::get::handle` / `workbench::post::handle`); this
//! module is the adapter the crate expects (`docs/06-impl-extras.md` §0.3): [`HubHost`] is the runtime port, so the
//! workbench never depends on the server and the server never reimplements an action.
//!
//! Three shapes are copied from `server.py` rather than invented:
//!
//! * **G2** is not an action: `window.freehandSavedState=<json>;`, serialised with `ensure_ascii=True` and every
//!   `<` as `\u003c`, so a draft cannot close the `<script>` that loads it (`server.Handler.json`);
//! * the workbench error envelope is `{"error", "code": "workbench"}` with the action's own status
//!   (`server.Handler.json`, `973-974`); an `ApiError` inside an action keeps `code:"error"`;
//! * an unknown action is a 404 **from the table**, not from a router, because the body has already been read
//!   (`workbench.inside`, workbench.Workbench._post).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Map, Value};

use freehand_workbench::workbench::post::PostHost;
use freehand_workbench::workbench::{get, post, ActionError, GetHost, Live, Params, SessionCtx, TerminalRef};

use crate::control::{self, RouteError};
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::http::routes_terminal::{approval_policy, gate_refusal, page_yolo};
use crate::hub::Hub;

/// The workbench's view of the running app: the `GetHost`/`PostHost` port over [`Hub`].
///
/// Every method that needs runtime state the server does not have keeps the trait's neutral default instead of
/// making something up; `connection-models` is wired to the same list `GET /api/models?connection=` returns, so the
/// page's connection panel and the session picker cannot disagree.
pub(crate) struct HubHost<'a> {
    pub(crate) hub: &'a Hub,
}

impl GetHost for HubHost<'_> {
    fn home(&self) -> PathBuf {
        self.hub.freehand_home()
    }

    fn started(&self) -> f64 {
        self.hub.started
    }

    fn build(&self) -> String {
        self.hub.build.clone()
    }

    fn busy(&self) -> bool {
        self.hub.busy()
    }

    fn cwd(&self) -> PathBuf {
        self.hub.cwd.clone()
    }

    /// `hub.controller(sid)` (`server.Hub.controller`); `None` is the action layer's 404 "No such session.".
    fn context(&self, sid: &str) -> Option<SessionCtx> {
        let controller = self.hub.controller(sid).ok()?;
        let dir = controller.dir().to_path_buf();
        let info = control::read_session(&dir).unwrap_or(Value::Null);
        let meta = freehand_core::fsutil::read_text(freehand_session::paths::meta_json(&dir))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        Some(SessionCtx {
            id: sid.to_string(),
            cwd: control::session_workdir(&dir, controller.cwd()),
            project: control::project_path(&info),
            dir,
            live: Some(Live {
                busy: controller.busy(),
                // `control.Controller.doing` (0.2.2): the live activity object Activity draws
                // (`{"kind": "command", "text": …, "label": …}`), or `None`.
                doing: controller.doing(),
                meta,
                ..Live::default()
            }),
        })
    }

    fn controllers(&self) -> Vec<SessionCtx> {
        self.hub
            .controller_snapshot()
            .keys()
            .filter_map(|sid| self.context(sid))
            .collect()
    }

    /// `hub.idle_folder` (`workbench.Workbench.idle_folder`): ask every controller in that folder to be idle.
    /// `control.Controller.idle` refuses while a turn runs ("This waits until the model is done."), which the
    /// workbench answers as 409; clearing the flag instead let folder actions move a working directory (F39).
    fn idle(&self, cwd: &Path) -> Result<(), freehand_workbench::workbench::ActionError> {
        let wanted = control::resolve_path(cwd);
        if self.hub.controller_snapshot().values().any(|controller| {
            control::session_workdir(controller.dir(), controller.cwd()) == wanted && controller.busy()
        }) {
            return Err(freehand_workbench::workbench::ActionError {
                status: 409,
                message: "This waits until the model is done.".to_string(),
                code: "workbench",
            });
        }
        Ok(())
    }

    /// `hub.projects(cwd, 10**6)` as the resolved project paths the sidebar lists (`workbench.save_scripts`).
    fn projects(&self) -> Vec<PathBuf> {
        let settings = control::read_settings(self.hub.settings_path.as_deref()).unwrap_or_default();
        let found = control::listed_sessions(&self.hub.sessions_root());
        let controllers = self.hub.controller_snapshot();
        control::projects(
            Some(&self.hub.cwd),
            1_000_000,
            &[Some(self.hub.cwd.to_string_lossy().into_owned())],
            &found,
            &controllers,
            &settings,
        )
        .iter()
        .filter_map(|row| row.get("path").and_then(Value::as_str))
        .map(PathBuf::from)
        .collect()
    }

    /// `hub.list_project` (`server.Hub.list_project`): add the folder to the sidebar's saved list.
    fn list_project(&self, path: &str) {
        let Some(settings_path) = self.hub.settings_path.as_deref() else {
            return;
        };
        let Ok(settings) = control::read_settings(Some(settings_path)) else {
            return;
        };
        let saved = settings
            .get("web_projects")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let without = |key: &str| -> Vec<String> {
            saved
                .get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|item| *item != path)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut added = without("added");
        let hidden = without("hidden");
        added.push(path.to_string());
        let _ = control::save_setting(
            settings_path,
            "web_projects",
            json!({ "added": added, "hidden": hidden }),
        );
    }

    fn listed_sessions(&self) -> Vec<Value> {
        control::listed_sessions(&self.hub.sessions_root())
    }

    /// 0.2.2 (`workbench.Workbench.get`, `tasks`): `hub.listed_sessions(include)` filters headless histories before
    /// one untitled transcript is read for its title.
    fn listed_task_sessions(&self) -> Vec<Value> {
        self.hub
            .listed_sessions(Some(&|info: &Value| control::is_interactive(info)))
    }

    fn row(&self, record: &Value) -> Value {
        control::row(record, &self.hub.controller_snapshot())
    }

    /// `hub.credentials()` (`server.Hub.credentials`): `GET limits` reads the same rows `GET /api/settings` shows, so the
    /// two can never disagree about which service is present. `settings_body` is the one implementation of that list.
    fn credentials(&self) -> Vec<Value> {
        crate::http::routes_settings::settings_body(self.hub, None)
            .get("credentials")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The PTY table is process-global (`freehand-server::pty`); this host reaches it the same way the dedicated
    /// terminal routes do, so workspace move/remove sees the terminals that actually exist.
    fn terminals(&self) -> Vec<TerminalRef> {
        crate::pty::snapshot()
            .into_iter()
            .map(|(id, owner, _cwd)| TerminalRef { id, owner })
            .collect()
    }

    fn terminal_in(&self, cwd: &Path) -> bool {
        crate::pty::in_folder(cwd)
    }

    fn terminal_read(&self, id: &str, after: i64) -> Value {
        crate::pty::read(id, after).unwrap_or(Value::Null)
    }
}

impl PostHost for HubHost<'_> {
    /// `connections.models`: the list the connection panel shows.
    ///
    /// It is the same computation the picker uses ([`crate::http::routes_settings::models_reply`] with
    /// `discovery = true`) — a saved list, then the service's own catalogue, then this build's priced fallback — so the
    /// two panels stay in step. The trait's default answered every call with the 502 sentence, which made the
    /// panel's "load models" button permanently dead even for connections that need no per-service request.
    fn models(&self, _cwd: &Path, config: &Map<String, Value>) -> Result<(Vec<Value>, Value), ActionError> {
        let settings = control::load_settings(self.hub.settings_path.as_deref());
        let config = config.clone();
        // `handle` runs inside `spawn_blocking`; the process-wide shared runtime (crate::runtime, IT-11 2026-12-24)
        // is the same bridge the provider client uses for its own async work, without a new runtime per call.
        let reply = match crate::runtime::block_on(crate::http::routes_settings::models_reply(
            self.hub, &config, &settings, true,
        )) {
            Ok(reply) => reply,
            Err(error) => {
                return Err(ActionError {
                    status: 500,
                    message: format!("Could not start the model listing: {error}"),
                    code: "workbench",
                })
            }
        };
        match reply {
            Ok(value) => {
                let models = value
                    .get("models")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .map(|item| match item {
                                Value::String(text) => Value::String(text.clone()),
                                other => other.clone(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let current = value.get("current").cloned().unwrap_or(Value::Null);
                Ok((models, current))
            }
            Err(error) => {
                let (status, payload) = match &error {
                    crate::control::RouteError::Api { status, payload } => (*status, payload.clone()),
                    crate::control::RouteError::Settings { message } => (
                        axum::http::StatusCode::CONFLICT,
                        json!({"error": message, "code": "refused", "detail": ""}),
                    ),
                };
                let message = payload
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Could not load models. Check the endpoint, credentials and network.")
                    .to_string();
                Err(ActionError {
                    status: status.as_u16(),
                    message,
                    code: "workbench",
                })
            }
        }
    }

    fn terminal_count(&self) -> usize {
        crate::pty::count()
    }

    fn terminal_start(&self, cwd: &Path, owner: &str, command: Option<&str>, name: &str) -> Value {
        crate::pty::start(cwd, owner, command, name).unwrap_or(Value::Null)
    }

    fn terminal_owner(&self, id: &str) -> Option<String> {
        crate::pty::owner_of(id)
    }

    fn terminal_input(&self, id: &str, text: &str) {
        let _ = crate::pty::input(id, text);
    }

    fn terminal_resize(&self, id: &str, rows: i64, cols: i64) {
        crate::pty::resize(id, rows, cols);
    }

    fn terminal_close(&self, id: &str) {
        let _ = crate::pty::close(id);
    }
}

/// `GET /api/workbench/bootstrap.js` (`server.Handler`).
///
/// `workbench_state.read()` is the same flat string map `GET /api/workbench/state` returns. The serialisation is the
/// one place in the server that is `ensure_ascii=True`, and `<` is escaped afterwards so `</script>` cannot appear
/// in a page that inlines this file.
pub(crate) async fn g_bootstrap(_: AllowedGet, State(hub): State<Arc<Hub>>) -> Result<Response, RouteError> {
    let home = hub.freehand_home();
    let state = blocking::mapped(
        move || freehand_workbench::workbench::ui_state_read(&home),
        action_error,
    )
    .await?;
    let value = Value::Object(
        state
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect(),
    );
    let body = format!("window.freehandSavedState={};", ascii_json(&value));
    Ok(reply::reply(
        StatusCode::OK,
        Bytes::from(body),
        "text/javascript; charset=utf-8",
        &[],
        false,
    ))
}

/// `GET /api/workbench/{action}` (`server.Handler`, `workbench.Workbench.__init__`).
pub(crate) async fn g_workbench(
    _: AllowedGet,
    AxumPath(action): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let params = Params {
        query: crate::server::query_first(&uri).into_iter().collect(),
        body: Value::Null,
    };
    let value = blocking::mapped(
        move || {
            let host = HubHost { hub: &hub };
            get::handle(&host, &action, &params)
        },
        action_error,
    )
    .await?;
    Ok(reply::json(StatusCode::OK, value))
}

/// `POST /api/workbench/{action}` (`server.Handler.get`, `workbench.Workbench.get`).
///
/// The body is already an object (the extractor refused anything else), so the action sees the same `Params` the
/// source's `data` dict would be.
pub(crate) async fn p_workbench(
    _: AllowedPost,
    AxumPath(action): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    // The workbench terminal 'command' parameter starts a shell command directly; it must pass the same
    // approval gate as the model's bash tool and the terminal's typed lines (IT-1). This is checked before
    // the action's own validation so a dangerous command is never started.
    if action == "terminal" && data.get("action").and_then(Value::as_str) == Some("start") {
        if let Some(command) = data.get("command").and_then(Value::as_str) {
            let approval = approval_policy(&hub.freehand_home()).map_err(|error| RouteError::Api {
                status: StatusCode::CONFLICT,
                payload: json!({ "error": error, "code": "workbench" }),
            })?;
            if let Some(reason) = gate_refusal(&approval, command, page_yolo()) {
                return Err(RouteError::Api {
                    status: StatusCode::FORBIDDEN,
                    payload: json!({
                        "error": format!(
                            "The approval gate refused this command ({reason}); rerun with `freehand-rs --yolo ...` if it is intended."
                        ),
                        "code": "workbench",
                    }),
                });
            }
        }
    }
    let params = Params {
        query: Vec::new(),
        body: Value::Object(data),
    };
    let value = blocking::mapped(
        move || {
            let host = HubHost { hub: &hub };
            // `workbench.Workbench.post`: every action except the six in `is_unguarded` runs under the workbench's own
            // lock, because the page can send `restore`, `cleanup`, `purge`, `promote` and `save-as` at the same
            // time and each of them is a check followed by a file operation. The table existed but nothing
            // consulted it, so those actions were two requests away from a `remove_dir_all` racing a `rename`.
            if post::POST_ACTIONS
                .iter()
                .find(|(name, _)| *name == action)
                .is_some_and(|(_, chosen)| !post::is_unguarded(*chosen))
            {
                let _guard = workbench_lock().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                post::handle(&host, &action, &params)
            } else {
                post::handle(&host, &action, &params)
            }
        },
        action_error,
    )
    .await?;
    Ok(reply::json(StatusCode::OK, value))
}

/// The workbench's process-wide lock (`Workbench.lock`, `workbench.Workbench`): one page, one action at a time.
///
/// A file lock would be the cross-process equivalent, but the page talks to one server; the CLI writes the same
/// files, and those paths already take their own `config.lock` (`freehand_session::lock`).
static WORKBENCH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn workbench_lock() -> &'static std::sync::Mutex<()> {
    &WORKBENCH_LOCK
}

/// The workbench envelope: the action's status, `code` as the action classified it (`"workbench"` for a workbench
/// refusal, `"error"` for an `ApiError`, `"refused"` for a settings refusal).
fn action_error(error: ActionError) -> RouteError {
    let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    RouteError::Api {
        status,
        payload: json!({ "error": error.message, "code": error.code }),
    }
}

/// `json.dumps(value, ensure_ascii=True).replace("<", "\\u003c")`, compact.
///
/// `serde_json` emits UTF-8, so the encoder is hand-written: every code point above 0x7F becomes `\uXXXX` (a UTF-16
/// surrogate pair outside the BMP, as Python does), then `<` becomes `\u003c`. Both steps are needed: the first one
/// keeps the bytes ASCII, the second one is what stops a draft containing `</script>` from ending the inline script.
fn ascii_json(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, &mut out);
    out
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            ch if (ch as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch if (ch as u32) > 0x7f => {
                let code = ch as u32;
                if code <= 0xffff {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    // A UTF-16 surrogate pair, exactly like Python's `ensure_ascii`.
                    let high = 0xd800 + ((code - 0x10000) >> 10);
                    let low = 0xdc00 + ((code - 0x10000) & 0x3ff);
                    out.push_str(&format!("\\u{high:04x}\\u{low:04x}"));
                }
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}
