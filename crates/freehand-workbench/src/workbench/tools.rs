use super::*;

// ---------------------------------------------------------------------------------------------------------------
// Small helpers

/// Python `Path.resolve()`: symlinks resolved and `..` removed, for paths that do not exist yet too. On Windows the
/// `\\?\` prefix `canonicalize` adds is stripped, because `Path.resolve()` does not keep it.
///
/// The implementation lives in [`freehand_core::paths::resolve`] and used to be a line-for-line copy here; this stays
/// as the workbench's name for it so the port keeps one resolver. New code should use [`safe_path::SafePath`], which
/// additionally carries the Python comparison rules.
pub fn py_resolve(path: &Path) -> PathBuf {
    freehand_core::paths::resolve(path)
}

/// `workbench.require`: any failure reads as an empty object.
pub fn read_json(path: &Path) -> Map<String, Value> {
    let text = match freehand_core::fsutil::read_text(path) {
        Ok(text) => text,
        Err(_) => return Map::new(),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// `workbench.read_json`: a path under `root`, with the same three refusals.
pub fn inside(root: &Path, raw: &str, exists: bool) -> Result<PathBuf, ActionError> {
    if raw.chars().any(|c| (c as u32) < 32) {
        return Err(ActionError::bad("Invalid path."));
    }
    let root = safe_path::SafePath::resolve(root);
    let path = root.join(raw);
    // `path == root or root in path.parents` (`workbench.inside`): Python's comparison, not `Path::starts_with`.
    if !path.below(&root) {
        return Err(ActionError {
            status: 403,
            message: "That path is outside this working folder.".to_string(),
            code: "workbench",
        });
    }
    if exists && !path.as_path().exists() {
        return Err(ActionError {
            status: 404,
            message: "That path no longer exists.".to_string(),
            code: "workbench",
        });
    }
    Ok(path.into_path_buf())
}

/// `workbench.git_entry`: a path Git is about to act on, from the path the person selected.
///
/// Git tracks the link at the selected path, so its target may be missing or outside the repository: the entry
/// itself is therefore never resolved, and only the folder it sits in is. `..` is refused outright rather than
/// folded, and the entry must be inside *root* by Python's comparison (case and separator spelling ignored).
pub fn git_entry(root: &Path, raw: &str) -> Result<PathBuf, ActionError> {
    if raw.chars().any(|c| (c as u32) < 32) {
        return Err(ActionError::bad("Invalid path."));
    }
    let root = safe_path::SafePath::resolve(root);
    // `root / raw`: an absolute `raw` replaces the root, as `Path.__truediv__` does.
    let path = root.as_path().join(raw);
    let outside = || ActionError {
        status: 403,
        message: "That path is outside this working folder.".to_string(),
        code: "workbench",
    };
    // `path.is_relative_to(root) and ".." not in path.parts`
    let below = path.strip_prefix(root.as_path()).is_ok_and(|rest| {
        !rest
            .to_string_lossy()
            .replace('\\', "/")
            .split('/')
            .any(|part| part == "..")
    });
    if !below {
        return Err(outside());
    }
    // `path == root or path.parent.resolve() == path.parent`: a folder that is itself a link is not one Git will
    // walk through to reach the entry.
    let is_root = freehand_core::paths::compare_key(&path.to_string_lossy()) == root.key();
    if !is_root {
        let parent = path.parent().unwrap_or(root.as_path());
        if safe_path::SafePath::resolve(parent).key() != freehand_core::paths::compare_key(&parent.to_string_lossy()) {
            return Err(ActionError {
                status: 403,
                message: "Git does not traverse symbolic links.".to_string(),
                code: "workbench",
            });
        }
    }
    Ok(path)
}

/// `workbench.inside`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inventory {
    pub size: u64,
    pub count: u64,
    pub cut: bool,
}

pub fn inventory(root: &Path) -> Inventory {
    let mut size = 0u64;
    let mut count = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                size += meta.len();
                count += 1;
            }
            if count >= INVENTORY_FILES_LIMIT {
                return Inventory { size, count, cut: true };
            }
        }
    }
    Inventory {
        size,
        count,
        cut: false,
    }
}

/// `shutil.which(program)`: the path a program would run from, or `None`. `PATH` plus `PATHEXT` on Windows; a name
/// that already carries a path separator is used as-is.
pub fn which_path(program: &str) -> Option<PathBuf> {
    let direct = Path::new(program);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string())
            .split(';')
            .filter(|ext| !ext.is_empty())
            .map(|ext| ext.to_string())
            .collect()
    } else {
        vec![String::new()]
    };
    for folder in std::env::split_paths(&path) {
        for extension in &extensions {
            let candidate = folder.join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Whether a program is on `PATH`; [`which_path`] answers the same question with the path it would run.
pub fn which(program: &str) -> bool {
    which_path(program).is_some()
}

/// `shutil.disk_usage(auth.home()).free` (`workbench.Workbench.context`).
#[cfg(windows)]
pub fn disk_free(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(directory: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the output points at a stack `u64` and the
    // null total/free pointers are allowed; the result is checked.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        available
    } else {
        0
    }
}

#[cfg(not(windows))]
pub fn disk_free(_path: &Path) -> u64 {
    0
}

/// `session.read_settings`: `{}` when there is no file, an error when it cannot be used.
pub fn read_settings(home: &Path) -> Result<Map<String, Value>, String> {
    let path = home.join("config.json");
    let text = match freehand_core::fsutil::read_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(format!("{} cannot be read ({error}).", path.display())),
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        format!(
            "{} is not valid JSON (line {}, column {}: {error}). Fix it, or move the file away to start from the \
             defaults.",
            path.display(),
            error.line(),
            error.column()
        )
    })?;
    match value {
        Value::Object(map) => Ok(map),
        other => {
            let kind = match other {
                Value::Array(_) => "list",
                Value::Bool(_) => "bool",
                Value::Number(_) => "int",
                Value::String(_) => "str",
                _ => "null",
            };
            Err(format!(
                "{} must hold a JSON object ({{...}}), not {kind}. Fix it, or move the file away to start from the \
                 defaults.",
                path.display()
            ))
        }
    }
}

/// `session.load_settings`: a broken file reads as `{}`.
pub fn load_settings(home: &Path) -> Map<String, Value> {
    read_settings(home).unwrap_or_default()
}

/// `workbench_state.size()` (`workbench_state.size`): file bytes, 0 when absent.
pub fn ui_state_size(home: &Path) -> u64 {
    std::fs::metadata(home.join("workbench.sqlite3"))
        .map(|meta| meta.len())
        .unwrap_or(0)
}

/// Open the workbench database, once, the same way for every caller.
///
/// Before this existed, both callers opened the file, set `busy_timeout` and re-ran `CREATE TABLE IF NOT EXISTS` on
/// every call, with no `journal_mode` and no schema version. WAL is what lets the desktop shell (a reader) and the CLI
/// (a writer) work at the same time without one of them blocking on `busy_timeout`; `user_version` is what makes a
/// schema change possible to ship at all. `synchronous=NORMAL` is the usual pair for WAL: the database stays
/// crash-consistent, and only the very last transaction can be lost on a power cut, which is the right trade for
/// scroll position and draft revisions.
pub(super) fn open_workbench_db(home: &Path) -> Result<rusqlite::Connection, ActionError> {
    if std::fs::create_dir_all(home).is_err() {
        return Err(ActionError::unexpected("cannot create the FreeHand home"));
    }
    let path = home.join("workbench.sqlite3");
    let connection =
        rusqlite::Connection::open(&path).map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let _ = connection.busy_timeout(Duration::from_secs(10));
    // `PRAGMA journal_mode` answers with the mode in effect, so it is a query rather than a batch statement.
    let _: String = connection
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let _ = connection.execute_batch("PRAGMA synchronous=NORMAL");
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS ui (key TEXT PRIMARY KEY, value TEXT NOT NULL);\
             CREATE TABLE IF NOT EXISTS revisions (key TEXT, client TEXT, seq INTEGER, PRIMARY KEY (key, client));",
        )
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    // Schema version: 0 means "created by an older build"; the tables above are the only shape that has ever existed,
    // so declaring 1 is the migration.
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    if version == 0 {
        let _ = connection.execute_batch("PRAGMA user_version=1");
    }
    Ok(connection)
}

/// `workbench_state.read()` (`workbench_state.connect`): the `ui` table as a string map. The tables are created the
/// way `connect()` creates them, so a first read leaves a usable database behind.
pub fn ui_state_read(home: &Path) -> Result<BTreeMap<String, String>, ActionError> {
    if std::fs::create_dir_all(home).is_err() {
        return Err(ActionError::unexpected("cannot create the FreeHand home"));
    }
    let connection = open_workbench_db(home)?;
    let mut statement = connection
        .prepare("SELECT key, value FROM ui")
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let rows = statement
        .query_map([], |row| {
            let key: String = row.get(0)?;
            let value: String = row.get(1)?;
            Ok((key, value))
        })
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let mut state = BTreeMap::new();
    for row in rows {
        let (key, value) = row.map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
        state.insert(key, value);
    }
    Ok(state)
}

/// `workbench_state.patch()` (`workbench_state.patch`): merge drafts under the `ui` table, one revision row per
/// `(key, client)`. Everything runs in one `BEGIN IMMEDIATE` transaction, so a size refusal leaves no half a save
/// behind (`docs/06-impl-extras.md` §1.7).
pub fn ui_state_patch(
    home: &Path,
    changes: Option<&Value>,
    client: Option<&Value>,
    seq: Option<&Value>,
) -> Result<(), ActionError> {
    let invalid_patch = || ActionError::bad("Invalid UI state patch.");
    let changes = match changes {
        Some(Value::Object(map)) if map.len() <= 100 => map,
        _ => return Err(invalid_patch()),
    };
    // `data.get("client", "")`: absent is the no-revision client; an explicit null is not a string.
    let client = match client {
        None => "",
        Some(Value::String(text)) if text.chars().count() <= 80 => text.as_str(),
        _ => return Err(ActionError::bad("Invalid draft revision.")),
    };
    // `type(seq) is int`: a JSON float or bool is not an int, even though `bool` subclasses `int` in Python.
    let seq = match seq {
        None => 0,
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => match number.as_i64() {
            Some(value) if value >= 0 => value,
            _ => return Err(ActionError::bad("Invalid draft revision.")),
        },
        _ => return Err(ActionError::bad("Invalid draft revision.")),
    };
    if std::fs::create_dir_all(home).is_err() {
        return Err(ActionError::unexpected("cannot create the FreeHand home"));
    }
    let mut connection = open_workbench_db(home)?;
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    apply_ui_patch(&transaction, changes, client, seq)?;
    transaction
        .commit()
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))
}

pub(super) fn apply_ui_patch(
    transaction: &rusqlite::Transaction<'_>,
    changes: &Map<String, Value>,
    client: &str,
    seq: i64,
) -> Result<(), ActionError> {
    let sqlite = |error: rusqlite::Error| ActionError::unexpected(format!("sqlite: {error}"));
    let newer = |key: &str| -> Result<bool, ActionError> {
        if client.is_empty() {
            return Ok(true);
        }
        let old: Option<i64> = transaction
            .query_row(
                "SELECT seq FROM revisions WHERE key = ?1 AND client = ?2",
                (key, client),
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite)?;
        if old.map(|value| value >= seq).unwrap_or(false) {
            return Ok(false);
        }
        transaction
            .execute(
                "INSERT OR REPLACE INTO revisions VALUES (?1, ?2, ?3)",
                (key, client, seq),
            )
            .map_err(sqlite)?;
        Ok(true)
    };
    for (key, value) in changes {
        if key.chars().count() > 200 || !(key.starts_with("freehand.") || UI_STATE_KEYS.contains(&key.as_str())) {
            return Err(ActionError::bad("Unknown UI state key."));
        }
        let stored: Value = if let Value::Object(drafts) = value {
            let old: Option<String> = transaction
                .query_row("SELECT value FROM ui WHERE key = ?1", [key], |row| row.get(0))
                .optional()
                .map_err(sqlite)?;
            let mut merged = old
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            for (name, item) in drafts {
                if !newer(&format!("{key}\u{1f}{name}"))? {
                    continue;
                }
                // The browser evicts the oldest text drafts in key order, including after a reload.
                if item.is_null() || key == "freehand.drafts" {
                    merged.remove(name);
                }
                if !item.is_null() {
                    merged.insert(name.clone(), item.clone());
                }
            }
            Value::String(Value::Object(merged).to_string())
        } else {
            if !newer(key)? {
                continue;
            }
            value.clone()
        };
        match &stored {
            Value::Null => {
                transaction
                    .execute("DELETE FROM ui WHERE key = ?1", [key])
                    .map_err(sqlite)?;
            }
            Value::String(text) if text.len() <= UI_STATE_LIMIT => {
                transaction
                    .execute("INSERT OR REPLACE INTO ui VALUES (?1, ?2)", (key, text))
                    .map_err(sqlite)?;
            }
            _ => return Err(ActionError::bad("UI state is too large or invalid.")),
        }
    }
    let size: i64 = transaction
        .query_row(
            "SELECT COALESCE(SUM(length(CAST(value AS BLOB))), 0) FROM ui",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if size > UI_STATE_TOTAL as i64 {
        return Err(ActionError::bad(
            "Saved drafts exceed 96 MB. Remove some attachments before saving more.",
        ));
    }
    Ok(())
}

/// `session.write_settings`: `config.json` through a temporary file, `indent=1` and
/// `ensure_ascii=False`, so an interrupted write leaves the old file.
pub fn write_settings(home: &Path, data: &Map<String, Value>) -> std::io::Result<()> {
    std::fs::create_dir_all(home)?;
    let path = home.join("config.json");
    let text = freehand_agent::transcript::py_dumps_indent(&Value::Object(data.clone()));
    // `config.json` is shared by the CLI, the server and the desktop shell: unique temporary, flushed before the
    // rename (`freehand_core::fsutil`).
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
}

/// `workbench.locked()` (`workbench.locked`): a session working in that folder. The port uses its own cross-platform
/// `session.lock` (`LockFileEx` on Windows / `flock` elsewhere), so unlike the Python source this answers on every
/// platform what `freehand_core::lock::busy` observes (F39).
pub fn locked_session(dir: &Path) -> bool {
    freehand_core::lock::busy(&freehand_session::paths::session_lock(dir)).unwrap_or(false)
}

/// `session.info`.
pub fn session_info(dir: &Path) -> Option<Value> {
    let body = read_json(&dir.join("session.json"));
    if body.is_empty() {
        return None;
    }
    let meta_path = dir.join(".state").join("meta.json");
    let meta = read_json(&meta_path);
    let has_meta = !meta.is_empty();
    let mut info = body;
    info.insert("turns".into(), meta.get("turn").cloned().unwrap_or_else(|| json!(0)));
    let updated = if has_meta {
        mtime(&meta_path)
    } else {
        mtime(&dir.join("session.json"))
    };
    info.insert("updated".into(), json!(updated));
    let (asked, has_messages) = messages_asked(dir);
    info.insert("asked".into(), json!(asked));
    info.insert("has_messages".into(), json!(has_messages));
    let asked = if asked == 0.0 { updated } else { asked };
    info.insert("asked".into(), json!(asked));
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    info.insert(
        "title".into(),
        Value::String(if title.is_empty() { first_user_text(dir) } else { title }),
    );
    info.insert("path".into(), Value::String(dir.to_string_lossy().into_owned()));
    info.insert("meta".into(), Value::Object(meta));
    Some(Value::Object(info))
}

pub(super) fn messages_asked(dir: &Path) -> (f64, bool) {
    let path = dir.join("messages.json");
    let text = match freehand_core::fsutil::read_text(path) {
        Ok(text) => text,
        Err(_) => return (0.0, false),
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return (0.0, false),
    };
    let Some(items) = value.as_array() else {
        return (0.0, false);
    };
    let Some(last) = items.last() else { return (0.0, false) };
    let Some(time) = last.get("time").and_then(Value::as_f64) else {
        return (0.0, false);
    };
    (time, true)
}

pub(super) fn mtime(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

pub(super) fn first_user_text(dir: &Path) -> String {
    let path = dir.join("transcript.json");
    let Ok(text) = freehand_core::fsutil::read_text(path) else {
        return String::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return String::new();
    };
    let Some(items) = value.get("items").and_then(Value::as_array) else {
        return String::new();
    };
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let content = item.get("content");
        let text = match content {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>(),
            _ => String::new(),
        };
        if text.trim().is_empty() {
            continue;
        }
        let after = text.rsplit("</context>").next().unwrap_or(&text).trim();
        let first = after.lines().next().unwrap_or_default();
        return clip_title(first);
    }
    String::new()
}

pub(super) fn clip_title(line: &str) -> String {
    // `session.clip_title`: the one implementation lives in `freehand_session::store`.
    freehand_session::store::clip_title(line)
}

/// `workbench.all_records`.
pub fn all_records(home: &Path, trash: bool) -> Vec<Value> {
    let root = home.join(if trash { "trash" } else { "sessions" });
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if !kind.is_dir() || kind.is_symlink() {
            continue;
        }
        if !path.join("session.json").is_file() {
            continue;
        }
        let Some(mut info) = session_info(&path) else { continue };
        if let Some(map) = info.as_object_mut() {
            map.insert(
                "id".into(),
                Value::String(entry.file_name().to_string_lossy().into_owned()),
            );
            map.insert("trash".into(), Value::Bool(trash));
        }
        records.push(info);
    }
    records
}
