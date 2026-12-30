//! The installer ships one runtime (`freehand-rs.exe`): the core CLI is linked in-process, so core commands must
//! work from a directory that has no `freehand.exe` beside the executable.

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("fh-unified-{name}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn binary(name: &str) -> String {
    if cfg!(windows) {
        match name {
            "freehand-rs" => "freehand-rs.exe".to_string(),
            _ => "freehand.exe".to_string(),
        }
    } else {
        name.to_string()
    }
}

/// A home whose only route has spent its daily budget: any task run is refused by the routing pool before it starts.
fn exhausted_pool_home(name: &str) -> PathBuf {
    let home = scratch(&format!("{name}-home"));
    std::fs::write(
        home.join("extras.json"),
        r#"{
  "setup_version": 1,
  "default_route": "gw",
  "routes": [
    { "name": "gw", "provider": "openai-chat", "api_base": "http://127.0.0.1:1/v1", "model": "m", "priority": 0, "daily_budget": 0, "cooldown_s": 60 }
  ],
  "approval": { "enabled": false, "mode": "deny", "extra_patterns": [] }
}
"#,
    )
    .unwrap();
    home
}

/// Copy just `freehand-rs.exe` (the unified runtime) into an otherwise empty directory: no `freehand.exe` exists
/// beside it, and no `FREEHAND_BIN` is set, so any working core command must come from the linked-in core.
fn isolated_runtime(dir: &Path) -> PathBuf {
    let exe = dir.join(binary("freehand-rs"));
    std::fs::copy(env!("CARGO_BIN_EXE_freehand-rs"), &exe).expect("copy the unified runtime");
    assert!(
        !dir.join(binary("freehand")).exists(),
        "the isolated directory must not contain a separate freehand executable"
    );
    exe
}

#[test]
fn a_core_subcommand_runs_in_process_without_a_sibling_freehand_exe() {
    let dir = scratch("sessions");
    let exe = isolated_runtime(&dir);
    let home = scratch("sessions-home");
    let out = Command::new(&exe)
        .args(["sessions"])
        .env("FREEHAND_HOME", &home)
        .env_remove("FREEHAND_BIN")
        .output()
        .expect("run the unified runtime");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "exit {:?}: {stderr}", out.status.code());
    assert!(!stderr.contains("cannot find the core"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn web_flags_belong_to_the_core_cli_not_to_the_wrapper_status_page() {
    let dir = scratch("web-help");
    let exe = isolated_runtime(&dir);
    let home = scratch("web-help-home");
    let out = Command::new(&exe)
        .args(["web", "--help"])
        .env("FREEHAND_HOME", &home)
        .env_remove("FREEHAND_BIN")
        .output()
        .expect("run web --help");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "exit {:?}: {stderr}", out.status.code());
    assert!(
        stdout.contains("--background"),
        "the core web help is expected (not the wrapper status page), got: {stdout}{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn version_reports_the_unified_runtime() {
    let out = Command::new(env!("CARGO_BIN_EXE_freehand-rs"))
        .args(["--version"])
        .output()
        .expect("run --version");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "exit {:?}", out.status.code());
    assert_eq!(
        stdout.trim(),
        format!(
            "freehand-rs {} (embedded freehand core {})",
            freehand_core::APP_VERSION,
            freehand_core::PRODUCT_VERSION
        ),
        "--version and --help must name the same product version"
    );
    let help = Command::new(env!("CARGO_BIN_EXE_freehand-rs"))
        .args(["--help"])
        .output()
        .expect("run --help");
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(
        help.starts_with(&format!("freehand-rs {} ", freehand_core::APP_VERSION)),
        "the help line names the same product version as --version: {help}"
    );
}

/// A routing pool whose only route has spent its daily budget: any task run is refused before it starts. A core
/// subcommand stays a subcommand even when a global option comes before it (`--json sessions`, `--json web --help`).
#[test]
fn a_subcommand_after_a_global_option_is_not_routed() {
    let dir = scratch("global-option");
    let exe = isolated_runtime(&dir);
    let home = exhausted_pool_home("global-option");
    for words in [
        vec!["sessions"],
        vec!["--json", "sessions"],
        vec!["--json", "web", "--help"],
    ] {
        let out = Command::new(&exe)
            .args(&words)
            .env("FREEHAND_HOME", &home)
            .env_remove("FREEHAND_BIN")
            .output()
            .expect("run the unified runtime");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{words:?} must not go through the routing pool: exit {:?}: {stderr}",
            out.status.code()
        );
        assert!(!stderr.contains("routing-pool"), "{words:?}: {stderr}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

/// 0.2.1 added `update --rollback` as a core subcommand. It must be forwarded unchanged and must not be intercepted
/// by the routing pool, even when every pool route is unavailable.
#[test]
fn update_rollback_reaches_the_embedded_core_even_when_the_pool_is_exhausted() {
    let dir = scratch("update-rollback");
    let exe = isolated_runtime(&dir);
    let home = exhausted_pool_home("update-rollback");
    let out = Command::new(&exe)
        .args(["update", "--rollback"])
        .env("FREEHAND_HOME", &home)
        .env_remove("FREEHAND_BIN")
        .env_remove("FREEHAND_UPDATE_MANIFEST")
        .env_remove("FREEHAND_MANAGED_UPDATE")
        .env_remove("FREEHAND_PIP_UPDATE")
        .output()
        .expect("run update --rollback");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("Rollback requires a managed install.sh installation."),
        "the embedded core's rollback error is expected, got: {stderr}"
    );
    assert!(!stderr.contains("routing-pool"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}

/// 0.2.1 background updates re-run this executable with `FREEHAND_MANAGED_UPDATE` / `FREEHAND_PIP_UPDATE` and no
/// arguments. The core handles that entry before CLI parsing, so the wrapper must not let an exhausted routing pool
/// stop the updater child.
#[test]
fn background_update_children_bypass_the_wrapper() {
    let dir = scratch("update-child");
    let exe = isolated_runtime(&dir);
    for marker in ["FREEHAND_MANAGED_UPDATE", "FREEHAND_PIP_UPDATE"] {
        let home = exhausted_pool_home(&format!("update-child-{marker}"));
        let out = Command::new(&exe)
            .env("FREEHAND_HOME", &home)
            .env(marker, "not-a-version")
            .env_remove("FREEHAND_BIN")
            .env_remove("FREEHAND_UPDATE_MANIFEST")
            .env_remove("FREEHAND_MANAGED_UPDATE")
            .env_remove("FREEHAND_PIP_UPDATE")
            .env(marker, "not-a-version")
            .output()
            .expect("run the background updater child");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{marker}: {stderr}");
        assert!(
            !stderr.contains("routing-pool"),
            "{marker} must bypass the routing pool, got: {stderr}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An empty environment marker (set but "") is not an update child. With an exhausted pool, `--version` must still
/// be handled by the wrapper instead of jumping into the core's internal updater entry.
#[test]
fn empty_update_markers_do_not_trigger_the_internal_entry() {
    let dir = scratch("update-empty");
    let exe = isolated_runtime(&dir);
    let home = exhausted_pool_home("update-empty");
    for marker in ["FREEHAND_MANAGED_UPDATE", "FREEHAND_PIP_UPDATE"] {
        let out = Command::new(&exe)
            .args(["--version"])
            .env("FREEHAND_HOME", &home)
            .env_remove("FREEHAND_BIN")
            .env_remove("FREEHAND_MANAGED_UPDATE")
            .env_remove("FREEHAND_PIP_UPDATE")
            .env(marker, "")
            .output()
            .expect("run --version with an empty update marker");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{marker}= must not enter the core's internal updater: {stderr}"
        );
        assert!(
            stdout.starts_with("freehand-rs "),
            "{marker}= must leave --version to the wrapper, got: {stdout}{stderr}"
        );
        assert!(!stderr.contains("routing-pool"), "{stderr}");

        // The empty marker must also be stripped before the embedded core sees it; otherwise `status` would enter
        // the core's internal updater and exit 1 without running the subcommand.
        let status = Command::new(&exe)
            .args(["status"])
            .env("FREEHAND_HOME", &home)
            .env_remove("FREEHAND_BIN")
            .env_remove("FREEHAND_MANAGED_UPDATE")
            .env_remove("FREEHAND_PIP_UPDATE")
            .env(marker, "")
            .output()
            .expect("run status with an empty update marker");
        let status_err = String::from_utf8_lossy(&status.stderr);
        let status_out = String::from_utf8_lossy(&status.stdout);
        assert!(
            status_out.contains("Not signed in"),
            "{marker}= must run the status subcommand, not the internal updater: {status_out}{status_err}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}
