//! Coordinate in-place pip, uv tool and pipx updates with the other sessions using this installation
//! (`pip_updates.py`, 0.2.1).
//!
//! Every interactive session holds a shared lock on `<root>/.freehand-update.lock` for its lifetime
//! (`using_installation`); the detached updater waits for the exclusive lock before replacing files, so it updates
//! after the last session exits. Only a plain, unpinned installation this user may write is ever touched.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_core::PRODUCT_VERSION;

pub(crate) const DIST: &str = super::DIST;

/// `pip_updates.location()`: the root of a pip installation, or `None` for uv tool, pipx, frozen or writable tests.
pub(crate) fn location() -> Option<PathBuf> {
    let (root, name) = installation()?;
    (name == "pip").then_some(root)
}

/// `pip_updates.installation()`: `(root, manager)` for an installation this may upgrade in place.
pub(crate) fn installation() -> Option<(PathBuf, String)> {
    let exe = std::env::current_exe().ok()?;
    installation_for_exe(&exe)
}

/// `pip_updates.installation()` for an explicit executable: derives `prefix` (`sys.prefix`) from the executable and
/// looks for the package `root` (`site-packages`) in the interpreter/tool prefix and then the user site-packages.
pub(crate) fn installation_for_exe(exe: &Path) -> Option<(PathBuf, String)> {
    installation_for_exe_in(exe, &user_site_roots())
}

/// [`installation_for_exe`] with the user site-packages injected, so tests do not read the real profile's Python.
pub(super) fn installation_for_exe_in(exe: &Path, user_roots: &[PathBuf]) -> Option<(PathBuf, String)> {
    let prefix = prefix_for_exe(exe)?;
    for root in site_packages_roots(&prefix) {
        if has_package(&root) {
            if let Some(found) = installation_at(&prefix, &root) {
                return Some(found);
            }
        }
    }
    // The package layout of `update.rs`'s receipt tests and an older flat layout: the prefix itself carries the
    // markers.
    if let Some(found) = installation_at(&prefix, &prefix) {
        return Some(found);
    }
    for root in user_roots {
        if has_package(root) {
            if let Some(found) = installation_at(&prefix, root) {
                return Some(found);
            }
        }
    }
    None
}

/// `sys.prefix` from the running executable: `<prefix>/bin/freehand` on POSIX, `<prefix>/Scripts/freehand.exe` on
/// Windows; an executable not under `bin`/`Scripts` is treated as living in its own prefix.
fn prefix_for_exe(exe: &Path) -> Option<PathBuf> {
    let parent = exe.parent()?;
    let prefix = match parent.file_name().and_then(|name| name.to_str()) {
        Some("bin" | "Scripts") => parent
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| parent.to_path_buf()),
        _ => parent.to_path_buf(),
    };
    Some(prefix)
}

/// `site.getsitepackages()` inside one prefix: `Lib/site-packages` (Windows/venv), `site-packages` directly (user
/// site-packages on Windows), `lib/python*/site-packages` and `lib64/python*/site-packages` (POSIX), highest Python
/// version first.
pub(super) fn site_packages_roots(prefix: &Path) -> Vec<PathBuf> {
    let mut roots = vec![prefix.join("site-packages"), prefix.join("Lib").join("site-packages")];
    append_python_roots(&mut roots, prefix);
    dedup(&mut roots);
    roots
}

/// `site.getusersitepackages()`: `~/.local/lib/python*/site-packages` (or `PYTHONUSERBASE`), and on Windows
/// `%APPDATA%\Python\Python*\site-packages` / `%PYTHONUSERBASE%\Python*\site-packages`.
pub(super) fn user_site_roots_in(home: &Path, appdata: Option<&Path>, userbase: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let base = userbase.map(Path::to_path_buf).unwrap_or_else(|| home.join(".local"));
    roots.push(base.join("site-packages"));
    roots.push(base.join("Lib").join("site-packages"));
    append_python_roots(&mut roots, &base);
    if let Some(appdata) = appdata {
        append_versioned_roots(&mut roots, &appdata.join("Python"), "Python");
    }
    if let Some(userbase) = userbase {
        append_versioned_roots(&mut roots, userbase, "Python");
    }
    dedup(&mut roots);
    roots
}

fn user_site_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let userbase = std::env::var_os("PYTHONUSERBASE").map(PathBuf::from);
    user_site_roots_in(&home, appdata.as_deref(), userbase.as_deref())
}

/// `lib/python*/site-packages` and `lib64/python*/site-packages` under *base*, newest version first.
fn append_python_roots(roots: &mut Vec<PathBuf>, base: &Path) {
    for lib in ["lib", "lib64"] {
        let Ok(entries) = std::fs::read_dir(base.join(lib)) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("python"))
            })
            .collect();
        versions.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
        for version in versions {
            roots.push(version.join("site-packages"));
        }
    }
}

/// Directories named `Python*` under *folder* (Windows `%APPDATA%\Python\Python313`), newest first.
fn append_versioned_roots(roots: &mut Vec<PathBuf>, folder: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(prefix))
        })
        .collect();
    dirs.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    for dir in dirs {
        roots.push(dir.join("site-packages"));
        roots.push(dir.join("Lib").join("site-packages"));
    }
}

fn dedup(paths: &mut Vec<PathBuf>) {
    let mut seen: Vec<PathBuf> = Vec::new();
    paths.retain(|path| {
        if seen.contains(path) {
            false
        } else {
            seen.push(path.clone());
            true
        }
    });
}

/// Whether *root* holds the `freehand` package or its distribution metadata (`dist.locate_file('')` in upstream).
fn has_package(root: &Path) -> bool {
    if root.join("freehand").is_dir() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        (name.starts_with("freehand_ai-") || name.starts_with("freehand-ai-")) && name.ends_with(".dist-info")
    })
}

/// [`installation`] for an explicit tool `prefix` and package `root`, so the rules can be tested without an install.
pub(crate) fn installation_at(prefix: &Path, root: &Path) -> Option<(PathBuf, String)> {
    if !writable(root) {
        return None;
    }
    let named = prefix.file_name().and_then(|name| name.to_str()) == Some(DIST);
    if named && (prefix.join("uv-receipt.toml").exists() || prefix.join("pipx_metadata.json").exists()) {
        let name = super::tool_updates::manager_in(prefix, PRODUCT_VERSION)?;
        return Some((root.to_path_buf(), name));
    }
    if pip_install_at(root) {
        return Some((root.to_path_buf(), "pip".to_string()));
    }
    None
}

/// A pip install leaves `INSTALLER` = pip and `REQUESTED`; a direct-URL install (`direct_url.json`) may be a
/// checkout or pin and is never replaced.
fn pip_install_at(root: &Path) -> bool {
    let installer = std::fs::read_to_string(root.join("INSTALLER")).unwrap_or_default();
    installer.trim() == "pip" && root.join("REQUESTED").exists() && !root.join("direct_url.json").exists()
}

fn writable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o200 != 0
    }
    #[cfg(not(unix))]
    {
        !metadata.permissions().readonly()
    }
}

/// Held for the life of a CLI process (`freehand.__main__`): the shared half of `.freehand-update.lock`.
#[derive(Default)]
pub struct InstallationGuard {
    _file: Option<File>,
}

/// `pip_updates.using_installation()`: hold a shared lock while this process runs, if it is such an installation.
/// A lock that cannot be opened or taken is ignored, as upstream's `except OSError: pass`.
pub fn using_installation() -> InstallationGuard {
    let Some((root, _)) = installation() else {
        return InstallationGuard::default();
    };
    let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".freehand-update.lock"))
    else {
        return InstallationGuard::default();
    };
    if file.lock_shared().is_err() {
        return InstallationGuard::default();
    }
    InstallationGuard { _file: Some(file) }
}

/// `pip_updates.start(version)`: a detached background updater that waits for this session to exit.
pub(crate) fn start(version: &str) {
    let Some((root, _)) = installation() else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let home = freehand_session::paths::home();
    let absolute = std::path::absolute(&home).unwrap_or(home);
    let mut command = Command::new(&exe);
    freehand_core::win::hide_console(&mut command);
    command
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONSTARTUP")
        .env_remove("PYTHONHOME")
        .env_remove("PIP_CONFIG_FILE")
        .env("FREEHAND_HOME", absolute)
        .env("PIP_CONFIG_FILE", dev_null())
        .env("FREEHAND_PIP_UPDATE", version)
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Drop every PYTHON* and PIP_* variable, as upstream's environment filter does.
    for (key, _) in std::env::vars() {
        if key.starts_with("PYTHON") || key.starts_with("PIP_") {
            command.env_remove(key);
        }
    }
    command
        .env("FREEHAND_PIP_UPDATE", version)
        .env("PIP_CONFIG_FILE", dev_null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let _ = command.spawn();
}

fn dev_null() -> &'static str {
    if cfg!(windows) {
        "nul"
    } else {
        "/dev/null"
    }
}

/// `pip_updates.install(version)`: upgrade this installation to *version* if it is newer, allowed, and still the
/// same installation once it becomes idle. Returns whether it ran and succeeded.
pub(crate) fn install(version: &str) -> bool {
    let found = crate::updates::version(version);
    let current = crate::updates::version(PRODUCT_VERSION);
    let Some((root, name)) = installation() else {
        return false;
    };
    let (Some(found), Some(current)) = (found, current) else {
        return false;
    };
    if found <= current || !super::managed::allowed() {
        return false;
    }
    let Some(folder) = temp_dir() else {
        return false;
    };
    let outcome = if name == "pip" {
        stage_pip(&root, version, &folder)
    } else {
        match wait_idle(&root, &name) {
            Some(_lock) => super::tool_updates::upgrade(&name, version, &folder),
            None => false,
        }
    };
    let _ = std::fs::remove_dir_all(&folder);
    outcome
}

fn temp_dir() -> Option<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir();
    for _ in 0..32 {
        let path = base.join(format!(
            "freehand-update-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            nanos
        ));
        if std::fs::create_dir(&path).is_ok() {
            return Some(path);
        }
    }
    None
}

/// `pip_updates._idle`: wait until no session holds the shared lock (a day at most), then confirm it is still the
/// same installation and updates are still allowed. The returned file holds the exclusive lock during the upgrade.
fn wait_idle(root: &Path, name: &str) -> Option<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".freehand-update.lock"))
        .ok()?;
    let expires = Instant::now() + Duration::from_secs_f64(crate::updates::DAY_S);
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= expires || !super::managed::allowed() {
                    return None;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(_) => return None,
        }
    }
    let still = installation() == Some((root.to_path_buf(), name.to_string()));
    (Instant::now() < expires && still && super::managed::allowed()).then_some(file)
}

/// The pip command prefix: this build has no interpreter of its own, so `python` on PATH stands in for
/// `sys.executable` (`update.rs`'s pip arm does the same).
fn pip_base() -> Vec<String> {
    let python = std::env::var("FREEHAND_PYTHON").unwrap_or_else(|_| "python".to_string());
    [
        python,
        "-E".into(),
        "-m".into(),
        "pip".into(),
        "--isolated".into(),
        "--disable-pip-version-check".into(),
        "--no-input".into(),
    ]
    .into_iter()
    .collect()
}

fn pip_run(args: &[String], folder: &Path, timeout: Option<Duration>) -> bool {
    let base = pip_base();
    let mut command = Command::new(&base[0]);
    freehand_core::win::hide_console(&mut command);
    command
        .args(&base[1..])
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return false,
    };
    let deadline = timeout.map(|limit| Instant::now() + limit);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return false,
        }
    }
}

/// `pip_updates._stage`: download the release wheel, dry-run a one-package install into `plan.json`, confirm the
/// plan is exactly this distribution at this version, then install from the downloaded wheel only.
fn stage_pip(root: &Path, version: &str, folder: &Path) -> bool {
    let spec = format!("{DIST}=={version}");
    if !pip_run(
        &[
            "download".into(),
            "--index-url".into(),
            "https://pypi.org/simple".into(),
            "--no-deps".into(),
            "--only-binary=:all:".into(),
            spec.clone(),
        ],
        folder,
        Some(Duration::from_secs(600)),
    ) {
        return false;
    }
    let mut install: Vec<String> = vec![
        "install".into(),
        "--no-index".into(),
        "--find-links".into(),
        folder.to_string_lossy().into_owned(),
        "--only-binary=:all:".into(),
    ];
    let user = is_user_site(root);
    if user {
        install.push("--user".into());
    }
    let Some(_lock) = wait_idle(root, "pip") else {
        return false;
    };
    let report = folder.join("plan.json");
    let mut dry = install.clone();
    dry.extend([
        "--dry-run".into(),
        "--report".into(),
        report.to_string_lossy().into_owned(),
        spec.clone(),
    ]);
    if !pip_run(&dry, folder, Some(Duration::from_secs(600))) {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(&report) else {
        return false;
    };
    let Ok(plan) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let valid = plan
        .get("install")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|items| {
            items.len() == 1
                && items[0]
                    .get("metadata")
                    .and_then(|m| m.get("name"))
                    .and_then(serde_json::Value::as_str)
                    == Some(DIST)
                && items[0]
                    .get("metadata")
                    .and_then(|m| m.get("version"))
                    .and_then(serde_json::Value::as_str)
                    == Some(version)
        });
    if !valid || !super::managed::allowed() {
        return false;
    }
    install.extend(["--no-deps".into(), spec]);
    pip_run(&install, folder, None)
}

/// `root == Path(site.getusersitepackages()).resolve()`: only a user-site install gets `--user`.
fn is_user_site(root: &Path) -> bool {
    let resolved = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    user_site_roots().iter().any(|candidate| {
        std::fs::canonicalize(candidate)
            .map(|other| other == resolved)
            .unwrap_or_else(|_| candidate == root)
    })
}

/// Internal entry the detached child runs: `FREEHAND_PIP_UPDATE=<version> freehand` (standing in for
/// `python -I -c ... freehand.pip_updates <version>`). `None` when the environment does not ask for it.
pub(crate) fn internal_entry() -> Option<u8> {
    let version = std::env::var("FREEHAND_PIP_UPDATE").ok()?;
    Some(if install(&version) { 0 } else { 1 })
}
