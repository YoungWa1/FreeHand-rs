use super::*;

// ---------------------------------------------------------------------------------------------------------------
// Processes (`workbench.all_records`)

pub(super) fn timeout_error() -> ActionError {
    ActionError {
        status: 409,
        message: "The operation timed out. Check the terminal before trying it again.".to_string(),
        code: "workbench",
    }
}

pub(super) fn tail_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    text.chars().skip(count - limit).collect()
}

/// Read at most `limit` bytes from `reader`, keep draining so the child never blocks on a full pipe, and append a
/// marker when output was dropped (X E3).
pub(crate) fn read_bounded(mut reader: impl std::io::Read, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 65_536];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                if out.len() < limit {
                    let take = (limit - out.len()).min(read);
                    out.extend_from_slice(&chunk[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    if truncated {
        out.extend_from_slice(
            format!(
                "
…[output truncated at {limit} bytes]…
"
            )
            .as_bytes(),
        );
    }
    out
}

pub(super) fn head_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
/// `workbench.run`: no stdin, `GIT_*` filtered, timeout 409, stderr tail 4000.
pub fn run(cwd: &Path, argv: &[String], timeout: Duration) -> Result<String, ActionError> {
    if argv.is_empty() {
        return Err(ActionError::conflict("The operation failed."));
    }
    let mut command = Command::new(&argv[0]);
    // A console window per call: the page polls `git-summary`, so this spawns several times a minute and each one
    // would flash a black window over the application.
    freehand_core::win::hide_console(&mut command);
    command
        .args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    if is_git_program(&argv[0]) {
        for (key, value) in git_isolation_env(&argv[0], cwd) {
            command.env(key, value);
        }
    }
    let mut child = command.spawn().map_err(|_| ActionError {
        status: 409,
        message: format!("Could not start {}. Is it installed?", argv[0]),
        code: "workbench",
    })?;
    let stdout_pipe = child.stdout.take().expect("piped");
    let stderr_pipe = child.stderr.take().expect("piped");
    // Bounded capture (X E3): a chatty git command cannot grow the process heap without limit; the tail is what
    // callers show, so the marker also says how much was dropped.
    let stdout_thread = std::thread::spawn(move || read_bounded(stdout_pipe, 8 * 1024 * 1024));
    let stderr_thread = std::thread::spawn(move || read_bounded(stderr_pipe, 8 * 1024 * 1024));
    let start = Instant::now();
    // A timeout kills the whole tree: a Windows Child::kill is TerminateProcess on the direct child only, and git or
    // an editor helper may have spawned grandchildren (ssh, git-lfs) that would keep running and hold files.
    let pid = child.id();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                freehand_agent::bash::kill_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                return Err(timeout_error());
            }
        }
        if start.elapsed() >= timeout {
            freehand_agent::bash::kill_tree(pid);
            let _ = child.kill();
            let _ = child.wait();
            return Err(timeout_error());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let stdout = String::from_utf8_lossy(&stdout_thread.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_thread.join().unwrap_or_default()).into_owned();
    if !status.success() {
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        let detail = if detail.is_empty() {
            "The operation failed.".to_string()
        } else {
            detail
        };
        return Err(ActionError {
            status: 409,
            message: tail_chars(&detail, RUN_STDERR_TAIL),
            code: "workbench",
        });
    }
    Ok(head_chars(&stdout, RUN_STDOUT_LIMIT))
}

/// `workbench.git`: Git for what the person asked for (commit, push, merge...).
pub fn git(cwd: &Path, args: &[&str], timeout: Duration) -> Result<String, ActionError> {
    let mut argv: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
    argv.extend(args.iter().map(|part| (*part).to_string()));
    run(cwd, &argv, timeout)
}

#[cfg(windows)]
pub(super) const DEV_NULL: &str = "nul";
#[cfg(not(windows))]
pub(super) const DEV_NULL: &str = "/dev/null";

/// The content filters Git is configured with here (`filter.<name>.clean/smudge/process`), from any config file.
pub fn filters(cwd: &Path) -> Vec<String> {
    let mut command = Command::new("git");
    freehand_core::win::hide_console(&mut command);
    command
        .args(&GIT_PREFIX[1..])
        .args(["config", "-z", "--includes", "--get-regexp", r"^filter\."])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let Ok(output) = command.output() else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut names = BTreeSet::new();
    for entry in stdout.split('\0') {
        let key = entry.split('\n').next().unwrap_or("");
        if key.starts_with("filter.") && key.matches('.').count() >= 2 {
            if let Some(dot) = key.rfind('.') {
                names.insert(key["filter.".len()..dot].to_string());
            }
        }
    }
    names.into_iter().collect()
}

/// Arguments that turn off every content filter named in `names`.
pub fn no_filters(names: &[String]) -> Vec<String> {
    let mut args = Vec::new();
    for name in names {
        for (var, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            args.push("-c".to_string());
            args.push(format!("filter.{name}.{var}={value}"));
        }
    }
    args
}

/// Git that only reads, for what the panels show by themselves (opening, switching, refreshing): no command the
/// repository's config names is run. Content filters are turned off, so a file one of them would have to convert
/// may look changed; [`status_rows`] marks such files as not checked rather than guess.
pub fn read_git(cwd: &Path, args: &[&str], timeout: Duration, names: Option<&[String]>) -> Result<String, ActionError> {
    let computed;
    let names: &[String] = match names {
        Some(names) => names,
        None => {
            computed = filters(cwd);
            &computed
        }
    };
    let mut argv: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
    argv.push("--no-optional-locks".into());
    argv.push("-c".into());
    argv.push(format!("core.hooksPath={DEV_NULL}"));
    argv.push("-c".into());
    argv.push("log.showSignature=false".into());
    argv.extend(no_filters(names));
    argv.extend(args.iter().map(|part| (*part).to_string()));
    run(cwd, &argv, timeout)
}

pub fn git_root(cwd: &Path) -> Result<PathBuf, ActionError> {
    let output = read_git(
        cwd,
        &["rev-parse", "--show-toplevel"],
        Duration::from_secs(RUN_TIMEOUT_SECS),
        Some(&[]),
    )?;
    Ok(py_resolve(Path::new(output.trim())))
}

/// `workbench.status_rows`: `git status`, read only. Submodules are compared by the commit they are at, not by
/// running a status in each. A changed file whose attributes name a filter that was turned off is marked
/// `unchecked`: it may not really have changed.
pub fn status_rows(root: &Path, names: &[String]) -> Result<Vec<Value>, ActionError> {
    let raw = read_git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
        Duration::from_secs(RUN_TIMEOUT_SECS),
        Some(names),
    )?;
    let fields: Vec<&str> = raw.split('\0').collect();
    let mut rows = Vec::new();
    let mut index = 0usize;
    while index < fields.len() {
        let row = fields[index];
        index += 1;
        if row.is_empty() {
            continue;
        }
        let bytes = row.as_bytes();
        let code0 = *bytes.first().unwrap_or(&b' ');
        let code1 = *bytes.get(1).unwrap_or(&b' ');
        let mut old: Option<&str> = None;
        if matches!(code0, b'R' | b'C') || matches!(code1, b'R' | b'C') {
            old = fields.get(index).copied();
            index += 1;
        }
        rows.push(json!({
            "index": (code0 as char).to_string(),
            "worktree": (code1 as char).to_string(),
            "path": row.get(3..).unwrap_or(""),
            "from": old,
        }));
    }
    if !names.is_empty() && !rows.is_empty() {
        let wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        let mut filtered: BTreeSet<String> = BTreeSet::new();
        let paths: Vec<String> = rows
            .iter()
            .map(|row| row["path"].as_str().unwrap_or("").to_string())
            .collect();
        // `gitpaths.batches`: a working folder's whole path list does not fit one Windows command line
        // (`workbench.status_rows`, 0.2.0). The prefix is the one `read_git` builds around `check-attr`.
        let mut prefix: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
        prefix.push("--no-optional-locks".into());
        prefix.push("-c".into());
        prefix.push(format!("core.hooksPath={DEV_NULL}"));
        prefix.push("-c".into());
        prefix.push("log.showSignature=false".into());
        prefix.extend(no_filters(names));
        prefix.extend([
            "check-attr".to_string(),
            "-z".to_string(),
            "filter".to_string(),
            "--".to_string(),
        ]);
        let groups = crate::gitpaths::batches(&prefix, &paths)
            .map_err(|too_long| ActionError::conflict(too_long.to_string()))?;
        for group in groups {
            let mut args: Vec<&str> = vec!["check-attr", "-z", "filter", "--"];
            args.extend(group.iter().map(String::as_str));
            let out = read_git(root, &args, Duration::from_secs(RUN_TIMEOUT_SECS), Some(names))?;
            let parts: Vec<&str> = out.split('\0').collect();
            let mut j = 0usize;
            while j + 2 < parts.len() {
                if wanted.contains(parts[j + 2]) {
                    filtered.insert(parts[j].to_string());
                }
                j += 3;
            }
        }
        for row in &mut rows {
            let path = row["path"].as_str().unwrap_or("");
            let worktree = row["worktree"].as_str().unwrap_or("");
            let unchecked = filtered.contains(path) && !matches!(worktree, "?" | "D");
            if let Some(map) = row.as_object_mut() {
                map.insert("unchecked".into(), Value::Bool(unchecked));
            }
        }
    }
    Ok(rows)
}

/// `workbench.push_target`: `(remote, remote ref)` a push of `branch` that has an upstream goes to. `None` without
/// an upstream.
///
/// The remote branch is the tracked one only when it lives on the upstream's remote and has this branch's own name
/// (or `push.default` says to push to the upstream); a branch started from `origin/main` tracks `main`, and must not
/// be pushed onto it.
pub fn push_target(
    root: &Path,
    branch: &str,
    _names: Option<&[String]>,
) -> Result<Option<(String, String)>, ActionError> {
    if branch.is_empty() || branch.starts_with('-') {
        return Ok(None);
    }
    let config = |key: &str| -> String {
        read_git(
            root,
            &["config", "--get", key],
            Duration::from_secs(RUN_TIMEOUT_SECS),
            Some(&[]),
        )
        .map(|out| out.trim().to_string())
        .unwrap_or_default()
    };
    let upstream_remote = config(&format!("branch.{branch}.remote"));
    if upstream_remote.is_empty() || upstream_remote == "." {
        return Ok(None);
    }
    let push_remote = config(&format!("branch.{branch}.pushRemote"));
    let default_remote = config("remote.pushDefault");
    let remote = if !push_remote.is_empty() {
        push_remote
    } else if !default_remote.is_empty() {
        default_remote
    } else {
        upstream_remote.clone()
    };
    let merge = config(&format!("branch.{branch}.merge"));
    let own = format!("refs/heads/{branch}");
    let tracked = remote == upstream_remote && merge.starts_with("refs/heads/");
    let push_default = config("push.default");
    let reference = if tracked && (merge == own || matches!(push_default.as_str(), "upstream" | "tracking")) {
        merge
    } else {
        own
    };
    Ok(Some((remote, reference)))
}

pub(super) fn ref_branch(reference: &str) -> &str {
    reference.strip_prefix("refs/heads/").unwrap_or("")
}

/// `workbench.git_status`: `-z` rows, then branch, refs, worktrees and the log.
pub fn git_status(cwd: &Path) -> Result<Value, ActionError> {
    let root = git_root(cwd)?;
    let names = filters(&root);
    let rows = status_rows(&root, &names)?;
    let read = |args: &[&str]| -> Result<String, ActionError> {
        // refs and history only: no file contents are converted
        read_git(&root, args, Duration::from_secs(RUN_TIMEOUT_SECS), Some(&[]))
    };
    let branch = read(&["branch", "--show-current"])?.trim().to_string();
    let refs = read(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])?;
    let branches: Vec<String> = refs.lines().map(|line| line.to_string()).collect();
    let mut worktrees = Vec::new();
    let listing = read(&["worktree", "list", "--porcelain"])?;
    for block in listing.trim().split("\n\n") {
        let mut entry = Map::new();
        for line in block.lines() {
            let (key, value) = match line.split_once(' ') {
                Some((key, value)) => (key, value),
                None => (line, ""),
            };
            entry.insert(key.to_string(), Value::String(value.to_string()));
        }
        if py_truthy(entry.get("worktree")) {
            worktrees.push(Value::Object(entry));
        }
    }
    let log = if branches.is_empty() {
        String::new()
    } else {
        read(&["log", "-30", "--format=%h%x09%an%x09%ar%x09%s"])?
    };
    let mut upstream = String::new();
    let (mut ahead, mut behind) = (0i64, 0i64);
    if let Ok(value) = read(&["rev-parse", "--abbrev-ref", "@{upstream}"]) {
        upstream = value.trim().to_string();
        if let Ok(counts) = read(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]) {
            let parts: Vec<&str> = counts.split_whitespace().collect();
            if parts.len() == 2 {
                ahead = parts[0].parse().unwrap_or(0);
                behind = parts[1].parse().unwrap_or(0);
            }
        }
    }
    let target = if upstream.is_empty() {
        None
    } else {
        push_target(&root, &branch, Some(&names))?
    };
    let push_to = match target {
        Some((remote, reference)) => format!("{remote}/{}", ref_branch(&reference)),
        None => String::new(),
    };
    let remotes = read(&["remote"])?;
    let stashes = read(&["stash", "list"])?;
    Ok(json!({
        "root": root.to_string_lossy(),
        "branch": branch,
        "branches": branches,
        "files": rows,
        "log": log,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "worktrees": worktrees,
        "push_to": push_to,
        "remotes": lines(&remotes),
        "stashes": lines(&stashes),
    }))
}

pub(super) fn lines(text: &str) -> Vec<String> {
    text.lines().map(|line| line.to_string()).collect()
}
