//! `snapshots.py` limits (0.2.1): the file-size ceiling, the per-turn byte budget, the free disk space a snapshot
//! needs, the partial downloads never saved, and the commit-message tag of the files left out.

use std::fs;
use std::io;
use std::path::Path;

/// `MAX_FILE_BYTES` (`snapshots.py`, 0.2.1): bigger files are left out for good, so undo never mistakes one for a
/// new file.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// `MAX_TURN_BYTES` (`snapshots.py`, 0.2.1): one turn's checkpoint and its closing diff share this read budget.
pub const MAX_TURN_BYTES: u64 = 100 * 1024 * 1024;
/// `MIN_FREE_BYTES` (`snapshots.py`, 0.2.1): the snapshot store keeps this much disk free, on top of the turn budget.
pub const MIN_FREE_BYTES: u64 = 512 * 1024 * 1024;
/// `DOWNLOAD_SUFFIXES` (`snapshots.py`, 0.2.1): downloads still being written are never snapshotted nor restored over.
pub const DOWNLOAD_SUFFIXES: [&str; 3] = [".part", ".crdownload", ".download"];
/// `LEFT_OUT` (`snapshots.py`, 0.2.1): the last line of a checkpoint message, before a JSON list of paths not saved.
pub const LEFT_OUT: &str = "left out: ";
/// `SnapshotLimit("Not enough disk space for a file snapshot.")`.
pub const NOT_ENOUGH_DISK: &str = "Not enough disk space for a file snapshot.";
/// `SnapshotLimit("Changes exceed the file snapshot budget. No partial checkpoint was saved.")`.
pub const OVER_BUDGET: &str = "Changes exceed the file snapshot budget. No partial checkpoint was saved.";

/// Whether *name* ends with one of [`DOWNLOAD_SUFFIXES`], compared as Python's `str.lower()`.
pub(super) fn is_download(name: &str) -> bool {
    let lower = name.to_lowercase();
    DOWNLOAD_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
}

/// `_too_large` (`snapshots.py`, 0.2.1): a regular file bigger than the limit, by `lstat`.
pub(super) fn too_large(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) => Ok(info.is_file() && info.len() > max_file_bytes()),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(false),
        Err(error) => Err(error),
    }
}

/// `shutil.disk_usage(path).free` (0.2.1): bytes available to the current user on the file system holding *path*.
pub(crate) fn free_bytes(path: &Path) -> io::Result<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(directory: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut available = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; the output points at a stack `u64` and the
        // null total/free pointers are allowed; the result is checked.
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

/// `MAX_FILE_BYTES`, with the unit-test override applied when one is set on this thread.
pub(super) fn max_file_bytes() -> u64 {
    #[cfg(test)]
    if let Some(value) = override_value(|limits| limits.max_file) {
        return value;
    }
    MAX_FILE_BYTES
}

/// `MAX_TURN_BYTES`, with the unit-test override applied when one is set on this thread.
pub(super) fn max_turn_bytes() -> u64 {
    #[cfg(test)]
    if let Some(value) = override_value(|limits| limits.max_turn) {
        return value;
    }
    MAX_TURN_BYTES
}

/// `MIN_FREE_BYTES`, with the unit-test override applied when one is set on this thread.
pub(super) fn min_free_bytes() -> u64 {
    #[cfg(test)]
    if let Some(value) = override_value(|limits| limits.min_free) {
        return value;
    }
    MIN_FREE_BYTES
}

// ---- unit-test overrides (`monkeypatch.setattr(snapshots, "MAX_FILE_BYTES", 10)` upstream) ------------------- //

#[cfg(test)]
#[derive(Default, Clone, Copy)]
pub(super) struct TestLimits {
    pub max_file: Option<u64>,
    pub max_turn: Option<u64>,
    pub min_free: Option<u64>,
}

#[cfg(test)]
thread_local! {
    static TEST_LIMITS: std::cell::RefCell<TestLimits> = std::cell::RefCell::new(TestLimits::default());
}

#[cfg(test)]
fn override_value(pick: impl FnOnce(&TestLimits) -> Option<u64>) -> Option<u64> {
    TEST_LIMITS.with(|cell| pick(&cell.borrow()))
}

#[cfg(test)]
pub(super) struct LimitGuard(TestLimits);

#[cfg(test)]
impl Drop for LimitGuard {
    fn drop(&mut self) {
        TEST_LIMITS.with(|cell| *cell.borrow_mut() = self.0);
    }
}

/// Replace the limits for the current thread until the returned guard drops.
#[cfg(test)]
pub(super) fn with_limits(limits: TestLimits) -> LimitGuard {
    let previous = TEST_LIMITS.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), limits));
    LimitGuard(previous)
}
