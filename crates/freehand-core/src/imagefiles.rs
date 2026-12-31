//! Freeze local transcript images once and expand their session-relative references only for requests
//! (`runtime/imagefiles.py`, upstream 0.1.6).
//!
//! The transcript keeps `freehand-image:<sha256>`; the bytes live under `<session>/image-blobs/<sha256>`. A local
//! file named in a user message is frozen when the transcript is saved; requests expand the reference to a data URL
//! (or, for Anthropic, a URL source naming the snapshot) without re-reading the original file.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};

/// The prefix a frozen image reference carries in the transcript.
pub const PREFIX: &str = "freehand-image:";
/// The directory under a session folder holding the frozen bytes.
pub const DIRECTORY: &str = "image-blobs";
/// The largest local image read into a snapshot.
pub const MAX_BYTES: usize = 20_000_000;

/// Supported image MIME type from the leading bytes (`imagefiles.image_mime`).
pub fn image_mime(data: &[u8]) -> &'static str {
    crate::tokens::image_mime(data)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Check PNG chunk framing and checksums without decompressing untrusted pixel data.
fn complete_png(data: &[u8]) -> bool {
    if data.len() < 16 || &data[8..16] != b"\x00\x00\x00\x0dIHDR" {
        return false;
    }
    let mut pos = 8usize;
    let mut has_pixels = false;
    while pos + 12 <= data.len() {
        let size = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let kind = &data[pos + 4..pos + 8];
        let end = match pos.checked_add(8).and_then(|value| value.checked_add(size)) {
            Some(end) if end + 4 <= data.len() => end,
            _ => return false,
        };
        let expected = u32::from_be_bytes([data[end], data[end + 1], data[end + 2], data[end + 3]]);
        if crc32(&data[pos + 4..end]) != expected {
            return false;
        }
        if kind == b"IDAT" && size > 0 {
            has_pixels = true;
        }
        if kind == b"IEND" {
            return has_pixels && size == 0;
        }
        pos = end + 4;
    }
    false
}

/// Whether the bytes look like a complete image (framing, not pixel decoding).
pub fn looks_complete(data: &[u8]) -> bool {
    match image_mime(data) {
        "image/png" => complete_png(data),
        "image/jpeg" => data
            .windows(2)
            .position(|window| window == b"\xff\xda")
            .and_then(|scan| scan.checked_add(8))
            .and_then(|start| data.get(start..))
            .is_some_and(|rest| rest.windows(2).any(|window| window == b"\xff\xd9")),
        "image/gif" => data
            .get(13..)
            .and_then(|body| body.iter().position(|byte| *byte == b','))
            .and_then(|offset| 13usize.checked_add(offset))
            .and_then(|frame| frame.checked_add(11))
            .and_then(|start| data.get(start..))
            .is_some_and(|rest| rest.windows(2).any(|window| window == b"\x00;")),
        "image/webp" => {
            if data.len() < 16 {
                return false;
            }
            let end = 8usize + u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
            end > 20 && end <= data.len() && matches!(&data[12..16], b"VP8 " | b"VP8L" | b"VP8X")
        }
        _ => false,
    }
}

fn read_image(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let meta = match fs::metadata(path) {
        Ok(meta) if meta.is_file() => meta,
        _ => return Err("image does not exist or is not a regular file.".to_string()),
    };
    if meta.len() as usize > limit {
        return Err("image is too large.".to_string());
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut data))
        .map_err(|error| error.to_string())?;
    if data.len() > limit {
        return Err("image is too large.".to_string());
    }
    if !looks_complete(&data) {
        return Err("not a supported PNG, JPEG, GIF or WEBP image.".to_string());
    }
    Ok(data)
}

fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let hex = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("invalid file URL.".to_string());
            }
            let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) else {
                return Err("invalid file URL.".to_string());
            };
            out.push(high * 16 + low);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "invalid file URL.".to_string())
}

fn expanduser(raw: &str) -> String {
    if raw == "~" {
        return std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return Path::new(&home).join(rest).to_string_lossy().into_owned();
        }
    }
    raw.to_string()
}

fn absolute(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `imagefiles._local_path`: the path a local image reference names, in the form the filesystem wants.
///
/// 0.2.0: a `file:` URL of a Windows path arrives as `/C:/…` (`urlsplit` keeps the leading slash), which Windows does
/// not accept as a drive path — the slash is dropped there. A UNC path (`\\host\share`) is refused outright: it
/// reaches another machine's share, which is never one of the allowed roots.
fn local_path(raw: &str) -> Result<String, String> {
    let mut raw = raw.to_string();
    if raw.to_ascii_lowercase().starts_with("file:") {
        let rest = &raw[5..];
        let rest = rest.strip_prefix("//").unwrap_or(rest);
        let (netloc, path_part) = rest
            .split_once('/')
            .map(|(host, path)| (host, format!("/{path}")))
            .unwrap_or(("", rest.to_string()));
        if !netloc.eq_ignore_ascii_case("") && !netloc.eq_ignore_ascii_case("localhost") {
            return Err("not a local file URL.".to_string());
        }
        if !path_part.starts_with('/') {
            return Err("not a local file URL.".to_string());
        }
        raw = percent_decode(&path_part)?;
        if cfg!(windows) && has_windows_drive(&raw[1.min(raw.len())..]) && raw.starts_with('/') {
            raw = raw[1..].to_string();
        }
    }
    if cfg!(windows) && raw.replace('\\', "/").starts_with("//") {
        return Err("not a local file path.".to_string());
    }
    if raw.contains('\0') {
        return Err("local image path contains a NUL byte.".to_string());
    }
    Ok(raw)
}

/// `^[A-Za-z]:/` — a Windows drive path, which `file:` URLs spell with a leading slash.
fn has_windows_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

/// `imagefiles.local_data`: the bytes of a local image named in a user message, within the allowed roots.
pub fn local_data(raw: &str, workdir: &Path, home: Option<&Path>, limit: usize) -> Result<Vec<u8>, String> {
    let raw = local_path(raw)?;
    let expanded = PathBuf::from(expanduser(&raw));
    let combined = if expanded.is_absolute() {
        expanded
    } else {
        workdir.join(expanded)
    };
    let clean = |path: PathBuf| -> PathBuf {
        let text = path.to_string_lossy().into_owned();
        PathBuf::from(crate::paths::strip_verbatim(&text))
    };
    let resolved = clean(fs::canonicalize(&combined).unwrap_or_else(|_| absolute(&combined)));
    // 0.2.0: `/tmp` is a POSIX root; on Windows it is not a directory at all.
    let mut roots = vec![workdir.to_path_buf(), std::env::temp_dir()];
    if !cfg!(windows) {
        roots.push(PathBuf::from("/tmp"));
    }
    if let Some(home) = home {
        let images = home.join("images");
        if !fs::symlink_metadata(&images).is_ok_and(|meta| crate::safepath::is_link(&meta)) {
            roots.push(images);
        }
    }
    let resolve_root = |root: &Path| clean(fs::canonicalize(root).unwrap_or_else(|_| absolute(root)));
    let inside = resolved
        .ancestors()
        .skip(1)
        .any(|parent| roots.iter().any(|root| resolve_root(root) == parent));
    if !inside {
        return Err("image is outside the working, attachment and temporary directories.".to_string());
    }
    read_image(&resolved, limit)
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Store bytes under `<home>/image-blobs/<sha256>` atomically and return the transcript reference.
pub fn store(home: &Path, data: &[u8]) -> Result<String, String> {
    let folder = home.join(DIRECTORY);
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&folder, fs::Permissions::from_mode(0o700));
    }
    if fs::symlink_metadata(&folder).is_ok_and(|meta| crate::safepath::is_link(&meta)) {
        return Err("invalid image storage directory.".to_string());
    }
    let digest = sha256_hex(data);
    let target = folder.join(&digest);
    if !target.exists() {
        let temp = folder.join(format!(".{digest}.{}.tmp", std::process::id()));
        let written = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&temp)?;
            file.write_all(data)?;
            file.sync_all()?;
            fs::rename(&temp, &target)
        })();
        let _ = fs::remove_file(&temp);
        written.map_err(|error| error.to_string())?;
    }
    Ok(format!("{PREFIX}{digest}"))
}

fn block_url(block: &Map<String, Value>) -> Option<String> {
    match block.get("type").and_then(Value::as_str) {
        Some("image") => {
            if let Some(source) = block.get("source").and_then(Value::as_object) {
                if source.get("type").and_then(Value::as_str) == Some("base64")
                    && source
                        .get("data")
                        .and_then(Value::as_str)
                        .is_some_and(|data| !data.is_empty())
                {
                    return None;
                }
                if source.get("type").and_then(Value::as_str) == Some("url") {
                    if let Some(url) = source.get("url").and_then(Value::as_str).filter(|url| !url.is_empty()) {
                        return Some(url.to_string());
                    }
                }
            }
            block
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
                .map(str::to_string)
        }
        Some("image_url" | "input_image") => {
            let mut raw = block.get("image_url").cloned();
            while let Some(Value::Object(map)) = raw.as_ref() {
                raw = map.get("url").or_else(|| map.get("image_url")).cloned();
            }
            raw.and_then(|value| value.as_str().map(str::to_string))
                .filter(|url| !url.is_empty())
                .or_else(|| {
                    block
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|path| !path.is_empty())
                        .map(str::to_string)
                })
        }
        _ => None,
    }
}

fn unavailable(provider: &str, reason: &str, cache: Option<&Value>) -> Value {
    let kind = if provider == "openai-responses" {
        "input_text"
    } else {
        "text"
    };
    let mut block = Map::new();
    block.insert("type".to_string(), Value::String(kind.to_string()));
    block.insert(
        "text".to_string(),
        Value::String(format!("[harness] image not sent: {reason}")),
    );
    if let Some(cache) = cache {
        block.insert("cache_control".to_string(), cache.clone());
    }
    Value::Object(block)
}

fn image_block(provider: &str, value: &str, detail: Option<&str>, cache: Option<&Value>) -> Value {
    let detail = detail.filter(|detail| matches!(*detail, "auto" | "low" | "high"));
    let mut out = Map::new();
    match provider {
        "anthropic" => {
            out.insert("type".to_string(), Value::String("image".to_string()));
            let source = if let Some(rest) = value.strip_prefix("data:") {
                rest.split_once(";base64,")
                    .map(|(mime, data)| json!({"type": "base64", "media_type": mime, "data": data}))
                    .unwrap_or_else(|| json!({"type": "url", "url": value}))
            } else {
                json!({"type": "url", "url": value})
            };
            out.insert("source".to_string(), source);
            if let Some(cache) = cache {
                out.insert("cache_control".to_string(), cache.clone());
            }
        }
        "openai-responses" => {
            out.insert("type".to_string(), Value::String("input_image".to_string()));
            out.insert("image_url".to_string(), Value::String(value.to_string()));
            if let Some(detail) = detail {
                out.insert("detail".to_string(), Value::String(detail.to_string()));
            }
        }
        _ => {
            out.insert("type".to_string(), Value::String("image_url".to_string()));
            let mut url = Map::new();
            url.insert("url".to_string(), Value::String(value.to_string()));
            if let Some(detail) = detail {
                url.insert("detail".to_string(), Value::String(detail.to_string()));
            }
            out.insert("image_url".to_string(), Value::Object(url));
            if let Some(cache) = cache {
                out.insert("cache_control".to_string(), cache.clone());
            }
        }
    }
    Value::Object(out)
}

fn replace_content(
    provider: &str,
    block: &Value,
    convert: &mut dyn FnMut(&str) -> Result<Option<String>, String>,
    inline: bool,
) -> Value {
    let Some(map) = block.as_object() else {
        return block.clone();
    };
    if map.get("type").and_then(Value::as_str) == Some("tool_result") {
        if let Some(Value::Array(content)) = map.get("content") {
            let replaced: Vec<Value> = content
                .iter()
                .map(|part| replace_content(provider, part, convert, inline))
                .collect();
            let changed = content.iter().zip(replaced.iter()).any(|(old, new)| old != new);
            if !changed {
                return block.clone();
            }
            let mut next = map.clone();
            next.insert("content".to_string(), Value::Array(replaced));
            return Value::Object(next);
        }
    }
    let mut url = block_url(map);
    // `inline` (`imagefiles.capture(pending=…)`): an attachment the person just added arrives as an Anthropic
    // `image` block whose base64 source is inline, not as a URL — the data URL is what gets frozen into a snapshot.
    if inline && map.get("type").and_then(Value::as_str) == Some("image") {
        if let Some(source) = map.get("source").and_then(Value::as_object) {
            if source.get("type").and_then(Value::as_str) == Some("base64") {
                let media = source.get("media_type").unwrap_or(&Value::Null);
                let data = source.get("data").unwrap_or(&Value::Null);
                url = Some(format!(
                    "data:{};base64,{}",
                    crate::py::py_str(media),
                    crate::py::py_str(data)
                ));
            }
        }
    }
    let Some(url) = url else {
        return block.clone();
    };
    let cache = map.get("cache_control");
    let value = match convert(&url) {
        Ok(Some(value)) => value,
        Ok(None) => return block.clone(),
        Err(reason) => return unavailable(provider, &reason, cache),
    };
    let detail = map.get("detail").and_then(Value::as_str).or_else(|| {
        map.get("image_url")
            .and_then(Value::as_object)
            .and_then(|raw| raw.get("detail"))
            .and_then(Value::as_str)
    });
    image_block(provider, &value, detail, cache)
}

fn replace_items(
    provider: &str,
    items: &[Value],
    convert: &mut dyn FnMut(&str) -> Result<Option<String>, String>,
) -> Vec<Value> {
    replace_items_inline(provider, items, convert, false)
}

fn replace_items_inline(
    provider: &str,
    items: &[Value],
    convert: &mut dyn FnMut(&str) -> Result<Option<String>, String>,
    inline: bool,
) -> Vec<Value> {
    items
        .iter()
        .map(|item| {
            let Some(map) = item.as_object() else {
                return item.clone();
            };
            if map.get("role").and_then(Value::as_str) != Some("user") {
                return item.clone();
            }
            let Some(Value::Array(content)) = map.get("content") else {
                return item.clone();
            };
            let replaced: Vec<Value> = content
                .iter()
                .map(|part| replace_content(provider, part, convert, inline))
                .collect();
            if content.iter().zip(replaced.iter()).all(|(old, new)| old == new) {
                return item.clone();
            }
            let mut next = map.clone();
            next.insert("content".to_string(), Value::Array(replaced));
            Value::Object(next)
        })
        .collect()
}

/// `^[A-Za-z]:[/\\]` — a Windows drive path, which is a local path and not a URL scheme.
fn is_windows_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\')
}

/// `freeze` of `imagefiles.capture` for a local reference: the snapshot reference, or `None` for a URL that is not a
/// local file at all.
fn freeze_local(url: &str, workdir: &Path, home: &Path, limit: usize) -> Result<Option<String>, String> {
    let lower = url.to_ascii_lowercase();
    let drive = cfg!(windows) && is_windows_drive(url);
    if !drive && !lower.starts_with("file:") {
        if let Some(colon) = url.find(':') {
            let scheme = &url[..colon];
            if scheme.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
            {
                return Ok(None);
            }
        }
    }
    let data = local_data(url, workdir, Some(home), limit)?;
    store(home, &data).map(Some)
}

/// Whether `freeze_local` could rewrite this URL: local paths, `file:` URLs and Windows drive paths are frozen;
/// a URL with a real scheme (`https:`, `data:`, `freehand-image:`, …) is returned unchanged (`Ok(None)`).
fn url_needs_freeze(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let drive = cfg!(windows) && is_windows_drive(url);
    if !drive && !lower.starts_with("file:") {
        if let Some(colon) = url.find(':') {
            let scheme = &url[..colon];
            if scheme.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
            {
                return false;
            }
        }
    }
    true
}

/// Whether one content part would go through `replace_content`'s URL conversion at all.
fn part_needs_freeze(part: &Value) -> bool {
    let Some(map) = part.as_object() else {
        return false;
    };
    if map.get("type").and_then(Value::as_str) == Some("tool_result") {
        if let Some(Value::Array(content)) = map.get("content") {
            return content.iter().any(part_needs_freeze);
        }
    }
    block_url(map).is_some_and(|url| url_needs_freeze(&url))
}

/// Whether one transcript item holds an image reference the capture path could rewrite (read-only scan).
fn item_needs_freeze(item: &Value) -> bool {
    let Some(map) = item.as_object() else {
        return false;
    };
    if map.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let Some(Value::Array(content)) = map.get("content") else {
        return false;
    };
    content.iter().any(part_needs_freeze)
}

/// `imagefiles.capture`: freeze local file references in the transcript into session snapshots.
pub fn capture_items(items: &[Value], provider: &str, workdir: &Path, home: &Path, limit: usize) -> Vec<Value> {
    if !items.iter().any(item_needs_freeze) {
        return items.to_vec();
    }
    let mut freeze = |url: &str| -> Result<Option<String>, String> { freeze_local(url, workdir, home, limit) };
    replace_items(provider, items, &mut freeze)
}

/// Fast path of [`capture_items`] for callers that own the item list: returns `None` when a read-only scan finds no
/// local image reference to freeze (the input is already final), so nothing is cloned. Otherwise returns the same
/// result as [`capture_items`] when it differs from `items` (and `None` in the degenerate equal case).
pub fn capture_items_if_needed(
    items: &[Value],
    provider: &str,
    workdir: &Path,
    home: &Path,
    limit: usize,
) -> Option<Vec<Value>> {
    if !items.iter().any(item_needs_freeze) {
        return None;
    }
    let captured = capture_items(items, provider, workdir, home, limit);
    (captured != items).then_some(captured)
}

/// `imagefiles.capture(agent, pending)` (0.2.0): freeze one attachment the person just added, before it enters the
/// transcript.
///
/// An inline base64 image — how a paste or an attach arrives — is decoded, checked for completeness and stored, so the
/// transcript holds a snapshot reference and never a second copy of the bytes; a local path in the same message is
/// frozen as it is for a transcript. The result is the one-item list `_replace([pending], …)` returns.
pub fn capture_pending(pending: &Value, provider: &str, workdir: &Path, home: &Path, limit: usize) -> Vec<Value> {
    let mut freeze = |url: &str| -> Result<Option<String>, String> {
        if url.starts_with("data:image/") {
            if let Some((_, encoded)) = url.split_once(";base64,") {
                let data = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|_| "invalid or oversized image attachment.".to_string())?;
                if data.len() > MAX_BYTES || !looks_complete(&data) {
                    return Err("invalid or oversized image attachment.".to_string());
                }
                return store(home, &data).map(Some);
            }
        }
        freeze_local(url, workdir, home, limit)
    };
    replace_items_inline(provider, std::slice::from_ref(pending), &mut freeze, true)
}

/// `imagefiles.outgoing`: expand `freehand-image:` references for one request.
pub fn outgoing_items(items: &[Value], provider: &str, home: &Path) -> Vec<Value> {
    let mut expand = |url: &str| -> Result<Option<String>, String> {
        let Some(digest) = url.strip_prefix(PREFIX) else {
            return Ok(None);
        };
        let folder = home.join(DIRECTORY);
        let digest_ok = digest.len() == 64 && digest.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if !digest_ok
            || fs::symlink_metadata(&folder).is_ok_and(|meta| crate::safepath::is_link(&meta))
            || fs::symlink_metadata(folder.join(digest)).is_ok_and(|meta| crate::safepath::is_link(&meta))
        {
            return Err("invalid image snapshot.".to_string());
        }
        let data = read_image(&folder.join(digest), MAX_BYTES)?;
        if sha256_hex(&data) != digest {
            return Err("image snapshot has changed.".to_string());
        }
        let mime = image_mime(&data);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
        Ok(Some(format!("data:{mime};base64,{encoded}")))
    };
    replace_items(provider, items, &mut expand)
}

/// Whether a transcript item list contains any frozen reference (for copying `image-blobs` on fork).
pub fn references_snapshot(items: &[Value]) -> bool {
    items.iter().any(|item| item.to_string().contains(PREFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_png() -> Vec<u8> {
        vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R', 0x00, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
            0x0a, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d,
            0xb4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ]
    }

    #[test]
    fn png_framing_and_crc_are_checked() {
        // A tiny valid 1x1 PNG (IHDR + IDAT + IEND).
        let png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R', 0x00, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
            0x0a, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d,
            0xb4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ];
        assert!(looks_complete(png));
        let mut broken = png.to_vec();
        broken[40] ^= 0xff;
        assert!(!looks_complete(&broken), "a bad CRC rejects the image");
        assert!(!looks_complete(b"not an image"));
    }

    /// A minimal JPEG whose EOI starts exactly at `scan + 8` (scan is the first `\xff\xda`).
    fn valid_jpeg() -> Vec<u8> {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xda];
        jpeg.extend_from_slice(&[0u8; 6]);
        jpeg.extend_from_slice(b"\xff\xd9");
        jpeg
    }

    /// A minimal GIF whose frame comma is at index 13 and whose `\x00;` trailer starts at `frame + 11`.
    fn valid_gif() -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0u8; 7]);
        gif.push(b',');
        gif.extend_from_slice(&[0u8; 10]);
        gif.extend_from_slice(b"\x00;");
        gif
    }

    #[test]
    fn looks_complete_rejects_truncated_jpeg_and_gif_without_panicking() {
        // Regression (F1): these truncated inputs used to slice past the end of the buffer and panic.
        assert!(!looks_complete(b"\xff\xd8\xff\xda"));
        assert!(!looks_complete(b"GIF89a"));

        // A GIF of at least 13 bytes whose only comma sits at/near the end (frame + 11 is past the end).
        let comma_at_end: &[u8] = b"GIF89a........,";
        assert_eq!(comma_at_end.len(), 15);
        assert_eq!(comma_at_end.iter().position(|byte| *byte == b','), Some(14));
        assert!(!looks_complete(comma_at_end));
        assert!(!looks_complete(b"GIF89a\x00\x00\x00\x00\x00\x00\x00,"));

        // Every truncation of the JPEG/GIF magic prefixes is rejected without panicking.
        for magic in [&b"\xff\xd8\xff"[..], &b"GIF87a"[..], &b"GIF89a"[..]] {
            for len in 0..=magic.len() {
                assert!(!looks_complete(&magic[..len]));
            }
        }

        // Positive framing samples are still accepted, and every proper prefix of them is rejected.
        let jpeg = valid_jpeg();
        let gif = valid_gif();
        assert!(looks_complete(&jpeg));
        assert!(looks_complete(&gif));
        for len in 0..jpeg.len() {
            assert!(
                !looks_complete(&jpeg[..len]),
                "JPEG prefix of {len} bytes must be incomplete"
            );
        }
        for len in 0..gif.len() {
            assert!(
                !looks_complete(&gif[..len]),
                "GIF prefix of {len} bytes must be incomplete"
            );
        }

        // Boundary semantics: EOI must start at scan + 8 or later; an EOI one byte earlier does not count.
        let early_jpeg_eoi: &[u8] = &[0xff, 0xd8, 0xff, 0xda, 0, 0, 0, 0, 0, 0xff, 0xd9];
        assert_eq!(
            early_jpeg_eoi.windows(2).position(|window| window == b"\xff\xda"),
            Some(2)
        );
        assert_eq!(
            early_jpeg_eoi.windows(2).position(|window| window == b"\xff\xd9"),
            Some(9)
        );
        assert!(!looks_complete(early_jpeg_eoi));

        // Boundary semantics: GIF `\x00;` must start at frame + 11 or later; ending there is not enough.
        let mut early_gif_trailer = b"GIF89a".to_vec();
        early_gif_trailer.extend_from_slice(&[0u8; 7]);
        early_gif_trailer.push(b',');
        early_gif_trailer.extend_from_slice(&[0u8; 9]);
        early_gif_trailer.extend_from_slice(b"\x00;"); // `\x00` at 23 == frame + 10, `;` at frame + 11
        assert_eq!(early_gif_trailer.len(), 25);
        assert!(!looks_complete(&early_gif_trailer));
    }

    /// 0.2.0 (`imagefiles._local_path`): a `file:` URL of a Windows path keeps its leading slash through `urlsplit`
    /// and has to lose it; a UNC path is refused outright.
    #[test]
    fn a_windows_file_url_loses_its_leading_slash_and_a_unc_path_is_refused() {
        if cfg!(windows) {
            assert_eq!(
                local_path("file:///C:/Users/person/shot.png").expect("a drive path is local"),
                "C:/Users/person/shot.png"
            );
            assert_eq!(
                local_path("file://localhost/D:/img/a%20b.png").expect("a drive path is local"),
                "D:/img/a b.png"
            );
            assert!(local_path("file:/C:/shot.png").is_ok());
            for unc in ["//server/share/shot.png", "\\\\server\\share\\shot.png"] {
                let error = local_path(unc).expect_err("a UNC path reaches another machine");
                assert_eq!(error, "not a local file path.");
            }
            // A POSIX-looking path stays as it is: the rule is the drive letter, not the leading slash.
            assert_eq!(local_path("/tmp/a.png").expect("a path"), "/tmp/a.png");
        } else {
            assert_eq!(
                local_path("file:///C:/Users/person/shot.png").expect("a path"),
                "/C:/Users/person/shot.png"
            );
            assert_eq!(
                local_path("//server/share/shot.png").expect("a path"),
                "//server/share/shot.png"
            );
        }
        // Unchanged on every platform: another host in a `file:` URL, and a NUL byte.
        assert_eq!(
            local_path("file://example.com/a.png").expect_err("another host"),
            "not a local file URL."
        );
        assert_eq!(
            local_path("a\0b.png").expect_err("a NUL byte"),
            "local image path contains a NUL byte."
        );
    }

    /// 0.2.0 (`imagefiles.capture(agent, pending=…)`): an attachment that arrives as an inline base64 `image` block
    /// is stored as a snapshot, so the transcript holds `freehand-image:<sha256>` and not a second copy of the bytes.
    /// An incomplete or oversized one is refused rather than snapshotted.
    #[test]
    fn a_pending_inline_attachment_becomes_a_snapshot() {
        let home = std::env::temp_dir().join(format!("freehand-imagefiles-pending-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let data = valid_png();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
        let pending = json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "look at this"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": encoded}},
            ],
        });
        let workdir = std::env::temp_dir();
        let captured = capture_pending(&pending, "anthropic", &workdir, &home, MAX_BYTES);
        let block = &captured[0]["content"][1];
        assert_eq!(block["type"], "image");
        let url = block["source"]["url"].as_str().expect("the source is a reference now");
        assert!(url.starts_with(PREFIX), "{url}");
        let digest = url.strip_prefix(PREFIX).unwrap();
        assert_eq!(digest, sha256_hex(&data));
        assert_eq!(fs::read(home.join(DIRECTORY).join(digest)).unwrap(), data);
        // The text part beside it is untouched.
        assert_eq!(captured[0]["content"][0]["text"], "look at this");

        // A truncated PNG is not a complete image: the part becomes the harness marker, not a snapshot.
        let mut cut = data.clone();
        cut.truncate(data.len() - 6);
        let broken = json!({
            "role": "user",
            "content": [{"type": "image", "source": {
                "type": "base64", "media_type": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(&cut),
            }}],
        });
        let refused = capture_pending(&broken, "openai-responses", &workdir, &home, MAX_BYTES);
        assert!(refused[0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("image not sent: invalid or oversized image attachment."));

        // The transcript path (`capture_items`) is not inline: an inline base64 block there is left alone.
        let kept = capture_items(std::slice::from_ref(&pending), "anthropic", &workdir, &home, MAX_BYTES);
        assert_eq!(kept[0]["content"][1]["source"]["type"], "base64");
        let _ = fs::remove_dir_all(&home);
    }

    /// 0.2.0: a Windows drive path (`C:\…`) in a transcript is a local file, not a URL scheme — before this it was
    /// read as `c:` scheme and left unfrozen.
    #[cfg(windows)]
    #[test]
    fn a_windows_drive_path_in_a_transcript_is_frozen() {
        let home = std::env::temp_dir().join(format!("freehand-imagefiles-drive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let shot = home.join("shot.png");
        fs::write(&shot, valid_png()).unwrap();
        let items = vec![json!({
            "role": "user",
            "content": [{"type": "input_image", "image_url": shot.to_string_lossy()}],
        })];
        let captured = capture_items(&items, "openai-responses", &home, &home, MAX_BYTES);
        let url = captured[0]["content"][0]["image_url"].as_str().unwrap();
        assert!(url.starts_with(PREFIX), "{url}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn store_and_outgoing_round_trip_with_hash_validation() {
        let home = std::env::temp_dir().join(format!("freehand-imagefiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let data = valid_png();
        let reference = store(&home, &data).unwrap();
        let items = vec![json!({"role": "user", "content": [{"type": "input_image", "image_url": reference}]})];
        let out = outgoing_items(&items, "openai-responses", &home);
        let url = out[0]["content"][0]["image_url"].as_str().unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        let missing = vec![
            json!({"role": "user", "content": [{"type": "input_image", "image_url": format!("{PREFIX}{}", "0".repeat(64))}]}),
        ];
        let replaced = outgoing_items(&missing, "openai-responses", &home);
        assert!(replaced[0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("image not sent"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn capture_if_needed_skips_the_clone_without_local_refs_and_matches_capture_with_them() {
        let home = std::env::temp_dir().join(format!("freehand-imagefiles-fast-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let plain = vec![
            json!({"role": "user", "content": [{"type": "input_text", "text": "hi"}]}),
            json!({"role": "assistant", "content": [{"type": "output_text", "text": "ok"}]}),
            json!({"role": "user", "content": [{"type": "input_image", "image_url": "https://example.com/a.png"}]}),
            json!({"role": "user", "content": [{"type": "input_image", "image_url": format!("{PREFIX}{}", "0".repeat(64))}]}),
        ];
        let workdir = std::env::temp_dir();
        assert!(
            capture_items_if_needed(&plain, "openai-responses", &workdir, &home, MAX_BYTES).is_none(),
            "no local reference means no clone"
        );
        assert_eq!(
            capture_items(&plain, "openai-responses", &workdir, &home, MAX_BYTES),
            plain
        );

        let shot = home.join("shot.png");
        fs::write(&shot, valid_png()).unwrap();
        let with_ref = vec![json!({
            "role": "user",
            "content": [{"type": "input_image", "image_url": shot.to_string_lossy()}],
        })];
        let captured = capture_items_if_needed(&with_ref, "openai-responses", &workdir, &home, MAX_BYTES)
            .expect("a local reference takes the slow path");
        assert_eq!(
            captured,
            capture_items(&with_ref, "openai-responses", &workdir, &home, MAX_BYTES)
        );
        assert!(captured[0]["content"][0]["image_url"]
            .as_str()
            .unwrap()
            .starts_with(PREFIX));
        let _ = fs::remove_dir_all(&home);
    }
}
