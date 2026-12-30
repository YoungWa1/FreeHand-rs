//! `_stage` / `_stage_changes` / `_copy_bounded` (0.2.1): stage only changes, through a temporary staging folder,
//! so Git never reopens a growing download after its size was checked.

use std::fs;
use std::io::Read;

use rand::distributions::Alphanumeric;
use rand::Rng;

use super::limits;
use super::*;

/// A temporary `stage-*` folder under the private repository; removed when dropped, as `TemporaryDirectory` is.
struct StageDir {
    path: PathBuf,
}

impl StageDir {
    fn create(parent: &Path) -> std::io::Result<StageDir> {
        loop {
            let suffix: String = rand::thread_rng()
                .sample_iter(&Alphanumeric)
                .take(8)
                .map(char::from)
                .collect();
            let path = parent.join(format!("stage-{suffix}"));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(StageDir { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for StageDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Python's `text.split("\0")[:-1]`: one trailing-NUL-terminated list, dropping the last empty split.
fn split_nul(out: &str) -> Vec<String> {
    let mut parts: Vec<&str> = out.split('\0').collect();
    parts.pop();
    parts.into_iter().map(str::to_string).collect()
}

/// The private state folder is never staged: its path relative to the work tree, as POSIX text.
fn private_posix(private: &Path) -> String {
    let parts: Vec<String> = private
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            std::path::Component::CurDir => None,
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

impl Store {
    /// `_stage` (`snapshots._Store._stage`, 0.2.1): refuse when the disk cannot hold another turn, then stage.
    pub(super) fn stage(&self, warm: bool, paths: Option<&[String]>) -> Result<Vec<String>, ExtrasError> {
        let outcome = (|| -> Result<Vec<String>, ExtrasError> {
            fs::create_dir_all(&self.dir)?;
            let free = limits::free_bytes(&self.dir)?;
            let needed = limits::min_free_bytes().saturating_add(2u64.saturating_mul(limits::max_turn_bytes()));
            if free < needed {
                return Err(ExtrasError::Limit(limits::NOT_ENOUGH_DISK.to_string()));
            }
            self.stage_changes(warm, paths)
        })();
        match outcome {
            Err(ExtrasError::Io(error)) => Err(ExtrasError::Git(format!("Cannot prepare the file snapshot: {error}"))),
            other => other,
        }
    }

    fn stage_changes(&self, warm: bool, paths: Option<&[String]>) -> Result<Vec<String>, ExtrasError> {
        if !self.dir.join("HEAD").exists() {
            self.git(&["init".into(), "-q".into()], true)?;
            fs::create_dir_all(self.dir.join("info"))?;
            fs::write(
                self.dir.join("workdir"),
                format!("{}\n", resolve(&self.workdir).display()),
            )?;
            self.borrow_objects()?;
        }
        let attrs = self.dir.join("info").join("attributes");
        if !attrs.exists() {
            fs::create_dir_all(self.dir.join("info"))?;
            fs::write(&attrs, "* -text -crlf -filter -ident -working-tree-encoding\n")?;
        }
        let cached = self.dir.join("warm-index");
        let reuse = !warm && cached.is_file();
        let index = if warm { cached.clone() } else { self.dir.join("index") };
        let policy = self.dir.join("bounded-index");
        if !policy.exists() {
            self.upgrade_excludes()?;
        }
        if !reuse && !index.exists() {
            let _ = fs::remove_file(&policy);
            self.seed_from_project(warm)?;
        }
        let upgrade = !reuse && !policy.exists() && index.is_file();
        let scan_warm = reuse || warm;

        let mut remove: BTreeSet<String> = BTreeSet::new();
        let scanned = (|| -> Result<String, ExtrasError> {
            let mut scan: Vec<String> = vec![
                "ls-files".into(),
                "--modified".into(),
                "--others".into(),
                "--exclude-standard".into(),
                "-z".into(),
            ];
            let pending = match paths.filter(|paths| !paths.is_empty()) {
                Some(paths) if !(reuse || upgrade) => {
                    scan.extend(self.scope.iter().cloned());
                    if self.scope.is_empty() {
                        scan.push("--".into());
                    }
                    let literals: Vec<String> = paths.iter().map(|path| format!(":(literal){path}")).collect();
                    let mut collected = String::new();
                    for args in self.batches(&scan, &literals)? {
                        collected.push_str(&self.git(&args, true)?);
                    }
                    collected
                }
                _ => {
                    scan.extend(self.scope.iter().cloned());
                    self.git_full(&scan, true, scan_warm, None, None)?
                }
            };
            if let Some(private) = &self.private {
                // Older indexes and borrowed project trees can already contain these paths.
                let tracked = self.git_full(
                    &[
                        "ls-files".into(),
                        "--cached".into(),
                        "-z".into(),
                        "--".into(),
                        format!(":(literal){}", private_posix(private)),
                    ],
                    true,
                    scan_warm,
                    None,
                    None,
                )?;
                remove.extend(split_nul(&tracked));
            }
            if reuse || upgrade {
                let ignored = self.git_full(
                    &[
                        "ls-files".into(),
                        "--cached".into(),
                        "--ignored".into(),
                        "--exclude-standard".into(),
                        "-z".into(),
                    ],
                    true,
                    scan_warm,
                    None,
                    None,
                )?;
                remove.extend(split_nul(&ignored));
            }
            if reuse {
                fs::rename(&cached, &index).map_err(ExtrasError::Io)?;
            }
            Ok(pending)
        })();
        let pending = match scanned {
            Ok(pending) => pending,
            Err(error @ (ExtrasError::Git(_) | ExtrasError::Io(_))) if reuse => {
                let _ = error;
                let _ = fs::remove_file(&cached);
                self.check_expired()?;
                return self.stage_changes(warm, paths);
            }
            Err(error) => return Err(error),
        };

        let mut changes: Vec<String> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut add_change = |path: String| {
            if seen.insert(path.clone()) {
                changes.push(path);
            }
        };
        for path in split_nul(&pending) {
            add_change(path);
        }
        // Neither borrowed trees nor legacy indexes have passed our size and partial-download checks.
        if upgrade {
            let mut args: Vec<String> = vec!["ls-files".into(), "--cached".into(), "-z".into()];
            args.extend(self.scope.iter().cloned());
            for path in split_nul(&self.git_full(&args, true, warm, None, None)?) {
                if limits::is_download(&path) || limits::too_large(&self.workdir.join(&path))? {
                    add_change(path);
                }
            }
        }
        drop(add_change);

        let mut added: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        let mut links: Vec<(String, String)> = Vec::new();
        let max_turn = limits::max_turn_bytes();
        let mut remaining = worker_remaining().unwrap_or(max_turn);
        let scratch = StageDir::create(&self.dir)?;
        let root = resolve(&scratch.path);
        for name in changes {
            self.check_expired()?;
            let path = name.trim_end_matches('/');
            if remove.contains(path) {
                continue;
            }
            let source = self.workdir.join(path);
            let info = match fs::symlink_metadata(&source) {
                Ok(info) => info,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    remove.insert(path.to_string());
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if let Err(error) = freehand_core::safepath::check_within(&self.workdir, &source, false) {
                if error.kind() == std::io::ErrorKind::InvalidInput {
                    return Err(ExtrasError::Git(format!(
                        "Cannot snapshot {path}: reached through a link."
                    )));
                }
                return Err(error.into());
            }
            let target = match freehand_core::safepath::check_within(&root, &root.join(path), false) {
                Ok(target) => target,
                Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                    return Err(ExtrasError::Git(format!(
                        "Cannot snapshot {path}: reached through a link."
                    )));
                }
                Err(error) => return Err(error.into()),
            };
            let kind = info.file_type();
            if kind.is_dir() {
                if !source.join(".git").exists() {
                    remove.insert(path.to_string()); // A file was replaced by a folder.
                    continue;
                }
                // Resolve relative gitfiles in the real submodule, not in the staging folder.
                let head = self.nested_head(path);
                if !head.is_empty() {
                    links.push((path.to_string(), head));
                } else {
                    skipped.push(format!("{path}/"));
                    remove.insert(path.to_string());
                }
                continue;
            } else if kind.is_symlink() {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let link_target = fs::read_link(&source)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&link_target, &target)?;
                #[cfg(windows)]
                std::os::windows::fs::symlink_file(&link_target, &target)?;
            } else {
                match self.copy_bounded(&source, &target, &info, path, remaining)? {
                    Some(size) => remaining -= size,
                    None => {
                        remove.insert(path.to_string());
                        skipped.push(path.to_string());
                        continue;
                    }
                }
            }
            added.push(format!(":(literal){path}\0"));
        }
        if !remove.is_empty() {
            let stdin: String = remove.iter().map(|path| format!("{path}\0")).collect();
            self.git_full(
                &[
                    "update-index".into(),
                    "--force-remove".into(),
                    "-z".into(),
                    "--stdin".into(),
                ],
                true,
                warm,
                Some(&stdin),
                None,
            )?;
        }
        for (path, head) in &links {
            self.git_full(
                &[
                    "update-index".into(),
                    "--add".into(),
                    "--replace".into(),
                    "--cacheinfo".into(),
                    "160000".into(),
                    head.clone(),
                    path.clone(),
                ],
                true,
                warm,
                None,
                None,
            )?;
        }
        // Explicit paths: a new file arriving during the scan must not bypass the budget. Git may read
        // attributes from the index; snapshot bytes are not subject to project clean filters.
        if !added.is_empty() {
            let stdin: String = added.concat();
            self.git_full(
                &[
                    "add".into(),
                    "-f".into(),
                    "--pathspec-from-file=-".into(),
                    "--pathspec-file-nul".into(),
                ],
                true,
                warm,
                Some(&stdin),
                Some(&root),
            )?;
        }
        drop(scratch);
        if !warm && !policy.exists() {
            fs::File::create(&policy)?;
        }
        set_worker_bytes_read(max_turn - remaining);
        if let Some(private) = &self.private {
            skipped.push(format!("{}/", private_posix(private)));
        }
        Ok(skipped)
    }

    /// `_copy_bounded` (`snapshots._Store._copy_bounded`, 0.2.1): a bounded read, not a plain copy: a background writer
    /// can append between `lstat` and `open`, or during the read. `None` means the file is left out.
    fn copy_bounded(
        &self,
        source: &Path,
        target: &Path,
        info: &fs::Metadata,
        path: &str,
        remaining: u64,
    ) -> Result<Option<u64>, ExtrasError> {
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        if !info.file_type().is_file() || limits::is_download(&name) || info.len() > limits::max_file_bytes() {
            return Ok(None);
        }
        if info.len() > remaining {
            return Err(ExtrasError::Limit(limits::OVER_BUDGET.to_string()));
        }
        // Bounded read, not copyfile: a background writer can append between lstat and open, or during read.
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(source)?
        };
        #[cfg(not(unix))]
        let file = fs::File::open(source)?;
        let opened = file.metadata()?;
        if !opened.is_file() {
            return Ok(None);
        }
        let mut data = Vec::new();
        let expected = info.len();
        file.take(expected.saturating_add(1)).read_to_end(&mut data)?;
        if data.len() as u64 != expected {
            return Ok(None);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, &data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if info.mode() & 0o100 != 0 {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(target, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(Some(data.len() as u64))
    }

    /// `_upgrade_excludes` (`snapshots._Store._upgrade_excludes`, 0.2.1): old versions appended absolute patterns
    /// for files over 1 MiB. Keep the Git template prefix, built-in exclusions and any custom list we cannot identify
    /// as Freehand's.
    fn upgrade_excludes(&self) -> std::io::Result<()> {
        let path = self.dir.join("info").join("exclude");
        let base = format!("{}\n", ALWAYS_LEFT_OUT.join("\n"));
        let previous = if path.is_file() {
            freehand_core::fsutil::read_text(&path)?
        } else {
            String::new()
        };
        match previous.find(&base) {
            None => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut text = previous;
                text.push_str(&base);
                fs::write(&path, text)?;
            }
            Some(at) => {
                let tail = &previous[at + base.len()..];
                if !tail.is_empty() && tail.lines().all(|line| line.starts_with('/')) {
                    let prefix = &previous[..at];
                    fs::write(&path, format!("{prefix}{base}"))?;
                }
            }
        }
        Ok(())
    }

    /// `_seed_from_project` (`snapshots._Store._seed_from_project`, 0.2.1): borrow unchanged contents for free.
    /// `HEAD:./` is scoped to the opened subfolder, not its whole repo.
    fn seed_from_project(&self, warm: bool) -> Result<(), ExtrasError> {
        if !self.dir.join("objects").join("info").join("alternates").is_file() {
            return Ok(());
        }
        let Some(tree) = self.git_discover(&["rev-parse".into(), "--verify".into(), "-q".into(), "HEAD:./".into()])?
        else {
            return Ok(()); // No commit yet, or this folder is new.
        };
        let tree = tree.trim().to_string();
        self.git_full(&["read-tree".into(), tree], true, warm, None, None)?;
        Ok(())
    }

    /// `_nested_head` (`snapshots._Store._nested_head`, 0.2.1): the commit of the nested repository at *path*, or `""`.
    fn nested_head(&self, path: &str) -> String {
        let folder = self.workdir.join(path);
        match self.git_discover_in(
            &folder,
            &["rev-parse".into(), "--verify".into(), "-q".into(), "HEAD".into()],
        ) {
            Ok(Some(out)) => out.trim().to_string(),
            _ => String::new(),
        }
    }
}
