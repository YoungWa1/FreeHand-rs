use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// `gc`

/// `freehand gc [--days D] [--dry-run]` (`cli._fmt_bytes`), over `freehand-session`'s shared scan (0.1.3 semantics:
/// `.trashed-at`, trashed trace ids kept, a dead snapshot only when the repo is old too).
pub fn gc(days: f64, dry_run: bool) -> Result<i32, String> {
    let report =
        store::gc(days, dry_run).map_err(|error| format!("could not clean {}: {error}", paths::home().display()))?;
    println!("{}", report.summary(days));
    Ok(0)
}

