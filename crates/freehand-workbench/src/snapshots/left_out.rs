//! `left out:` checkpoint messages (0.2.1): the paths a checkpoint did not save, so a later undo or diff does not
//! mistake one for a file the turn added.

use super::*;

impl Store {
    /// `_ignored` (`snapshots.Snapshots._ignored`, 0.2.1): the ignored files, and as `"name/"` the folders ignored as a
    /// whole. Unlike `ls-files --directory`, this does not name a folder that only happens to hold nothing but
    /// ignored files: a turn may add others there.
    pub(super) fn ignored(&self) -> Result<Vec<String>, ExtrasError> {
        let mut args: Vec<String> = vec![
            "status".into(),
            "--porcelain".into(),
            "-z".into(),
            "--no-renames".into(),
            "--untracked-files=all".into(),
            "--ignored=matching".into(),
            "--ignore-submodules=all".into(),
        ];
        args.extend(self.scope.iter().cloned());
        let out = self.git(&args, true)?;
        Ok(out
            .split('\0')
            .filter_map(|row| row.strip_prefix("!! ").map(str::to_string))
            .collect())
    }

    /// `_left_out` (`snapshots.Snapshots._left_out`, 0.2.1): what was there at checkpoint *commit* but not saved in
    /// it; empty for a checkpoint from before this list.
    pub(super) fn left_out(&self, commit: &str) -> Result<BTreeSet<String>, ExtrasError> {
        if let Some(cached) = self
            .left_out_at
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(commit)
        {
            return Ok(cached.clone());
        }
        let body = self.git(
            &["show".into(), "-s".into(), "--format=%B".into(), commit.to_string()],
            true,
        )?;
        let trimmed = body.trim();
        let last = trimmed.rsplit('\n').next().unwrap_or("");
        let listed: BTreeSet<String> = last
            .strip_prefix(LEFT_OUT)
            .and_then(|rest| serde_json::from_str::<Vec<String>>(rest).ok())
            .map(|paths| paths.into_iter().collect())
            .unwrap_or_default();
        self.left_out_at
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(commit.to_string(), listed.clone());
        Ok(listed)
    }

    /// `_was_left_out` (`snapshots.Snapshots._was_left_out`, 0.2.1): whether *path*, absent from checkpoint *commit*,
    /// may be older than it. The rules that ignored it can change during the turn (an edited `.gitignore`, another
    /// branch); it then looks like a file the turn added.
    pub(super) fn was_left_out(&self, commit: &str, path: &str) -> Result<bool, ExtrasError> {
        let left_out = self.left_out(commit)?;
        if left_out.contains(path) {
            return Ok(true);
        }
        let mut current = path;
        while let Some((parent, _)) = current.rsplit_once('/') {
            if parent.is_empty() {
                break;
            }
            if left_out.contains(&format!("{parent}/")) {
                return Ok(true);
            }
            current = parent;
        }
        Ok(false)
    }

    /// `_omitted_change` (`snapshots.Snapshots._omitted_change`, 0.2.1): an added file that was left out before, or
    /// a deleted file that became left out now, is not the turn's change.
    pub(super) fn omitted_change(
        &self,
        status: &str,
        path: &str,
        before: &str,
        after: &str,
    ) -> Result<bool, ExtrasError> {
        if status == "A" && self.was_left_out(before, path)? {
            return Ok(true);
        }
        if status == "D" && self.was_left_out(after, path)? {
            return Ok(true);
        }
        Ok(false)
    }
}
