//! Approval gate for the `bash` tool, installed without touching the runtime: `freehand-rs` is placed in
//! `FREEHAND_BASH` (the runtime's documented shell-location hook) with `-lc <command>`, refuses a dangerous command,
//! and otherwise execs the real shell kept in `FREEHAND_REAL_BASH`.
//!
//! Policy comes from `extras.json` (`approval.enabled`, `approval.mode`: `"deny"` refuses, `"ask"` prompts on the
//! controlling terminal and allows only an explicit y within 60 s (no terminal = refuse), `"yolo"` allows, `"off"` is the same as disabled). `--yolo` on the launcher sets `FREEHAND_EXTRAS_YOLO=1` for this run only.
//! The bash tool runs with stdin closed, which is why `ask` opens /dev/tty or CONIN.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use freehand_routing::config::Approval;

/// Substring rules (lower-cased command vs lower-cased pattern). The list errs on the side of refusing and is
/// deliberately short: it is a seat belt, not a sandbox (`docs/26` §1).
pub const RULES: &[(&str, &str)] = &[
    ("rm -rf", "recursive forced delete"),
    ("rm -fr", "recursive forced delete"),
    ("rm -r -f", "recursive forced delete"),
    ("rm -r --force", "recursive forced delete"),
    ("rm --recursive --force", "recursive forced delete"),
    ("rm --recursive -f", "recursive forced delete"),
    ("remove-item -recurse", "PowerShell recursive delete"),
    ("rmdir /s", "recursive directory delete"),
    ("del /f /s /q", "forced recursive delete"),
    ("mkfs", "filesystem format"),
    ("dd if=", "raw disk write"),
    ("format c:", "system drive format"),
    ("format d:", "drive format"),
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
    // Matching runs on the raw text and on a whitespace-collapsed copy (X F11): `rm  -rf` with a double space or a
    // tab used to slip through.
    let spaced = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    for (pattern, reason) in RULES {
        // `--force-with-lease` is the safe force-push; it is not the `--force` this rule means.
        if matches!(*pattern, "git push --force" | "git push -f") && lower.contains("--force-with-lease") {
            continue;
        }
        if lower.contains(pattern) || spaced.contains(pattern) {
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
///
/// `mode: "ask"` asks `confirm` ("approve this dangerous command?") and allows only a true answer; the production
/// `confirm` prompts on the controlling terminal, and an absent terminal or a timeout is a refusal.
#[cfg(test)]
pub fn refusal(approval: &Approval, command: &str, extra: &[String], yolo: bool) -> Option<String> {
    refusal_with(approval, command, extra, yolo, &mut |_, _| false)
}

/// [`refusal`] with an injected confirmation for `mode: "ask"`.
pub fn refusal_with(
    approval: &Approval,
    command: &str,
    extra: &[String],
    yolo: bool,
    confirm: &mut dyn FnMut(&str, &str) -> bool,
) -> Option<String> {
    if yolo || !approval.enabled || approval.mode == "yolo" || approval.mode == "off" {
        return None;
    }
    let reason = danger(command, extra)?;
    if approval.mode == "ask" && confirm(command, &reason) {
        return None;
    }
    Some(reason)
}

/// The controlling terminal for a `mode: "ask"` prompt. The bash tool's own stdin is closed (null), so the prompt
/// must open the console directly; when the process has none (headless, service, tests, piped shell) this is `None`.
#[cfg(unix)]
fn open_tty() -> Option<(File, File)> {
    let file = OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
    let input = file.try_clone().ok()?;
    Some((input, file))
}

#[cfg(windows)]
fn open_tty() -> Option<(File, File)> {
    let input = OpenOptions::new().read(true).write(true).open("CONIN$").ok()?;
    let output = OpenOptions::new().write(true).open("CONOUT$").ok()?;
    Some((input, output))
}

#[cfg(not(any(unix, windows)))]
fn open_tty() -> Option<(File, File)> {
    None
}

/// Ask the person at the controlling terminal. Anything other than an explicit `y` within 60 s is a refusal.
fn ask_on_terminal(command: &str, reason: &str) -> bool {
    let Some((input, mut output)) = open_tty() else {
        return false;
    };
    let _ = write!(
        output,
        "
[freehand-rs gate] dangerous command ({reason}): {}
Allow this command? [y/N] (60 s without an answer = no): ",
        first_line(command)
    );
    let _ = output.flush();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(input);
        let mut line = String::new();
        let read = reader.read_line(&mut line).is_ok();
        let _ = tx.send(read && line.trim().eq_ignore_ascii_case("y"));
    });
    matches!(rx.recv_timeout(Duration::from_secs(60)), Ok(true))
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
    // Fail closed (X F4): a broken extras.json used to fall back to the default "approval off" and let every
    // dangerous command through silently.
    let extras = match freehand_routing::config::load(&freehand_session::paths::home()) {
        Ok(extras) => extras,
        Err(error) => {
            eprintln!("[freehand-rs gate] cannot read extras.json ({error}); refusing to run the command");
            return 126;
        }
    };
    let yolo = std::env::var("FREEHAND_EXTRAS_YOLO")
        .map(|value| value == "1")
        .unwrap_or(false);
    let mut asked = false;
    let blocked = refusal_with(
        &extras.approval,
        &command,
        &extras.approval.extra_patterns,
        yolo,
        &mut |command, reason| {
            asked = true;
            ask_on_terminal(command, reason)
        },
    );
    if let Some(reason) = blocked {
        let hint = if asked {
            "The terminal prompt got no `y` answer (declined, timed out, or no terminal). Rerun with `freehand-rs --yolo ...` to allow it for this run."
        } else {
            "If it is truly intended, rerun with `freehand-rs --yolo ...`"
        };
        eprintln!(
            "[freehand-rs gate] refused dangerous command ({reason}): {}\n<command not executed. {hint}>",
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
        assert!(refusal(&Approval::default(), "rm -rf /", &extra, false).is_none());
        assert!(refusal(&on(), "rm -rf /", &extra, false).is_some());
        assert!(refusal(&on(), "rm -rf /", &extra, true).is_none());
        let allow = Approval {
            enabled: true,
            mode: "yolo".into(),
            extra_patterns: Vec::new(),
        };
        assert!(refusal(&allow, "rm -rf /", &extra, false).is_none());
        let off = Approval {
            enabled: true,
            mode: "off".into(),
            extra_patterns: Vec::new(),
        };
        assert!(refusal(&off, "rm -rf /", &extra, false).is_none());
        assert!(refusal(&on(), "cargo test", &extra, false).is_none());
    }

    #[test]
    fn ask_mode_only_allows_an_explicit_yes_and_other_modes_never_prompt() {
        let extra: Vec<String> = Vec::new();
        let ask = Approval {
            enabled: true,
            mode: "ask".into(),
            extra_patterns: Vec::new(),
        };
        let mut prompts = 0;
        let blocked = refusal_with(&ask, "rm -rf /tmp/x", &extra, false, &mut |command, reason| {
            prompts += 1;
            assert!(command.contains("rm -rf"));
            assert!(reason.contains("recursive"));
            true
        });
        assert!(blocked.is_none(), "an explicit yes allows the command");
        assert_eq!(prompts, 1);
        let denied = refusal_with(&ask, "rm -rf /tmp/x", &extra, false, &mut |_, _| false);
        assert!(denied.is_some(), "a no or timeout refuses it");
        let mut deny_prompts = 0;
        let blocked = refusal_with(&on(), "rm -rf /tmp/x", &extra, false, &mut |_, _| {
            deny_prompts += 1;
            true
        });
        assert!(blocked.is_some(), "deny mode ignores any confirmation");
        assert_eq!(deny_prompts, 0);
        assert!(
            refusal_with(&ask, "cargo test", &extra, false, &mut |_, _| false).is_none(),
            "safe commands never ask"
        );
        assert!(
            refusal_with(&ask, "rm -rf /tmp/x", &extra, true, &mut |_, _| false).is_none(),
            "--yolo skips the prompt"
        );
    }
}
