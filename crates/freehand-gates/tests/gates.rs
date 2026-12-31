//! The repository gates, run by `cargo test` with no task runner and no Python. `cargo test -p freehand-gates`
//! covers all three; the CI `check` job runs the static gate alone, the `gates` job builds `freehand-cli` first so
//! the acceptance runtime checks find the `freehand` binary.

use freehand_gates::{acceptance, check, guard, repo_root};

#[test]
fn repository_static_checks_pass() {
    let outcome = check::run(&repo_root());
    for note in &outcome.notes {
        println!("note: {note}");
    }
    assert!(
        outcome.problems.is_empty(),
        "repository static gate problems:\n  {}",
        outcome.problems.join("\n  ")
    );
}

#[test]
fn parity_guard_passes() {
    let code = guard::run(&repo_root(), &["--strict".to_string()]);
    assert_eq!(code, 0, "parity guard reported problems");
}

#[test]
fn acceptance_gate_passes() {
    let out = std::env::temp_dir().join(format!("fh-acceptance-gate-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let code = acceptance::run(
        &repo_root(),
        &[
            "--strict".to_string(),
            "--json".to_string(),
            "--out".to_string(),
            out.display().to_string(),
        ],
    );
    assert_eq!(code, 0, "acceptance gate reported auto-fail or a modelling mismatch");
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).expect("acceptance report written"))
            .expect("valid JSON report");
    let summary = &report["summary"];
    let criteria_count = report["criteria_count"].as_u64().unwrap_or(0);
    assert_eq!(
        criteria_count, 119,
        "docs/11 defines 119 criteria; changing the matrix needs an explicit baseline update: {report}"
    );
    assert_eq!(summary["auto-fail"], 0, "gate must not report auto-fail: {report}");
    assert_eq!(
        summary["existence"], 0,
        "existence is no longer a passing strength: {report}"
    );
    assert_eq!(
        summary["unknown"], 0,
        "no criterion may fall through to unknown: {report}"
    );
    let auto_pass = summary["auto-pass"].as_u64().unwrap_or(0);
    let manual = summary["manual"].as_u64().unwrap_or(0);
    let (min_auto_pass, max_manual) = if cfg!(windows) { (85, 34) } else { (78, 41) };
    assert!(
        auto_pass >= min_auto_pass,
        "auto-pass count regressed below the platform baseline {min_auto_pass}: {report}"
    );
    assert!(
        manual <= max_manual,
        "manual count grew above the platform ceiling {max_manual}: {report}"
    );
    assert_eq!(
        report["strict_all_blocked"].as_bool(),
        Some(summary["manual"].as_u64().unwrap_or(0) > 0),
        "strict-all blocks exactly on manual when existence/unknown/auto-fail are zero"
    );
    let baseline_path = repo_root().join("crates/freehand-gates/acceptance-baseline.json");
    let baseline_text = std::fs::read_to_string(&baseline_path).expect("acceptance baseline present");
    let baseline: serde_json::Value = serde_json::from_str(&baseline_text).expect("acceptance baseline is valid JSON");
    let regressions = acceptance::baseline_regressions(&report, &baseline);
    assert!(
        regressions.is_empty(),
        "acceptance grade regressed against acceptance-baseline.json:\n  {}",
        regressions.join("\n  ")
    );
    let _ = std::fs::remove_file(&out);
}

/// IT-5 负例自测：门禁不是恒真——空树（没有 README/docs/manifest/语料）必须报问题或非零退出。
#[test]
fn gates_fail_on_an_empty_tree() {
    let empty = std::env::temp_dir().join(format!("fh-gates-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty).unwrap();
    let check = check::run(&empty);
    assert!(
        !check.problems.is_empty(),
        "static gate must report problems on an empty tree"
    );
    assert_ne!(
        guard::run(&empty, &["--strict".to_string()]),
        0,
        "corpus guard must fail on an empty tree"
    );
    assert_ne!(
        acceptance::run(&empty, &["--strict".to_string()]),
        0,
        "acceptance gate must fail on an empty tree"
    );
    assert_ne!(
        acceptance::run(&empty, &["--strict-all".to_string()]),
        0,
        "acceptance --strict-all must fail on an empty tree"
    );
    let _ = std::fs::remove_dir_all(&empty);
}
