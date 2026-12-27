//! `freehand-rs superagent ...` interception and config exit codes (SuperAgent design §2.4/§6.6/§8.1).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fh-superagent-cli-{}-{tag}-{sequence}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn home_with(tag: &str, extras: Option<&str>) -> PathBuf {
    let dir = temp_dir(tag);
    std::fs::write(dir.join("auth.json"), "{}").unwrap();
    if let Some(extras) = extras {
        std::fs::write(dir.join("extras.json"), extras).unwrap();
    }
    dir
}

fn freehand_rs() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_freehand-rs"));
    for key in [
        "FREEHAND_SUPERAGENT_STATE_DIR",
        "FREEHAND_SUPERAGENT_BIN",
        concat!("FREEHAND_EXTRAS_", "YOLO"),
        "FREEHAND_BIN",
    ] {
        command.env_remove(key);
    }
    command
}

fn run(args: &[&str], home: &Path) -> Output {
    freehand_rs()
        .args(args)
        .env("FREEHAND_HOME", home)
        .output()
        .expect("run freehand-rs")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json_stdout(out: &Output) -> serde_json::Value {
    serde_json::from_str(&stdout(out)).unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", stdout(out)))
}

const DENY_EXTRAS: &str = r#"{"approval":{"enabled":true,"mode":"deny"}}"#;

#[test]
fn help_and_unknown_superagent_commands() {
    let home = home_with("help", None);
    let out = run(&["superagent", "help"], &home);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("freehand-rs superagent <command>"),
        "{}",
        stdout(&out)
    );
    let out = run(&["superagent", "--help"], &home);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let out = run(&["superagent", "nope"], &home);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains("unknown superagent command `nope`"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn config_problems_exit_three_for_doctor_run_and_status() {
    let state = temp_dir("cfg-state");
    let home = home_with("cfg-home-missing", None);
    let state_s = state.to_string_lossy().into_owned();
    let home_s = home.to_string_lossy().into_owned();

    let out = run(
        &[
            "superagent",
            "doctor",
            "--dir",
            &state_s,
            "--freehand-home",
            &home_s,
            "--json",
        ],
        &home,
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let report = json_stdout(&out);
    assert_eq!(report["exitCode"], 3);
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "extras.json" && item["level"] == "error"),
        "{report}"
    );

    let out = run(
        &[
            "superagent",
            "run",
            "--dir",
            &state_s,
            "--freehand-home",
            &home_s,
            "--once",
        ],
        &home,
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(stderr(&out).contains("refusing to start Workers"), "{}", stderr(&out));
    assert!(stderr(&out).contains("extras.json"), "{}", stderr(&out));

    let out = run(
        &[
            "superagent",
            "status",
            "--dir",
            &state_s,
            "--freehand-home",
            &home_s,
            "--json",
        ],
        &home,
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let status = json_stdout(&out);
    assert_eq!(status["exitCode"], 3);
    assert!(
        status["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|problem| problem.as_str().unwrap().contains("extras.json")),
        "{status}"
    );

    // With extras.json present the configuration is satisfied; no daemon means 1, not 3.
    let ok_home = home_with("cfg-home-ok", Some(DENY_EXTRAS));
    let ok_s = ok_home.to_string_lossy().into_owned();
    let out = run(
        &[
            "superagent",
            "status",
            "--dir",
            &state_s,
            "--freehand-home",
            &ok_s,
            "--json",
        ],
        &ok_home,
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let status = json_stdout(&out);
    assert_eq!(status["exitCode"], 1);
    assert!(status["detail"].as_str().unwrap().contains("web.json"), "{status}");

    // Read commands work without a daemon or a Worker home; there are no Tickets yet.
    let out = run(&["superagent", "tickets", "--dir", &state_s, "--json"], &ok_home);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(json_stdout(&out)["tickets"], serde_json::json!([]));
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&ok_home);
}

#[test]
fn missing_identifiers_and_bad_filters_exit_nonzero() {
    let state = temp_dir("ops-state");
    let home = home_with("ops-home", Some(DENY_EXTRAS));
    let state_s = state.to_string_lossy().into_owned();
    let out = run(&["superagent", "tickets", "--dir", &state_s, "--state", "bogus"], &home);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let out = run(
        &["superagent", "show", "tk_missing", "--dir", &state_s, "--json"],
        &home,
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let out = run(&["superagent", "stop", "tk_missing", "--dir", &state_s], &home);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("no ticket tk_missing"), "{}", stderr(&out));
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn init_isolated_pins_the_home_and_doctor_run_once_succeed() {
    let state = temp_dir("init-state");
    let home = home_with("init-home", Some(DENY_EXTRAS));
    std::fs::write(home.join("config.json"), "{}").unwrap();
    let state_s = state.to_string_lossy().into_owned();
    let home_s = home.to_string_lossy().into_owned();
    let out = run(
        &[
            "superagent",
            "init",
            "--dir",
            &state_s,
            "--freehand-home",
            &home_s,
            "--isolated",
            "--json",
        ],
        &home,
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let report = json_stdout(&out);
    assert_eq!(report["homeSource"], "isolated");
    let isolated = state.join("home");
    assert_eq!(report["freehandHome"], serde_json::json!(isolated.to_string_lossy()));
    assert_eq!(report["problems"], serde_json::json!([]));
    for name in ["auth.json", "extras.json", "config.json"] {
        assert!(
            isolated.join(name).is_file(),
            "{name} not copied into the isolated home"
        );
    }
    let cfg: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(state.join("superagent.json")).unwrap()).unwrap();
    assert_eq!(
        cfg["executor"]["freehandHome"],
        serde_json::json!(isolated.to_string_lossy())
    );

    // doctor resolves the pinned isolated home: auth, extras/gate and trust are all satisfied.
    let out = run(&["superagent", "doctor", "--dir", &state_s, "--json"], &home);
    let report = if out.status.code() == Some(0) {
        json_stdout(&out)
    } else {
        panic!(
            "doctor exited {:?}: stdout {} stderr {}",
            out.status.code(),
            stdout(&out),
            stderr(&out)
        )
    };
    assert_eq!(report["exitCode"], 0, "{report}");
    assert!(
        !report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "extras.json" && item["level"] == "error"),
        "{report}"
    );
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "approval.gate" && item["level"] == "ok"),
        "{report}"
    );

    // run --once with a valid gate and an empty inbox completes and exits 0.
    let out = run(&["superagent", "run", "--dir", &state_s, "--once"], &home);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(stdout(&out).contains("ran"), "{}", stdout(&out));

    // .. and afterwards status reports 1 (no running daemon), not 3.
    let out = run(&["superagent", "status", "--dir", &state_s, "--json"], &home);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    let status = json_stdout(&out);
    assert_eq!(status["exitCode"], 1);
    assert_eq!(status["approval"], "deny");
    assert!(status["detail"].as_str().unwrap().contains("web.json"), "{status}");
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&home);
}
