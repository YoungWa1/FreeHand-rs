//! `inputs.ProjectHistory`: what was sent, from every folder, in one file.
//!
//! [prompt_toolkit](https://python-prompt-toolkit.readthedocs.io/)'s `FileHistory` format, with each entry's comment
//! line naming the folder it was sent from. Up and Ctrl-R go through this folder's messages first (newest first),
//! then the rest. The file is shared by every project under `~/.freehand/history`, and is read by both runtimes.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder named on an entry's `# <when> · <folder>` line (empty when the line has no ` · `).
fn folder_of(comment: &str) -> String {
    match comment.find(" · ") {
        Some(at) => comment[at + " · ".len()..].trim().to_string(),
        None => String::new(),
    }
}

/// `load_history_strings` (`inputs.ProjectHistory.load_history_strings`): this folder's entries newest first, then the others, newest first.
pub fn load(path: &Path, cwd: &Path) -> Vec<String> {
    let here = cwd.to_string_lossy().into_owned();
    let Ok(text) = freehand_core::fsutil::read_text(path) else {
        return Vec::new();
    };
    let mut mine: Vec<String> = Vec::new();
    let mut others: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut where_ = String::new();
    let mut flush = |lines: &mut Vec<String>, where_: &str| {
        if !lines.is_empty() {
            let entry = lines.join("\n");
            if where_ == here {
                mine.push(entry);
            } else {
                others.push(entry);
            }
            lines.clear();
        }
    };
    for raw in text.split('\n') {
        if let Some(rest) = raw.strip_prefix('+') {
            lines.push(rest.to_string());
            continue;
        }
        flush(&mut lines, &where_);
        if let Some(comment) = raw.strip_prefix("# ") {
            where_ = folder_of(comment);
        }
    }
    flush(&mut lines, &where_);
    mine.reverse();
    others.reverse();
    mine.extend(others);
    mine
}

/// `store_string` (`inputs.ProjectHistory.store_string`): a blank line, the `# <when> · <folder>` comment, then `+` for each line.
pub fn store(path: &Path, cwd: &Path, text: &str) {
    let when = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // One write under a lock (X E8): several write calls from two sessions could interleave into a broken record.
    let mut record = format!("\n# {when} · {}\n", cwd.display());
    for line in text.split('\n') {
        record.push('+');
        record.push_str(line);
        record.push('\n');
    }
    let _guard = freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Custom("history.lock"),
        &path.with_extension("lock"),
        freehand_core::lock::LockTimeouts {
            wait: std::time::Duration::from_millis(500),
            ..freehand_core::lock::DEFAULT_TIMEOUTS
        },
    );
    let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = file.write_all(record.as_bytes());
    // Keep the newest ~256 KiB so the shared history cannot grow without bound.
    const MAX_HISTORY_BYTES: u64 = 256 * 1024;
    if fs::metadata(path)
        .map(|meta| meta.len() > MAX_HISTORY_BYTES)
        .unwrap_or(false)
    {
        if let Ok(content) = freehand_core::fsutil::read_text(path) {
            let mut start = content.len().saturating_sub(MAX_HISTORY_BYTES as usize);
            while start < content.len() && !content.is_char_boundary(start) {
                start += 1;
            }
            let cut = content[start..].find("\n# ").map(|at| start + at + 1).unwrap_or(start);
            let _ = freehand_core::fsutil::write_atomic_unique(path, &content.as_bytes()[cut..]);
        }
    }
}

/// A placeholder for callers that only need the path type; kept here so `app` does not import `PathBuf` twice.
pub type HistoryFile = (PathBuf, PathBuf);

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-history-{name}-{}", std::process::id()));
        let _ = fs::remove_file(&dir);
        dir
    }

    #[test]
    fn this_folder_first_then_the_rest_newest_first() {
        let path = temp("order");
        store(&path, Path::new("/a"), "one");
        store(&path, Path::new("/b"), "two");
        store(&path, Path::new("/a"), "three");
        assert_eq!(load(&path, Path::new("/a")), vec!["three", "one", "two"]);
        assert_eq!(load(&path, Path::new("/b")), vec!["two", "three", "one"]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn multiline_and_blank_lines_survive() {
        let path = temp("multiline");
        store(&path, Path::new("/x"), "line one\n\nline three");
        assert_eq!(load(&path, Path::new("/x")), vec!["line one\n\nline three"]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_empty() {
        assert!(load(Path::new("definitely-not-there-freehand"), Path::new("/x")).is_empty());
    }
}
