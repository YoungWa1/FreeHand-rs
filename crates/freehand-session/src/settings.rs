//! The person's settings: `config.json` under `$FREEHAND_HOME` and the two key lists `new_config` copies.
//!
//! Ported from `session.PROVIDER_SETTINGS` (`USER_SETTINGS`, `PROVIDER_SETTINGS`), `session.PROVIDER_SETTINGS`
//! (`SettingsError`, `read_settings`, `load_settings`) and `session.PROVIDER_SETTINGS` (`write_settings` through a
//! temporary file). `compaction` is shape-checked here (`validate_compaction`, X A9); the other keys pass through.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde_json::{Map, Value};

use crate::paths;
use crate::store;

/// `session.USER_SETTINGS`: what a session copies from the settings as they are.
pub const USER_SETTINGS: [&str; 25] = [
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
    let text = match fs::read_to_string(&path) {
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
    fn settings_round_trip_through_the_atomic_writer() {
        let home = temp_home("round-trip");
        let mut data = Map::new();
        data.insert("model".to_string(), json!("gpt-6.1-sol"));
        data.insert("service_tier".to_string(), json!("priority"));
        write_settings_under(&home, &data).unwrap();
        let text = fs::read_to_string(home.join("config.json")).unwrap();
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
