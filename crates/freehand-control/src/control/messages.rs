//! Message records and file helpers shared by actions and turns (`asked`, `cut_point`, `messages.json`).

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// The person's own file commands (`control.Controller.rewind`): undo, revert-files and rewind.
//
// These are the only actions that edit the past: they put files back from a checkpoint and cut the transcript. That
// makes the checkpoint's ownership rules (`A-M8-03`) part of the *interface* here rather than an internal detail — a
// checkpoint with no `end` boundary, or one another session owns, is refused with the source's wording instead of
// being restored. None of the three emits an SSE event upstream: the page redraws from the `state`/`history` in the
// reply (`web/app.js:4512-4532`, `:4696-4704`), which is what these methods feed.

/// `ControlError` → 409 `refused` (`server.Handler.reply`).
pub fn control_error(message: impl Into<String>) -> RouteError {
    RouteError::api_with(StatusCode::CONFLICT, message, "refused", json!({ "detail": "" }))
}

/// One message the person sent as a turn, as `asked()` (`control.Controller.asked`) yields it.
pub(super) struct Asked {
    pub(super) text: String,
}

/// `asked()`: the messages the person sent as turns (not the ones delivered mid-turn), oldest first.
pub(super) fn asked_messages(dir: &Path) -> Vec<Asked> {
    timeline(dir)
        .into_iter()
        .filter_map(|entry| match entry {
            TimelineEntry::User {
                text, queued: false, ..
            } => Some(Asked { text }),
            _ => None,
        })
        .collect()
}

/// `ui.user_item_text`: the text of a message the person sent, `""` for any other item.
pub(super) fn user_item_text(item: &Value) -> String {
    let Some(object) = item.as_object() else {
        return String::new();
    };
    if object.get("role").and_then(Value::as_str) != Some("user") {
        return String::new();
    }
    match object.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// `cut_point()` (`control.Controller.cut_point`): where the transcript goes back to — before the message's item; `None` when a
/// context edit took that item out.
pub fn cut_point(items: &[Value], record: Option<&Value>, text: &str, nth: usize) -> Option<usize> {
    let snippet: String = text.trim().chars().take(200).collect();
    let found: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| !snippet.is_empty() && user_item_text(item).contains(&snippet))
        .map(|(index, _)| index)
        .collect();
    if let Some(record) = record {
        let at = record.get("items").and_then(Value::as_i64).unwrap_or(0);
        if at >= 0 && found.iter().any(|index| at <= *index as i64 && *index as i64 <= at + 2) {
            return Some(at as usize);
        }
    }
    if found.is_empty() {
        return None;
    }
    Some(found[nth.min(found.len() - 1)])
}

pub(super) fn listing(changes: &[Change]) -> String {
    let mut text = changes
        .iter()
        .take(20)
        .map(|change| change.path.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if changes.len() > 20 {
        text.push_str(&format!(" and {} more", changes.len() - 20));
    }
    text
}

pub(super) fn files_json(changes: &[Change]) -> Value {
    Value::Array(
        changes
            .iter()
            .map(|change| json!({ "status": change.status, "path": change.path }))
            .collect(),
    )
}

/// `<session>/messages.json`, an unreadable file counting as none (`control.Controller.messages`).
pub(super) fn read_messages(dir: &Path) -> Vec<Value> {
    freehand_core::fsutil::read_text(freehand_session::paths::messages_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
}

/// `save_messages` (`control.Controller.save_messages`): `json.dumps(records, indent=1, ensure_ascii=False) + "\n"`, written
/// through a sibling temp file so a reader never sees half of it.
pub(super) fn write_messages(dir: &Path, records: &[Value]) -> io::Result<()> {
    let path = freehand_session::paths::messages_json(dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = py_dumps_indent(&Value::Array(records.to_vec()));
    let temporary = path.with_extension(format!("tmp-{}", random_hex()));
    fs::write(&temporary, text)?;
    fs::rename(&temporary, &path)
}

/// A folder-level failure: the source would answer the generic 500 (`server.Hub.folder`).
pub(super) fn io_refusal(error: io::Error) -> RouteError {
    RouteError::api_with(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong in Freehand's local service. Try again; if it happens again, Service health in \
         Settings has diagnostics to copy.",
        "error",
        json!({ "detail": format!("OSError: {error}") }),
    )
}

/// `shutil.copytree`: a directory and everything in it, links copied as links where the platform allows it.
pub(super) fn copy_dir(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}
