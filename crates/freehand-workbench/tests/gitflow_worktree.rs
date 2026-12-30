//! `gitflow.branch_name` / `new_worktree` (`gitflow.new_worktree`): the worktree a new conversation can start in.
//!
//! The test builds a throwaway repository with an empty commit and passes its own home, so nothing is written under
//! the machine's `~/.freehand`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use freehand_workbench::workbench::flow;

mod common;

use common::run_git as git;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_root() -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("freehand-worktree-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp root");
    root
}

fn repository(root: &Path) -> PathBuf {
    let repo = root.join("project");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    repo
}

fn branches(repo: &Path) -> String {
    let out = freehand_core::win::command("git")
        .args(["for-each-ref", "--format=%(refname:short)", "refs/heads"])
        .current_dir(repo)
        .output()
        .expect("git");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_worktree_is_created_under_the_injected_home() {
    let root = temp_root();
    let home = root.join("home");
    let repo = repository(&root);

    let target = flow::new_worktree_under(&home, &repo, &json!("feature/login"), "").expect("worktree");

    assert!(target.is_dir(), "the worktree folder exists: {}", target.display());
    assert!(target.starts_with(home.join("worktrees").join("project")));
    let name = target.file_name().expect("name").to_string_lossy().into_owned();
    assert!(name.starts_with("feature-login-"), "the branch is slugged: {name}");
    assert!(
        branches(&repo).lines().any(|line| line == "feature/login"),
        "the branch exists in the repository"
    );
    let head = freehand_core::win::command("git")
        .args(["branch", "--show-current"])
        .current_dir(&target)
        .output()
        .expect("git");
    assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "feature/login");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_existing_branch_is_a_409_and_nothing_is_created() {
    let root = temp_root();
    let home = root.join("home");
    let repo = repository(&root);
    git(&repo, &["branch", "taken"]);

    let error = flow::new_worktree_under(&home, &repo, &json!("taken"), "").expect_err("the branch already exists");
    assert_eq!(error.status, 409);
    assert_eq!(
        error.message,
        "A branch named taken already exists. Choose another name."
    );
    assert!(!home.join("worktrees").exists(), "no folder was made");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn names_are_validated_like_the_source() {
    assert_eq!(flow::branch_name(Some(&json!("  topic  "))).expect("trimmed"), "topic");
    assert_eq!(
        flow::branch_name(Some(&json!("   "))).expect_err("blank").message,
        "Name the branch."
    );
    assert_eq!(
        flow::branch_name(None).expect_err("missing").message,
        "Name the branch."
    );
    assert_eq!(
        flow::branch_name(Some(&json!("-bad")))
            .expect_err("leading dash")
            .message,
        "Invalid branch name."
    );
    let long = "a".repeat(201);
    assert_eq!(
        flow::branch_name(Some(&json!(long))).expect_err("too long").message,
        "Invalid branch name."
    );
    assert!(flow::branch_name(Some(&json!("a".repeat(200)))).is_ok());
}

#[test]
fn a_file_in_a_sibling_worktree_is_related_but_an_unrelated_folder_is_not() {
    let root = temp_root();
    let repo = repository(&root);
    let sibling = root.join("sibling");
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "side", sibling.to_str().expect("utf-8")],
    );
    std::fs::write(sibling.join("picture.png"), b"png").expect("file");

    assert!(
        flow::in_related_worktree(&repo, &sibling.join("picture.png")),
        "a live worktree of the same repository is related"
    );
    assert!(
        !flow::in_related_worktree(&repo, &repo.join("picture.png")),
        "the main worktree is not a *related* one"
    );
    let other = root.join("other");
    std::fs::create_dir_all(&other).expect("other");
    std::fs::write(other.join("picture.png"), b"png").expect("file");
    assert!(
        !flow::in_related_worktree(&repo, &other.join("picture.png")),
        "a folder outside the repository is not related"
    );
    let _ = std::fs::remove_dir_all(&root);
}
