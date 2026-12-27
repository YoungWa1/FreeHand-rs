//! The file and image routes: `G16`–`G21`.
//!
//! | # | route | source |
//! |---|---|---|
//! | G16 | `GET /api/sessions/{sid}/images/{file}` | `server.Hub.folder` |
//! | G17 | `GET /api/sessions/{sid}/queued-images/{file}` | same, folder `.state/queue` |
//! | G18 | `GET /api/sessions/{sid}/file?path=` | `control.Controller.state` |
//! | G19 | `GET /api/sessions/{sid}/file-info?path=` | `server.Hub.folder`, `133-138` |
//! | G20 | `GET /api/sessions/{sid}/file-preview?path=` | `server.Hub.folder` |
//! | G21 | `GET /api/sessions/{sid}/download?path=` | `server.Hub.folder` |
//!
//! Two rules decide every one of them, and they are different rules on purpose:
//!
//! * `file-info`/`file-preview`/`download` (`linked_file`, `server.linked_file`) accept any path the *session* may
//!   look at — its working directory, its own folder, the temp directory — after `resolve()`; `file:` URLs are
//!   allowed, other schemes are not. Anything outside is **404**, not 403: the reply must not tell a caller that a
//!   file exists somewhere else.
//! * `file` (`image_file`) is narrower: it exists so that `![alt](path)` in a reply can become an `<img>`, so the
//!   bytes must *be* an image — decided by the magic number, never by the extension — and the roots are the same
//!   four.
//!
//! `resolve()` is the whole path safety: it expands `..` and follows every symlink, and only then is the result
//! compared with the allowed roots. A link inside the working directory that points outside it therefore fails the
//! check, which is the point (`server.Handler.allowed`).
//!
//! **Known difference**: Python's `\d` in `PICTURE` matches every Unicode decimal digit; this port matches ASCII
//! digits only. A session image is always named by `export.store_image`, so the difference is unreachable in practice.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Value};

use crate::control::{self, Controller, RouteError};
use crate::http::auth::AllowedGet;
use crate::http::blocking;
use crate::http::reply;
use crate::hub::Hub;

// ---- the constants of `server.BODY_MAX` -----------------------------------------------------------------------

/// `IMAGE_MAX` (`server.IMAGE_MAX`): the largest image a preview or an attachment may carry.
pub const IMAGE_MAX: u64 = 4_000_000;
/// `FilePath.IMAGE_FILE_MAX` (`control.Controller.IMAGE_FILE_MAX`): the largest reply image `G18` will put on the page.
pub const IMAGE_FILE_MAX: u64 = 20_000_000;
/// `DOWNLOAD_MAX` (`server.DOWNLOAD_MAX`).
pub const DOWNLOAD_MAX: u64 = 100_000_000;
/// `file_preview`'s own PDF ceiling (`server.file_preview`); also `G4`'s.
pub const PDF_MAX: u64 = 30_000_000;
/// `TEXT_PREVIEW_MAX` (`server.TEXT_PREVIEW_MAX`).
pub const TEXT_PREVIEW_MAX: u64 = 2_000_000;

/// `PREVIEW_FILES` (`server.TEXT_PREVIEW_MAX`): what macOS `Preview.app` can open, and so what `can_preview` allows there.
pub const PREVIEW_FILES: &[&str] = &[
    ".pdf", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".tif", ".tiff", ".bmp", ".heic",
];

/// `OPEN_FILES` (`server.OPEN_FILES`): what "Open" may hand to the system. An unknown type can still be revealed
/// or downloaded, so this set is a refusal list, not a permission list.
pub const OPEN_FILES: &[&str] = &[
    ".pdf", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".tif", ".tiff", ".bmp", ".heic", ".txt", ".md", ".csv", ".tsv",
    ".json", ".log", ".rtf", ".docx", ".xlsx", ".pptx", ".odt", ".ods", ".odp", ".svg",
];

/// `EDITOR_FILES` (`server.EDITOR_FILES`): text and code a configured editor may open, plus the HTML documents.
pub const EDITOR_FILES: &[&str] = &[
    ".txt",
    ".md",
    ".markdown",
    ".json",
    ".jsonl",
    ".log",
    ".csv",
    ".tsv",
    ".yaml",
    ".yml",
    ".toml",
    ".ini",
    ".cfg",
    ".xml",
    ".svg",
    ".css",
    ".scss",
    ".less",
    ".js",
    ".mjs",
    ".cjs",
    ".jsx",
    ".ts",
    ".tsx",
    ".py",
    ".pyi",
    ".rb",
    ".go",
    ".rs",
    ".java",
    ".c",
    ".h",
    ".cpp",
    ".hpp",
    ".cs",
    ".swift",
    ".kt",
    ".sh",
    ".bash",
    ".zsh",
    ".sql",
    ".r",
    ".vue",
    ".svelte",
    // `| HTML_FILES` (`server.EDITOR_FILES`).
    ".html",
    ".htm",
];

/// `PICTURE` (`server.PICTURE`), used with `fullmatch`: four digits, a dot, one of four extensions.
fn is_picture(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    stem.len() == 4
        && stem.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(extension, "png" | "jpg" | "gif" | "webp")
}

const BAD_PATH: &str = "That is not a local file path.";
const OUTSIDE: &str = "This file is outside the session's working, session and temporary directories.";
const NOT_A_FILE: &str = "This file no longer exists, or is not a regular file.";
const UNREADABLE: &str = "This file could not be found or read.";

fn bad_path() -> RouteError {
    RouteError::api(StatusCode::BAD_REQUEST, BAD_PATH)
}

// ---- path resolution: `linked_file` (`server.linked_file`) ------------------------------------------------------

/// The roots a session may read from, resolved: its working directory and its own folder.
///
/// The OS temp directory is **not** a root as a whole (2026-12-23 security review M5): [`in_scoped_temp`] allows
/// only entries named `freehand-*`/`fh-*` directly under it, which is where this project's tools put their scratch
/// folders. A file dropped directly in `%TEMP%` by another program is out of bounds.
fn roots(controller: &Controller, workdir: &Path) -> Vec<PathBuf> {
    vec![workdir.to_path_buf(), control::resolve_path(controller.dir())]
}

/// Whether *path* (already resolved) sits in a `freehand-*`/`fh-*` entry directly under the OS temp directory.
///
/// Both spellings `std::env::temp_dir()` and `/tmp` are checked like the old roots were; `/tmp` resolves to a path
/// no real Windows path starts with, the same as upstream.
fn in_scoped_temp(path: &Path) -> bool {
    for base in [std::env::temp_dir(), PathBuf::from("/tmp")] {
        let base = control::resolve_path(&base);
        let Ok(relative) = path.strip_prefix(&base) else {
            continue;
        };
        let Some(first) = relative.components().next() else {
            continue;
        };
        let name = first.as_os_str().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("freehand-") || name.starts_with("fh-") {
            return true;
        }
    }
    false
}

/// `linked_file`: the one gate `file-info`, `file-preview`, `download` and (later) `pdf` share.
///
/// The steps are the source's, in its order, because each one refuses a different input: a non-string or a
/// control character (400), a `file:` URL that is not local (400), any other scheme (400), `//` or `\` after
/// decoding (400), a resolved path outside the roots (404), a path that is not a regular file (404).
pub fn linked_file(controller: &Controller, raw: &str) -> Result<PathBuf, RouteError> {
    if raw.is_empty() || raw.chars().any(|ch| (ch as u32) < 32) {
        return Err(bad_path());
    }
    let mut text = raw.to_string();
    if text.to_ascii_lowercase().starts_with("file:") {
        // `urlsplit`: `file:///C:/x` is an empty host and the path `/C:/x`; `file://localhost/x` is a local host.
        let rest = &text[5..];
        let (netloc, path) = match rest.strip_prefix("//") {
            Some(after) => match after.find('/') {
                Some(at) => (&after[..at], &after[at..]),
                None => (after, ""),
            },
            None => ("", rest),
        };
        if !(netloc.is_empty() || netloc == "localhost") || !path.starts_with('/') {
            return Err(bad_path());
        }
        text = path.to_string();
        // `/C:/…` is how a Windows `file:` URL spells a drive; the leading slash is not part of the path.
        if cfg!(windows) && drive_after_slash(&text) {
            text = text[1..].to_string();
        }
    } else if has_scheme(&text) && !(cfg!(windows) && drive_path(&text)) {
        return Err(bad_path());
    }
    let decoded = percent_decode(&text);
    if decoded.starts_with("//") || decoded.starts_with('\\') || decoded.chars().any(|ch| (ch as u32) < 32) {
        return Err(bad_path());
    }
    let workdir = control::session_workdir(controller.dir(), controller.cwd());
    let workdir = control::resolve_path(&workdir);
    let allowed = roots(controller, &workdir);
    let expanded = control::expand_user(&decoded, &control::home_dir());
    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        workdir.join(&expanded)
    };
    // `Path.resolve()`: `..` and symlinks are gone by here, so the comparison below is between real paths.
    let path = control::resolve_path(&candidate);
    let trusted_project = controller
        .settings_path
        .as_deref()
        .and_then(|settings| control::read_settings(Some(settings)).ok())
        .and_then(|settings| control::trust_for(&workdir, &settings))
        == Some(true);
    let inside = allowed
        .iter()
        .any(|root| &path == root || path.starts_with(root))
        || in_scoped_temp(&path)
        // 0.1.4: a reply may also name a file in a sibling worktree of the same repository, but only when the person
        // explicitly trusted that project (2026-12-23 security review M5): `.git/worktrees` is repository-controlled.
        || (trusted_project && freehand_workbench::workbench::flow::in_related_worktree(&workdir, &path));
    if !inside {
        return Err(RouteError::api(StatusCode::NOT_FOUND, OUTSIDE));
    }
    if !path.is_file() {
        return Err(RouteError::api(StatusCode::NOT_FOUND, NOT_A_FILE));
    }
    Ok(path)
}

/// `^[a-zA-Z][a-zA-Z0-9+.-]*:` — `http:`, `data:`, `ftp:` … but not `C:\` or `C:/`.
fn has_scheme(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    for &byte in &bytes[1..] {
        match byte {
            b':' => return true,
            _ if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-') => continue,
            _ => return false,
        }
    }
    false
}

/// `^[a-zA-Z]:[/\\]`.
fn drive_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// `^/[a-zA-Z]:/`.
fn drive_after_slash(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 4 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' && bytes[3] == b'/'
}

/// `urllib.parse.unquote`: `%XX` to a byte, the bytes read as UTF-8 with invalid sequences replaced; a lone `%`
/// and a `%` without two hex digits stay as they are.
fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                out.push(high << 4 | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

// ---- G16 / G17: a session's own images ------------------------------------------------------------------------

/// `GET /api/sessions/{sid}/images/{file}` and `…/queued-images/{file}` (`server.Handler.body`).
///
/// The name must be a `PICTURE` and the file must be in `<session>/images/` (or `<session>/.state/queue/images/`
/// for a queued message). The type comes from the extension here — these names were written by
/// `export.store_image`, so the extension is trustworthy in a way an arbitrary path's is not.
///
/// **Hardening (audit F2)**: upstream reads the whole file with `path.read_bytes()` and has no ceiling on these two
/// routes. Here both pass through [`read_capped`] at [`IMAGE_FILE_MAX`]: the stat check refuses an oversized file
/// before any bytes are read, and the `limit + 1` read catches one that grows in between. An oversized image is
/// **413** `The image is too large to show.` — the same answer `G18` gives — and at most `IMAGE_FILE_MAX + 1`
/// bytes are ever read from the file.
///
/// **Difference**: a read failure after `is_file()` is 404 `No such image.` here; upstream lets the `OSError`
/// reach its catch-all and become 500. The file is gone either way. [`Capped::Unreadable`] (open or read failure)
/// and [`Capped::TooLarge`] are mapped apart so a missing file never turns into a 413 and an oversized one never
/// turns into a 404.
pub(crate) async fn g_image(
    _: AllowedGet,
    AxumPath((sid, file)): AxumPath<(String, String)>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    g_image_at(hub, &sid, &file, false).await
}

/// `GET /api/sessions/{sid}/queued-images/{file}`: the same bytes, one folder deeper.
pub(crate) async fn g_queued_image(
    _: AllowedGet,
    AxumPath((sid, file)): AxumPath<(String, String)>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    g_image_at(hub, &sid, &file, true).await
}

async fn g_image_at(hub: Arc<Hub>, sid: &str, file: &str, queued: bool) -> Result<Response, RouteError> {
    let controller = hub.controller_async(sid).await?;
    if !is_picture(file) {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "No such image."));
    }
    let folder = if queued {
        controller.dir().join(".state").join("queue")
    } else {
        controller.dir().to_path_buf()
    };
    let path = folder.join("images").join(file);
    if !path.is_file() {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "No such image."));
    }
    let kind = match path.extension().and_then(|text| text.to_str()) {
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => return Err(RouteError::api(StatusCode::NOT_FOUND, "No such image.")),
    };
    let read_path = path.clone();
    let bytes = blocking::run(move || match read_capped(&read_path, IMAGE_FILE_MAX) {
        Ok(bytes) => Ok(bytes),
        Err(Capped::TooLarge) => Err(RouteError::api(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The image is too large to show.",
        )),
        Err(Capped::Unreadable) => Err(RouteError::api(StatusCode::NOT_FOUND, "No such image.")),
    })
    .await?;
    Ok(reply::reply(
        StatusCode::OK,
        Bytes::from(bytes),
        kind,
        &[("Cache-Control", "private, max-age=86400".to_string())],
        false,
    ))
}

// ---- G18: reply images ----------------------------------------------------------------------------------------

/// `image_mime` (`runtime/agent.py`): the MIME of the leading bytes, or `None` when they are not an image.
///
/// The extension is deliberately not consulted: a `.png` that is an HTML error page would poison the transcript
/// for every later turn, because the part stays in it.
pub fn image_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// `GET /api/sessions/{sid}/file?path=` (`control.Controller.branch`).
pub(crate) async fn g_file(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = crate::server::query_first(&uri)
        .get("path")
        .cloned()
        .unwrap_or_default();
    let (data, kind) = image_file(&controller, &raw).await?;
    Ok(reply::reply(
        StatusCode::OK,
        Bytes::from(data),
        kind,
        &[("Cache-Control", "no-store".to_string())],
        false,
    ))
}

/// `Controller.image_file`: only an image, only from the four roots, at most `IMAGE_FILE_MAX` bytes.
///
/// Note what is missing compared with [`linked_file`]: no `file:` URL handling (only a literal `file://` prefix is
/// stripped), no scheme rejection, and one 404 for "outside" and "not a file" alike.
async fn image_file(controller: &Controller, raw: &str) -> Result<(Vec<u8>, &'static str), RouteError> {
    let workdir = control::resolve_path(&control::session_workdir(controller.dir(), controller.cwd()));
    let stripped = raw.strip_prefix("file://").unwrap_or(raw);
    let expanded = control::expand_user(stripped, &control::home_dir());
    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        workdir.join(&expanded)
    };
    let path = control::resolve_path(&candidate);
    let allowed = roots(controller, &workdir);
    if !(allowed.iter().any(|root| &path == root || path.starts_with(root)) || in_scoped_temp(&path)) || !path.is_file()
    {
        return Err(RouteError::api(StatusCode::NOT_FOUND, "No such image here."));
    }
    // The stat and the read are one blocking job: the oversized refusal must still happen before the bytes are read.
    let read_path = path.clone();
    let data = blocking::run(move || {
        let size = std::fs::metadata(&read_path).map(|meta| meta.len()).unwrap_or(0);
        if size > IMAGE_FILE_MAX {
            return Err(RouteError::api(
                StatusCode::PAYLOAD_TOO_LARGE,
                "The image is too large to show.",
            ));
        }
        std::fs::read(&read_path).map_err(|_| RouteError::api(StatusCode::NOT_FOUND, "No such image here."))
    })
    .await?;
    let kind = image_mime(&data).ok_or_else(|| RouteError::api(StatusCode::NOT_FOUND, "That is not an image."))?;
    Ok((data, kind))
}

// ---- G19: what may be done with a file ------------------------------------------------------------------------

/// `GET /api/sessions/{sid}/file-info?path=` (`server.Handler.do_GET`, `133-138`).
pub(crate) async fn g_file_info(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = path_query(&uri);
    let path = linked_file(&controller, &raw)?;
    // `file_info` stats the path (`can_open` needs the executable bit off Unix); that is file IO, not reactor work.
    let info = blocking::run(move || Ok::<_, RouteError>(file_info(&path))).await?;
    Ok(reply::json(StatusCode::OK, info))
}

/// `linked_file_info` (`server.linked_file_info`).
///
/// `can_open` is the extension allowlist, plus — off Windows, where the bit means nothing — "not executable".
/// `can_browse` is an HTML document the separate preview origin may serve, `can_edit` a text/code file a configured
/// editor may open, and `can_preview` is macOS only: elsewhere the page has its own preview (`G20`).
pub fn file_info(path: &Path) -> Value {
    let suffix = suffix_lower(path);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let can_open = OPEN_FILES.contains(&suffix.as_str()) && (cfg!(windows) || !is_executable(path));
    let can_preview = can_open && cfg!(target_os = "macos") && PREVIEW_FILES.contains(&suffix.as_str());
    json!({
        "path": path.to_string_lossy(),
        "name": name,
        "can_open": can_open,
        "can_browse": crate::html_preview::HTML_FILES.contains(&suffix.as_str()),
        "can_edit": EDITOR_FILES.contains(&suffix.as_str()) || name == "Makefile" || name == "Dockerfile",
        "can_preview": can_preview,
        "reveal_label": if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" },
    })
}

/// `path.suffix.lower()`: the extension with its dot, lowercased; `""` when there is none.
fn suffix_lower(path: &Path) -> String {
    path.extension()
        .and_then(|text| text.to_str())
        .map(|text| format!(".{}", text.to_ascii_lowercase()))
        .unwrap_or_default()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    false
}

fn path_query(uri: &Uri) -> String {
    crate::server::query_first(uri).get("path").cloned().unwrap_or_default()
}

// ---- G20: file-preview (`server.linked_file_info`, doc §8.2) --------------------------------------------------------

/// `GET /api/sessions/{sid}/file-preview?path=` — a JSON description with the text inline, never the file itself.
///
/// Order matters: the document refusal (415) comes before the extension-based size limit, the PDF branch has its
/// own 30 MB ceiling and header check, and everything else is an image (≤4 MB, no read), CSV (≤2 MB, parsed) or
/// text (≤2 MB, UTF-8 with no control characters).
pub(crate) async fn g_file_preview(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let raw = path_query(&uri);
    let path = linked_file(&controller, &raw)?;
    let preview_path = path.clone();
    let mut body = blocking::run(move || file_preview(&preview_path)).await?;
    // `server.address`: an HTML document is not handed to the page as text; it gets an address on the
    // separate preview origin, which `Hub.html_previews` starts on first use.
    if body.get("kind").and_then(Value::as_str) == Some("html") {
        let preview = hub.html_previews.url(&path).map_err(reply::unexpected_error)?;
        body["preview_url"] = json!(preview);
    }
    Ok(reply::json(StatusCode::OK, body))
}

/// `file_preview`: the JSON of §8.2. HTML and SVG are source text here, never a document at our origin.
pub fn file_preview(path: &Path) -> Result<Value, RouteError> {
    let info = file_info(path);
    let suffix = suffix_lower(path);
    let with_file = |status: StatusCode, message: &str| -> RouteError {
        RouteError::api_with(status, message, "error", json!({ "file": info.clone() }))
    };
    if matches!(
        suffix.as_str(),
        ".docx" | ".xlsx" | ".pptx" | ".odt" | ".ods" | ".odp" | ".zip"
    ) {
        return Err(with_file(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "This document type has no inline preview. Download it or open it with an app instead.",
        ));
    }
    let image = matches!(suffix.as_str(), ".png" | ".jpg" | ".jpeg" | ".gif" | ".webp");
    let size = std::fs::metadata(path)
        .map(|meta| meta.len())
        .map_err(|_| RouteError::api(StatusCode::NOT_FOUND, UNREADABLE))?;
    if suffix == ".pdf" {
        if size > PDF_MAX {
            return Err(with_file(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PDF preview is limited to 30 MB. Use Download or Open in app.",
            ));
        }
        let head = read_head(path, 5);
        if !head.starts_with(b"%PDF-") {
            return Err(with_file(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "This file does not look like a PDF.",
            ));
        }
        let mut body = info;
        body["kind"] = json!("pdf");
        body["size"] = json!(size);
        return Ok(body);
    }
    let limit = if image { IMAGE_MAX } else { TEXT_PREVIEW_MAX };
    let too_large = || {
        with_file(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!(
                "This file is too large to preview (limit {} MB). Download it or open it with an app instead.",
                limit / 1_000_000
            ),
        )
    };
    if size > limit {
        return Err(too_large());
    }
    if image {
        let mut body = info;
        body["kind"] = json!("image");
        body["size"] = json!(size);
        return Ok(body);
    }
    let data = read_head(path, limit as usize + 1);
    if data.len() as u64 > limit {
        return Err(with_file(
            StatusCode::PAYLOAD_TOO_LARGE,
            "This file grew beyond the preview limit. Download it instead.",
        ));
    }
    let text = match decode_utf8_sig(&data) {
        Some(text) if !has_control(&text) => text,
        _ => {
            return Err(with_file(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "This is a binary file or not UTF-8 text. Download it or open it with an app instead.",
            ))
        }
    };
    if suffix == ".csv" || suffix == ".tsv" {
        let delimiter = if suffix == ".tsv" { '\t' } else { ',' };
        let (rows, cut) = csv_rows(&text, delimiter)
            .map_err(|_| with_file(StatusCode::UNSUPPORTED_MEDIA_TYPE, "The CSV could not be parsed."))?;
        let mut body = info;
        body["kind"] = json!("csv");
        body["size"] = json!(data.len());
        body["rows"] = Value::Array(
            rows.into_iter()
                .map(|row| Value::Array(row.into_iter().map(Value::String).collect()))
                .collect(),
        );
        body["cut"] = json!(cut);
        return Ok(body);
    }
    let mut body = info;
    // `server.file_preview`: a document the browser may open is served by the preview origin, never as our page's text.
    body["kind"] = json!(if body.get("can_browse") == Some(&Value::Bool(true)) {
        "html"
    } else {
        "text"
    });
    body["size"] = json!(data.len());
    body["text"] = json!(text);
    Ok(body)
}

/// The first *count* bytes; an unreadable file reads as empty, which the caller turns into its own 415/404.
fn read_head(path: &Path, count: usize) -> Vec<u8> {
    let mut buffer = Vec::with_capacity(count.min(64 * 1024));
    if let Ok(file) = std::fs::File::open(path) {
        let mut limited = file.take(count as u64);
        let _ = limited.read_to_end(&mut buffer);
    }
    buffer
}

/// `data.decode("utf-8-sig")`: UTF-8, and a leading BOM is not part of the text.
fn decode_utf8_sig(data: &[u8]) -> Option<String> {
    let body = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    std::str::from_utf8(body).ok().map(str::to_string)
}

/// `any(ord(c) < 32 and c not in "\n\r\t\f")`.
fn has_control(text: &str) -> bool {
    text.chars()
        .any(|ch| (ch as u32) < 32 && !matches!(ch, '\n' | '\r' | '\t' | '\u{c}'))
}

/// `csv.reader`: `delimiter`, `"` quoting with `""` for a literal quote, either `\r` or `\n` ending a line, and
/// a field longer than `csv.field_size_limit()` (131072) is the one `csv.Error` this can raise.
fn csv_rows(text: &str, delimiter: char) -> Result<(Vec<Vec<String>>, bool), ()> {
    const FIELD_LIMIT: usize = 131_072;
    let chars: Vec<char> = text.chars().collect();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut index = 0;
    while let Some(row) = csv_row(&chars, &mut index, delimiter, FIELD_LIMIT)? {
        rows.push(row.into_iter().take(100).collect());
        if rows.len() > 1000 {
            break;
        }
    }
    let cut = rows.len() > 1000;
    rows.truncate(1000);
    Ok((rows, cut))
}

fn csv_row(chars: &[char], index: &mut usize, delimiter: char, field_limit: usize) -> Result<Option<Vec<String>>, ()> {
    if *index >= chars.len() {
        return Ok(None);
    }
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut length = 0_usize;
    loop {
        if *index >= chars.len() {
            if !row.is_empty() || !field.is_empty() {
                row.push(field);
            }
            return Ok(Some(row));
        }
        let ch = chars[*index];
        if ch == '"' && field.is_empty() {
            *index += 1;
            loop {
                if *index >= chars.len() {
                    // An unterminated quote is not an error to Python's reader: it keeps what it has.
                    row.push(field);
                    return Ok(Some(row));
                }
                let inside = chars[*index];
                if inside == '"' {
                    if *index + 1 < chars.len() && chars[*index + 1] == '"' {
                        field.push('"');
                        length += 1;
                        *index += 2;
                    } else {
                        *index += 1;
                        break;
                    }
                } else {
                    field.push(inside);
                    length += 1;
                    *index += 1;
                }
                if length > field_limit {
                    return Err(());
                }
            }
            continue;
        }
        if ch == delimiter {
            row.push(std::mem::take(&mut field));
            length = 0;
            *index += 1;
            continue;
        }
        if ch == '\r' || ch == '\n' {
            if !row.is_empty() || !field.is_empty() {
                row.push(field);
            }
            *index += 1;
            if ch == '\r' && *index < chars.len() && chars[*index] == '\n' {
                *index += 1;
            }
            return Ok(Some(row));
        }
        field.push(ch);
        length += 1;
        *index += 1;
        if length > field_limit {
            return Err(());
        }
    }
}

// ---- G21: download --------------------------------------------------------------------------------------------

/// `GET /api/sessions/{sid}/download?path=` (`server.Handler.do_GET`).
///
/// Always `application/octet-stream` with `attachment`: whatever the bytes are, the browser must save them rather
/// than render them at this origin. The name is sent twice — an ASCII `download` for old clients, and the real
/// name percent-encoded in `filename*` (`RFC 5987`) — and `Content-Security-Policy: sandbox` keeps a saved HTML
/// file from doing anything if it is opened from here anyway.
/// L-4（2026-12-24）：最多 100 MB 的整份缓冲下载并发上限 2。
static DOWNLOAD_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(crate) async fn g_download(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let _download_slot = DOWNLOAD_SLOTS
        .acquire()
        .await
        .map_err(|_| RouteError::api(StatusCode::SERVICE_UNAVAILABLE, "Too many downloads in progress."))?;
    let raw = path_query(&uri);
    let path = linked_file(&controller, &raw)?;
    let read_path = path.clone();
    let body = blocking::run(move || match read_capped(&read_path, DOWNLOAD_MAX) {
        Ok(body) => Ok(body),
        Err(Capped::TooLarge) => Err(RouteError::api(
            StatusCode::PAYLOAD_TOO_LARGE,
            "This file is too large to download here. Use Show in folder instead.",
        )),
        Err(Capped::Unreadable) => Err(RouteError::api(StatusCode::NOT_FOUND, UNREADABLE)),
    })
    .await?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(reply::reply(
        StatusCode::OK,
        Bytes::from(body),
        "application/octet-stream",
        &[
            (
                "Content-Disposition",
                format!("attachment; filename=download; filename*=UTF-8''{}", quote(&name)),
            ),
            (
                "Content-Security-Policy",
                "sandbox; default-src 'none'; frame-ancestors 'none'".to_string(),
            ),
        ],
        false,
    ))
}

enum Capped {
    TooLarge,
    Unreadable,
}

/// Read at most `limit` bytes, and refuse rather than truncate: the stat check catches a file that is already too
/// big, the one-byte margin catches one that grew between the two calls (`server.Handler.do_GET`). `G21` uses it
/// at `DOWNLOAD_MAX`; `G16`/`G17` use it at [`IMAGE_FILE_MAX`].
fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, Capped> {
    let file = std::fs::File::open(path).map_err(|_| Capped::Unreadable)?;
    let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    if size > limit {
        return Err(Capped::TooLarge);
    }
    let mut buffer = Vec::with_capacity(size.min(limit) as usize);
    file.take(limit + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| Capped::Unreadable)?;
    if buffer.len() as u64 > limit {
        return Err(Capped::TooLarge);
    }
    Ok(buffer)
}

/// `urllib.parse.quote(name, safe="")`: everything but `A-Z a-z 0-9 _ . - ~` becomes `%XX` of its UTF-8 bytes.
fn quote(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut buffer = [0_u8; 4];
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | '~') {
            out.push(ch);
        } else {
            for byte in ch.encode_utf8(&mut buffer).as_bytes() {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_names_are_four_digits_and_one_of_four_extensions() {
        for good in ["0001.png", "9999.jpg", "1234.gif", "0000.webp"] {
            assert!(is_picture(good), "{good}");
        }
        for bad in [
            "1.png",
            "00001.png",
            "0001.PNG",
            "0001.jpeg",
            "abcd.png",
            "0001",
            "0001.png.tmp",
        ] {
            assert!(!is_picture(bad), "{bad}");
        }
    }

    #[test]
    fn schemes_are_told_from_drive_letters() {
        assert!(has_scheme("http://x"));
        assert!(has_scheme("data:text/plain,a"));
        // `C:/x` does look like a scheme to the regex; the caller rules it out with `drive_path` on Windows.
        assert!(has_scheme("C:/x"));
        assert!(drive_path("C:/x"));
        assert!(!has_scheme("./a:b"));
        assert!(!has_scheme("/a:b"));
        assert!(drive_path(r"C:\x"));
        assert!(!drive_path("C:x"));
        assert!(drive_after_slash("/C:/x"));
        assert!(!drive_after_slash("/C:x"));
    }

    #[test]
    fn percent_decoding_matches_the_url_parser() {
        assert_eq!(percent_decode("%2Fa"), "/a");
        assert_eq!(percent_decode("%E4%B8%AD"), "中");
        assert_eq!(percent_decode("a%zz"), "a%zz");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn mime_comes_from_the_leading_bytes() {
        assert_eq!(image_mime(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(image_mime(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(image_mime(b"GIF89a..."), Some("image/gif"));
        assert_eq!(image_mime(b"RIFF\x00\x00\x00\x00WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_mime(b"<html>"), None);
        assert_eq!(image_mime(b"RIFF"), None);
    }

    #[test]
    fn csv_quoting_and_the_row_cap() {
        let (rows, cut) = csv_rows("a,b\n\"c,d\",e\n\n", ',').expect("csv");
        assert_eq!(
            rows,
            vec![
                vec!["a".to_string(), "b".to_string()],
                vec!["c,d".to_string(), "e".to_string()],
                Vec::<String>::new(),
            ]
        );
        assert!(!cut);

        let (rows, cut) = csv_rows("a\n\"x\"\"y\"\n", ',').expect("csv");
        assert_eq!(rows[1], vec!["x\"y".to_string()]);
        assert!(!cut);

        let wide: String = (0..150).map(|index| format!("c{index},")).collect();
        let (rows, _) = csv_rows(&wide, ',').expect("csv");
        assert_eq!(rows[0].len(), 100, "a row is cut to its first 100 columns");

        let many: String = (0..1001).map(|index| format!("{index}\n")).collect();
        let (rows, cut) = csv_rows(&many, ',').expect("csv");
        assert_eq!(rows.len(), 1000);
        assert!(cut);
    }

    #[test]
    fn download_names_are_percent_encoded() {
        assert_eq!(quote("a b.txt"), "a%20b.txt");
        assert_eq!(quote("中文.txt"), "%E4%B8%AD%E6%96%87.txt");
        assert_eq!(quote("plain_-~.txt"), "plain_-~.txt");
        assert_eq!(quote("a/b"), "a%2Fb");
    }

    #[test]
    fn control_characters_except_the_four_whitespace_ones() {
        assert!(!has_control("a\n\r\t\u{c}b"));
        assert!(has_control("a\u{0}b"));
        assert!(has_control("a\u{1b}b"));
        assert!(!has_control("a\u{7f}b"));
    }

    #[test]
    fn read_capped_separates_too_large_from_unreadable() {
        let root = std::env::temp_dir().join(format!("freehand-read-capped-{}", Hub::token()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let path = root.join("image.bin");
        let missing = root.join("missing.bin");

        std::fs::write(&path, b"12345678").expect("write");
        assert_eq!(
            read_capped(&path, 8).ok().as_deref(),
            Some(&b"12345678"[..]),
            "exactly the limit is read whole"
        );
        assert!(
            matches!(read_capped(&missing, 8), Err(Capped::Unreadable)),
            "a missing file is Unreadable, which the route answers 404, never TooLarge"
        );
        assert!(
            matches!(read_capped(&root, 1_000_000), Err(Capped::Unreadable)),
            "an open/read failure (a directory, here) is Unreadable on every platform"
        );

        std::fs::write(&path, b"123456789").expect("write");
        assert!(
            matches!(read_capped(&path, 8), Err(Capped::TooLarge)),
            "one byte over the limit is TooLarge, which the route answers 413"
        );
        assert!(
            matches!(read_capped(&path, 9), Ok(bytes) if bytes == b"123456789"),
            "the same file at the larger limit is served"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
