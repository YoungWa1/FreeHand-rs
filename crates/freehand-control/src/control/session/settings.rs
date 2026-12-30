use super::*;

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
pub(crate) fn settings_lock(path: &Path) -> Result<freehand_core::lock::LockGuard, RouteError> {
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
pub(crate) fn write_settings_unlocked(path: &Path, data: &Map<String, Value>) -> Result<(), RouteError> {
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
    trust_at(&project_key(cwd), settings)
}

/// `session.trust(cwd, project)` (0.2.0): the same answer with the project key already worked out. `overview`
/// computes it once — `git_root` is a subprocess, and asking it three times on every sidebar refresh was the
/// Windows slowdown #1083.
pub fn trust_at(project: &str, settings: &Map<String, Value>) -> Option<bool> {
    let level = settings
        .get("projects")
        .and_then(Value::as_object)
        .and_then(|projects| projects.get(project))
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

/// `session.CONVERSATION_DEFAULTS` / `conversation_changes_prompt` (0.2.1): the shared definitions live in
/// `freehand-session`, so the server, the CLI and this crate cannot drift apart.
pub use freehand_session::settings::{conversation_changes_prompt, CONVERSATION_DEFAULTS};

/// `session.apply_conversation_settings` over a JSON config `Value`: the shared overlay from
/// `freehand_session::settings`, with the agent's config as its map.
pub fn apply_conversation_settings(cfg: &mut Value, settings: &Map<String, Value>) -> Vec<String> {
    match cfg.as_object_mut() {
        Some(map) => freehand_session::settings::apply_conversation_settings(map, settings),
        None => Vec::new(),
    }
}

impl Controller {
    /// `session.apply_conversation_settings` (0.2.1) over the controller's live settings: overlay the
    /// conversation preferences and reload the prompt when `progress_updates` / `request_user_input` moved.
    pub(crate) fn overlay_conversation_settings(&self) {
        // `session.apply_conversation_settings`: a broken settings file keeps the last good choices; it must not
        // silently reset every open conversation to the defaults.
        let Ok(settings) = read_settings(self.settings_path.as_deref()) else {
            return;
        };
        let mut runtime = self.lock_runtime();
        if let Some(agent) = runtime.agent.as_mut() {
            let changed = apply_conversation_settings(&mut agent.cfg, &settings);
            if conversation_changes_prompt(&changed) {
                agent.reload_prompt();
            }
        }
    }

    /// `control.Controller.refresh_conversation_settings` (0.2.1): pick up the user's conversation
    /// preferences between turns. A move of `progress_updates` or `request_user_input` reloads the prompt;
    /// turning `next_question` off stops a running suggestion; listeners are told the flags changed.
    pub fn refresh_conversation_settings(&self) {
        if self.closed() || self.busy() {
            return;
        }
        let Ok(settings) = read_settings(self.settings_path.as_deref()) else {
            return;
        };
        let (changed, was_enabled, enabled) = {
            let mut runtime = self.lock_runtime();
            let Some(agent) = runtime.agent.as_mut() else {
                return;
            };
            let was_enabled = agent.cfg.get("next_question") == Some(&Value::Bool(true));
            let changed = apply_conversation_settings(&mut agent.cfg, &settings);
            if conversation_changes_prompt(&changed) {
                agent.reload_prompt();
            }
            let enabled = agent.cfg.get("next_question") == Some(&Value::Bool(true));
            (changed, was_enabled, enabled)
        };
        if changed.is_empty() {
            return;
        }
        if was_enabled && !enabled {
            lock_or_recover(&self.suggestions).cancel_running();
        }
        if self.listeners() > 0 {
            let state = self.state();
            self.emit(json!({"type": "flags", "state": state}));
        }
    }
}

impl Controller {
    /// `session.custom_context_block()` (0.2.1) over the controller's live settings: the block put in front of a
    /// later message, or "".
    pub(crate) fn custom_context_block(&self) -> String {
        freehand_session::skills::custom_context_block(&load_settings(self.settings_path.as_deref()))
    }
}

/// `server.TEXT_SETTINGS` in `POST /api/settings` (0.2.1): `custom_context` is null or a string of at most
/// [`freehand_session::skills::CUSTOM_CONTEXT_MAX`] characters; surrounding space is dropped and an empty string
/// means "remove". Every other key is returned unchanged for the caller's own validation.
pub fn clean_text_setting(key: &str, value: Value) -> Result<Value, String> {
    if key != "custom_context" {
        return Ok(value);
    }
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(text) => {
            if text.chars().count() > freehand_session::skills::CUSTOM_CONTEXT_MAX {
                return Err(format!(
                    "{key} is at most {} characters.",
                    freehand_session::skills::CUSTOM_CONTEXT_MAX
                ));
            }
            let trimmed = text.trim();
            Ok(if trimmed.is_empty() {
                Value::Null
            } else {
                Value::String(trimmed.to_string())
            })
        }
        _ => Err(format!("{key} cannot be set to that here.")),
    }
}
