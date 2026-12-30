//! Upstream 0.2.1 snapshot maintenance (`snapshot_gc.py`): stale temporary data, pin reconciliation, legacy
//! branches, unreadable history and trash pins.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

use freehand_workbench::snapshot_gc;
use freehand_workbench::snapshots::{self, Store};

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    user_home: PathBuf,
    workdir: PathBuf,
    session: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("fh-021-gc-{}-{nanos}-{tag}", std::process::id()));
        let home = root.join("home");
        let user_home = root.join("user");
        let workdir = root.join("work");
        let session = home.join("sessions").join("sess-a");
        for dir in [&user_home, &workdir, &session] {
            fs::create_dir_all(dir).expect("fixture directory");
        }
        let config = json!({"workdir": workdir.to_string_lossy()});
        fs::write(session.join("config.json"), config.to_string()).expect("config.json");
        Fixture {
            root,
            home,
            user_home,
            workdir,
            session,
        }
    }

    fn open(&self) -> Store {
        snapshots::open_under(&self.home, &self.user_home, &self.workdir, &self.session).expect("store opens")
    }

    fn write(&self, relative: &str, data: &[u8]) {
        let path = self.workdir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, data).expect("file written");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn store_git(store: &Store, args: &[&str]) -> String {
    let output = freehand_core::win::command("git")
        .arg(format!("--git-dir={}", store.dir.display()))
        .arg(format!("--work-tree={}", store.workdir.display()))
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn store_git_ok(store: &Store, args: &[&str]) -> bool {
    freehand_core::win::command("git")
        .arg(format!("--git-dir={}", store.dir.display()))
        .arg(format!("--work-tree={}", store.workdir.display()))
        .args(args)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn old_time() -> SystemTime {
    SystemTime::now() - Duration::from_secs(2 * 86_400)
}

#[allow(clippy::permissions_set_readonly_false)]
fn age_file(path: &Path, time: SystemTime) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).expect("metadata").permissions().mode();
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o200)).expect("writable");
    }
    #[cfg(windows)]
    {
        let mut permissions = fs::metadata(path).expect("metadata").permissions();
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).expect("writable");
    }
    let file = fs::OpenOptions::new().write(true).open(path).expect("open for mtime");
    file.set_modified(time).expect("set mtime");
}

fn age_objects(repo: &Path, time: SystemTime) {
    let objects = repo.join("objects");
    for entry in fs::read_dir(&objects).expect("objects dir") {
        let directory = entry.expect("entry").path();
        if !directory.is_dir() {
            continue;
        }
        let Some(name) = directory.file_name().map(|name| name.to_string_lossy().into_owned()) else {
            continue;
        };
        if name.len() != 2 {
            continue;
        }
        for child in fs::read_dir(&directory).expect("object fanout") {
            let path = child.expect("object").path();
            if path.is_file() {
                age_file(&path, time);
            }
        }
    }
}

/// Create an old commit on a tree and return its id, with git's own identity flags and old dates.
fn old_commit(store: &Store, tree: &str, message: &str) -> String {
    let child = freehand_core::win::command("git")
        .arg(format!("--git-dir={}", store.dir.display()))
        .arg(format!("--work-tree={}", store.workdir.display()))
        .args([
            "-c",
            "user.name=freehand",
            "-c",
            "user.email=freehand@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            tree,
            "-m",
            message,
        ])
        .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00 +0000")
        .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00 +0000")
        .stdin(Stdio::null())
        .output()
        .expect("git commit-tree runs");
    assert!(
        child.status.success(),
        "commit-tree: {}",
        String::from_utf8_lossy(&child.stderr)
    );
    String::from_utf8_lossy(&child.stdout).trim().to_string()
}

#[test]
fn gc_only_removes_stale_temporary_objects_and_dry_run_touches_nothing() {
    let fx = Fixture::new("stale");
    fx.write("a.txt", b"one\n");
    let store = fx.open();
    snapshots::checkpoint(&store, "first").expect("checkpoint");
    let directory = store.dir.join("objects").join("ff");
    fs::create_dir_all(&directory).unwrap();
    let stale = directory.join("tmp_obj_abcd12");
    let recent = directory.join("tmp_obj_new123");
    let other = directory.join("not_a_git_temp");
    for path in [&stale, &recent, &other] {
        fs::write(path, b"data").unwrap();
    }
    age_file(&stale, old_time());
    age_file(&other, old_time());
    let index_lock = store.dir.join("index.lock");
    fs::write(&index_lock, b"").unwrap();

    let dry = snapshot_gc::maintain_with(&store.dir, true, None);
    assert!(!dry.iter().any(|line| line.contains("skipped")), "{dry:?}");
    assert!(stale.exists(), "a dry run removes nothing");
    assert!(index_lock.exists(), "a dry run does not clear index.lock");

    let actions = snapshot_gc::maintain(&store.dir);
    assert!(!actions.iter().any(|line| line.contains("skipped")), "{actions:?}");
    assert!(!stale.exists(), "the stale temporary object is removed");
    assert!(recent.exists(), "a recent temporary object is kept");
    assert!(other.exists(), "a file that is not a git temporary object is kept");
}

#[test]
fn gc_skips_unknown_history_instead_of_guessing() {
    let fx = Fixture::new("unknown");
    fx.write("a.txt", b"one\n");
    let store = fx.open();
    let start = snapshots::checkpoint(&store, "first")
        .expect("checkpoint")
        .expect("a commit");
    fs::write(&store.index, b"truncated").unwrap();
    let actions = snapshot_gc::maintain(&store.dir);
    assert!(
        actions.iter().any(|line| line.contains("skipped")),
        "an unreadable index aborts collection: {actions:?}"
    );
    assert_eq!(
        store_git(&store, &["rev-parse", &format!("{}{start}", snapshot_gc::PIN)]).trim(),
        start
    );
}

#[test]
fn gc_removes_old_unused_pins_and_their_objects() {
    let fx = Fixture::new("unused");
    fx.write("note", b"recoverable\n");
    let store = fx.open();
    let start = snapshots::checkpoint(&store, "old")
        .expect("checkpoint")
        .expect("a commit");
    let old = old_commit(&store, &format!("{start}^{{tree}}"), "old snapshot");
    store_git(&store, &["update-ref", &format!("{}{old}", snapshot_gc::PIN), &old]);
    // The session no longer references the old pin.
    fs::write(&store.index, "[]\n").unwrap();
    age_objects(&store.dir, old_time());
    assert!(store_git_ok(&store, &["cat-file", "-e", &old]));

    let actions = snapshot_gc::maintain(&store.dir);
    assert!(!actions.iter().any(|line| line.contains("skipped")), "{actions:?}");
    assert!(!store_git_ok(
        &store,
        &["rev-parse", "--verify", "-q", &format!("{}{old}", snapshot_gc::PIN)]
    ));
    assert!(
        !store_git_ok(&store, &["cat-file", "-e", &old]),
        "the old commit is no longer reachable and is pruned: {actions:?}"
    );
}

#[test]
fn gc_keeps_pins_of_a_session_in_the_trash() {
    let fx = Fixture::new("trash");
    fx.write("note", b"recoverable\n");
    let store = fx.open();
    let start = snapshots::checkpoint(&store, "session")
        .expect("checkpoint")
        .expect("a commit");
    let reference = format!("{}{start}", snapshot_gc::PIN);
    assert_eq!(store_git(&store, &["rev-parse", &reference]).trim(), start);
    // Move the session to the trash: its pins stay live until the trash entry expires.
    let trash = fx.home.join("trash");
    fs::create_dir_all(&trash).unwrap();
    fs::rename(&fx.session, trash.join("sess-a")).unwrap();
    age_objects(&store.dir, old_time());
    let actions = snapshot_gc::maintain(&store.dir);
    assert!(!actions.iter().any(|line| line.contains("skipped")), "{actions:?}");
    assert_eq!(store_git(&store, &["rev-parse", &reference]).trim(), start);
    assert_eq!(store_git(&store, &["show", &format!("{start}:note")]), "recoverable\n");
}

#[test]
fn gc_respects_an_in_use_store() {
    let fx = Fixture::new("busy");
    fx.write("note", b"recoverable\n");
    let store = fx.open();
    snapshots::checkpoint(&store, "session").expect("checkpoint");
    let lock = store.dir.join("freehand.lock");
    fs::create_dir_all(&store.dir).unwrap();
    let held = freehand_core::lock::try_acquire_ordered(freehand_core::lock::LockKind::Home, &lock)
        .expect("test holds the store lock");
    let actions = snapshot_gc::maintain(&store.dir);
    assert!(
        actions.iter().any(|line| line.contains("skipped")),
        "a busy folder is skipped, not queued behind its next turn: {actions:?}"
    );
    drop(held);
    let actions = snapshot_gc::maintain(&store.dir);
    assert!(!actions.iter().any(|line| line.contains("skipped")), "{actions:?}");
}

#[test]
fn gc_migrates_a_legacy_branch_only_after_live_anchors_are_pinned() {
    let fx = Fixture::new("legacy");
    fx.write("note", b"old contents\n");
    let store = fx.open();
    let start = snapshots::checkpoint(&store, "live")
        .expect("checkpoint")
        .expect("a commit");
    // Simulate a pre-upgrade store where the default branch is the only reference to the ancestry.
    let legacy = old_commit(&store, &format!("{start}^{{tree}}"), "legacy tip");
    let branch = store_git(&store, &["symbolic-ref", "HEAD"]).trim().to_string();
    assert!(branch.starts_with("refs/heads/"), "{branch}");
    store_git(&store, &["update-ref", &branch, &legacy]);
    store_git(&store, &["update-ref", "-d", &format!("{}{start}", snapshot_gc::PIN)]);

    let actions = snapshot_gc::maintain(&store.dir);
    assert!(!actions.iter().any(|line| line.contains("skipped")), "{actions:?}");
    assert!(
        !store_git_ok(&store, &["rev-parse", "-q", "--verify", &branch]),
        "{actions:?}"
    );
    assert_eq!(
        store_git(&store, &["rev-parse", &format!("{}{start}", snapshot_gc::PIN)]).trim(),
        start
    );
    assert_eq!(store_git(&store, &["show", &format!("{start}:note")]), "old contents\n");
}
