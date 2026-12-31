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
use std::path::{Path, PathBuf};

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
    let tmp = unique_tmp_path(path);
    write_through(&tmp, path, bytes)
}

/// Atomically write credentials or other private state: unique temporary file, mode 0600 from creation on Unix,
/// `sync_all` before the renamed (with the Windows 40×25ms retry), parent directory fsync where supported, and the
/// temporary removed on any failure.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = unique_tmp_path(path);
    write_through(&tmp, path, bytes)
}

fn unique_tmp_path(path: &Path) -> std::path::PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_file_name(format!(".{name}.{}.{sequence}.tmp", std::process::id()))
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
    if let Err(error) = rename_over(tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err(error);
    }
    sync_parent(path);
    Ok(())
}

/// `os.replace`, waited out on Windows (`osutil.replace`).
///
/// Windows cannot replace the destination in the instant another process — or a virus scanner — has it open, and it
/// reports that as a plain permission error rather than a distinct "busy" one. Upstream retries for a second
/// (`40 × 25 ms`) instead of failing a save that would have succeeded a moment later; POSIX `rename` never needed it.
fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        const ATTEMPTS: usize = 40;
        for attempt in 0..ATTEMPTS {
            match std::fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempt + 1 < ATTEMPTS => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!()
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

/// `osutil.read_bytes`: a whole file, waiting out the Windows replacement window (`osutil._read`).
///
/// Windows can briefly deny reads while another process replaces a state file. Upstream does not treat that as
/// "missing" or "corrupt": it retries for up to a second (`40` attempts, `5 ms` then `20 ms`) before giving up. Only
/// a `PermissionError` is retried — a missing file stays `NotFound` on the first attempt, because every caller
/// distinguishes the two.
pub fn read_bytes(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    retry_read(path.as_ref(), |path| std::fs::read(path))
}

/// `osutil.read_text`: [`read_bytes`] as UTF-8 text (upstream's `read_text(encoding="utf-8")`).
pub fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    retry_read(path.as_ref(), |path| std::fs::read_to_string(path))
}

fn retry_read<T>(path: &Path, read: impl Fn(&Path) -> io::Result<T>) -> io::Result<T> {
    #[cfg(windows)]
    {
        const ATTEMPTS: usize = 40;
        for attempt in 0..ATTEMPTS {
            match read(path) {
                Ok(value) => return Ok(value),
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempt + 1 < ATTEMPTS => {
                    let pause = if attempt < 20 { 5 } else { 20 };
                    std::thread::sleep(std::time::Duration::from_millis(pause));
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!()
    }
    #[cfg(not(windows))]
    {
        read(path)
    }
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

/// Make `path` readable by its owner only.
///
/// Unix: `0600` for a file, `0700` for a directory. Windows: no mode bits exist, so the ACL is replaced with a
/// full-control entry for the current user; the profile directory's inheritable ACL already keeps `%USERPROFILE%`
/// private, so a failure here is not fatal.
///
/// Directories grant `(OI)(CI)` to the user **and** to SYSTEM and Administrators. Without the inheritance flags the
/// directory's later children got the creating process's *default* DACL instead: when the app was started elevated
/// (the admin installer's Finish page does that), that DACL named only Administrators/SYSTEM, so WebView2's data
/// directory could not be created (`无法创建数据目录`, 2026-12-15). `docs/18` L-65.
///
/// Shared by the CLI (`auth.rs`/`web.rs`) and the server's OAuth routes so all entry points put the same ACL on the
/// FreeHand home, `auth.json`, `web.json` and `host_id` (`docs/30` IT-10).
pub fn restrict_owner(path: &Path, directory: bool) {
    let _ = try_restrict_owner(path, directory);
}

/// [`restrict_owner`], reporting whether the restriction is now in place. A caller that caches "already
/// narrowed" must only remember a success, so a transient `icacls` or chmod failure is retried on the next
/// call instead of being treated as done.
pub fn try_restrict_owner(path: &Path, directory: bool) -> bool {
    // A successful restriction is remembered for the lifetime of the process: repeated startup paths used to run
    // icacls three times on the same home/web.json, and a failure is deliberately NOT cached so it is retried.
    static DONE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<(PathBuf, bool)>>> =
        std::sync::OnceLock::new();
    let cache = DONE.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    let key = (path.to_path_buf(), directory);
    if cache.lock().map(|set| set.contains(&key)).unwrap_or(false) {
        return true;
    }
    let ok = try_restrict_owner_uncached(path, directory);
    if ok {
        if let Ok(mut set) = cache.lock() {
            set.insert(key);
        }
    }
    ok
}

fn try_restrict_owner_uncached(path: &Path, directory: bool) -> bool {
    // A failure here leaves credentials or the bearer token readable by other accounts, so it must not be
    // swallowed: report it on stderr (the callers also keep their own behaviour when the ACLs stay inherited).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if directory { 0o700 } else { 0o600 };
        match std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)) {
            Ok(()) => true,
            Err(error) => {
                eprintln!(
                    "freehand: could not restrict permissions on {} ({error}); it keeps its current mode",
                    path.display()
                );
                false
            }
        }
    }
    #[cfg(windows)]
    {
        if std::env::var_os("FREEHAND_SKIP_ACL").is_some() {
            // The person asked for no ACL work (the tests set this): nothing to retry.
            return true;
        }
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(domain), Ok(name)) if !domain.is_empty() && !name.is_empty() => format!("{domain}\\{name}"),
            (_, Ok(name)) if !name.is_empty() => name,
            _ => {
                eprintln!(
                    "freehand: cannot restrict {} (neither USERDOMAIN nor USERNAME is set); it keeps its inherited ACLs",
                    path.display()
                );
                return false;
            }
        };
        let mut icacls = std::process::Command::new("icacls");
        // `icacls` is a console program: a GUI-hosted backend would otherwise flash a console window for it.
        crate::win::hide_console(&mut icacls);
        icacls.arg(path).arg("/inheritance:r");
        if directory {
            icacls
                .arg("/grant:r")
                .arg(format!("{user}:(OI)(CI)F"))
                .arg("/grant:r")
                .arg("*S-1-5-18:(OI)(CI)F")
                .arg("/grant:r")
                .arg("*S-1-5-32-544:(OI)(CI)F");
        } else {
            icacls.arg("/grant:r").arg(format!("{user}:F"));
        }
        match icacls
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
        {
            Ok(output) if output.status.success() => true,
            Ok(output) => {
                let detail = String::from_utf8_lossy(&output.stderr);
                let detail = detail.trim();
                eprintln!(
                    "freehand: icacls could not restrict {} ({}{}); it keeps its inherited ACLs",
                    path.display(),
                    output.status,
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!(": {detail}")
                    }
                );
                false
            }
            Err(error) => {
                eprintln!(
                    "freehand: could not run icacls to restrict {} ({error}); it keeps its inherited ACLs",
                    path.display()
                );
                false
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, directory);
        true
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

    /// `read_text` / `read_bytes` (`osutil.read_text` / `read_bytes`): the bytes the file holds, and `NotFound` —
    /// not a retried error — for a file that is not there.
    #[test]
    fn reading_gives_the_bytes_and_a_missing_file_stays_not_found() {
        let dir = temp_dir("read");
        let path = dir.join("state.json");
        std::fs::write(&path, "{\"a\": 1}").expect("the temp dir is writable");
        assert_eq!(read_text(&path).expect("the file exists"), "{\"a\": 1}");
        assert_eq!(read_bytes(&path).expect("the file exists"), b"{\"a\": 1}");
        let missing = read_text(dir.join("absent.json")).expect_err("the file is not there");
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// On Windows a destination held open with no sharing cannot be replaced at that instant; `osutil.replace` waits
    /// for it (up to a second) instead of failing the save, so the replacement lands once the handle is closed.
    #[cfg(windows)]
    #[test]
    fn a_replacement_waits_out_a_handle_on_the_destination() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = temp_dir("locked");
        let path = dir.join("session.json");
        write_atomic(&path, b"first").expect("the first write succeeds");
        // `share_mode(0)`: no other open, read, write or delete while it is held — the same window a virus scanner
        // opens, which is what the retry exists for.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .expect("the file can be held exclusively");
        let target = path.clone();
        let writer = std::thread::spawn(move || write_atomic(&target, b"second"));
        std::thread::sleep(std::time::Duration::from_millis(75));
        drop(held);
        writer
            .join()
            .expect("the writer thread finishes")
            .expect("the rename is retried until the handle closes");
        assert_eq!(std::fs::read(&path).expect("the file exists"), b"second");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `write_private_atomic`: same retry on Windows, and no temporary left on success or failure.
    #[cfg(windows)]
    #[test]
    fn a_private_replacement_waits_out_a_handle_on_the_destination() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = temp_dir("private-locked");
        let path = dir.join("auth.json");
        write_private_atomic(&path, b"first").expect("the first write succeeds");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .expect("the file can be held exclusively");
        let target = path.clone();
        let writer = std::thread::spawn(move || write_private_atomic(&target, b"second"));
        std::thread::sleep(std::time::Duration::from_millis(75));
        drop(held);
        writer
            .join()
            .expect("the writer thread finishes")
            .expect("the rename is retried until the handle closes");
        assert_eq!(std::fs::read(&path).expect("the file exists"), b"second");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// On Unix the private writer creates the temporary file with mode 0600 from the start, independent of umask.
    #[cfg(unix)]
    #[test]
    fn a_private_write_creates_a_0600_file_and_cleans_up_on_failure() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = temp_dir("private-mode");
        let path = dir.join("auth.json");
        write_private_atomic(&path, b"secret").expect("the write succeeds");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let target = dir.join("dir-not-file");
        std::fs::create_dir_all(&target).unwrap();
        assert!(write_private_atomic(&target, b"x").is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
