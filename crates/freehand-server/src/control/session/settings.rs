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
