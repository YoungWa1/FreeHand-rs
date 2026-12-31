//! Versioned installs made by `install.sh` (`managed.py`, 0.2.1). Only the launcher moves; running sessions keep
//! their own build, and `update --rollback` points the launcher back at `previous`.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_core::PRODUCT_VERSION;

pub(crate) use super::DIST;
const SOURCE: &str = super::SOURCE;
const VERSIONS: &str = ".freehand-versions";
const AUTO_UPDATE: &str = "auto_update";
const UPDATE_CHECK: &str = "update_check";

/// `managed.layout()`: a private uv tool prefix under `.freehand-versions/build.*`, never a global uv tool, pipx,
/// pip, checkout or bundled CLI. `None` on Windows, where `install.sh` does not manage builds.
pub(crate) fn layout() -> Option<PathBuf> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    layout_at(&exe)
}

/// [`layout`] for an explicit executable, without the platform gate, so the path rules are testable anywhere.
pub(crate) fn layout_at(exe: &Path) -> Option<PathBuf> {
    let prefix = fs::canonicalize(exe.parent()?.parent()?).ok()?;
    if prefix.file_name().and_then(|name| name.to_str()) != Some(DIST) {
        return None;
    }
    let tools = prefix.parent()?;
    if tools.file_name().and_then(|name| name.to_str()) != Some("tools") {
        return None;
    }
    let build = fs::canonicalize(tools.parent()?).ok()?;
    let versions = build.parent()?;
    if versions.file_name().and_then(|name| name.to_str()) != Some(VERSIONS) {
        return None;
    }
    if !build
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("build."))
    {
        return None;
    }
    if !is_symlink(&build.join("uv")) {
        return None;
    }
    Some(build)
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

/// `managed._active`: the launcher `~/freehand` is a symlink to this build's `bin/freehand`.
fn active(build: &Path) -> bool {
    let Some(versions) = build.parent() else {
        return false;
    };
    let Some(launcher) = versions.parent().map(|home| home.join("freehand")) else {
        return false;
    };
    if !is_symlink(&launcher) {
        return false;
    }
    let candidate = build.join("tools").join(DIST).join("bin").join("freehand");
    match (fs::canonicalize(&launcher), fs::canonicalize(candidate)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// `managed.enabled`: this is the active managed build and updates are allowed.
pub(crate) fn enabled() -> bool {
    layout().is_some_and(|build| active(&build)) && allowed()
}

/// `managed.allowed`: not turned off by `FREEHAND_NO_UPDATE_CHECK`, `update_check` is not false, and the person
/// opted in with `"auto_update": true` (an absent `auto_update` means automatic installation is off; only the
/// daily check and its notice stay on). A settings file that cannot be read is not permission (`SettingsError`).
pub(crate) fn allowed() -> bool {
    if std::env::var_os(crate::updates::NO_UPDATE_CHECK_ENV).is_some_and(|value| !value.is_empty()) {
        return false;
    }
    match freehand_session::settings::read_settings() {
        Ok(settings) => allowed_with(&settings),
        Err(_) => false,
    }
}

/// [`allowed`] over already-read settings, for tests.
pub(crate) fn allowed_with(settings: &serde_json::Map<String, serde_json::Value>) -> bool {
    let flag = |key: &str, default: bool| {
        settings
            .get(key)
            .map(|value| value == &serde_json::Value::Bool(true))
            .unwrap_or(default)
    };
    // Automatic installation is opt-in: both switches must say `true`; only the check itself defaults on.
    flag(AUTO_UPDATE, false) && flag(UPDATE_CHECK, true)
}

/// `managed.start(version)`: a short session may exit before the update finishes, so the updater runs detached and
/// does not inherit the terminal or project configuration.
pub(crate) fn start(version: &str) {
    let Some(build) = layout() else {
        return;
    };
    let Some(exe) = std::env::current_exe().ok() else {
        return;
    };
    let cwd = build.join("tools").join(DIST);
    if cwd.file_name().and_then(|name| name.to_str()) != Some(DIST) {
        return;
    }
    let home = freehand_session::paths::home();
    let absolute = std::path::absolute(&home).unwrap_or(home);
    let mut command = Command::new(&exe);
    freehand_core::win::hide_console(&mut command);
    command
        .env("FREEHAND_MANAGED_UPDATE", version)
        .env("FREEHAND_HOME", absolute)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let _ = command.spawn();
}

/// `managed.upgrade(version, rollback)`: manual updates follow main as before; automatic ones install the release's
/// Git tag. `rollback` restores `previous` if it is a previous build of this same managed installation.
pub(crate) fn upgrade(version: Option<&str>, rollback: bool) -> bool {
    let Some(build) = layout() else {
        return false;
    };
    if let Some(version) = version {
        let found = crate::updates::version(version);
        let current = crate::updates::version(PRODUCT_VERSION);
        match (found, current) {
            (Some(found), Some(current)) if found > current && enabled() => {}
            _ => return false,
        }
    }
    let Some(versions) = build.parent() else {
        return false;
    };
    let lock_path = versions.join("update.lock");
    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(lock) = OpenOptions::new().create(true).append(true).open(&lock_path) else {
        return false;
    };
    if lock.try_lock().is_err() {
        return false;
    }
    if !active(&build) {
        return false;
    }
    if rollback {
        rollback_in(&build)
    } else {
        stage(&build, version)
    }
}

fn rollback_in(build: &Path) -> bool {
    let Some(versions) = build.parent() else {
        return false;
    };
    let Some(home) = versions.parent() else {
        return false;
    };
    let previous_link = versions.join("previous");
    let Ok(previous) = fs::canonicalize(&previous_link) else {
        return false;
    };
    if rollback_source(build, &previous).is_none() {
        return false;
    }
    link(&previous, &home.join("freehand")).is_ok()
}

/// `managed.upgrade(rollback=True)`: the previous launcher must be an executable build of this installation,
/// not this build and not some other directory's build.
pub(super) fn rollback_source(build: &Path, previous: &Path) -> Option<PathBuf> {
    let old = previous.ancestors().nth(4)?.to_path_buf();
    let expected = old.join("tools").join(DIST).join("bin").join("freehand");
    let same_build = fs::canonicalize(&old).ok() == fs::canonicalize(build).ok();
    if same_build || old.parent() != build.parent() || previous != expected || !executable(previous) {
        return None;
    }
    Some(old)
}

/// `_active`/`os.access(previous, os.X_OK)`: the target is a file the person may run.
fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && fs::metadata(path)
                .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// `managed._link`: replace *name* with a symlink to *target* through a sibling temporary link (atomic rename).
pub(crate) fn link(target: &Path, name: &Path) -> std::io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = name.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let temp_dir = parent.join(format!(
        ".link-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        nanos
    ));
    fs::create_dir(&temp_dir)?;
    let temp_link = temp_dir.join("link");
    let linked = symlink(target, &temp_link);
    if let Err(error) = linked {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(error);
    }
    let result = fs::rename(&temp_link, name);
    let _ = fs::remove_dir_all(&temp_dir);
    result
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

/// `managed._stage`: build the requested version in a staging directory, verify it, then switch the launcher and
/// remember the previous build for `--rollback`. A failed stage is removed; a published one never is.
fn stage(build: &Path, version: Option<&str>) -> bool {
    let Some(versions) = build.parent() else {
        return false;
    };
    let Some(home) = versions.parent() else {
        return false;
    };
    let launcher = home.join("freehand");
    let Ok(uv) = fs::canonicalize(build.join("uv")) else {
        return false;
    };
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let stage = versions.join(format!(
        "build.{}{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        nanos
    ));
    if fs::create_dir(&stage).is_err() {
        return false;
    }
    let mut published = false;
    let outcome = (|| -> bool {
        if symlink(&uv, &stage.join("uv")).is_err() {
            return false;
        }
        let source = match version {
            Some(version) => format!("{SOURCE}@v{version}"),
            None => SOURCE.to_string(),
        };
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = Command::new(&uv);
        freehand_core::win::hide_console(&mut command);
        command
            .args([
                "tool",
                "install",
                "--no-config",
                "--upgrade",
                "--python",
                "3.12",
                &source,
            ])
            .current_dir(&stage)
            .env_clear()
            .env("HOME", std::env::var_os("HOME").unwrap_or_default())
            .env(
                "PATH",
                if path.is_empty() {
                    "/usr/local/bin:/usr/bin:/bin".to_string()
                } else {
                    path
                },
            )
            .env("UV_TOOL_DIR", stage.join("tools"))
            .env("UV_TOOL_BIN_DIR", stage.join("bin"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        if !super::timeout::succeeded(&mut command, std::time::Duration::from_secs(600)) {
            return false;
        }
        let candidate = stage.join("tools").join(DIST).join("bin").join("freehand");
        let mut probe = Command::new(&candidate);
        freehand_core::win::hide_console(&mut probe);
        probe
            .arg("--version")
            .current_dir(&stage)
            .env("UV_TOOL_DIR", stage.join("tools"))
            .env("UV_TOOL_BIN_DIR", stage.join("bin"))
            .stdin(Stdio::null());
        let output = match super::timeout::output(&mut probe, std::time::Duration::from_secs(30)) {
            Ok(output) if output.status.success() => output,
            _ => return false,
        };
        let actual = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if let Some(version) = version {
            if actual != format!("freehand {version}") || !enabled() {
                return false;
            }
        }
        if !active(build) {
            return false;
        }
        let Ok(current_launcher) = fs::canonicalize(&launcher) else {
            return false;
        };
        if link(&current_launcher, &versions.join("previous")).is_err() {
            return false;
        }
        if link(&candidate, &launcher).is_err() {
            return false;
        }
        published = true;
        true
    })();
    if !published {
        let still_used = fs::canonicalize(&launcher)
            .ok()
            .is_some_and(|resolved| resolved.ancestors().any(|path| path == stage));
        if !still_used {
            let _ = fs::remove_dir_all(&stage);
        }
    }
    outcome
}

/// Internal entry the detached updater child runs: `FREEHAND_MANAGED_UPDATE=<version> freehand` (standing in for
/// `python -I -m freehand.managed <version>`). `None` when the environment does not ask for it.
pub(crate) fn internal_entry() -> Option<u8> {
    let version = std::env::var("FREEHAND_MANAGED_UPDATE").ok()?;
    Some(if upgrade(Some(&version), false) { 0 } else { 1 })
}
