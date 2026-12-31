use freehand_core::keys as k;

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Files and small helpers

pub(crate) fn string_field(cfg: &Map<String, Value>, key: &str) -> String {
    cfg.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

pub(crate) fn read_settings() -> Map<String, Value> {
    freehand_core::fsutil::read_text(paths::settings_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// Write one settings key, leaving everything else in `config.json` as it was.
pub(crate) fn save_setting(key: &str, value: Value) {
    // The locked read-modify-write shared with the web server and MCP commands (F28/F37).
    let _ = freehand_session::settings::update_settings(|settings| {
        settings.insert(key.to_string(), value);
    });
}

/// The person's home directory, which `snapshots.rs` compares against to switch undo off in `~`.
pub(crate) fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// `session.cwd` is stored as text; compare it through `Path` so slashes and case do not create false rows.
pub(crate) fn same_path(left: &str, right: &Path) -> bool {
    let left = Path::new(left);
    left == right || store::normalize_cwd(left).eq_ignore_ascii_case(&store::normalize_cwd(right))
}

/// The person's messages as `(text, time)`, from the journal's timeline (`control.history`).
/// `connections.saved_models(cfg)` (`connections.saved_models`): a profile's model list when the profile still names
/// the same service. A profile without a list, or one whose endpoint changed, falls through to discovery.
pub(crate) fn saved_models(cfg: &Map<String, Value>) -> Option<Vec<String>> {
    let settings = read_settings();
    let profiles = settings.get(k::CONNECTIONS).and_then(Value::as_object)?;
    let profile = profiles.get(cfg.get(k::CONNECTION_ID).and_then(Value::as_str)?)?;
    let models = profile.get("models").and_then(Value::as_array)?;
    let models: Vec<String> = models
        .iter()
        .filter_map(Value::as_str)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .collect();
    if models.is_empty() {
        return None;
    }
    let config = profile.get("config").and_then(Value::as_object)?;
    for key in ["provider", "api_base", "api_key_env", "auth", "gateway"] {
        if cfg.get(key) != config.get(key) {
            return None;
        }
    }
    Some(models)
}

pub(crate) fn user_timeline(dir: &Path) -> Vec<(String, f64)> {
    let history = freehand_control::control::history(dir);
    history
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| {
            EventKind::from_str(entry.get("type").and_then(Value::as_str).unwrap_or("")) == Some(EventKind::User)
                && !entry.get("queued").and_then(Value::as_bool).unwrap_or(false)
        })
        .map(|entry| {
            (
                entry.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                entry.get("at").and_then(Value::as_f64).unwrap_or(0.0),
            )
        })
        .collect()
}

pub(crate) fn message_records(dir: &Path) -> Vec<Value> {
    freehand_core::fsutil::read_text(paths::messages_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
}

pub(crate) fn write_message_records(dir: &Path, records: &[Value]) {
    let _ = freehand_session::store::atomic_write_json(&paths::messages_json(dir), &Value::Array(records.to_vec()));
}

pub(crate) fn read_meta(dir: &Path) -> Value {
    freehand_core::fsutil::read_text(paths::meta_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

pub(crate) fn ago(then: f64) -> String {
    let now = wall_secs();
    if then <= 0.0 || now <= then {
        return String::new();
    }
    let seconds = (now - then) as i64;
    if seconds < 60 {
        "just now".to_string()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
}

pub(crate) fn transcript_items(dir: &Path) -> Option<Vec<Value>> {
    let text = freehand_core::fsutil::read_text(paths::transcript_json(dir)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.as_array().cloned()
}

/// The assistant's text items, oldest first (`ui.Interactive.login_chatgpt`).
pub(crate) fn assistant_texts(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for item in transcript_items(dir).unwrap_or_default() {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "assistant" {
            continue;
        }
        let text = match item.get("content") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        };
        if !text.is_empty() {
            out.push(text);
        }
    }
    out
}

/// One row of a snapshot `diff_report` (`{"status": "M", "path": …, "binary": …, "added": …}`).
pub(crate) fn file_change(row: &Value) -> Option<FileChange> {
    let path = row.get("path").and_then(Value::as_str)?.to_string();
    let status = row
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("M")
        .chars()
        .next()
        .unwrap_or('M');
    let binary = row.get("binary").and_then(Value::as_bool).unwrap_or(false);
    Some(FileChange {
        status,
        path,
        added: (!binary).then(|| row.get("added").and_then(Value::as_u64).unwrap_or(0)),
        removed: (!binary).then(|| row.get("deleted").and_then(Value::as_u64).unwrap_or(0)),
    })
}
