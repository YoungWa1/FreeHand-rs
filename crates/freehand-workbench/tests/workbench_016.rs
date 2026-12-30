//! 0.1.6 workbench/gitflow: read-only Git runs no program the repository's config names, a filter-disabled change
//! is marked `unchecked`, and a push goes to the one refspec the person confirmed.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use freehand_workbench::workbench::{self, flow};

mod common;

use common::Scratch;

fn git_output(cwd: &Path, args: &[&str]) -> std::process::Output {
    freehand_core::win::command("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git is installed")
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = git_output(cwd, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn repo(cwd: &Path) {
    fs::create_dir_all(cwd).expect("repo dir");
    git(cwd, &["init", "-q"]);
    git(cwd, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    fs::write(cwd.join("a.txt"), "one\n").expect("file");
    git(cwd, &["add", "."]);
    git(cwd, &["commit", "-q", "-m", "initial"]);
}

fn pushable(scratch: &Scratch) -> (PathBuf, PathBuf) {
    let cwd = scratch.dir("project");
    repo(&cwd);
    let remote = scratch.dir("remote.git");
    git(&remote, &["init", "-q", "--bare"]);
    git(&cwd, &["remote", "add", "origin", &remote.to_string_lossy()]);
    git(&cwd, &["switch", "-q", "-c", "feature"]);
    fs::write(cwd.join("b.txt"), "b\n").expect("file");
    git(&cwd, &["add", "."]);
    git(&cwd, &["commit", "-q", "-m", "b"]);
    (cwd, remote)
}

fn ref_sha(repo: &Path, reference: &str) -> String {
    git(repo, &["rev-parse", reference]).trim().to_string()
}

#[test]
fn status_disables_filters_and_marks_filtered_changes_unchecked() {
    let scratch = Scratch::new("filters");
    let cwd = scratch.dir("project");
    repo(&cwd);
    fs::write(cwd.join(".gitattributes"), "*.txt filter=evil\n").expect("attributes");
    git(&cwd, &["add", ".gitattributes"]);
    git(&cwd, &["commit", "-q", "-m", "attributes"]);
    git(
        &cwd,
        &[
            "config",
            "filter.evil.clean",
            "/nonexistent/freehand-filter-that-cannot-run",
        ],
    );
    git(&cwd, &["config", "filter.evil.required", "true"]);
    fs::write(cwd.join("a.txt"), "two\n").expect("change");

    assert!(workbench::filters(&cwd).contains(&"evil".to_string()));
    let plain = git_output(&cwd, &["status", "--porcelain"]);
    assert!(
        !plain.status.success(),
        "plain git status runs the broken required filter"
    );

    let status = workbench::git_status(&cwd).expect("read-only status works");
    let row = status["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|row| row["path"] == "a.txt")
        .expect("a.txt row");
    assert_eq!(row["worktree"], "M");
    assert_eq!(row["unchecked"], true);

    // The repository's own config is left as it was.
    assert_eq!(
        git(&cwd, &["config", "filter.evil.clean"]).trim(),
        "/nonexistent/freehand-filter-that-cannot-run"
    );
}

#[test]
fn an_ordinary_change_is_not_marked_unchecked() {
    let scratch = Scratch::new("ordinary");
    let cwd = scratch.dir("project");
    repo(&cwd);
    fs::write(cwd.join("a.txt"), "changed\n").expect("change");
    fs::write(cwd.join("new.txt"), "new\n").expect("new");
    let status = workbench::git_status(&cwd).expect("status");
    let files = status["files"].as_array().expect("files");
    assert!(files
        .iter()
        .all(|row| row.get("unchecked").and_then(serde_json::Value::as_bool) != Some(true)));
}

#[test]
fn status_rows_reads_submodule_dirty_ignoring_changes() {
    let scratch = Scratch::new("rows");
    let cwd = scratch.dir("project");
    repo(&cwd);
    let names = workbench::filters(&cwd);
    let rows = workbench::status_rows(&cwd, &names).expect("rows");
    assert!(rows.is_empty());
}

#[test]
fn push_sends_only_the_confirmed_refspec() {
    let scratch = Scratch::new("push-target");
    let (cwd, remote) = pushable(&scratch);
    git(&cwd, &["config", "push.default", "matching"]);
    git(&cwd, &["push", "-q", "origin", "main"]);
    git(&cwd, &["switch", "-q", "main"]);
    git(&cwd, &["commit", "-q", "--allow-empty", "-m", "local main only"]);
    git(&cwd, &["switch", "-q", "feature"]);

    flow::push_with(&cwd, None, Some(&json!("origin/feature"))).expect("push");
    assert_eq!(ref_sha(&remote, "feature"), ref_sha(&cwd, "feature"));
    assert_ne!(ref_sha(&remote, "main"), ref_sha(&cwd, "main"));
}

#[test]
fn push_refuses_a_target_that_changed_after_confirming() {
    let scratch = Scratch::new("push-expect");
    let (cwd, _remote) = pushable(&scratch);
    flow::push(&cwd).expect("first push sets upstream");
    git(&cwd, &["commit", "-q", "--allow-empty", "-m", "more"]);
    let other = scratch.dir("other.git");
    git(&other, &["init", "-q", "--bare"]);
    git(&cwd, &["remote", "add", "elsewhere", &other.to_string_lossy()]);
    git(&cwd, &["config", "branch.feature.pushRemote", "elsewhere"]);

    let error = flow::push_with(&cwd, None, Some(&json!("origin/feature"))).expect_err("target changed");
    assert_eq!(error.status, 409);
    assert!(
        error.message.contains("changed to elsewhere/feature"),
        "{}",
        error.message
    );
    assert!(git(&other, &["for-each-ref"]).trim().is_empty());
}

#[test]
fn push_upstream_must_be_a_configured_remote_by_exact_name() {
    let scratch = Scratch::new("push-upstream");
    let (cwd, _remote) = pushable(&scratch);
    for name in ["--receive-pack=./evil.sh", "-o", "", "un known", "nope"] {
        let error = flow::push_with(&cwd, Some(&json!(name)), None).expect_err(name);
        assert!(
            error.message == "Invalid remote name." || error.message == "Choose a configured remote.",
            "{}",
            error.message
        );
    }
}

#[test]
fn push_ignores_a_receive_pack_the_repository_configures() {
    let scratch = Scratch::new("receive-pack");
    let (cwd, remote) = pushable(&scratch);
    git(
        &cwd,
        &["config", "remote.origin.receivepack", "/nonexistent/evil-receive-pack"],
    );
    flow::push(&cwd).expect("push uses git-receive-pack");
    assert_eq!(ref_sha(&remote, "feature"), ref_sha(&cwd, "feature"));
}

#[test]
fn push_rejects_a_branch_name_that_looks_like_an_option() {
    let scratch = Scratch::new("push-dash");
    let (cwd, _remote) = pushable(&scratch);
    fs::write(cwd.join("evil.sh"), "#!/bin/sh\ntouch PWNED_BY_GITFLOW_PUSH\n").expect("evil script");
    git(&cwd, &["update-ref", "refs/heads/-evil", "HEAD"]);
    git(&cwd, &["symbolic-ref", "HEAD", "refs/heads/-evil"]);

    let error = flow::push(&cwd).expect_err("invalid branch");
    assert_eq!(error.message, "Invalid branch name.");
    let error = flow::push_with(&cwd, Some(&json!("origin")), None).expect_err("invalid branch");
    assert_eq!(error.message, "Invalid branch name.");
    assert!(!cwd.join("PWNED_BY_GITFLOW_PUSH").exists());
}

#[test]
fn summary_and_status_report_where_a_push_goes() {
    let scratch = Scratch::new("push-to");
    let (cwd, _remote) = pushable(&scratch);
    assert_eq!(
        flow::summary(&cwd, false).expect("summary")["push_to"],
        "origin/feature"
    );
    flow::push(&cwd).expect("push sets upstream");
    assert_eq!(
        flow::summary(&cwd, false).expect("summary")["push_to"],
        "origin/feature"
    );
    assert_eq!(
        workbench::git_status(&cwd).expect("status")["push_to"],
        "origin/feature"
    );
}

#[test]
fn push_plan_names_the_tracked_remote_branch() {
    let scratch = Scratch::new("push-plan");
    let (cwd, _remote) = pushable(&scratch);
    let (branch, remote, into, track) = flow::push_plan(&cwd, None).expect("plan");
    assert_eq!(
        (branch.as_str(), remote.as_str(), into.as_str(), track),
        ("feature", "origin", "feature", true)
    );
    let error = flow::push_plan(&cwd, Some(&json!("--set-upstream"))).expect_err("option-looking remote");
    assert_eq!(error.message, "Invalid remote name.");
}

#[test]
fn a_branch_started_from_origin_main_is_not_pushed_onto_main() {
    for (push_default, into) in [(None, "feature"), (Some("upstream"), "main")] {
        let scratch = Scratch::new("push-track-main");
        let cwd = scratch.dir("work");
        repo(&cwd);
        let remote = scratch.dir("remote.git");
        git(&remote, &["init", "-q", "--bare"]);
        git(&cwd, &["remote", "add", "origin", &remote.to_string_lossy()]);
        git(&cwd, &["push", "-q", "origin", "main"]);
        git(&cwd, &["fetch", "-q", "origin"]);
        git(&cwd, &["switch", "-q", "-c", "feature", "--track", "origin/main"]);
        if let Some(push_default) = push_default {
            git(&cwd, &["config", "push.default", push_default]);
        }
        fs::write(cwd.join("a.txt"), "two\n").expect("change");
        git(&cwd, &["commit", "-q", "-am", "feature work"]);
        let shown = flow::summary(&cwd, false).expect("summary")["push_to"]
            .as_str()
            .expect("push_to")
            .to_string();
        assert_eq!(shown, format!("origin/{into}"));
        let (branch, remote_name, target, track) = flow::push_plan(&cwd, None).expect("plan");
        assert_eq!(
            (branch.as_str(), remote_name.as_str(), target.as_str(), track),
            ("feature", "origin", into, into == "feature")
        );
        flow::push_with(&cwd, None, Some(&json!(shown))).expect("push");
        assert_eq!(git(&remote, &["log", "-1", "--format=%s", into]).trim(), "feature work");
        assert_eq!(
            git(&cwd, &["rev-parse", "--abbrev-ref", "@{upstream}"]).trim(),
            format!("origin/{into}")
        );
        if into == "feature" {
            assert_eq!(git(&remote, &["log", "-1", "--format=%s", "main"]).trim(), "initial");
        }
    }
}
