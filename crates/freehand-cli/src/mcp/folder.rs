//! The folder a persistent MCP server belongs to and the state-file signature built from it (`mcp._server_folder` /
//! `mcp._socket_path`, 0.2.2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use freehand_core::py::py_str;

/// `Path.resolve()`: an absolute, normalised path even when it does not exist yet.
pub(super) fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return PathBuf::from(freehand_session::skills::path_text(&canonical));
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(super) fn path_text(path: &Path) -> String {
    freehand_session::skills::path_text(path)
}

/// `mcp._server_folder` (0.2.2): where a persistent server runs: its own `cwd` resolved against the caller's
/// folder, else the repository this call is in, else the folder itself. A server started as `... .` or with
/// relative paths works on that folder, so two projects must not share it.
pub(super) fn server_folder(spec: &Value) -> PathBuf {
    let here = std::env::current_dir().unwrap_or_default();
    server_folder_in(spec, &here)
}

pub(super) fn server_folder_in(spec: &Value, here: &Path) -> PathBuf {
    if let Some(cwd) = spec.get("cwd").and_then(Value::as_str).filter(|cwd| !cwd.is_empty()) {
        return resolve_path(Path::new(cwd));
    }
    freehand_session::skills::git_root(here).unwrap_or_else(|| resolve_path(here))
}

/// `mcp._socket_path`-equivalent state for the loopback daemon: one JSON file per server/spec. The signature hashes
/// the command, args, env (expanded, sorted) and resolved folder, as upstream's `_socket_path` does (0.2.2).
pub(super) fn persistent_state(home: &Path, name: &str, spec: &Value) -> PathBuf {
    use sha2::{Digest, Sha256};
    let args = spec.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
    let env: BTreeMap<String, String> = spec
        .get("env")
        .and_then(Value::as_object)
        .map(|pairs| {
            pairs
                .iter()
                .map(|(key, value)| (key.clone(), freehand_workbench::mcp::expand(&py_str(value))))
                .collect()
        })
        .unwrap_or_default();
    let signature = serde_json::json!({
        "command": spec.get("command").cloned().unwrap_or(Value::Null),
        "args": args,
        "cwd": path_text(&server_folder(spec)),
        "env": env,
    });
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    hasher.update(signature.to_string().as_bytes());
    let digest = hasher.finalize();
    let key: String = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    home.join("mcp").join(format!("{key}.json"))
}
