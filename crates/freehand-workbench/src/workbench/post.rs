//! The eighteen POST actions (`workbench.Workbench.get`).
//!
//! The table is a table, in source order, because the acceptance suite pins the validation order as much as the
//! text: a helper may only look at a field after every earlier `require` has passed. Three contracts are easy to
//! get wrong and are written down where they apply:
//!
//! - `confirm is True` (`workbench.require`, workbench.Workbench._post) means a
//!   real JSON boolean. `"true"`, `1` and `"1"` do not pass (`docs/06-impl-extras.md` §4.4); `cleanup` and `purge`
//!   instead compare the string with an id, which is the other meaning of the same field name.
//! - The `git` action is a dispatcher only: every sub-operation, including its own `confirm` checks, is the shared
//!   `gitops` engine (`docs/06-impl-extras.md` §1.4.1).
//! - Runtime state that cannot be a file — the PTY table and model discovery — is a trait method, so the server can
//!   own it without this crate depending on the server (`docs/06-impl-extras.md` §0.3).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_session::lock::{acquire_ordered, LockGuard, LockKind, DEFAULT_TIMEOUTS};

use crate::export::{py_str_value, py_truthy};

use super::safe_path::SafePath;
use super::{
    all_records, config_of, endpoint, gitops, identity, inside, label, provider_defaults, read_settings,
    ui_state_patch, write_settings, ActionError, GetHost, Params, SessionCtx, ADVANCED, CONNECTION_SETTINGS,
    DEFAULT_MODELS, PROVIDER_NAMES, RUN_TIMEOUT_SECS,
};

// ---------------------------------------------------------------------------------------------------------------
// The table (`docs/06-impl-extras.md` §1.4 table B).

/// The eighteen POST actions, in source order (`workbench.Workbench.get`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostAction {
    Connection,
    ConnectionModels,
    LimitsInstall,
    State,
    Restore,
    Cleanup,
    Purge,
    EndpointKey,
    Advanced,
    Skill,
    RepairConfig,
    Scripts,
    Terminal,
    OpenFolder,
    Editor,
    SaveAs,
    Promote,
    Git,
}

/// `("connection", PostAction::Connection), …` — 18 rows, the order `handle` checks them.
pub const POST_ACTIONS: &[(&str, PostAction)] = &[
    ("connection", PostAction::Connection),
    ("connection-models", PostAction::ConnectionModels),
    ("limits-install", PostAction::LimitsInstall),
    ("state", PostAction::State),
    ("restore", PostAction::Restore),
    ("cleanup", PostAction::Cleanup),
    ("purge", PostAction::Purge),
    ("endpoint-key", PostAction::EndpointKey),
    ("advanced", PostAction::Advanced),
    ("skill", PostAction::Skill),
    ("repair-config", PostAction::RepairConfig),
    ("scripts", PostAction::Scripts),
    ("terminal", PostAction::Terminal),
    ("open-folder", PostAction::OpenFolder),
    ("editor", PostAction::Editor),
    ("save-as", PostAction::SaveAs),
    ("promote", PostAction::Promote),
    ("git", PostAction::Git),
];

/// `len(POST_ACTIONS)`; the acceptance suite quotes it rather than counting in three places.
pub const POST_ACTION_COUNT: usize = 18;

/// The six actions Python runs without the workbench lock (`workbench.Workbench`). `restore` and the rest are
/// serialised upstream; the server keeps one `Workbench` value, so this table is the contract it consults.
pub fn is_unguarded(action: PostAction) -> bool {
    matches!(
        action,
        PostAction::State
            | PostAction::EndpointKey
            | PostAction::Advanced
            | PostAction::Connection
            | PostAction::ConnectionModels
            | PostAction::LimitsInstall
    )
}

/// The runtime half of the workbench that is not a file: the terminal table and model discovery. `freehand-server`
/// implements these over its `Hub`; the tests here implement them with a recorder.
pub trait PostHost: GetHost {
    fn run_command(&self, cwd: &Path, argv: &[String], timeout: Duration) -> Result<String, ActionError> {
        super::run(cwd, argv, timeout)
    }

    /// Open a folder in the desktop's file manager (`workbench.Workbench._post`).
    ///
    /// A host implements this instead of going through [`PostHost::run_command`] because the opener must not be
    /// waited on: `explorer.exe` reports exit code 1 even when it opened the folder, so a command runner that treats a
    /// non-zero status as failure would report a false error on Windows.
    fn shell_open(&self, path: &Path) -> Result<(), ActionError> {
        freehand_core::win::shell_open(path).map_err(|error| ActionError {
            status: 409,
            message: format!("Could not open {}. {error}", path.display()),
            code: "workbench",
        })
    }

    fn terminal_count(&self) -> usize {
        0
    }

    fn terminal_start(&self, _cwd: &Path, _owner: &str, _command: Option<&str>, _name: &str) -> Value {
        Value::Null
    }

    fn terminal_owner(&self, _id: &str) -> Option<String> {
        None
    }

    fn terminal_input(&self, _id: &str, _text: &str) {}

    fn terminal_resize(&self, _id: &str, _rows: i64, _cols: i64) {}

    fn terminal_close(&self, _id: &str) {}

    /// `connections.models` through the runtime's provider client. Third-party errors may contain secrets, so only
    /// the fixed 502 sentence leaves (`connections.models`, `docs/06-impl-extras.md` §3.1 P2).
    fn models(&self, _cwd: &Path, _config: &Map<String, Value>) -> Result<(Vec<Value>, Value), ActionError> {
        Err(ActionError {
            status: 502,
            message: "Could not load models. Check the endpoint, credentials and network. This service may not \
                      support model discovery; a model ID can still be entered manually."
                .to_string(),
            code: "workbench",
        })
    }
}

/// Dispatch one POST action. An unknown action is a 404 from the table (`workbench.Workbench._post`), after the body has been
/// parsed, so the envelope is `code:"workbench"` and not the router's.
pub fn handle<H: PostHost + ?Sized>(host: &H, action: &str, params: &Params) -> Result<Value, ActionError> {
    let Some((_name, chosen)) = POST_ACTIONS.iter().find(|(name, _)| *name == action) else {
        return Err(ActionError::not_found("Not found."));
    };
    match chosen {
        PostAction::Connection => connection(host, params),
        PostAction::ConnectionModels => connection_models(host, params),
        PostAction::LimitsInstall => limits_install(host, params),
        PostAction::State => state(host, params),
        PostAction::Restore => restore(host, params),
        PostAction::Cleanup => cleanup(host, params),
        PostAction::Purge => purge(host, params),
        PostAction::EndpointKey => endpoint_key(host, params),
        PostAction::Advanced => advanced(host, params),
        PostAction::Skill => skill(host, params),
        PostAction::RepairConfig => repair_config(host, params),
        PostAction::Scripts => scripts(host, params),
        PostAction::Terminal => terminal(host, params),
        PostAction::OpenFolder => open_folder(host, params),
        PostAction::Editor => editor(host, params),
        PostAction::SaveAs | PostAction::Promote => save_as(host, params, *chosen == PostAction::Promote),
        PostAction::Git => git(host, params),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// `context()` / `place()` (`workbench.Workbench.context`), repeated here because `get.rs` keeps its copies private.

fn context<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<SessionCtx, ActionError> {
    let Some(sid) = params
        .body
        .get("session")
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty())
    else {
        return Err(ActionError {
            status: 409,
            message: "Open or create a conversation first.".to_string(),
            code: "workbench",
        });
    };
    let ctx = host
        .context(sid)
        .ok_or_else(|| ActionError::api(404, "No such session."))?;
    if !ctx.cwd.is_dir() {
        return Err(ActionError {
            status: 409,
            message: "The working folder is missing. Restore it or start a conversation in another folder.".to_string(),
            code: "workbench",
        });
    }
    Ok(ctx)
}

fn place<H: GetHost + ?Sized>(
    host: &H,
    params: &Params,
) -> Result<(Option<SessionCtx>, PathBuf, Option<String>), ActionError> {
    if let Some(sid) = params
        .body
        .get("session")
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty())
    {
        let ctx = host
            .context(sid)
            .ok_or_else(|| ActionError::api(404, "No such session."))?;
        if !ctx.cwd.is_dir() {
            return Err(ActionError {
                status: 409,
                message: "The working folder is missing. Restore it or start a conversation in another folder."
                    .to_string(),
                code: "workbench",
            });
        }
        return Ok((Some(ctx.clone()), ctx.cwd.clone(), ctx.project.clone()));
    }
    let Some(raw) = params
        .body
        .get("folder")
        .and_then(Value::as_str)
        .filter(|folder| !folder.is_empty())
    else {
        return Err(ActionError {
            status: 409,
            message: "Choose a project first.".to_string(),
            code: "workbench",
        });
    };
    let folder = SafePath::resolve(Path::new(&expand_user(raw)));
    let listed = host.projects();
    if !listed.iter().any(|path| SafePath::resolve(path) == folder) || !folder.as_path().is_dir() {
        return Err(ActionError::not_found("That folder is not a project of the sidebar."));
    }
    let project = folder.as_path().to_string_lossy().into_owned();
    Ok((None, folder.into_path_buf(), Some(project)))
}

/// `Path.expanduser()` for the destination rule (`workbench.Workbench.place`): only a leading `~` is home.
fn expand_user(raw: &str) -> String {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
        if let Some(home) = home {
            let rest = raw.trim_start_matches('~').trim_start_matches(['/', '\\']);
            return PathBuf::from(home).join(rest).to_string_lossy().into_owned();
        }
    }
    raw.to_string()
}

fn py_bad(message: impl Into<String>) -> ActionError {
    ActionError::bad(message)
}

fn unexpected_io(error: std::io::Error) -> ActionError {
    ActionError::unexpected(error)
}

// ---------------------------------------------------------------------------------------------------------------
// P3 `state` (`workbench.Workbench.get`).

fn state<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    ui_state_patch(
        &host.home(),
        params.body.get("changes"),
        params.body.get("client"),
        params.body.get("seq"),
    )?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P4 `restore`, P5 `cleanup`, P6 `purge` (`workbench.Workbench.get`).

fn valid_entry(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn body_string_or_empty(params: &Params, key: &str) -> Result<String, ActionError> {
    match params.body.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(py_bad("Invalid path.")),
    }
}

fn restore<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = match params.body.get("id") {
        Some(Value::String(text)) if valid_entry(text) => text.clone(),
        _ => return Err(py_bad("Invalid trash entry.")),
    };
    let home = host.home();
    let source = inside(&home.join("trash"), &name, true)?;
    if !source.is_dir() || !source.join("session.json").is_file() {
        return Err(py_bad("Not a session."));
    }
    let target = home.join("sessions").join(&name);
    if target.exists() {
        return Err(ActionError::conflict(
            "A session already has this name; nothing was overwritten.",
        ));
    }
    std::fs::create_dir_all(home.join("sessions")).map_err(unexpected_io)?;
    move_path(&source, &target)?;
    Ok(json!({"id": name}))
}

fn cleanup<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let home = host.home();
    let root = home.join("workspaces");
    let raw = body_string_or_empty(params, "id")?;
    let path = inside(&root, &raw, true)?;
    if SafePath::resolve(&path).parent() != Some(SafePath::resolve(&root)) || !path.is_dir() {
        return Err(py_bad("Select a workspace."));
    }
    let confirmed = matches!(params.body.get("confirm"), Some(Value::String(text)) if *text == path_name(&path));
    if !confirmed {
        return Err(py_bad("Type the workspace ID to confirm removal."));
    }
    let references = records_for(&home, &path);
    if !references.is_empty() {
        return Err(ActionError::conflict(
            "This workspace is still owned by sessions (including Trash). Restore or remove them first.",
        ));
    }
    gitops::idle_folder(host, &path, true)?;
    // By its own name under the folder, not the resolved path: a link there is removed, never followed.
    let target = root.join(path_name(&path));
    freehand_core::safepath::remove(&root, &target).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

fn purge<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = match params.body.get("id") {
        Some(Value::String(text)) if valid_entry(text) => text.clone(),
        _ => return Err(py_bad("Invalid trash entry.")),
    };
    let confirmed = matches!(params.body.get("confirm"), Some(Value::String(text)) if *text == name);
    if !confirmed {
        return Err(py_bad("Type the session ID to permanently delete it."));
    }
    let trash = host.home().join("trash");
    let path = inside(&trash, &name, true)?;
    if !path.join("session.json").is_file() {
        return Err(py_bad("Not a session."));
    }
    let entry = trash.join(&name);
    if std::fs::symlink_metadata(&entry)
        .map(|meta| freehand_core::safepath::is_link(&meta))
        .unwrap_or(false)
    {
        return Err(py_bad("Not a session."));
    }
    freehand_core::safepath::remove(&trash, &entry).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

fn path_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn records_for(home: &Path, folder: &Path) -> Vec<Value> {
    let wanted = SafePath::resolve(folder);
    let mut found = all_records(home, false);
    found.extend(all_records(home, true));
    found
        .into_iter()
        .filter(|record| {
            record
                .get("cwd")
                .and_then(Value::as_str)
                .map(|cwd| SafePath::resolve(Path::new(cwd)) == wanted)
                .unwrap_or(false)
        })
        .collect()
}

/// `shutil.move` for a directory on the same volume: rename, falling back to copy-and-remove across volumes.
fn move_path(source: &Path, target: &Path) -> Result<(), ActionError> {
    match std::fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_tree(source, target, false)?;
            match std::fs::remove_dir_all(source) {
                Ok(()) => Ok(()),
                Err(error) => {
                    // Roll the copy back so a retry is not refused with "destination exists" (X E9).
                    let _ = std::fs::remove_dir_all(target);
                    Err(unexpected_io(error))
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// P7 `endpoint-key` (`workbench.endpoint`).

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_uppercase() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_') && name.chars().count() <= 101
}

fn endpoint_key<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = match params.body.get("name") {
        Some(Value::String(text)) if valid_env_name(text) => text.clone(),
        _ => {
            return Err(py_bad(
                "Use an uppercase environment-variable name, such as CUSTOM_API_KEY.",
            ))
        }
    };
    let key = match params.body.get("key") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(text)) if !text.trim().is_empty() && text.trim().chars().count() <= 20_000 => {
            Some(text.trim().to_string())
        }
        _ => return Err(py_bad("Invalid API key.")),
    };
    set_api_key(&host.home(), &name, key.as_deref())?;
    Ok(json!({"ok": true}))
}

fn auth_file(home: &Path) -> Result<Map<String, Value>, ActionError> {
    let path = home.join("auth.json");
    let mut value = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .map_err(|error| ActionError::unexpected(format!("{}: {error}", path.display())))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(ActionError::unexpected(format!("{}: {error}", path.display()))),
    };
    freehand_core::secrets::reveal_document(&mut value);
    if freehand_core::secrets::has_unrevealed_secrets(&value) {
        return Err(ActionError::unexpected(format!(
            "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
            path.display()
        )));
    }
    let mut data = match value {
        Value::Object(map) => map,
        other => {
            return Err(ActionError::unexpected(format!(
                "auth.json must be an object, not {other}"
            )))
        }
    };
    data.entry("active".to_string()).or_insert(Value::Null);
    data.entry("accounts".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    Ok(data)
}

/// `auth.Store.set_api_key`: save or remove one key under `auth.lock`, `indent=1`, `0600`.
fn set_api_key(home: &Path, name: &str, value: Option<&str>) -> Result<(), ActionError> {
    let _guard = lock_file(&home.join("auth.lock"), LockKind::Custom("auth.lock"))?;
    let mut data = auth_file(home)?;
    let mut keys = match data.get("api_keys") {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    if value.is_none() && !keys.contains_key(name) {
        return Ok(());
    }
    match value {
        Some(key) => {
            keys.insert(name.to_string(), Value::String(key.to_string()));
        }
        None => {
            keys.remove(name);
        }
    }
    data.insert("api_keys".to_string(), Value::Object(keys));
    let path = home.join("auth.json");
    let mut stored = Value::Object(data);
    freehand_core::secrets::protect_for_save(&mut stored, Some(&path)).map_err(ActionError::unexpected)?;
    write_private(&path, &freehand_session::store::py_dumps_indent_ascii(&stored))
}

/// `session._settings_lock`: `config.lock` serialises the read-modify-write.
///
/// The credential write (`auth.lock`) shares the helper but is a [`LockKind::Custom`] carrier, so the kind is
/// passed in: it decides both the global acquisition order and the name in a violation report.
fn lock_file(path: &Path, kind: LockKind) -> Result<LockGuard, ActionError> {
    acquire_ordered(kind, path, DEFAULT_TIMEOUTS)
        .map_err(|error| ActionError::unexpected(format!("{}: {error}", path.display())))
}

fn write_private(path: &Path, text: &str) -> Result<(), ActionError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(unexpected_io)?;
    }
    // Atomic (X E18): unique temp + fsync + rename; the file mode is tightened on the destination afterwards.
    freehand_core::fsutil::write_atomic_unique(path, text.as_bytes()).map_err(unexpected_io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// P8 `advanced` (`workbench.Workbench.post`).

fn advanced<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let values = match params.body.get("values") {
        Some(Value::Object(map)) => map.clone(),
        _ => return Err(py_bad("Unknown advanced setting.")),
    };
    if values.keys().any(|key| !ADVANCED.contains(&key.as_str())) {
        return Err(py_bad("Unknown advanced setting."));
    }
    if serde_json::to_string(&Value::Object(values.clone()))
        .map(|text| text.len())
        .unwrap_or(usize::MAX)
        > 100_000
    {
        return Err(py_bad("Settings are too large."));
    }
    validate_advanced(&values)?;
    let home = host.home();
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let mut settings = read_settings(&home).map_err(ActionError::refused)?;
    for (key, value) in &values {
        if value.is_null() {
            settings.remove(key);
        } else {
            settings.insert(key.clone(), value.clone());
        }
    }
    validate_chatgpt_endpoint(&settings)?;
    sync_connection(&mut settings);
    write_settings(&home, &settings).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

fn validate_advanced(values: &Map<String, Value>) -> Result<(), ActionError> {
    for (key, value) in values {
        if value.is_null() {
            continue;
        }
        match key.as_str() {
            // The compaction validator lives in the runtime; a value that reaches here has already been serialised
            // through the page, and the runtime re-validates it when it compacts.
            "compaction" => {}
            "api_base" => {
                endpoint(value)?;
            }
            "gateway" => {
                let Some(gateway) = value.as_object() else {
                    return Err(py_bad(
                        "Gateway uses api_base, api_key_env, accounts and optional anthropic_api_base.",
                    ));
                };
                if gateway
                    .keys()
                    .any(|key| !["api_base", "api_key_env", "accounts", "anthropic_api_base"].contains(&key.as_str()))
                {
                    return Err(py_bad(
                        "Gateway uses api_base, api_key_env, accounts and optional anthropic_api_base.",
                    ));
                }
                endpoint(gateway.get("api_base").unwrap_or(&Value::Null))?;
                if let Some(base) = gateway.get("anthropic_api_base") {
                    endpoint(base)?;
                }
                let accounts = gateway.get("accounts").cloned().unwrap_or_else(|| json!({}));
                let valid = accounts
                    .as_object()
                    .map(|map| map.len() <= 100 && map.iter().all(|(key, value)| !key.is_empty() && value.is_string()))
                    .unwrap_or(false);
                if !valid {
                    return Err(py_bad("Gateway accounts must map model prefixes to account names."));
                }
                let key_env = match gateway.get("api_key_env") {
                    None => "OPENAI_API_KEY".to_string(),
                    Some(Value::String(text)) => text.clone(),
                    Some(_) => String::new(),
                };
                if !valid_identifier(&key_env) {
                    return Err(py_bad("Choose the environment variable containing the gateway key."));
                }
            }
            "provider" => {
                // `providers.PROVIDERS` (`workbench.py`): 0.1.3 adds Copilot.
                if !PROVIDER_NAMES.iter().any(|name| Some(*name) == value.as_str()) {
                    return Err(py_bad("Unknown provider."));
                }
            }
            "auth" => {
                // 0.1.3 adds `google` for Vertex AI.
                if !matches!(value.as_str(), Some("auto" | "chatgpt" | "api_key" | "google" | "none")) {
                    return Err(py_bad("Unknown authentication method."));
                }
            }
            "api_key_env" => {
                let text = value.as_str().unwrap_or_default();
                if !valid_identifier(text) {
                    return Err(py_bad("Choose the environment variable containing the API key."));
                }
            }
            "service_tier" => {
                let valid = value.as_str().is_some_and(|tier| {
                    !tier.is_empty() && tier.chars().count() <= 100 && !tier.chars().any(char::is_whitespace)
                });
                if !valid {
                    return Err(py_bad(
                        "Service tier must be a nonempty name, or null to leave it unspecified.",
                    ));
                }
            }
            "context_window" | "max_output_tokens" => {
                let valid = value
                    .as_i64()
                    .filter(|number| (1..=100_000_000).contains(number))
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("Invalid {key} token limit.")));
                }
            }
            "image_max_bytes" => {
                let valid = value
                    .as_i64()
                    .filter(|number| {
                        (freehand_core::attachments::OUTPUT_MIN as i64..=freehand_core::attachments::OUTPUT_MAX as i64)
                            .contains(number)
                    })
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad("Invalid image byte limit."));
                }
            }
            "model_options" => {
                let Some(options) = value.as_object().filter(|map| map.len() <= 200) else {
                    return Err(py_bad("Model options must be an object of model IDs."));
                };
                for (model, options) in options {
                    let allowed = [
                        "context_window",
                        "max_output_tokens",
                        "image_max_bytes",
                        "reasoning_effort",
                        "request_extra",
                        "service_tier",
                    ];
                    let valid = !model.is_empty()
                        && model.chars().count() <= 1000
                        && options
                            .as_object()
                            .map(|map| map.keys().all(|key| allowed.contains(&key.as_str())))
                            .unwrap_or(false);
                    if !valid {
                        return Err(py_bad("Invalid model options."));
                    }
                    if let Value::Object(map) = options {
                        validate_advanced(map)?;
                    }
                }
            }
            "request_extra" | "shell_environment_policy" => {
                if !value.is_object() {
                    return Err(py_bad(format!("{key} must be a JSON object.")));
                }
            }
            "bash_timeout_s" | "retry_budget_s" => {
                let valid = value
                    .as_f64()
                    .filter(|number| (1.0..=86_400.0).contains(number))
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("{key} must be 1–86400 seconds.")));
                }
            }
            "request_max_retries" | "stream_max_retries" => {
                let valid = value.as_i64().filter(|number| (0..=100).contains(number)).is_some() && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("{key} must be 0–100 retries.")));
                }
            }
            "stream_idle_timeout_ms" => {
                let valid = value
                    .as_i64()
                    .filter(|number| (1..=86_400_000).contains(number))
                    .is_some()
                    && !value.is_boolean();
                if !valid {
                    return Err(py_bad(format!("{key} must be 1–86400000 milliseconds.")));
                }
            }
            "unbounded_connection_retries" => {
                if !value.is_boolean() {
                    return Err(py_bad(format!("{key} must be true or false.")));
                }
            }
            _ => {
                let valid = value.as_str().map(|text| text.chars().count() <= 1000).unwrap_or(false);
                if !valid {
                    return Err(py_bad(format!("Invalid {key}.")));
                }
            }
        }
    }
    Ok(())
}

/// A ChatGPT plan token is only ever sent to OpenAI's own Responses endpoint. The advanced form writes `provider`,
/// `auth` and `api_base` independently, so validating each field in isolation is not enough: the combination must be
/// checked after the merge (before it is persisted into settings and copied into new sessions).
fn validate_chatgpt_endpoint(settings: &Map<String, Value>) -> Result<(), ActionError> {
    const OFFICIAL: &str = "https://api.openai.com/v1";
    let provider = settings
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses");
    let auth = settings
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    if provider != "openai-responses" || auth != "chatgpt" {
        return Ok(());
    }
    let base = settings
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(OFFICIAL)
        .trim_end_matches('/');
    if base != OFFICIAL.trim_end_matches('/') {
        return Err(py_bad(
            "ChatGPT sign-in (auth \"chatgpt\") can only use https://api.openai.com/v1; choose another auth mode for a custom endpoint.",
        ));
    }
    Ok(())
}

fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

// ---------------------------------------------------------------------------------------------------------------
// P9 `skill` (`workbench.Workbench._post`).

fn skill<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = params.body.get("name").and_then(Value::as_str).unwrap_or_default();
    let allowed = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-');
    let valid_name = !name.is_empty()
        && name.chars().count() <= 81
        && name
            .chars()
            .next()
            .map(|first| first.is_ascii_alphanumeric())
            .unwrap_or(false)
        && name.chars().all(allowed);
    if !valid_name {
        return Err(py_bad(
            "Use letters, numbers, dots, underscores or dashes for the skill name.",
        ));
    }
    let home = host.home();
    let root = home.join("skills");
    let path = inside(&root, name, false)?;
    if SafePath::resolve(&path).parent() != Some(SafePath::resolve(&root)) || path.is_symlink() {
        return Err(py_bad("Invalid skill folder."));
    }
    let target = path.join("SKILL.md");
    if target.is_symlink() {
        return Err(py_bad("A linked skill cannot be edited here."));
    }
    if py_truthy(params.body.get("remove")) {
        if !params.is_true("confirm") {
            return Err(py_bad("Confirm removal."));
        }
        std::fs::remove_file(&target).map_err(unexpected_io)?;
        return Ok(json!({"ok": true}));
    }
    let text = match params.body.get("text") {
        Some(Value::String(text)) if !text.is_empty() && text.len() <= 1_000_000 => text,
        _ => return Err(py_bad("Skill text is empty or too large.")),
    };
    if target.exists() && !params.is_true("replace") {
        return Err(ActionError::conflict("This skill exists. Confirm replacement."));
    }
    std::fs::create_dir_all(&path).map_err(unexpected_io)?;
    let temp = path.join(".SKILL.md.tmp");
    std::fs::write(&temp, text).map_err(unexpected_io)?;
    std::fs::rename(&temp, &target).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P10 `repair-config` (`workbench.Workbench._post`).

fn repair_config<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let home = host.home();
    if !params.is_true("confirm") || read_settings(&home).is_ok() {
        return Err(py_bad("Only an invalid config can be reset here."));
    }
    let path = home.join("config.json");
    let backup = home.join(format!("config.recovery-{}.json", now_ns()));
    std::fs::rename(&path, &backup).map_err(unexpected_io)?;
    write_settings(&home, &Map::new()).map_err(unexpected_io)?;
    Ok(json!({"backup": backup.to_string_lossy()}))
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------------------------
// P11 `scripts` (`workbench.scripts`).

fn scripts<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let (_session, _cwd, project) = place(host, params)?;
    let Some(project) = project else {
        return Err(ActionError::conflict(
            "Project scripts belong to a project; this conversation has none.",
        ));
    };
    let items = save_scripts(&host.home(), &project, params.body.get("items"))?;
    Ok(json!({"items": items, "project": project}))
}

fn python_str_or_empty(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(value) if !py_truthy(Some(value)) => String::new(),
        Some(value) => py_str_value(value),
    }
}

fn save_scripts(home: &Path, project: &str, items: Option<&Value>) -> Result<Vec<Value>, ActionError> {
    let list = match items {
        Some(Value::Array(list)) if list.len() <= 30 => list,
        _ => return Err(py_bad("Save up to 30 scripts.")),
    };
    let mut clean = Vec::with_capacity(list.len());
    for item in list {
        let Some(item) = item.as_object() else {
            return Err(py_bad("Invalid script."));
        };
        let name = python_str_or_empty(item.get("name")).trim().to_string();
        let command = python_str_or_empty(item.get("command")).trim().to_string();
        let valid = !name.is_empty()
            && !command.is_empty()
            && name.chars().count() <= 60
            && command.chars().count() <= 4000
            && !command.contains('\n');
        if !valid {
            return Err(py_bad(
                "Each script needs a name (up to 60 characters) and one command line.",
            ));
        }
        clean.push(json!({
            "name": name,
            "command": command,
            "setup": py_truthy(item.get("setup")),
        }));
    }
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let mut settings = read_settings(home).map_err(ActionError::refused)?;
    let mut saved = match settings.get("project_scripts") {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    if clean.is_empty() {
        saved.remove(project);
    } else {
        saved.insert(project.to_string(), Value::Array(clean.clone()));
    }
    settings.insert("project_scripts".to_string(), Value::Object(saved));
    sync_connection(&mut settings);
    write_settings(home, &settings).map_err(unexpected_io)?;
    Ok(clean)
}

// ---------------------------------------------------------------------------------------------------------------
// P12 `terminal` (`workbench.save_scripts`).

// H-1（2026-12-24）：终端动作的门统一放在 workbench 动作层（覆盖 `/api/workbench/terminal` 与
// `/api/workbench/%74erminal` 等所有路由形态），而不只在路由层。

fn approval_for<H: PostHost + ?Sized>(host: &H) -> Result<(bool, String, Vec<String>), ActionError> {
    let path = host.home().join("extras.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((false, "deny".to_string(), Vec::new()))
        }
        Err(error) => {
            return Err(ActionError {
                status: 409,
                message: format!("extras.json cannot be read ({error})"),
                code: "workbench",
            })
        }
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| ActionError {
        status: 409,
        message: format!("extras.json is not valid JSON ({error})"),
        code: "workbench",
    })?;
    let approval = value.get("approval");
    let enabled = approval
        .and_then(|item| item.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = approval
        .and_then(|item| item.get("mode"))
        .and_then(Value::as_str)
        .unwrap_or("deny")
        .to_string();
    if enabled && !matches!(mode.as_str(), "deny" | "ask" | "yolo" | "off") {
        return Err(ActionError {
            status: 409,
            message: format!(
                "extras.json has an unknown approval.mode `{mode}`; refusing to run commands without a known gate mode"
            ),
            code: "workbench",
        });
    }
    let extra_patterns = approval
        .and_then(|item| item.get("extra_patterns"))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    Ok((enabled, mode, extra_patterns))
}

fn gate_refusal<H: PostHost + ?Sized>(host: &H, command: &str) -> Result<Option<String>, ActionError> {
    let (enabled, mode, extra_patterns) = approval_for(host)?;
    let yolo = std::env::var("FREEHAND_EXTRAS_YOLO")
        .map(|value| value == "1")
        .unwrap_or(false);
    Ok(freehand_core::gate::refusal_without_confirm(
        enabled,
        &mode,
        &extra_patterns,
        command,
        yolo,
    ))
}

fn terminal_pending() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static PENDING: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        std::sync::OnceLock::new();
    PENDING.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn fold_terminal_input(pending: &str, text: &str) -> (String, Vec<String>) {
    let mut current: Vec<char> = pending.chars().collect();
    let mut done = Vec::new();
    for ch in text.chars() {
        match ch {
            '\r' | '\n' => {
                done.push(current.iter().collect::<String>());
                current.clear();
            }
            '\u{7f}' | '\u{8}' => {
                current.pop();
            }
            '\u{3}' | '\u{15}' => current.clear(),
            ch if ch.is_control() => current.clear(),
            ch => current.push(ch),
        }
    }
    (current.into_iter().collect(), done)
}

fn check_terminal_input<H: PostHost + ?Sized>(host: &H, id: &str, text: &str) -> Result<(), ActionError> {
    let mut pending = terminal_pending().lock().unwrap_or_else(|error| error.into_inner());
    let previous = pending.remove(id).unwrap_or_default();
    let (rest, lines) = fold_terminal_input(&previous, text);
    let mut refusal = None;
    for line in &lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(reason) = gate_refusal(host, line)? {
            refusal = Some(reason);
            break;
        }
    }
    if refusal.is_none() && !rest.is_empty() {
        pending.insert(id.to_string(), rest);
    }
    if let Some(reason) = refusal {
        return Err(ActionError {
            status: 403,
            message: format!("The approval gate refused this command ({reason}); it was not sent to the terminal."),
            code: "workbench",
        });
    }
    Ok(())
}

fn terminal<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let operation = params.body.get("action").and_then(Value::as_str).unwrap_or_default();
    if operation == "start" {
        if host.terminal_count() >= 12 {
            return Err(ActionError::conflict(
                "Close a terminal before opening another (maximum 12).",
            ));
        }
        let command = match params.body.get("command") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if text.chars().count() <= 4000 => Some(text.as_str()),
            _ => return Err(py_bad("A script is one command line of up to 4000 characters.")),
        };
        if let Some(cmd) = command {
            if let Some(reason) = gate_refusal(host, cmd)? {
                return Err(ActionError {
                    status: 403,
                    message: format!("The approval gate refused this command ({reason}); rerun with `freehand-rs --yolo ...` if it is intended."),
                    code: "workbench",
                });
            }
        }
        let name = match params.body.get("name") {
            Some(Value::String(text)) => text.chars().take(60).collect::<String>(),
            _ => String::new(),
        };
        let owner = ctx
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let started = host.terminal_start(&ctx.cwd, &owner, command, &name);
        if started.is_null() {
            // `Terminal(cwd, owner)` raising (`terminals.Terminal`) is a `ValueError` the server turns into a 400
            // with the workbench envelope (`server.Handler.get`).
            return Err(ActionError {
                status: 400,
                message: "The terminal could not be started.".to_string(),
                code: "workbench",
            });
        }
        return Ok(started);
    }
    let id = params.body.get("id").map(py_str_value).unwrap_or_default();
    let owner = ctx
        .dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if operation == "input" {
        if let Some(text) = params.body.get("text").and_then(Value::as_str) {
            check_terminal_input(host, &id, text)?;
        }
    }
    if host.terminal_owner(&id).as_deref() != Some(owner.as_str()) {
        return Err(ActionError::not_found("No such terminal in this session."));
    }
    match operation {
        "input" => {
            let Some(text) = params.body.get("text").and_then(Value::as_str) else {
                return Err(py_bad("Terminal input must be text."));
            };
            host.terminal_input(&id, text);
        }
        "resize" => {
            let rows = int_or(params.body.get("rows"), 30)?;
            let cols = int_or(params.body.get("cols"), 100)?;
            // `terminals.Terminal.resize` clamps a real size; a non-positive one is a page that has not laid out yet and is
            // refused here instead of becoming a 2x10 terminal.
            if rows <= 0 || cols <= 0 {
                return Err(py_bad("Invalid terminal size."));
            }
            host.terminal_resize(&id, rows, cols);
        }
        "close" => host.terminal_close(&id),
        _ => return Err(py_bad("Unknown terminal operation.")),
    }
    Ok(json!({"ok": true}))
}

/// Python `int(data.get(key, default))`. A missing or null value takes the default; a string is parsed.
fn int_or(value: Option<&Value>, default: i64) -> Result<i64, ActionError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(flag)) => Ok(i64::from(*flag)),
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value.trunc() as i64))
            .ok_or_else(|| py_bad("Invalid number.")),
        Some(Value::String(text)) => text.trim().parse().map_err(|_| py_bad("Invalid number.")),
        Some(_) => Err(py_bad("Invalid number.")),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// P13 `open-folder` (`workbench.Workbench._post`).

fn open_folder<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    // The host owns the platform opener: Windows needs `ShellExecuteW` (there is no `xdg-open`), and the opener must
    // not be awaited (see `PostHost::shell_open`).
    host.shell_open(&ctx.cwd)?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P14 `editor` (`workbench.Workbench._post`).

fn editor<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let chosen = match params.body.get("editor") {
        Some(value) if py_truthy(Some(value)) => match value.as_str() {
            Some(text) => text.to_string(),
            None => String::new(),
        },
        _ => "code".to_string(),
    };
    if !matches!(chosen.as_str(), "code" | "cursor" | "windsurf" | "zed") {
        return Err(py_bad("Choose a supported editor."));
    }
    let raw = match params.body.get("path") {
        Some(value) if py_truthy(Some(value)) => match value.as_str() {
            Some(text) => text.to_string(),
            None => return Err(py_bad("Invalid path.")),
        },
        _ => ".".to_string(),
    };
    let target = inside(&ctx.cwd, &raw, true)?;
    let line = match params.body.get("line") {
        None | Some(Value::Null) => 1,
        Some(value) if !py_truthy(Some(value)) => 1,
        Some(value) => int_or(Some(value), 1)?,
    };
    let target_text = target.to_string_lossy().into_owned();
    let argv = if target.is_file() && chosen != "zed" {
        vec![chosen, "--goto".to_string(), format!("{target_text}:{}", line.max(1))]
    } else {
        vec![chosen, target_text]
    };
    host.run_command(&ctx.cwd, &argv, Duration::from_secs(RUN_TIMEOUT_SECS))?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P15 `save-as`, P16 `promote` (`workbench.Workbench._post`).

fn save_as<H: PostHost + ?Sized>(host: &H, params: &Params, promote: bool) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let cwd = &ctx.cwd;
    gitops::idle_folder(host, cwd, false)?;
    let raw_source = match params.body.get("path") {
        Some(value) if py_truthy(Some(value)) => match value.as_str() {
            Some(text) => text.to_string(),
            None => return Err(py_bad("Invalid path.")),
        },
        _ => ".".to_string(),
    };
    let source = inside(cwd, &raw_source, true)?;
    // `save-as` and `promote` are given the path a folder picker returned. Upstream is POSIX-only, where that is
    // `/…` or `~…`; on Windows the picker returns `C:\\…` (or a UNC path), which `Path::is_absolute` recognises — the
    // two checks together keep the source's rule without rejecting every Windows destination.
    let raw_target = match params.body.get("destination") {
        Some(Value::String(text))
            if text.starts_with('/') || text.starts_with('~') || Path::new(text).is_absolute() =>
        {
            text
        }
        _ => return Err(py_bad("Choose an absolute destination path.")),
    };
    let target = SafePath::resolve(Path::new(&expand_user(raw_target)));
    if target.as_path().exists() {
        return Err(ActionError::conflict(
            "The destination already exists. Choose a new name; nothing was overwritten.",
        ));
    }
    let parent_ok = target.parent().map(|parent| parent.as_path().is_dir()).unwrap_or(false);
    if !parent_ok {
        return Err(py_bad("The destination's parent folder does not exist."));
    }
    if target.below(&SafePath::resolve(&source)) {
        return Err(py_bad("Choose a destination outside the source."));
    }
    if promote {
        if ctx.project.is_some() {
            return Err(py_bad("Only No project workspaces can be moved here."));
        }
        if SafePath::resolve(&source) != SafePath::resolve(cwd) {
            return Err(py_bad("Move the whole workspace, not a subdirectory."));
        }
    }
    if promote && py_truthy(params.body.get("move")) {
        gitops::idle_folder(host, cwd, true)?;
        if !params.is_true("confirm") {
            return Err(py_bad("Confirm moving the files; the old conversation stays in place."));
        }
        if records_for(&host.home(), cwd).len() != 1 {
            return Err(ActionError::conflict(
                "This workspace is shared with another conversation or Trash entry. Copy it instead, so the other \
                 conversation keeps its files.",
            ));
        }
        if cwd.join(".git").is_file() {
            return Err(py_bad("This is a linked worktree. Manage its location in Git instead."));
        }
        move_path(cwd, target.as_path())?;
        std::fs::create_dir_all(cwd).map_err(unexpected_io)?;
        host.list_project(&target.to_string_lossy());
        return Ok(json!({
            "path": target.to_string_lossy(),
            "needs_trust": true,
            "original_kept": false,
        }));
    }
    if source.is_dir() {
        copy_tree(&source, target.as_path(), true)?;
    } else {
        std::fs::copy(&source, target.as_path()).map_err(unexpected_io)?;
    }
    if promote {
        host.list_project(&target.to_string_lossy());
        return Ok(json!({
            "path": target.to_string_lossy(),
            "needs_trust": true,
            "original_kept": true,
        }));
    }
    Ok(json!({"path": target.to_string_lossy()}))
}

/// `shutil.copytree(..., symlinks=True, ignore=ignore_patterns(".git"))`, with `copy2` for the leaves.
fn copy_tree(source: &Path, target: &Path, ignore_git: bool) -> Result<(), ActionError> {
    std::fs::create_dir_all(target).map_err(unexpected_io)?;
    let entries = std::fs::read_dir(source).map_err(unexpected_io)?;
    for entry in entries {
        let entry = entry.map_err(unexpected_io)?;
        let name = entry.file_name();
        if ignore_git && name == std::ffi::OsStr::new(".git") {
            continue;
        }
        let from = entry.path();
        let to = target.join(&name);
        let kind = entry.file_type().map_err(unexpected_io)?;
        if kind.is_symlink() {
            if link_path(&from, &to).is_err() {
                // Creating a link can need a privilege Windows does not grant; a file target is copied as bytes.
                // A directory symlink is refused rather than followed: a link cycle would recurse forever (X E5).
                if from.is_dir() {
                    return Err(ActionError {
                        status: 409,
                        message: "Cannot copy a folder that contains a directory symbolic link here.".to_string(),
                        code: "workbench",
                    });
                }
                std::fs::copy(&from, &to).map_err(unexpected_io)?;
            }
        } else if kind.is_dir() {
            copy_tree(&from, &to, ignore_git)?;
        } else {
            std::fs::copy(&from, &to).map_err(unexpected_io)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn link_path(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
}

#[cfg(windows)]
fn link_path(from: &Path, to: &Path) -> std::io::Result<()> {
    let original = std::fs::read_link(from)?;
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(original, to)
    } else {
        std::os::windows::fs::symlink_file(original, to)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// P17 `git` (`workbench.git`): all twenty-two sub-operations live in `gitops`.

fn git<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    gitops::run(host, params, &ctx.cwd)
}

// ---------------------------------------------------------------------------------------------------------------
// P1 `connection`, P2 `connection-models` (`connections.py`).

fn connection<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    mutate(host, params)
}

fn connection_models<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let home = host.home();
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let data = materialize(&settings)?;
    let cid = params.body.get("id").and_then(Value::as_str);
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some(cid) = cid.filter(|cid| profiles.contains_key(*cid)) else {
        return Err(ActionError::not_found("Connection not found."));
    };
    let config = profiles
        .get(cid)
        .and_then(|profile| profile.get("config"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let (models, current) = host.models(&host.cwd(), &config)?;
    Ok(json!({"models": models, "current": current}))
}

/// POST `limits-install` (`workbench.Workbench.get`): install the program that reports a plan's limits. Minutes of npm,
/// so it runs outside the workbench lock (see [`is_unguarded`]); the command is fixed and nothing the page sends
/// becomes part of it.
fn limits_install<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let _ = host;
    // `require(data.get("confirm") is True, "Confirm the installation first.")`
    if !params.is_true("confirm") {
        return Err(ActionError::bad("Confirm the installation first."));
    }
    Ok(crate::limits::install(params.str("service").unwrap_or("")))
}

fn unique_id() -> String {
    format!("{:012x}", now_ns() % 0xffff_ffff_ffff)
}

fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(|cid| cid.to_string())
    else {
        return;
    };
    let config = config_of(data);
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        if let Some(profile) = profiles.get_mut(&cid).and_then(Value::as_object_mut) {
            profile.insert("config".into(), Value::Object(config));
        }
    }
}

fn materialize(settings: &Map<String, Value>) -> Result<Map<String, Value>, ActionError> {
    let mut data = settings.clone();
    let mut profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if profiles.len() > 100 {
        return Err(py_bad("Invalid connection profiles."));
    }
    for (cid, profile) in &profiles {
        let valid = profile
            .as_object()
            .map(|profile| {
                profile.get("name").and_then(Value::as_str).is_some()
                    && profile.get("config").and_then(Value::as_object).is_some()
            })
            .unwrap_or(false);
        if !valid || cid.is_empty() {
            return Err(py_bad(
                "Each saved connection needs an ID, a name and a configuration object.",
            ));
        }
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .filter(|cid| profiles.contains_key(*cid))
        .map(|cid| cid.to_string());
    let cid = match active {
        Some(cid) => cid,
        None => {
            if profiles.len() >= 100 {
                return Err(py_bad(
                    "Choose an active connection in config.json before adding another.",
                ));
            }
            let cid = if profiles.contains_key("current") {
                unique_id()
            } else {
                "current".to_string()
            };
            let config = config_of(&data);
            profiles.insert(
                cid.clone(),
                json!({"name": label(&config), "config": Value::Object(config)}),
            );
            data.insert("active_connection".into(), Value::String(cid.clone()));
            cid
        }
    };
    data.insert("connections".into(), Value::Object(profiles));
    sync_connection(&mut data);
    data.insert("active_connection".into(), Value::String(cid));
    Ok(data)
}

fn activate(data: &mut Map<String, Value>, cid: &str) -> Result<(), ActionError> {
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some(profile) = profiles.get(cid).and_then(Value::as_object) else {
        return Err(ActionError::not_found("Connection not found."));
    };
    let config = profile
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    sync_connection(data);
    for key in CONNECTION_SETTINGS {
        data.remove(*key);
    }
    for (key, value) in config {
        data.insert(key, value);
    }
    data.entry("provider".to_string())
        .or_insert_with(|| Value::String("openai-responses".to_string()));
    data.insert("active_connection".into(), Value::String(cid.to_string()));
    Ok(())
}

fn vertex_address(base: &str) -> bool {
    // `providers.VERTEX`: `https?://<host>/v1/projects/<project>/locations/<location>`, with
    // one optional trailing slash and no segment may be empty.
    let rest = match base.strip_prefix("https://") {
        Some(rest) => rest,
        None => match base.strip_prefix("http://") {
            Some(rest) => rest,
            None => return false,
        },
    };
    let Some((host, tail)) = rest.split_once('/') else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    let tail = tail.strip_suffix('/').unwrap_or(tail);
    let Some(tail) = tail.strip_prefix("v1/projects/") else {
        return false;
    };
    let Some((project, location)) = tail.split_once("/locations/") else {
        return false;
    };
    !project.is_empty() && !location.is_empty() && !location.contains('/')
}

fn validate_connection(config: Option<&Value>) -> Result<Map<String, Value>, ActionError> {
    let Some(config) = config.and_then(Value::as_object) else {
        return Err(py_bad("Unknown connection setting."));
    };
    if config.keys().any(|key| !CONNECTION_SETTINGS.contains(&key.as_str())) {
        return Err(py_bad("Unknown connection setting."));
    }
    if serde_json::to_string(&Value::Object(config.clone()))
        .map(|text| text.len())
        .unwrap_or(usize::MAX)
        > 100_000
    {
        return Err(py_bad("Connection is too large."));
    }
    validate_advanced(config)?;
    let mut config: Map<String, Value> = config
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    config
        .entry("provider".to_string())
        .or_insert_with(|| Value::String("openai-responses".to_string()));
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("openai-responses");
    let auth = config.get("auth").and_then(Value::as_str).unwrap_or("auto");
    if auth == "none" && provider == "anthropic" {
        return Err(py_bad(
            "Anthropic Messages currently requires an API key; use an API-key connection.",
        ));
    }
    // `connections.validate`: Copilot is the official SDK sign-in, not an API of the
    // person's own. Every clause is checked, because each one is a setting that would turn it into such an API.
    if provider == "copilot" {
        let mode = config.get("auth").and_then(Value::as_str);
        let official_base = config
            .get("api_base")
            .and_then(Value::as_str)
            .unwrap_or("https://api.githubcopilot.com")
            .trim_end_matches('/')
            == "https://api.githubcopilot.com";
        let clean = matches!(mode, None | Some("auto"))
            && !py_truthy(config.get("gateway"))
            && !py_truthy(config.get("request_extra"))
            && !py_truthy(config.get("max_output_tokens"))
            && official_base;
        if !clean {
            return Err(py_bad("Copilot uses the official SDK sign-in, not a custom API."));
        }
    }
    // Vertex AI: signed by the Google Cloud sign-in, and Claude there lives at a project/location address
    // (`connections.validate`).
    if auth == "google" {
        if !matches!(provider, "openai-chat" | "anthropic") || py_truthy(config.get("gateway")) {
            return Err(py_bad(
                "The Google Cloud sign-in is for Vertex AI's Chat Completions or Claude.",
            ));
        }
        let base = config.get("api_base").and_then(Value::as_str).unwrap_or_default();
        if provider == "anthropic" && !vertex_address(base) {
            return Err(py_bad(
                "Claude on Vertex AI is reached at https://aiplatform.googleapis.com/v1/projects/<project>/\
                 locations/<location>.",
            ));
        }
    }
    if auth == "chatgpt" {
        let official = !py_truthy(config.get("gateway"))
            && config
                .get("api_base")
                .and_then(Value::as_str)
                .unwrap_or("https://api.openai.com/v1")
                .trim_end_matches('/')
                == "https://api.openai.com/v1";
        if provider != "openai-responses" || !official {
            return Err(py_bad(
                "ChatGPT sign-in requires the official OpenAI Responses endpoint.",
            ));
        }
    }
    if let Some(base) = config.get("api_base").cloned() {
        // `connections.validate`: an address still carrying `{region}`/`{resource}`/`{project}` is refused before it
        // is stored, because only the person knows what fills it.
        if base.as_str().is_some_and(|text| text.contains('{')) {
            return Err(py_bad(
                "Fill in the region, resource or project in the service's address.",
            ));
        }
        let trimmed = endpoint(&base)?;
        config.insert("api_base".into(), Value::String(trimmed));
    }
    Ok(config)
}

fn check_flags(params: &Params) -> Result<(), ActionError> {
    for flag in ["default", "remove_key", "confirm"] {
        if let Some(value) = params.body.get(flag) {
            if !value.is_boolean() {
                return Err(py_bad(format!("{flag} must be true or false.")));
            }
        }
    }
    Ok(())
}

fn mutate<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let operation = match params.body.get("operation") {
        None | Some(Value::Null) => "save".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => String::new(),
    };
    if !matches!(operation.as_str(), "save" | "activate" | "delete" | "models") {
        return Err(py_bad("Unknown connection operation."));
    }
    check_flags(params)?;
    let cid = match params.body.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(text))
            if !text.is_empty()
                && text.chars().count() <= 80
                && text
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')) =>
        {
            Some(text.clone())
        }
        Some(_) => return Err(py_bad("Invalid connection ID.")),
    };
    let config = if operation == "save" {
        Some(validate_connection(params.body.get("config"))?)
    } else {
        None
    };
    if operation == "save" {
        let name = match params.body.get("name") {
            Some(Value::String(text)) if !text.trim().is_empty() && text.trim().chars().count() <= 80 => {
                text.trim().to_string()
            }
            _ => return Err(py_bad("Name the connection (1–80 characters).")),
        };
        let key = match params.body.get("key") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.trim().is_empty() && text.trim().chars().count() <= 20_000 => {
                Some(text.trim().to_string())
            }
            _ => return Err(py_bad("Invalid API key.")),
        };
        if key.is_some() && py_truthy(params.body.get("remove_key")) {
            return Err(py_bad("Choose either replacing or removing the key."));
        }
        let config = config.expect("save has a validated config");
        // `connections.credential`: Copilot signs in through its SDK, so a saved key would be a second, unused credential.
        if (key.is_some() || py_truthy(params.body.get("remove_key"))) && config_provider(&config) == "copilot" {
            return Err(py_bad("Use GitHub Copilot sign-in instead of saving an API key."));
        }
        return save_connection(host, params, cid, name, key, config);
    }
    // `connections.mutate`: the model list a connection saves. It is cleaned before the lock is taken, and the ID is
    // required (`connections.mutate`), exactly as upstream orders those two checks.
    let models = if operation == "models" {
        Some(clean_models(params.body.get("models"))?)
    } else {
        None
    };
    if operation == "models" && cid.is_none() {
        return Err(py_bad("Choose a connection."));
    }
    let home = host.home();
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let mut data = materialize(&settings)?;
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    match operation.as_str() {
        "activate" => {
            let Some(id) = cid.as_deref() else {
                return Err(py_bad("Choose a connection."));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            let mut config = profiles
                .get(id)
                .and_then(|profile| profile.get("config"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            // `connections.mutate`: a pick from the grouped picker for a connection without a default model sets
            // only the model on the stored profile, never a config snapshot from the client (edits made elsewhere
            // survive).
            if let Some(model) = params.body.get("model") {
                let text = model
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty() && text.chars().count() <= 200);
                let Some(text) = text else {
                    return Err(py_bad("Choose a model (1–200 characters)."));
                };
                config.insert("model".into(), Value::String(text.to_string()));
                if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                    if let Some(profile) = profiles.get_mut(id).and_then(Value::as_object_mut) {
                        let mut stored = profile
                            .get("config")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default();
                        stored.insert("model".into(), Value::String(text.to_string()));
                        profile.insert("config".into(), Value::Object(stored));
                    }
                }
            }
            let provider = config
                .get("provider")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty());
            if !config_model(&config, provider) {
                return Err(py_bad(
                    "Choose a default model before using this connection for new conversations.",
                ));
            }
            activate(&mut data, id)?;
        }
        "models" => {
            let Some(id) = cid.as_deref() else {
                return Err(py_bad("Choose a connection."));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            // `connections.mutate`: saving none removes the key; with a list and without one are the only states.
            let models: Vec<Value> = models.unwrap_or_default().into_iter().map(Value::String).collect();
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                if let Some(profile) = profiles.get_mut(id).and_then(Value::as_object_mut) {
                    if models.is_empty() {
                        profile.remove("models");
                    } else {
                        profile.insert("models".into(), Value::Array(models));
                    }
                }
            }
        }
        _ => {
            let Some(id) = cid.as_deref() else {
                return Err(ActionError::conflict(
                    "Choose another default connection before deleting this one.",
                ));
            };
            if !profiles.contains_key(id) {
                return Err(ActionError::not_found("Connection not found."));
            }
            let active = data
                .get("active_connection")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if id == active {
                return Err(ActionError::conflict(
                    "Choose another default connection before deleting this one.",
                ));
            }
            if !params.is_true("confirm") {
                return Err(py_bad("Confirm connection removal."));
            }
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                profiles.remove(id);
            }
        }
    }
    if write_settings(&home, &data).is_err() {
        return Err(ActionError {
            status: 500,
            message: "Could not save the connection. A submitted credential change may already be saved; check disk \
                      permissions and try again."
                .to_string(),
            code: "workbench",
        });
    }
    Ok(json!({"id": cid, "ok": true, "check_required": false}))
}

fn config_model(config: &Map<String, Value>, provider: Option<&str>) -> bool {
    if config
        .get("model")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .is_some()
    {
        return true;
    }
    let provider = provider.unwrap_or("openai-responses");
    DEFAULT_MODELS
        .iter()
        .any(|(name, model)| *name == provider && model.is_some())
}

/// `config.get("provider") or providers.RESPONSES`.
fn config_provider(config: &Map<String, Value>) -> String {
    config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses")
        .to_string()
}

/// `connections.clean_models`: the model list a connection saves -- nonempty IDs without
/// control characters, de-duplicated in order, within the same bounds as the rest of a connection.
///
/// The 100 000-character bound is measured on this crate's own serialisation (no spaces between elements), which is
/// never longer than Python's `json.dumps` default: the bound is therefore reached only slightly later than upstream's.
fn clean_models(models: Option<&Value>) -> Result<Vec<String>, ActionError> {
    let Some(Value::Array(items)) = models else {
        return Err(py_bad("models is a list of model IDs."));
    };
    let mut clean: Vec<String> = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(py_bad("models is a list of model IDs."));
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let length = text.chars().count();
        if length > 1000 {
            return Err(py_bad(format!("Each model ID is 1-1000 characters (got {length}).")));
        }
        if text.chars().any(|ch| (ch as u32) < 32 || ch == '\u{7f}') {
            return Err(py_bad(
                "Each model ID must be a single line without control characters.",
            ));
        }
        if !clean.iter().any(|known| known == text) {
            clean.push(text.to_string());
        }
    }
    if clean.len() > 1000 {
        return Err(py_bad(format!(
            "models is a list of up to 1000 model IDs (got {}).",
            clean.len()
        )));
    }
    let serialised =
        serde_json::to_string(&clean.iter().cloned().map(Value::String).collect::<Vec<Value>>()).unwrap_or_default();
    let size = serialised.chars().count();
    if size > 100_000 {
        return Err(py_bad(format!(
            "models is a list whose JSON is up to 100000 characters (got {size})."
        )));
    }
    Ok(clean)
}

fn save_connection<H: PostHost + ?Sized>(
    host: &H,
    params: &Params,
    cid: Option<String>,
    name: String,
    key: Option<String>,
    mut config: Map<String, Value>,
) -> Result<Value, ActionError> {
    let home = host.home();
    let _guard = lock_file(&home.join("config.lock"), LockKind::Config)?;
    let settings = read_settings(&home).map_err(ActionError::refused)?;
    let mut data = materialize(&settings)?;
    let profiles = data
        .get("connections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(existing) = &cid {
        if !profiles.contains_key(existing) {
            return Err(ActionError::not_found("Connection not found."));
        }
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("openai-responses")
        .to_string();
    if (cid.as_deref() == Some(active.as_str()) || params.body.get("default") == Some(&Value::Bool(true)))
        && !config_model(&config, Some(&provider))
    {
        return Err(py_bad(
            "Choose a default model before using this connection for new conversations.",
        ));
    }
    if cid.is_none() && profiles.len() >= 100 {
        return Err(py_bad("At most 100 connections may be saved."));
    }
    let cid = cid.unwrap_or_else(unique_id);
    // `connections.saved_models`: the profile as it stood, for `check_required` and for keeping its saved model list.
    let previous = profiles.get(&cid).and_then(Value::as_object).cloned();
    let shares_variable = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .is_some()
        || py_truthy(config.get("gateway"));
    if !shares_variable && cid != "current" {
        config.insert(
            "api_key_env".into(),
            Value::String(format!("FREEHAND_CONNECTION_{}_API_KEY", cid.to_uppercase())),
        );
    }
    // `connections.credential`: a new profile, a changed identity, or a credential change asks the page to check the
    // connection again; renaming or editing a model alone does not.
    let check_required = previous.is_none()
        || previous
            .as_ref()
            .and_then(|profile| profile.get("config"))
            .and_then(Value::as_object)
            .map(|old| identity(old) != identity(&config))
            .unwrap_or(true)
        || key.is_some()
        || py_truthy(params.body.get("remove_key"));
    if key.is_some() || py_truthy(params.body.get("remove_key")) {
        let (_, provider_env) = provider_defaults(&provider);
        let env = config
            .get("gateway")
            .and_then(Value::as_object)
            .and_then(|gateway| gateway.get("api_key_env"))
            .and_then(Value::as_str)
            .or_else(|| config.get("api_key_env").and_then(Value::as_str))
            .unwrap_or(provider_env)
            .to_string();
        set_api_key(&home, &env, key.as_deref())?;
    }
    if cid == active {
        for setting in CONNECTION_SETTINGS {
            data.remove(*setting);
        }
        for (key, value) in &config {
            data.insert(key.clone(), value.clone());
        }
    }
    if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
        // `connections.mutate`: a rename or model save keeps a saved list; any other hand-edited value drops it.
        let mut profile = json!({"name": name, "config": Value::Object(config)});
        if let Some(models) = previous
            .as_ref()
            .and_then(|profile| profile.get("models"))
            .filter(|models| models.as_array().is_some_and(|models| !models.is_empty()))
        {
            profile["models"] = models.clone();
        }
        profiles.insert(cid.clone(), profile);
    }
    if params.body.get("default") == Some(&Value::Bool(true)) {
        activate(&mut data, &cid)?;
    }
    if write_settings(&home, &data).is_err() {
        return Err(ActionError {
            status: 500,
            message: "Could not save the connection. A submitted credential change may already be saved; check disk \
                      permissions and try again."
                .to_string(),
            code: "workbench",
        });
    }
    Ok(json!({"id": cid, "ok": true, "check_required": check_required}))
}
