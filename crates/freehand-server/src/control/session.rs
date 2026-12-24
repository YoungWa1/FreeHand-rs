//! Session state, settings and the lists the page reads.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

use super::*;

pub fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// 32 hex characters, the shape of `uuid.uuid4().hex` (`control.Controller.send`, `248`).
pub fn random_hex() -> String {
    rand::random::<[u8; 16]>()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `session._atomic_write_json`: a sibling temp file renamed over the target, so a reader never sees half a file.
pub fn write_json_atomic(path: &Path, value: &Value) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text =
        serde_json::to_string_pretty(value).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let temporary = path.with_extension(format!("tmp-{}", random_hex()));
    fs::write(&temporary, text + "\n")?;
    fs::rename(&temporary, path)
}

// ----------------------------------------------------------------------------------------------------------------------
// Files

pub fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text =
        serde_json::to_string_pretty(value).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text + "\n")?;
    fs::rename(tmp, path)
}

pub fn mtime(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn string_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

pub fn number_of(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.parse().ok(),
        _ => None,
    }
}

/// `Path.resolve()` without Python's habit of leaving the `\\?\` prefix out on Windows: `canonicalize` adds it, and
/// it would leak into `cwd`, the trust key and every comparison. Strip it, keeping UNC paths spelled `\\server\…`.
pub fn resolve_path(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest.to_string())
    } else {
        resolved
    }
}

/// `Path(str(raw)).expanduser()`, for the one form the page can send.
pub fn expand_user(raw: &str, home: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home.join(rest)
    } else if raw == "~" {
        home.to_path_buf()
    } else {
        PathBuf::from(raw)
    }
}

/// `Path.home()`: Python reads `USERPROFILE` on Windows and `HOME` elsewhere.
pub fn home_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

/// `session.git_root`: the repository a folder is in, or `None`. Run with
/// `core.fsmonitor=false` so opening an untrusted folder cannot make git run a command from its own config.
///
/// **Difference from the source**: there is no five-second timeout here. Upstream's `timeout=5` only matters for a
/// hanging `git`; a timeout needs a thread and a kill this slice does not pay for. Recorded in the report.
pub fn git_root(cwd: &Path) -> Option<PathBuf> {
    let mut root_git = Command::new("git");
    freehand_core::win::hide_console(&mut root_git);
    let output = root_git
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

/// `session.project_key`: what a trust decision is recorded for.
pub fn project_key(cwd: &Path) -> String {
    let resolved = resolve_path(cwd);
    git_root(&resolved)
        .map(|root| root.to_string_lossy().into_owned())
        .unwrap_or_else(|| resolved.to_string_lossy().into_owned())
}

// ----------------------------------------------------------------------------------------------------------------------
// Settings

/// `session.read_settings`: `{}` when there is no file, an error when the file cannot be used.
///
/// **Difference from the source**: the compaction-schema validation (`session.read_settings`) lives in the runtime crate
/// and is not reachable from here, so a bad `compaction` value is not rejected in this slice. Recorded in the report.
pub fn read_settings(path: Option<&Path>) -> Result<Map<String, Value>, RouteError> {
    let Some(path) = path else {
        return Ok(Map::new());
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => {
            return Err(RouteError::Settings {
                message: format!("{} cannot be read ({error}).", path.display()),
            })
        }
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| RouteError::Settings {
        message: format!(
            "{} is not valid JSON (line {}, column {}: {error}). Fix it, or move the file away to start from the \
             defaults.",
            path.display(),
            error.line(),
            error.column()
        ),
    })?;
    match value {
        Value::Object(map) => {
            // The same strict compaction validation the CLI and the session loader use (F25).
            if let Err(error) =
                freehand_core::config::validate_compaction(map.get("compaction").unwrap_or(&Value::Null))
            {
                return Err(RouteError::Settings {
                    message: format!(
                        "{} is not valid JSON ({error}). Fix it, or move the file away to start from the defaults.",
                        path.display()
                    ),
                });
            }
            Ok(map)
        }
        other => {
            let kind = match other {
                Value::Array(_) => "list",
                Value::Bool(_) => "bool",
                Value::Number(_) => "int",
                Value::String(_) => "str",
                _ => "null",
            };
            Err(RouteError::Settings {
                message: format!(
                    "{} must hold a JSON object ({{...}}), not {kind}. Fix it, or move the file away to start from \
                     the defaults.",
                    path.display()
                ),
            })
        }
    }
}

/// `session.load_settings`: the same read, with a broken file read as `{}`.
pub fn load_settings(path: Option<&Path>) -> Map<String, Value> {
    read_settings(path).unwrap_or_default()
}

/// `session.write_settings` through a temporary file, so an interrupted write keeps the old
/// file. Python also takes `config.lock`; this slice's writes are all from one process per session route.
/// Take the settings lock next to `config.json` (X D4): concurrent settings writers in this process or another
/// must not interleave their read-modify-write.
fn settings_lock(path: &Path) -> Result<freehand_core::lock::LockGuard, RouteError> {
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Config,
        &dir.join("config.lock"),
        freehand_core::lock::DEFAULT_TIMEOUTS,
    )
    .map_err(|error| RouteError::Settings {
        message: format!("cannot lock settings for {}: {error}", path.display()),
    })
}

/// The write half of `session.write_settings`, through the workspace atomic writer (unique temp name + fsync +
/// rename) and without taking the lock; callers hold it.
fn write_settings_unlocked(path: &Path, data: &Map<String, Value>) -> Result<(), RouteError> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // Python `session.write_settings` writes `indent=1` JSON with a trailing newline; reuse the shared writer so a
    // web save leaves the same bytes as the CLI (F28).
    freehand_session::store::atomic_write_json(path, &Value::Object(data.clone())).map_err(|error| {
        RouteError::Settings {
            message: format!("{} cannot be written ({error}).", path.display()),
        }
    })
}

/// `session.write_settings`: atomic and serialised by the settings lock (X D4).
pub fn write_settings(path: &Path, data: &Map<String, Value>) -> Result<(), RouteError> {
    let _guard = settings_lock(path)?;
    write_settings_unlocked(path, data)
}

/// `session.save_setting`: read, set one key, write. A file that cannot be read is an error
/// rather than something to overwrite.
/// M-2（2026-12-24）：在同一把 settings_lock 内完成读-改-写，避免并发保存静默丢更新。
pub fn edit_settings<F>(path: &Path, edit: F) -> Result<(), RouteError>
where
    F: FnOnce(&mut Map<String, Value>),
{
    let _guard = settings_lock(path)?;
    let mut data = read_settings(Some(path))?;
    edit(&mut data);
    write_settings_unlocked(path, &data)
}

pub fn save_setting(path: &Path, key: &str, value: Value) -> Result<(), RouteError> {
    let _guard = settings_lock(path)?;
    let mut data = read_settings(Some(path))?;
    data.insert(key.to_string(), value);
    write_settings_unlocked(path, &data)
}

/// `session.trust`: `true`/`false` once decided, else `None` — an edited value of any other
/// shape is asked about again.
pub fn trust_for(cwd: &Path, settings: &Map<String, Value>) -> Option<bool> {
    let level = settings
        .get("projects")
        .and_then(Value::as_object)
        .and_then(|projects| projects.get(&project_key(cwd)))
        .and_then(Value::as_str);
    match level {
        Some("trusted") => Some(true),
        Some("untrusted") => Some(false),
        _ => None,
    }
}

/// `session.set_trust`.
pub fn set_trust(path: &Path, cwd: &Path, trusted: bool) -> Result<(), RouteError> {
    let _guard = settings_lock(path)?;
    let mut data = read_settings(Some(path))?;
    let mut projects = data
        .get("projects")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    projects.insert(
        project_key(cwd),
        Value::String(if trusted { "trusted" } else { "untrusted" }.to_string()),
    );
    data.insert("projects".to_string(), Value::Object(projects));
    write_settings_unlocked(path, &data)
}

// ----------------------------------------------------------------------------------------------------------------------
// One session's files

/// `session.info`, plus the two flags `state()` reads straight from `session.json`.
pub fn read_session(dir: &Path) -> Option<Value> {
    let body = read_json(&freehand_session::paths::session_json(dir))?;
    let mut info = match body {
        Value::Object(map) => map,
        _ => return None,
    };
    let meta_path = freehand_session::paths::meta_json(dir);
    let meta = read_json(&meta_path).unwrap_or(Value::Null);
    let has_meta = meta.as_object().map(|map| !map.is_empty()).unwrap_or(false);
    info.insert("turns".into(), meta.get("turn").cloned().unwrap_or_else(|| json!(0)));
    let updated = if has_meta {
        mtime(&meta_path)
    } else {
        mtime(&freehand_session::paths::session_json(dir))
    };
    info.insert("updated".into(), json!(updated));
    let records = read_json(&freehand_session::paths::messages_json(dir));
    let (asked, has_messages) = match records {
        Some(Value::Array(items)) if !items.is_empty() => items
            .last()
            .and_then(|record| number_of(record.get("time")))
            .map(|time| (time, true))
            .unwrap_or((0.0, false)),
        _ => (0.0, false),
    };
    // `messages.json` is written when the first snapshot finishes. Until then the transcript already holds the
    // person's first message, and the session must be listed under it (upstream's turn/meta path has the same
    // visible result).
    let has_messages = has_messages || !freehand_session::store::transcript_preview(dir).is_empty();
    info.insert("has_messages".into(), json!(has_messages));
    let asked = if asked == 0.0 { updated } else { asked };
    info.insert("asked".into(), json!(asked));
    if !truthy(info.get("title")) {
        // `session.info`: a session without a chosen title is named by the first words of its first user message.
        // The agent stores that line in `preview` when the first message is sent (`session.set_preview`), so the
        // fallback reads it first — no transcript parse on every sidebar poll — and only sessions written before
        // that field existed (or with an empty preview) fall back to reading the transcript.
        let preview = info
            .get("preview")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let title = preview.unwrap_or_else(|| freehand_session::store::transcript_preview(dir));
        info.insert("title".into(), Value::String(title));
    }
    Some(Value::Object(info))
}

/// `session.project_path`: the selected folder, and only when the key is *missing* does it fall
/// back to the working directory — an explicit `"project": null` is the No project list.
pub fn project_path(info: &Value) -> Option<String> {
    match info.get("project") {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(_) => None,
        None => info
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
    }
}

pub fn config_of(dir: &Path) -> Map<String, Value> {
    read_json(&freehand_session::paths::config_json(dir))
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// `Path(c.agent.cfg.get("workdir") or c.cwd).expanduser().resolve()`: the folder a session actually works in.
///
/// `config.json` wins when a session was started somewhere other than the folder `session.json` records, and an
/// empty or missing value falls back to that folder. Resolved, because `routes_files` compares it with real paths.
pub fn session_workdir(dir: &Path, cwd: &Path) -> PathBuf {
    let configured = config_of(dir)
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(|text| expand_user(text, &home_dir()));
    resolve_path(configured.as_deref().unwrap_or(cwd))
}

pub fn config_value(config: &Map<String, Value>, key: &str) -> Value {
    config.get(key).cloned().unwrap_or(Value::Null)
}

/// `urlparse_host(base)` (`ui.urlparse_host`): the authority a service text shows for a private endpoint.
pub fn url_host(base: &str) -> String {
    let rest = base.split_once("://").map(|(_, rest)| rest).unwrap_or(base);
    let host = rest.rsplit('@').next().unwrap_or(rest);
    host.split('/').next().unwrap_or(host).trim_end_matches('/').to_string()
}

/// `providers.Copilot`: the Copilot provider name (`providers.COPILOT`), whose requests go through the official SDK.
pub const COPILOT: &str = "copilot";

/// `providers.Responses.api_base`, for the `plan_signs` address comparison.
const RESPONSES_API_BASE: &str = "https://api.openai.com/v1";

/// `runtime/auth.py`'s `Store`, cut to the two questions a service text asks: is there a ChatGPT sign-in, and is a
/// key saved under this variable. `auth_json` is `$FREEHAND_HOME/auth.json`.
pub fn auth_object(auth_json: &Path) -> Map<String, Value> {
    // R3 (2026-12-18): the credential fields are unsealed for the caller (`freehand_core::secrets`; legacy plain
    // values pass through unchanged).
    let mut value: Option<Value> = fs::read_to_string(auth_json)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    if let Some(doc) = value.as_mut() {
        freehand_core::secrets::reveal_document(doc);
    }
    value.and_then(|value| value.as_object().cloned()).unwrap_or_default()
}

/// `auth.Store.has_login`: a refresh token *and* the plan scope.
pub fn auth_has_login(auth_json: &Path) -> bool {
    let data = auth_object(auth_json);
    if freehand_core::secrets::has_unrevealed_secrets(&Value::Object(data.clone())) {
        return false;
    }
    let Some(subject) = data.get("active").and_then(Value::as_str) else {
        return false;
    };
    data.get("accounts")
        .and_then(Value::as_object)
        .and_then(|accounts| accounts.get(subject))
        .map(|account| truthy(account.get("refresh_token")) && truthy(account.get("plan_usage")))
        .unwrap_or(false)
}

/// `providers.api_key(env)` (`providers.api_key`): the environment first, then `auth.json`'s saved keys.
/// `providers.api_key(env)` (`providers.api_key`): the environment first, then `auth.json`'s saved keys.
pub fn auth_api_key_for(env: &str, auth_json: &Path) -> Option<String> {
    auth_api_key(env, auth_json)
}

pub fn auth_api_key(env: &str, auth_json: &Path) -> Option<String> {
    if env.is_empty() {
        return None;
    }
    match std::env::var_os(env) {
        Some(value) if !value.is_empty() => Some(value.to_string_lossy().into_owned()),
        _ => auth_object(auth_json)
            .get("api_keys")
            .and_then(Value::as_object)
            .and_then(|keys| keys.get(env))
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty() && !key.starts_with(freehand_core::secrets::DPAPI_PREFIX))
            .map(str::to_string),
    }
}

/// `plan_signs` (`agent.plan_signs`): whether the ChatGPT sign-in signs this config's calls.
pub fn plan_signs(config: &Map<String, Value>, auth_json: &Path) -> bool {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_PROVIDER);
    if name != DEFAULT_PROVIDER {
        return false;
    }
    let mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    if !matches!(mode, "auto" | "chatgpt") {
        return false;
    }
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES_API_BASE)
        .trim_end_matches('/');
    if base != RESPONSES_API_BASE.trim_end_matches('/') {
        return false;
    }
    if mode == "chatgpt" {
        return true;
    }
    if let Some(env) = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        if env != DEFAULT_API_KEY_ENV && auth_api_key(env, auth_json).is_some() {
            return false;
        }
    }
    auth_has_login(auth_json)
}

/// `ui.service_text(cfg, kind)` (`ui.service_text`): whose plan or key a session's requests go to, in a few words.
///
/// *kind* is the credential the last call was signed with (`controller.meta["auth"]`), when there was one; it is
/// what tells a ChatGPT-plan session from an API-key one on the same provider.
pub fn service_text(config: &Map<String, Value>, kind: &str, auth_json: &Path) -> String {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_PROVIDER);
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/');
    let provider = freehand_providers::provider::Provider::parse(name);
    let own = provider
        .as_ref()
        .map(|&provider| provider.api_base().trim_end_matches('/'))
        .unwrap_or("");
    if name == COPILOT {
        return "GitHub Copilot".to_string();
    }
    if !base.is_empty() && !own.is_empty() && base != own {
        return url_host(base);
    }
    if name == "anthropic" {
        return "Anthropic API".to_string();
    }
    if name == freehand_providers::CHAT {
        if let Some(label) = freehand_session::presets::SERVICES.iter().find_map(|spec| {
            (spec.provider == freehand_providers::CHAT && spec.api_base == Some(base)).then_some(spec.label)
        }) {
            return format!("{label} API");
        }
        return if base.is_empty() {
            "No service set".to_string()
        } else {
            url_host(base)
        };
    }
    if kind == "chatgpt" || (kind.is_empty() && plan_signs(config, auth_json)) {
        return "ChatGPT plan".to_string();
    }
    "OpenAI API".to_string()
}

/// `ui.key_text(env)` (`ui.key_text`), in the environment or in `auth.json`.
pub fn key_text(env: &str, auth_json: &Path) -> String {
    if env.is_empty() {
        return String::new();
    }
    if std::env::var(env).ok().filter(|value| !value.is_empty()).is_some() {
        return format!("{env} in the environment");
    }
    let saved = fs::read_to_string(auth_json)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("api_keys")?.get(env)?.as_str().map(str::to_string));
    match saved.filter(|key| !key.is_empty()) {
        Some(_) => format!("{env} saved"),
        None => String::new(),
    }
}

/// `ui.plan_text` + `Controller.account` (`ui.plan_text`, `control.Controller.account`) for the browser's account line.
pub fn account_text(config: &Map<String, Value>, auth_json: &Path) -> String {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_PROVIDER);
    let env = freehand_session::presets::key_env(config, name).unwrap_or_default();
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/');
    let provider = freehand_providers::provider::Provider::parse(name);
    let own = provider
        .as_ref()
        .map(|&provider| provider.api_base().trim_end_matches('/'))
        .unwrap_or("");
    let via = if !base.is_empty() && !own.is_empty() && base != own {
        format!(" via {}", url_host(base))
    } else {
        String::new()
    };
    let key = key_text(&env, auth_json);
    if name == "anthropic" {
        return if key.is_empty() {
            if via.is_empty() {
                "Anthropic API · no key: add one under Settings".to_string()
            } else {
                format!("Anthropic API{via} · no API key: --api-key-env names one")
            }
        } else {
            format!("Anthropic API{via} · {key}")
        };
    }
    if name == "copilot" {
        return "Using GitHub Copilot subscription (official SDK)".to_string();
    }
    if name == freehand_providers::CHAT {
        let base = if base.is_empty() { "set api_base" } else { base };
        return format!("{base} · {}", if key.is_empty() { "no API key" } else { key.as_str() });
    }
    let auth = config.get("auth").and_then(Value::as_str).unwrap_or("auto");
    if auth == "chatgpt" {
        return "Using ChatGPT plan · Manage usage: https://chatgpt.com/account".to_string();
    }
    if !key.is_empty() {
        return format!("Using {key}{via}");
    }
    if !via.is_empty() {
        return format!("No API key{via}: --api-key-env names one");
    }
    "Not signed in: sign in under Settings, or set OPENAI_API_KEY".to_string()
}

/// `ui.models_key(cfg)` (`ui.models_key`): the four values a model list is per. A gateway's whole route is one
/// element, as `json.dumps(gw, sort_keys=True)` spells it; a plain config uses the config's own values (Python does
/// not fall back to the provider's defaults here).
pub fn models_key(config: &Map<String, Value>) -> Vec<String> {
    if let Some(gateway) = config.get("gateway").filter(|gateway| truthy(Some(gateway))) {
        return vec![
            "gateway".to_string(),
            py_str_or_empty(gateway.get("api_base")),
            py_str_or_empty(gateway.get("api_key_env")),
            py_json_ascii_sorted(gateway),
        ];
    }
    vec![
        config
            .get("provider")
            .filter(|value| truthy(Some(value)))
            .map(py_str_of_value)
            .unwrap_or_else(|| DEFAULT_PROVIDER.to_string()),
        py_str_or_empty(config.get("api_base")),
        py_str_or_empty(config.get("api_key_env")),
        config
            .get("auth")
            .filter(|value| truthy(Some(value)))
            .map(py_str_of_value)
            .unwrap_or_else(|| "auto".to_string()),
    ]
}

/// `ui.models_scope(cfg)` (`ui.models_scope`): sha256 of `json.dumps([connection_id, models_key(cfg)])`, with
/// Python's default `", "` / `": "` separators and `ensure_ascii=True` because the digest is over the text.
pub fn models_scope(config: &Map<String, Value>) -> Value {
    let identity = Value::Array(vec![
        Value::String(
            config
                .get("connection_id")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .unwrap_or("current")
                .to_string(),
        ),
        Value::Array(models_key(config).into_iter().map(Value::String).collect()),
    ]);
    let identity = py_json_ascii(&identity);
    let digest = Sha256::digest(identity.as_bytes());
    Value::String(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `Snapshots.disabled` (`snapshots.Snapshots`): why undo is off, or `None`. The message names the folder as it was
/// given, as upstream's f-string does.
pub fn undo_off_for(workdir: &Path) -> Value {
    let resolved = resolve_path(workdir);
    if resolved == resolve_path(&home_dir()) || resolved.parent().is_none() {
        json!(format!("undo is off when working directly in {}", workdir.display()))
    } else {
        Value::Null
    }
}

/// `control.Controller.state`: the state around one conversation. *home* is the FreeHand home the model cache lives in
/// (`models.json`), *pending_model* the model a turn in flight has already chosen for after it ends.
pub fn state_of(dir: &Path, cwd: &Path, auth_json: &Path, home: &Path, pending_model: Option<&str>) -> Value {
    let info = read_session(dir).unwrap_or_else(|| json!({}));
    let config = config_of(dir);
    let meta = read_json(&freehand_session::paths::meta_json(dir)).unwrap_or(Value::Null);
    let cache = freehand_session::models::models_cache_under(home);
    let efforts = match pending_model {
        Some(model) => freehand_session::models::model_efforts_with(&config, Some(model), &cache),
        None => freehand_session::models::model_efforts_with(&config, None, &cache),
    };
    // `control.Controller.state`: `ui.service_text(cfg, str(m.get("auth") or ""))` — the credential the last call used.
    let kind = match meta.get("auth") {
        Some(value) if truthy(Some(value)) => py_str_of_value(value),
        _ => String::new(),
    };
    // `control.Controller.undo`: `self.snaps.disabled` — undo is off when the folder is the person's own home, because a
    // snapshot repository inside it would swallow every file there (`snapshots.Snapshots.undo`).
    let workdir = config
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(|text| expand_user(text, &home_dir()))
        .unwrap_or_else(|| cwd.to_path_buf());
    let undo_off = undo_off_for(&workdir);
    let items = read_json(&freehand_session::paths::transcript_json(dir))
        .and_then(|value| value.get("items").and_then(Value::as_array).map(Vec::len))
        .unwrap_or(0);
    let project = project_path(&info);
    // `session.info()` fills a missing title from the first user words in the transcript, without the context block.
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| freehand_session::store::transcript_preview(dir));
    json!({
        "id": dir_name(dir),
        "title": title,
        "cwd": cwd.to_string_lossy(),
        "busy": false,
        "project": project,
        "stopping": false,
        "retry": null,
        "transport_notice": null,
        "elsewhere": false,
        "pinned": truthy(info.get("pinned")),
        "archived": truthy(info.get("archived")),
        "image_max_bytes": freehand_core::attachments::budget(&Value::Object(config.clone())),
        "model": config_value(&config, "model"),
        "reasoning_effort": config_value(&config, "reasoning_effort"),
        "efforts": efforts,
        "compaction": match config.get("compaction") {
            Some(value) if !value.is_null() => value.clone(),
            _ => freehand_core::config::compaction_defaults(),
        },
        "models_scope": models_scope(&config),
        "connection": config
            .get("connection_id")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("current"),
        "service": service_text(&config, &kind, auth_json),
        "account": account_text(&config, auth_json),
        "progress_updates": config.get("progress_updates") == Some(&Value::Bool(true)),
        "next_question": config.get("next_question") == Some(&Value::Bool(true)),
        "suggestion_turn": null,
        "provider": config
            .get("provider")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or(DEFAULT_PROVIDER),
        "context_tokens": meta.get("last_context_tokens").and_then(Value::as_u64).unwrap_or(0),
        "context_window": config_value(&config, "context_window"),
        "context_share": null,
        "cost": "",
        "model_calls": meta.get("model_calls").and_then(Value::as_u64).unwrap_or(0),
        "since": null,
        "steer": false,
        "commands": meta.get("bash_calls").and_then(Value::as_u64).unwrap_or(0),
        "items": items,
        // `Snapshots.disabled`: a reason string only when undo really is off (`snapshots.Snapshots`).
        "undo_off": undo_off,
        "queued": [],
        "queued_messages": [],
        "pending": {},
    })
}

/// `control.TurnStart`: one turn boundary in the journal index.
#[derive(Debug, Clone)]
pub struct TurnStart {
    pub offset: u64,
    pub line: usize,
    pub images: usize,
    pub preview: String,
    pub at: Value,
}

impl Default for TurnStart {
    fn default() -> Self {
        Self {
            offset: 0,
            line: 0,
            images: 0,
            preview: String::new(),
            at: json!(0),
        }
    }
}

impl TurnStart {
    fn at_value(&self) -> Value {
        if self.at.is_null() {
            json!(0)
        } else {
            self.at.clone()
        }
    }
}

#[derive(Debug, Default)]
struct IndexState {
    /// `(size, mtime_ns)` of the journal the cached state describes.
    stamp: Option<(u64, u64)>,
    turns: Vec<TurnStart>,
    tail: VecDeque<(u64, Value)>,
    lines: usize,
    images: usize,
}

/// `control.HistoryIndex`: turn boundaries and a small parsed tail, never the (much larger) command outputs.
///
/// Journal writes append, even a rewind. Image files from withdrawn messages still occupy their original slots.
/// Older pages end at the next visible question, so a queued message and its work always travel together.
pub struct HistoryIndex {
    state: std::sync::Mutex<IndexState>,
}

impl Default for HistoryIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl HistoryIndex {
    pub const LINES: usize = 420;
    pub const BYTES: u64 = 512 * 1024;
    pub const TURNS: usize = 32;

    pub fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(IndexState::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, IndexState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Extend the cached index from `file`, reading only new bytes when the same file grew.
    fn extend(&self, file: &mut fs::File, size: u64, mtime: u64) {
        let mut state = self.lock();
        let mut position = 0u64;
        if let Some((previous_size, previous_mtime)) = state.stamp {
            if previous_size == size && previous_mtime == mtime {
                return;
            }
            if previous_size < size {
                position = previous_size;
            }
        }
        if position == 0 {
            state.turns.clear();
            state.tail.clear();
            state.lines = 0;
            state.images = 0;
        }
        state.stamp = None;
        let mut complete = true;
        if file.seek(SeekFrom::Start(position)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if (&mut *file)
            .take(size.saturating_sub(position))
            .read_to_end(&mut bytes)
            .is_err()
        {
            return;
        }
        let mut cursor = 0usize;
        while cursor < bytes.len() {
            let offset = position + cursor as u64;
            let end_rel = match bytes[cursor..].iter().position(|byte| *byte == b'\n') {
                Some(index) => cursor + index + 1,
                None => bytes.len(),
            };
            let raw = &bytes[cursor..end_rel];
            if !raw.ends_with(b"\n") {
                // A writer can still be finishing a record. Never cache that boundary.
                complete = false;
            }
            cursor = end_rel;
            let end_position = position + cursor as u64;
            let Ok(event) = serde_json::from_slice::<Value>(raw) else {
                continue;
            };
            match event.get("kind").and_then(Value::as_str) {
                Some("user") => {
                    if !truthy(event.get("queued")) && !truthy(event.get("context_only")) {
                        let text = freehand_workbench::export::py_str_or(event.get("text"), "");
                        let preview: String = freehand_workbench::export::user_text(&text).chars().take(240).collect();
                        let at = match event.get("ts") {
                            Some(value) if truthy(Some(value)) => value.clone(),
                            _ => json!(0),
                        };
                        let line = state.lines;
                        let images = state.images;
                        state.turns.push(TurnStart {
                            offset,
                            line,
                            images,
                            preview,
                            at,
                        });
                    }
                    state.images += freehand_workbench::export::int_or_zero(event.get("images")).max(0) as usize;
                }
                Some("rewind") => {
                    let users = freehand_workbench::export::int_or_zero(event.get("users")).max(0) as usize;
                    let keep = users.min(state.turns.len());
                    state.turns.truncate(keep);
                }
                _ => {}
            }
            state.lines += 1;
            state.tail.push_back((offset, event));
            while state.tail.len() > Self::LINES {
                state.tail.pop_front();
            }
            while state
                .tail
                .front()
                .is_some_and(|(first, _)| end_position - *first > Self::BYTES)
            {
                state.tail.pop_front();
            }
        }
        if complete {
            state.stamp = Some((size, mtime));
        }
    }

    /// `HistoryIndex.page(d, before="", sent_only=False)`: one page of history, or `None` when the cursor named a
    /// turn that was rewound.
    pub fn page(&self, d: &Path, before: &str, sent_only: bool) -> Option<Value> {
        let journal = d.join("log").join("journal.jsonl");
        let mut file = match fs::File::open(&journal) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return if before.is_empty() {
                    Some(json!({ "history": [], "older": Value::Null }))
                } else {
                    None
                };
            }
            Err(_) => return None,
        };
        let stamp = file.metadata().ok()?;
        let size = stamp.len();
        let mtime = stamp
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        self.extend(&mut file, size, mtime);
        let (records, first, start_images, previews, older) = {
            let state = self.lock();
            let mut end = state.turns.len();
            let mut stop = TurnStart {
                offset: size,
                line: state.lines,
                images: state.images,
                ..TurnStart::default()
            };
            if !before.is_empty() {
                let (left, _) = before.split_once(':')?;
                end = left.parse::<usize>().ok()?;
                if end == 0 || end >= state.turns.len() || before != format!("{end}:{}", state.turns[end].offset) {
                    return None;
                }
                stop = state.turns[end].clone();
            }
            let mut first = end.saturating_sub(1);
            let minimum = end.saturating_sub(Self::TURNS);
            while first > minimum {
                let previous = &state.turns[first - 1];
                if (stop.line as i64 - previous.line as i64) > Self::LINES as i64
                    || stop.offset.saturating_sub(previous.offset) > Self::BYTES
                {
                    break;
                }
                first -= 1;
            }
            let start = if first > 0 {
                state.turns[first].clone()
            } else {
                TurnStart::default()
            };
            let previews: Vec<Value> = if before.is_empty() {
                state.turns[..first]
                    .iter()
                    .map(|turn| json!({ "text": turn.preview, "at": turn.at_value() }))
                    .collect()
            } else {
                Vec::new()
            };
            let records: Vec<Value> = if state
                .tail
                .front()
                .is_some_and(|(tail_offset, _)| start.offset >= *tail_offset)
            {
                state
                    .tail
                    .iter()
                    .filter(|(position, _)| start.offset <= *position && *position < stop.offset)
                    .map(|(_, event)| event.clone())
                    .collect()
            } else {
                let mut records = Vec::new();
                if stop.offset > start.offset && file.seek(SeekFrom::Start(start.offset)).is_ok() {
                    let mut bytes = Vec::new();
                    let length = stop.offset - start.offset;
                    if (&mut file).take(length).read_to_end(&mut bytes).is_ok() {
                        for raw in bytes.split(|byte| *byte == b'\n') {
                            if raw.is_empty() {
                                continue;
                            }
                            if let Ok(event) = serde_json::from_slice::<Value>(raw) {
                                records.push(event);
                            }
                        }
                    }
                }
                records
            };
            let older = if first > 0 {
                Value::String(format!("{first}:{}", start.offset))
            } else {
                Value::Null
            };
            (records, first, start.images, previews, older)
        };
        if sent_only {
            // The composer needs full messages, including queued ones, but not the work between them.
            let inputs: Vec<Value> = records
                .iter()
                .filter(|event| matches!(event.get("kind").and_then(Value::as_str), Some("user") | Some("rewind")))
                .cloned()
                .collect();
            let sent: Vec<String> = freehand_workbench::export::timeline_with(d, &inputs, first)
                .into_iter()
                .filter_map(|entry| match entry {
                    freehand_workbench::export::TimelineEntry::User { text, .. } => Some(text),
                    _ => None,
                })
                .collect();
            return Some(json!({ "sent": sent, "older": older }));
        }
        Some(json!({
            "history": history_records(d, &records, first, start_images),
            "previews": previews,
            "older": older,
        }))
    }
}

/// `control.history` (cached; see [`history`]).
/// `history` with a small mtime+length cache: a page load or reconnect re-asks for the same session's history, and
/// rebuilding every entry (and parsing the whole journal) each time is the dominant cost on a long session
/// (`docs/28` §1.2). The cache key includes the journal's length and mtime and the `images/` directory's mtime, so an
/// appended event or new picture invalidates it; callers get a clone, never shared mutable state, and the output is
/// exactly what [`build_history`] produces.
pub fn history(dir: &Path) -> Value {
    type Entry = (u64, u64, u64, Value);
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Entry>>> =
        std::sync::OnceLock::new();
    let journal = freehand_session::paths::journal_jsonl(dir);
    let stamp = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0)
    };
    let length = std::fs::metadata(&journal).map(|meta| meta.len()).unwrap_or(0);
    let journal_mtime = stamp(&journal);
    let images_mtime = stamp(&dir.join("images"));
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_length, cached_journal, cached_images, value)) = guard.get(dir) {
            if *cached_length == length && *cached_journal == journal_mtime && *cached_images == images_mtime {
                return value.clone();
            }
        }
    }
    let value = build_history(dir);
    {
        let mut guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // Bounded so a long-lived server does not keep every session's full history in memory (X D5).
        if guard.len() >= 32 {
            guard.clear();
        }
        guard.insert(dir.to_path_buf(), (length, journal_mtime, images_mtime, value.clone()));
    }
    value
}

/// `control.history`: the events an interface replays, rebuilt from `log/journal.jsonl`.
fn build_history(dir: &Path) -> Value {
    let records = freehand_workbench::export::journal(dir);
    history_records(dir, &records, 0, 0)
}

/// `control.history(d, records, first, image_offset)`: the history fold over a slice of journal records.
///
/// *first* is the number of the first turn in the slice (its user entry's `n`), *image_offset* how many stored
/// images belong to earlier turns — the two values [`HistoryIndex`] carries for a page.
pub fn history_records(dir: &Path, records: &[Value], first: usize, image_offset: usize) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut pending: Option<Value> = None;
    let mut stored = freehand_workbench::export::stored_images(dir)
        .into_iter()
        .skip(image_offset);
    let mut asked = first as u64;
    for event in records {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
        let text_of = |key: &str| event.get(key).cloned().unwrap_or(Value::String(String::new()));
        // The fixture journal writes `ts`, not `at`; upstream's `export.timeline` maps it to `ts` and `history`
        // reads that. Keep `at` for older journals that already used the API's spelling.
        let at = event
            .get("at")
            .or_else(|| event.get("ts"))
            .cloned()
            .unwrap_or(Value::Null);
        // `export._timeline`: a tool call that never got a result is yielded at the next user/assistant/interrupt
        // line, and only an interrupt makes it "stopped" (a user message before a result means "no result").
        if matches!(kind, "user" | "interrupt" | "assistant" | "rewind") {
            if let Some(mut tool) = pending.take() {
                tool["stopped"] = json!(kind == "interrupt");
                tool["ok"] = json!(false);
                tool["status"] = json!(if kind == "interrupt" { "stopped" } else { "no result" });
                out.push(tool);
            }
        }
        match kind {
            "user" if truthy(event.get("context_only")) => {
                // `export._timeline`: a shared `!command` is a `shared` entry, not one of the person's messages.
                out.push(json!({ "type": "shared", "text": text_of("text") }));
            }
            "user" => {
                let queued = truthy(event.get("queued"));
                let images = event.get("images").and_then(Value::as_u64).unwrap_or(0);
                // `export.stored_images` (`history`, `control.history`): the files in `images/` are matched to
                // the messages by the count each journal entry records, so a rewound message keeps its pictures.
                let mut pictures: Vec<Value> = Vec::new();
                for _ in 0..images {
                    if let Some(path) = stored.next() {
                        pictures.push(json!(path.file_name().map(|name| name.to_string_lossy().into_owned())));
                    }
                }
                // `export._timeline`: `user_text` strips the <context> block the first message carried (F87).
                let mut entry = json!({
                    "type": "user",
                    "text": freehand_workbench::export::user_text(text_of("text").as_str().unwrap_or_default()),
                    "queued": queued,
                    "images": images,
                    "at": at,
                    "pictures": pictures,
                });
                if !queued {
                    entry["n"] = json!(asked);
                    asked += 1;
                }
                out.push(entry);
            }
            "shared" => out.push(json!({ "type": "shared", "text": text_of("text") })),
            "assistant" => out.push(json!({ "type": "assistant", "text": text_of("text"), "at": at })),
            "reasoning" => out.push(json!({ "type": "thought", "text": text_of("text"), "at": at })),
            // `export.timeline` only makes a `finish` entry from a `tool_call` with `tool == "finish"`.
            // A journal line with `kind: "finish"` (what the headless fixture writes) is not shown as history.
            "finish" => {}
            "compaction" | "compaction_failed" => out.push(json!({
                "type": "compaction",
                "note": freehand_workbench::export::compaction_note_with(
                    event.get("tokens_before"),
                    event.get("estimated_tokens_after"),
                    event.get("error"),
                    truthy(event.get("fallback")),
                ),
            })),
            // `control.edit_event` (F63): a transcript edit is an interface-visible context line, with the same
            // note text the terminal and the HTML export show.
            "transcript_edit" => {
                if let Some(viewed) = event.get("viewed").filter(|value| truthy(Some(value))) {
                    out.push(json!({
                        "type": "context_edit",
                        "viewed": true,
                        "note": freehand_workbench::export::viewed_note(viewed),
                    }));
                } else {
                    let note = freehand_workbench::export::edit_note(
                        event.get("tokens_before"),
                        event.get("tokens_after_est"),
                        event.get("items_before"),
                        event.get("items_after"),
                        event.get("images_before"),
                        event.get("images_after"),
                    );
                    out.push(json!({
                        "type": "context_edit",
                        "you": event.get("when").and_then(Value::as_str) == Some("between turns"),
                        "note": note,
                        "tokens_before": event.get("tokens_before").cloned().unwrap_or(Value::Null),
                        "tokens_after": event.get("tokens_after_est").cloned().unwrap_or(Value::Null),
                    }));
                }
            }
            "interrupt" => {
                if let Some(Value::Object(last)) = out.last_mut() {
                    if last.get("type").and_then(Value::as_str) == Some("assistant") {
                        last.insert("cut".into(), json!(true));
                    }
                }
                out.push(json!({ "type": "interrupt", "at": at }));
            }
            "refusal" => out.push(json!({ "type": "turn_end", "status": "stopped_refusal", "summary": "" })),
            "turn_end" => out.push(json!({
                "type": "turn_end",
                "status": text_of("status"),
                "summary": text_of("summary"),
                "at": at,
            })),
            "changes" => out.push(json!({
                "type": "changes",
                "files": event.get("files").cloned().unwrap_or_else(|| json!([])),
                "commit": event.get("commit").cloned().unwrap_or(Value::Null),
                "to": event.get("to").cloned().unwrap_or(Value::Null),
            })),
            // `export.timeline`: a rewind takes the entries before the n-th non-queued user start back, so the
            // history the page redraws after one shows what is left — not the turns that were undone.
            "rewind" => {
                let starts: Vec<usize> = out
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| {
                        entry.get("type").and_then(Value::as_str) == Some("user") && !truthy(entry.get("queued"))
                    })
                    .map(|(index, _)| index)
                    .collect();
                let wanted = event.get("users").and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
                let n = wanted.saturating_sub(first);
                let cut = starts.get(n).copied().unwrap_or(out.len());
                out.truncate(cut);
                // `history` assigns `n` from the timeline's *visible* user entries, so a rewind that drops turns
                // must not leave the counter inflated by their numbers.
                asked = first as u64
                    + out
                        .iter()
                        .filter(|entry| {
                            entry.get("type").and_then(Value::as_str) == Some("user") && !truthy(entry.get("queued"))
                        })
                        .count() as u64;
            }
            "tool_call" => {
                // Journals written by the turn engine use `tool_call`/`tool_result`; the headless fixture uses the
                // final tool name as `kind`. Keep the call pending until its result or the next boundary.
                if let Some(tool) = pending.take() {
                    out.push(tool);
                }
                let name = event.get("tool").and_then(Value::as_str).unwrap_or("");
                let args = match event.get("args") {
                    Some(Value::String(raw)) => {
                        serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.clone()))
                    }
                    Some(value) => value.clone(),
                    None => json!({}),
                };
                if name == "finish" {
                    // `export.timeline`: a `tool_call` named finish becomes a `finish` entry; `control.history`
                    // replays it as `{"type": "finish", "summary", "at"}` (F63).
                    out.push(json!({
                        "type": "finish",
                        "summary": args.get("summary").and_then(Value::as_str).unwrap_or(""),
                        "at": at,
                    }));
                } else {
                    pending = Some(json!({
                        "type": "tool",
                        "name": name,
                        "args": args,
                        "done": false,
                        "ok": false,
                        "status": "",
                        "at": at,
                    }));
                }
            }
            "tool_result" => {
                if let Some(mut tool) = pending.take() {
                    let same = tool.get("name").and_then(Value::as_str) == event.get("tool").and_then(Value::as_str);
                    if same {
                        let result = event.get("result").cloned().unwrap_or_else(|| event.clone());
                        tool["done"] = json!(true);
                        tool["at"] = result.get("ts").cloned().unwrap_or(Value::Null);
                        if tool.get("name").and_then(Value::as_str) == Some("bash") {
                            let took = format!("{:.1}s", number_of(result.get("duration_s")).unwrap_or(0.0));
                            let killed = truthy(result.get("killed"));
                            let exit = result.get("exit_code").and_then(Value::as_i64).unwrap_or(-1);
                            let ok = exit == 0 && !killed;
                            tool["ok"] = json!(ok);
                            tool["status"] = json!(if killed {
                                format!("killed after {took}")
                            } else if ok {
                                took
                            } else {
                                format!("exit {exit} · {took}")
                            });
                            // `control.history`: `output=clip(export.bash_output(e).rstrip("\n"))` (F63).
                            let args_map = tool.get("args").and_then(Value::as_object).cloned().unwrap_or_default();
                            let output = freehand_workbench::export::bash_output(&args_map, result.as_object());
                            tool["output"] = json!(super::turn::clip(output.trim_end_matches('\n')));
                        } else {
                            tool["ok"] = json!(true);
                        }
                        tool["result"] = result;
                    }
                    out.push(tool);
                }
            }
            "bash" | "apply_patch" | "view_image" => {
                let result = event.get("result").cloned().unwrap_or(Value::Null);
                let done = result.is_object() && !result.as_object().map(Map::is_empty).unwrap_or(true);
                let args = event.get("args").cloned().unwrap_or_else(|| json!({}));
                let mut entry = json!({
                    "type": "tool",
                    "name": kind,
                    "args": args,
                    "done": done,
                    "ok": true,
                    "status": "",
                    "at": result.get("ts").cloned().unwrap_or(Value::Null),
                });
                if kind == "bash" && done {
                    let took = format!("{:.1}s", number_of(result.get("duration_s")).unwrap_or(0.0));
                    let killed = truthy(result.get("killed"));
                    let exit = result.get("exit_code").and_then(Value::as_i64).unwrap_or(-1);
                    let ok = exit == 0 && !killed;
                    entry["ok"] = json!(ok);
                    entry["status"] = json!(if killed {
                        format!("killed after {took}")
                    } else if ok {
                        took
                    } else {
                        format!("exit {exit} · {took}")
                    });
                    // `control.history`: the replay carries the command's clipped output from its output file.
                    let args_map = args.as_object().cloned().unwrap_or_default();
                    let output = freehand_workbench::export::bash_output(&args_map, result.as_object());
                    entry["output"] = json!(super::turn::clip(output.trim_end_matches('\n')));
                } else if !done {
                    entry["ok"] = json!(false);
                    entry["status"] = json!(if truthy(event.get("stopped")) {
                        "stopped"
                    } else {
                        "no result"
                    });
                }
                out.push(entry);
            }
            _ => {}
        }
    }
    if let Some(mut tool) = pending.take() {
        tool["ok"] = json!(false);
        tool["status"] = json!("no result");
        out.push(tool);
    }
    Value::Array(out)
}

/// `control.Controller.context`: one transcript item as the context view shows it.
pub fn item_summary(item: &Value) -> Value {
    let serialised = py_json_dump(item);
    let size = serialised.chars().count();
    let mut kind = "note";
    let mut texts: Vec<String> = Vec::new();
    if let Some(object) = item.as_object() {
        let role = object.get("role").and_then(Value::as_str).unwrap_or("");
        let typ = object.get("type").and_then(Value::as_str).unwrap_or("");
        let blocks: Vec<&Value> = object
            .get("content")
            .and_then(Value::as_array)
            .map(|blocks| blocks.iter().collect())
            .unwrap_or_default();
        let block_types: HashSet<&str> = blocks
            .iter()
            .filter_map(|block| block.get("type").and_then(Value::as_str))
            .collect();
        let reasoning_only = block_types.contains("thinking") || block_types.contains("redacted_thinking");
        let has_text_or_tool = block_types.contains("text") || block_types.contains("tool_use");
        if typ == "reasoning" || (reasoning_only && !has_text_or_tool) {
            kind = "reasoning";
        } else if typ == "function_call"
            || (role == "assistant" && (truthy(object.get("tool_calls")) || block_types.contains("tool_use")))
        {
            kind = "call";
        } else if typ == "function_call_output" || role == "tool" || block_types.contains("tool_result") {
            kind = "result";
        } else if role == "user" {
            kind = "user";
        } else if role == "assistant" {
            kind = "assistant";
        }
        if let Some(content) = object.get("content").and_then(Value::as_str) {
            texts.push(content.to_string());
        }
        for block in &blocks {
            let picked = block
                .get("text")
                .or_else(|| block.get("content"))
                .map(|value| string_of(Some(value)))
                .or_else(|| {
                    block
                        .get("input")
                        .and_then(|input| input.get("command"))
                        .map(|value| string_of(Some(value)))
                })
                .unwrap_or_default();
            texts.push(picked);
        }
        texts.push(string_of(object.get("output")));
        if let Some(parts) = object.get("summary").and_then(Value::as_array) {
            for part in parts {
                texts.push(string_of(part.get("text")));
            }
        }
        if typ == "function_call" {
            let arguments = object.get("arguments").cloned().unwrap_or_else(|| json!(""));
            let text = arguments
                .as_str()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .and_then(|parsed| parsed.get("command").map(|value| string_of(Some(value))))
                .unwrap_or_else(|| string_of(Some(&arguments)));
            texts.push(text);
        }
        if let Some(calls) = object.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                texts.push(string_of(call.get("function").and_then(|f| f.get("arguments"))));
            }
        }
    }
    let joined = texts
        .iter()
        .filter(|text| !text.is_empty())
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(" ");
    let preview: String = joined.chars().take(160).collect();
    if kind == "user" && preview.starts_with("[harness]") {
        kind = "note";
    }
    let images = if size < 5_000_000 {
        serialised.matches("\"input_image\"").count() + serialised.matches("\"image\"").count()
    } else {
        0
    };
    json!({
        "kind": kind,
        "chars": size,
        "preview": preview,
        "images": images,
    })
}

/// `control.item_summary`: the transcript item by item, with the API's token count shared out by size.
pub fn context(dir: &Path) -> Value {
    let transcript = read_json(&freehand_session::paths::transcript_json(dir)).unwrap_or(Value::Null);
    let items: Vec<Value> = transcript
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let config = config_of(dir);
    let meta = read_json(&freehand_session::paths::meta_json(dir)).unwrap_or(Value::Null);
    context_from(dir, &items, &config, &meta)
}

/// `Controller.context` from the turn loop's live snapshot while a worker owns the Agent (F92).
pub fn context_from_live(dir: &Path, snapshot: &Value) -> Value {
    let items: Vec<Value> = snapshot
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut config = Map::new();
    if let Some(window) = snapshot.get("context_window").filter(|value| !value.is_null()) {
        config.insert("context_window".to_string(), window.clone());
    }
    let meta = json!({
        "last_context_tokens": snapshot.get("last_context_tokens").cloned().unwrap_or(json!(0)),
    });
    context_from(dir, &items, &config, &meta)
}

/// `Controller.context` from in-memory pieces (F92): the running/idle Agent's own items, config and
/// `last_context_tokens`, so an open session does not show a stale snapshot from the last save.
pub fn context_from(dir: &Path, items: &[Value], config: &Map<String, Value>, meta: &Value) -> Value {
    let tokens = meta.get("last_context_tokens").and_then(Value::as_u64).unwrap_or(0);
    let mut rows: Vec<Value> = items.iter().map(item_summary).collect();
    let total: u64 = rows
        .iter()
        .map(|row| row.get("chars").and_then(Value::as_u64).unwrap_or(0))
        .sum::<u64>()
        .max(1);
    for row in rows.iter_mut() {
        let chars = row.get("chars").and_then(Value::as_u64).unwrap_or(0);
        // `round()`: Python rounds halves to even; `f64::round` rounds halves away from zero. It only differs on an
        // exact .5, which no real item hits; noted rather than reimplemented.
        let share = if tokens > 0 {
            (tokens as f64 * chars as f64 / total as f64).round() as u64
        } else {
            (chars as f64 / 4.0).round() as u64
        };
        row["tokens"] = json!(share);
    }
    json!({
        "items": rows,
        "tokens": tokens,
        "window": config_value(config, "context_window"),
        "path": freehand_session::paths::transcript_json(dir).to_string_lossy(),
    })
}

// ----------------------------------------------------------------------------------------------------------------------
// The sidebar: listed sessions, projects, overview

/// `Hub.row` (`server.Hub.row`): a session as the sidebar lists it.
pub fn row(info: &Value, controllers: &std::collections::HashMap<String, Arc<Controller>>) -> Value {
    let id = info.get("id").and_then(Value::as_str).unwrap_or("");
    let folder = project_path(info);
    let project = folder
        .as_deref()
        .and_then(|path| {
            Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "No project".to_string());
    let branch = info
        .get("worktree")
        .and_then(|tree| tree.get("branch"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let busy = controllers.get(id).map(|controller| controller.busy()).unwrap_or(false);
    json!({
        "id": id,
        "title": info.get("title").cloned().unwrap_or_else(|| json!("")),
        "updated": info.get("updated").and_then(Value::as_f64).unwrap_or(0.0),
        "asked": info.get("asked").and_then(Value::as_f64).unwrap_or(0.0),
        "project": project,
        "branch": branch,
        "calls": info.get("turns").and_then(Value::as_u64).unwrap_or(0),
        "busy": busy,
        "pinned": truthy(info.get("pinned")),
        "archived": truthy(info.get("archived")),
    })
}

/// `Hub.listed_sessions` (`server.Hub.listed_sessions`): every session with a turn or a message, newest first.
///
/// A controller still starting (busy, its folder not on disk yet) is not added here: this slice cannot start a turn,
/// so there is no such controller to add.
pub fn listed_sessions(sessions_root: &Path) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    let Ok(entries) = fs::read_dir(sessions_root) else {
        return found;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        if !freehand_session::paths::session_json(&dir).is_file() {
            continue;
        }
        if let Some(info) = read_session(&dir) {
            found.push(info);
        }
    }
    found.retain(|info| info.get("turns").and_then(Value::as_u64).unwrap_or(0) > 0 || truthy(info.get("has_messages")));
    // Stable, like Python's `sorted(..., reverse=True)`: ties keep directory order.
    found.sort_by(|a, b| {
        let left = a.get("asked").and_then(Value::as_f64).unwrap_or(0.0);
        let right = b.get("asked").and_then(Value::as_f64).unwrap_or(0.0);
        right.partial_cmp(&left).unwrap_or(std::cmp::Ordering::Equal)
    });
    found
}

/// `Hub.projects` (`server.Hub.projects`).
/// One spelling for one folder, used only for identity inside the project list.
///
/// `str(Path(...))` on Windows normalises separators, and two spellings of the same directory (`C:/a`,
/// `C:`, a trailing separator) must be one row: otherwise the folder appears twice and both rows take the
/// `parent/name` disambiguation, which is how a single project used to show up as two.
pub fn folder_key(path: &str) -> String {
    #[cfg(windows)]
    let mut key = path.replace('/', "\\");
    #[cfg(not(windows))]
    let mut key = path.to_string();
    loop {
        if key.len() <= 1 || !key.ends_with(std::path::MAIN_SEPARATOR) {
            break;
        }
        // Keep the root spelling ("C:\", "/") intact.
        if cfg!(windows) && key.len() <= 3 {
            break;
        }
        key.pop();
    }
    key
}

pub fn projects(
    cwd: Option<&Path>,
    limit: usize,
    every: &[Option<String>],
    found: &[Value],
    controllers: &std::collections::HashMap<String, Arc<Controller>>,
    settings: &Map<String, Value>,
) -> Vec<Value> {
    let saved = settings
        .get("web_projects")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut rows: std::collections::HashMap<String, Vec<Value>> = std::collections::HashMap::new();
    // key -> the first spelling seen, which is what the page displays and what stays in `path`.
    let mut display: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut archived: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for info in found {
        let Some(folder) = project_path(info) else {
            continue;
        };
        if !truthy(info.get("interactive")) {
            continue;
        }
        let key = folder_key(&folder);
        display.entry(key.clone()).or_insert(folder);
        if truthy(info.get("archived")) {
            *archived.entry(key.clone()).or_insert(0) += 1;
            rows.entry(key).or_default();
            continue;
        }
        if !rows.contains_key(&key) {
            order.push(key.clone());
        }
        rows.entry(key).or_default().push(row(info, controllers));
    }
    for listed in rows.values_mut() {
        listed.sort_by_key(|entry| !truthy(entry.get("pinned")));
    }
    let mut fresh: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let candidates = cwd.map(|path| path.to_string_lossy().into_owned()).into_iter().chain(
        saved
            .get("added")
            .and_then(Value::as_array)
            .map(|added| {
                added
                    .iter()
                    .rev()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    for candidate in candidates {
        let key = folder_key(&candidate);
        display.entry(key.clone()).or_insert(candidate.clone());
        if !seen.insert(key.clone()) {
            continue;
        }
        if rows.contains_key(&key) {
            continue;
        }
        if Path::new(&candidate).is_dir() {
            fresh.push(key);
        }
    }
    let hidden: HashSet<String> = saved
        .get("hidden")
        .and_then(Value::as_array)
        .map(|hidden| hidden.iter().filter_map(Value::as_str).map(folder_key).collect())
        .unwrap_or_default();
    let cwd_text = cwd.map(|path| folder_key(&path.to_string_lossy()));
    let shown: Vec<String> = order
        .iter()
        .cloned()
        .chain(fresh)
        .filter(|path| !hidden.contains(path) || Some(path) == cwd_text.as_ref())
        .collect();
    let names: Vec<String> = shown
        .iter()
        .map(|key| {
            let path = display.get(key).map(String::as_str).unwrap_or(key.as_str());
            Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| path.to_string())
        })
        .collect();
    let twice: HashSet<String> = names
        .iter()
        .filter(|name| names.iter().filter(|other| other == name).count() > 1)
        .cloned()
        .collect();
    shown
        .iter()
        .zip(names.iter())
        .take(limit.max(1))
        .map(|(key, name)| {
            let path = display.get(key).cloned().unwrap_or_else(|| key.clone());
            let sessions = rows.get(key).cloned().unwrap_or_default();
            let take_all = every
                .iter()
                .any(|entry| entry.as_deref().map(folder_key).as_deref() == Some(key.as_str()));
            let shown_sessions: Vec<Value> = if take_all {
                sessions.clone()
            } else {
                sessions.iter().take(MAX_LISTED).cloned().collect()
            };
            let display_name = if twice.contains(name) {
                match Path::new(&path).parent().and_then(|parent| parent.file_name()) {
                    Some(parent) if !parent.is_empty() => {
                        format!("{}/{}", parent.to_string_lossy(), name)
                    }
                    _ => name.clone(),
                }
            } else {
                name.clone()
            };
            json!({
                "path": path,
                "name": display_name,
                "missing": !Path::new(&path).is_dir(),
                "sessions": shown_sessions,
                "count": sessions.len(),
                "archived": archived.get(key).copied().unwrap_or(0),
            })
        })
        .collect()
}

#[cfg(test)]
mod history_cache_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn history_cache_invalidates_when_the_journal_grows_and_matches_a_fresh_build() {
        let dir = std::env::temp_dir().join(format!("fh-history-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let journal = dir.join("log").join("journal.jsonl");
        std::fs::write(&journal, "{\"kind\":\"user\",\"text\":\"one\",\"at\":1}\n").unwrap();
        let first = history(&dir);
        assert_eq!(first.as_array().unwrap().len(), 1, "{first}");
        let again = history(&dir);
        assert_eq!(again, first, "unchanged journal returns the same value");
        let mut file = std::fs::OpenOptions::new().append(true).open(&journal).unwrap();
        writeln!(file, "{{\"kind\":\"assistant\",\"text\":\"two\",\"at\":2}}").unwrap();
        file.flush().unwrap();
        let grown = history(&dir);
        assert_eq!(grown.as_array().unwrap().len(), 2, "{grown}");
        assert_eq!(grown, build_history(&dir), "cached path equals a fresh rebuild");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_without_a_title_prefers_the_stored_preview_over_parsing_the_transcript() {
        let dir = std::env::temp_dir().join(format!("fh-title-preview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("session.json"),
            r#"{"id":"s","cwd":"/w","project":"/w","created":"2026-01-01T00:00:00+0000","interactive":true,"preview":"first line preview"}"#,
        )
        .unwrap();
        // A transcript whose first user text differs: the stored preview wins.
        std::fs::write(
            dir.join("transcript.json"),
            r#"{"items":[{"role":"user","content":"<context>x</context>\n\ntranscript text"}]}"#,
        )
        .unwrap();
        let info = read_session(&dir).expect("session");
        assert_eq!(info["title"], "first line preview");

        // Without a preview the transcript is still the fallback (sessions written before the field existed).
        std::fs::write(
            dir.join("session.json"),
            r#"{"id":"s","cwd":"/w","project":"/w","created":"2026-01-01T00:00:00+0000","interactive":true}"#,
        )
        .unwrap();
        let info = read_session(&dir).expect("session");
        assert_eq!(info["title"], "transcript text");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
