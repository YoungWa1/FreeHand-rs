use super::*;

/// Every operation name, in source order (`docs/06-impl-extras.md` §1.4.1).
pub const OPERATIONS: &[&str] = &[
    "stage",
    "unstage",
    "discard",
    "commit-all",
    "commit-push",
    "push-auto",
    "create-pr",
    "merge-back",
    "commit",
    "remote-add",
    "remote-remove",
    "branch-delete",
    "fetch",
    "pull",
    "push",
    "switch",
    "branch",
    "merge",
    "worktree-add",
    "worktree-remove",
    "stash",
    "stash-pop",
];

fn require_bool(params: &Params, message: &str) -> Result<(), ActionError> {
    if params.is_true("confirm") {
        Ok(())
    } else {
        Err(ActionError::bad(message))
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

/// `workbench.Workbench.context`. `cwd` is the conversation's working folder (`context(cwd)` upstream).
pub fn run<H: GetHost + ?Sized>(host: &H, params: &Params, cwd: &Path) -> Result<Value, ActionError> {
    idle_folder(host, cwd, false)?;
    let root = git_root(cwd)?;
    let operation = params.str("action").unwrap_or_default().to_string();
    let paths: Vec<String> = match params.body.get("paths") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(text) => out.push(text.to_string()),
                    None => return Err(ActionError::bad("Invalid paths.")),
                }
            }
            out
        }
        Some(_) => return Err(ActionError::bad("Invalid paths.")),
    };
    let paths: Vec<String> = paths
        .iter()
        .map(|path| {
            // `workbench.git` (0.2.0): a Git operation acts on the entry Git tracks — the link at the selected
            // path, whose target may be gone or outside the repository.
            let absolute = git_entry(&root, path)?;
            Ok::<String, ActionError>(relative(&absolute, &root))
        })
        .collect::<Result<_, _>>()?;
    let reference = match params.body.get("branch") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => py_str_value(other),
    };
    let output = match operation.as_str() {
        "stage" | "unstage" | "discard" => {
            if paths.is_empty() {
                return Err(ActionError::bad("Select at least one file."));
            }
            if operation == "stage" {
                let mut args: Vec<&str> = vec!["add", "--"];
                args.extend(paths.iter().map(String::as_str));
                git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
            } else if operation == "unstage" {
                if git(
                    &root,
                    &["rev-parse", "--verify", "HEAD"],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )
                .is_ok()
                {
                    let mut args: Vec<&str> = vec!["restore", "--staged", "--"];
                    args.extend(paths.iter().map(String::as_str));
                    git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
                } else {
                    let mut args: Vec<&str> = vec!["rm", "--cached", "--"];
                    args.extend(paths.iter().map(String::as_str));
                    git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
                }
            } else {
                require_bool(params, "Confirm discarding these unstaged changes.")?;
                let mut args: Vec<&str> = vec!["restore", "--worktree", "--"];
                args.extend(paths.iter().map(String::as_str));
                git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
            }
        }
        "commit-all" | "commit-push" | "push-auto" | "create-pr" | "merge-back" => {
            if operation != "commit-all" {
                require_bool(params, "Confirm the push.")?;
            }
            let mut accumulated = String::new();
            if matches!(operation.as_str(), "commit-all" | "commit-push") {
                accumulated = flow::commit_all(&root, params.body.get("message"))?;
            }
            let expect = params.body.get("expect").filter(|value| !value.is_null());
            if matches!(operation.as_str(), "commit-push" | "push-auto") {
                accumulated.push_str(&flow::push_with(&root, None, expect)?);
            }
            if operation == "create-pr" {
                if params
                    .body
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|text| !text.trim().is_empty())
                    .unwrap_or(false)
                {
                    accumulated = flow::commit_all(&root, params.body.get("message"))?;
                }
                let title = params.body.get("title").and_then(Value::as_str).unwrap_or_default();
                let body = params.body.get("body").and_then(Value::as_str).unwrap_or_default();
                let mut result = flow::create_pr_with(&root, title, body, expect)?;
                if let Some(map) = result.as_object_mut() {
                    map.insert("commit".into(), Value::String(accumulated));
                }
                return Ok(result);
            }
            if operation == "merge-back" {
                return flow::merge_back(&root);
            }
            return Ok(json!({"output": accumulated}));
        }
        "commit" => {
            let message = params
                .body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if message.trim().is_empty() {
                return Err(ActionError::bad("Write a commit message."));
            }
            git(
                &root,
                &["commit", "-m", &head_chars(&message, 10_000)],
                Duration::from_secs(GIT_WRITE_TIMEOUT_SECS),
            )?
        }
        "remote-add" | "remote-remove" => {
            let name = params.str("name").unwrap_or_default().to_string();
            if !valid_remote_name(&name) {
                return Err(ActionError::bad("Choose a valid remote name."));
            }
            require_bool(params, "Confirm the remote configuration change.")?;
            if operation == "remote-add" {
                let url = params.str("url").unwrap_or_default().to_string();
                if !valid_remote_url(&url) {
                    return Err(ActionError::bad("Use an HTTPS or user@host:repository Git URL."));
                }
                if url.starts_with("https://") {
                    endpoint(&Value::String(url.clone()))?;
                }
                git(
                    &root,
                    &["remote", "add", &name, &url],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?
            } else {
                git(
                    &root,
                    &["remote", "remove", &name],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?
            }
        }
        "branch-delete" => {
            git(
                &root,
                &["check-ref-format", "--branch", &reference],
                Duration::from_secs(RUN_TIMEOUT_SECS),
            )?;
            if !params.is_true("confirm") || reference.starts_with('-') {
                return Err(ActionError::bad("Confirm deleting the merged branch."));
            }
            git(
                &root,
                &["branch", "--delete", "--", &reference],
                Duration::from_secs(RUN_TIMEOUT_SECS),
            )?
        }
        "fetch" | "pull" | "push" => {
            require_bool(params, "Confirm the remote operation.")?;
            if operation == "push" {
                let upstream = params.body.get("upstream").filter(|value| py_truthy(Some(*value)));
                let expect = params.body.get("expect").filter(|value| !value.is_null());
                flow::push_with(&root, upstream, expect)?
            } else {
                let extra: Vec<String> = if operation == "pull" {
                    vec!["--ff-only".into()]
                } else {
                    Vec::new()
                };
                let mut args: Vec<String> = vec![operation.clone()];
                args.extend(extra);
                let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
                git(&root, &borrowed, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?
            }
        }
        "switch" | "branch" | "merge" | "worktree-add" => {
            git(
                &root,
                &["check-ref-format", "--branch", &reference],
                Duration::from_secs(RUN_TIMEOUT_SECS),
            )?;
            if reference.starts_with('-') {
                return Err(ActionError::bad("Invalid branch."));
            }
            if operation == "worktree-add" {
                let parent = host.home().join("worktrees");
                std::fs::create_dir_all(&parent).ok();
                let target = parent.join(format!("{}-{}", truncate_chars(&sanitize(&reference), 60), now_ns()));
                let target_text = target.to_string_lossy().into_owned();
                let out = git(
                    &root,
                    &["worktree", "add", "-b", &reference, &target_text],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?;
                host.list_project(&target_text);
                return Ok(json!({"output": out, "path": target_text}));
            }
            let command: Vec<&str> = match operation.as_str() {
                "switch" => vec!["switch", &reference],
                "branch" => vec!["switch", "-c", &reference],
                _ => vec!["merge", "--no-edit", &reference],
            };
            git(&root, &command, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?
        }
        "worktree-remove" => {
            let raw = params
                .str("path")
                .ok_or_else(|| ActionError::bad("Select a worktree."))?;
            let target = safe_path::SafePath::resolve(Path::new(raw));
            let status = git_status(&root)?;
            let listed = status
                .get("worktrees")
                .and_then(Value::as_array)
                .map(|items| {
                    items.iter().any(|item| {
                        item.get("worktree")
                            .and_then(Value::as_str)
                            .map(|path| safe_path::SafePath::resolve(Path::new(path)) == target)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if !listed {
                return Err(ActionError::bad("Unknown worktree."));
            }
            if target == safe_path::SafePath::resolve(&root) {
                return Err(ActionError::bad("Cannot remove the current worktree."));
            }
            require_bool(params, "Confirm removing the clean worktree.")?;
            idle_folder(host, target.as_path(), true)?;
            let active = all_records(&host.home(), false).iter().any(|record| {
                record
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(|cwd| safe_path::SafePath::resolve(Path::new(cwd)) == target)
                    .unwrap_or(false)
            });
            if active {
                return Err(ActionError {
                    status: 409,
                    message: "Move active conversations to Trash before removing their worktree.".to_string(),
                    code: "workbench",
                });
            }
            git(
                &root,
                &["worktree", "remove", "--", &target.to_string_lossy()],
                Duration::from_secs(RUN_TIMEOUT_SECS),
            )?
        }
        "stash" | "stash-pop" => {
            let args: Vec<&str> = if operation == "stash" {
                vec!["stash", "push", "-u"]
            } else {
                vec!["stash", "pop"]
            };
            git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
        }
        _ => return Err(ActionError::bad("Unknown Git operation.")),
    };
    Ok(json!({"output": output}))
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned()
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn valid_remote_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn valid_remote_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    // `[A-Za-z0-9_.-]+@[A-Za-z0-9_.-]+:[A-Za-z0-9_./-]+`
    let Some((user, rest)) = url.split_once('@') else {
        return false;
    };
    let Some((host, repo)) = rest.split_once(':') else {
        return false;
    };
    !user.is_empty()
        && !host.is_empty()
        && !repo.is_empty()
        && user
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        && repo
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/' | '-'))
}

/// `workbench.idle_folder` (`workbench.Workbench.idle_folder`). Terminals are the host's; conversations are on disk.
pub fn idle_folder<H: GetHost + ?Sized>(host: &H, cwd: &Path, terminals: bool) -> Result<(), ActionError> {
    let resolved = safe_path::SafePath::resolve(cwd);
    if terminals && host.terminal_in(resolved.as_path()) {
        return Err(ActionError {
            status: 409,
            message: "Close terminals in this working folder before moving or removing it.".to_string(),
            code: "workbench",
        });
    }
    for controller in host.controllers() {
        if safe_path::SafePath::resolve(&controller.cwd) == resolved {
            host.idle(resolved.as_path())?;
        }
    }
    for record in all_records(&host.home(), false) {
        let matches = record
            .get("cwd")
            .and_then(Value::as_str)
            .map(|path| safe_path::SafePath::resolve(Path::new(path)) == resolved)
            .unwrap_or(false);
        if !matches {
            continue;
        }
        let dir = record
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_default();
        if locked_session(&dir) {
            return Err(ActionError {
                status: 409,
                message: "A session is working in this folder.".to_string(),
                code: "workbench",
            });
        }
    }
    Ok(())
}
