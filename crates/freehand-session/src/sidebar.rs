//! `session._SidebarEntry` and `session.SidebarIndex` (0.2.1): per-server sidebar summaries, checked against the
//! files on every call so another window, the CLI or the trash can change them outside the hub.
//!
//! The stamp of each source file (meta.json, messages.json and, while the session has no title, transcript.json)
//! decides whether the cached summary is still valid.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::info;
use crate::paths;
use crate::py::truthy;
use crate::stamp::{file_stamp, FileStamp};

type Files = (Option<FileStamp>, Option<FileStamp>, Option<FileStamp>);

struct SidebarEntry {
    stamp: FileStamp,
    header: Map<String, Value>,
    files: Option<Files>,
    summary: Option<Map<String, Value>>,
}

impl SidebarEntry {
    fn read(&mut self, dir: &Path) -> Option<Map<String, Value>> {
        let files = (
            file_stamp(&paths::meta_json(dir)),
            file_stamp(&paths::messages_json(dir)),
            if self.header.get("title").is_some_and(truthy) {
                None
            } else {
                file_stamp(&paths::transcript_json(dir))
            },
        );
        if self.files.as_ref() != Some(&files) {
            let mut summary = info::details(dir, self.header.clone());
            // Activity needs progress from other windows, but not the full run metadata (0.2.2).
            let meta = match summary.remove("meta") {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            };
            let mut progress = Map::new();
            for key in ["status", "model_calls", "bash_calls"] {
                if let Some(value) = meta.get(key) {
                    progress.insert(key.to_string(), value.clone());
                }
            }
            summary.insert("progress".to_string(), Value::Object(progress));
            self.summary = Some(summary);
            self.files = Some(files);
        }
        self.summary.clone()
    }
}

/// `session.SidebarIndex`.
#[derive(Default)]
pub struct SidebarIndex {
    entries: Mutex<HashMap<PathBuf, SidebarEntry>>,
}

impl SidebarIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// `SidebarIndex.read(include)` over the machine's `$FREEHAND_HOME/sessions`.
    pub fn read(&self, include: Option<&dyn Fn(&Map<String, Value>) -> bool>) -> Vec<Map<String, Value>> {
        self.read_in(&paths::sessions_dir(), include)
    }

    /// [`read`](Self::read) over an explicit sessions root, so tests and custom homes stay isolated.
    pub fn read_in(
        &self,
        root: &Path,
        include: Option<&dyn Fn(&Map<String, Value>) -> bool>,
    ) -> Vec<Map<String, Value>> {
        let mut found = Vec::new();
        let Ok(entries) = fs::read_dir(root) else {
            self.entries.lock().unwrap_or_else(|error| error.into_inner()).clear();
            return found;
        };
        let mut cache = self.entries.lock().unwrap_or_else(|error| error.into_inner());
        let mut next: HashMap<PathBuf, SidebarEntry> = HashMap::new();
        for item in entries.flatten() {
            let dir = item.path();
            if !fs::metadata(&dir).map(|meta| meta.is_dir()).unwrap_or(false) {
                continue;
            }
            let Some(stamp) = file_stamp(&paths::session_json(&dir)) else {
                continue;
            };
            let mut entry = match cache.remove(&dir) {
                Some(old) if old.stamp == stamp => old,
                _ => SidebarEntry {
                    stamp,
                    header: info::header(&dir),
                    files: None,
                    summary: None,
                },
            };
            let included = include.is_none_or(|predicate| predicate(&entry.header));
            let summary = if included { entry.read(&dir) } else { None };
            next.insert(dir, entry);
            let Some(summary) = summary else {
                continue;
            };
            let has_turns = summary.get("turns").is_some_and(truthy);
            let has_messages = summary.get("has_messages").is_some_and(truthy);
            if has_turns || has_messages {
                found.push(summary);
            }
        }
        *cache = next;
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_file_rebuilds_the_cached_summary() {
        let root = std::env::temp_dir().join(format!("fh-sidebar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("20261230-000000-aaaaaa");
        fs::create_dir_all(paths::state_dir(&dir)).unwrap();
        fs::write(
            paths::session_json(&dir),
            r#"{"id":"s","cwd":"/tmp","created":"","interactive":true}"#,
        )
        .unwrap();
        fs::write(paths::meta_json(&dir), r#"{"turn":1}"#).unwrap();
        let index = SidebarIndex::new();
        let first = index.read_in(&root, None);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["turns"], 1);
        assert!(first[0].get("meta").is_none());
        fs::write(paths::meta_json(&dir), r#"{"turn":4}"#).unwrap();
        let second = index.read_in(&root, None);
        assert_eq!(second[0]["turns"], 4);
        let filtered = index.read_in(&root, Some(&|header| header.get("cwd") == Some(&Value::from("/other"))));
        assert!(filtered.is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
