//! Keep a user-installed tool in its own manager (`tool_updates.py`, 0.2.1).
//!
//! Never turns a source checkout or a pinned requirement into a PyPI install: only uv's plain, unpinned tool receipt
//! and pipx's unpinned metadata name a manager this may upgrade.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use freehand_core::PRODUCT_VERSION;

pub(crate) use super::DIST;

/// `tool_updates.manager()`: `"uv"` or `"pipx"` when the running tool prefix is a plain install of the distribution.
pub(crate) fn manager() -> Option<String> {
    let prefix = prefix_of_exe()?;
    manager_in(&prefix, PRODUCT_VERSION)
}

/// [`manager`] for an explicit tool prefix and running version, so the rules are testable without a real install.
pub(crate) fn manager_in(prefix: &Path, version: &str) -> Option<String> {
    if prefix.file_name().and_then(|name| name.to_str()) != Some(DIST) {
        return None;
    }
    let uv = prefix.join("uv-receipt.toml");
    let pipx = prefix.join("pipx_metadata.json");
    if uv.is_file() && !pipx.exists() {
        let text = std::fs::read_to_string(&uv).ok()?;
        if uv_receipt_plain(&text) {
            return Some("uv".to_string());
        }
    } else if pipx.is_file() && !uv.exists() {
        let text = std::fs::read_to_string(&pipx).ok()?;
        let data: serde_json::Value = serde_json::from_str(&text).ok()?;
        if pipx_unpinned(&data, version) {
            return Some("pipx".to_string());
        }
    }
    None
}

/// `tomllib.loads(text)['tool'] == requirements [{'name': 'freehand-ai'}]` and no constraints.
fn uv_receipt_plain(text: &str) -> bool {
    let mut section = String::new();
    let mut requirements = false;
    let mut only_plain = true;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line.trim_matches(['[', ']']).trim().to_string();
            continue;
        }
        if section != "tool" {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            match key {
                "requirements" => {
                    let compact: String = value.chars().filter(|ch| !ch.is_whitespace()).collect();
                    let one = compact == "[{name=\"freehand-ai\"}]";
                    if !one || requirements {
                        only_plain = false;
                    }
                    requirements = true;
                }
                "constraints" if value != "[]" => only_plain = false,
                _ => {}
            }
        }
    }
    requirements && only_plain
}

/// `main['package'] == main['package_or_url'] == DIST and main['package_version'] == version` and nothing pins it.
fn pipx_unpinned(data: &serde_json::Value, version: &str) -> bool {
    let Some(main) = data.get("main_package").and_then(serde_json::Value::as_object) else {
        return false;
    };
    let text = |key: &str| main.get(key).and_then(serde_json::Value::as_str);
    if main.get("package").and_then(serde_json::Value::as_str) != Some(DIST)
        || main.get("package_or_url").and_then(serde_json::Value::as_str) != Some(DIST)
        || text("package_version") != Some(version)
    {
        return false;
    }
    for key in ["pinned", "pin", "suffix", "pip_args", "lock_file"] {
        if let Some(value) = main.get(key) {
            let falsy = match value {
                serde_json::Value::Null => true,
                serde_json::Value::Bool(flag) => !*flag,
                serde_json::Value::Number(number) => number.as_f64() == Some(0.0),
                serde_json::Value::String(text) => text.is_empty(),
                serde_json::Value::Array(items) => items.is_empty(),
                serde_json::Value::Object(map) => map.is_empty(),
            };
            if !falsy {
                return false;
            }
        }
    }
    true
}

/// `tool_updates.upgrade(name, version, folder)`: upgrade through the manager binary on an absolute PATH entry,
/// after checking it would upgrade this very prefix.
pub(crate) fn upgrade(name: &str, version: &str, folder: &Path) -> bool {
    let search = absolute_path_entries();
    let Some(search) = search else {
        return false;
    };
    let Some(binary) = which_in(name, &search) else {
        return false;
    };
    if !binary.is_absolute() {
        return false;
    }
    let probe: &[&str] = if name == "uv" {
        &["tool", "dir"]
    } else {
        &["environment", "--value", "PIPX_LOCAL_VENVS"]
    };
    let mut probe_command = Command::new(&binary);
    freehand_core::win::hide_console(&mut probe_command);
    let output = match super::timeout::output(
        probe_command
            .args(probe)
            .current_dir(folder)
            .env("PATH", &search)
            .env("UV_NO_CONFIG", "1")
            .env("UV_NO_PROGRESS", "1")
            .env("PIP_NO_INPUT", "1")
            .stdin(Stdio::null()),
        std::time::Duration::from_secs(15),
    ) {
        Ok(output) if output.status.success() => output,
        _ => return false,
    };
    let directory = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let directory = PathBuf::from(&directory);
    if !directory.is_absolute() {
        return false;
    }
    let Some(prefix) = prefix_of_exe() else {
        return false;
    };
    if resolve_lenient(&directory.join(DIST)) != resolve_lenient(&prefix) {
        return false;
    }
    let mut command = Command::new(&binary);
    freehand_core::win::hide_console(&mut command);
    command
        .env("PATH", &search)
        .env("UV_NO_CONFIG", "1")
        .env("UV_NO_PROGRESS", "1")
        .env("PIP_NO_INPUT", "1");
    if name == "uv" {
        command.args(["tool", "upgrade", &format!("{DIST}=={version}")]);
    } else {
        let constraint = folder.join("release.txt");
        if std::fs::write(&constraint, format!("{DIST}=={version}\n")).is_err() {
            return false;
        }
        let text = constraint.to_string_lossy().into_owned();
        command.env("UV_CONSTRAINT", &text).env("PIP_CONSTRAINT", &text);
        command.args(["upgrade", "--skip-maintenance", DIST]);
    }
    if !super::managed::allowed() || manager() != Some(name.to_string()) {
        return false;
    }
    command
        .current_dir(folder)
        .stdin(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// `os.get_exec_path()`: the directories of `PATH`, keeping the ones that are absolute.
fn absolute_path_entries() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let entries: Vec<String> = std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.to_string_lossy().into_owned())
        .collect();
    if entries.is_empty() {
        None
    } else {
        Some(entries.join(if cfg!(windows) { ";" } else { ":" }))
    }
}

fn which_in(program: &str, search: &str) -> Option<PathBuf> {
    let mut extensions = vec![String::new()];
    if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        extensions.extend(pathext.split(';').filter(|part| !part.is_empty()).map(str::to_string));
    }
    for directory in std::env::split_paths(search) {
        for extension in &extensions {
            let candidate = directory.join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The tool prefix the running executable lives in (`sys.prefix`): `bin/../` or `bin/../../` for a tool prefix.
pub(crate) fn prefix_of_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    if matches!(
        parent.file_name().and_then(|name| name.to_str()),
        Some("bin" | "Scripts")
    ) {
        parent.parent().map(Path::to_path_buf)
    } else {
        Some(parent.to_path_buf())
    }
}

/// A path as `Path.resolve()` leaves it even when the target does not exist yet.
fn resolve_lenient(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}
