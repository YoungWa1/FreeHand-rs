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
