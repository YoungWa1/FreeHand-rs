//! The person's settings: `config.json` under `$FREEHAND_HOME` and the two key lists `new_config` copies.
//!
//! Ported from `session.PROVIDER_SETTINGS` (`USER_SETTINGS`, `PROVIDER_SETTINGS`), `session.PROVIDER_SETTINGS`
//! (`SettingsError`, `read_settings`, `load_settings`) and `session.PROVIDER_SETTINGS` (`write_settings` through a
//! temporary file). `compaction` is shape-checked here (`validate_compaction`, X A9); the other keys pass through.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
use std::fs;

use serde_json::{Map, Value};

use crate::paths;
use crate::store;

/// `session.USER_SETTINGS`: what a session copies from the settings as they are.
pub const USER_SETTINGS: [&str; 26] = [
    "model",
    "reasoning_effort",
    "api_base",
    "auth",
    "api_key_env",
    "bash_timeout_s",
    "request_extra",
    "shell_environment_policy",
    "retry_budget_s",
    "request_max_retries",
    "stream_max_retries",
    "unbounded_connection_retries",
    "stream_idle_timeout_ms",
    "compaction",
    "progress_updates",
    "request_user_input",
    "next_question",
    "send_reasoning",
    "image_max_bytes",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
    "cache_keepalive_s",
    "cache_keepalive_max",
    "context_prompt",
];

/// `session.PROVIDER_SETTINGS`: copied only when the settings describe the same connection.
pub const PROVIDER_SETTINGS: [&str; 10] = [
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "image_max_bytes",
    "model_options",
    "service_tier",
];

/// `session.CONVERSATION_DEFAULTS` (0.2.1): the preferences overlaid on every interactive run between turns
/// without rewriting any session's `config.json`.
pub const CONVERSATION_DEFAULTS: [(&str, bool); 3] = [
    ("progress_updates", true),
    ("request_user_input", true),
    ("next_question", false),
];

/// `session.apply_conversation_settings` (0.2.1): overlay the user's conversation preferences on the agent's
/// config. Returns the keys whose value changed; any non-boolean saved value is ignored so a bad edit cannot break
/// the running conversation.
pub fn apply_conversation_settings(cfg: &mut Map<String, Value>, settings: &Map<String, Value>) -> Vec<String> {
    let mut changed = Vec::new();
    for (key, default) in CONVERSATION_DEFAULTS {
        let value = settings.get(key).cloned().unwrap_or_else(|| Value::Bool(default));
        if value.is_boolean() && cfg.get(key) != Some(&value) {
            cfg.insert(key.to_string(), value);
            changed.push(key.to_string());
        }
    }
    changed
}

/// [`apply_conversation_settings`] over `$FREEHAND_HOME/config.json`. An unreadable or invalid settings file keeps the
/// last good choices (`session.apply_conversation_settings` catches `SettingsError` and returns false).
pub fn apply_conversation_settings_from_disk(cfg: &mut Map<String, Value>) -> Vec<String> {
    let settings = load_settings();
    apply_conversation_settings(cfg, &settings)
}

/// Whether a changed-key list from [`apply_conversation_settings`] calls for a prompt reload (`progress_updates` or
/// `request_user_input` appear in the system prompt).
pub fn conversation_changes_prompt(changed: &[String]) -> bool {
    changed
        .iter()
        .any(|key| key == "progress_updates" || key == "request_user_input")
}

/// `session.SettingsError`: `config.json` is there but cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError(pub String);

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SettingsError {}

/// `session.settings_path()`, re-exported next to its readers.
pub fn settings_path() -> std::path::PathBuf {
    paths::settings_path()
}

/// `session.read_settings`: the person's settings; `{}` when there is no file. A file that
/// is not a JSON object is an error, so that nothing goes on as if the settings were the defaults (and nothing
/// writes over what is in the file).
pub fn read_settings() -> Result<Map<String, Value>, SettingsError> {
    read_settings_under(&paths::home())
}

pub fn read_settings_under(home: &Path) -> Result<Map<String, Value>, SettingsError> {
    let path = paths::settings_path_under(home);
    let text = match freehand_core::fsutil::read_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => {
            return Err(SettingsError(format!(
                "{path} cannot be read ({error}).",
                path = path.display()
            )))
        }
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            return Err(SettingsError(format!(
                "{} is not valid JSON (line {}, column {}: {}). Fix it, or move the file away to start from the \
                 defaults.",
                path.display(),
                error.line(),
                error.column(),
                error
            )))
        }
    };
    let Value::Object(data) = value else {
        return Err(SettingsError(format!(
            "{} must hold a JSON object ({{...}}), not {}. Fix it, or move the file away to start from the defaults.",
            path.display(),
            json_type_name(&value)
        )));
    };
    validate_compaction(&data)?;
    Ok(data)
}

/// Full `compaction.validate` (F25/F90): the strict shape check lives in `freehand_core::config` and is shared with
/// `Config::load`, so both entry points accept and refuse the same objects (unknown keys, model_overrides,
/// positive threshold_tokens, safe-integer bounds).
fn validate_compaction(data: &Map<String, Value>) -> Result<(), SettingsError> {
    let value = data.get("compaction").unwrap_or(&Value::Null);
    freehand_core::config::validate_compaction(value).map_err(|error| SettingsError(format!("{error}.")))
}

/// Read-modify-write `config.json` under `config.lock` (F28/F37): every writer — CLI, TUI, MCP and the web
/// server — takes the same lock, so a concurrent change to another key is never overwritten. Returns the saved
/// document.
pub fn update_settings_under<F: FnOnce(&mut Map<String, Value>)>(
    home: &Path,
    change: F,
) -> io::Result<Map<String, Value>> {
    let lock_path = paths::config_lock_under(home);
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _guard = freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Config,
        &lock_path,
        freehand_core::lock::DEFAULT_TIMEOUTS,
    )
    .map_err(|error| io::Error::new(error.kind(), format!("could not lock settings: {error}")))?;
    let mut data =
        read_settings_under(home).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    change(&mut data);
    write_settings_under(home, &data)?;
    Ok(data)
}

/// [`update_settings_under`] for the machine's own FreeHand home.
pub fn update_settings<F: FnOnce(&mut Map<String, Value>)>(change: F) -> io::Result<Map<String, Value>> {
    update_settings_under(&paths::home(), change)
}

/// `session.load_settings`: the settings, or `{}` when the file cannot be used.
pub fn load_settings() -> Map<String, Value> {
    load_settings_under(&paths::home())
}

pub fn load_settings_under(home: &Path) -> Map<String, Value> {
    read_settings_under(home).unwrap_or_default()
}

/// `session.write_settings`: through a temporary file, so that an interrupted write leaves
/// the old settings. The caller holds the settings lock (`session._settings_lock`) where upstream does.
pub fn write_settings(data: &Map<String, Value>) -> io::Result<()> {
    write_settings_under(&paths::home(), data)
}

pub fn write_settings_under(home: &Path, data: &Map<String, Value>) -> io::Result<()> {
    store::atomic_write_json(&paths::settings_path_under(home), &Value::Object(data.clone()))
}

/// `session.additional_directories` (#968): folders the person added for file completion in this project,
/// including any that are missing now. `settings` is the loaded settings when the caller has them already.
pub fn additional_directories(settings: &Map<String, Value>, project: &Path) -> Vec<PathBuf> {
    let key = project.resolve_self();
    let saved = settings
        .get("additional_directories")
        .and_then(Value::as_object)
        .and_then(|saved| saved.get(&key))
        .and_then(Value::as_array);
    let Some(list) = saved else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for item in list {
        let Some(text) = item.as_str() else { continue };
        let path = PathBuf::from(text);
        // `Path(p).is_absolute()`: a relative entry is ignored, so the picker cannot be moved by a bad edit.
        if path.is_absolute() && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// `session.local_path` (0.2.2): expand only the current user's own home, without looking up other accounts.
///
/// `~`, `~/…` (and `~\…` on Windows) name `Path.home()`; another account (`~name`, `~name/…`) is refused with
/// upstream's `ValueError` message rather than silently treated as a relative folder.
pub fn local_path(raw: &str) -> Result<PathBuf, String> {
    local_path_from(raw, &paths::user_home())
}

fn local_path_from(raw: &str, home: &Path) -> Result<PathBuf, String> {
    if !raw.starts_with('~') {
        return Ok(PathBuf::from(raw));
    }
    let allowed = raw == "~" || raw.starts_with("~/") || (cfg!(windows) && raw.starts_with("~\\"));
    if !allowed {
        return Err("Use ~ for only your own home directory, or give an explicit path.".to_string());
    }
    if raw == "~" {
        return Ok(home.to_path_buf());
    }
    // `Path(str(Path.home()) + raw[1:])`: the part after `~` is joined under the home folder, never replacing it.
    let rest = raw[1..].trim_start_matches(|ch| ch == '/' || (cfg!(windows) && ch == '\\'));
    if rest.is_empty() {
        Ok(home.to_path_buf())
    } else {
        Ok(home.join(rest))
    }
}

/// `session.set_additional_directory`: change the person's file picker without loading configuration from the
/// added folder. Returns the project's folders after the change.
///
/// `raw` is what the person typed: `~` is the home directory, a matching pair of quotes is removed, and the path is
/// taken relative to `cwd`. Removing is allowed for a folder that is gone; adding needs one that is there.
pub fn set_additional_directory(
    project: &Path,
    cwd: &Path,
    raw: &str,
    remove: bool,
) -> Result<Vec<PathBuf>, SettingsError> {
    set_additional_directory_under(&paths::home(), project, cwd, raw, remove)
}

/// [`set_additional_directory`] with FreeHand's home injected, so the write can be tested without touching the
/// person's settings.
pub fn set_additional_directory_under(
    home: &Path,
    project: &Path,
    cwd: &Path,
    raw: &str,
    remove: bool,
) -> Result<Vec<PathBuf>, SettingsError> {
    let mut raw = raw.trim().to_string();
    if raw.chars().count() >= 2 {
        let first = raw.chars().next().unwrap_or_default();
        let last = raw.chars().last().unwrap_or_default();
        if first == last && (first == '"' || first == '\'') {
            raw = raw[1..raw.len() - 1].to_string();
        }
    }
    if raw.is_empty() {
        return Err(SettingsError("Which folder?".to_string()));
    }
    let expanded = local_path(&raw).map_err(|error| SettingsError(format!("Cannot resolve {raw}: {error}")))?;
    let joined = if expanded.is_absolute() {
        expanded.clone()
    } else {
        cwd.join(&expanded)
    };
    let path =
        normalize(&joined).ok_or_else(|| SettingsError(format!("Cannot resolve {raw}: the path cannot be read.")))?;
    let target = match resolve(&path) {
        Ok(target) => target,
        Err(error) => {
            if !remove {
                return Err(SettingsError(format!("Cannot resolve {raw}: {error}")));
            }
            path.clone()
        }
    };
    if !remove && !target.is_dir() {
        return Err(SettingsError(format!("{} is not a folder.", target.display())));
    }
    // `target == project.resolve()`
    let project_key = project.resolve_self();
    if !remove && target.to_string_lossy() == project_key {
        return Err(SettingsError("That is already the project folder.".to_string()));
    }
    let mut outcome: Vec<PathBuf> = Vec::new();
    update_settings_under(home, |data| {
        let mut saved = data
            .get("additional_directories")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut paths = additional_directories(data, project);
        if remove {
            // A saved folder may now be a link to another entry. Prefer the exact saved path.
            let entry = if paths.contains(&path) { &path } else { &target };
            if let Some(index) = paths.iter().position(|known| known == entry) {
                paths.remove(index);
            }
        } else if !paths.contains(&target) {
            paths.push(target.clone());
        }
        let key = project.resolve_self();
        if paths.is_empty() {
            saved.remove(&key);
        } else {
            saved.insert(
                key,
                Value::Array(
                    paths
                        .iter()
                        .map(|path| Value::String(path.to_string_lossy().into_owned()))
                        .collect(),
                ),
            );
        }
        data.insert("additional_directories".to_string(), Value::Object(saved));
        outcome = paths;
    })
    .map_err(|error| SettingsError(format!("{error}")))?;
    Ok(outcome)
}

/// `session.file_search_roots`: `cwd`, then the folders the person added for this project.
///
/// A deleted folder, or one replaced with a link, is left out rather than silently pointing the picker somewhere
/// else: `path.resolve() == path` is the test the reference uses.
pub fn file_search_roots(cwd: &Path, project: Option<&Path>) -> Vec<PathBuf> {
    file_search_roots_with(&load_settings(), cwd, project)
}

/// [`file_search_roots`] with the settings injected, so the rule is a pure function of its inputs.
pub fn file_search_roots_with(settings: &Map<String, Value>, cwd: &Path, project: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = vec![cwd.to_path_buf()];
    let Some(project) = project else {
        return roots;
    };
    for path in additional_directories(settings, project) {
        let usable = path.is_dir() && resolve(&path).map(|target| target == path).unwrap_or(false);
        if usable && !roots.contains(&path) {
            roots.push(path);
        }
    }
    roots
}

/// `Path.resolve()` as these keys use it: the canonical path without the `\\?\` prefix Windows adds.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let resolved = path.canonicalize()?;
    let text = resolved.to_string_lossy().into_owned();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => resolved,
    })
}

/// `project.resolve()` for a key: [`resolve`], or the path itself when it does not exist yet.
trait ResolveSelf {
    fn resolve_self(&self) -> String;
}

impl ResolveSelf for Path {
    fn resolve_self(&self) -> String {
        resolve(self)
            .unwrap_or_else(|_| self.to_path_buf())
            .to_string_lossy()
            .into_owned()
    }
}

/// `os.path.abspath`: make the path absolute and fold `.` and `..` away without touching the disk.
fn normalize(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// `type(data).__name__` for the "must hold a JSON object" sentence.
fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-settings-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_missing_file_is_empty_settings() {
        let home = temp_home("missing");
        assert_eq!(read_settings_under(&home).unwrap(), Map::new());
        assert_eq!(load_settings_under(&home), Map::new());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_file_that_is_not_an_object_is_refused() {
        let home = temp_home("array");
        fs::write(home.join("config.json"), "[]").unwrap();
        let error = read_settings_under(&home).unwrap_err();
        assert!(error.0.contains("must hold a JSON object"), "{error}");
        assert!(error.0.contains("list"), "{error}");
        assert_eq!(load_settings_under(&home), Map::new());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn invalid_json_is_refused_with_line_and_column() {
        let home = temp_home("invalid");
        fs::write(home.join("config.json"), "{\"model\": }").unwrap();
        let error = read_settings_under(&home).unwrap_err();
        assert!(error.0.contains("is not valid JSON (line 1, column"), "{error}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn local_path_expands_only_the_users_own_home() {
        let home = PathBuf::from("H").join("Ada");
        assert_eq!(local_path_from("docs", &home).unwrap(), PathBuf::from("docs"));
        assert_eq!(local_path_from("/tmp/docs", &home).unwrap(), PathBuf::from("/tmp/docs"));
        assert_eq!(local_path_from("~", &home).unwrap(), home);
        assert_eq!(local_path_from("~/", &home).unwrap(), home);
        assert_eq!(local_path_from("~/docs", &home).unwrap(), home.join("docs"));
        assert_eq!(local_path_from("~//docs", &home).unwrap(), home.join("docs"));
        let error = local_path_from("~other/docs", &home).unwrap_err();
        assert_eq!(
            error,
            "Use ~ for only your own home directory, or give an explicit path."
        );
        assert!(local_path_from("~other", &home).is_err());
        if cfg!(windows) {
            assert_eq!(local_path_from("~\\docs", &home).unwrap(), home.join("docs"));
        } else {
            assert!(local_path_from("~\\docs", &home).is_err());
        }
    }

    #[test]
    fn settings_round_trip_through_the_atomic_writer() {
        let home = temp_home("round-trip");
        let mut data = Map::new();
        data.insert("model".to_string(), json!("gpt-6.1-sol"));
        data.insert("service_tier".to_string(), json!("priority"));
        write_settings_under(&home, &data).unwrap();
        let text = freehand_core::fsutil::read_text(home.join("config.json")).unwrap();
        assert!(text.ends_with("}\n"), "{text:?}");
        assert_eq!(read_settings_under(&home).unwrap(), data);
        let leftovers: Vec<_> = fs::read_dir(&home)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary file left behind");
        let _ = fs::remove_dir_all(&home);
    }
}
