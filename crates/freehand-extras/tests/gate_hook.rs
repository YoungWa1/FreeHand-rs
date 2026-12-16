//! The approval gate is reached through the runtime's `FREEHAND_BASH` hook: the model's bash tool runs
//! `<shell> -lc <command>`, so pointing the hook at `freehand-rs` makes the wrapper the gate.

use std::process::Command;

fn work_home(name: &str, extras: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-extras-hook-{}-{name}", std::process::id()));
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
