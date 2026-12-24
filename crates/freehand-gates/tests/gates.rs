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
    let code = acceptance::run(&repo_root(), &["--strict".to_string()]);
    assert_eq!(code, 0, "acceptance gate reported auto-fail or a modelling mismatch");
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
    let _ = std::fs::remove_dir_all(&empty);
}
