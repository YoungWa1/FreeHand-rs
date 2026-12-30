//! `plan` / `_in_the_way` (0.2.1): what going back before a run of checkpoints does to each file.

use super::*;

impl Store {
    /// `plan` (`snapshots.Snapshots.entries`): what going back before *entries* does to each file.
    ///
    /// `None` for checkpoints recorded before 0.1.4 (no turn-end boundary): their original semantics are retained.
    pub(super) fn plan(&self, entries: &[Checkpoint]) -> Result<Option<(String, Vec<Step>)>, ExtrasError> {
        if entries.is_empty() || entries.iter().any(|entry| entry.end.is_none()) {
            return Ok(None);
        }
        let first = entries[0].clone();
        let last = entries[entries.len() - 1].clone();
        // Text turns deliberately reuse their start checkpoint. A read-only tool can also leave an empty diff.
        let mut owned: BTreeSet<String> = BTreeSet::new();
        for entry in entries {
            let end = entry.end.clone().unwrap_or_default();
            if entry.commit == end {
                continue;
            }
            let out = self.git(
                &[
                    "diff".into(),
                    "--name-status".into(),
                    "--no-renames".into(),
                    "-z".into(),
                    entry.commit.clone(),
                    end,
                ],
                true,
            )?;
            for change in pairs(&out) {
                owned.insert(change.path);
            }
        }
        if owned.is_empty() {
            return Ok(Some((last.end.clone().unwrap_or_default(), Vec::new())));
        }
        self.refuse_overlapping_sessions(entries, first.time, last.end_time.unwrap_or(f64::INFINITY))?;

        let owned_list: Vec<String> = owned.iter().cloned().collect();
        let now = self.commit_message("before safe restore", false, Some(&owned_list))?;
        let mut trees: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
        let mut commits: BTreeSet<String> = BTreeSet::new();
        commits.insert(now.clone());
        for entry in entries {
            commits.insert(entry.commit.clone());
            if let Some(end) = &entry.end {
                commits.insert(end.clone());
            }
        }
        for commit in &commits {
            trees.insert(commit.clone(), self.tree(commit, &owned)?);
        }

        let object = |commit: &str, path: &str| {
            trees
                .get(commit)
                .and_then(|tree| tree.get(path))
                .cloned()
                .map(|(m, o)| Version::Object(m, o))
        };
        let mut steps = Vec::new();
        for path in &owned {
            let now_tree = trees.get(&now).cloned().unwrap_or_default();
            let mut grew_out_of_coverage = !now_tree.contains_key(path) && self.was_left_out(&now, path)?;
            if !grew_out_of_coverage {
                for entry in entries {
                    let end = entry.end.clone().unwrap_or_default();
                    let before_tree = trees.get(&entry.commit);
                    let after_tree = trees.get(&end);
                    if before_tree.is_some_and(|tree| tree.contains_key(path))
                        && !after_tree.is_some_and(|tree| tree.contains_key(path))
                        && self.was_left_out(&end, path)?
                    {
                        grew_out_of_coverage = true;
                        break;
                    }
                }
            }
            if grew_out_of_coverage {
                continue; // A file that grew out of coverage was not deleted, even on a forced rewind.
            }
            let mut result = object(&now, path);
            let mut how = "restore";
            let mut source = now.clone();
            for entry in entries.iter().rev() {
                let end = entry.end.clone().unwrap_or_default();
                let before = object(&entry.commit, path);
                let after = object(&end, path);
                if before == after || (before.is_none() && self.was_left_out(&entry.commit, path)?) {
                    continue;
                }
                if result == after {
                    result = before;
                    source = entry.commit.clone();
                    continue;
                }
                match self.merge_text(&result, &after, &before)? {
                    Some(merged) => {
                        result = Some(Version::Bytes(merged));
                        how = "kept";
                    }
                    None => {
                        how = "conflict";
                        source = first.commit.clone();
                        result = object(&first.commit, path);
                        break;
                    }
                }
            }
            let now_version = object(&now, path);
            let unchanged = result == now_version
                || match (&result, &now_version) {
                    (Some(Version::Bytes(bytes)), Some(version)) => {
                        self.version_text(&Some(version.clone()))?.as_deref() == Some(bytes.as_slice())
                    }
                    _ => false,
                };
            if !unchanged {
                steps.push(Step {
                    path: path.clone(),
                    how: how.to_string(),
                    result,
                    source,
                });
            }
        }
        // A folder, or a file left out of snapshots, can sit where a file is to come back. The tree does not list
        // it, so the comparison above takes the path for empty; putting the file back would delete it (#1025).
        let removed: Vec<PathBuf> = steps
            .iter()
            .filter(|step| step.result.is_none())
            .map(|step| self.workdir.join(&step.path))
            .collect();
        let now_tree = trees.get(&now).cloned().unwrap_or_default();
        let steps: Vec<Step> = steps
            .into_iter()
            .map(|mut step| {
                if step.result.is_some() && !now_tree.contains_key(&step.path) {
                    if let Some(how) = self.in_the_way(&step.path, &removed) {
                        step.how = how.to_string();
                    }
                }
                step
            })
            .collect();
        Ok(Some((now, steps)))
    }

    /// `_in_the_way` (`snapshots._Store._in_the_way`, #1025/#1033): what `path` is to a file coming back there.
    ///
    /// `"conflict"` for an empty folder, which an overwrite loses nothing by deleting; `"blocked"` when it is, or
    /// holds, a file that is not among those being removed anyway: the files a forced overwrite puts back are those
    /// of the tree, and these are not in it under that path.
    fn in_the_way(&self, path: &str, removed: &[PathBuf]) -> Option<&'static str> {
        let target = self.workdir.join(path);
        let target_meta = fs::symlink_metadata(&target).ok()?;
        if freehand_core::safepath::check_within(&self.workdir, &target, false).is_err() {
            // A link on the way: the restore refuses that itself, and says so.
            return Some("conflict");
        }
        let mut found = Vec::new();
        if target_meta.is_dir() && !freehand_core::safepath::is_link(&target_meta) {
            let mut stack = vec![target];
            while let Some(folder) = stack.pop() {
                let Ok(entries) = fs::read_dir(&folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let child = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&child) else {
                        continue;
                    };
                    // Do not follow links: a link is an entry of its own, not what it points at.
                    if meta.is_dir() && !freehand_core::safepath::is_link(&meta) {
                        stack.push(child);
                    } else {
                        found.push(child);
                    }
                }
            }
            if found.is_empty() {
                return Some("conflict");
            }
        } else {
            found.push(target);
        }
        let going: BTreeSet<String> = removed.iter().filter_map(|path| file_id(path)).collect();
        // By file identity, so that undoing a rename in case only, where case is ignored, is not a conflict.
        let blocked = found
            .iter()
            .filter_map(|path| file_id(path))
            .any(|identity| !going.contains(&identity));
        blocked.then_some("blocked")
    }
}
