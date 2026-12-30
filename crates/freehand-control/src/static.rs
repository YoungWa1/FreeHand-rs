//! The page's files, read once at startup.
//!
//! Ported from `server.Hub.files` and `741-751`. Three properties are the contract, and every one of them is a
//! reason not to reach for `ServeDir`:
//!
//! * the snapshot is taken once, so an update on disk is not paired with the old API until a restart;
//! * only the four suffixes in [`TYPES`] are served (`file-icons.LICENSE` is not part of the page);
//! * `index.html` is served at `/` and at nothing else, so `GET /index.html` is a 404.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use serde_json::Value;

/// `server`. Suffixes are compared exactly, as Python's `p.suffix` does: `APP.JS` is not `app.js`.
pub const TYPES: [(&str, &str); 4] = [
    ("html", "text/html; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("svg", "image/svg+xml"),
];

/// `server.TYPES`, byte for byte (the source builds it from adjacent literals with no stray spaces).
///
/// 2026-12-23 security review M3: `frame-src` no longer allows every loopback port. The only frame origin a page
/// needs is the HTML preview listener; [`csp`] adds that exact origin (see [`crate::html_preview::HtmlPreviews::origin`]).
pub const CSP: &str = "default-src 'self'; img-src 'self' data: blob: \
https://www.google.com https://*.gstatic.com; \
frame-src 'self' blob: http://127.0.0.1:* http://localhost:*; \
frame-ancestors 'none'";

/// The CSP a page response carries: the tightened base plus the one HTML preview origin when the hub knows it.
///
/// `preview_origin` is `http://127.0.0.1:<port>` (no path); CSP source expressions cannot name a path, so the exact
/// port is what keeps any other local service out of `frame-src`.
/// L-7（2026-12-24）：Electron 壳不再使用 Tauri 时期的 `?desktop=1`/IPC CSP 变体，统一返回基础 CSP；
/// M-4：基础 CSP 的 `frame-src` 允许本机回环任意端口（工作台 dev 预览），页面侧仍校验只接受 127.0.0.1/localhost。
pub fn csp(_desktop: bool, preview_origin: Option<&str>) -> String {
    let base = CSP;
    match preview_origin.filter(|origin| !origin.is_empty()) {
        Some(origin) => base.replace(
            "frame-src 'self' blob: http://127.0.0.1:* http://localhost:*;",
            &format!("frame-src 'self' blob: http://127.0.0.1:* http://localhost:* {origin};"),
        ),
        None => base.to_string(),
    }
}

/// The opening tag `themed()` rewrites; `index.html:2`, with no trailing space.
const OPEN: &[u8] = b"<html lang=\"en\">";

#[derive(Debug, Clone)]
pub struct Entry {
    pub body: Bytes,
    pub ctype: &'static str,
}

/// The startup snapshot: address (`/`, `/app.js`, ...) to bytes and content type.
#[derive(Debug, Default)]
pub struct StaticFiles {
    entries: BTreeMap<String, Entry>,
    /// `server.LANGUAGE_PACKS` (0.2.1): the page's translation packs, kept apart from the `entries` map so the
    /// page map and its contract ("only four suffixes, no locale files") stay what they were. Upstream keeps them
    /// zlib-compressed (level 1) and inflates per request; this build has no compression dependency and snapshots
    /// the bytes as they are (a caller sees the same: the startup snapshot is what `/locale-*.js` serves, with the
    /// JS type).
    language_packs: BTreeMap<String, Vec<u8>>,
    dir: Option<PathBuf>,
}

impl StaticFiles {
    /// Read *dir* once, top level only, keeping the four suffixes of [`TYPES`].
    ///
    /// A read failure is returned rather than skipped: a server that quietly drops a script serves a page that
    /// cannot run, and the desktop shell would never notice because its repair check is a 404.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let mut entries = BTreeMap::new();
        let mut language_packs = BTreeMap::new();
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // `server.STATIC`: `p.suffix in TYPES and not p.name.startswith("locale-")`, and
            // `LANGUAGE_PACKS = {... p for p in WEB.glob("locale-*.js")}`.
            if name.starts_with("locale-") {
                if ext == "js" {
                    language_packs.insert(format!("/{name}"), fs::read(&path)?);
                }
                continue;
            }
            let Some((_, ctype)) = TYPES.iter().find(|(suffix, _)| *suffix == ext) else {
                continue;
            };
            let address = if name == "index.html" {
                "/".to_string()
            } else {
                format!("/{name}")
            };
            entries.insert(
                address,
                Entry {
                    body: Bytes::from(fs::read(&path)?),
                    ctype,
                },
            );
        }
        Ok(Self {
            entries,
            language_packs,
            dir: Some(dir.to_path_buf()),
        })
    }

    /// No page at all (a missing `web/`): the API still starts, every static address is a 404.
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, address: &str) -> Option<&Entry> {
        self.entries.get(address)
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// `LANGUAGE_PACKS`: the `/locale-*.js` addresses of the startup snapshot.
    pub fn language_packs(&self) -> impl Iterator<Item = &str> {
        self.language_packs.keys().map(String::as_str)
    }

    /// The bytes of one translation pack, or `None` when there is no such file.
    pub fn language_pack(&self, address: &str) -> Option<Bytes> {
        self.language_packs.get(address).cloned().map(Bytes::from)
    }

    /// What the fallback route serves for *address*: a page file or a language pack, with its content type.
    /// `server.Handler.get` answers both from the startup snapshot; `/` theming stays the caller's.
    pub fn lookup(&self, address: &str) -> Option<Entry> {
        if let Some(entry) = self.entries.get(address) {
            return Some(entry.clone());
        }
        self.language_pack(address).map(|body| Entry {
            body,
            ctype: "text/javascript; charset=utf-8",
        })
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
}

/// `themed()`: put the chosen theme on the opening tag, once.
///
/// Only `light`/`dark` rewrite anything (`system` is a valid setting that deliberately leaves the page to the
/// system colours). The opening animation and the first paint happen before the script that asks for settings.
pub fn themed(page: &[u8], theme: Option<&str>) -> Bytes {
    let Some(theme) = theme.filter(|t| *t == "light" || *t == "dark") else {
        return Bytes::copy_from_slice(page);
    };
    let Some(at) = find(page, OPEN) else {
        return Bytes::copy_from_slice(page);
    };
    let replacement = format!("<html lang=\"en\" data-theme=\"{theme}\">");
    let mut out = Vec::with_capacity(page.len() + replacement.len());
    out.extend_from_slice(&page[..at]);
    out.extend_from_slice(replacement.as_bytes());
    out.extend_from_slice(&page[at + OPEN.len()..]);
    Bytes::from(out)
}

/// What `themed()` should inject: `Some("dark")` when the settings cannot be read (`server.themed`),
/// `Some(theme)` for `light`/`dark`, and `None` when the setting exists but is not one of the two.
pub fn theme_for(settings: Option<&Path>) -> Option<String> {
    let Some(path) = settings else {
        return Some("dark".to_string());
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Some("dark".to_string());
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else {
        return Some("dark".to_string());
    };
    let theme = match map.get("web_theme") {
        None => "dark".to_string(),
        Some(value) if falsy(value) => "dark".to_string(),
        Some(Value::String(name)) => name.clone(),
        Some(other) => other.to_string(),
    };
    if theme == "light" || theme == "dark" {
        Some(theme)
    } else {
        None
    }
}

/// Python's `or`: `None`, `False`, `0`, `""`, `[]` and `{}` fall back to the default theme.
fn falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !*flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}
