//! The 0.2.1 overview assembly and the thin sidebar/search adapters the HTTP routes call.
//!
//! `freehand-control` owns the sidebar, projects, search index and `Hub.search_results` (0.2.1). The one piece
//! the HTTP layer adds is `overview`: it takes the 0.2.0 document from `control::overview` and replaces the
//! sidebar fields with their 0.2.1 shapes (`activity`, `project_name`, `sidebar_limits`, named projects).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::control::{self, RouteError};
use crate::hub::Hub;
use freehand_core::py::truthy_opt as truthy;

/// `Hub.listed_sessions(include)` through the hub's 0.2.1 sidebar index.
pub fn found_sessions(hub: &Hub, include: &dyn Fn(&Value) -> bool) -> Vec<Value> {
    hub.listed_sessions(Some(include))
}

/// `Hub.sidebar(query)` (0.2.1).
pub fn sidebar(hub: &Hub, query: &HashMap<String, String>) -> Result<Value, RouteError> {
    control::sidebar(hub, query)
}

/// `project_names` -> project path to displayed name, with the normalised spelling as an alias key too.
fn names_map(projects: &[Value]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for project in projects {
        let Some(path) = project.get("path").and_then(Value::as_str) else {
            continue;
        };
        let name = project.get("name").and_then(Value::as_str).unwrap_or(path).to_string();
        names.insert(path.to_string(), name.clone());
        names.insert(control::folder_key(path), name);
    }
    names
}

/// The summaries `session_search.Index` searches: the interactive sessions from the hub's sidebar index, each
/// naming its own folder so the index does not have to assume `<home>/sessions` (the root is injectable).
pub fn search_summaries(hub: &Hub, root: &Path) -> Vec<Value> {
    hub.listed_sessions(Some(&|info: &Value| control::is_interactive(info)))
        .into_iter()
        .map(|mut info| {
            let id = info.get("id").and_then(Value::as_str).map(str::to_string);
            if let (Some(id), Some(map)) = (id, info.as_object_mut()) {
                map.insert(
                    "path".to_string(),
                    Value::String(root.join(id).to_string_lossy().into_owned()),
                );
            }
            info
        })
        .collect()
}

/// `Hub.overview` (0.2.1): the 0.2.0 document from `freehand-control` with the 0.2.1 sidebar fields.
pub fn overview(hub: &Hub, cwd: Option<&Path>, limit: usize, every: &[Option<String>]) -> Value {
    let mut base = control::overview(hub, cwd, limit, every);
    let settings = control::load_settings(hub.settings_path.as_deref());
    let found = hub.listed_sessions(Some(&|info: &Value| control::is_interactive(info)));
    let all_projects = control::projects_for_hub(hub, cwd, usize::MAX, every, Some(&found), &settings, true);
    let names = names_map(&all_projects);
    let controllers = hub.controller_snapshot();
    let known_project = |folder: &str| names.contains_key(folder) || names.contains_key(&control::folder_key(folder));
    let loose: Vec<&Value> = found
        .iter()
        .filter(|info| control::is_interactive(info) && control::project_path(info).is_none())
        .collect();
    let archived_loose = loose.iter().filter(|info| truthy(info.get("archived"))).count();
    let mut loose_live: Vec<&Value> = loose.into_iter().filter(|info| !truthy(info.get("archived"))).collect();
    loose_live.sort_by_key(|info| !truthy(info.get("pinned")));
    let take_all_none = every.iter().any(Option::is_none);
    let no_project_sessions: Vec<Value> = loose_live
        .iter()
        .take(if take_all_none { usize::MAX } else { control::MAX_LISTED })
        .map(|info| control::row(info, &controllers))
        .collect();
    let no_project = json!({
        "path": null,
        "name": "No project",
        "missing": false,
        "sessions": no_project_sessions,
        "count": loose_live.len(),
        "archived": archived_loose,
    });
    let pinned: Vec<Value> = found
        .iter()
        .filter(|info| {
            control::is_interactive(info)
                && truthy(info.get("pinned"))
                && !truthy(info.get("archived"))
                && control::project_path(info)
                    .map(|folder| known_project(&folder))
                    .unwrap_or(true)
        })
        .map(|info| control::row_named(info, &controllers, Some(&names)))
        .collect();
    let total = all_projects.len();
    let projects: Vec<Value> = all_projects.into_iter().take(limit.max(1)).collect();
    let mut listed_ids: HashSet<String> = HashSet::new();
    if let Some(sessions) = no_project.get("sessions").and_then(Value::as_array) {
        listed_ids.extend(
            sessions
                .iter()
                .filter_map(|row| row.get("id")?.as_str())
                .map(str::to_string),
        );
    }
    for project in &projects {
        if let Some(sessions) = project.get("sessions").and_then(Value::as_array) {
            listed_ids.extend(
                sessions
                    .iter()
                    .filter_map(|row| row.get("id")?.as_str())
                    .map(str::to_string),
            );
        }
    }
    // A long turn can fall off the first page. Keep its activity visible through completion.
    let activity: Vec<Value> = found
        .iter()
        .filter(|info| {
            let id = info.get("id").and_then(Value::as_str).unwrap_or("");
            controllers.contains_key(id)
                && !listed_ids.contains(id)
                && !truthy(info.get("pinned"))
                && !truthy(info.get("archived"))
                && control::project_path(info)
                    .map(|folder| known_project(&folder))
                    .unwrap_or(true)
        })
        .map(|info| control::row(info, &controllers))
        .collect();
    let rows: Value = match cwd {
        Some(cwd) => {
            let target = control::folder_key(&cwd.to_string_lossy());
            projects
                .iter()
                .find(|project| {
                    project
                        .get("path")
                        .and_then(Value::as_str)
                        .map(control::folder_key)
                        .as_deref()
                        == Some(target.as_str())
                })
                .and_then(|project| project.get("sessions").cloned())
                .unwrap_or_else(|| json!([]))
        }
        None => no_project.get("sessions").cloned().unwrap_or_else(|| json!([])),
    };
    let project_name: Value = cwd
        .and_then(|cwd| {
            let text = cwd.to_string_lossy();
            names
                .get(text.as_ref())
                .or_else(|| names.get(&control::folder_key(&text)))
                .cloned()
        })
        .map(Value::String)
        .unwrap_or(Value::Null);
    let sidebar_limits = control::sidebar_limits(settings.get("web_sidebar_limits"));
    if let Value::Object(map) = &mut base {
        map.insert("sessions".to_string(), rows);
        map.insert("no_project".to_string(), no_project);
        map.insert("projects".to_string(), Value::Array(projects));
        map.insert("projects_total".to_string(), json!(total));
        map.insert("pinned".to_string(), Value::Array(pinned));
        map.insert("activity".to_string(), Value::Array(activity));
        map.insert("project_name".to_string(), project_name);
        map.insert("sidebar_limits".to_string(), sidebar_limits);
    }
    base
}
