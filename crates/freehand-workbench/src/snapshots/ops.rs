//! `impl Store` — tree/blob access, merge, apply plan, end capture, diff and attribution.

use super::*;

impl Store {
    /// A git call whose stdout is bytes (0.1.4 `_blob`): `cat-file blob` must not be round-tripped through UTF-8.
    pub(super) fn git_bytes(&self, args: &[String], check: bool) -> Result<Vec<u8>, ExtrasError> {
        fs::create_dir_all(&self.dir)?;
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("core.quotePath=false")
            .arg(format!("--git-dir={}", self.dir.display()))
            .arg(format!("--work-tree={}", self.workdir.display()))
            .arg("-c")
            .arg("user.name=freehand")
            .arg("-c")
            .arg("user.email=freehand@localhost")
            .arg("-c")
            .arg("commit.gpgsign=false");
        for arg in args {
            command.arg(arg);
        }
        command
            .current_dir(&self.workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        let (code, out, err) = run_raw(command, Duration::from_secs(TIMEOUT_S))?;
        if check && code != Some(0) {
            return Err(ExtrasError::Git(take_chars(String::from_utf8_lossy(&err).trim(), 500)));
        }
        Ok(out)
    }

    /// `_tree` (`snapshots.Snapshots._tree`): path -> (mode, oid) for those of *paths* the commit has.
    pub(super) fn tree(
        &self,
        commit: &str,
        paths: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, (String, String)>, ExtrasError> {
        let wanted: Vec<String> = paths.iter().cloned().collect();
        let mut found = BTreeMap::new();
        let command: Vec<String> = vec![
            "ls-tree".into(),
            "-r".into(),
            "-z".into(),
            "--full-tree".into(),
            commit.into(),
            "--".into(),
        ];
        for args in self.batches(&command, &wanted)? {
            let out = self.git(&args, true)?;
            for row in out.split(0 as char) {
                let Some((meta, path)) = row.split_once(char::from(9)) else {
                    continue;
                };
                let parts: Vec<&str> = meta.split(' ').collect();
                if parts.len() < 3 {
                    continue;
                }
                found.insert(path.to_string(), (parts[0].to_string(), parts[2].to_string()));
            }
        }
        Ok(found)
    }

    pub(super) fn blob(&self, oid: &str) -> Result<Vec<u8>, ExtrasError> {
        self.git_bytes(&["cat-file".into(), "blob".into(), oid.to_string()], true)
    }

    /// `_text`: the bytes of a version when lines can be merged; absent, binary, a link or a submodule give `None`.
    pub(super) fn version_text(&self, version: &Option<Version>) -> Result<Option<Vec<u8>>, ExtrasError> {
        match version {
            None => Ok(None),
            Some(Version::Object(mode, oid)) if mode == "100644" || mode == "100755" => {
                let data = self.blob(oid)?;
                Ok((!data.contains(&0)).then_some(data))
            }
            Some(Version::Object(_, _)) => Ok(None),
            Some(Version::Bytes(data)) => Ok((!data.contains(&0)).then(|| data.clone())),
        }
    }

    /// `_merge` (`snapshots.Snapshots._merge`): *ours* with base->theirs applied, or `None` when they overlap.
    pub(super) fn merge_text(
        &self,
        ours: &Option<Version>,
        base: &Option<Version>,
        theirs: &Option<Version>,
    ) -> Result<Option<Vec<u8>>, ExtrasError> {
        let (Some(ours), Some(base), Some(theirs)) = (
            self.version_text(ours)?,
            self.version_text(base)?,
            self.version_text(theirs)?,
        ) else {
            return Ok(None);
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "freehand-merge-{}-{}-{nanos}",
            std::process::id(),
            NEXT_MERGE.fetch_add(1, Ordering::SeqCst)
        ));
        // Exclusive create with an unpredictable name (X E14): a predictable directory in a shared temp could be
        // pre-created (or planted as a symlink) by another user and redirect the three writes.
        fs::create_dir(&dir)?;
        let names = ["current", "turn-end", "turn-start"];
        for (name, data) in names.iter().zip([&ours, &base, &theirs]) {
            fs::write(dir.join(name), data)?;
        }
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("merge-file")
            .arg("-p")
            .arg(dir.join("current"))
            .arg(dir.join("turn-end"))
            .arg(dir.join("turn-start"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let result = run_raw(command, Duration::from_secs(TIMEOUT_S));
        let _ = fs::remove_dir_all(&dir);
        match result {
            Ok((Some(0), out, _)) => Ok(Some(out)),
            _ => Ok(None),
        }
    }

    /// `_apply` (`snapshots.Snapshots._apply`): write the plan, refusing overlaps unless `force`.
    pub(super) fn apply_plan(&self, now: &str, steps: &[Step], force: bool) -> Result<Vec<Change>, ExtrasError> {
        // Blocked paths are refused whether or not the person forced the rewind (#1033): what is in the way is not
        // the turn's work, and putting the file back would delete it.
        let blocked: Vec<String> = steps
            .iter()
            .filter(|step| step.how == "blocked")
            .map(|step| step.path.clone())
            .collect();
        if !blocked.is_empty() {
            return Err(ExtrasError::Blocked(blocked));
        }
        let conflicts: Vec<String> = steps
            .iter()
            .filter(|step| step.how == "conflict")
            .map(|step| step.path.clone())
            .collect();
        if !conflicts.is_empty() && !force {
            return Err(ExtrasError::Conflict(conflicts));
        }
        let paths: BTreeSet<String> = steps.iter().map(|step| step.path.clone()).collect();
        let current = self.tree(now, &paths)?;
        let changes: Vec<Change> = steps
            .iter()
            .map(|step| Change {
                status: if !current.contains_key(&step.path) {
                    "D"
                } else if step.result.is_none() {
                    "A"
                } else {
                    "M"
                }
                .to_string(),
                path: step.path.clone(),
            })
            .collect();
        // `snapshots.Snapshots.preview_restore_to`: a directory replacement must not erase a nested repository's files/history.
        self.check_restore(&changes)?;
        let mut checkouts: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for step in steps {
            if step.result.is_some() && !matches!(step.result, Some(Version::Bytes(_))) {
                checkouts
                    .entry(step.source.clone())
                    .or_default()
                    .push(step.path.clone());
            }
        }
        // Every batch is validated before the first deletion (`snapshots._Store._checkout_plan`): a path too long
        // for Git on Windows must not leave the rewind half done.
        let plan = self.checkout_plan(&checkouts)?;
        for step in steps {
            let target = self.workdir.join(&step.path);
            match &step.result {
                None => {
                    self.remove(&step.path)?;
                }
                Some(Version::Bytes(data)) => {
                    self.clear_dir(&step.path)?;
                    freehand_core::safepath::write_bytes(&self.workdir, &target, data)?;
                }
                Some(Version::Object(_, _)) => {
                    self.clear_dir(&step.path)?;
                }
            }
        }
        for args in plan {
            self.git(&args, true)?;
        }
        *self.overwritten.lock().unwrap_or_else(|e| e.into_inner()) = if conflicts.is_empty() {
            None
        } else {
            Some((now.to_string(), conflicts))
        };
        Ok(changes)
    }

    /// `_capture_end` (`snapshots.Snapshots._capture_end`, 0.2.1): the closing diff of a pending turn shares its
    /// byte budget; a later diff of an already completed turn is independent. A budget failure drops the half
    /// recorded turn so legacy recovery cannot see it without an authorship check.
    pub(super) fn capture_end(&self, commit: &str) -> Result<String, ExtrasError> {
        let entries = self.entries()?;
        let pending = entries
            .iter()
            .find(|entry| entry.commit == commit && entry.end.is_none())
            .cloned();
        let Some(pending) = pending else {
            return self.commit_message("now", false, None);
        };
        let remaining = limits::max_turn_bytes().saturating_sub(pending.bytes.unwrap_or(0));
        set_worker_remaining(Some(remaining));
        let outcome = self.commit_message("now", false, None);
        set_worker_remaining(None);
        match outcome {
            Ok(to) => Ok(to),
            Err(ExtrasError::Limit(message)) => {
                let _ = self.forget(commit);
                *self.disabled.lock().unwrap_or_else(|error| error.into_inner()) =
                    Some(format!("undo is off until the next checkpoint succeeds: {message}"));
                Err(ExtrasError::Limit(message))
            }
            Err(error) => Err(error),
        }
    }

    /// `diff` (`snapshots.Snapshots.diff`) without the lock, so the callers that already hold it can use it.
    pub(super) fn diff_report(
        &self,
        commit: &str,
        to: Option<&str>,
        max_chars: usize,
        path: &str,
    ) -> Result<Value, ExtrasError> {
        let mut spec: Vec<String> = if path.is_empty() {
            Vec::new()
        } else {
            // A literal pathspec: the path is data, never a glob or magic prefix chosen by the page.
            vec!["--".into(), format!(":(literal){path}")]
        };
        let to = match to {
            Some(to) => to.to_string(),
            None => self.capture_end(commit)?,
        };
        let mut status_args = vec![
            "diff".into(),
            "--name-status".into(),
            "--no-renames".into(),
            "-z".into(),
            commit.to_string(),
            to.clone(),
        ];
        status_args.extend(spec.iter().cloned());
        let status_out = self.git(&status_args, true)?;
        let mut status: BTreeMap<String, String> = BTreeMap::new();
        for change in pairs(&status_out) {
            status.insert(change.path, change.status);
        }
        let mut excluded: Vec<String> = Vec::new();
        for (path, kind) in &status {
            if self.omitted_change(kind, path, commit, &to)? {
                excluded.push(path.clone());
            }
        }
        if !excluded.is_empty() {
            if spec.is_empty() {
                spec.push("--".into());
            }
            for omitted in &excluded {
                spec.push(format!(":(exclude,literal){omitted}"));
            }
            for omitted in &excluded {
                status.remove(omitted);
            }
        }
        // Git Bash often writes LF into a CRLF checkout. Show the edited lines, not a rewrite of the file (#985);
        // if ignoring CR would hide a changed file entirely, keep the exact diff instead.
        let mut options: Vec<String> = Vec::new();
        let mut numstat = String::new();
        for candidate in [vec!["--ignore-cr-at-eol".to_string()], Vec::new()] {
            let mut args = vec!["diff".into(), "--numstat".into(), "--no-renames".into(), "-z".into()];
            args.extend(candidate.iter().cloned());
            args.push(commit.to_string());
            args.push(to.clone());
            args.extend(spec.iter().cloned());
            numstat = self.git(&args, true)?;
            options = candidate;
            if numstat.matches('\0').count() == status.len() {
                break;
            }
        }
        let mut files = Vec::new();
        for row in numstat.split('\0').filter(|row| !row.is_empty()) {
            let (added, rest) = row.split_once('\t').unwrap_or((row, ""));
            let (deleted, path) = rest.split_once('\t').unwrap_or((rest, ""));
            if path.is_empty() {
                continue;
            }
            files.push(json!({
                "path": path,
                "status": status.get(path).cloned().unwrap_or_else(|| "M".to_string()),
                "binary": added == "-",
                "added": added.parse::<u64>().unwrap_or(0),
                "deleted": deleted.parse::<u64>().unwrap_or(0),
            }));
        }
        let patch = if max_chars == 0 {
            String::new()
        } else {
            let mut args = vec![
                "diff".into(),
                "--no-renames".into(),
                "--no-color".into(),
                "--no-ext-diff".into(),
                "--unified=3".into(),
            ];
            args.extend(options.iter().cloned());
            args.push(commit.to_string());
            args.push(to.clone());
            args.extend(spec.iter().cloned());
            self.git(&args, true)?
        };
        let cut = patch.chars().count() > max_chars;
        Ok(json!({
            "commit": commit,
            "to": to,
            "files": files,
            "patch": take_chars(&patch, max_chars),
            "cut": cut,
        }))
    }

    /// `safe_changes` (`snapshots.Snapshots._borrow_objects`, §1.8.1): **author attribution**, not a timestamp comparison.
    ///
    /// Returns `Ok(None)` when any entry has no `end` boundary (the caller decides what to say), and refuses with
    /// [`ExtrasError::Refused`] when another session's own checkpoint overlaps this turn in the same folder, or when
    /// a file this turn owned changed again afterwards.
    #[allow(dead_code)] // kept next to `changes`; the callers that need the filtered form are in the page
    pub(super) fn safe_changes(&self, entries: &[Checkpoint]) -> Result<Option<Vec<Change>>, ExtrasError> {
        if entries.is_empty() || entries.iter().any(|entry| entry.end.is_none()) {
            return Ok(None);
        }
        let first = &entries[0];
        let last = entries[entries.len() - 1].clone();
        let last_end_time = last.end_time.unwrap_or(f64::INFINITY);
        self.refuse_overlapping_sessions(entries, first.time, last_end_time)?;
        let mut owned: BTreeSet<String> = BTreeSet::new();
        for entry in entries {
            let end = entry.end.clone().unwrap_or_default();
            for change in pairs(&self.git(
                &[
                    "diff".into(),
                    "--name-status".into(),
                    "--no-renames".into(),
                    "-z".into(),
                    entry.commit.clone(),
                    end,
                ],
                true,
            )?) {
                owned.insert(change.path);
            }
        }
        let now = self.commit_message("before safe restore", false, None)?;
        let mut changed: BTreeSet<String> = BTreeSet::new();
        let last_end = last.end.clone().unwrap_or_default();
        for change in pairs(&self.git(
            &[
                "diff".into(),
                "--name-status".into(),
                "--no-renames".into(),
                "-z".into(),
                last_end,
                now.clone(),
            ],
            true,
        )?) {
            changed.insert(change.path);
        }
        let conflict: Vec<&String> = owned.intersection(&changed).collect();
        if !conflict.is_empty() {
            let listed = conflict
                .iter()
                .take(10)
                .map(|path| path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(ExtrasError::Refused(format!(
                "These files changed after this session's turn: {listed}. Nothing was restored. Review the current \
                 diff first."
            )));
        }
        let out = self.git(
            &[
                "diff".into(),
                "--name-status".into(),
                "--no-renames".into(),
                "-z".into(),
                first.commit.clone(),
                now,
            ],
            true,
        )?;
        Ok(Some(
            pairs(&out)
                .into_iter()
                .filter(|change| owned.contains(&change.path))
                .collect(),
        ))
    }

    /// Step 2-3 of §1.8.1: another session that **owns** its entry (`owner` equals its directory name), whose
    /// commit is not one of ours, and whose window overlaps ours, makes authorship ambiguous.
    ///
    /// An entry whose `owner` disagrees with its directory was not written by that session and is skipped — this is
    /// the part that is attribution rather than a timestamp comparison.
    pub(super) fn refuse_overlapping_sessions(
        &self,
        entries: &[Checkpoint],
        first_time: f64,
        last_end_time: f64,
    ) -> Result<(), ExtrasError> {
        let Some(root) = self.index.parent().and_then(|dir| dir.parent()) else {
            return Ok(());
        };
        let ours: BTreeSet<&str> = entries.iter().map(|entry| entry.commit.as_str()).collect();
        let mine = resolve(&self.workdir);
        let mut candidates = Vec::new();
        if let Ok(dir) = fs::read_dir(root) {
            for item in dir.flatten() {
                let index = item.path().join("snapshots.json");
                if index == self.index || !index.is_file() {
                    continue;
                }
                candidates.push(index);
            }
        }
        candidates.sort();
        for index in candidates {
            let others: Vec<Checkpoint> = freehand_core::fsutil::read_text(&index)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            let cfg = freehand_core::fsutil::read_text(index.parent().unwrap_or(Path::new(".")).join("config.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .unwrap_or(Value::Null);
            let same_folder = cfg
                .get("workdir")
                .and_then(Value::as_str)
                .map(|workdir| resolve(Path::new(workdir)))
                .unwrap_or_else(|| resolve(Path::new("/")))
                == mine;
            if !same_folder {
                continue;
            }
            let owner = index
                .parent()
                .and_then(|dir| dir.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for other in others {
                if other.owner != owner || ours.contains(other.commit.as_str()) {
                    continue;
                }
                let start = other.time;
                let end = other.end_time.unwrap_or(f64::INFINITY);
                if start < last_end_time && end > first_time {
                    return Err(ExtrasError::Refused(
                        "Another session overlapped this turn in the same folder. Authorship is ambiguous; review \
                         the diff and restore individual changes in Git, or use separate worktrees for parallel work."
                            .to_string(),
                    ));
                }
            }
        }
        Ok(())
    }
}
