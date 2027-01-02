//! The path gate `linked_file` and its helpers (`server.linked_file`, `file_location`, 0.2.1).
//!
//! The gate is shared by `file-info`, `file-preview`, `download`, `pdf` and the `file-action` route. The 0.2.1
//! `purpose` separates three callers that used to share one rule:
//!
//! * `access` (`file-preview`, `download`, `pdf`, `file-action` except reveal): only files inside the session's
//!   roots, after `resolve()`.
//! * `menu` (`file-info`): a file outside the roots is still refused, but a **non-symlink** external path carries
//!   its `location` in the 404 so the page can offer **Show in folder** / **Copy path** without learning more.
//! * `reveal` (`file-action` with `action="reveal"`): revealing a named external file (absolute, or under the
//!   current user's home) is allowed; a symlink target or an implicit relative path outside the roots is not.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::control::{self, Controller, RouteError};

const BAD_PATH: &str = "That is not a local file path.";
const OUTSIDE: &str = "This file is outside the session's working, session and temporary directories.";
const NOT_A_FILE: &str = "This file no longer exists, or is not a regular file.";

/// Why `linked_file` is being called (`server.linked_file`'s keyword-only `purpose`, 0.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePurpose {
    /// Read or open the file: it must be inside the session's roots.
    Access,
    /// File metadata for the context menu: an external non-symlink path is refused with its `location`.
    Menu,
    /// Reveal in the file manager: an explicitly named external non-symlink path is allowed.
    Reveal,
}

/// `server.file_location` (0.2.1): the three location keys of `linked_file_info` and of an external 404.
pub fn file_location(path: &Path) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "name": path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        "reveal_label": if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" },
    })
}

fn bad_path() -> RouteError {
    RouteError::api(StatusCode::BAD_REQUEST, BAD_PATH)
}

/// The roots a session may read from, resolved: its working directory and its own folder.
///
/// The OS temp directory is **not** a root as a whole (2026-12-23 security review M5): [`in_scoped_temp`] allows
/// only entries named `freehand-*`/`fh-*` directly under it, which is where this project's tools put their scratch
/// folders. A file dropped directly in `%TEMP%` by another program is out of bounds.
pub(crate) fn roots(controller: &Controller, workdir: &Path) -> Vec<PathBuf> {
    vec![workdir.to_path_buf(), control::resolve_path(controller.dir())]
}

/// Whether *path* (already resolved) sits in a `freehand-*`/`fh-*` entry directly under the OS temp directory.
///
/// Both spellings `std::env::temp_dir()` and `/tmp` are checked like the old roots were; `/tmp` resolves to a path
/// no real Windows path starts with, the same as upstream.
pub(crate) fn in_scoped_temp(path: &Path) -> bool {
    for base in [std::env::temp_dir(), PathBuf::from("/tmp")] {
        let base = control::resolve_path(&base);
        let Ok(relative) = path.strip_prefix(&base) else {
            continue;
        };
        let Some(first) = relative.components().next() else {
            continue;
        };
        let name = first.as_os_str().to_string_lossy().to_ascii_lowercase();
        if !(name.starts_with("freehand-") || name.starts_with("fh-")) {
            continue;
        }
        // The temp directory is shared: on Unix another local account can pre-create a `freehand-*` entry.
        // Only an entry owned by this process's user counts (F8, source review 2027-01-02). On Windows
        // `%TEMP%` already lives in the user's own profile, so there is no shared namespace to police.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            // SAFETY: `geteuid` takes no arguments and only reads the calling process effective user id.
            let owned = std::fs::symlink_metadata(base.join(first.as_os_str()))
                .map(|meta| meta.uid() == unsafe { libc::geteuid() })
                .unwrap_or(false);
            if !owned {
                continue;
            }
        }
        return true;
    }
    false
}

/// `linked_file`: the one gate `file-info`, `file-preview`, `download`, `pdf` and `file-action` share.
///
/// The steps are the source's, in its order, because each one refuses a different input: a non-string or a
/// control character (400), a `file:` URL that is not local (400), any other scheme (400), `//` or `\` after
/// decoding (400), a resolved path outside the roots (404), a path that is not a regular file (404).
pub fn linked_file(controller: &Controller, raw: &str) -> Result<PathBuf, RouteError> {
    linked_file_for(controller, raw, FilePurpose::Access)
}

/// `linked_file(c, raw, purpose=…)` (0.2.1). See [`FilePurpose`] for what the purpose changes.
pub fn linked_file_for(controller: &Controller, raw: &str, purpose: FilePurpose) -> Result<PathBuf, RouteError> {
    if raw.is_empty() || raw.chars().any(|ch| (ch as u32) < 32) {
        return Err(bad_path());
    }
    let mut text = raw.to_string();
    if text.to_ascii_lowercase().starts_with("file:") {
        // `urlsplit`: `file:///C:/x` is an empty host and the path `/C:/x`; `file://localhost/x` is a local host.
        let Some(path) = file_url_path(&text[5..]) else {
            return Err(bad_path());
        };
        text = path;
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
    // 0.2.2 (`session.local_path`): expand only the current user's home. A named `~other` is not looked up and is
    // the same 400 as any other path that is not a local file path.
    let expanded = match freehand_session::settings::local_path(&decoded) {
        Ok(path) => path,
        Err(_) => return Err(bad_path()),
    };
    let raw_absolute = expanded.is_absolute();
    let candidate = if raw_absolute {
        expanded
    } else {
        workdir.join(&expanded)
    };
    // 0.2.1: keep only explicitly named locations: an absolute path or a path under the current user's home.
    // `location` is the unresolved path (no `..`, no symlink following); it is what an external menu may name.
    let own_home = decoded.starts_with("~/") || (cfg!(windows) && decoded.starts_with("~\\"));
    let location = if raw_absolute && (own_home || !decoded.starts_with('~')) {
        Some(candidate.clone())
    } else {
        None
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
        // Never reveal a symlink target or return file metadata for an external menu.
        let exact = location.as_deref().is_some_and(|named| same_location(&path, named));
        if purpose != FilePurpose::Reveal || !exact {
            let extra = if purpose == FilePurpose::Menu && exact {
                json!({ "location": file_location(&path) })
            } else {
                json!({})
            };
            return Err(RouteError::api_with(StatusCode::NOT_FOUND, OUTSIDE, "error", extra));
        }
    }
    if !path.is_file() {
        return Err(RouteError::api(StatusCode::NOT_FOUND, NOT_A_FILE));
    }
    Ok(path)
}

/// Python's `Path` equality on this platform: case-insensitive and separator-normalised on Windows.
fn same_location(path: &Path, location: &Path) -> bool {
    if cfg!(windows) {
        path.to_string_lossy().replace('/', "\\").to_lowercase()
            == location.to_string_lossy().replace('/', "\\").to_lowercase()
    } else {
        path == location
    }
}

/// `urllib.parse.urlsplit(raw).path` for the part after `file:`: an empty or `localhost` host and an absolute
/// path; the query and fragment are dropped (`file:///C:/x?y#z` opens `/C:/x`, like upstream, docs/18 2026-12-30).
fn file_url_path(rest: &str) -> Option<String> {
    let (netloc, path) = match rest.strip_prefix("//") {
        Some(after) => match after.find('/') {
            Some(at) => (&after[..at], &after[at..]),
            None => (after, ""),
        },
        None => ("", rest),
    };
    if !(netloc.is_empty() || netloc == "localhost") || !path.starts_with('/') {
        return None;
    }
    let path = match path.find(['?', '#']) {
        Some(at) => &path[..at],
        None => path,
    };
    Some(path.to_string())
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
    for (index, &byte) in bytes.iter().enumerate().skip(1) {
        if index == 0 {
            continue;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_drop_query_and_fragment() {
        assert_eq!(file_url_path("///C:/x?y#z"), Some("/C:/x".to_string()));
        assert_eq!(file_url_path("//localhost/x?a=1"), Some("/x".to_string()));
        assert_eq!(file_url_path("//other/x"), None);
        assert_eq!(file_url_path("/tmp/a b#c"), Some("/tmp/a b".to_string()));
        assert_eq!(file_url_path("relative?x"), None);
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
}
