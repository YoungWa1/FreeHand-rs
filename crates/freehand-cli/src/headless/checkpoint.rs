//! Headless turn checkpoints (`ui._headless_record` / `_headless_message` / `_headless_finish`, 0.2.1).
//!
//! `agent.headless_checkpoint` wraps a headless turn: before it, the files are checkpointed and the message record
//! `rewind` reads is written; after it, the checkpoint is closed with the turn's closing diff. A turn that refused
//! to start never enters the guard, so it leaves no message record to shift later checkpoints.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::agent::{Agent, HeadlessCheckpoint};
use freehand_workbench::snapshots;
use serde_json::{json, Value};

/// Install the checkpoint on an agent opened for `dir`. `cfg` is the session's saved config; its `workdir` (or the
/// current directory) is the folder snapshotted (`ui.run_headless`).
pub(crate) fn install(agent: &mut Agent, dir: &Path, cfg: &Value) {
    let session = dir.to_path_buf();
    let workdir = cfg
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let home = freehand_session::paths::home();
    let user_home = user_home();
    let make: HeadlessCheckpoint = std::sync::Arc::new(move |text: &str, at: usize| -> Box<dyn Any + Send> {
        let store = snapshots::open_under(&home, &user_home, &workdir, &session).ok();
        let label = label_for(text);
        let commit = store
            .as_ref()
            .and_then(|store| snapshots::checkpoint(store, &label).ok().flatten());
        write_message(&session, text, at, commit.as_deref());
        Box::new(HeadlessGuard {
            session: session.clone(),
            workdir: workdir.clone(),
            commit,
        })
    });
    agent.headless_checkpoint = Some(make);
}

/// `ui._headless_record`: the label is the person's text, without the context block, its first line at most 80
/// characters; an empty message falls back to `headless task`.
fn label_for(text: &str) -> String {
    let user = freehand_workbench::export::user_text(text);
    let first = user
        .trim()
        .lines()
        .next()
        .filter(|line| !line.is_empty())
        .unwrap_or("headless task");
    first.chars().take(80).collect()
}

/// `ui._headless_message`: append the message record `rewind` reads. Only for a turn that started.
fn write_message(dir: &Path, text: &str, at: usize, commit: Option<&str>) {
    let path = freehand_session::paths::messages_json(dir);
    let mut records: Vec<Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let asked: String = freehand_workbench::export::user_text(text).chars().take(4000).collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    records.push(json!({"items": at, "commit": commit, "text": asked, "time": now}));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = freehand_session::store::atomic_write_json(&path, &Value::Array(records));
}

/// `ui._headless_finish`: close the checkpoint with where the turn ended, ignoring snapshot errors.
struct HeadlessGuard {
    session: PathBuf,
    workdir: PathBuf,
    commit: Option<String>,
}

impl Drop for HeadlessGuard {
    fn drop(&mut self) {
        let Some(commit) = self.commit.as_deref() else {
            return;
        };
        let home = freehand_session::paths::home();
        let Ok(store) = snapshots::open_under(&home, &user_home(), &self.workdir, &self.session) else {
            return;
        };
        if store.disabled_reason().is_some() {
            return;
        }
        if let Ok(found) = snapshots::diff(&store, commit, None, 0, "") {
            if let Some(to) = found.get("to").and_then(Value::as_str) {
                let _ = snapshots::finish(&store, commit, to);
            }
        }
    }
}

fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_is_the_users_first_line_without_the_context_block() {
        assert_eq!(
            label_for("<context>\nstuff\n</context>\n\n  Fix the build\nmore"),
            "Fix the build"
        );
        assert_eq!(label_for("   \n  "), "headless task");
        let long = "x".repeat(200);
        assert_eq!(label_for(&long).chars().count(), 80);
    }

    #[test]
    fn the_message_record_keeps_the_item_count_commit_and_user_text() {
        let dir = std::env::temp_dir().join(format!("fh-headless-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_message(&dir, "<context>x</context>\n\nDo it", 3, Some("abc"));
        write_message(&dir, "Again", 5, None);
        let text = std::fs::read_to_string(freehand_session::paths::messages_json(&dir)).unwrap();
        let records: Vec<Value> = serde_json::from_str(&text).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["items"], 3);
        assert_eq!(records[0]["commit"], "abc");
        assert_eq!(records[0]["text"], "Do it");
        assert!(records[0]["time"].as_f64().is_some());
        assert_eq!(records[1]["items"], 5);
        assert!(records[1]["commit"].is_null());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_context_is_put_in_front_of_a_resumed_message() {
        let dir = std::env::temp_dir().join(format!("fh-headless-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), "{\"custom_context\": \"Be concise.\"}\n").unwrap();
        // `session.custom_context_block`: the setting as the block, trimmed.
        let settings = freehand_session::settings::load_settings_under(&dir);
        assert_eq!(
            freehand_session::skills::custom_context_block(&settings),
            "<custom_context>\nBe concise.\n</custom_context>\n\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
