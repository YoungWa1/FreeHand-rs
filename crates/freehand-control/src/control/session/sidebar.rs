use super::*;
use std::collections::HashMap;

// ----------------------------------------------------------------------------------------------------------------------
// The sidebar: listed sessions, projects, overview

/// `server._interactive`: whether a session's header says it was started for a person (the web/desktop interface).
pub fn is_interactive(info: &Value) -> bool {
    truthy(info.get("interactive"))
}

/// `Hub.sidebar` (`server.Hub.sidebar`, 0.2.1): one sidebar list, paged independently of the polled `overview`.
///
/// The filter runs over the *whole* list before the slice, so a needle also finds rows beyond the first page (and
/// rows whose title was written before the filter existed). `kind` chooses the list:
///
/// * `projects` — every project of `hub.location(query)`, with the session count and the archived count;
/// * `conversations` — every live conversation of any project, pinned first;
/// * `sessions` — the same list narrowed to `path`, which must be present for this kind to be accepted.
///
/// Since 0.2.1 the session lists are read through the hub's `SidebarIndex` with the predicate pushed down: a header
/// that is not an interactive, live conversation of the asked project is never joined with its state files. The
/// rows are built only for the page that is returned. Project rows match by display name or by the folder's own
/// name (`server.project_matches`), so a renamed project is still found by its folder name.
///
/// `offset` and `pages` are read only when they are unsigned integers (`str.isdecimal()`), so `-1`, `1.5` and a
/// missing key all mean 0 / 1; one page is `MAX_LISTED` rows.
pub fn sidebar(hub: &Hub, query: &std::collections::HashMap<String, String>) -> Result<Value, RouteError> {
    let kind = query.get("kind").map(String::as_str).unwrap_or("");
    let needle = query
        .get("q")
        .map(|text| text.trim().to_lowercase())
        .unwrap_or_default();
    let mut data = Map::new();
    if let Some(cwd) = query.get("cwd") {
        data.insert("cwd".to_string(), Value::String(cwd.clone()));
    }
    let no_project = query.get("no_project").map(String::as_str) == Some("1");
    let offset = decimal_of(query.get("offset")).unwrap_or(0);
    let pages = decimal_of(query.get("pages")).unwrap_or(1).max(1);
    let page_size = pages.saturating_mul(MAX_LISTED);
    if kind == "projects" {
        let settings = load_settings(hub.settings_path.as_deref());
        let cwd = location(hub, no_project, &data)?;
        let projects = projects_for_hub(hub, cwd.as_deref(), usize::MAX, &[], None, &settings, false);
        let rows: Vec<Value> = projects
            .iter()
            .map(|project| {
                let mut row = Map::new();
                for name in ["name", "path", "count", "missing", "archived"] {
                    row.insert(name.to_string(), project.get(name).cloned().unwrap_or(Value::Null));
                }
                Value::Object(row)
            })
            .collect();
        let matches: Vec<Value> = if needle.is_empty() {
            rows.clone()
        } else {
            rows.iter()
                .filter(|entry| project_row_matches(entry, &needle))
                .cloned()
                .collect()
        };
        let page: Vec<Value> = matches.iter().skip(offset).take(page_size).cloned().collect();
        return Ok(json!({
            "rows": page,
            "total": rows.len(),
            "matches": matches.len(),
        }));
    }
    if !(kind == "conversations" || (kind == "sessions" && query.get("path").is_some_and(|p| !p.is_empty()))) {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "Choose a sidebar list."));
    }
    let project = if kind == "sessions" {
        query.get("path").cloned()
    } else {
        None
    };
    let include =
        move |info: &Value| is_interactive(info) && !truthy(info.get("archived")) && project_path(info) == project;
    let mut rows = hub.listed_sessions(Some(&include));
    rows.sort_by_key(|info| !truthy(info.get("pinned")));
    let total = rows.len();
    let matches: Vec<Value> = if needle.is_empty() {
        rows
    } else {
        rows.into_iter()
            .filter(|info| {
                info.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect()
    };
    let controllers = hub.controller_snapshot();
    let page: Vec<Value> = matches
        .iter()
        .skip(offset)
        .take(page_size)
        .map(|info| row_named(info, &controllers, None))
        .collect();
    Ok(json!({
        "rows": page,
        "total": total,
        "matches": matches.len(),
    }))
}

/// `project_matches(name, path, needle)` (0.2.1): a sidebar search finds a project by the name it shows (including a
/// saved custom name) or by its folder's own name. The needle is already lowercased by the caller.
fn project_row_matches(entry: &Value, needle: &str) -> bool {
    let name = entry.get("name").and_then(Value::as_str).unwrap_or("");
    let path = entry.get("path").and_then(Value::as_str);
    project_matches(name, path, needle)
}

/// `server.project_matches` (0.2.1).
pub fn project_matches(name: &str, path: Option<&str>, needle: &str) -> bool {
    name.to_lowercase().contains(needle)
        || path.is_some_and(|path| {
            Path::new(path)
                .file_name()
                .map(|part| part.to_string_lossy().to_lowercase())
                .unwrap_or_default()
                .contains(needle)
        })
}

/// `query["offset"] if query.get("offset", "").isdecimal() else 0`: an unsigned decimal only — `-1`, `+1`, `1.0`
/// and a missing key are not one.
fn decimal_of(value: Option<&String>) -> Option<usize> {
    let text = value?;
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<usize>().ok()
}

/// `Hub.file_search_location` (`server.Hub.file_search_location`, 0.2.0): which folder an `@` search reads, and
/// which project's extra folders it shares.
///
/// A session (`?session=`) searches its own `cwd` and shares the extra folders of its *project*, so a worktree
/// searches its own files but still finds what the project added. Without a session the folder is the caller's
/// (`hub.location`) and it is its own project.
pub fn file_search_location(
    hub: &Hub,
    sid: Option<&str>,
    cwd_source: &Map<String, Value>,
) -> Result<(Option<PathBuf>, Option<PathBuf>), RouteError> {
    if let Some(sid) = sid.filter(|sid| !sid.is_empty()) {
        let controller = hub.controller(sid)?;
        let project = read_session(controller.dir()).and_then(|info| project_path(&info));
        return Ok((Some(controller.cwd().to_path_buf()), project.map(PathBuf::from)));
    }
    let cwd = location(hub, false, cwd_source)?;
    Ok((cwd.clone(), cwd))
}

/// `Hub.row` (`server.Hub.row`): a session as the sidebar lists it.
pub fn row(info: &Value, controllers: &std::collections::HashMap<String, Arc<Controller>>) -> Value {
    row_named(info, controllers, None)
}

/// `Hub.row(s, names=None)` (0.2.1): with *names*, the project row shows the saved custom name or the
/// disambiguated display name of `server.project_names` instead of the folder's own basename.
pub fn row_named(
    info: &Value,
    controllers: &std::collections::HashMap<String, Arc<Controller>>,
    names: Option<&HashMap<String, String>>,
) -> Value {
    let id = info.get("id").and_then(Value::as_str).unwrap_or("");
    let folder = project_path(info);
    let custom = folder.as_deref().and_then(|folder| {
        let names = names?;
        names.get(folder).or_else(|| names.get(&folder_key(folder))).cloned()
    });
    let project = custom.unwrap_or_else(|| {
        folder
            .as_deref()
            .and_then(|path| {
                Path::new(path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "No project".to_string())
    });
    let branch = info
        .get("worktree")
        .and_then(|tree| tree.get("branch"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let busy = controllers
        .get(id)
        .map(|controller| controller.busy() || controller.elsewhere())
        .unwrap_or(false);
    // `Hub.row` (0.2.0): `"question_count": sum(len(q["questions"]) for q in c.questions.snapshot()) if c else 0`
    // — how many `request_user_input` questions the sidebar shows as waiting on this conversation.
    let questions = controllers
        .get(id)
        .map(|controller| {
            controller
                .questions()
                .iter()
                .map(|request| request.get("questions").and_then(Value::as_array).map_or(0, Vec::len))
                .sum::<usize>()
        })
        .unwrap_or(0);
    json!({
        "id": id,
        "title": info.get("title").cloned().unwrap_or_else(|| json!("")),
        "updated": info.get("updated").and_then(Value::as_f64).unwrap_or(0.0),
        "asked": info.get("asked").and_then(Value::as_f64).unwrap_or(0.0),
        "project": project,
        "branch": branch,
        "calls": info.get("turns").and_then(Value::as_u64).unwrap_or(0),
        "busy": busy,
        "question_count": questions,
        "pinned": truthy(info.get("pinned")),
        "archived": truthy(info.get("archived")),
    })
}

/// `Hub.listed_sessions` (`server.Hub.listed_sessions`): every session with a turn or a message, newest first.
///
/// With no predicate this walks every folder as `session.all_sessions()` does. With *include*, the hub's
/// `SidebarIndex` caches summaries and checks the predicate against each header before reading state files.
/// A first message still being set up (a busy controller whose folder is not on disk yet) is asked through
/// `session.info(dir, include)` and carries its start time, exactly like upstream.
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
    sort_by_asked(&mut found);
    found
}

fn sort_by_asked(found: &mut [Value]) {
    found.sort_by(|a, b| {
        let left = a.get("asked").and_then(Value::as_f64).unwrap_or(0.0);
        let right = b.get("asked").and_then(Value::as_f64).unwrap_or(0.0);
        right.partial_cmp(&left).unwrap_or(std::cmp::Ordering::Equal)
    });
}

impl Hub {
    /// `Hub.listed_sessions(include)` (0.2.1): one walk for every sidebar list and the search index. *include*
    /// filters on the session header alone (`session.info(d, include=...)`); `None` is the full scan.
    pub fn listed_sessions(&self, include: Option<&dyn Fn(&Value) -> bool>) -> Vec<Value> {
        let root = self.sessions_root();
        let bridge = include.map(|check| move |header: &Map<String, Value>| check(&Value::Object(header.clone())));
        let bridge_ref = bridge
            .as_ref()
            .map(|check| check as &dyn Fn(&Map<String, Value>) -> bool);
        let mut found: Vec<Value> = self
            .sidebar_index
            .read_in(&root, bridge_ref)
            .into_iter()
            .map(Value::Object)
            .collect();
        let known: HashSet<String> = found
            .iter()
            .filter_map(|info| info.get("id").and_then(Value::as_str).map(str::to_string))
            .collect();
        let controllers = self.controller_snapshot();
        let mut starting: Vec<Arc<Controller>> = controllers
            .values()
            .filter(|controller| controller.busy() && !known.contains(&dir_name(controller.dir())))
            .cloned()
            .collect();
        starting.sort_by_key(|controller| dir_name(controller.dir()));
        for controller in starting {
            if let Some(mut info) = super::info(controller.dir(), include) {
                let asked = controller.asked_at();
                if asked != 0.0 {
                    info["asked"] = json!(asked);
                }
                found.push(info);
            }
        }
        sort_by_asked(&mut found);
        found
    }
}

/// `Hub.projects` (`server.Hub.projects`).
/// One spelling for one folder, used only for identity inside the project list.
///
/// `str(Path(...))` on Windows normalises separators, and two spellings of the same directory (`C:/a​`,
/// `C:​​`, a trailing separator) must be one row: otherwise the folder appears twice and both rows take the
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

/// The parts Python's `Path(p).parts` yields, normalised so suffixes compare across spellings on this platform.
fn path_parts(path: &str) -> Vec<String> {
    use std::path::Component;
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Prefix(prefix) => {
                // A NUL cannot appear in a path on any supported platform, so this marker can never be mistaken
                // for a folder whose own name starts with "p" (a real bug: "play/proj" lost its "p").
                parts.push(format!("\u{0}p{}", prefix.as_os_str().to_string_lossy()));
            }
            Component::RootDir => {
                if cfg!(windows) && parts.last().is_some_and(|last| last.starts_with('\u{0}')) {
                    if let Some(last) = parts.last_mut() {
                        last.push('\\');
                    }
                } else {
                    parts.push("/".to_string());
                }
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => parts.push(".".to_string()),
            Component::ParentDir => parts.push("..".to_string()),
        }
    }
    if parts.is_empty() {
        parts.push(path.to_string());
    }
    parts
}

/// `Path(*folders).as_posix()` for the selected path parts.
fn join_parts(parts: &[String]) -> String {
    let Some(first) = parts.first() else {
        return String::new();
    };
    if let Some(prefix) = first.strip_prefix("\u{0}p") {
        let root = prefix.trim_end_matches('\\').replace('\\', "/");
        if parts.len() == 1 {
            return root;
        }
        return format!("{root}/{}", parts[1..].join("/"));
    }
    if first == "/" {
        if parts.len() == 1 {
            return "/".to_string();
        }
        return format!("/{}", parts[1..].join("/"));
    }
    parts.join("/")
}

/// `server.project_names(paths, aliases)` (0.2.1): prefer a saved name, otherwise show just enough parent folders to
/// distinguish the projects. Every project's suffixes are counted, including renamed ones, so editing one label
/// does not change the others.
pub fn project_names(paths: &[String], aliases: &Map<String, Value>) -> HashMap<String, String> {
    let parts: Vec<(String, Vec<String>)> = paths.iter().map(|path| (path.clone(), path_parts(path))).collect();
    let mut counts: HashMap<Vec<String>, usize> = HashMap::new();
    for (_, folders) in &parts {
        for start in 0..folders.len() {
            *counts.entry(folders[start..].to_vec()).or_insert(0) += 1;
        }
    }
    let mut by_key: HashMap<String, String> = HashMap::new();
    for (path, value) in aliases {
        if let Some(name) = value.as_str().filter(|name| !name.is_empty()) {
            by_key.insert(folder_key(path), name.to_string());
        }
    }
    let mut names = HashMap::new();
    for (path, folders) in &parts {
        if let Some(alias) = aliases
            .get(path)
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .or_else(|| by_key.get(&folder_key(path)).map(String::as_str))
        {
            names.insert(path.clone(), alias.to_string());
            continue;
        }
        let mut size = 1usize;
        while size < folders.len() && counts.get(&folders[folders.len() - size..]).copied().unwrap_or(0) > 1 {
            size += 1;
        }
        names.insert(path.clone(), join_parts(&folders[folders.len() - size..]));
    }
    names
}

/// `Hub.projects` over the sessions *found* (or, when `found` is `None`, over the hub's own list filtered on the
/// header). *sessions* `false` leaves the `sessions` key out, which the sidebar's project list and search ask for.
#[allow(clippy::too_many_arguments)]
pub fn projects_for_hub(
    hub: &Hub,
    cwd: Option<&Path>,
    limit: usize,
    every: &[Option<String>],
    found: Option<&[Value]>,
    settings: &Map<String, Value>,
    sessions: bool,
) -> Vec<Value> {
    let owned;
    let found = match found {
        Some(found) => found,
        None => {
            owned = hub.listed_sessions(Some(&|info: &Value| {
                is_interactive(info) && project_path(info).is_some()
            }));
            &owned
        }
    };
    let controllers = hub.controller_snapshot();
    projects_with(cwd, limit, every, found, &controllers, settings, sessions)
}

/// The legacy six-argument `control::projects(...)`: always includes each project's sessions.
pub fn projects(
    cwd: Option<&Path>,
    limit: usize,
    every: &[Option<String>],
    found: &[Value],
    controllers: &std::collections::HashMap<String, Arc<Controller>>,
    settings: &Map<String, Value>,
) -> Vec<Value> {
    projects_with(cwd, limit, every, found, controllers, settings, true)
}

/// `Hub.projects(..., sessions=...)` (0.2.1).
pub fn projects_with(
    cwd: Option<&Path>,
    limit: usize,
    every: &[Option<String>],
    found: &[Value],
    controllers: &std::collections::HashMap<String, Arc<Controller>>,
    settings: &Map<String, Value>,
    sessions: bool,
) -> Vec<Value> {
    let saved = settings
        .get("web_projects")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut rows: HashMap<String, Vec<Value>> = HashMap::new();
    // key -> the first spelling seen, which is what the page displays and what stays in `path`.
    let mut display: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut archived: HashMap<String, u64> = HashMap::new();
    for info in found {
        let Some(folder) = project_path(info) else {
            continue;
        };
        if !is_interactive(info) {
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
        rows.entry(key).or_default().push(info.clone());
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
    let shown_paths: Vec<String> = shown
        .iter()
        .map(|key| display.get(key).cloned().unwrap_or_else(|| key.clone()))
        .collect();
    let aliases = saved
        .get("names")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let names = project_names(&shown_paths, &aliases);
    let names_by_key: HashMap<String, String> = names
        .iter()
        .map(|(path, name)| (folder_key(path), name.clone()))
        .collect();
    shown
        .iter()
        .zip(shown_paths.iter())
        .take(limit.max(1))
        .map(|(key, path)| {
            let listed = rows.get(key).cloned().unwrap_or_default();
            let name = names.get(path).cloned().unwrap_or_else(|| path.clone());
            let take_all = every
                .iter()
                .any(|entry| entry.as_deref().map(folder_key).as_deref() == Some(key.as_str()));
            let mut project = Map::new();
            project.insert("path".into(), json!(path));
            project.insert("name".into(), json!(name));
            project.insert("missing".into(), json!(!Path::new(path).is_dir()));
            project.insert("count".into(), json!(listed.len()));
            project.insert("archived".into(), json!(archived.get(key).copied().unwrap_or(0)));
            if sessions {
                let mut sorted = listed;
                // Stable: pinned first, each part newest first (the list arrived sorted by `asked`).
                sorted.sort_by_key(|info| !truthy(info.get("pinned")));
                let page: Vec<Value> = if take_all {
                    sorted.clone()
                } else {
                    sorted.iter().take(MAX_LISTED).cloned().collect()
                };
                let rows: Vec<Value> = page
                    .iter()
                    .map(|info| row_named(info, controllers, Some(&names_by_key)))
                    .collect();
                project.insert("sessions".into(), Value::Array(rows));
            }
            Value::Object(project)
        })
        .collect()
}

impl Hub {
    /// `Hub.list_project` (0.2.1): put a folder on the sidebar list or hide it. The save edits the existing
    /// `web_projects` object in place, so a project's saved `names` (0.2.1) survive adding or removing another folder.
    pub fn list_project(&self, raw: Option<&Value>, listed: bool) -> Result<String, RouteError> {
        let path = if listed {
            let raw = raw
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
            folder(self, raw.as_deref())?.to_string_lossy().into_owned()
        } else {
            raw.and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .unwrap_or("")
                .to_string()
        };
        if path.is_empty() {
            return Err(RouteError::api(StatusCode::BAD_REQUEST, "Which folder?"));
        }
        let Some(settings_path) = self.settings_path.clone() else {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "There is no settings file to remember this project in.",
            ));
        };
        edit_settings(&settings_path, |settings| {
            let mut saved = settings
                .get("web_projects")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for key in ["added", "hidden"] {
                let without: Vec<Value> = saved
                    .get(key)
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter(|item| item.as_str() != Some(path.as_str()))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                saved.insert(key.to_string(), Value::Array(without));
            }
            let target = if listed { "added" } else { "hidden" };
            if let Some(Value::Array(items)) = saved.get_mut(target) {
                items.push(Value::String(path.clone()));
            }
            settings.insert("web_projects".to_string(), Value::Object(saved));
        })?;
        Ok(path)
    }

    /// `Hub.rename_project` (0.2.1): only the sidebar label changes; a project's identity is still its folder.
    /// An empty name clears the custom label, so the disambiguated folder name shows again.
    pub fn rename_project(&self, raw: Option<&Value>, name: Option<&Value>) -> Result<(), RouteError> {
        let Some(raw) = raw.and_then(Value::as_str).filter(|raw| !raw.trim().is_empty()) else {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Provide a project path and name.",
            ));
        };
        let Some(name) = name.and_then(Value::as_str) else {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Provide a project path and name.",
            ));
        };
        let path = folder(self, Some(raw))?.to_string_lossy().into_owned();
        let name = name.trim().to_string();
        let Some(settings_path) = self.settings_path.clone() else {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "There is no settings file to remember this project in.",
            ));
        };
        edit_settings(&settings_path, |settings| {
            let mut saved = settings
                .get("web_projects")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut names = saved
                .get("names")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if name.is_empty() {
                names.remove(&path);
                // Also drop a spelling of the same folder saved by another route (trailing slash, `/` on Windows).
                let key = folder_key(&path);
                names.retain(|saved_path, _| folder_key(saved_path) != key);
            } else {
                names.insert(path.clone(), Value::String(name.clone()));
            }
            saved.insert("names".to_string(), Value::Object(names));
            settings.insert("web_projects".to_string(), Value::Object(saved));
        })
    }
}

// `session.SidebarIndex` (0.2.1): the single implementation lives in `freehand-session`, shared with the
// session listing views. The hub's predicate is translated to the header map that index filters on.
pub use freehand_session::sidebar::SidebarIndex;

/// `server.sidebar_limits` (0.2.1): how many recent rows each sidebar list shows (`web_sidebar_limits`).
/// Only the three known lists, integers only, between 1 and `MAX_LISTED`; anything else is ignored.
pub fn sidebar_limits(value: Option<&Value>) -> Value {
    let Some(map) = value.and_then(Value::as_object) else {
        return json!({});
    };
    let mut out = Map::new();
    for key in ["conversations", "sessions", "projects"] {
        if let Some(n) = map.get(key).and_then(Value::as_i64) {
            if (1..=MAX_LISTED as i64).contains(&n) {
                out.insert(key.to_string(), Value::from(n));
            }
        }
    }
    Value::Object(out)
}
