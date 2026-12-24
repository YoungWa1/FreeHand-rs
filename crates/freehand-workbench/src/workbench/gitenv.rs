use super::*;

pub(super) fn is_git_program(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("git") || name.eq_ignore_ascii_case("git.exe"))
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
        let Ok(output) = command
            .args(["config"])
            .args(scope)
            .args(["--includes", "--name-only", "--get-regexp", r"^(filter|merge|remote)\."])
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
    ];
    for key in local_git_config_keys(program, cwd) {
        let lower = key.to_ascii_lowercase();
        let last = lower.rsplit('.').next().unwrap_or("");
        let disguised_filter =
            lower.starts_with("filter.") && matches!(last, "clean" | "smudge" | "process" | "required");
        let disguised_merge = lower.starts_with("merge.") && matches!(last, "driver" | "recursive");
        if disguised_filter || disguised_merge {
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
