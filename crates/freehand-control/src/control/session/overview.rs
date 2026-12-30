use super::*;
use std::collections::HashMap;

/// `Hub.overview` (`server.Hub.overview`, 0.2.1): the one document `GET /api/state` returns.
///
/// The interactive sessions are read once through the hub's `SidebarIndex` with the `_interactive` predicate pushed
/// down to the header; projects are named by `project_names` (saved names or disambiguated folder paths); a renamed
/// project's `project_name` is reported for the current folder; and `activity` keeps a running conversation that
/// fell off the first page visible while it finishes, without sending the whole history each poll.
pub fn overview(hub: &Hub, cwd: Option<&Path>, limit: usize, every: &[Option<String>]) -> Value {
    let settings = load_settings(hub.settings_path.as_deref());
    let found = hub.listed_sessions(Some(&|info: &Value| is_interactive(info)));
    let controllers = hub.controller_snapshot();
    let all_projects = projects_for_hub(hub, cwd, usize::MAX, every, Some(&found), &settings, true);
    let names: HashMap<String, String> = all_projects
        .iter()
        .filter_map(|project| {
            Some((
                project.get("path")?.as_str()?.to_string(),
                project.get("name")?.as_str()?.to_string(),
            ))
        })
        .collect();
    let names_by_key: HashMap<String, String> = names
        .iter()
        .map(|(path, name)| (folder_key(path), name.clone()))
        .collect();
    let has_project = |folder: &str| names.contains_key(folder) || names_by_key.contains_key(&folder_key(folder));

    let loose: Vec<&Value> = found
        .iter()
        .filter(|info| is_interactive(info) && project_path(info).is_none())
        .collect();
    let archived_loose = loose.iter().filter(|info| truthy(info.get("archived"))).count() as u64;
    let mut loose_summaries: Vec<Value> = loose
        .iter()
        .filter(|info| !truthy(info.get("archived")))
        .map(|info| (*info).clone())
        .collect();
    loose_summaries.sort_by_key(|info| !truthy(info.get("pinned")));
    let no_project_list: Vec<Value> = if every.iter().any(Option::is_none) {
        loose_summaries.clone()
    } else {
        loose_summaries.iter().take(MAX_LISTED).cloned().collect()
    };
    let no_project_sessions: Vec<Value> = no_project_list
        .iter()
        .map(|info| row_named(info, &controllers, None))
        .collect();
    let no_project = json!({
        "path": null,
        "name": "No project",
        "missing": false,
        "sessions": no_project_sessions,
        "count": loose_summaries.len(),
        "archived": archived_loose,
    });
    // Every pinned conversation, from any project or none, also above both lists: newest first, as `found` is.
    let pinned: Vec<Value> = found
        .iter()
        .filter(|info| {
            is_interactive(info)
                && truthy(info.get("pinned"))
                && !truthy(info.get("archived"))
                && project_path(info).as_deref().map(&has_project).unwrap_or(true)
        })
        .map(|info| row_named(info, &controllers, Some(&names_by_key)))
        .collect();
    let total = all_projects.len();
    let projects: Vec<Value> = all_projects.into_iter().take(limit.max(1)).collect();
    // A long turn can fall off the first page. Keep its activity visible through completion without sending the
    // entire history on every poll. Pinned sessions are already included across all pages.
    let mut listed: HashSet<String> = HashSet::new();
    for group in std::iter::once(no_project.get("sessions").cloned())
        .chain(projects.iter().map(|project| project.get("sessions").cloned()))
    {
        for row in group.as_ref().and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = row.get("id").and_then(Value::as_str) {
                listed.insert(id.to_string());
            }
        }
    }
    let activity: Vec<Value> = found
        .iter()
        .filter(|info| {
            let Some(id) = info.get("id").and_then(Value::as_str) else {
                return false;
            };
            controllers.contains_key(id)
                && !listed.contains(id)
                && !truthy(info.get("pinned"))
                && !truthy(info.get("archived"))
                && project_path(info).as_deref().map(&has_project).unwrap_or(true)
        })
        .map(|info| row_named(info, &controllers, None))
        .collect();

    let rows: Vec<Value> = match cwd {
        Some(path) => {
            let text = path.to_string_lossy().into_owned();
            let key = folder_key(&text);
            projects
                .iter()
                .find(|project| {
                    project
                        .get("path")
                        .and_then(Value::as_str)
                        .is_some_and(|project| project == text || folder_key(project) == key)
                })
                .and_then(|project| project.get("sessions").and_then(Value::as_array).cloned())
                .unwrap_or_default()
        }
        None => no_project
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    };

    let theme = settings
        .get("web_theme")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("dark");
    let show_thinking = settings
        .get("show_thinking")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("full");
    let home = hub.freehand_home();
    let cache = freehand_session::models::models_cache_under(&home);
    let fresh_map = freehand_session::config::new_config_with(cwd.unwrap_or(&hub.cwd), true, None, &settings, &cache);
    let auth_json = hub.auth_json.clone().unwrap_or_else(freehand_session::paths::auth_json);
    let efforts = freehand_session::models::model_efforts_with(&fresh_map, None, &cache);
    let mut connection_names = Map::new();
    if let Some(Value::Object(connections)) = settings.get(k::CONNECTIONS) {
        for (cid, profile) in connections {
            if let Some(name) = profile.get("name").and_then(Value::as_str) {
                connection_names.insert(cid.clone(), Value::String(name.to_string()));
            }
        }
    }
    // `Hub.overview` (0.2.0): `git is asked once where the folder's repository is` (#1083). Its trust, its key
    // (`project`) and `git` below used to ask three times, and a `git` subprocess is slow to start on Windows.
    let root = cwd.and_then(|path| git_root(&resolve_path(path)));
    let project_key = cwd.map(|path| {
        root.clone()
            .map(|root| root.to_string_lossy().into_owned())
            .unwrap_or_else(|| resolve_path(path).to_string_lossy().into_owned())
    });
    let project_name = cwd
        .map(|path| path.to_string_lossy().into_owned())
        .and_then(|text| {
            names
                .get(&text)
                .cloned()
                .or_else(|| names_by_key.get(&folder_key(&text)).cloned())
        })
        .map_or(Value::Null, Value::String);
    json!({
        "version": hub.version,
        "message_modes": ["steer", "queue"],
        "cwd": cwd.map(|path| path.to_string_lossy().into_owned()),
        "no_project": no_project,
        "home": home_dir().to_string_lossy(),
        "sessions": rows,
        "image_input_max": freehand_core::attachments::INPUT_MAX,
        "image_max_bytes": freehand_core::attachments::budget(&Value::Object(fresh_map.clone())),
        "model": fresh_map.get("model").cloned().unwrap_or(Value::Null),
        "reasoning_effort": fresh_map.get("reasoning_effort").cloned().unwrap_or(Value::Null),
        "models_scope": models_scope(&fresh_map),
        "service": service_text(&fresh_map, "", &auth_json),
        "connection": fresh_map
            .get("connection_id")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("current"),
        "connection_names": Value::Object(connection_names),
        "projects": projects,
        "projects_total": total,
        "pinned": pinned,
        "activity": activity,
        "project_name": project_name,
        "sidebar_limits": sidebar_limits(settings.get("web_sidebar_limits")),
        "trust": project_key.as_deref().and_then(|project| trust_at(project, &settings)),
        "project": project_key,
        "efforts": efforts,
        "default_efforts": EFFORTS,
        "theme": theme,
        "show_thinking": show_thinking,
        "ready": ready(hub, &settings, &fresh_map),
        "git": root.is_some(),
    })
}
