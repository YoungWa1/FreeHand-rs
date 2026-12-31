use super::*;

pub(super) fn is_git_program(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("git") || name.eq_ignore_ascii_case("git.exe"))
}

/// Drop every inherited `GIT_*` variable before a Git child starts (F72/F91). An inherited `GIT_DIR`,
/// `GIT_WORK_TREE`, `GIT_INDEX_FILE` or `GIT_CONFIG_*` would retarget the call to another repository or override the
/// isolation config, so callers apply the same scrub before adding their own well-known variables.
pub(super) fn scrub_git_env(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
}

/// Read the repository's own config key names without executing anything from it. `git config` only parses files;
/// the hooks/filters found here are then overridden for every Git invocation made by the workbench.
pub(super) fn local_git_config_keys(program: &str, cwd: &Path) -> Vec<String> {
    // `--includes` follows repository-local include.path/includeIf; `--worktree` covers .git/config.worktree when
    // extensions.worktreeConfig is on (F48/F72). Without both, a repo could hide filter.* / core.* behind an
    // include or the worktree scope and the overrides below would never see the key.
    fn collect(program: &str, cwd: &Path, scope: &[&str]) -> Vec<String> {
        let mut command = Command::new(program);
        freehand_core::win::hide_console(&mut command);
        scrub_git_env(&mut command);
        let Ok(output) = command
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["config"])
            .args(scope)
            .args([
                "--includes",
                "--name-only",
                "--get-regexp",
                r"^(filter|merge|remote|diff)\.",
            ])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()
    }
    let mut keys = collect(program, cwd, &["--local"]);
    for key in collect(program, cwd, &["--worktree"]) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Environment overrides that make a workbench Git call ignore executable settings from an untrusted repository.
///
/// A copied/extracted project can carry `.git/config`, hooks and `.gitattributes`. Git normally executes hooks,
/// clean/smudge/process filters, merge drivers, credential helpers, a repository-selected SSH command, GPG programs
/// and custom upload-pack/receive-pack on ordinary commands. The Git config carried by environment variables has the
/// highest precedence, so these values override the repository's own definitions without changing the user's global
/// Git settings or the repository:
///
/// * hooks are looked up under the current executable (a file, never a directory), so no hook can be found;
/// * `credential.helper=""` resets the helper list; `protocol.ext.allow=never` disables ext transports;
/// * every locally-defined filter/merge executable is replaced with Git's shell builtin `false` and optional filters
///   are marked not required;
/// * signing is disabled for workbench commits/tags, and standard `ssh` ignores a repository-provided `core.sshCommand`.
pub(super) fn git_isolation_env(program: &str, cwd: &Path) -> Vec<(String, String)> {
    let no_hooks = std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "NUL".to_string()
            } else {
                "/dev/null".to_string()
            }
        });
    let mut config: Vec<(String, String)> = vec![
        ("core.hooksPath".to_string(), no_hooks),
        ("credential.helper".to_string(), String::new()),
        ("protocol.ext.allow".to_string(), "never".to_string()),
        ("commit.gpgSign".to_string(), "false".to_string()),
        ("tag.gpgSign".to_string(), "false".to_string()),
        // Executable program names a repository may set (F72): disable them for workbench Git calls regardless
        // of which config scope (local, included, worktree) defined them.
        ("core.gitProxy".to_string(), String::new()),
        ("core.askPass".to_string(), String::new()),
        ("core.sshCommand".to_string(), "ssh".to_string()),
        ("core.fsmonitor".to_string(), "false".to_string()),
        ("http.proxy".to_string(), String::new()),
        // External diff helpers and pagers are commands too (F91): the repository must not choose what runs while
        // the workbench reads a diff or shows output.
        ("core.pager".to_string(), String::new()),
        ("diff.external".to_string(), "false".to_string()),
    ];
    for key in local_git_config_keys(program, cwd) {
        let lower = key.to_ascii_lowercase();
        let last = lower.rsplit('.').next().unwrap_or("");
        let disguised_filter =
            lower.starts_with("filter.") && matches!(last, "clean" | "smudge" | "process" | "required");
        let disguised_merge = lower.starts_with("merge.") && matches!(last, "driver" | "recursive");
        let disguised_diff = lower.starts_with("diff.") && matches!(last, "textconv" | "command");
        if disguised_filter || disguised_merge || disguised_diff {
            config.push((key, "false".to_string()));
        } else if lower.starts_with("remote.") && matches!(last, "uploadpack" | "receivepack") {
            let value = if last == "uploadpack" {
                "git-upload-pack"
            } else {
                "git-receive-pack"
            };
            config.push((key, value.to_string()));
        }
    }
    let mut env = vec![("GIT_SSH_COMMAND".to_string(), "ssh".to_string())];
    env.push(("GIT_CONFIG_COUNT".to_string(), config.len().to_string()));
    for (index, (key, value)) in config.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{index}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{index}"), value));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD_MARKER: &str = "FH_GITENV_CHILD_ROOT";

    fn git_run(cwd: &Path, args: &[&str]) {
        let mut git = Command::new("git");
        git.args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        freehand_core::win::hide_console(&mut git);
        let status = git.status().expect("git runs");
        assert!(status.success(), "git {args:?} failed");
    }

    /// Settings the repository names that the isolation overrides must cover (the child half of the test below).
    fn assert_isolated(root: &Path) {
        let pairs = git_isolation_env("git", root);
        let value_of = |key: &str| -> Option<String> {
            pairs
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        let count: usize = value_of("GIT_CONFIG_COUNT")
            .expect("config count")
            .parse()
            .expect("number");
        let mut config: BTreeMap<String, String> = BTreeMap::new();
        for index in 0..count {
            let key = value_of(&format!("GIT_CONFIG_KEY_{index}")).expect("config key");
            let value = value_of(&format!("GIT_CONFIG_VALUE_{index}")).expect("config value");
            config.insert(key.to_ascii_lowercase(), value);
        }
        assert_eq!(
            config.get("filter.x.clean").map(String::as_str),
            Some("false"),
            "{config:?}"
        );
        assert_eq!(
            config.get("merge.m.driver").map(String::as_str),
            Some("false"),
            "{config:?}"
        );
        assert_eq!(
            config.get("diff.d.textconv").map(String::as_str),
            Some("false"),
            "{config:?}"
        );
        assert_eq!(
            config.get("diff.d.command").map(String::as_str),
            Some("false"),
            "{config:?}"
        );
        assert_eq!(
            config.get("diff.external").map(String::as_str),
            Some("false"),
            "{config:?}"
        );
        assert_eq!(config.get("core.pager").map(String::as_str), Some(""), "{config:?}");
        assert_eq!(
            config.get("remote.origin.uploadpack").map(String::as_str),
            Some("git-upload-pack"),
            "{config:?}"
        );
    }

    #[test]
    fn discovery_ignores_inherited_git_environment_and_covers_exec_config() {
        if let Some(root) = std::env::var_os(CHILD_MARKER) {
            assert_isolated(Path::new(&root));
            return;
        }
        let root = std::env::temp_dir().join(format!("fh-gitenv-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        let other = root.join("other");
        std::fs::create_dir_all(&work).expect("work dir");
        std::fs::create_dir_all(&other).expect("other dir");
        git_run(&work, &["init", "-q"]);
        git_run(&other, &["init", "-q"]);
        git_run(&work, &["config", "filter.x.clean", "touch marker"]);
        git_run(&work, &["config", "merge.m.driver", "touch marker"]);
        git_run(&work, &["config", "diff.d.textconv", "touch marker"]);
        git_run(&work, &["config", "diff.d.command", "touch marker"]);
        git_run(&work, &["config", "diff.external", "touch marker"]);
        git_run(&work, &["config", "core.pager", "touch marker"]);
        git_run(&work, &["config", "remote.origin.uploadpack", "touch marker"]);
        // The child process carries hostile GIT_* variables pointing at the other repository, as a parent shell
        // could. The test runs in a child of its own so the process environment of parallel tests is untouched.
        let exe = std::env::current_exe().expect("test executable");
        let test = concat!(
            module_path!(),
            "::discovery_ignores_inherited_git_environment_and_covers_exec_config"
        );
        let mut child = Command::new(exe);
        child
            .args(["--exact", test, "--nocapture"])
            .env(CHILD_MARKER, &work)
            .env("GIT_DIR", other.join(".git"))
            .env("GIT_WORK_TREE", &other)
            .env("GIT_INDEX_FILE", other.join("index"))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "filter.x.clean")
            .env("GIT_CONFIG_VALUE_0", "true");
        freehand_core::win::hide_console(&mut child);
        let output = child.output().expect("child test runs");
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            output.status.success(),
            "child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
