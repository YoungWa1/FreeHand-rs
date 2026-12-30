//! `snapshots.retained` (0.2.1): idle-time expiry and the checkpoint cap for `snapshots.json`.

use super::*;

/// `snapshots.retained` (0.2.1): idle time starts at the last recorded boundary, not at session creation or an
/// undo; at most `MAX_CHECKPOINTS` entries are kept.
pub(crate) fn retained(mut entries: Vec<Checkpoint>) -> Vec<Checkpoint> {
    if entries.is_empty() {
        return entries;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    let last = entries
        .iter()
        .map(|entry| entry.end_time.filter(|time| *time != 0.0).unwrap_or(entry.time))
        .fold(0.0f64, f64::max);
    if last != 0.0 && last < now - RETENTION_DAYS * 86_400.0 {
        return Vec::new();
    }
    let skip = entries.len().saturating_sub(MAX_CHECKPOINTS);
    entries.drain(..skip);
    entries
}
