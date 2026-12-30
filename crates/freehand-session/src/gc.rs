//! `freehand gc` (`cli.cmd_gc`): reclaim disk space under `$FREEHAND_HOME`.
//!
//! Moved out of `store.rs` so the snapshot-maintenance wiring (`snapshot_gc.maintain`, 0.2.1) does not grow the
//! existing over-length file; `store` re-exports every public name here.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::paths;

/// What [`gc`] removed (or would remove), in the wording `freehand gc` prints (`cli.cmd_gc.remove`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    pub freed: u64,
    pub actions: Vec<String>,
    pub dry_run: bool,
}

impl GcReport {
    /// The two closing lines the command prints, or the "nothing to clean" one.
    pub fn summary(&self, days: f64) -> String {
        if self.actions.is_empty() {
            // `f"{args.days:g}"` in Python; Rust's `Display` for `f64` spells 30.0 as `30` and 0.5 as `0.5`.
            return format!("Nothing to clean (threshold: {days} days).");
        }
        format!(
            "{}\n{} {}.",
            self.actions.join("\n"),
            if self.dry_run { "Would free" } else { "Freed" },
            fmt_bytes(self.freed)
        )
    }
}

/// Reclaim disk space under `$FREEHAND_HOME`: old trash, orphaned traces, old tool outputs, dead snapshot
/// repositories and the pins of live ones that no session needs, rotated `web.log.*`.
pub fn gc(days: f64, dry_run: bool) -> io::Result<GcReport> {
    gc_under(&paths::home(), days, dry_run)
}

pub fn gc_under(home: &Path, days: f64, dry_run: bool) -> io::Result<GcReport> {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs_f64(days.max(0.0) * 86_400.0))
        .unwrap_or(UNIX_EPOCH);
    let mut report = GcReport {
        dry_run,
        ..GcReport::default()
    };

    // 1. Trash entries older than --days (`cli.cmd_doctor`). The retention clock is `.trashed-at`, not the
    // folder's mtime: a session trashed today may have been written to months ago. Older trash was written without
    // the stamp, so the entry's own mtime is the fallback. Entries that stay keep their session id known, because a
    // session can be moved back out of the trash and its trace belongs with it.
    let mut trashed_ids: Vec<String> = Vec::new();
    for entry in sorted_entries(&paths::trash_dir_under(home), false)? {
        let Some(trashed_at) = trash_entry_mtime(&entry) else {
            continue;
        };
        let name = file_name(&entry);
        if trashed_at < cutoff {
            remove(home, &entry, &format!("trash/{name}"), dry_run, &mut report);
        } else {
            // A name clash in the trash adds "-<unix time>" to the session's name (`session.trash`).
            if let Some((head, tail)) = name.rsplit_once('-') {
                if !head.is_empty() && tail.len() == 10 && tail.bytes().all(|byte| byte.is_ascii_digit()) {
                    trashed_ids.push(head.to_string());
                }
            }
            trashed_ids.push(name);
        }
    }

    // 2. Orphaned traces (the session is gone).
    let sessions = paths::sessions_dir_under(home);
    let mut known: Vec<String> = sorted_entries(&sessions, true)?
        .iter()
        .map(|entry| file_name(entry))
        .collect();
    known.extend(trashed_ids);
    for entry in sorted_entries(&paths::trace_dir_under(home), true)? {
        let name = file_name(&entry);
        if !known.contains(&name) {
            remove(home, &entry, &format!("trace/{name} (orphaned)"), dry_run, &mut report);
        }
    }

    // 3. Large tool outputs in sessions older than --days.
    for entry in sorted_entries(&sessions, true)? {
        let outputs = paths::outputs_dir(&entry);
        if !outputs.is_dir() {
            continue;
        }
        let meta = paths::meta_json(&entry);
        let stamp = if meta.exists() { &meta } else { &entry };
        if modified_before(stamp, cutoff) && dir_has_entries(&outputs) {
            remove(
                home,
                &outputs,
                &format!("sessions/{}/log/outputs", file_name(&entry)),
                dry_run,
                &mut report,
            );
        }
    }

    // 4. Snapshot repositories whose workdir is gone, then reconcile the pins of live ones (`cli.cmd_gc`, 0.2.1).
    // An unmounted drive looks exactly like a deleted project, so the repository has to be old as well before it is
    // removed; only then is the "missing workdir" label honest. The reconciliation runs after the trash above, so a
    // session moved out of the list releases its checkpoints in the same sweep.
    let git = crate::snapshot_gc::git_available();
    for repo in sorted_entries(&paths::snapshots_dir_under(home), true)? {
        let Ok(repo_meta) = fs::symlink_metadata(&repo) else {
            continue;
        };
        if freehand_core::safepath::is_link(&repo_meta) || !repo_meta.is_dir() {
            continue;
        }
        let workdir_file = repo.join("workdir");
        let workdir_is_file = fs::symlink_metadata(&workdir_file)
            .map(|meta| meta.is_file() && !freehand_core::safepath::is_link(&meta))
            .unwrap_or(false);
        if workdir_is_file {
            let target = fs::read(&workdir_file)
                .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
                .unwrap_or_default();
            // `Path("")` is `.` in Python, which exists: an empty workdir file never reads as a missing folder.
            let missing = !target.is_empty() && !Path::new(&target).exists();
            if missing && modified_before(&repo, cutoff) {
                let name = format!("snapshots/{} (missing workdir)", file_name(&repo));
                remove(home, &repo, &name, dry_run, &mut report);
                continue;
            }
        }
        if !git || !repo.join("HEAD").exists() {
            continue;
        }
        let actions = {
            let report_ref = &mut report;
            let mut remove_one = |path: &Path, label: &str| {
                remove(home, path, label, dry_run, report_ref);
            };
            crate::snapshot_gc::maintain_with(&repo, dry_run, Some(&mut remove_one))
        };
        report.actions.extend(actions);
    }

    // 5. Rotated web.log.*.
    if let Ok(entries) = fs::read_dir(home) {
        let mut rotated: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().starts_with("web.log."))
                    .unwrap_or(false)
            })
            .collect();
        rotated.sort();
        for path in rotated {
            let name = file_name(&path);
            remove(home, &path, &name, dry_run, &mut report);
        }
    }

    Ok(report)
}

fn sorted_entries(dir: &Path, dirs_only: bool) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        if dirs_only && !fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false) {
            continue;
        }
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// The retention clock of a trash entry: `.trashed-at`'s mtime, or the entry's own when that is missing
/// (`cli.cmd_doctor`, where a non-directory entry raises `NotADirectoryError` and takes the same fallback).
fn trash_entry_mtime(entry: &Path) -> Option<SystemTime> {
    let is_dir = fs::metadata(entry).map(|meta| meta.is_dir()).unwrap_or(false);
    if is_dir {
        if let Ok(stamped) = fs::metadata(paths::trashed_at(entry)).and_then(|meta| meta.modified()) {
            return Some(stamped);
        }
    }
    fs::metadata(entry).and_then(|meta| meta.modified()).ok()
}

fn modified_before(path: &Path, cutoff: SystemTime) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map(|modified| modified < cutoff)
        .unwrap_or(false)
}

/// `cli.cmd_gc.remove`: remove *path*, which must be inside Freehand's home through real folders only: a link on
/// the way (a session's `log/` pointing elsewhere, say) is never followed, and a link itself is removed, not its
/// target and counts as zero bytes.
fn remove(home: &Path, path: &Path, label: &str, dry_run: bool, report: &mut GcReport) {
    if freehand_core::safepath::check_within(home, path, false).is_err() {
        report.actions.push(format!(
            "  skipped {label}: it is reached through a link or is not under {}",
            home.display()
        ));
        return;
    }
    let size = if is_link(path) { 0 } else { dir_bytes(path) };
    report.freed += size;
    report.actions.push(format!(
        "  {} {label} ({})",
        if dry_run { "would remove" } else { "removed" },
        fmt_bytes(size)
    ));
    if dry_run {
        return;
    }
    if let Err(error) = freehand_core::safepath::remove(home, path) {
        report.actions.push(format!("  could not remove {label}: {error}"));
    }
}

/// `osutil.is_link`: a symbolic link or a Windows reparse point (junction, mount point), without following it.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| freehand_core::safepath::is_link(&meta))
        .unwrap_or(false)
}

/// `cli._dir_bytes`: the bytes under *path*. Links are never followed and never counted: a link to a file adds
/// nothing, and a link to a directory is not descended into (its target is not part of the tree being freed).
fn dir_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if freehand_core::safepath::is_link(&meta) {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let child = entry.path();
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if freehand_core::safepath::is_link(&meta) {
            continue;
        }
        if meta.is_dir() {
            total += dir_bytes(&child);
        } else if meta.is_file() {
            total += meta.len();
        }
    }
    total
}

fn fmt_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if value < 1024.0 || unit == "GB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{bytes} B")
}
