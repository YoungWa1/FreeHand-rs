//! The model-icon, MCP-server and file-action routes (P1, P11, P12).
//!
//! Ported from `server.Handler.get` (`POST /api/model-icons`), `1032-1052` (`POST /api/mcp`) and `1055-1058`
//! (`file-action`), with their helpers: `modelicons.py` (the index and `icon_for`), `workbench.parse_mcp`, and
//! `server.linked_file_action` (`linked_file_action`). The path gate is not reimplemented: `routes_files::linked_file`
//! already owns it, and so does `file_info` for the open/preview allowlist.
//!
//! [`register`] attaches them to the router `server.rs` builds; the handlers still run the same `AllowedPost` check.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Map, Value};

use crate::control::{self, RouteError};
use crate::http::auth::AllowedPost;
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::http::routes_files::{self, linked_file, linked_file_for, FilePurpose};
use crate::http::routes_settings::{settings_body, truthy};
use crate::hub::Hub;
use freehand_core::py::py_str;
use freehand_core::py::py_str_or_empty_opt as py_str_or_empty;

/// Attach the three routes to `router` (`Router<Arc<Hub>>`). The caller keeps the state and the path
/// normalisation; this only adds the routes.
pub fn register(router: Router<Arc<Hub>>) -> Router<Arc<Hub>> {
    router
        .route("/api/model-icons", post(p_model_icons))
        .route("/api/model-icons/:name", get(g_model_icon))
        .route("/api/mcp", post(p_mcp))
        .route("/api/sessions/:sid/file-action", post(p_file_action))
}

// ---- P1: POST /api/model-icons (`server.Handler.get`) ----------------------------------------------------------

/// `{"models": [name, …]}` → `{"icons": {name: slug}}`: the first 1000 entries, each cut to 200 characters.
///
/// `str(n)[:200]` is characters, not bytes, and the `if n` filter is Python truthiness: an empty string, `0`,
/// `false`, `null`, `[]` and `{}` ask for no icon at all.
pub async fn p_model_icons(_: AllowedPost, JsonBody(data): JsonBody) -> Response {
    let asked = data
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let index = icons_index();
    let mut icons = Map::new();
    for value in asked.iter().take(1000).filter(|value| truthy(Some(value))) {
        let name: String = py_str(value).chars().take(200).collect();
        icons.insert(name.clone(), Value::String(icon_for(&name, index)));
    }
    reply::json(StatusCode::OK, json!({ "icons": icons }))
}

// ---- P11: POST /api/mcp (`server.Handler.get`) ---------------------------------------------------------------

/// Add, replace or remove one server in `settings.mcp_servers`, then answer the whole settings document.
///
/// The order is the source's: `remove` first (a name is not validated there), then the name regex, then the
/// `command_line`/`pairs_line` form, then `url` or `argv`. `parse_mcp` failures are the workbench's 400
/// (`code: "workbench"`), not this API's `code: "error"`.
pub async fn p_mcp(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(mut data): JsonBody,
) -> Result<Response, RouteError> {
    let settings_path = hub.settings_path.clone();
    let mut settings = blocking::run(move || control::read_settings(settings_path.as_deref())).await?;
    let name = py_str_or_empty(data.get("name"));
    let servers = settings
        .remove("mcp_servers")
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();

    if truthy(data.get("remove")) {
        let kept: Map<String, Value> = servers.into_iter().filter(|(key, _)| *key != name).collect();
        let hub_save = Arc::clone(&hub);
        blocking::run(move || save_mcp_servers(&hub_save, kept)).await?;
        return settings_response(&hub, &data);
    }

    if !valid_mcp_name(&name) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "A server's name is letters, digits, `_`, `.` and `-`.",
        ));
    }

    if data.contains_key("command_line") || data.contains_key("pairs_line") {
        let command = py_str_or_empty(data.get("command_line"));
        let pairs_line = py_str_or_empty(data.get("pairs_line"));
        match parse_mcp(&command, &pairs_line) {
            Ok((argv, pairs)) => {
                data.insert("argv".to_string(), json!(argv));
                data.insert(
                    "pairs".to_string(),
                    Value::Object(pairs.into_iter().map(|(k, v)| (k, Value::String(v))).collect()),
                );
            }
            Err(message) => {
                return Err(RouteError::Api {
                    status: StatusCode::BAD_REQUEST,
                    payload: json!({ "error": message, "code": "workbench" }),
                })
            }
        }
    }

    let pairs: Map<String, Value> = data
        .get("pairs")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter(|(_, value)| value.is_string())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    let url = py_str_or_empty(data.get("url"));
    let spec = if url.starts_with("http://") || url.starts_with("https://") {
        let mut spec = Map::new();
        spec.insert("url".to_string(), Value::String(url));
        if !pairs.is_empty() {
            spec.insert("headers".to_string(), Value::Object(pairs));
        }
        Value::Object(spec)
    } else {
        let argv: Vec<Value> = data
            .get("argv")
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty())
            .filter(|items| items.iter().all(Value::is_string))
            .cloned()
            .unwrap_or_default();
        if argv.is_empty() {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "Give the command that starts the server, or its http(s) address.",
            ));
        }
        let mut spec = Map::new();
        spec.insert("command".to_string(), argv[0].clone());
        spec.insert("args".to_string(), Value::Array(argv[1..].to_vec()));
        if !pairs.is_empty() {
            spec.insert("env".to_string(), Value::Object(pairs));
        }
        Value::Object(spec)
    };

    let mut table = servers;
    table.insert(name, spec);
    let hub_save = Arc::clone(&hub);
    blocking::run(move || save_mcp_servers(&hub_save, table)).await?;
    settings_response(&hub, &data)
}

/// `[A-Za-z0-9][A-Za-z0-9_.-]*`, matched against the whole name (ASCII only, like Python's `re.fullmatch`).
pub fn valid_mcp_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(byte) if byte.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// `workbench.save_setting("mcp_servers", …)` (`session.save_setting`), over this hub's settings file.
fn save_mcp_servers(hub: &Hub, servers: Map<String, Value>) -> Result<(), RouteError> {
    let path = hub
        .settings_path
        .clone()
        .unwrap_or_else(freehand_session::paths::settings_path);
    control::save_setting(&path, "mcp_servers", Value::Object(servers))
}

/// `hub.settings(hub.location(data))` (`server.Hub.location`, `466-483`).
fn settings_response(hub: &Hub, data: &Map<String, Value>) -> Result<Response, RouteError> {
    let location = body_location(hub, data)?;
    Ok(reply::json(StatusCode::OK, settings_body(hub, location.as_deref())))
}

/// `hub.location(data)` for a POST: `no_project` is `true` or the string `"1"` (or the number `1`).
fn body_location(hub: &Hub, data: &Map<String, Value>) -> Result<Option<PathBuf>, RouteError> {
    let no_project = match data.get("no_project") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "1",
        Some(Value::Number(number)) => number.as_i64() == Some(1),
        _ => false,
    };
    control::location(hub, no_project, data)
}

/// `workbench.parse_mcp`: POSIX `shlex.split` for both lines, then `NAME=VALUE` for each
/// pair. The messages are the source's; the caller chooses the `workbench` code and the 400.
pub fn parse_mcp(command: &str, pairs: &str) -> Result<(Vec<String>, HashMap<String, String>), String> {
    let argv = shlex_split(command).map_err(|reason| format!("Check the quotes: {reason}"))?;
    let entries = shlex_split(pairs).map_err(|reason| format!("Check the quotes: {reason}"))?;
    if entries
        .iter()
        .any(|entry| !entry.contains('=') || entry.split('=').next().unwrap_or("").is_empty())
    {
        return Err("Use NAME=VALUE for each entry.".to_string());
    }
    let mut values = HashMap::new();
    for entry in entries {
        let (key, value) = entry.split_once('=').unwrap_or((entry.as_str(), ""));
        values.insert(key.to_string(), value.to_string());
    }
    Ok((argv, values))
}

/// `shlex.split(s)` with the POSIX rules Python uses (`posix=True`, `comments=False`).
///
/// Single quotes are literal; inside double quotes only `\"` and `\\` are escapes; outside both, a backslash
/// escapes the next character. An unclosed quote of either kind is `No closing quotation`, and a backslash at the
/// end is `No escaped character` — the exact strings `shlex` raises and `parse_mcp` embeds.
fn shlex_split(text: &str) -> Result<Vec<String>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let current = chars[i];
        match quote {
            Some('\'') => {
                in_token = true;
                if current == '\'' {
                    quote = None;
                } else {
                    token.push(current);
                }
                i += 1;
            }
            Some('"') => {
                in_token = true;
                if current == '"' {
                    quote = None;
                    i += 1;
                } else if current == '\\' && i + 1 < chars.len() && matches!(chars[i + 1], '"' | '\\') {
                    token.push(chars[i + 1]);
                    i += 2;
                } else {
                    token.push(current);
                    i += 1;
                }
            }
            _ => {
                if current.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut token));
                        in_token = false;
                    }
                } else if current == '\\' {
                    if i + 1 >= chars.len() {
                        return Err("No escaped character".to_string());
                    }
                    token.push(chars[i + 1]);
                    in_token = true;
                    i += 2;
                    continue;
                } else if current == '\'' || current == '"' {
                    quote = Some(current);
                    in_token = true;
                } else {
                    token.push(current);
                    in_token = true;
                }
                i += 1;
            }
        }
    }
    if quote.is_some() {
        return Err("No closing quotation".to_string());
    }
    if in_token {
        tokens.push(token);
    }
    Ok(tokens)
}

// ---- P12: POST /api/sessions/{sid}/file-action (`server.Handler.events`) ----------------------------------------

/// `linked_file` first (the session's roots), then the action. The actions are upstream's: `open`, `reveal`,
/// `preview`, `browser` (an HTML document on the separate preview origin) and `editor` (`code`/`cursor`/`windsurf`/
/// `zed`). `url` is not one of them; it was this port's 0.1.1 spelling of `open` and is now an unknown action.
pub async fn p_file_action(
    _: AllowedPost,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = match data.get("path") {
        None => "",
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return Err(bad_path()),
    };
    let action = py_str_or_empty(data.get("action"));
    // 0.2.1 `server.Handler.post`: `reveal` is no longer one of `linked_file_action`'s actions. It passes
    // `purpose="reveal"` (an explicitly named external file may be shown in the folder) and runs the command
    // itself, without the open/preview/editor allowlist.
    if action == "reveal" {
        let path = linked_file_for(&controller, raw, FilePurpose::Reveal)?;
        blocking::run(move || run_file_command(&path, "reveal", "", "code")).await?;
        return Ok(reply::json(StatusCode::OK, json!({ "ok": true })));
    }
    let path = linked_file(&controller, raw)?;
    // `server.Handler.post`: a browser action names the document on the preview origin, minted here after the path has
    // passed the session's root check.
    let browser_url = if action == "browser" && crate::html_preview::is_html(&path) {
        hub.html_previews.url(&path).map_err(reply::unexpected_error)?
    } else {
        String::new()
    };
    let editor = match data.get("editor") {
        None => "code".to_string(),
        Some(value) => py_str(value),
    };
    blocking::run(move || action_with(&path, &action, &browser_url, &editor, &SystemExecutor)).await?;
    Ok(reply::json(StatusCode::OK, json!({ "ok": true })))
}

fn bad_path() -> RouteError {
    RouteError::api(StatusCode::BAD_REQUEST, "That is not a local file path.")
}

fn refuse(status: StatusCode, message: impl Into<String>) -> RouteError {
    RouteError::api(status, message)
}

/// What `linked_file_action` (`server.linked_file_action`) will start for one action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionPlan {
    /// `os.startfile`: the shell picks the application, and the call does not wait for it.
    ShellOpen(PathBuf),
    /// argv[0] and the rest, waited for: `explorer.exe`, `/usr/bin/open`, `xdg-open`.
    Spawn { program: OsString, args: Vec<OsString> },
}

#[derive(Debug)]
pub enum ActionFailure {
    Io(std::io::Error),
    Timeout,
}

/// The system call a plan makes. A test injects one that records the plan instead of starting a program.
pub trait ActionExecutor {
    /// `Ok(None)` — started and not waited for; `Ok(Some(rc))` — exited with `rc`; `Err` — could not start or timed
    /// out.
    fn run(&self, plan: &ActionPlan) -> Result<Option<i32>, ActionFailure>;
}

/// `os.startfile`, or `subprocess.run(..., timeout=10)`; every program goes through
/// [`freehand_core::win::command`] so no console window appears on Windows.
pub struct SystemExecutor;

impl ActionExecutor for SystemExecutor {
    fn run(&self, plan: &ActionPlan) -> Result<Option<i32>, ActionFailure> {
        match plan {
            ActionPlan::ShellOpen(path) => {
                // `os.startfile` (`server.linked_file_action`) — no command line, so a file named `x&calc&.txt` is just a file
                // name. This used to be `cmd /c start "" <path>`, where `cmd` re-parsed the path: an `&` in a name
                // (which the model can drop in a snapshotted folder) ran the second half as a command when the person
                // clicked Open. `ShellExecuteW` takes the path as one wide string and starts it without a shell.
                freehand_core::win::shell_open(path)
                    .map(|()| None)
                    .map_err(ActionFailure::Io)
            }
            ActionPlan::Spawn { program, args } => {
                let mut command = freehand_core::win::command(program);
                command
                    .args(args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let mut child = command.spawn().map_err(ActionFailure::Io)?;
                wait_for(&mut child, Duration::from_secs(10))
            }
        }
    }
}

fn wait_for(child: &mut std::process::Child, timeout: Duration) -> Result<Option<i32>, ActionFailure> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status.code().unwrap_or(1))),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ActionFailure::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(ActionFailure::Io(error)),
        }
    }
}

/// The configured program and macOS application of a supported editor (`server.run_file_command`, 0.2.2).
/// A request's editor field is never used as the executable itself.
fn editor_entry(editor: &str) -> Option<(&'static str, &'static str)> {
    match editor {
        "code" => Some(("code", "Visual Studio Code")),
        "cursor" => Some(("cursor", "Cursor")),
        "windsurf" => Some(("windsurf", "Windsurf")),
        "zed" => Some(("zed", "Zed")),
        _ => None,
    }
}

/// The argv the source builds for one validated action (`server.linked_file_action`).
///
/// `target` is the document's URL for `browser` and the path otherwise; `editor` maps to the macOS application name
/// where the shell command may not be installed. Windows' `open`/`browser` go through `os.startfile`, which the
/// [`ActionPlan::ShellOpen`] variant spells as the shell's own `start`.
pub fn plan_action(action: &str, path: &Path, browser_url: &str, editor: &str) -> ActionPlan {
    let target: PathBuf = if action == "browser" {
        PathBuf::from(browser_url)
    } else {
        path.to_path_buf()
    };
    if action == "editor" {
        // Validated by `run_file_command_with`; if called on its own, an unknown name never becomes the program.
        let (program, app) = editor_entry(editor).unwrap_or(("code", "Visual Studio Code"));
        if cfg!(target_os = "macos") {
            return ActionPlan::Spawn {
                program: OsString::from("/usr/bin/open"),
                args: vec![
                    OsString::from("-a"),
                    OsString::from(app),
                    path.as_os_str().to_os_string(),
                ],
            };
        }
        return ActionPlan::Spawn {
            program: OsString::from(program),
            args: vec![path.as_os_str().to_os_string()],
        };
    }
    if cfg!(target_os = "macos") {
        let mut args: Vec<OsString> = Vec::new();
        if action == "reveal" {
            args.push(OsString::from("-R"));
        } else if action == "preview" {
            args.extend([OsString::from("-a"), OsString::from("Preview")]);
        }
        args.push(target.as_os_str().to_os_string());
        return ActionPlan::Spawn {
            program: OsString::from("/usr/bin/open"),
            args,
        };
    }
    if cfg!(windows) {
        if action == "open" || action == "browser" {
            return ActionPlan::ShellOpen(target);
        }
        return ActionPlan::Spawn {
            program: OsString::from("explorer.exe"),
            args: vec![OsString::from("/select,"), path.as_os_str().to_os_string()],
        };
    }
    ActionPlan::Spawn {
        program: OsString::from("xdg-open"),
        args: vec![if action == "reveal" {
            path.parent().unwrap_or(path).as_os_str().to_os_string()
        } else {
            target.as_os_str().to_os_string()
        }],
    }
}

/// `linked_file_action` (`server.linked_file_action`) with a ready plan: the allowlist checks first, then the executor.
///
/// `browser_url` is the address the preview origin minted for an HTML document; upstream passes the empty string
/// when the suffix is not an HTML one, which makes the 415 refusal below the answer.
pub fn action_with<E: ActionExecutor>(
    path: &Path,
    action: &str,
    browser_url: &str,
    editor: &str,
    executor: &E,
) -> Result<(), RouteError> {
    let info = routes_files::file_info(path);
    let flag = |name: &str| info.get(name).and_then(Value::as_bool).unwrap_or(false);
    match action {
        "open" => {
            if !flag("can_open") {
                return Err(RouteError::api(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "This type of file is not opened automatically. Use Show in folder or Download instead.",
                ));
            }
        }
        "preview" => {
            if !flag("can_preview") {
                return Err(RouteError::api(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Preview is available for PDFs and images on macOS.",
                ));
            }
        }
        "browser" => {
            if !flag("can_browse") || browser_url.is_empty() {
                return Err(RouteError::api(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Open in browser is available for HTML pages.",
                ));
            }
        }
        "editor" => {
            if !flag("can_edit") {
                return Err(RouteError::api(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Choose a supported editor and a text or code file.",
                ));
            }
        }
        _ => return Err(RouteError::api(StatusCode::BAD_REQUEST, "Unknown file action.")),
    }
    run_file_command_with(path, action, browser_url, editor, executor)
}

/// `run_file_command` (`server.run_file_command`, 0.2.1): run one already validated action or a bare
/// `reveal`. Explorer returns 1 whether or not the window opened, so a non-zero exit from `reveal` on Windows
/// is not an error; every other action and platform treats it as one.
pub fn run_file_command_with<E: ActionExecutor>(
    path: &Path,
    action: &str,
    browser_url: &str,
    editor: &str,
    executor: &E,
) -> Result<(), RouteError> {
    // 0.2.2: the launcher itself accepts only configured editors, whoever calls it.
    if action == "editor" && editor_entry(editor).is_none() {
        return Err(RouteError::api(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Choose a supported editor and a text or code file.",
        ));
    }
    let plan = plan_action(action, path, browser_url, editor);
    match executor.run(&plan) {
        Ok(None) | Ok(Some(0)) => Ok(()),
        Ok(Some(_)) if cfg!(windows) && action == "reveal" => Ok(()),
        Ok(Some(_)) => Err(RouteError::api(
            StatusCode::CONFLICT,
            "The system could not open this file. Check that a suitable application is installed.",
        )),
        // The source gives both the same sentence (`server.run_file_command`), but they are different failures: a
        // timeout is a program that started and never answered, an `OSError` one that never started.
        Err(ActionFailure::Timeout) | Err(ActionFailure::Io(_)) => Err(RouteError::api(
            StatusCode::CONFLICT,
            "The system could not open this file. Use Download or Copy path instead.",
        )),
    }
}

/// `run_file_command` with the real system executor.
pub fn run_file_command(path: &Path, action: &str, browser_url: &str, editor: &str) -> Result<(), RouteError> {
    run_file_command_with(path, action, browser_url, editor, &SystemExecutor)
}

/// `linked_file_action` with the real system executor and no browser address (`server.linked_file_action`'s defaults).
pub fn linked_file_action(path: &Path, action: &str) -> Result<(), RouteError> {
    action_with(path, action, "", "code", &SystemExecutor)
}

// ---- modelicons.py ---------------------------------------------------------------------------------------------

/// `modelicons.index()`: the bundled index, read once, with a missing or broken file falling back to empty — the
/// source's `except (OSError, ValueError): {}` (`modelicons.index`). Skips only when there are no icons.
#[derive(Debug, Default)]
pub struct ModelIcons {
    icons: BTreeSet<String>,
    /// The bundled artwork itself: `svg[slug]` is the file body (`modelicons.svg`, `modelicons.index`).
    svg: HashMap<String, String>,
    models: HashMap<String, String>,
    families: HashMap<String, String>,
    family_of: HashMap<String, String>,
    heads: HashSet<String>,
}

impl ModelIcons {
    /// Parse the bundled document; a failure is the same empty index `modelicons.index()` falls back to.
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str::<Value>(text)
            .map(|value| Self::from_value(&value))
            .unwrap_or_default()
    }

    fn from_value(value: &Value) -> Self {
        let icons = value
            .get("icons")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let heads = value
            .get("heads")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        Self {
            icons,
            svg: string_map(value.get("svg")),
            models: string_map(value.get("models")),
            families: string_map(value.get("families")),
            family_of: string_map(value.get("family_of")),
            heads,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.icons.is_empty()
    }

    /// `modelicons.svg(slug)` (`modelicons.svg`): the bundled body, for a slug that looks like one.
    pub fn svg(&self, slug: &str) -> Option<&str> {
        if !valid_slug(slug) {
            return None;
        }
        self.svg.get(slug).map(String::as_str)
    }
}

/// `SLUG = re.compile(r"^[a-z0-9][a-z0-9-]{0,60}$")` (`modelicons.SLUG`).
fn valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.is_empty() || bytes.len() > 61 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// `GET /api/model-icons/{name}.svg` (`server.Handler.allowed`): the artwork, as an image and nothing else.
pub async fn g_model_icon(
    _: crate::http::auth::AllowedGet,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<Response, RouteError> {
    let Some(slug) = name.strip_suffix(".svg") else {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "Not found."));
    };
    let Some(body) = icons_index().svg(slug) else {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "No such icon."));
    };
    // A fetched SVG is shown as an image only; were it opened, it runs nothing (`server.Hub.sign_in.opened`).
    // Go through `reply` so the two `Cache-Control` values keep the source's order — `no-store` first, then
    // `max-age=604800` — and the always-on `Referrer-Policy` / `X-Content-Type-Options` are present too.
    Ok(crate::http::reply::reply(
        StatusCode::OK,
        axum::body::Bytes::from(body.as_bytes().to_vec()),
        "image/svg+xml",
        &[
            ("Cache-Control", "max-age=604800".to_string()),
            (
                "Content-Security-Policy",
                "sandbox; default-src 'none'; style-src 'unsafe-inline'".to_string(),
            ),
        ],
        false,
    ))
}

fn string_map(value: Option<&Value>) -> HashMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// The process-wide index, loaded once from the first candidate that parses.
pub fn icons_index() -> &'static ModelIcons {
    static INDEX: OnceLock<ModelIcons> = OnceLock::new();
    INDEX.get_or_init(|| {
        for path in candidate_paths() {
            if let Ok(text) = freehand_core::fsutil::read_text(&path) {
                let index = ModelIcons::from_json(&text);
                if !index.is_empty() {
                    return index;
                }
            }
        }
        // The bundled index is always present in the binary: an installed service has no source checkout beside it.
        let bundled = ModelIcons::from_json(include_str!("../../data/model-icons.json"));
        if !bundled.is_empty() {
            return bundled;
        }
        eprintln!("freehand-server: no model-icons.json found; model icons will be empty (set FREEHAND_MODEL_ICONS).");
        ModelIcons::default()
    })
}

/// Where the bundled index may be. The resource is a build artefact of this checkout's sidecar build, so a
/// deployed binary is expected to have it beside the executable, or point `FREEHAND_MODEL_ICONS` at it.
fn candidate_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os("FREEHAND_MODEL_ICONS") {
        paths.push(PathBuf::from(path));
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(dir) = executable.parent() {
            paths.push(dir.join("model-icons.json"));
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    paths.push(manifest.join("data/model-icons.json"));
    paths.push(manifest.join("../../build/sidecar/dist/freehand/_internal/freehand/model-icons.json"));
    paths.push(manifest.join("../../../FreeHand/src/freehand/model-icons.json"));
    paths
}

/// `modelicons.norm`: lower case, words joined by `-`.
pub fn norm(name: &str) -> String {
    let mut words = Vec::new();
    let mut current = String::new();
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            current.push(character);
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words.join("-")
}

/// `modelicons.base`: the model's own name, without the gateway prefix, the `:free` suffix or the date.
pub fn base(name: &str) -> String {
    let last = name.split('/').next_back().unwrap_or("");
    let head = last.split(':').next().unwrap_or("");
    let mut value = norm(head.trim_start_matches('~'));
    while let Some(cut) = dated_cut(&value) {
        value.truncate(cut);
    }
    value
}

/// `DATED = -(\d{8}|\d{4}-\d{2}-\d{2}|\d{4}|latest|preview|free|thinking|exp)$` (`modelicons.DATED`).
fn dated_cut(name: &str) -> Option<usize> {
    for suffix in ["-latest", "-preview", "-free", "-thinking", "-exp"] {
        if name.ends_with(suffix) {
            return Some(name.len() - suffix.len());
        }
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 11 {
        let tail = &bytes[name.len() - 11..];
        if is_date_tail(tail) {
            return Some(name.len() - 11);
        }
    }
    if bytes.len() >= 9 {
        let tail = &name[name.len() - 9..];
        if tail.starts_with('-') && tail[1..].bytes().all(|byte| byte.is_ascii_digit()) {
            return Some(name.len() - 9);
        }
    }
    if bytes.len() >= 5 {
        let tail = &name[name.len() - 5..];
        if tail.starts_with('-') && tail[1..].bytes().all(|byte| byte.is_ascii_digit()) {
            return Some(name.len() - 5);
        }
    }
    None
}

fn is_date_tail(tail: &[u8]) -> bool {
    tail.len() == 11
        && tail[0] == b'-'
        && tail[1..5].iter().all(u8::is_ascii_digit)
        && tail[5] == b'-'
        && tail[6..8].iter().all(u8::is_ascii_digit)
        && tail[8] == b'-'
        && tail[9..11].iter().all(u8::is_ascii_digit)
}

/// `modelicons.icon_for`: the icon's name for a model's name, or `""` when neither source knows it.
pub fn icon_for(model: &str, data: &ModelIcons) -> String {
    if data.icons.is_empty() || model.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = model.split('/').collect();
    let hints: Vec<String> = parts[..parts.len().saturating_sub(1)]
        .iter()
        .map(|part| norm(part))
        .collect();
    let named_model = base(model);
    let words: Vec<&str> = if named_model.is_empty() {
        Vec::new()
    } else {
        named_model.split('-').collect()
    };
    let mut found_at: Option<usize> = None;
    let mut maker = String::new();
    let mut family = String::new();
    for i in 0..words.len() {
        let name = words[i..].join("-");
        if let Some(found) = data.models.get(&name) {
            found_at = Some(i);
            maker = found.clone();
            family = data.family_of.get(&name).cloned().unwrap_or_default();
            break;
        }
        let high = std::cmp::min(words.len(), i + 3);
        let mut found_family = String::new();
        for j in (i + 1..=high).rev() {
            let candidate = words[i..j].join("-");
            if data.families.contains_key(&candidate) {
                found_family = candidate;
                break;
            }
        }
        if !found_family.is_empty() {
            found_at = Some(i);
            maker = data.families.get(&found_family).cloned().unwrap_or_default();
            family = found_family;
            break;
        }
    }
    let named: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| data.heads.contains(&strip_digits(word)))
        .collect();
    let Some(found_at) = found_at else {
        // Neither source knows it (or there is no catalog): a word of the name that is a brand, then the gateway's.
        for word in named.iter().copied().chain(words.iter().copied()) {
            // `_brand(w, icons) if re.search(r"[a-z]{3}", w)`: a two-letter fragment is not a brand word.
            let got = if has_lower_run(word, 3) {
                brand_icon(word, &data.icons, false)
            } else {
                String::new()
            };
            if !got.is_empty() {
                return got;
            }
        }
        return hints
            .iter()
            .map(|hint| brand_icon(hint, &data.icons, false))
            .find(|got| !got.is_empty())
            .unwrap_or_default();
    };
    // A family's own icon (Claude's spark) before its maker's (Anthropic's); a host serving a model under its own
    // name (groq's llama) is not its maker, the family's maker is.
    let mut tries: Vec<(String, bool)> = Vec::new();
    if let Some(word) = words.get(found_at) {
        tries.push(((*word).to_string(), false));
    }
    tries.extend(named.iter().map(|word| ((*word).to_string(), false)));
    tries.push((family.split('-').next().unwrap_or("").to_string(), false));
    tries.push((data.families.get(&family).cloned().unwrap_or_default(), true));
    tries.push((maker, true));
    tries.extend(hints.iter().map(|hint| (hint.clone(), true)));
    for (word, loose) in tries {
        if has_lower_run(&word, 2) {
            let got = brand_icon(&word, &data.icons, loose);
            if !got.is_empty() {
                return got;
            }
        }
    }
    String::new()
}

/// `modelicons._brand`: the icon of a family or maker word; `loose` also accepts an icon named after the maker.
fn brand_icon(word: &str, icons: &BTreeSet<String>, loose: bool) -> String {
    let word = norm(word);
    let mut tries = vec![
        word.clone(),
        strip_digits(&word),
        word.replace('-', ""),
        word.split('-').next().unwrap_or("").to_string(),
    ];
    tries.extend(
        tries
            .iter()
            .filter(|item| item.ends_with("ai") && item.chars().count() > 4)
            .map(|item| item[..item.len() - 2].to_string())
            .collect::<Vec<_>>(),
    );
    let mut seen = HashSet::new();
    for item in tries.into_iter().filter(|item| !item.is_empty()) {
        if !seen.insert(item.clone()) {
            continue;
        }
        let colored = format!("{item}-color");
        if icons.contains(&colored) {
            return colored;
        }
        if icons.contains(&item) {
            return item;
        }
    }
    if loose && word.chars().count() >= 4 {
        let prefix = word.replace('-', "");
        if let Some(found) = icons
            .iter()
            .find(|icon| icon.starts_with(&prefix) && icon.ends_with("-color"))
        {
            return found.clone();
        }
        if let Some(found) = icons.iter().find(|icon| icon.starts_with(&prefix)) {
            return found.clone();
        }
    }
    String::new()
}

/// `re.sub(r"\d+$", "", word)`.
fn strip_digits(word: &str) -> String {
    word.trim_end_matches(|character: char| character.is_ascii_digit())
        .to_string()
}

/// `re.search(r"[a-z]{n}", word)`, which only matches ASCII letters.
fn has_lower_run(word: &str, needed: usize) -> bool {
    let mut run = 0;
    for byte in word.bytes() {
        if byte.is_ascii_lowercase() {
            run += 1;
            if run >= needed {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}
