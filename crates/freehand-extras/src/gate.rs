//! Approval gate for the `bash` tool, installed without touching the runtime: `freehand-rs` is placed in
//! `FREEHAND_BASH` (the runtime's documented shell-location hook) with `-lc <command>`, refuses a dangerous command,
//! and otherwise execs the real shell kept in `FREEHAND_REAL_BASH`.
//!
//! Policy comes from `extras.json` (`approval.enabled`, `approval.mode`: `"deny"` refuses, `"yolo"` allows, `"off"` is
//! the same as disabled). `--yolo` on the launcher sets `FREEHAND_EXTRAS_YOLO=1` for this run only. The gate does not
//! ask questions: the bash tool runs with stdin closed, so an unattended refusal is the only honest answer.

use std::path::{Path, PathBuf};
use std::process::Command;

use freehand_routing::config::Approval;

/// Substring rules (lower-cased command vs lower-cased pattern). The list errs on the side of refusing and is
/// deliberately short: it is a seat belt, not a sandbox (`docs/26` §1).
pub const RULES: &[(&str, &str)] = &[
    ("rm -rf", "recursive forced delete"),
    ("rm -fr", "recursive forced delete"),
    ("rm -r -f", "recursive forced delete"),
    ("remove-item -recurse", "PowerShell recursive delete"),
    ("rmdir /s", "recursive directory delete"),
    ("del /f /s /q", "forced recursive delete"),
    ("mkfs", "filesystem format"),
    ("dd if=", "raw disk write"),
    ("format c:", "system drive format"),
    ("diskpart", "disk partitioning"),
    ("bcdedit", "boot configuration change"),
    ("vssadmin delete", "shadow copy deletion"),
    ("reg add", "registry write"),
    ("reg delete", "registry delete"),
    ("shutdown", "power off / restart"),
    ("restart-computer", "power off / restart"),
    ("stop-computer", "power off / restart"),
    ("chmod -r 777 /", "permission change on root"),
    ("> /dev/sd", "raw block device write"),
    (":(){", "fork bomb"),
    ("git push --force", "force push (publishes history)"),
    ("git push -f", "force push (publishes history)"),
    ("npm publish", "package publish (external)"),
    ("cargo publish", "package publish (external)"),
];

/// First matching danger rule for `command` (case-insensitive), including the person's extra substrings.
pub fn danger(command: &str, extra: &[String]) -> Option<String> {
    let lower = command.to_ascii_lowercase();
    for (pattern, reason) in RULES {
        if lower.contains(pattern) {
            return Some((*reason).to_string());
        }
    }
    for pattern in extra {
        if !pattern.is_empty() && lower.contains(&pattern.to_ascii_lowercase()) {
            return Some(format!("custom rule `{pattern}`"));
        }
    }
    None
}

/// `Some(reason)` when this command must be refused under `approval`; `yolo` is the `--yolo` override for one run.
pub fn refusal(command: &str, approval: &Approval, extra: &[String], yolo: bool) -> Option<String> {
    if yolo || !approval.enabled || approval.mode == "yolo" || approval.mode == "off" {
        return None;
    }
    danger(command, extra)
}

/// Locate the real shell while ignoring our own executable (the gate must never exec itself).
pub fn resolve_real_bash() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("FREEHAND_REAL_BASH") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let me = std::env::current_exe().ok().and_then(|path| path.canonicalize().ok());
    let skip = |path: &Path| {
        me.as_ref()
            .is_some_and(|me| path.canonicalize().ok().as_ref() == Some(me))
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for base in [
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\Program Files\Git\usr\bin\bash.exe",
            r"C:\Program Files (x86)\Git\bin\bash.exe",
            r"C:\Program Files (x86)\Git\usr\bin\bash.exe",
        ] {
            candidates.push(PathBuf::from(base));
        }
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                if !dir.to_string_lossy().to_ascii_lowercase().contains("system32") {
                    candidates.push(dir.join("bash.exe"));
                }
            }
        }
    } else {
        for name in ["bash", "sh"] {
            if let Some(path) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&path) {
                    candidates.push(dir.join(name));
                }
            }
        }
    }
    candidates.into_iter().find(|path| path.is_file() && !skip(path))
}

/// Run the gate for one `-lc <command>` invocation and return the exit code of the real shell.
pub fn run(args: &[String]) -> i32 {
    let Some(real) = resolve_real_bash() else {
        eprintln!("[freehand-rs gate] the real shell was not found (FREEHAND_REAL_BASH); command not executed");
        return 127;
    };
    let command = args.get(1).cloned().unwrap_or_default();
    let extras = freehand_routing::config::load(&freehand_session::paths::home()).unwrap_or_default();
    let yolo = std::env::var("FREEHAND_EXTRAS_YOLO")
        .map(|value| value == "1")
        .unwrap_or(false);
    if let Some(reason) = refusal(&command, &extras.approval, &extras.approval.extra_patterns, yolo) {
        eprintln!(
            "[freehand-rs gate] refused dangerous command ({reason}): {}\n\
             <command not executed. If it is truly intended, rerun with `freehand-rs --yolo ...`>",
            first_line(&command)
        );
        return 126;
    }
    match Command::new(&real).args(args).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("[freehand-rs gate] could not start {}: {error}", real.display());
            127
        }
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Approval {
        Approval {
            enabled: true,
            mode: "deny".into(),
            extra_patterns: Vec::new(),
        }
    }

    #[test]
    fn dangerous_commands_are_recognised_case_insensitively() {
        assert!(danger("RM -RF /tmp/x", &[]).is_some());
        assert!(danger("git status && git push --force origin main", &[]).is_some());
        assert!(danger("Remove-Item -Recurse -Force C:\\x", &[]).is_some());
        assert!(danger("echo hi > /dev/sda", &[]).is_some());
        assert!(danger("mkfs.ext4 /dev/sdb", &[]).is_some());
    }

    #[test]
    fn ordinary_commands_and_mentions_are_not_flagged() {
        assert!(danger("cargo test -p freehand-core", &[]).is_none());
        assert!(danger("ls -la && cat README.md", &[]).is_none());
        assert!(danger("rm notes.txt", &[]).is_none());
    }

    #[test]
    fn custom_patterns_match_as_substrings() {
        assert_eq!(
            danger("deploy --production now", &["--production".into()]).as_deref(),
            Some("custom rule `--production`")
        );
    }

    #[test]
    fn the_gate_is_off_unless_enabled_and_yolo_or_mode_override_it() {
        let extra: Vec<String> = Vec::new();
        assert!(refusal("rm -rf /", &Approval::default(), &extra, false).is_none());
        assert!(refusal("rm -rf /", &on(), &extra, false).is_some());
        assert!(refusal("rm -rf /", &on(), &extra, true).is_none());
        let allow = Approval {
            enabled: true,
            mode: "yolo".into(),
            extra_patterns: Vec::new(),
        };
        assert!(refusal("rm -rf /", &allow, &extra, false).is_none());
        let off = Approval {
            enabled: true,
            mode: "off".into(),
            extra_patterns: Vec::new(),
        };
        assert!(refusal("rm -rf /", &off, &extra, false).is_none());
        assert!(refusal("cargo test", &on(), &extra, false).is_none());
    }
}
