//! Small helpers: hex ids, private region, path resolution, formatting.

use super::*;

/// `uuid.uuid4().hex` (0.2.1 `snapshots._commit`): `bytes` random bytes as lowercase hex.
pub(super) fn random_hex(bytes: usize) -> String {
    use rand::RngCore as _;
    let mut data = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut data);
    let mut out = String::with_capacity(bytes * 2);
    for byte in data {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `_private` / `_scope` (`snapshots._Store.__init__`, 0.2.1): Freehand's own home relative to the work tree when the
/// project contains FREEHAND_HOME, and the git pathspec that excludes it from every scan.
pub(super) fn private_region(root: &Path, home: &Path) -> (Option<PathBuf>, Vec<String>) {
    let private = resolve(home);
    let relative = private.strip_prefix(root).ok().map(Path::to_path_buf);
    let scope = relative
        .as_ref()
        .map(|relative| vec!["--".to_string(), format!(":(exclude,literal){}", path_posix(relative))])
        .unwrap_or_default();
    (relative, scope)
}

pub(super) fn path_posix(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}
/// `_pairs` (`snapshots.Snapshots._pairs`): a NUL-separated `status path` stream as pairs.
pub(super) fn pairs(out: &str) -> Vec<Change> {
    out.split('\0')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Change {
            status: pair[0].to_string(),
            path: pair[1].to_string(),
        })
        .collect()
}

/// `snapshots.SnapshotConflict`: `Path.resolve()`, but a missing folder keeps the path as given instead of failing.
///
/// Rust's `canonicalize` returns a `\\?\` verbatim path on Windows, which git does not accept in
/// `objects/info/alternates`; Python's `resolve()` does not, so the prefix is stripped to stay byte-compatible.
pub(super) fn resolve(path: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(resolved) => strip_verbatim(resolved),
        Err(_) => path.to_path_buf(),
    }
}

pub(super) fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest.to_string())
    } else {
        path
    }
}

/// `Path.home()`, which is what upstream compares a workdir against (`snapshots.store_for`), not `auth.home()`.
pub(super) fn user_home() -> PathBuf {
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(value) = nonempty("HOME") {
        return PathBuf::from(value);
    }
    if let Some(value) = nonempty("USERPROFILE") {
        return PathBuf::from(value);
    }
    if let (Some(drive), Some(profile)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
        return PathBuf::from(drive).join(profile);
    }
    PathBuf::from(".")
}

pub(super) fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir).map(|mut dir| dir.next().is_some()).unwrap_or(true)
}

/// Whether *path* itself is a symlink or a Windows reparse point (never followed).
pub(super) fn is_link_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| freehand_core::safepath::is_link(&meta))
        .unwrap_or(false)
}

/// `(st_dev, st_ino)` of *path*, as `_in_the_way` compares them: the same file, whatever its name's case.
///
/// On Windows there is no device/inode pair through `std` (`MetadataExt::file_index` is still unstable), so the
/// resolved path stands in for it: `canonicalize` reports the name as the file system stores it, which is what makes
/// a case-only rename the same file and two different files different ones. Hard links are the one case this
/// treats as two files, where `os.lstat` there would treat them as one.
pub(super) fn file_id(path: &Path) -> Option<String> {
    if fs::symlink_metadata(path).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path).ok()?;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let resolved = fs::canonicalize(path).ok()?;
        let text = resolved.to_string_lossy().into_owned();
        Some(freehand_core::paths::strip_verbatim(&text))
    }
}

pub(super) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// `[0-9a-f]{7,64}`: the ids `changes` accepts; anything else is the page's 400.
pub(super) fn valid_commit(id: &str) -> Result<(), ExtrasError> {
    let valid = (7..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(ExtrasError::Refused("Invalid commit ID.".to_string()))
    }
}

pub(super) fn take_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `json.dumps(entries, indent=1) + "\n"` (`snapshots.Snapshots.entries`), so both runtimes read the same file unchanged.
pub(super) fn render_entries(entries: &[Checkpoint]) -> String {
    if entries.is_empty() {
        return "[]\n".to_string();
    }
    let mut out = String::from("[\n");
    for (index, entry) in entries.iter().enumerate() {
        out.push_str(" {\n");
        let mut fields: Vec<(&str, Value)> = vec![
            ("commit", Value::String(entry.commit.clone())),
            ("label", Value::String(entry.label.clone())),
            ("time", number(entry.time)),
            ("owner", Value::String(entry.owner.clone())),
        ];
        if let Some(bytes) = entry.bytes {
            fields.push(("bytes", Value::from(bytes)));
        }
        if let Some(end) = &entry.end {
            fields.push(("end", Value::String(end.clone())));
        }
        if let Some(end_time) = entry.end_time {
            fields.push(("end_time", number(end_time)));
        }
        for (position, (key, value)) in fields.iter().enumerate() {
            let comma = if position + 1 < fields.len() { "," } else { "" };
            out.push_str(&format!("  \"{key}\": {}{comma}\n", value));
        }
        out.push_str(if index + 1 < entries.len() { " },\n" } else { " }\n" });
    }
    out.push_str("]\n");
    out
}

pub(super) fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}
