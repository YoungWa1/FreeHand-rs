//! `session._header`, `session._details` and `session.info` (0.2.1 with `include`): the mapping listing, sidebar and
//! workbench views read from one session directory.
//!
//! `info` is the JSON-shaped view upstream returns (header keys in their stored order, then the derived fields and
//! the full `meta` object); the typed [`crate::store::Session`] keeps the lightweight listing path that never opens
//! a transcript.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::{Map, Value};

use crate::paths;
use crate::py::truthy;
use crate::store;

/// `session._header`: the `session.json` object, or `{}` when it is missing, unreadable or not an object.
pub fn header(dir: &Path) -> Map<String, Value> {
    let Ok(text) = freehand_core::fsutil::read_text(paths::session_json(dir)) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(data)) => data,
        _ => Map::new(),
    }
}

/// `session.info(d, include=…)`: `{}` for an unusable header (or one `include` rejects); otherwise [`details`].
pub fn info_with(dir: &Path, include: Option<&dyn Fn(&Map<String, Value>) -> bool>) -> Map<String, Value> {
    let data = header(dir);
    if data.is_empty() {
        return Map::new();
    }
    if let Some(include) = include {
        if !include(&data) {
            return Map::new();
        }
    }
    details(dir, data)
}

/// `session.info(d)`.
pub fn info(dir: &Path) -> Map<String, Value> {
    info_with(dir, None)
}

/// `session._details(d, data)`: add `turns`, `updated`, `asked`, `has_messages`, `title`, `path` and `meta` to a
/// copy of the header.
pub fn details(dir: &Path, mut data: Map<String, Value>) -> Map<String, Value> {
    let meta_path = paths::meta_json(dir);
    let meta = match freehand_core::fsutil::read_text(&meta_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let session_path = paths::session_json(dir);
    let meta_holds_anything = !meta.is_empty();
    data.insert(
        "turns".to_string(),
        meta.get("turn").cloned().unwrap_or_else(|| Value::from(0)),
    );
    data.insert(
        "updated".to_string(),
        Value::from(if meta_holds_anything {
            mtime(&meta_path)
        } else {
            mtime(&session_path)
        }),
    );
    let (asked, has_messages) = match freehand_core::fsutil::read_text(paths::messages_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(Value::Array(records)) if !records.is_empty() => records
            .last()
            .and_then(|record| record.get("time"))
            .and_then(number)
            .map(|time| (time, true))
            .unwrap_or((0.0, false)),
        _ => (0.0, false),
    };
    data.insert("asked".to_string(), Value::from(asked));
    data.insert("has_messages".to_string(), Value::Bool(has_messages));
    let updated = data.get("updated").and_then(Value::as_f64).unwrap_or(0.0);
    if asked == 0.0 {
        data.insert("asked".to_string(), Value::from(updated));
    }
    let title_truthy = data.get("title").is_some_and(truthy);
    if !title_truthy {
        // The port stores the first line as `preview` when the first message is sent (`session.set_title` path),
        // so listing never has to parse the transcript; older sessions fall back to `first_user_text`.
        let preview = data
            .get("preview")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let title = preview.unwrap_or_else(|| store::first_user_text(dir));
        data.insert("title".to_string(), Value::String(title));
    }
    data.insert("path".to_string(), Value::String(store::normalize_cwd(dir)));
    data.insert("meta".to_string(), Value::Object(meta));
    data
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn mtime(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_rejects_a_non_object_and_details_keeps_the_derived_fields() {
        let dir = std::env::temp_dir().join(format!("fh-info-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(paths::session_json(&dir), "[]").unwrap();
        assert!(header(&dir).is_empty());
        assert!(info(&dir).is_empty());
        // `_details` itself still fills the derived fields for an empty header.
        let details = details(&dir, Map::new());
        assert_eq!(details["turns"], 0);
        assert_eq!(details["has_messages"], false);
        assert_eq!(details["title"], "");
        let _ = fs::remove_dir_all(&dir);
    }
}
