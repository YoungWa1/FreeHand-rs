//! `snapshot_gc.py` (0.2.1): collect only objects that no session in a shared snapshot store still needs.
//!
//! The snapshot repositories live under `<home>/snapshots/<workdir name>-<hash>` (`snapshots.store_for`, built by
//! [`crate::paths::snapshot_store_under`]). A session keeps its checkpoints in `<session>/snapshots.json`, each pinned
//! by `refs/freehand/<commit>`; this module reads those lists under the repository lock and reconciles the pins,
//! removes stale temporary data and runs `git gc` when there is room on the disk.
//!
//! This lives in `freehand-session` so `store::gc` can call it; `freehand-session` cannot depend on the snapshot
//! writer crate. The on-disk names and the git command line match `snapshots.py` and `snapshot_gc.py`.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::paths;
use crate::py::truthy;

/// `snapshot_gc.DAY`.
pub const DAY: f64 = 86_400.0;
/// `snapshot_gc.PIN`: the reference prefix each checkpoint is pinned under.
pub const PIN: &str = "refs/freehand/";
/// `snapshots.MAX_CHECKPOINTS` (0.2.1).
pub const MAX_CHECKPOINTS: usize = 100;
/// `snapshots.RETENTION_DAYS` (0.2.1).
pub const RETENTION_DAYS: f64 = 30.0;
/// `snapshots.MIN_FREE_BYTES` (0.2.1).
pub const MIN_FREE_BYTES: u64 = 512 * 1024 * 1024;
/// `snapshots.MAX_TURN_BYTES` (0.2.1).
pub const MAX_TURN_BYTES: u64 = 100 * 1024 * 1024;
/// `snapshots.TIMEOUT_S`: one git call may take this long before it is killed.
const TIMEOUT_S: u64 = 30;

/// Whether `shutil.which("git")` would find git on `PATH`.
pub fn git_available() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let extensions: Vec<String> = if cfg!(windows) {
        let mut out = vec![String::new()];
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        for extension in pathext.split(';').filter(|part| !part.is_empty()) {
            out.push(extension.to_ascii_lowercase());
            out.push(extension.to_ascii_uppercase());
        }
        out
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for extension in &extensions {
            let candidate = dir.join(format!("git{extension}"));
            let Ok(meta) = fs::metadata(&candidate) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return true;
        }
    }
    false
}

/// `snapshot_gc.maintain(repo)`: reconcile one repository, deleting stale temporaries directly.
pub fn maintain(repo: &Path) -> Vec<String> {
    maintain_with(repo, false, None)
}

/// `snapshot_gc.maintain(repo, dry=…, remove=…)`.
///
/// *remove* receives `(path, label)` for each stale temporary file the sweep drops; `gc` passes its own reporter so
/// the freed size and action line join the command's output. `None` deletes through `safepath::remove` unless *dry*.
pub fn maintain_with(repo: &Path, dry: bool, remove: Option<&mut dyn FnMut(&Path, &str)>) -> Vec<String> {
    match maintain_inner(repo, dry, remove) {
        Ok(actions) => actions,
        Err(error) => vec![format!(
            "  skipped snapshot maintenance for {}: {error}",
            repo.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        )],
    }
}

fn maintain_inner(
    repo: &Path,
    dry: bool,
    mut remove: Option<&mut dyn FnMut(&Path, &str)>,
) -> Result<Vec<String>, String> {
    let parent = repo.parent().unwrap_or_else(|| Path::new("."));
    let managed = [
        parent.to_path_buf(),
        repo.to_path_buf(),
        repo.join("workdir"),
        repo.join("HEAD"),
        repo.join("objects"),
        repo.join("refs"),
    ];
    if managed.iter().any(|path| is_link(path)) {
        return Ok(Vec::new());
    }
    let work_text = read_text(&repo.join("workdir"))?;
    let work_text = work_text.trim_end_matches(['\r', '\n']).to_string();
    let work = if work_text.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&work_text)
    };
    let Some(home) = repo.parent().and_then(Path::parent) else {
        return Ok(Vec::new());
    };
    let expected = paths::snapshot_store_under(home, &work);
    if !same_path(&expected, repo) || !work.is_dir() || !repo.join("HEAD").is_file() {
        return Ok(Vec::new());
    }
    if dry && !repo.join("freehand.lock").exists() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(repo).map_err(|error| error.to_string())?;
    let _lock =
        freehand_core::lock::try_acquire_ordered(freehand_core::lock::LockKind::Home, &repo.join("freehand.lock"))
            .map_err(|error| error.to_string())?;
    if !dry {
        let _ = fs::remove_file(repo.join("index.lock"));
    }
    let repo_name = repo
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut actions = Vec::new();
    let cutoff = now_secs() - DAY;
    let stale = temporaries(repo, cutoff);
    for path in stale {
        let relative = path.strip_prefix(repo).unwrap_or(&path);
        let label = format!("snapshots/{repo_name}/{} (stale temporary data)", relative.display());
        if let Some(callback) = remove.as_deref_mut() {
            callback(&path, &label);
        } else if !dry {
            freehand_core::safepath::remove(repo, &path).map_err(|error| error.to_string())?;
        }
    }
    let mut live = live_set(home, &work)?;
    let pins = git(
        repo,
        &work,
        &[
            "for-each-ref".to_string(),
            "--format=%(refname) %(objectname) %(committerdate:unix)".to_string(),
            PIN.to_string(),
        ],
        true,
        None,
    )?;
    let mut updates: Vec<String> = Vec::new();
    let active = !live.is_empty();
    for row in pins.lines() {
        let parts: Vec<&str> = row.split_whitespace().collect();
        if parts.len() != 3 {
            return Err("not enough values to unpack (expected 3)".to_string());
        }
        let (reference, oid, stamp) = (parts[0], parts[1], parts[2]);
        if live.remove(oid) {
            continue;
        }
        let stamped: f64 = stamp
            .parse()
            .map_err(|_| format!("invalid committer date for {reference}"))?;
        if reference == format!("{PIN}{oid}") && stamped < cutoff {
            updates.push(format!("delete {reference}\0{oid}\0"));
        }
    }
    if !updates.is_empty() {
        actions.push(format!("  {repo_name}: {} unused snapshot references", updates.len()));
    }
    // Old versions attached every snapshot to the same branch. Remove that extra root in the same transaction as the
    // pins, never from a detached HEAD or a branch not written by Freehand.
    let head = git(
        repo,
        &work,
        &["symbolic-ref".to_string(), "-q".to_string(), "HEAD".to_string()],
        false,
        None,
    )?;
    let head = head.trim().to_string();
    if head.starts_with("refs/heads/") {
        let tip = git(
            repo,
            &work,
            &[
                "show".to_string(),
                "-s".to_string(),
                "--format=%H %ct %ce".to_string(),
                "HEAD".to_string(),
            ],
            false,
            None,
        )?;
        let parts: Vec<&str> = tip.split_whitespace().collect();
        if parts.len() == 3 && parts[2] == "freehand@localhost" {
            if let Ok(stamp) = parts[1].parse::<f64>() {
                if stamp < cutoff {
                    actions.push(format!(
                        "  {repo_name}: replace legacy snapshot chain with per-checkpoint references"
                    ));
                    updates.push(format!("delete {head}\0{}\0", parts[0]));
                }
            }
        }
    }
    if dry {
        return Ok(actions);
    }
    // Pin still-live legacy commits before any old HEAD or reflog can expire.
    for oid in &live {
        updates.push(format!("update {PIN}{oid}\0{oid}\0\0"));
    }
    if !updates.is_empty() {
        // Written as bytes: text mode would send CRLF on Windows, leaving a stray CR after each object ID.
        git(
            repo,
            &work,
            &["update-ref".to_string(), "--stdin".to_string(), "-z".to_string()],
            true,
            Some(updates.concat()),
        )?;
    }
    // Git treats the index as a live root even after the last checkpoint expires.
    if !active {
        for name in ["index", "warm-index"] {
            let cache = repo.join(name);
            if cache.is_file() && mtime_secs(&cache) < cutoff {
                fs::remove_file(&cache).map_err(|error| error.to_string())?;
            }
        }
    }
    if disk_free(repo).map_err(|error| error.to_string())? > MIN_FREE_BYTES.saturating_add(MAX_TURN_BYTES) {
        git(
            repo,
            &work,
            &[
                "-c".to_string(),
                "pack.threads=2".to_string(),
                "-c".to_string(),
                "pack.windowMemory=64m".to_string(),
                "gc".to_string(),
                "--quiet".to_string(),
                "--prune=1.day.ago".to_string(),
            ],
            true,
            None,
        )?;
    }
    Ok(actions)
}

/// `snapshot_gc._live`: every commit a live session still needs, or an error for data the sweep must not guess at.
fn live_set(home: &Path, store_workdir: &Path) -> Result<BTreeSet<String>, String> {
    let mut live = BTreeSet::new();
    for folder in [home.join("sessions"), home.join("trash")] {
        if !folder.exists() {
            continue;
        }
        if is_link(&folder) {
            return Err("linked session root".to_string());
        }
        let entries = fs::read_dir(&folder).map_err(|error| error.to_string())?;
        let mut sessions: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        sessions.sort();
        for session in sessions {
            let meta = match fs::symlink_metadata(&session) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            if !meta.is_dir() || freehand_core::safepath::is_link(&meta) {
                continue;
            }
            let index = session.join("snapshots.json");
            if !index.is_file() {
                continue;
            }
            let cfg = session.join("config.json");
            if is_link(&index) || is_link(&cfg) {
                return Err("linked session metadata".to_string());
            }
            let cfg_text = read_text(&cfg)?;
            let cfg_json: Value = serde_json::from_str(&cfg_text).map_err(|error| error.to_string())?;
            let workdir = cfg_json.get("workdir").ok_or_else(|| "'workdir'".to_string())?;
            let workdir_text = workdir.as_str().ok_or_else(|| "workdir must be a string".to_string())?;
            if !same_path(Path::new(workdir_text), store_workdir) || session.join("snapshots.git").join("HEAD").exists()
            {
                continue;
            }
            let index_text = read_text(&index)?;
            let parsed: Value = serde_json::from_str(&index_text).map_err(|error| error.to_string())?;
            let entries = parsed
                .as_array()
                .ok_or_else(|| "snapshots.json is not a list".to_string())?;
            let kept: Vec<&Value> = if folder.file_name().and_then(|name| name.to_str()) != Some("trash") {
                retained(entries, now_secs())?
            } else {
                entries.iter().collect()
            };
            for entry in kept {
                let commit = entry
                    .get("commit")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "'commit'".to_string())?;
                live.insert(commit.to_string());
                if let Some(end) = entry.get("end").filter(|value| truthy(value)) {
                    let end = end.as_str().ok_or_else(|| "invalid checkpoint".to_string())?;
                    live.insert(end.to_string());
                }
            }
        }
    }
    if live.iter().any(|oid| !valid_oid(oid)) {
        return Err("invalid checkpoint".to_string());
    }
    Ok(live)
}

/// `snapshots.retained`: idle time starts at the last recorded boundary, not at session creation or an undo; at most
/// `MAX_CHECKPOINTS` entries are kept.
fn retained(entries: &[Value], now: f64) -> Result<Vec<&Value>, String> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut last = 0.0f64;
    for entry in entries {
        let raw = [entry.get("end_time"), entry.get("time")]
            .into_iter()
            .flatten()
            .find(|value| truthy(value));
        let value = match raw {
            Some(value) => match value {
                Value::Number(number) => number.as_f64().unwrap_or(0.0),
                Value::Bool(flag) => {
                    if *flag {
                        1.0
                    } else {
                        0.0
                    }
                }
                _ => return Err("invalid snapshot time".to_string()),
            },
            None => 0.0,
        };
        if value > last {
            last = value;
        }
    }
    if last != 0.0 && last < now - RETENTION_DAYS * DAY {
        return Ok(Vec::new());
    }
    if entries.len() > MAX_CHECKPOINTS {
        Ok(entries[entries.len() - MAX_CHECKPOINTS..].iter().collect())
    } else {
        Ok(entries.iter().collect())
    }
}

fn valid_oid(oid: &str) -> bool {
    (oid.len() == 40 || oid.len() == 64) && oid.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// `snapshot_gc._temporaries`: stale `objects/xx/tmp_obj_*` files and `stage-*` folders.
fn temporaries(repo: &Path, cutoff: f64) -> Vec<PathBuf> {
    let mut stale = Vec::new();
    let objects = repo.join("objects");
    let objects_ok = fs::symlink_metadata(&objects)
        .map(|meta| meta.is_dir() && !freehand_core::safepath::is_link(&meta))
        .unwrap_or(false);
    if objects_ok {
        if let Ok(directories) = fs::read_dir(&objects) {
            let mut directories: Vec<PathBuf> = directories.flatten().map(|entry| entry.path()).collect();
            directories.sort();
            for directory in directories {
                let Some(name) = directory.file_name().map(|name| name.to_string_lossy().into_owned()) else {
                    continue;
                };
                if name.len() != 2 || !name.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(&directory) else {
                    continue;
                };
                if freehand_core::safepath::is_link(&meta) || !meta.is_dir() {
                    continue;
                }
                if let Ok(entries) = fs::read_dir(&directory) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let Some(file) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else {
                            continue;
                        };
                        if !file.starts_with("tmp_obj_") {
                            continue;
                        }
                        let Ok(meta) = fs::symlink_metadata(&path) else {
                            continue;
                        };
                        if meta.is_file() && !freehand_core::safepath::is_link(&meta) && mtime_secs(&path) < cutoff {
                            stale.push(path);
                        }
                    }
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir(repo) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else {
                continue;
            };
            if !name.starts_with("stage-") {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() && !freehand_core::safepath::is_link(&meta) && mtime_secs(&path) < cutoff {
                stale.push(path);
            }
        }
    }
    // A killed warm-up can leave git's index lock behind; stale, it only blocks the next warm index.
    let warm_lock = repo.join("warm-index.lock");
    if let Ok(meta) = fs::symlink_metadata(&warm_lock) {
        if meta.is_file() && !freehand_core::safepath::is_link(&meta) && mtime_secs(&warm_lock) < cutoff {
            stale.push(warm_lock);
        }
    }
    stale.sort();
    stale
}

/// `snapshot_gc.schedule`: at most one sweep a day, in a background thread; a busy folder is skipped by its lock.
pub fn schedule(repo: &Path) {
    let Some(root) = repo.parent() else {
        return;
    };
    let marker = root.join(".last-maintenance");
    if root.file_name().and_then(|name| name.to_str()) != Some("snapshots") || is_link(root) || is_link(&marker) {
        return;
    }
    if marker.exists() && mtime_secs(&marker) > now_secs() - DAY {
        return;
    }
    let touched = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&marker)
        .and_then(|file| file.set_modified(SystemTime::now()));
    if touched.is_err() {
        return;
    }
    let root = root.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("freehand-snapshot-gc".to_string())
        .spawn(move || {
            let Ok(entries) = fs::read_dir(&root) else {
                return;
            };
            for entry in entries.flatten() {
                let directory = entry.path();
                let Ok(meta) = fs::symlink_metadata(&directory) else {
                    continue;
                };
                if !meta.is_dir() || freehand_core::safepath::is_link(&meta) {
                    continue;
                }
                let created = directory.join("workdir");
                let old = fs::metadata(&created)
                    .map(|meta| meta.is_file() && mtime_secs(&created) < now_secs() - DAY)
                    .unwrap_or(false);
                if old {
                    let _ = maintain(&directory);
                }
            }
        });
}

// ----------------------------------------------------------------------------------------------------------------------
// git and filesystem helpers

struct GitOutput {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn git(repo: &Path, workdir: &Path, args: &[String], check: bool, stdin: Option<String>) -> Result<String, String> {
    let mut argv: Vec<String> = vec![
        "git".to_string(),
        "-c".to_string(),
        "core.fsmonitor=false".to_string(),
        "-c".to_string(),
        "core.quotePath=false".to_string(),
        "-c".to_string(),
        "core.autocrlf=false".to_string(),
        format!("--git-dir={}", repo.display()),
        format!("--work-tree={}", workdir.display()),
        "-c".to_string(),
        "user.name=freehand".to_string(),
        "-c".to_string(),
        "user.email=freehand@localhost".to_string(),
        "-c".to_string(),
        "commit.gpgsign=false".to_string(),
    ];
    argv.extend(args.iter().cloned());
    let out = run_git(&argv, workdir, stdin)?;
    if check && !out.ok {
        let text = if out.stderr.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        };
        let trimmed = text.trim();
        let clipped: String = trimmed.chars().take(500).collect();
        return Err(clipped);
    }
    Ok(out.stdout)
}

fn run_git(argv: &[String], workdir: &Path, stdin: Option<String>) -> Result<GitOutput, String> {
    let mut command = Command::new(&argv[0]);
    freehand_core::win::hide_console(&mut command);
    for arg in &argv[1..] {
        command.arg(arg);
    }
    command
        .current_dir(workdir)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.env_clear();
    for (name, value) in std::env::vars_os() {
        if !name.to_string_lossy().starts_with("GIT_") {
            command.env(name, value);
        }
    }
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            "git is not installed".to_string()
        } else {
            error.to_string()
        }
    })?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || read_all(stdout_pipe));
    let stderr_reader = std::thread::spawn(move || read_all(stderr_pipe));
    // Feeding stdin can block on a full pipe (or a child that never reads); the writer runs on its own thread so
    // the timeout and the wait loop below stay in control.
    let writer = stdin.map(|data| {
        let mut pipe = child.stdin.take().expect("stdin is piped");
        std::thread::spawn(move || {
            let _ = pipe.write_all(data.as_bytes());
        })
    });
    let deadline = Instant::now() + Duration::from_secs(TIMEOUT_S);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!("snapshot took longer than {TIMEOUT_S}s (too many files?)"));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error.to_string());
            }
        }
    };
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    let status = status?;
    Ok(GitOutput {
        ok: status.success(),
        stdout,
        stderr,
    })
}

fn read_all(pipe: Option<impl Read>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn read_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| freehand_core::safepath::is_link(&meta))
        .unwrap_or(false)
}

fn resolve(path: &Path) -> PathBuf {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().into_owned();
    match text.strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => resolved,
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    let (left, right) = (resolve(left), resolve(right));
    #[cfg(windows)]
    {
        left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

fn mtime_secs(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .map(|time| match time.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_secs_f64(),
            Err(before) => -before.duration().as_secs_f64(),
        })
        .unwrap_or(0.0)
}

fn disk_free(path: &Path) -> io::Result<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(directory: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut available = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; the output points at a stack `u64` and the null
        // total/free pointers are allowed; the result is checked.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            Ok(available)
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let text = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
        // SAFETY: `statvfs` fills a zero-initialised buffer; `text` is NUL-terminated; the return value is checked.
        let stats = unsafe {
            let mut buffer: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(text.as_ptr(), &mut buffer) == 0 {
                Some(buffer)
            } else {
                None
            }
        };
        match stats {
            Some(buffer) => Ok(buffer.f_bavail as u64 * buffer.f_frsize as u64),
            None => Err(io::Error::last_os_error()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(u64::MAX)
    }
}
