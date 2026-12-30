//! Unit tests for the 0.2.1 snapshot limits. They live inside the crate so the thread-local overrides in
//! `limits.rs` (the Rust side of upstream's `monkeypatch.setattr(snapshots, "MAX_FILE_BYTES", …)`) can lower the
//! byte ceilings and disk floor without changing the public constants.

use super::limits::{with_limits, TestLimits};
use super::*;

struct Fx {
    root: PathBuf,
    home: PathBuf,
    user_home: PathBuf,
    work: PathBuf,
    session: PathBuf,
}

impl Fx {
    fn new(tag: &str) -> Fx {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("fh-021-unit-{}-{nanos}-{tag}", std::process::id()));
        let home = root.join("home");
        let user_home = root.join("user");
        let work = root.join("work");
        let session = root.join("sessions").join("sess-a");
        for dir in [&home, &user_home, &work, &session] {
            fs::create_dir_all(dir).expect("fixture directory");
        }
        Fx {
            root,
            home,
            user_home,
            work,
            session,
        }
    }

    fn open(&self) -> Store {
        open_under(&self.home, &self.user_home, &self.work, &self.session).expect("store opens")
    }

    fn write(&self, relative: &str, data: &[u8]) {
        let path = self.work.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, data).expect("file written");
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn store_git(store: &Store, args: &[&str]) -> String {
    let output = freehand_core::win::command("git")
        .arg(format!("--git-dir={}", store.dir.display()))
        .arg(format!("--work-tree={}", store.workdir.display()))
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "store git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn listed(store: &Store, commit: &str) -> Vec<String> {
    let mut rows: Vec<String> = store_git(store, &["ls-tree", "-r", "--name-only", commit])
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    rows.sort();
    rows
}

fn finish(fx: &Fx, store: &Store, start: &str) -> String {
    let report = diff(store, start, None, 0, "").expect("closing diff runs");
    let to = report["to"].as_str().expect("a commit id").to_string();
    finish_boundary(store, start, &to);
    let _ = fx;
    to
}

fn finish_boundary(store: &Store, start: &str, to: &str) {
    super::finish(store, start, to).expect("finish records the end");
}

#[test]
fn growing_file_is_not_a_deletion_even_when_forced() {
    let _limits = with_limits(TestLimits {
        max_file: Some(10),
        ..TestLimits::default()
    });
    let fx = Fx::new("growing");
    fx.write("video.bin", b"");
    fx.write("note", b"before");
    let store = fx.open();
    let start = checkpoint(&store, "download").unwrap().expect("start checkpoint");
    fx.write("video.bin", &[b'x'; 11]);
    fx.write("note", b"after");
    let report = diff(&store, &start, None, 4000, "").expect("closing diff");
    let files: Vec<&str> = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();
    assert_eq!(files, vec!["note"]);
    assert!(!report["patch"].as_str().unwrap_or("").contains("video.bin"));
    let to = report["to"].as_str().unwrap().to_string();
    super::finish(&store, &start, &to).unwrap();
    assert!(store_git(&store, &["ls-tree", &to, "--", "video.bin"])
        .trim()
        .is_empty());
    fx.write("video.bin", &[b'y'; 20]);
    assert!(restore_paths(&store, &start, &["video.bin".to_string()])
        .expect("single file restore")
        .is_empty());
    let (_, changes) = undo(&store, true, true).unwrap().expect("undo runs");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].status, "M");
    assert_eq!(changes[0].path, "note");
    assert_eq!(fs::read(fx.work.join("video.bin")).unwrap(), vec![b'y'; 20]);
    assert_eq!(fs::read(fx.work.join("note")).unwrap(), b"before");
}

#[test]
fn downloads_are_excluded_but_an_ordinary_document_is_saved() {
    let fx = Fx::new("downloads");
    for name in ["video.part", "file.crdownload", "file.download"] {
        fx.write(name, b"");
    }
    fx.write("data.csv", &vec![b'a'; 1_500_000]);
    let store = fx.open();
    let start = checkpoint(&store, "initial").unwrap().expect("checkpoint");
    assert_eq!(listed(&store, &start), vec!["data.csv"]);
    assert_eq!(MAX_FILE_BYTES, 10 * 1024 * 1024);
    assert_eq!(MAX_TURN_BYTES, 100 * 1024 * 1024);
    assert_eq!(MIN_FREE_BYTES, 512 * 1024 * 1024);
}

#[test]
fn budget_failure_does_not_publish_a_partial_checkpoint() {
    let _limits = with_limits(TestLimits {
        max_turn: Some(10),
        ..TestLimits::default()
    });
    let fx = Fx::new("budget");
    for name in ["a", "b"] {
        fx.write(name, b"123456");
    }
    let store = fx.open();
    assert!(checkpoint(&store, "too much").unwrap().is_none());
    assert!(store.entries().unwrap().is_empty());
    assert!(
        store.disabled_reason().as_deref().unwrap_or("").contains("budget"),
        "{:?}",
        store.disabled_reason()
    );
    fs::remove_file(fx.work.join("b")).unwrap();
    assert!(checkpoint(&store, "small").unwrap().is_some());
    fx.write("b", b"654321");
    assert!(checkpoint(&store, "only six new bytes").unwrap().is_some());
}

#[test]
fn no_new_snapshot_when_disk_space_is_low() {
    let fx = Fx::new("disk");
    fx.write("a", b"a");
    let store = fx.open();
    {
        let _limits = with_limits(TestLimits {
            min_free: Some(1_000_000_000_000_000_000),
            ..TestLimits::default()
        });
        assert!(checkpoint(&store, "low space").unwrap().is_none());
        assert!(
            store.disabled_reason().as_deref().unwrap_or("").contains("disk"),
            "{:?}",
            store.disabled_reason()
        );
    }
    {
        let _limits = with_limits(TestLimits {
            min_free: Some(0),
            ..TestLimits::default()
        });
        assert!(checkpoint(&store, "ok").unwrap().is_some());
    }
}

#[test]
fn turn_shares_one_budget_and_never_falls_back_to_unsafe_undo() {
    let _limits = with_limits(TestLimits {
        max_turn: Some(10),
        ..TestLimits::default()
    });
    let fx = Fx::new("turn-budget");
    fx.write("note", b"before");
    let store = fx.open();
    let start = checkpoint(&store, "before and after").unwrap().expect("checkpoint");
    fx.write("note", b"after");
    let error = diff(&store, &start, None, 0, "").expect_err("closing diff exceeds the turn budget");
    assert!(
        matches!(error, ExtrasError::Limit(ref message) if message.contains("budget")),
        "{error:?}"
    );
    assert!(!store.has_checkpoint(&start).unwrap());
    assert!(undo(&store, false, true).unwrap().is_none());
    assert_eq!(fs::read(fx.work.join("note")).unwrap(), b"after");
    assert!(checkpoint(&store, "recovered").unwrap().is_some());
}

#[test]
fn grown_after_turn_is_safe_even_in_force_and_single_file_restore() {
    let _limits = with_limits(TestLimits {
        max_file: Some(12),
        ..TestLimits::default()
    });
    let fx = Fx::new("grown-after");
    fx.write("notes.txt", b"original");
    let store = fx.open();
    let start = checkpoint(&store, "edit").unwrap().expect("checkpoint");
    fx.write("notes.txt", b"new");
    finish(&fx, &store, &start);
    let later = b"later changes".repeat(10);
    fx.write("notes.txt", &later);
    assert!(restore_paths(&store, &start, &["notes.txt".to_string()])
        .expect("single file restore")
        .is_empty());
    let (_, changes) = undo(&store, true, true).unwrap().expect("undo");
    assert!(changes.is_empty());
    assert_eq!(fs::read(fx.work.join("notes.txt")).unwrap(), later);
}

#[test]
fn legacy_restore_will_not_remove_a_directory_holding_an_omitted_file() {
    let fx = Fx::new("folder-blocked");
    fx.write("note", b"old");
    let store = fx.open();
    let start = checkpoint(&store, "folder replacement").unwrap().expect("checkpoint");
    fs::remove_file(fx.work.join("note")).unwrap();
    fs::create_dir(fx.work.join("note")).unwrap();
    fx.write("note/video.part", b"not in snapshots");
    let error = restore(&store, &start).expect_err("restore is blocked");
    assert!(matches!(error, ExtrasError::Blocked(_)), "{error:?}");
    assert_eq!(
        fs::read(fx.work.join("note").join("video.part")).unwrap(),
        b"not in snapshots"
    );
}

#[test]
fn history_bound_idle_expiry_and_truncation() {
    assert_eq!(MAX_CHECKPOINTS, 100);
    assert_eq!(RETENTION_DAYS, 30.0);
    let fx = Fx::new("history");
    let store = fx.open();
    let old = now() - 31.0 * 86_400.0;
    let entries: Vec<Checkpoint> = (0..102)
        .map(|index| Checkpoint {
            commit: format!("{:040x}", index + 1),
            label: format!("turn {index}"),
            time: old,
            owner: "sess-a".to_string(),
            bytes: Some(0),
            end: Some(format!("{:040x}", index + 1000)),
            end_time: Some(old),
        })
        .collect();
    store.save(&entries).unwrap();
    let raw = fs::read_to_string(&store.index).unwrap();
    let parsed: Vec<Value> = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed.len(), MAX_CHECKPOINTS);
    assert_eq!(parsed[0]["label"], "turn 2");
    assert_eq!(parsed[99]["label"], "turn 101");
    assert!(store.entries().unwrap().is_empty(), "31 idle days expire the history");
}

#[test]
fn nested_private_state_is_not_part_of_the_turn() {
    let fx = Fx::new("private");
    let work = fx.root.join("project");
    let home = work.join(".freehand");
    let session = home.join("sessions").join("sess-a");
    fs::create_dir_all(&session).unwrap();
    let internal = home.join("internal.txt");
    fs::write(&internal, b"before").unwrap();
    let store = open_under(&home, &fx.user_home, &work, &session).unwrap();
    // An old index may already track Freehand's files, even its own changing object store.
    store.git(&["init".into(), "-q".into()], true).unwrap();
    store
        .git(&["add".into(), "--".into(), ".freehand/internal.txt".into()], true)
        .unwrap();
    let start = checkpoint(&store, "make a file").unwrap().expect("checkpoint");
    assert!(store_git(&store, &["ls-tree", "-r", "--name-only", &start])
        .trim()
        .is_empty());
    fs::write(&internal, b"after").unwrap();
    fs::write(work.join("made.txt"), b"hi").unwrap();
    let report = diff(&store, &start, None, 4000, "").unwrap();
    let files: Vec<&str> = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();
    assert_eq!(files, vec!["made.txt"]);
    let to = report["to"].as_str().unwrap().to_string();
    super::finish(&store, &start, &to).unwrap();
    let (_, changes) = undo(&store, true, false).unwrap().expect("undo");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].status, "A");
    assert_eq!(changes[0].path, "made.txt");
    assert_eq!(fs::read(&internal).unwrap(), b"after");
}

#[test]
fn upgrade_reconsiders_old_one_mib_exclusions_but_respects_gitignore() {
    let fx = Fx::new("upgrade");
    fx.write("data.csv", &vec![b'v'; 1_500_000]);
    fx.write("secret.csv", b"ignored");
    fx.write(".gitignore", b"secret.csv\n");
    let store = fx.open();
    assert!(checkpoint(&store, "initial").unwrap().is_some());
    let exclude_path = store.dir.join("info").join("exclude");
    let previous = fs::read_to_string(&exclude_path).unwrap();
    fs::write(
        &exclude_path,
        format!("# git template\n{previous}/data.csv\n/secret.csv\n"),
    )
    .unwrap();
    store
        .git(
            &["update-index".into(), "--force-remove".into(), "data.csv".into()],
            true,
        )
        .unwrap();
    fs::remove_file(store.dir.join("bounded-index")).unwrap();
    let current = checkpoint(&store, "upgraded").unwrap().expect("checkpoint");
    let exclude = fs::read_to_string(&exclude_path).unwrap();
    assert!(exclude.starts_with("# git template\n"), "{exclude}");
    assert!(!exclude.contains("/data.csv"), "{exclude}");
    assert_eq!(listed(&store, &current), vec![".gitignore", "data.csv"]);
}

#[test]
fn git_baseline_is_borrowed_without_spending_the_turn_budget() {
    let _limits = with_limits(TestLimits {
        max_file: Some(100),
        max_turn: Some(12),
        ..TestLimits::default()
    });
    let fx = Fx::new("baseline");
    let git = |args: &[&str]| {
        let output = freehand_core::win::command("git")
            .args([
                "-c",
                "user.name=freehand",
                "-c",
                "user.email=freehand@localhost",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&fx.work)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    fx.write("project", &b"committed".repeat(10));
    fx.write("video.part", b"partial");
    fx.write("big", &b"big".repeat(100));
    fx.write("dirty", b"before");
    fx.write("local", b"not tracked here");
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    fx.write("dirty", b"a");
    fx.write(".gitignore", b"local\n");
    let project_index = fx.work.join(".git").join("index");
    let before = fs::read(&project_index).unwrap();
    let store = fx.open();
    let start = checkpoint(&store, "baseline").unwrap().expect("checkpoint");
    assert_eq!(listed(&store, &start), vec![".gitignore", "dirty", "project"]);
    assert_eq!(store_git(&store, &["show", &format!("{start}:dirty")]), "a");
    assert_eq!(fs::read(&project_index).unwrap(), before);
}

// ---- 0.2.1 left-out rules: a file ignored at the start is not a file the turn added --------------------------- //

#[test]
fn undo_keeps_files_that_were_ignored_when_the_turn_started() {
    for rules in [Some(&b"*.log\n"[..]), None] {
        let fx = Fx::new("ignored-start");
        fx.write(".gitignore", b".env\nnotes/\n");
        fx.write(".env", b"KEY=1\n");
        fx.write("notes/todo.md", b"mine\n");
        let store = fx.open();
        let start = checkpoint(&store, "start").unwrap().expect("checkpoint");
        finish(&fx, &store, &start);
        let c1 = checkpoint(&store, "change the rules").unwrap().expect("checkpoint");
        match rules {
            Some(rules) => fx.write(".gitignore", rules),
            None => {
                fs::remove_file(fx.work.join(".gitignore")).unwrap();
            }
        }
        fx.write("new.txt", b"agent\n");
        finish(&fx, &store, &c1);
        let mut changes: Vec<(String, String)> = changes_since_public(&store, &c1)
            .into_iter()
            .map(|change| (change.status, change.path))
            .collect();
        changes.sort();
        let expected = if rules.is_some() {
            vec![
                ("A".to_string(), "new.txt".to_string()),
                ("M".to_string(), ".gitignore".to_string()),
            ]
        } else {
            vec![
                ("A".to_string(), "new.txt".to_string()),
                ("D".to_string(), ".gitignore".to_string()),
            ]
        };
        assert_eq!(changes, expected);
        let preview: Vec<String> = preview_restore_to(&store, &c1)
            .unwrap()
            .iter()
            .filter_map(|row| row["path"].as_str().map(str::to_string))
            .collect();
        assert_eq!(preview, vec![".gitignore", "new.txt"]);
        undo(&store, true, false).unwrap().expect("undo");
        assert_eq!(fs::read(fx.work.join(".gitignore")).unwrap(), b".env\nnotes/\n");
        assert!(!fx.work.join("new.txt").exists());
        assert_eq!(fs::read(fx.work.join(".env")).unwrap(), b"KEY=1\n");
        assert_eq!(fs::read(fx.work.join("notes").join("todo.md")).unwrap(), b"mine\n");
    }
}

fn changes_since_public(store: &Store, commit: &str) -> Vec<Change> {
    store.changes_since(commit).expect("changes_since")
}

#[test]
fn going_back_several_turns_restores_a_formerly_ignored_file_as_far_as_it_is_known() {
    let fx = Fx::new("formerly-ignored");
    fx.write(".gitignore", b".env\n");
    fx.write(".env", b"KEY=1\n");
    let store = fx.open();
    let start = checkpoint(&store, "start").unwrap().expect("checkpoint");
    finish(&fx, &store, &start);
    let c1 = checkpoint(&store, "change the rules").unwrap().expect("checkpoint");
    fx.write(".gitignore", b"*.log\n");
    finish(&fx, &store, &c1);
    let c2 = checkpoint(&store, "remove it").unwrap().expect("checkpoint");
    fs::remove_file(fx.work.join(".env")).unwrap();
    finish(&fx, &store, &c2);
    restore_to(&store, &c1, true, false).unwrap();
    assert_eq!(fs::read(fx.work.join(".gitignore")).unwrap(), b".env\n");
    assert_eq!(fs::read(fx.work.join(".env")).unwrap(), b"KEY=1\n");
}

#[test]
fn undo_still_removes_new_files_beside_ignored_ones() {
    let fx = Fx::new("ignored-beside");
    fx.write(".gitignore", b"*.log\n");
    fx.write("logs/old.log", b"mine\n");
    let store = fx.open();
    let start = checkpoint(&store, "start").unwrap().expect("checkpoint");
    finish(&fx, &store, &start);
    let c1 = checkpoint(&store, "add files").unwrap().expect("checkpoint");
    fx.write(".gitignore", b"");
    fx.write("logs/new.txt", b"agent\n");
    fx.write("logs/new.log", b"agent\n");
    finish(&fx, &store, &c1);
    undo(&store, true, false).unwrap().expect("undo");
    let names: Vec<String> = fs::read_dir(fx.work.join("logs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["old.log"]);
    assert_eq!(fs::read(fx.work.join("logs").join("old.log")).unwrap(), b"mine\n");
}

#[test]
fn undo_keeps_the_files_of_a_repository_without_a_commit_whose_git_folder_was_removed() {
    let fx = Fx::new("removed-git");
    fx.write("a.txt", b"a\n");
    fx.write("inner/work.py", b"mine\n");
    let status = freehand_core::win::command("git")
        .args(["init", "-q"])
        .current_dir(fx.work.join("inner"))
        .status()
        .expect("git runs");
    assert!(status.success());
    let store = fx.open();
    let commit = checkpoint(&store, "remove .git").unwrap().expect("checkpoint");
    let removed = fx.root.join("removed-git-dir");
    fs::rename(fx.work.join("inner").join(".git"), &removed).unwrap();
    let end = diff(&store, &commit, None, 0, "").unwrap()["to"]
        .as_str()
        .unwrap()
        .to_string();
    super::finish(&store, &commit, &end).unwrap();
    undo(&store, true, false).unwrap().expect("undo");
    assert_eq!(fs::read(fx.work.join("inner").join("work.py")).unwrap(), b"mine\n");
}
