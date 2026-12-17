//! Drag and drop: Tauri swallows HTML5 `drop` and a WebView cannot turn a `File` back into a path.
//!
//! The shell therefore keeps a path registry and hands the page's `pathFor`/`thumbnailFor` lookups the on-disk
//! path. Everything in this module is owned by the drag workstream; `main.rs` only calls `install`.
//!
//! The page half lives in `ui-shell/drag-shim.js` and is embedded below, so the shipped script and the source file
//! cannot drift apart. The two halves speak three messages:
//!
//! * shell -> page `window.__freehandDrag.deliver({ id, x, y, files })` — `id` is `null` for a real drop, and the
//!   request id for a picker read;
//! * page -> shell `freehand-drag:read` `{ id, paths }` — the `#attach` dialog was answered with real paths and the
//!   rebuilt `File` objects need file content;
//! * page -> shell `freehand-drag:report` — what the shim registered, appended to `drag-report.json` (evidence for
//!   `P0-DR-01..05`).
//!
//! `dragDropEnabled` stays `true`; the module never touches the window builder, so `main.rs` needs no wiring
//! beyond the `drag::install(&window)` call it already makes.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::{DragDropEvent, Listener, WebviewWindow, WindowEvent};

/// The page half of the bridge, compiled in so `ui-shell/drag-shim.js` and the binary always agree.
const SHIM: &str = include_str!("../../ui-shell/drag-shim.js");

const READ_EVENT: &str = "freehand-drag:read";
const REPORT_EVENT: &str = "freehand-drag:report";

/// `app.js` refuses text files over 200 kB and images over 4 MB, so this cap never truncates a file it would keep.
const FILE_CONTENT_MAX: u64 = 4_500_000;
/// Content budget per drop, before base64 expansion (~4/3). Bigger drops still get paths, just no content.
const DROP_CONTENT_BUDGET: u64 = 12_000_000;
/// How many evidence records `drag-report.json` keeps.
const REPORT_LIMIT: usize = 200;

/// Wire the window's drag events into the path registry the injected shim reads.
pub fn install(window: &WebviewWindow) {
    // The window is built before the page has finished navigating to the loopback URL, and a script evaluated
    // into the old document dies with it. Inject now, keep injecting for a few seconds, and again on every drag.
    // The shim returns early once it is installed, so repeats cost one comparison.
    let _ = window.eval(SHIM);
    // One extra injection after the navigation settles, not twenty-four. Re-evaluating the shim while the page is
    // live is what a hidden, unfocused webview receives as activation, and on Windows that showed up as the window
    // reporting focus gained and lost twice a second until the loop finished.
    let boot = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        let _ = boot.eval(SHIM);
    });

    let events = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => {
            // The page has no `dragenter` either (Tauri eats it), so the shim draws the highlight itself.
            let _ = events.eval(SHIM);
            let _ = events.eval("window.__freehandDrag&&window.__freehandDrag.enter()");
        }
        WindowEvent::DragDrop(DragDropEvent::Leave) => {
            let _ = events.eval("window.__freehandDrag&&window.__freehandDrag.leave()");
        }
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, position }) => {
            let paths = paths.clone();
            let (x, y) = (position.x, position.y);
            let target = events.clone();
            // File reads (and the 4 MB+ base64 payloads) must not block the event loop.
            std::thread::spawn(move || {
                let scale = target.scale_factor().unwrap_or(1.0);
                let files = collect(&paths);
                append_report(json!({
                    "kind": "drop",
                    "at": now_ms(),
                    "count": paths.len(),
                    "paths": paths.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>(),
                    "files": &files,
                }));
                deliver(
                    &target,
                    json!({
                        "id": Value::Null,
                        "x": x / scale,
                        "y": y / scale,
                        "files": files,
                    }),
                );
            });
        }
        _ => {}
    });

    // `#attach` went through the native picker, which returns real paths; the page needs Files with content.
    let reads = window.clone();
    window.listen(READ_EVENT, move |event| {
        let request: Value = serde_json::from_str(event.payload()).unwrap_or(Value::Null);
        let id = request["id"].clone();
        if id.is_null() {
            return;
        }
        let paths: Vec<PathBuf> = request["paths"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        if paths.is_empty() {
            return;
        }
        let target = reads.clone();
        std::thread::spawn(move || {
            let files = collect(&paths);
            append_report(json!({
                "kind": "picker-read",
                "at": now_ms(),
                "count": paths.len(),
                "paths": paths.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>(),
                "files": &files,
            }));
            deliver(
                &target,
                json!({
                    "id": id,
                    "x": Value::Null,
                    "y": Value::Null,
                    "files": files,
                }),
            );
        });
    });

    // Evidence the shim records on the page side (what it actually registered, in its own words).
    window.listen(REPORT_EVENT, move |event| {
        let payload: Value = serde_json::from_str(event.payload()).unwrap_or(Value::Null);
        append_report(json!({"kind": "shim", "at": now_ms(), "payload": payload}));
    });
}

/// Send one payload to `window.__freehandDrag.deliver(...)`.
///
/// JSON is a valid expression in JavaScript; the only characters that need escaping are the two line separators,
/// which `serde_json` leaves literal but a JS source string may not contain.
fn deliver(window: &WebviewWindow, payload: Value) {
    let text = match serde_json::to_string(&payload) {
        Ok(text) => text.replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029"),
        Err(error) => {
            append_report(json!({"kind": "serialize-error", "at": now_ms(), "error": error.to_string()}));
            return;
        }
    };
    // Re-evaluating the shim first is cheap and makes the delivery independent of navigation timing.
    let script = format!("{SHIM}\n;window.__freehandDrag&&window.__freehandDrag.deliver({text});");
    if let Err(error) = window.eval(script) {
        append_report(json!({"kind": "deliver-error", "at": now_ms(), "error": error.to_string()}));
    }
}

/// Turn dropped paths into the entries the shim rebuilds `File` objects from.
///
/// Directories are reported as directories and never read: the upstream Electron build also handed the directory
/// path straight to `app.js`, which treats it as a local attachment.
fn collect(paths: &[PathBuf]) -> Vec<Value> {
    let mut entries = Vec::with_capacity(paths.len());
    let mut budget = DROP_CONTENT_BUDGET;
    for path in paths {
        let metadata = std::fs::metadata(path).ok();
        let dir = metadata.as_ref().map(|meta| meta.is_dir()).unwrap_or(false);
        let size = metadata.as_ref().map(|meta| meta.len()).unwrap_or(0);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let (mime, image) = guess_mime(&extension);

        let mut content = Value::Null;
        if !dir && size > 0 && size <= FILE_CONTENT_MAX && size <= budget {
            if let Ok(bytes) = std::fs::read(path) {
                budget = budget.saturating_sub(bytes.len() as u64);
                content = Value::String(base64(&bytes));
            }
        }

        let modified = metadata
            .as_ref()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|delta| delta.as_millis() as u64)
            .unwrap_or(0);

        entries.push(json!({
            "path": path.to_string_lossy(),
            "name": name,
            "size": size,
            "type": mime,
            "dir": dir,
            "image": image,
            "mtime": modified,
            "content": content,
        }));
    }
    entries
}

/// MIME type for the extensions `app.js` cares about; everything else becomes an opaque local attachment.
fn guess_mime(extension: &str) -> (&'static str, bool) {
    match extension {
        "png" => ("image/png", true),
        "jpg" | "jpeg" => ("image/jpeg", true),
        "gif" => ("image/gif", true),
        "webp" => ("image/webp", true),
        "svg" => ("image/svg+xml", false),
        "txt" | "log" | "text" => ("text/plain", false),
        "md" | "markdown" => ("text/markdown", false),
        "json" | "jsonl" => ("application/json", false),
        "yaml" | "yml" => ("application/x-yaml", false),
        "toml" => ("application/toml", false),
        "xml" => ("application/xml", false),
        "csv" => ("text/csv", false),
        "tsv" => ("text/tab-separated-values", false),
        "ini" | "cfg" | "conf" | "env" => ("text/plain", false),
        "html" | "htm" => ("text/html", false),
        "css" => ("text/css", false),
        "js" | "mjs" | "cjs" => ("text/javascript", false),
        "ts" | "tsx" | "jsx" => ("text/plain", false),
        "py" | "rs" | "c" | "h" | "cc" | "cpp" | "hpp" | "go" | "rb" | "php" | "java" | "kt" | "swift" | "sh"
        | "bash" | "zsh" | "ps1" | "bat" | "sql" | "lua" | "r" => ("text/plain", false),
        _ => ("application/octet-stream", false),
    }
}

/// Standard base64, unpadded input is still padded on output. `base64` is not a dependency of the shell and this
/// module is the only user, so the encoder lives here.
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (first << 16) | (second << 8) | third;
        out.push(TABLE[(triple >> 18) as usize & 63] as char);
        out.push(TABLE[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// `drag-report.json` sits next to the app (not next to the published page), which is what the acceptance run reads.
fn report_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("drag-report.json")
}

static REPORT_LOCK: Mutex<()> = Mutex::new(());

/// Append one evidence record, bounded so a long session cannot grow the file without limit.
fn append_report(entry: Value) {
    // Debug builds (acceptance runs) record into the source tree as before; a release build writes nothing unless
    // FREEHAND_ALLOW_REPORT is set, so an installed app never scribbles into its (possibly read-only) source path
    // (X F12).
    if !cfg!(debug_assertions) && std::env::var_os("FREEHAND_ALLOW_REPORT").is_none() {
        return;
    }
    record(&report_path(), entry);
}

fn record(path: &std::path::Path, entry: Value) {
    let _guard = REPORT_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut root = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({"schema": 1, "events": []}));
    if !root["events"].is_array() {
        root["events"] = json!([]);
    }
    if let Some(events) = root["events"].as_array_mut() {
        events.push(entry);
        while events.len() > REPORT_LIMIT {
            events.remove(0);
        }
    }
    root["updatedAt"] = json!(now_ms());
    if let Ok(raw) = serde_json::to_vec_pretty(&root) {
        let _ = std::fs::write(path, raw);
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|delta| delta.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hand-rolled encoder is what every attachment's bytes go through; wrong padding corrupts them silently.
    #[test]
    fn base64_matches_reference_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64("中文".as_bytes()), "5Lit5paH");
    }

    #[test]
    fn collect_carries_the_fields_the_shim_rebuilds_files_from() {
        let dir = scratch("collect");
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("note.md");
        std::fs::write(&note, b"# hi").unwrap();
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();

        let entries = collect(&[note, folder]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["name"], "note.md");
        assert_eq!(entries[0]["size"], 4);
        assert_eq!(entries[0]["type"], "text/markdown");
        assert_eq!(entries[0]["content"], "IyBoaQ==");
        assert_eq!(entries[0]["dir"], false);
        // A directory is reported as such and never read, matching what Electron's `getPathForFile` handed app.js.
        assert_eq!(entries[1]["dir"], true);
        assert_eq!(entries[1]["content"], Value::Null);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evidence_file_is_json_and_appends() {
        let path = scratch("report").join("drag-report.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&path);

        record(&path, json!({"kind": "drop", "count": 1}));
        record(
            &path,
            json!({"kind": "shim", "payload": {"kind": "drop", "registered_total": 1}}),
        );

        let root: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(root["schema"], 1);
        assert_eq!(root["events"].as_array().unwrap().len(), 2);
        assert_eq!(root["events"][0]["kind"], "drop");
        assert_eq!(root["events"][1]["payload"]["registered_total"], 1);
        assert!(root["updatedAt"].as_u64().unwrap() > 0);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The machine's `%TEMP%` is not reliably writable here, so scratch files live in the app's own home.
    fn scratch(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(".freehand-home")
            .join("drag-tests")
            .join(format!("{name}-{}", std::process::id()))
    }
}
