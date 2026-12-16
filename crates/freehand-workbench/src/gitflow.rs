//! The header's Git button: the one next action the branch's state suggests.
//!
//! Ported from `gitflow.quick_action` (`quick_action`), the decision table `test_gitflow.test_summary_lists_every_local_branch_even_beyond_two_hundred` pins. This
//! file holds only that pure decision; every git command it reasons about — `summary`, `commit_all`, `push`,
//! `create_pr`, `new_worktree`, `merge_back`, the pull-request cache — lives in `workbench::flow`, where the HTTP
//! actions call it. A state the caller passes keeps the shape `summary()` returns (`gitflow.quick_action`).

use serde_json::Value;

use crate::export::py_truthy;

/// What the header's button says, does, and explains (`{"label", "action", "hint"}`).
///
/// `action` is `None` for a hint: the button is disabled and `hint` says why. Upstream returns a dict with `hint`
/// only on that branch, so the field is optional in the JSON contract too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickAction {
    pub label: String,
    pub action: Option<String>,
    pub hint: Option<String>,
}

impl QuickAction {
    fn hint(label: &str, why: &str) -> QuickAction {
        QuickAction {
            label: label.to_string(),
            action: None,
            hint: Some(why.to_string()),
        }
    }

    fn run(label: &str, action: &str) -> QuickAction {
        QuickAction {
            label: label.to_string(),
            action: Some(action.to_string()),
            hint: None,
        }
    }
}

/// `gitflow.summary`: what most people do next with the branch, after the state of the branch.
///
/// The input is `summary()`'s dict: `repo`, `branch`, `changes`, `remote`, `upstream`, `ahead`, `behind`,
/// `default`, `pr` (`{"state": "OPEN"|…}` or null). Python reads several of them with `[...]`, so they are expected
/// to be present; a missing one is treated as absent rather than panicking.
pub fn quick_action(state: &Value) -> QuickAction {
    let value = |key: &str| state.get(key);
    let truthy = |key: &str| py_truthy(value(key));

    if !truthy("repo") {
        return QuickAction::hint("Commit", "This folder is not a Git repository.");
    }
    let branch = state.get("branch").and_then(Value::as_str).unwrap_or_default();
    if branch.is_empty() {
        return QuickAction::hint(
            "Commit",
            "Switch to a branch first (the repository is on a detached HEAD).",
        );
    }
    let open_pr = state
        .get("pr")
        .filter(|pr| py_truthy(Some(pr)))
        .and_then(|pr| pr.get("state"))
        .map(|state| state.as_str().unwrap_or_default().to_uppercase() == "OPEN")
        .unwrap_or(false);
    let on_default = state.get("default").and_then(Value::as_str) == Some(branch);
    if truthy("changes") {
        if !truthy("remote") || truthy("behind") {
            return QuickAction::run("Commit", "commit");
        }
        if open_pr || on_default {
            return QuickAction::run("Commit & push", "commit-push");
        }
        return QuickAction::run("Commit, push & PR", "commit-push-pr");
    }
    if !truthy("remote") {
        return QuickAction::hint("Commit", "Nothing to commit, and no remote to push to.");
    }
    if truthy("behind") && truthy("ahead") {
        return QuickAction::hint(
            "Sync",
            "The branch and its upstream have diverged: pull or rebase in the terminal.",
        );
    }
    if truthy("behind") {
        return QuickAction::run("Pull", "pull");
    }
    if truthy("ahead") {
        if open_pr || on_default {
            return QuickAction::run("Push", "push");
        }
        return QuickAction::run("Push & create PR", "push-pr");
    }
    if open_pr {
        return QuickAction::run("View PR", "view-pr");
    }
    if !on_default && truthy("upstream") {
        return QuickAction::run("Create PR", "pr");
    }
    QuickAction::hint("Up to date", "Nothing to commit or push.")
}
