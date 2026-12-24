use super::*;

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

