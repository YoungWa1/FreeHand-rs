//! `impl Store` — construction, locking, git calls and the restore state machine.

use super::*;

impl Store {
    /// Why snapshots are off, if they are (`snapshots.store_for`).
    pub fn disabled_reason(&self) -> Option<String> {
        self.disabled.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The commit the last checkpoint made, if any.
    pub fn last_commit(&self) -> Option<String> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// `snapshots.disabled = SKIPPED` (`snapshots.CheckpointGate.wait`): the first command waited longer than
    /// [`TOOL_WAIT_S`] for the snapshot, so the file changes of this turn cannot be undone.
    pub fn skip_undo(&self) {
        *self.disabled.lock().unwrap_or_else(|error| error.into_inner()) = Some(SKIPPED.to_string());
    }
    /// The checkpoints this session recorded (`snapshots.Snapshots._check_restore.unreadable`): an unreadable index is an empty one.
    pub fn entries(&self) -> Result<Vec<Checkpoint>, ExtrasError> {
        let text = match freehand_core::fsutil::read_text(&self.index) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        match serde_json::from_str::<Vec<Checkpoint>>(&text) {
            Ok(entries) => Ok(retained(entries)),
            Err(_) => {
                // Keep the unreadable list before treating it as empty (X E2): the next save would otherwise
                // silently replace every checkpoint in it.
                let backup = self.index.with_extension("json.corrupt");
                let _ = fs::remove_file(&backup);
                let _ = fs::rename(&self.index, &backup);
                Ok(Vec::new())
            }
        }
    }
    /// Lets tests shorten how long [`Store::guard`] waits for the cross-process lock.
    #[doc(hidden)]
    pub fn with_lock_wait(mut self, wait: Duration) -> Self {
        self.lock_wait = wait;
        self
    }
    /// One git call at a time for this repository: the process-wide mutex, then the OS-level lock.
    ///
    /// The file lock waits as long as a git call may take (`TIMEOUT_S`, or [`Store::lock_wait`] in tests). It is
    /// **fail-closed**: when the repository exists and the lock cannot be taken — another process holds it, or the
    /// OS refuses to open it — this returns [`ExtrasError::Refused`] and the caller must not touch the repository
    /// unlocked. Only a store with no repository yet (`self.dir` absent, e.g. a disabled home/root workdir) skips
    /// the lock: there is nothing on disk to guard, and creating one there is refused elsewhere.
    pub(super) fn guard(&self) -> Result<Guard<'_>, ExtrasError> {
        let process = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        // A disabled store has no repository yet and must not create one (`snapshots.TIMEOUT_S`: a home/root workdir
        // is refused before any git runs), so the lock file only appears beside a repository that already exists.
        // The first checkpoint creates both under the process-wide mutex, which is enough while nothing is on disk.
        let file = if self.dir.is_dir() {
            Some(
                freehand_core::lock::acquire_ordered(
                    freehand_core::lock::LockKind::Home,
                    &self.dir.join("freehand.lock"),
                    freehand_core::lock::LockTimeouts {
                        wait: self.lock_wait,
                        ..freehand_core::lock::DEFAULT_TIMEOUTS
                    },
                )
                .map_err(|error| {
                    ExtrasError::Refused(format!(
                        "another process holds the snapshot lock for {}: {error}",
                        self.dir.display()
                    ))
                })?,
            )
        } else {
            None
        };
        Ok(Guard {
            _process: process,
            _file: file,
        })
    }
    pub(super) fn owner(&self) -> String {
        self.index
            .parent()
            .and_then(|dir| dir.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
    /// `_save` (`snapshots.Snapshots.entries`): `json.dumps(entries, indent=1) + "\n"`, keys in insertion order.
    pub(super) fn save(&self, entries: &[Checkpoint]) -> Result<(), ExtrasError> {
        if let Some(parent) = self.index.parent() {
            fs::create_dir_all(parent)?;
        }
        // Atomic replace (X E2): a crash during the rewrite must leave the previous checkpoint list, not half a file.
        let keep = &entries[entries.len().saturating_sub(MAX_CHECKPOINTS)..];
        freehand_core::fsutil::write_atomic_unique(&self.index, render_entries(keep).as_bytes())?;
        Ok(())
    }
    /// `has_checkpoint` (`snapshots.Snapshots.has_checkpoint`): whether *commit* is still one of this session's
    /// checkpoints (an undo drops it).
    pub fn has_checkpoint(&self, commit: &str) -> Result<bool, ExtrasError> {
        Ok(self.entries()?.iter().any(|entry| entry.commit == commit))
    }
    /// `_checkpoint_index` (`snapshots.Snapshots._checkpoint_index`): where *commit* sits in this session's
    /// checkpoints, or the refusal that says only the conversation can go back.
    ///
    /// The message record can outlive the checkpoint after an undo. Treating an unknown commit as "restore
    /// everything since it" would bypass the conflict check and overwrite later edits.
    pub(super) fn checkpoint_index(&self, commit: &str, entries: &[Checkpoint]) -> Result<usize, ExtrasError> {
        entries.iter().position(|entry| entry.commit == commit).ok_or_else(|| {
            ExtrasError::Git(
                "That file checkpoint is no longer in this session; only the conversation can go back.".to_string(),
            )
        })
    }

    /// `drop` (`snapshots.Snapshots.drop`): forget one checkpoint this session no longer has. The caller holds the
    /// repository lock, so a checkpoint another process adds meanwhile is not lost.
    pub(super) fn forget(&self, commit: &str) -> Result<bool, ExtrasError> {
        let entries = self.entries()?;
        let kept: Vec<Checkpoint> = entries.iter().filter(|entry| entry.commit != commit).cloned().collect();
        if kept.len() == entries.len() {
            return Ok(false);
        }
        self.save(&kept)?;
        Ok(true)
    }

    /// `_command` (`snapshots._Store._command`): the fixed trailers every git call carries, then `args`.
    ///
    /// `core.autocrlf=false` keeps the snapshot blobs at the original bytes, whatever Git for Windows' global
    /// checkout preference is: a snapshot that normalised line endings would make `/undo` write those back.
    pub(super) fn git_command(&self, args: &[String]) -> Vec<String> {
        self.git_argv(args, None)
    }

    /// `_git(..., staging=…)` (0.2.1): an extra `--work-tree=<staging>` before `args` (`git add` run against the
    /// staging folder, so the real work tree is never read after the size check).
    pub(super) fn git_argv(&self, args: &[String], staging: Option<&Path>) -> Vec<String> {
        let mut argv: Vec<String> = vec![
            "git".into(),
            "-c".into(),
            "core.fsmonitor=false".into(),
            "-c".into(),
            "core.quotePath=false".into(),
            "-c".into(),
            "core.autocrlf=false".into(),
            format!("--git-dir={}", self.dir.display()),
            format!("--work-tree={}", self.workdir.display()),
            "-c".into(),
            "user.name=freehand".into(),
            "-c".into(),
            "user.email=freehand@localhost".into(),
            "-c".into(),
            "commit.gpgsign=false".into(),
        ];
        if let Some(staging) = staging {
            argv.push(format!("--work-tree={}", staging.display()));
        }
        argv.extend(args.iter().cloned());
        argv
    }

    /// `_batches` (`snapshots._Store._batches`): one command per batch of paths that fits a Windows command line.
    ///
    /// A path too long for Git on Windows is the error the page shows, not a silent whole-folder operation.
    pub(super) fn batches(&self, command: &[String], paths: &[String]) -> Result<Vec<Vec<String>>, ExtrasError> {
        let prefix = self.git_command(command);
        Ok(gitpaths::batches(&prefix, paths)
            .map_err(|too_long| ExtrasError::Git(too_long.to_string()))?
            .into_iter()
            .map(|group| {
                let mut argv = command.to_vec();
                argv.extend(group);
                argv
            })
            .collect())
    }

    /// `_git` (`snapshots.Snapshots._git`): the same trailers, the same 30 s budget, the same error text.
    pub(super) fn git(&self, args: &[String], check: bool) -> Result<String, ExtrasError> {
        self.git_full(args, check, false, None, None)
    }

    /// `_git` (`snapshots._Store._git`, 0.2.1): `warm` targets `warm-index`, `stdin` feeds the command and `staging`
    /// adds `--work-tree` and the working folder.
    pub(super) fn git_full(
        &self,
        args: &[String],
        check: bool,
        warm: bool,
        stdin: Option<&str>,
        staging: Option<&Path>,
    ) -> Result<String, ExtrasError> {
        // `_check_expired` runs under the repository lock, before the process is started: a turn whose snapshot
        // wait ran out must not keep hashing the folder.
        self.check_expired()?;
        // `_locked` creates the repository directory before every call (`snapshots.Snapshots._git`).
        fs::create_dir_all(&self.dir)?;
        let argv = self.git_argv(args, staging);
        let mut command = Command::new(&argv[0]);
        freehand_core::win::hide_console(&mut command);
        for arg in &argv[1..] {
            command.arg(arg);
        }
        command
            .current_dir(staging.unwrap_or(&self.workdir))
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // `snapshots.ignores_case`: every `GIT_*` variable is dropped so a caller's environment cannot retarget the repo.
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        if warm {
            command.env("GIT_INDEX_FILE", resolve(&self.dir).join("warm-index"));
        }
        let (code, stdout, stderr) = run_with_input(command, Duration::from_secs(TIMEOUT_S), stdin.map(str::as_bytes))?;
        let out = GitRun {
            code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        };
        if check && out.code != Some(0) {
            // `(out.stderr or out.stdout).strip()[:500]` — empty only, whitespace is not empty.
            let text = if out.stderr.is_empty() {
                &out.stdout
            } else {
                &out.stderr
            };
            return Err(ExtrasError::Git(take_chars(text.trim(), 500)));
        }
        Ok(out.stdout)
    }

    /// A git call run in the folder itself, without `--git-dir` (`snapshots.Snapshots._locked`).
    pub(super) fn git_discover(&self, args: &[String]) -> Result<Option<String>, ExtrasError> {
        self.git_discover_in(&self.workdir, args)
    }

    /// [`Store::git_discover`] in another folder (`snapshots._Store._nested_head`).
    pub(super) fn git_discover_in(&self, folder: &Path, args: &[String]) -> Result<Option<String>, ExtrasError> {
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("core.quotePath=false");
        for arg in args {
            command.arg(arg);
        }
        command
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        let out = run(command, Duration::from_secs(TIMEOUT_S))?;
        Ok((out.code == Some(0)).then_some(out.stdout))
    }

    /// `_commit` (`snapshots.Snapshots._commit`, 0.2.1): stage the changes, list what was left out in the message
    /// when asked or when something was skipped, then write a tree and an independent commit reference.
    ///
    /// A parent would pin every earlier turn in this folder, including other sessions' expired history, and two
    /// identical turns within one second must still get distinct ids; the commit is pinned only by
    /// `refs/freehand/<commit>`.
    pub(super) fn commit_message(
        &self,
        message: &str,
        list_left_out: bool,
        paths: Option<&[String]>,
    ) -> Result<String, ExtrasError> {
        let skipped = self.stage(false, paths.filter(|paths| !paths.is_empty()))?;
        let mut message = message.to_string();
        if list_left_out || !skipped.is_empty() {
            let mut omitted = if list_left_out { self.ignored()? } else { Vec::new() };
            omitted.extend(skipped);
            let list = Value::Array(omitted.into_iter().map(Value::String).collect());
            message.push_str(&format!("\n\n{LEFT_OUT}{}", crate::export::py_json_dumps(&list)));
        }
        let tree = self.git(&["write-tree".into()], true)?;
        let tree = tree.trim().to_string();
        let name = random_hex(16);
        let stdin = format!("{name} {message}\n");
        let commit = self.git_full(&["commit-tree".into(), tree], true, false, Some(&stdin), None)?;
        let commit = commit.trim().to_string();
        self.git(
            &["update-ref".into(), format!("refs/freehand/{commit}"), commit.clone()],
            true,
        )?;
        Ok(commit)
    }

    /// `_borrow_objects` (`snapshots.Snapshots._borrow_objects`): read the project's objects instead of storing a second copy.
    ///
    /// Only the path is written, into *our* `objects/info/alternates`; the project's repository, index and branches
    /// are never touched. A folder that is not a git repository simply gets no alternates.
    pub(super) fn borrow_objects(&self) -> Result<(), ExtrasError> {
        let common = match self.git_discover(&["rev-parse".into(), "--git-common-dir".into()]) {
            Ok(Some(out)) => out,
            _ => return Ok(()),
        };
        let common = common.trim();
        if common.is_empty() {
            return Ok(());
        }
        let base = if Path::new(common).is_absolute() {
            PathBuf::from(common)
        } else {
            self.workdir.join(common)
        };
        let objects = resolve(&base).join("objects");
        if objects.is_dir() && resolve(&objects) != resolve(&self.dir.join("objects")) {
            fs::create_dir_all(self.dir.join("objects").join("info"))?;
            fs::write(
                self.dir.join("objects").join("info").join("alternates"),
                format!("{}\n", objects.display()),
            )?;
        }
        Ok(())
    }

    /// `_check_expired` (`snapshots._Store._check_expired`, #1056): a cancelled turn's next git call stops here.
    pub(super) fn check_expired(&self) -> Result<(), ExtrasError> {
        if gate_expired() {
            return Err(ExtrasError::Git(SKIPPED.to_string()));
        }
        Ok(())
    }

    /// `_remove` (`snapshots.Snapshots._remove`): remove a path a turn added, without following a link, and prune
    /// the empty parents it leaves behind.
    pub(super) fn remove(&self, path: &str) -> Result<(), ExtrasError> {
        let target = self.workdir.join(path);
        freehand_core::safepath::remove(&self.workdir, &target)?;
        let mut parent = target.parent().map(Path::to_path_buf);
        while let Some(dir) = parent {
            if dir == self.workdir || is_link_path(&dir) || !dir.is_dir() || dir_has_entries(&dir) {
                break;
            }
            let up = dir.parent().map(Path::to_path_buf);
            fs::remove_dir(&dir)?;
            parent = up;
        }
        Ok(())
    }

    /// `_clear_dir` (`snapshots.Snapshots._clear_dir`): remove a directory in place of a file a restore will check out.
    pub(super) fn clear_dir(&self, path: &str) -> Result<(), ExtrasError> {
        let target = self.workdir.join(path);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.is_dir() && !freehand_core::safepath::is_link(&meta) {
                freehand_core::safepath::remove(&self.workdir, &target)?;
            }
        }
        Ok(())
    }

    /// `_restore` (`snapshots._Store._restore`): delete what the turn added, check out what it overwrote.
    ///
    /// `changes` given is a *selected* restore (the files of one path, or the recovery record of a single-file
    /// restore). A folder in the way of a file coming back, or a file that is not in the snapshot where the
    /// snapshot says one was, is refused rather than removed (#986/#1005): the children of a folder are not part
    /// of a single-file restore, and it would delete them.
    pub(super) fn restore(&self, commit: &str, changes: Option<Vec<Change>>) -> Result<Vec<Change>, ExtrasError> {
        let selected = changes.is_some();
        let changes = match changes {
            Some(changes) => changes,
            None => self.changes_since(commit)?,
        };
        self.check_restore(&changes)?;
        if selected {
            for change in &changes {
                let target = self.workdir.join(&change.path);
                let folder = fs::symlink_metadata(&target)
                    .map(|meta| meta.is_dir() && !freehand_core::safepath::is_link(&meta))
                    .unwrap_or(false);
                if folder {
                    return Err(ExtrasError::Refused(format!(
                        "Cannot restore {}: a folder is in the way. No files were changed.",
                        change.path
                    )));
                }
                if change.status == "D" && fs::symlink_metadata(&target).is_ok() {
                    return Err(ExtrasError::Refused(format!(
                        "Cannot restore {}: the current file is not in the snapshot.",
                        change.path
                    )));
                }
            }
        }
        let mut sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
        sources.insert(
            commit.to_string(),
            changes
                .iter()
                .filter(|change| change.status != "A")
                .map(|change| change.path.clone())
                .collect(),
        );
        let plan = self.checkout_plan(&sources)?;
        for change in &changes {
            if change.status == "A" {
                self.remove(&change.path)?;
            } else if !selected {
                self.clear_dir(&change.path)?;
            }
        }
        for args in plan {
            self.git(&args, true)?;
        }
        Ok(changes)
    }

    /// `_checkout_plan` (`snapshots._Store._checkout_plan`): every `git checkout` a restore will run, measured
    /// before the first deletion, including the longer `:(literal)` form of each path.
    pub(super) fn checkout_plan(
        &self,
        sources: &BTreeMap<String, Vec<String>>,
    ) -> Result<Vec<Vec<String>>, ExtrasError> {
        let mut plan = Vec::new();
        for (source, paths) in sources {
            let literal: Vec<String> = paths.iter().map(|path| format!(":(literal){path}")).collect();
            let command = vec!["checkout".to_string(), source.clone(), "--".to_string()];
            plan.extend(self.batches(&command, &literal)?);
        }
        Ok(plan)
    }

    /// `_check_restore` (`snapshots.Snapshots._check_restore`): a directory the restore would remove must not contain a `.git`
    /// entry. A nested repository is not in the checkpoint (only its gitlink is), so erasing it would lose files and
    /// history the checkpoint cannot give back.
    pub(super) fn check_restore(&self, changes: &[Change]) -> Result<(), ExtrasError> {
        fn refused(message: String) -> ExtrasError {
            ExtrasError::Refused(message)
        }
        fn check(dir: &Path, workdir: &Path) -> Result<(), ExtrasError> {
            match fs::symlink_metadata(dir.join(".git")) {
                Ok(_) => {
                    let relative = dir
                        .strip_prefix(workdir)
                        .map(|path| path.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
                        .unwrap_or_else(|_| dir.display().to_string());
                    Err(refused(format!(
                        "Cannot restore files: nested Git repository at {relative}. The checkpoint does not contain its files or history. No files were changed; checkpoints were kept. Restore other files individually or use Git for this repository."
                    )))
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    Ok(())
                }
                Err(error) => Err(refused(format!(
                    "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                ))),
            }
        }
        let mut checked: BTreeSet<PathBuf> = BTreeSet::new();
        let too_large = |path: &Path| -> Result<bool, ExtrasError> {
            limits::too_large(path).map_err(|error| {
                refused(format!(
                    "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                ))
            })
        };
        for change in changes {
            let target = self.workdir.join(&change.path);
            if let Some(private) = &self.private {
                let path = Path::new(&change.path);
                if path.starts_with(private) || private.starts_with(path) {
                    return Err(ExtrasError::Blocked(vec![change.path.clone()]));
                }
            }
            // Every path is checked before anything changes: a link on the way would carry the restore out of the
            // working folder, so the whole restore is refused rather than done in part.
            if freehand_core::safepath::check_within(&self.workdir, &target, false).is_err() {
                return Err(refused(format!(
                    "Cannot restore files: {} is reached through a link or lies outside {}. No files were changed; checkpoints were kept.",
                    change.path,
                    self.workdir.display()
                )));
            }
            let target_name = target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if too_large(&target)? || (limits::is_download(&target_name) && target.is_file()) {
                return Err(ExtrasError::Blocked(vec![change.path.clone()]));
            }
            for parent in target.as_path().ancestors().skip(1) {
                if parent == self.workdir || !checked.insert(parent.to_path_buf()) {
                    break;
                }
                check(parent, &self.workdir)?;
            }
            let target_is_dir = fs::symlink_metadata(&target)
                .map(|meta| meta.is_dir() && !freehand_core::safepath::is_link(&meta))
                .unwrap_or(false);
            if target_is_dir {
                let mut stack = vec![target];
                while let Some(directory) = stack.pop() {
                    check(&directory, &self.workdir)?;
                    let entries = fs::read_dir(&directory).map_err(|error| {
                        refused(format!(
                            "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                        ))
                    })?;
                    for entry in entries {
                        let entry = entry.map_err(|error| {
                            refused(format!(
                                "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                            ))
                        })?;
                        let kind = entry.file_type().map_err(|error| {
                            refused(format!(
                                "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                            ))
                        })?;
                        // Do not follow links: removing a link does not remove the repository it points to.
                        // A Windows junction is a directory entry too, so the test is on the reparse point
                        // (`snapshots._Store._check_restore`, 0.2.0), not on the file type alone.
                        let linked = entry
                            .path()
                            .symlink_metadata()
                            .map(|meta| freehand_core::safepath::is_link(&meta))
                            .unwrap_or(kind.is_symlink());
                        if kind.is_dir() && !linked {
                            stack.push(entry.path());
                        } else if linked && entry.path().is_dir() {
                            // A link to a folder is listed among the folder's directories, which os.walk does not
                            // descend into on its own; it is not one of the files the restore would lose.
                        } else if !kind.is_dir() {
                            let name = entry.file_name().to_string_lossy().into_owned();
                            if limits::is_download(&name) || too_large(&entry.path())? {
                                return Err(ExtrasError::Blocked(vec![change.path.clone()]));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `changes_since` (`snapshots.Snapshots.changes_since`): `(status, path)` between `commit` and the files now.
    pub(super) fn changes_since(&self, commit: &str) -> Result<Vec<Change>, ExtrasError> {
        self.changes_since_at(commit, None)
    }

    /// `changes_since(commit, now)` (0.2.0): the same against a snapshot the caller already took, so that what the
    /// restore checked is exactly what it changes.
    pub(super) fn changes_since_at(&self, commit: &str, now: Option<&str>) -> Result<Vec<Change>, ExtrasError> {
        let now = match now {
            Some(now) => now.to_string(),
            None => self.commit_message("now", false, None)?,
        };
        let out = self.git(
            &[
                "diff".into(),
                "--name-status".into(),
                "--no-renames".into(),
                "-z".into(),
                commit.to_string(),
                now.clone(),
            ],
            true,
        )?;
        let mut changes = Vec::new();
        for change in pairs(&out) {
            if !self.omitted_change(&change.status, &change.path, commit, &now)? {
                changes.push(change);
            }
        }
        Ok(changes)
    }
}
