//! LRU cache for `control.history` (R7-08).

use serde_json::Value;
use std::path::Path;

/// `control.history` (cached; see [`history`]).
/// `history` with a small mtime+length cache: a page load or reconnect re-asks for the same session's history, and
/// rebuilding every entry (and parsing the whole journal) each time is the dominant cost on a long session
/// (`docs/28` §1.2). The cache key includes the journal's length and mtime and the `images/` directory's mtime, so an
/// appended event or new picture invalidates it; callers get a clone, never shared mutable state, and the output is
/// exactly what [`build_history`] produces.
pub fn history(dir: &Path) -> Value {
    struct Entry {
        length: u64,
        journal_mtime: u64,
        images_mtime: u64,
        value: Value,
        used: u64,
    }
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(u64, std::collections::HashMap<std::path::PathBuf, Entry>)>> =
        std::sync::OnceLock::new();
    let journal = freehand_session::paths::journal_jsonl(dir);
    let stamp = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0)
    };
    let length = std::fs::metadata(&journal).map(|meta| meta.len()).unwrap_or(0);
    let journal_mtime = stamp(&journal);
    let images_mtime = stamp(&dir.join("images"));
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new((0, std::collections::HashMap::new())));
    {
        let mut guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let next = guard.0.wrapping_add(1);
        let state = &mut *guard;
        let (seq, map) = (&mut state.0, &mut state.1);
        if let Some(entry) = map.get_mut(dir) {
            if entry.length == length && entry.journal_mtime == journal_mtime && entry.images_mtime == images_mtime {
                *seq = next;
                entry.used = next;
                return entry.value.clone();
            }
        }
    }
    let value = super::build_history(dir);
    {
        let mut guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.0 = guard.0.wrapping_add(1);
        let used = guard.0;
        // Bounded so a long-lived server does not keep every session's full history in memory; evict the least
        // recently used entry instead of clearing the whole table (X D5).
        const MAX_CACHED_HISTORIES: usize = 32;
        if !guard.1.contains_key(dir) && guard.1.len() >= MAX_CACHED_HISTORIES {
            if let Some(oldest) = guard
                .1
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            {
                guard.1.remove(&oldest);
            }
        }
        guard.1.insert(
            dir.to_path_buf(),
            Entry {
                length,
                journal_mtime,
                images_mtime,
                value: value.clone(),
                used,
            },
        );
    }
    value
}
