//! M8 gitflow acceptance: the header's one button follows the branch's state, row by row.
//!
//! `test_gitflow.test_summary_lists_every_local_branch_even_beyond_two_hundred` parametrizes fourteen states of the branch; each row's `(label, action, hint)` here
//! comes from running `gitflow.quick_action` in `E:\Agent\FreeHand\.venv` (`tests/fixtures/gitflow/generate.py`),
//! never from a hand-written expectation. The function is pure — it decides from a state the runtime has gathered —
//! and the git commands that gather that state are not part of this port (see the module docs).

use std::path::Path;

use serde_json::Value;

use freehand_workbench::gitflow;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("gitflow")
        .join("expected-quick-action.json");
    let raw = std::fs::read_to_string(&path).expect("read the quick-action fixture");
    serde_json::from_str(&raw).expect("parse the quick-action fixture")
}

fn label_of(action: &gitflow::QuickAction) -> Option<&str> {
    action.action.as_deref()
}

#[test]
fn the_quick_action_follows_the_branch_row_by_row() {
    let cases = fixture();
    let cases = cases.as_array().expect("the quick-action cases");
    assert!(
        cases.len() >= 14,
        "the upstream table has fourteen rows, the fixture has {}",
        cases.len()
    );
    for (index, case) in cases.iter().enumerate() {
        let state = &case["state"];
        let found = gitflow::quick_action(state);
        let want_label = case["label"].as_str().expect("a label");
        assert_eq!(found.label, want_label, "row {index}: label for {}", case["override"]);
        let want_action = case["action"].as_str();
        assert_eq!(
            label_of(&found),
            want_action,
            "row {index}: action for {}",
            case["override"]
        );
        let want_hint = case["hint"].as_str();
        assert_eq!(
            found.hint.as_deref(),
            want_hint,
            "row {index}: hint for {}",
            case["override"]
        );
        // `test_gitflow.test_summary_lists_every_local_branch_even_beyond_two_hundred`: an actionable row has no hint, and a hint row has no action.
        assert_eq!(
            found.action.is_none(),
            found.hint.is_some(),
            "row {index}: an action and a hint are exclusive"
        );
    }
}

#[test]
fn every_row_names_a_button() {
    let cases = fixture();
    for (index, case) in cases.as_array().expect("the quick-action cases").iter().enumerate() {
        let found = gitflow::quick_action(&case["state"]);
        assert!(!found.label.is_empty(), "row {index} has a label");
        assert!(!found.label.trim().is_empty(), "row {index}'s label is not blank");
    }
}

#[test]
fn a_non_repository_asks_for_a_commit_with_a_reason() {
    let found = gitflow::quick_action(&serde_json::json!({"repo": false}));
    assert_eq!(found.label, "Commit");
    assert_eq!(found.action, None);
    assert_eq!(found.hint.as_deref(), Some("This folder is not a Git repository."));
}

#[test]
fn a_detached_head_asks_to_switch_branch_first() {
    let found = gitflow::quick_action(&serde_json::json!({"repo": true, "branch": "", "changes": 1}));
    assert_eq!(
        found.hint.as_deref(),
        Some("Switch to a branch first (the repository is on a detached HEAD).")
    );
}
