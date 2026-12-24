//! The approval gate is reached through the runtime's `FREEHAND_BASH` hook: the model's bash tool runs
//! `<shell> -lc <command>`, so pointing the hook at `freehand-rs` makes the wrapper the gate.

use std::process::Command;

fn work_home(name: &str, extras: &str) -> std::path::PathBuf {
    // Unique per call: the launcher tests run in parallel and two of them share a `name` (mode "ask" is used by
    // both the gate-install test and the --yolo test). A shared directory let one test delete and recreate the
    // home while the other wrapper was reading extras.json and running the fake core.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fh-extras-hook-{}-{name}-{sequence}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("extras.json"), extras).unwrap();
    dir
}

#[test]
fn a_dangerous_command_is_refused_through_the_freehand_bash_hook() {
    let exe = env!("CARGO_BIN_EXE_freehand-rs");
    // `resolve_real_bash` only checks that the configured path is a file; a refusal never starts it.
    let real = std::env::current_exe().unwrap();
    let home = work_home("deny", r#"{"approval":{"enabled":true,"mode":"deny"}}"#);
    let out = Command::new(exe)
        .args(["-lc", "rm -rf /"])
        .env("FREEHAND_HOME", &home)
        .env("FREEHAND_REAL_BASH", &real)
        .env_remove("FREEHAND_EXTRAS_YOLO")
        .output()
        .expect("run gate");
    assert_eq!(
        out.status.code(),
        Some(126),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("refused dangerous command"), "{stderr}");
    assert!(stderr.contains("not executed"), "{stderr}");
}

#[test]
fn with_the_gate_disabled_the_hook_runs_the_real_shell_instead_of_refusing() {
    let exe = env!("CARGO_BIN_EXE_freehand-rs");
    let real = std::env::current_exe().unwrap();
    let home = work_home("off", r#"{"approval":{"enabled":false}}"#);
    let out = Command::new(exe)
        .args(["-lc", "rm -rf /"])
        .env("FREEHAND_HOME", &home)
        .env("FREEHAND_REAL_BASH", &real)
        .env_remove("FREEHAND_EXTRAS_YOLO")
        .output()
        .expect("run gate");
    assert_ne!(out.status.code(), Some(126), "the disabled gate must not refuse");
}

/// A stand-in core binary for launcher tests: prints whether the wrapper installed the approval gate.
fn fake_core(home: &std::path::Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let path = home.join("fake-core.cmd");
        std::fs::write(
            &path,
            "@echo off
echo GATE=%FREEHAND_BASH%
echo GATE_REAL=%FREEHAND_REAL_BASH%
exit /b 0
",
        )
        .unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = home.join("fake-core.sh");
        std::fs::write(
            &path,
            "#!/bin/sh
printf 'GATE=%s\n' \"${FREEHAND_BASH:-}\"
printf 'GATE_REAL=%s\n' \"${FREEHAND_REAL_BASH:-}\"
",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

fn wrapper_run(mode: &str, extra_args: &[&str]) -> std::process::Output {
    let exe = env!("CARGO_BIN_EXE_freehand-rs");
    let real = std::env::current_exe().unwrap();
    let extras = format!(r#"{{"approval":{{"enabled":true,"mode":"{mode}"}}}}"#);
    let home = work_home(
        &format!("wrapper-{}", mode.replace(['/', '\\', ' ', '.'], "_")),
        &extras,
    );
    let core = fake_core(&home);
    let mut command = Command::new(exe);
    command
        .args(["--provider", "openai-chat", "-p", "noop"])
        .args(extra_args)
        .env("FREEHAND_HOME", &home)
        .env("FREEHAND_BIN", &core)
        .env("FREEHAND_REAL_BASH", &real)
        .env_remove("FREEHAND_EXTRAS_YOLO");
    command.output().expect("run wrapper")
}

fn gate_value(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| line.trim().strip_prefix("GATE=").map(str::to_string))
        .unwrap_or_else(|| {
            panic!(
                "fake core did not print GATE; stdout={:?}",
                String::from_utf8_lossy(&out.stdout)
            )
        })
}

#[test]
fn the_wrapper_installs_the_gate_for_both_deny_and_ask() {
    for mode in ["deny", "ask"] {
        let out = wrapper_run(mode, &[]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let value = gate_value(&out);
        assert!(
            value.ends_with("freehand-rs.exe") || value.ends_with("freehand-rs"),
            "mode {mode} must point FREEHAND_BASH at the wrapper, got {value:?}"
        );
        let forwarded = String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| line.trim().strip_prefix("GATE_REAL=").map(str::to_string))
            .expect("fake core must report GATE_REAL");
        assert!(
            forwarded.is_empty(),
            "mode {mode} must not export the real shell path to the model: {forwarded:?}"
        );
    }
}

#[test]
fn an_unknown_approval_mode_fails_closed_before_starting_the_core() {
    let out = wrapper_run("askk", &[]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown approval.mode"));
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("GATE="),
        "the core must not run"
    );
}

#[test]
fn yolo_bypasses_an_enabled_gate_for_this_run() {
    let out = wrapper_run("ask", &["--yolo"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(gate_value(&out), "", "--yolo must not install the gate");
}

fn fake_shell(home: &std::path::Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let path = home.join("fake-shell.cmd");
        std::fs::write(&path, "@echo off\r\necho REAL_SHELL_EXECUTED\r\nexit /b 0\r\n").unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = home.join("fake-shell.sh");
        std::fs::write(&path, "#!/bin/sh\necho REAL_SHELL_EXECUTED\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[test]
fn a_force_push_cannot_hide_behind_a_comment_mentioning_force_with_lease() {
    let exe = env!("CARGO_BIN_EXE_freehand-rs");
    let home = work_home("lease", r#"{"approval":{"enabled":true,"mode":"deny"}}"#);
    let real = fake_shell(&home);
    let run = |command: &str| {
        Command::new(exe)
            .args(["-lc", command])
            .env("FREEHAND_HOME", &home)
            .env("FREEHAND_REAL_BASH", &real)
            .env_remove("FREEHAND_EXTRAS_YOLO")
            .output()
            .expect("run gate")
    };
    let forced = run("git push --force origin main # --force-with-lease");
    assert_eq!(forced.status.code(), Some(126), "the destructive push must be refused");
    let lease = run("git push --force-with-lease origin main");
    assert_eq!(
        lease.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&lease.stderr)
    );
    assert!(String::from_utf8_lossy(&lease.stdout).contains("REAL_SHELL_EXECUTED"));
}
