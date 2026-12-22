//! Durable, atomic file replacement — the one implementation every crate writes through.
//!
//! The runtime rewrites state files constantly (`transcript.json`, `session.json`, `meta.json`, the journal, tokens,
//! snapshots), and each crate had grown its own temporary-file-plus-rename. None of them called `fsync`, which is the
//! difference between "a crash leaves the old file or the new one" and "a crash can leave a zero-length file": `rename`
//! is atomic with respect to ordering, not with respect to durability, so without a flush the rename may reach the
//! disk before the data it points at.
//!
//! The contract is that a successful return means the bytes are on the device and the path names them. Failure means
//! the old file is still intact; the temporary file may be left behind.

use std::io;
use std::path::Path;

/// `path` with `.tmp` appended, the spelling every caller already used.
///
/// `with_extension("json.tmp")` would produce `transcript.json.tmp` for `transcript.json`, which happens to be the
/// same thing here; appending to the raw `OsStr` is what makes it true for a path that has no extension at all.
pub fn tmp_path(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    std::path::PathBuf::from(name)
}

/// Replace `path` with `bytes`, atomically and durably.
///
/// 1. write the bytes to `path.tmp`;
/// 2. `sync_all` it, so the data is on the device before the rename is;
/// 3. rename it over `path` (on Windows this replaces the destination);
/// 4. `fsync` the containing directory where the platform allows it, so the rename itself survives a crash.
///
/// Step 4 is skipped on Windows: opening a directory for `fsync` fails there, and NTFS's own metadata journal covers
/// the rename. It is also skipped when the path has no parent.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = tmp_path(path);
    write_through(&tmp, path, bytes)
}

/// [`write_atomic`] with a temporary name no other process can pick: `.{name}.{pid}.{n}.tmp`.
///
/// The fixed `path.tmp` is enough when a file has one writer (the transcript, a session's own settings). It is not
/// enough for the shared ones — `auth.json`, `web.json`, the ChatGPT token store, the Copilot status file — where a
/// CLI and a server (or two CLIs) can write at the same time: two writers of the same temporary path would interleave
/// into one file and then rename a mixture over the real one. Upstream names its temporaries the same way
/// (`.{name}.{pid}.{hex}.tmp`) and so did each of this port's call sites.
pub fn write_atomic_unique(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.{}.{sequence}.tmp", std::process::id()));
    write_through(&tmp, path, bytes)
}

/// Write `bytes` to `tmp`, flush it to the device, and rename it over `path`; clean `tmp` up on failure.
fn write_through(tmp: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    {
        // The temporary file holds the same bytes as the destination (credentials, tokens, transcripts), so on
        // Unix it is created with mode 0600 from the start: a default-mode umask would leave a short window
        // where it is world-readable before any later `chmod` (and a crash would leave it that way).
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(tmp)?;
        use std::io::Write as _;
        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(tmp);
            return Err(error);
        }
    }
    if let Err(error) = std::fs::rename(tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err(error);
    }
    sync_parent(path);
    Ok(())
}

/// `fsync` the directory holding `path` so the rename is durable. Best effort: a platform or filesystem that refuses
/// (Windows always, some network mounts) loses only the durability of the rename, never the write.
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            if let Ok(directory) = std::fs::File::open(parent) {
                let _ = directory.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-fsutil-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("the temp dir is writable");
        path
    }

    #[test]
    fn a_replacement_is_complete_and_leaves_no_temporary_file() {
        let dir = temp_dir("replace");
        let path = dir.join("session.json");
        write_atomic(&path, b"first").expect("the first write succeeds");
        assert_eq!(std::fs::read(&path).expect("the file exists"), b"first");
        write_atomic(&path, b"second").expect("the replacement succeeds");
        assert_eq!(std::fs::read(&path).expect("the file exists"), b"second");
        assert!(!tmp_path(&path).exists(), "the temporary file must not be left behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A path with no extension still gets `.tmp` appended rather than replacing anything.
    #[test]
    fn the_temporary_name_appends_to_the_whole_name() {
        assert_eq!(
            tmp_path(Path::new("/a/b/transcript.json")),
            Path::new("/a/b/transcript.json.tmp")
        );
        assert_eq!(tmp_path(Path::new("/a/b/journal")), Path::new("/a/b/journal.tmp"));
    }
}
