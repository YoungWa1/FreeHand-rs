//! `session._stamp` / `session_search._stamp` (0.2.1): the file facts that notice a rewrite, even within one tick
//! of the filesystem clock.
//!
//! Python's tuple is `(st_ino, st_size, st_mtime_ns, st_ctime_ns)`. On Unix those are the inode and status-change
//! time; on Windows `st_ctime` is the creation time, and the file index stands in for the inode. The same four
//! numbers are written into `search.sqlite3`'s `journals.stamp` column so the Rust and Python runtimes can share
//! the index.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// The four facts Python's `Path.stat()` exposes for a cache or an incremental search offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileStamp {
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i64,
    pub ctime_ns: i64,
}

impl FileStamp {
    /// `json.dumps(stamp)`: `[ino, size, mtime_ns, ctime_ns]`.
    pub fn to_json(self) -> Value {
        json!([self.ino, self.size, self.mtime_ns, self.ctime_ns])
    }

    /// `old = json.loads(stored)` followed by `inode, size, *_ = old`: the first two entries, when numeric.
    pub fn inode_and_size(stored: &str) -> Option<(u64, u64)> {
        let value: Value = serde_json::from_str(stored).ok()?;
        let items = value.as_array()?;
        let inode = items.first()?.as_u64()?;
        let size = items.get(1)?.as_u64()?;
        Some((inode, size))
    }
}

fn system_time_ns(time: SystemTime) -> i64 {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    nanos.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// `session._stamp(path)`: `None` when the file is missing.
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    let size = metadata.len();
    let mtime_ns = metadata.modified().ok().map(system_time_ns).unwrap_or(0);
    let ctime_ns = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            metadata
                .ctime()
                .saturating_mul(1_000_000_000)
                .saturating_add(metadata.ctime_nsec())
        }
        #[cfg(not(unix))]
        {
            metadata.created().ok().map(system_time_ns).unwrap_or(0)
        }
    };
    let ino = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            metadata.ino()
        }
        #[cfg(not(unix))]
        {
            // Stable Rust exposes no Windows file index yet (`MetadataExt::file_index` is unstable), so the raw
            // creation FILETIME stands in for it: a file replaced by a new one gets a new creation time, which is
            // what the model and sidebar caches need. A stamp written by the Python runtime (real `st_ino`) does
            // not match, so sharing `search.sqlite3` with it replays the journal whole, which is always safe.
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                metadata.creation_time()
            }
            #[cfg(not(windows))]
            {
                0
            }
        }
    };
    Some(FileStamp {
        ino,
        size,
        mtime_ns,
        ctime_ns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_has_no_stamp_and_a_written_one_round_trips() {
        let dir = std::env::temp_dir().join(format!("fh-stamp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f");
        assert_eq!(file_stamp(&path), None);
        fs::write(&path, b"abc").unwrap();
        let stamp = file_stamp(&path).unwrap();
        assert_eq!(stamp.size, 3);
        let encoded = stamp.to_json().to_string();
        assert_eq!(FileStamp::inode_and_size(&encoded), Some((stamp.ino, 3)));
        let _ = fs::remove_dir_all(&dir);
    }
}
