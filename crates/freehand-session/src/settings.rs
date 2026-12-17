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
pub const USER_SETTINGS: [&str; 22] = [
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
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
    "context_prompt",
];

/// `session.PROVIDER_SETTINGS`: copied only when the settings describe the same connection.
pub const PROVIDER_SETTINGS: [&str; 9] = [
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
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

/// Shape check for the `compaction` object (X A9): upstream's validation refuses a non-object or wrong value types;
/// a bad object used to load here and fail later inside the agent run.
fn validate_compaction(data: &Map<String, Value>) -> Result<(), SettingsError> {
    let Some(value) = data.get("compaction") else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let Some(object) = value.as_object() else {
        return Err(SettingsError("compaction must be a JSON object.".to_string()));
    };
    if let Some(enabled) = object.get("enabled") {
        if !enabled.is_boolean() {
            return Err(SettingsError("compaction.enabled must be true or false.".to_string()));
        }
    }
    for key in ["threshold_tokens", "reserve_tokens", "keep_recent_tokens"] {
        if let Some(field) = object.get(key) {
            if field.is_null() {
                continue;
            }
            if field.as_i64().map(|value| value < 0).unwrap_or(true) {
                return Err(SettingsError(format!(
                    "compaction.{key} must be a non-negative integer or null."
                )));
            }
        }
    }
    Ok(())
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
