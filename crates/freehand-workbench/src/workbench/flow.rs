use super::*;

/// `gitflow.PR_TTL`.
pub const PR_TTL_SECS: f64 = 60.0;

type PrCache = Mutex<HashMap<(String, String), (Instant, Option<Value>)>>;

fn pr_cache() -> &'static PrCache {
    static CACHE: OnceLock<PrCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn try_git(root: &Path, args: &[&str]) -> String {
    // names=[]: none of the commands the header reads with converts file contents, so no filter applies
    read_git(root, args, Duration::from_secs(RUN_TIMEOUT_SECS), Some(&[]))
        .map(|out| out.trim().to_string())
        .unwrap_or_default()
}

/// `gitflow.web_url`: the page of a GitHub-like remote.
pub fn web_url(remote: &str) -> Option<String> {
    let remote = remote.trim();
    let (host, path) = if let Some((user, rest)) = remote.split_once('@') {
        let _ = user;
        let (host, path) = rest.split_once(':')?;
        (host.to_string(), path.to_string())
    } else {
        let rest = remote
            .strip_prefix("https://")
            .or_else(|| remote.strip_prefix("ssh://"))
            .or_else(|| remote.strip_prefix("http://"))?;
        let rest = match rest.split_once('@') {
            Some((_, after)) => after,
            None => rest,
        };
        let (authority, path) = rest.split_once('/')?;
        let host = authority.split(':').next().unwrap_or_default();
        (host.to_string(), path.to_string())
    };
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("https://{host}/{path}"))
}

/// `gitflow.default_branch`.
pub fn default_branch(root: &Path, remote: &str) -> String {
    let head = if remote.is_empty() {
        String::new()
    } else {
        try_git(
            root,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                &format!("refs/remotes/{remote}/HEAD"),
            ],
        )
    };
    if !head.is_empty() {
        return head
            .split_once('/')
            .map(|(_, after)| after)
            .unwrap_or(&head)
            .to_string();
    }
    let branches: Vec<String> = try_git(root, &["for-each-ref", "--format=%(refname:short)", "refs/heads"])
        .lines()
        .map(|line| line.to_string())
        .collect();
    ["main", "master", "trunk"]
        .iter()
        .find(|name| branches.iter().any(|branch| branch == *name))
        .map(|name| (*name).to_string())
        .unwrap_or_default()
}

/// `gitflow.pull_request`: `gh pr view`, cached for a minute.
pub fn pull_request(root: &Path, branch: &str) -> Option<Value> {
    if branch.is_empty() || branch.starts_with('-') || !which("gh") {
        return None;
    }
    let key = (root.to_string_lossy().into_owned(), branch.to_string());
    if let Ok(cache) = pr_cache().lock() {
        if let Some((at, found)) = cache.get(&key) {
            if at.elapsed().as_secs_f64() < PR_TTL_SECS {
                return found.clone();
            }
        }
    }
    let found = run(
        root,
        &[
            "gh".to_string(),
            "pr".to_string(),
            "view".to_string(),
            branch.to_string(),
            "--json".to_string(),
            "number,url,state,title".to_string(),
        ],
        Duration::from_secs(8),
    )
    .ok()
    .and_then(|out| serde_json::from_str::<Value>(&out).ok())
    .and_then(|data| {
        if !py_truthy(data.get("url")) {
            return None;
        }
        let mut map = Map::new();
        for key in ["number", "url", "state", "title"] {
            map.insert(key.to_string(), data.get(key).cloned().unwrap_or(Value::Null));
        }
        Some(Value::Object(map))
    });
    if let Ok(mut cache) = pr_cache().lock() {
        cache.insert(key, (Instant::now(), found.clone()));
    }
    found
}

pub fn forget_pull_request(root: &Path, branch: &str) {
    if let Ok(mut cache) = pr_cache().lock() {
        cache.remove(&(root.to_string_lossy().into_owned(), branch.to_string()));
    }
}

/// `gitflow.main_worktree`.
pub fn main_worktree(root: &Path) -> PathBuf {
    let listing = try_git(root, &["worktree", "list", "--porcelain"]);
    let first = listing.split('\n').next().unwrap_or_default();
    match first.strip_prefix("worktree ") {
        Some(path) => py_resolve(Path::new(path)),
        None => root.to_path_buf(),
    }
}

/// `gitflow.summary`.
pub fn summary(cwd: &Path, pr: bool) -> Result<Value, ActionError> {
    let root = match git_root(cwd) {
        Ok(root) => root,
        Err(_) => return Ok(json!({"repo": false})),
    };
    let branch = try_git(&root, &["branch", "--show-current"]);
    let files: Vec<String> = status_rows(&root, &filters(&root))?
        .iter()
        .map(|row| row["path"].as_str().unwrap_or("").to_string())
        .collect();
    let remotes: Vec<String> = try_git(&root, &["remote"])
        .lines()
        .map(|line| line.to_string())
        .collect();
    let upstream = try_git(&root, &["rev-parse", "--abbrev-ref", "@{upstream}"]);
    let (mut ahead, mut behind) = (0i64, 0i64);
    if !upstream.is_empty() {
        let counts = try_git(&root, &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]);
        let parts: Vec<&str> = counts.split_whitespace().collect();
        if parts.len() == 2 {
            ahead = parts[0].parse().unwrap_or(0);
            behind = parts[1].parse().unwrap_or(0);
        }
    } else if !branch.is_empty() {
        ahead = try_git(&root, &["rev-list", "--count", "HEAD"]).parse().unwrap_or(0);
    }
    let remote = if !upstream.is_empty() {
        upstream.split('/').next().unwrap_or_default().to_string()
    } else if remotes.iter().any(|name| name == "origin") {
        "origin".to_string()
    } else {
        remotes.first().cloned().unwrap_or_default()
    };
    let base = default_branch(&root, &remote);
    let main = main_worktree(&root);
    let changed: Vec<String> = files.iter().take(20).cloned().collect();
    let web = if remote.is_empty() {
        None
    } else {
        web_url(&try_git(&root, &["remote", "get-url", &remote])).map(Value::String)
    };
    let pr_value = if pr && !remote.is_empty() && !branch.is_empty() && branch != base {
        pull_request(&root, &branch).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let target = if upstream.is_empty() {
        None
    } else {
        push_target(&root, &branch, None)?
    };
    let push_to = match target {
        Some((remote, reference)) => format!("{remote}/{}", ref_branch(&reference)),
        None if !remote.is_empty() && !branch.is_empty() && upstream.is_empty() => {
            format!("{remote}/{branch}")
        }
        None => String::new(),
    };
    let quick = crate::gitflow::quick_action(&json!({
        "repo": true,
        "branch": branch,
        "changes": files.len(),
        "remote": remote,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "default": base,
        "pr": pr_value.clone(),
    }));
    let mut quick_value = Map::new();
    quick_value.insert("label".into(), Value::String(quick.label));
    quick_value.insert("action".into(), quick.action.map(Value::String).unwrap_or(Value::Null));
    if let Some(hint) = quick.hint {
        quick_value.insert("hint".into(), Value::String(hint));
    }
    Ok(json!({
        "repo": true,
        "root": root.to_string_lossy(),
        "branch": branch,
        "changes": files.len(),
        "upstream": upstream,
        "changed": changed,
        "ahead": ahead,
        "behind": behind,
        "remote": remote,
        "default": base,
        "web": web.unwrap_or(Value::Null),
        "worktree": main != root,
        "main": main.to_string_lossy(),
        "gh": which("gh"),
        "branches": try_git(&root, &["for-each-ref", "--sort=-committerdate",
            "--format=%(refname:short)", "refs/heads"]).lines().map(|line| line.to_string()).collect::<Vec<_>>(),
        "push_to": push_to,
        "pr": pr_value,
        "quick": Value::Object(quick_value),
    }))
}

/// `gitflow.commit_all`.
pub fn commit_all(root: &Path, message: Option<&Value>) -> Result<String, ActionError> {
    let message = match message.and_then(Value::as_str) {
        Some(text) if !text.trim().is_empty() => text,
        _ => return Err(ActionError::bad("Write a commit message.")),
    };
    git(root, &["add", "--all"], Duration::from_secs(RUN_TIMEOUT_SECS))?;
    git(
        root,
        &["commit", "-m", &head_chars(message, 10_000)],
        Duration::from_secs(GIT_WRITE_TIMEOUT_SECS),
    )
}

/// `gitflow.remote_name`: a remote the repository has configured, by its exact name: never an option, an empty
/// or an unknown name.
pub fn remote_name(raw: &Value, remotes: &[String]) -> Result<String, ActionError> {
    let Some(name) = raw.as_str() else {
        return Err(ActionError::bad("Invalid remote name."));
    };
    let mut chars = name.chars();
    let shape_ok = matches!(chars.next(), Some(first) if first.is_ascii_alphanumeric() || first == '_')
        && name.chars().count() <= 200
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/' | '-'))
        && !name.contains("..");
    if !shape_ok {
        return Err(ActionError::bad("Invalid remote name."));
    }
    if !remotes.iter().any(|remote| remote == name) {
        return Err(ActionError::bad("Choose a configured remote."));
    }
    Ok(name.to_string())
}

fn valid_branch(root: &Path, name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && try_git(root, &["check-ref-format", "--branch", name]) == name
}

/// `gitflow.push_plan`: where a push of the current branch goes: `(branch, remote, remote branch, set upstream)`.
pub fn push_plan(root: &Path, upstream: Option<&Value>) -> Result<(String, String, String, bool), ActionError> {
    let branch = try_git(root, &["branch", "--show-current"]);
    if branch.is_empty() {
        return Err(ActionError::bad("Switch to a branch before pushing."));
    }
    if !valid_branch(root, &branch) {
        return Err(ActionError::bad("Invalid branch name."));
    }
    let remotes: Vec<String> = try_git(root, &["remote"])
        .lines()
        .map(|line| line.to_string())
        .collect();
    if remotes.is_empty() {
        return Err(ActionError::bad("Add a remote in the Git panel before pushing."));
    }
    if let Some(raw) = upstream.filter(|value| !value.is_null()) {
        let remote = remote_name(raw, &remotes)?;
        return Ok((branch.clone(), remote, branch, true));
    }
    if !try_git(root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_empty() {
        let Some((remote, reference)) = push_target(root, &branch, None)? else {
            return Err(ActionError {
                status: 409,
                message: "Git's configuration does not name one branch this push would update. Push from a \
                          terminal."
                    .to_string(),
                code: "workbench",
            });
        };
        let into = ref_branch(&reference).to_string();
        // A branch that tracks another name on its own remote starts tracking the one it is pushed to.
        let merge = try_git(root, &["config", "--get", &format!("branch.{branch}.merge")]);
        let upstream_remote = try_git(root, &["config", "--get", &format!("branch.{branch}.remote")]);
        let track = into == branch && merge != reference && remote == upstream_remote;
        let remote = remote_name(&Value::String(remote), &remotes)?;
        return Ok((branch, remote, into, track));
    }
    let default = if remotes.iter().any(|name| name == "origin") {
        "origin".to_string()
    } else {
        remotes[0].clone()
    };
    let remote = remote_name(&Value::String(default), &remotes)?;
    Ok((branch.clone(), remote, branch, true))
}

/// `gitflow.push` with no upstream selection and no confirmation target.
pub fn push(root: &Path) -> Result<String, ActionError> {
    push_with(root, None, None)
}

/// `gitflow.push`: push the current branch to the one remote branch [`push_plan`] names, as one explicit refspec
/// after `--`. `expect` (`"remote/branch"`) must still be the target, or nothing is pushed.
pub fn push_with(root: &Path, upstream: Option<&Value>, expect: Option<&Value>) -> Result<String, ActionError> {
    let (branch, remote, into, track) = push_plan(root, upstream)?;
    if let Some(expect) = expect.filter(|value| !value.is_null()) {
        let wanted = format!("{remote}/{into}");
        let matches = expect.as_str().map(|text| text == wanted).unwrap_or(false);
        if !matches {
            return Err(ActionError {
                status: 409,
                message: format!(
                    "The push target changed to {wanted} after you confirmed. Nothing was pushed; check the \
                     branch and remote, then push again."
                ),
                code: "workbench",
            });
        }
    }
    if !valid_branch(root, &into) {
        return Err(ActionError::bad("Invalid remote branch name."));
    }
    // The repository's config does not choose the program run on the other side of a local or SSH remote (a
    // command-line --receive-pack wins over remote.<name>.receivepack; a -c one would not), nor an ext:: transport.
    let mut argv: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
    argv.extend([
        "-c".to_string(),
        "protocol.ext.allow=never".to_string(),
        "push".to_string(),
        "--receive-pack=git-receive-pack".to_string(),
    ]);
    if track {
        argv.push("--set-upstream".to_string());
    }
    argv.extend([
        "--".to_string(),
        remote,
        format!("refs/heads/{branch}:refs/heads/{into}"),
    ]);
    run(root, &argv, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))
}

/// `gitflow.create_pr`.
pub fn create_pr(root: &Path, title: &str, body: &str) -> Result<Value, ActionError> {
    create_pr_with(root, title, body, None)
}

/// `gitflow.create_pr` with the confirmation target passed to the push it may make.
pub fn create_pr_with(root: &Path, title: &str, body: &str, expect: Option<&Value>) -> Result<Value, ActionError> {
    let state = summary(root, false)?;
    let branch = state
        .get("branch")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let default = state
        .get("default")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if branch.is_empty() || branch == default {
        return Err(ActionError::bad(format!(
            "Create a branch for this work first: pull requests go into {}.",
            if default.is_empty() {
                "the default branch"
            } else {
                &default
            }
        )));
    }
    let upstream = state
        .get("upstream")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let ahead = state.get("ahead").and_then(Value::as_i64).unwrap_or(0);
    if upstream.is_empty() || ahead > 0 {
        push_with(root, None, expect)?;
    }
    forget_pull_request(root, &branch);
    let gh = state.get("gh").and_then(Value::as_bool).unwrap_or(false);
    if gh {
        let mut args = vec![
            "gh".to_string(),
            "pr".to_string(),
            "create".to_string(),
            "--head".to_string(),
            branch.clone(),
        ];
        if !default.is_empty() {
            args.push("--base".to_string());
            args.push(default.clone());
        }
        if !title.trim().is_empty() {
            args.push("--title".to_string());
            args.push(head_chars(title, 300));
            args.push("--body".to_string());
            args.push(head_chars(body, 20_000));
        } else {
            args.push("--fill".to_string());
        }
        let output = run(root, &args, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?;
        let url = output
            .split_whitespace()
            .rev()
            .find(|word| word.starts_with("https://"))
            .unwrap_or_default()
            .to_string();
        return Ok(json!({"url": url, "output": output, "created": true}));
    }
    let web = state.get("web").and_then(Value::as_str).unwrap_or_default().to_string();
    if web.is_empty() {
        return Err(ActionError::bad(
            "Install the GitHub CLI (gh), or add a GitHub remote, to open a pull request from here.",
        ));
    }
    let base = if default.is_empty() {
        "main".to_string()
    } else {
        default
    };
    Ok(json!({
        "url": format!("{web}/compare/{}...{}?expand=1", quote_component(&base), quote_component(&branch)),
        "created": false,
    }))
}

fn quote_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `gitflow.branch_name`: the name as given, or the two refusals.
pub fn branch_name(raw: Option<&Value>) -> Result<String, ActionError> {
    let Some(text) = raw.and_then(Value::as_str) else {
        return Err(ActionError::bad("Name the branch."));
    };
    let name = text.trim();
    if name.is_empty() {
        return Err(ActionError::bad("Name the branch."));
    }
    if name.starts_with('-') || name.chars().count() > 200 {
        return Err(ActionError::bad("Invalid branch name."));
    }
    Ok(name.to_string())
}

/// `gitflow.new_worktree`: a worktree of *project*'s repository on a new *branch*, in
/// `~/.freehand/worktrees/<repository>/`.
///
/// The order is the source's: resolve the root, validate the name, `check-ref-format`, refuse an existing branch
/// (409), validate `base` and its commit, then `worktree add -b`. The target name is the branch's slug cut to 60
/// characters plus six hex digits, so two conversations started on one branch cannot collide.
pub fn new_worktree(project: &Path, branch: &Value, base: &str) -> Result<PathBuf, ActionError> {
    new_worktree_under(&freehand_session::paths::home(), project, branch, base)
}

/// [`new_worktree`](Self::new_worktree) with the home directory injected: `Hub::create` passes its own
/// `freehand_home` so a test never writes under the machine's `~/.freehand`.
pub fn new_worktree_under(home: &Path, project: &Path, branch: &Value, base: &str) -> Result<PathBuf, ActionError> {
    let root = git_root(project)?;
    let branch = branch_name(Some(branch))?;
    // A ref name git rejects is the source's 400 (`WorkbenchError` default status), not a 409.
    git(
        &root,
        &["check-ref-format", "--branch", &branch],
        Duration::from_secs(RUN_TIMEOUT_SECS),
    )
    .map_err(|error| ActionError::bad(error.message))?;
    let branches = try_git(&root, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
    if branches.lines().any(|name| name == branch) {
        return Err(ActionError::conflict(format!(
            "A branch named {branch} already exists. Choose another name."
        )));
    }
    if !base.is_empty() {
        if base.starts_with('-') {
            return Err(ActionError::bad("Invalid base branch."));
        }
        // `rev-parse --verify --quiet <base>^{commit}`: a missing base is git's own 400.
        let revision = format!("{base}^{{commit}}");
        git(
            &root,
            &["rev-parse", "--verify", "--quiet", &revision],
            Duration::from_secs(RUN_TIMEOUT_SECS),
        )
        .map_err(|error| ActionError::bad(error.message))?;
    }
    let repository = root
        .file_name()
        .map(|name| super::slug(&name.to_string_lossy()))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "repository".to_string());
    let parent = home.join("worktrees").join(repository);
    std::fs::create_dir_all(&parent).map_err(ActionError::unexpected)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    let short: String = super::slug(&branch).chars().take(60).collect();
    let target = parent.join(format!("{short}-{:06x}", nanos % 0x100_0000));
    let target_text = target.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "add", "-b", &branch, &target_text];
    if !base.is_empty() {
        args.push(base);
    }
    git(&root, &args, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?;
    Ok(freehand_core::paths::resolve(&target))
}

/// `workbench.in_related_worktree` (0.1.4, `workbench.py`): whether *path* is inside another **live, registered**
/// worktree of *cwd*'s repository.
///
/// A reply image may live in a sibling worktree the person is working in. It must not let a link in a reply read
/// arbitrary files: the path must be under a worktree git lists for this repository (not bare, not prunable), and
/// that worktree must report the same common git dir.
pub fn in_related_worktree(cwd: &Path, path: &Path) -> bool {
    fn identity(folder: &Path) -> Option<(PathBuf, PathBuf)> {
        let output = git(
            folder,
            &["rev-parse", "--show-toplevel", "--git-common-dir"],
            Duration::from_secs(2),
        )
        .ok()?;
        let mut lines = output.lines();
        let root = lines.next()?.trim();
        let common = lines.next()?.trim();
        if root.is_empty() || common.is_empty() {
            return None;
        }
        Some((
            freehand_core::paths::resolve(&folder.join(root)),
            freehand_core::paths::resolve(&folder.join(common)),
        ))
    }
    let Some(source) = identity(cwd) else {
        return false;
    };
    let Ok(listing) = git(cwd, &["worktree", "list", "--porcelain", "-z"], Duration::from_secs(2)) else {
        return false;
    };
    if !listing.ends_with("\0\0") {
        return false;
    }
    for block in listing.split("\0\0") {
        let mut fields: Vec<(&str, &str)> = Vec::new();
        for field in block.split('\0') {
            if field.is_empty() {
                continue;
            }
            match field.split_once(' ') {
                Some((key, value)) => fields.push((key, value)),
                None => fields.push((field, "")),
            }
        }
        let raw = fields
            .iter()
            .find(|(key, _)| *key == "worktree")
            .map(|(_, value)| *value)
            .unwrap_or_default();
        if raw.is_empty() || fields.iter().any(|(key, _)| *key == "bare" || *key == "prunable") {
            continue;
        }
        let root = freehand_core::paths::resolve(Path::new(raw));
        if !path.starts_with(&root) || root == source.0 {
            continue;
        }
        if identity(&root) == Some((root.clone(), source.1.clone())) {
            return true;
        }
    }
    false
}
/// `gitflow.merge_back`.
pub fn merge_back(worktree: &Path) -> Result<Value, ActionError> {
    let root = git_root(worktree)?;
    let main = main_worktree(&root);
    if main == root {
        return Err(ActionError::bad("This conversation is not in a linked worktree."));
    }
    let branch = try_git(&root, &["branch", "--show-current"]);
    if branch.is_empty() {
        return Err(ActionError::bad("The worktree is not on a branch."));
    }
    if branch.starts_with('-') {
        return Err(ActionError::bad("Invalid branch name."));
    }
    if !git(
        &root,
        &["status", "--porcelain=v1", "--untracked-files=no"],
        Duration::from_secs(RUN_TIMEOUT_SECS),
    )?
    .trim()
    .is_empty()
    {
        return Err(ActionError {
            status: 409,
            message: "Commit the worktree's changes first: only commits are merged.".to_string(),
            code: "workbench",
        });
    }
    let target = try_git(&main, &["branch", "--show-current"]);
    if target.is_empty() {
        return Err(ActionError {
            status: 409,
            message: "The main folder is not on a branch.".to_string(),
            code: "workbench",
        });
    }
    if target == branch {
        return Err(ActionError {
            status: 409,
            message: "The main folder has this branch checked out already.".to_string(),
            code: "workbench",
        });
    }
    if !git(
        &main,
        &["status", "--porcelain=v1", "--untracked-files=no"],
        Duration::from_secs(RUN_TIMEOUT_SECS),
    )?
    .trim()
    .is_empty()
    {
        return Err(ActionError {
            status: 409,
            message: format!(
                "The main folder ({}) has uncommitted changes. Commit or stash them, then merge again.",
                main.display()
            ),
            code: "workbench",
        });
    }
    match git(
        &main,
        &["merge", "--no-ff", "--no-edit", &branch],
        Duration::from_secs(GIT_WRITE_TIMEOUT_SECS),
    ) {
        Ok(output) => Ok(json!({
            "output": output,
            "into": target,
            "main": main.to_string_lossy(),
            "branch": branch,
        })),
        Err(error) => {
            let _ = git(&main, &["merge", "--abort"], Duration::from_secs(RUN_TIMEOUT_SECS));
            Err(ActionError {
                status: 409,
                message: format!(
                    "The merge into {target} conflicts, so it was undone; nothing changed in {}. Merge in a \
                     terminal to resolve it.\n\n{}",
                    main.display(),
                    error.message
                ),
                code: "workbench",
            })
        }
    }
}
