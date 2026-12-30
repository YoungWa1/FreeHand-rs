//! Conversation search (`session_search.py`, 0.2.1) over the hub.
//!
//! The disposable SQLite projection and its incremental journal reader live in `freehand_session::session_search`
//! (shared with the Python runtime's `search.sqlite3` schema). This module is the hub side: it builds one index per
//! lookup from the hub's own home, sessions list and interactive-session summaries, and it answers
//! `Hub.search` / `Hub.search_results` with project display names (0.2.1).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;

/// The result of one [`SearchIndex::lookup`]: the interactive sessions with a folder, newest first, and for each
/// session id whose message body matched, the excerpt line. Mirrors upstream's `(found, lines)` snapshot.
#[derive(Debug, Clone, Default)]
pub struct SearchSnapshot {
    pub found: Vec<Value>,
    pub lines: HashMap<String, String>,
}

/// `session_search.Index` as the hub holds it: a serialized entry point that builds the shared index for the
/// current home / cache path on each lookup, plus the warm-up worker the server joins on shutdown.
pub struct SearchIndex {
    state: Mutex<IndexState>,
}

struct IndexState {
    /// A test's own cache path (`hub.search_index.path = ...` upstream); production derives the path from the home.
    override_path: Option<PathBuf>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Default for SearchIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchIndex {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(IndexState {
                override_path: None,
                worker: None,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, IndexState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// The cache path for *home*, or the path a test set with [`SearchIndex::set_path`].
    pub fn path_in(&self, home: &Path) -> PathBuf {
        self.lock()
            .override_path
            .clone()
            .unwrap_or_else(|| home.join("search.sqlite3"))
    }

    /// Use *path* as the cache file (a test's temporary home; upstream's `hub.search_index.path = ...`).
    pub fn set_path(&self, path: PathBuf) {
        self.lock().override_path = Some(path);
    }

    /// Start the background warm-up lookup once; a second call is ignored.
    pub fn spawn_worker(&self, job: impl FnOnce() + Send + 'static) {
        let mut state = self.lock();
        if state.worker.is_some() {
            return;
        }
        if let Ok(handle) = std::thread::Builder::new().name("freehand-search".into()).spawn(job) {
            state.worker = Some(handle);
        }
    }

    /// Wait for the warm-up worker (server shutdown), like `hub.search_index.worker.join()`.
    pub fn join_worker(&self) {
        let worker = self.lock().worker.take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    /// `Index.lookup(needle, limit, cancelled)` (0.2.1). The lookup holds the wrapper lock so concurrent windows
    /// share one refresh, returns early when cancelled before touching any journal, and returns the excerpt lines
    /// only for a non-empty *needle*.
    pub fn lookup(
        &self,
        needle: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        home: &Path,
        summaries: impl FnOnce() -> Vec<Value>,
    ) -> SearchSnapshot {
        let state = self.lock();
        if cancelled() {
            return SearchSnapshot::default();
        }
        let path = state
            .override_path
            .clone()
            .unwrap_or_else(|| home.join("search.sqlite3"));
        let found = summaries();
        let source = found.clone();
        let index = freehand_session::session_search::Index::with_path(move || source.clone(), path);
        let (found, lines) = index.lookup_cancelled(needle, limit, cancelled);
        SearchSnapshot { found, lines }
    }
}

impl Hub {
    /// `hub.search_index.lookup(...)` with the hub's home, sessions folder and interactive-session summaries.
    pub fn search_snapshot(&self, needle: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> SearchSnapshot {
        let home = self.freehand_home();
        self.search_index.lookup(needle, limit, cancelled, &home, || {
            self.listed_sessions(Some(&|info: &Value| is_interactive(info)))
        })
    }

    /// `Hub.search(q, limit=40, *, snapshot=None, names=None)` (0.2.1): sessions whose name, project (display name
    /// or folder name) or conversation has *q*, newest first, with an excerpt line for body-only matches. Archived
    /// sessions are found too.
    pub fn search_with(
        &self,
        q: &str,
        limit: usize,
        snapshot: Option<&SearchSnapshot>,
        names: Option<&HashMap<String, String>>,
    ) -> Vec<Value> {
        let needle = q.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let owned;
        let snapshot = match snapshot {
            Some(snapshot) => snapshot,
            None => {
                owned = self.search_snapshot(&needle, limit, &|| false);
                &owned
            }
        };
        let settings = load_settings(self.settings_path.as_deref());
        let mut aliases: HashMap<String, String> = HashMap::new();
        if let Some(saved) = settings
            .get("web_projects")
            .and_then(|value| value.get("names"))
            .and_then(Value::as_object)
        {
            for (path, name) in saved {
                if let Some(name) = name.as_str().filter(|name| !name.is_empty()) {
                    aliases.insert(path.clone(), name.to_string());
                    aliases.insert(folder_key(path), name.to_string());
                }
            }
        }
        if let Some(names) = names {
            for (key, value) in names {
                aliases.insert(key.clone(), value.clone());
                aliases.insert(folder_key(key), value.clone());
            }
        }
        let project_query = q.trim().to_lowercase();
        let controllers = self.controller_snapshot();
        let mut hits = Vec::new();
        for info in &snapshot.found {
            let folder = project_path(info);
            let project = folder
                .as_deref()
                .and_then(|folder| {
                    aliases
                        .get(folder)
                        .or_else(|| aliases.get(&folder_key(folder)))
                        .cloned()
                })
                .or_else(|| {
                    folder.as_deref().and_then(|folder| {
                        Path::new(folder)
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                })
                .unwrap_or_else(|| "No project".to_string());
            let title = info.get("title").and_then(Value::as_str).unwrap_or("");
            let mut line = String::new();
            if !title.to_lowercase().contains(&needle) && !project_matches(&project, folder.as_deref(), &project_query)
            {
                line = info
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| snapshot.lines.get(id))
                    .cloned()
                    .unwrap_or_default();
                if line.is_empty() {
                    continue;
                }
            }
            let mut row = row_named(info, &controllers, Some(&aliases));
            row["line"] = Value::String(line);
            hits.push(row);
            if hits.len() >= limit {
                break;
            }
        }
        hits
    }

    /// `Hub.search(q, limit=40)` (the pre-0.2.1 call shape).
    pub fn search(&self, q: &str, limit: usize) -> Vec<Value> {
        self.search_with(q, limit, None, None)
    }

    /// `Hub.search_results(q, cwd, snapshot)` (0.2.1): the `/api/search` body - matching sessions and the first ten
    /// projects matched by display name or folder name, computed from one shared snapshot.
    pub fn search_results(&self, q: &str, cwd: Option<&Path>, snapshot: &SearchSnapshot) -> Value {
        let needle = q.trim().to_lowercase();
        if needle.is_empty() {
            return json!({ "hits": [], "projects": [] });
        }
        let settings = load_settings(self.settings_path.as_deref());
        let projects = projects_for_hub(self, cwd, usize::MAX, &[], Some(&snapshot.found), &settings, false);
        let names: HashMap<String, String> = projects
            .iter()
            .filter_map(|project| {
                Some((
                    project.get("path")?.as_str()?.to_string(),
                    project.get("name")?.as_str()?.to_string(),
                ))
            })
            .collect();
        let matches: Vec<Value> = projects
            .iter()
            .filter(|project| {
                let missing = truthy(project.get("missing"));
                let name = project.get("name").and_then(Value::as_str).unwrap_or("");
                let path = project.get("path").and_then(Value::as_str);
                !missing && project_matches(name, path, &needle)
            })
            .take(10)
            .map(|project| {
                json!({
                    "path": project.get("path").cloned().unwrap_or(Value::Null),
                    "name": project.get("name").cloned().unwrap_or(Value::Null),
                    "count": project.get("count").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        let hits = self.search_with(q, 40, Some(snapshot), Some(&names));
        json!({ "hits": hits, "projects": matches })
    }

    /// `search_index.warm()` (0.2.1): start a background lookup when the home already holds sessions.
    pub fn warm_search_index(self: &Arc<Self>) {
        if !self.freehand_home().join("sessions").is_dir() && !self.sessions_root().is_dir() {
            return;
        }
        let weak = Arc::downgrade(self);
        self.search_index.spawn_worker(move || {
            if let Some(hub) = weak.upgrade() {
                let _ = hub.search_snapshot("", 40, &|| false);
            }
        });
    }
}
