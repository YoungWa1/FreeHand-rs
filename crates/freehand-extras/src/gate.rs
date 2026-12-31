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

/// The pure danger rules and the mode predicates live in `freehand-core::gate` so the web routes (`!command` and
/// terminal input) can apply the same policy the model's bash tool does.
pub use freehand_core::gate::{danger, display_safe, first_line, mode_is_known};

// ----------------------------------------------------------------------------------------------------------------------
// Option-aware classification (F49)

/// Whether this approval configuration installs the gate (`deny` and `ask` both do; `yolo`/`off` do not).
pub fn enforces(approval: &Approval) -> bool {
    freehand_core::gate::enforces_policy(approval.enabled, &approval.mode)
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
    // The decision applies to the whole command, so the person must be able to read the whole command. A command too
    // large to show is refused rather than truncated (a short harmless first line must never hide a later payload).
    const ASK_MAX_CHARS: usize = 16_000;
    const ASK_MAX_LINES: usize = 200;
    let lines = command.lines().count().max(1);
    if command.chars().count() > ASK_MAX_CHARS || lines > ASK_MAX_LINES {
        let _ = writeln!(
            output,
            "\n[freehand-rs gate] dangerous command ({reason}) is too long to show in full ({} lines, {} characters).\n\
             Refusing without prompting: split the command into smaller steps, or rerun with `freehand-rs --yolo ...` \
             if the whole command is intended.",
            lines,
            command.chars().count()
        );
        let _ = output.flush();
        return false;
    }
    let _ = write!(
        output,
        "
[freehand-rs gate] dangerous command ({reason}): {}
Allow this command? [y/N] (60 s without an answer = no): ",
        display_safe(command)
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

/// Locate the real shell while ignoring our own executable (the gate must never exec itself). The search order
/// is the core's own `locate_shell`, so the gate finds the same Git Bash / bash / sh the bash tool would use;
/// `FREEHAND_REAL_BASH` is deliberately not consulted (a child-writable variable must not choose the bypass).
fn locate_real_shell<G>(getenv: G, me: Option<&Path>) -> Option<PathBuf>
where
    G: Fn(&str) -> Option<std::ffi::OsString>,
{
    let is_file = |path: &Path| path.is_file() && !me.is_some_and(|me| path.canonicalize().ok().as_deref() == Some(me));
    // `locate_shell` falls back to the literal name `bash` when no shell exists; the gate needs an actual file so
    // it can refuse before starting the model (rather than failing every command later with 127).
    let shell = freehand_agent::bash::locate_shell(&getenv, is_file);
    shell.is_file().then_some(shell)
}

pub fn resolve_real_bash() -> Option<PathBuf> {
    let me = std::env::current_exe().ok().and_then(|path| path.canonicalize().ok());
    locate_real_shell(|name| std::env::var_os(name), me.as_deref())
}

/// Run the gate for one `-lc <command>` invocation and return the exit code of the real shell.
pub fn run(args: &[String]) -> i32 {
    let Some(real) = resolve_real_bash() else {
        eprintln!("[freehand-rs gate] the real shell was not found (FREEHAND_REAL_BASH); command not executed");
        return 127;
    };
    let command = args.get(1).cloned().unwrap_or_default();
    // 0.2.2.2: the lane enforces the immutable policy snapshot the launcher handed over in
    // `FREEHAND_GATE_POLICY`, never a file the model's shell could rewrite while the session runs. Only a gate
    // invoked without a snapshot (e.g. someone pointing FREEHAND_BASH at this executable by hand) falls back to
    // `extras.json`. Both paths fail closed on bad input.
    let policy = match std::env::var_os(freehand_core::gate::GATE_POLICY_ENV) {
        Some(raw) => match raw.to_str().map(freehand_core::gate::GatePolicy::from_json) {
            Some(Ok(policy)) => policy,
            Some(Err(error)) => {
                eprintln!("[freehand-rs gate] invalid gate policy snapshot ({error}); refusing to run the command");
                return 126;
            }
            None => {
                eprintln!("[freehand-rs gate] gate policy snapshot is not valid UTF-8; refusing to run the command");
                return 126;
            }
        },
        None => match freehand_routing::config::load(&freehand_session::paths::home()) {
            Ok(extras) => freehand_core::gate::GatePolicy {
                enabled: extras.approval.enabled,
                mode: extras.approval.mode,
                extra_patterns: extras.approval.extra_patterns,
            },
            Err(error) => {
                eprintln!("[freehand-rs gate] cannot read extras.json ({error}); refusing to run the command");
                return 126;
            }
        },
    };
    let approval = Approval {
        enabled: policy.enabled,
        mode: policy.mode.clone(),
        extra_patterns: policy.extra_patterns.clone(),
    };
    // B-1（2026-12-24）：子进程可写的 FREEHAND_EXTRAS_YOLO 不得作为授权开关（--yolo 由启动器决定不装门）。
    let yolo = false;
    let mut asked = false;
    let blocked = refusal_with(
        &approval,
        &command,
        &approval.extra_patterns,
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
    // The internal plumbing variables must not reach the model's shell (the gate's child), or a command could read
    // the policy snapshot or re-enter the gate with altered settings.
    match Command::new(&real)
        .args(args)
        .env_remove(freehand_core::gate::GATE_POLICY_ENV)
        .env_remove("FREEHAND_BASH")
        .env_remove("FREEHAND_REAL_BASH")
        .env_remove("FREEHAND_EXTRAS_YOLO")
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("[freehand-rs gate] could not start {}: {error}", real.display());
            127
        }
    }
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
    fn the_gate_modes_are_explicit_and_ask_is_enforced() {
        assert!(mode_is_known("deny") && mode_is_known("ask") && mode_is_known("yolo") && mode_is_known("off"));
        assert!(!mode_is_known("askk"));
        let mut approval = Approval::default();
        assert!(enforces(&approval), "the gate is enabled by default");
        approval.enabled = true;
        approval.mode = "ask".into();
        assert!(enforces(&approval), "ask installs the gate");
        approval.mode = "deny".into();
        assert!(enforces(&approval));
        approval.mode = "yolo".into();
        assert!(!enforces(&approval));
        approval.mode = "unknown".into();
        assert!(
            !enforces(&approval),
            "unknown modes never silently install a permissive gate"
        );
    }

    #[test]
    fn the_gate_is_off_unless_enabled_and_yolo_or_mode_override_it() {
        let extra: Vec<String> = Vec::new();
        assert!(refusal(&Approval::default(), "rm -rf /", &extra, false).is_some());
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

    #[test]
    fn the_real_shell_lookup_skips_the_gate_executable_itself() {
        let me = std::env::current_exe().unwrap().canonicalize().unwrap();
        let dir = std::env::temp_dir().join(format!("fh-extras-gate-shell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join(if cfg!(windows) { "bash.exe" } else { "bash" });
        std::fs::write(&fake, b"").unwrap();
        let picked = locate_real_shell(
            |name| match name {
                "FREEHAND_BASH" => Some(me.clone().into_os_string()),
                "PATH" => Some(dir.clone().into_os_string()),
                _ => None,
            },
            Some(&me),
        )
        .expect("a real shell must be found after skipping the wrapper");
        assert_ne!(
            picked.canonicalize().unwrap(),
            me,
            "FREEHAND_BASH pointing at the wrapper must not resolve back to it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
