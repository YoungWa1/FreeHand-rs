use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Files

pub fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn read_json(path: &Path) -> Option<Value> {
    let text = freehand_core::fsutil::read_text(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text =
        serde_json::to_string_pretty(value).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text + "\n")?;
    fs::rename(tmp, path)
}

pub fn mtime(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn string_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

pub fn number_of(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.parse().ok(),
        _ => None,
    }
}

/// `Path.resolve()` without Python's habit of leaving the `\\?\` prefix out on Windows: `canonicalize` adds it, and
/// it would leak into `cwd`, the trust key and every comparison. Strip it, keeping UNC paths spelled `\\server\…`.
pub fn resolve_path(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest.to_string())
    } else {
        resolved
    }
}

/// `Path(str(raw)).expanduser()`, for the one form the page can send.
pub fn expand_user(raw: &str, home: &Path) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home.join(rest)
    } else if raw == "~" {
        home.to_path_buf()
    } else {
        PathBuf::from(raw)
    }
}

/// `session.local_path` (0.2.2): expand only the current user's home and refuse another account (`~name`).
pub fn local_path(raw: &str) -> Result<PathBuf, String> {
    freehand_session::settings::local_path(raw)
}

/// `Path.home()`: Python reads `USERPROFILE` on Windows and `HOME` elsewhere.
pub fn home_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

/// `session.git_root`: the repository a folder is in, or `None`. Run with
/// `core.fsmonitor=false` so opening an untrusted folder cannot make git run a command from its own config.
///
/// **Difference from the source**: there is no five-second timeout here. Upstream's `timeout=5` only matters for a
/// hanging `git`; a timeout needs a thread and a kill this slice does not pay for. Recorded in the report.
pub fn git_root(cwd: &Path) -> Option<PathBuf> {
    let mut root_git = Command::new("git");
    freehand_core::win::hide_console(&mut root_git);
    let output = root_git
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

/// `session.project_key`: what a trust decision is recorded for.
pub fn project_key(cwd: &Path) -> String {
    let resolved = resolve_path(cwd);
    git_root(&resolved)
        .map(|root| root.to_string_lossy().into_owned())
        .unwrap_or_else(|| resolved.to_string_lossy().into_owned())
}
