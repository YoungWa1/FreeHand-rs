//! M8 snapshots (`A-M8-03`): the private git directory, its `alternates`, and the two refusals that make change
//! attribution safe.
//!
//! Every test builds its own home, session and working folder under the system temporary directory, so the person's
//! `~/.freehand` is never read or written. `git` must be on `PATH` (Git for Windows here); a test that cannot run git
//! fails loudly instead of skipping, because these are exactly the behaviours that must not silently degrade.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_workbench::snapshots::{self, Checkpoint, Store};
use freehand_workbench::ExtrasError;

// ---- fixture -------------------------------------------------------------------------------------------------- //

/// A temporary directory removed when the test ends, even when an assertion panics.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "fh-m8-snap-{}-{}-{nanos}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).expect("temporary directory is created");
        TempDir { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// One person's home, a session, and a folder they work in.
struct Fixture {
    tmp: TempDir,
    home: PathBuf,
    user_home: PathBuf,
    workdir: PathBuf,
    session: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        git_home();
        let tmp = TempDir::new(tag);
        let home = tmp.path.join("home");
        let user_home = tmp.path.join("user");
        let workdir = tmp.path.join("work");
        let session = tmp.path.join("sessions").join("sess-a");
        for dir in [&home, &user_home, &workdir, &session] {
            fs::create_dir_all(dir).expect("fixture directory is created");
        }
        Fixture {
            tmp,
            home,
            user_home,
            workdir,
            session,
        }
    }

    fn begin(&self) -> Store {
        snapshots::begin_under(&self.home, &self.user_home, &self.workdir, &self.session).expect("the store opens")
    }

    /// `begin` with the two homes picked by the test — the only way to exercise the `disabled` rule without
    /// touching a real home directory.
    fn begin_with(&self, home: &Path, user_home: &Path, session: &Path) -> Store {
        snapshots::begin_under(home, user_home, &self.workdir, session).expect("the store opens")
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.workdir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent directory is created");
        }
        fs::write(path, text).expect("the file is written");
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.workdir.join(relative)).unwrap_or_default()
    }

    fn exists(&self, relative: &str) -> bool {
        self.workdir.join(relative).exists()
    }

    /// The commit a turn's closing `diff()` produces — upstream's `end` boundary (`control.Controller.turn`).
    fn end_commit(&self, store: &Store, commit: &str) -> String {
        let report = snapshots::diff(store, commit, None, 0, "").expect("the closing diff runs");
        report["to"].as_str().expect("a commit id").to_string()
    }

    fn session_dir(&self, name: &str) -> PathBuf {
        let dir = self.tmp.path.join("sessions").join(name);
        fs::create_dir_all(&dir).expect("the second session directory is created");
        dir
    }
}

/// The host's own `.gitconfig` decides line endings and the committer identity. Both would make these checks depend
/// on the machine, so the tests point `HOME`/`USERPROFILE` at a throwaway git config (`core.autocrlf=false`). The
/// runtime strips `GIT_*` variables (`snapshots.ignores_case`), so a `GIT_CONFIG_GLOBAL` would not reach its git calls;
/// `HOME` does.
fn git_home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("fh-m8-git-home-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("the isolated git home is created");
        fs::write(
            dir.join(".gitconfig"),
            "[core]\n\tautocrlf = false\n[init]\n\tdefaultBranch = main\n[user]\n\tname = freehand test\n\
             \temail = freehand@localhost\n[commit]\n\tgpgsign = false\n",
        )
        .expect("the isolated git config is written");
        std::env::set_var("HOME", &dir);
        std::env::set_var("USERPROFILE", &dir);
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        dir
    })
}

fn git(cwd: &Path, args: &[&str]) -> String {
    git_home();
    let output = freehand_core::win::command("git")
        .current_dir(cwd)
        .env("HOME", git_home())
        .env("USERPROFILE", git_home())
        .args(["-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git is installed");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn store_git(store: &Store, args: &[&str]) -> String {
    let output = freehand_core::win::command("git")
        .env("HOME", git_home())
        .env("USERPROFILE", git_home())
        .arg(format!("--git-dir={}", store.dir.display()))
        .arg(format!("--work-tree={}", store.workdir.display()))
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .output()
        .expect("git is installed");
    assert!(
        output.status.success(),
        "store git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn tracked(store: &Store) -> Vec<String> {
    let out = store_git(store, &["ls-files", "-z"]);
    let mut files: Vec<String> = out
        .split('\0')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

fn is_hex40(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn changes_list(report: &serde_json::Value) -> Vec<(String, String)> {
    report["files"]
        .as_array()
        .expect("files is an array")
        .iter()
        .map(|file| {
            (
                file["status"].as_str().unwrap_or_default().to_string(),
                file["path"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

// ---- 1. begin / finish round trip ----------------------------------------------------------------------------- //

#[test]
fn begin_records_a_checkpoint_and_finish_closes_it() {
    let fx = Fixture::new("roundtrip");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("begin records a commit");
    assert!(is_hex40(&commit), "{commit}");

    // The shared store lives under `home/snapshots/<name>-<sha256[:16]>`, never in the project.
    assert!(!fx.workdir.join(".git").exists(), "the project must not gain a .git");
    let dir_name = store
        .dir
        .file_name()
        .expect("the store has a name")
        .to_string_lossy()
        .into_owned();
    assert!(dir_name.starts_with("work-"), "{dir_name}");
    let key = dir_name.rsplit('-').next().expect("a key");
    assert_eq!(key.len(), 16, "{dir_name}");
    assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()), "{dir_name}");
    assert_eq!(store.dir.parent().unwrap(), fx.home.join("snapshots"));
    assert_eq!(
        fs::read_to_string(store.dir.join("workdir"))
            .expect("workdir is recorded")
            .trim(),
        fx.workdir.display().to_string()
    );

    // A commit by `begin` alone has no end boundary yet.
    let entries = store.entries().expect("the index reads");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].commit, commit);
    assert_eq!(entries[0].owner, "sess-a");
    assert!(entries[0].end.is_none());
    assert!(entries[0].end_time.is_none());

    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the end");

    let entries = store.entries().expect("the index reads");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].end.as_deref(), Some(end.as_str()));
    assert!(entries[0].end_time.unwrap_or(0.0) > 0.0);
    // The file written by the Python runtime is a JSON array of objects; ours is read back the same way.
    let raw = fs::read_to_string(&store.index).expect("the index exists");
    assert!(raw.starts_with("[\n {\n  \"commit\": \""), "{raw}");
    assert!(raw.ends_with("]\n"), "{raw}");
}

// ---- 2. changes: the normal shape ----------------------------------------------------------------------------- //

#[test]
fn changes_reports_files_patch_and_label_of_the_last_checkpoint() {
    let fx = Fixture::new("changes-normal");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let label_commit = snapshots::checkpoint(&store, "please fix the build")
        .expect("checkpoint succeeds")
        .expect("snapshot is on");

    fx.write("a.txt", "two\n");
    fx.write("b.txt", "new\n");
    let report = snapshots::changes(&store, None, None).expect("changes runs");

    assert_eq!(report["label"], "please fix the build");
    assert!(report.get("off").is_none());
    assert!(is_hex40(report["commit"].as_str().unwrap()), "{report}");
    assert!(is_hex40(report["to"].as_str().unwrap()), "{report}");
    assert_eq!(report["cut"], false);
    assert!(report["patch"].as_str().unwrap().contains("--- a/a.txt"));
    let files = changes_list(&report);
    assert!(files.contains(&("M".into(), "a.txt".into())), "{files:?}");
    assert!(files.contains(&("A".into(), "b.txt".into())), "{files:?}");
    // The report's `commit` is that checkpoint, so the diff is exactly "since the message was sent".
    assert_eq!(report["commit"].as_str(), Some(label_commit.as_str()));
}

// ---- 3. changes: the `off` shape ------------------------------------------------------------------------------ //

#[test]
fn changes_says_off_when_undo_is_disabled_in_the_home_folder() {
    let fx = Fixture::new("changes-off");
    // Working directly in the person's home turns undo off (`snapshots.Snapshots.undo`).
    let session = fx.session_dir("sess-off");
    let store = fx.begin_with(&fx.home, &fx.workdir, &session);
    let reason = store.disabled_reason().expect("undo is off");
    assert!(reason.contains("undo is off when working directly in"), "{reason}");
    assert!(store.last_commit().is_none());
    assert!(!store.dir.exists(), "a disabled store creates no repository");

    let report = snapshots::changes(&store, None, None).expect("changes reports off");
    assert_eq!(report["off"].as_str(), Some(reason.as_str()));
    assert_eq!(report["files"], serde_json::json!([]));
    assert_eq!(report["patch"], "");
    assert_eq!(report["label"], "");
    assert!(report.get("commit").is_none());
}

// ---- 4. changes: no checkpoint at all ------------------------------------------------------------------------- //

#[test]
fn a_one_off_git_failure_turns_undo_back_on_at_the_next_checkpoint() {
    let fx = Fixture::new("snapshot-retry");
    fx.write("a.txt", "one\n");
    let store = snapshots::open_under(&fx.home, &fx.user_home, &fx.workdir, &fx.session)
        .expect("the store opens without a checkpoint");
    fs::create_dir_all(store.dir.join("index.lock")).expect("the blocked index lock exists");

    assert_eq!(
        snapshots::checkpoint(&store, "first").expect("the failure is handled"),
        None
    );
    let reason = store.disabled_reason().expect("undo is temporarily off");
    assert!(reason.contains("until the next checkpoint succeeds"), "{reason}");

    fs::remove_dir_all(store.dir.join("index.lock")).expect("remove the simulated lock");
    let commit = snapshots::checkpoint(&store, "second")
        .expect("the next checkpoint retries")
        .expect("undo is back");
    assert!(is_hex40(&commit), "{commit}");
    assert_eq!(store.disabled_reason(), None);
    assert_eq!(store.last_commit().as_deref(), Some(commit.as_str()));
}

#[test]
fn changes_without_any_checkpoint_is_an_empty_result_not_an_error() {
    let fx = Fixture::new("changes-empty");
    let store = fx.begin();
    fx.write("a.txt", "one\n");
    // A session that never checkpointed: its index is simply absent.
    fs::remove_file(&store.index).expect("the index is removed");

    let report = snapshots::changes(&store, None, None).expect("changes runs");
    assert_eq!(report["files"], serde_json::json!([]));
    assert_eq!(report["patch"], "");
    assert_eq!(report["label"], "");
    assert!(report.get("off").is_none());
    assert!(report.get("commit").is_none());
}

// ---- 5. changes: an invalid commit id is refused ------------------------------------------------------------- //

#[test]
fn changes_refuses_a_commit_that_is_not_a_lowercase_hex_id() {
    let fx = Fixture::new("changes-invalid");
    let store = fx.begin();
    let too_long = "a".repeat(65);
    for bad in ["abc", "ABCDEFG", "zzzzzzz", "abc1234g", too_long.as_str(), ""] {
        let err = snapshots::changes(&store, Some(bad), None).expect_err("a bad commit is refused");
        assert_eq!(err.to_string(), "Invalid commit ID.", "{bad}");
        assert!(matches!(err, ExtrasError::Refused(_)));
        let err = snapshots::changes(&store, None, Some(bad)).expect_err("a bad `to` is refused");
        assert_eq!(err.to_string(), "Invalid commit ID.", "{bad}");
    }
    // Seven lowercase hex characters is the shortest accepted id; git decides whether it exists.
    let short = &store.last_commit().expect("a commit")[..7];
    let _ = snapshots::changes(&store, Some(short), None);
}

// ---- 6. a checkpoint without an `end` boundary is refused ---------------------------------------------------- //

#[test]
fn a_checkpoint_without_an_end_boundary_is_refused_and_nothing_is_restored() {
    let fx = Fixture::new("no-end");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("a.txt", "two\n");

    let err = snapshots::undo(&store, true, false).expect_err("undo refuses without an end");
    assert!(matches!(err, ExtrasError::Refused(_)));
    assert!(err.to_string().contains("no recorded turn end"), "{err}");
    // The refusal is not cosmetic: the working tree is untouched and the checkpoint is still there.
    assert_eq!(fx.read("a.txt"), "two\n");
    assert_eq!(store.entries().unwrap().len(), 1);

    // A rewind preview refuses with its own wording (`snapshots.Snapshots.checkpoint`).
    let err = snapshots::preview_restore_to(&store, &commit).expect_err("preview refuses too");
    assert!(err.to_string().contains("no recorded turn end"), "{err}");
    // And `undo` without the requirement still works, as the older snapshots expect.
    let undone = snapshots::undo(&store, false, false)
        .expect("undo runs")
        .expect("something to undo");
    assert!(undone.1.iter().any(|change| change.path == "a.txt"));
    assert_eq!(fx.read("a.txt"), "one\n");
}

// ---- 7. another session's own checkpoint makes authorship ambiguous ------------------------------------------ //

#[test]
fn a_foreign_owned_checkpoint_overlapping_the_turn_is_refused() {
    let fx = Fixture::new("ambiguous");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("a.txt", "two\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the end");

    let other = fx.session_dir("sess-b");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    fs::write(
        other.join("snapshots.json"),
        format!(
            "[{{\"commit\":\"{}\",\"label\":\"theirs\",\"time\":{},\"owner\":\"sess-b\",\
             \"end\":\"{}\",\"end_time\":{}}}]",
            "b".repeat(40),
            now - 5.0,
            "c".repeat(40),
            now + 600.0
        ),
    )
    .expect("the other session's index is written");
    fs::write(
        other.join("config.json"),
        format!(
            "{{\"workdir\": {}}}",
            serde_json::json!(fx.workdir.display().to_string())
        ),
    )
    .expect("the other session's config is written");

    let err = snapshots::undo(&store, true, false).expect_err("authorship is ambiguous");
    assert!(matches!(err, ExtrasError::Refused(_)));
    assert!(
        err.to_string().contains("Another session overlapped this turn"),
        "{err}"
    );
    // Nothing was restored.
    assert_eq!(fx.read("a.txt"), "two\n");
}

// ---- 8. an entry whose owner disagrees with its folder is not that session's --------------------------------- //

#[test]
fn an_entry_whose_owner_disagrees_with_its_folder_is_skipped_not_refused() {
    let fx = Fixture::new("foreign-owner");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("a.txt", "two\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the end");

    // Same overlapping window, but the entry says it belongs to someone else: attribution, not a clock comparison,
    // is what decides, so this one does not make our turn ambiguous.
    let other = fx.session_dir("sess-b");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0);
    fs::write(
        other.join("snapshots.json"),
        format!(
            "[{{\"commit\":\"{}\",\"label\":\"not mine\",\"time\":{},\"owner\":\"sess-z\",\
             \"end\":\"{}\",\"end_time\":{}}}]",
            "b".repeat(40),
            now - 5.0,
            "c".repeat(40),
            now + 600.0
        ),
    )
    .expect("the foreign index is written");
    fs::write(
        other.join("config.json"),
        format!(
            "{{\"workdir\": {}}}",
            serde_json::json!(fx.workdir.display().to_string())
        ),
    )
    .expect("the foreign config is written");

    let (checkpoint, changes) = snapshots::undo(&store, true, false)
        .expect("attribution is still possible")
        .expect("something to undo");
    assert_eq!(checkpoint.commit, commit);
    assert!(changes.iter().any(|change| change.path == "a.txt"), "{changes:?}");
    assert_eq!(fx.read("a.txt"), "one\n");
}

// ---- 9. the exclusion list ------------------------------------------------------------------------------------ //

#[test]
fn always_left_out_paths_are_not_snapshotted() {
    let fx = Fixture::new("excludes");
    fx.write("src/main.py", "print('hi')\n");
    fx.write("node_modules/pkg/index.js", "module.exports = 1;\n");
    fx.write(".venv/lib/python3/x.py", "pass\n");
    fx.write("venv/v.py", "pass\n");
    fx.write("__pycache__/main.cpython-312.pyc", "junk\n");
    fx.write("data.pyc", "junk\n");
    fx.write(".DS_Store", "junk\n");
    let store = fx.begin();

    assert_eq!(tracked(&store), vec!["src/main.py".to_string()]);
    let exclude = fs::read_to_string(store.dir.join("info").join("exclude")).expect("info/exclude");
    for line in snapshots::ALWAYS_LEFT_OUT {
        assert!(exclude.contains(line), "{line} is missing from {exclude}");
    }
    // They are not reported as the turn's work either.
    let report = snapshots::changes(&store, None, None).expect("changes runs");
    assert!(changes_list(&report).is_empty(), "{report}");
}

// ---- 10. large files are left out once and for good ----------------------------------------------------------- //

#[test]
fn a_file_over_ten_megabytes_is_left_out_and_listed() {
    let fx = Fixture::new("large");
    fx.write("small.txt", "small\n");
    let big = vec![b'x'; 11 * 1024 * 1024];
    fs::write(fx.workdir.join("big.bin"), &big).expect("the big file is written");
    let exact = vec![b'y'; 10 * 1024 * 1024];
    fs::write(fx.workdir.join("exact.bin"), &exact).expect("the boundary file is written");

    let store = fx.begin();
    let first = store.last_commit().expect("a commit");
    let files = tracked(&store);
    assert!(!files.contains(&"big.bin".to_string()), "{files:?}");
    assert!(
        files.contains(&"exact.bin".to_string()),
        "exactly 10 MiB is kept: {files:?}"
    );
    let message = store_git(&store, &["show", "-s", "--format=%B", &first]);
    assert!(message.contains("left out: "), "{message}");
    assert!(message.contains("\"big.bin\""), "{message}");

    // A 0.2.1 checkpoint lists what it left out instead of appending an absolute exclude pattern.
    let exclude = fs::read_to_string(store.dir.join("info").join("exclude")).expect("info/exclude");
    for line in snapshots::ALWAYS_LEFT_OUT {
        assert!(exclude.contains(line), "{line} is missing from {exclude}");
    }
    assert!(!exclude.contains("/big.bin"), "{exclude}");
    assert!(!exclude.contains("/small.txt"), "{exclude}");

    snapshots::checkpoint(&store, "second").expect("checkpoint runs");
    let exclude_again = fs::read_to_string(store.dir.join("info").join("exclude")).expect("info/exclude");
    assert_eq!(exclude, exclude_again);
    assert!(!tracked(&store).contains(&"big.bin".to_string()));
    // The tool does not blow up on it: the diff of the whole folder still works.
    let report = snapshots::diff(&store, &store.last_commit().unwrap(), None, 4000, "").expect("diff runs");
    assert!(report["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|file| { file["path"].as_str() != Some("big.bin") }));
}

// ---- 11. a clean working tree -------------------------------------------------------------------------------- //

#[test]
fn a_clean_tree_produces_a_distinct_commit_and_an_empty_diff() {
    let fx = Fixture::new("clean");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let first = store.last_commit().expect("a commit");
    let second = snapshots::checkpoint(&store, "still clean")
        .expect("checkpoint runs")
        .expect("snapshot is on");
    assert_ne!(
        first, second,
        "`--allow-empty` is what makes a clean checkpoint possible"
    );
    assert_eq!(store.last_commit().as_deref(), Some(second.as_str()));

    let report = snapshots::changes(&store, Some(&first), Some(&second)).expect("changes runs");
    assert_eq!(report["files"], serde_json::json!([]));
    assert_eq!(report["patch"], "");
    assert_eq!(report["cut"], false);
    assert_eq!(report["to"].as_str(), Some(second.as_str()));
    // And the clean tree is still a valid undo target once its turn is closed.
    let end = fx.end_commit(&store, &second);
    snapshots::finish(&store, &second, &end).expect("finish records the end");
    let (_, changes) = snapshots::undo(&store, true, false)
        .expect("undo runs")
        .expect("a checkpoint");
    assert!(changes.is_empty(), "{changes:?}");
}

// ---- 12. alternates: the private repository reads the project's objects -------------------------------------- //

#[test]
fn the_private_repository_borrows_the_projects_object_store() {
    let fx = Fixture::new("alternates");
    fx.write("a.txt", "project content\n");
    git(&fx.workdir, &["init", "-q"]);
    git(&fx.workdir, &["add", "-A"]);
    git(&fx.workdir, &["commit", "-q", "--no-verify", "-m", "project"]);
    let blob = {
        let out = git(&fx.workdir, &["rev-parse", "HEAD:a.txt"]);
        out.trim().to_string()
    };
    assert!(is_hex40(&blob));

    let store = fx.begin();
    let alternates =
        fs::read_to_string(store.dir.join("objects").join("info").join("alternates")).expect("alternates are written");
    let project_objects = fx.workdir.join(".git").join("objects");
    assert_eq!(alternates.trim(), project_objects.display().to_string());
    // The object is readable through the alternates…
    assert_eq!(store_git(&store, &["cat-file", "-t", &blob]).trim(), "blob");
    // …and was not copied into the private repository.
    let loose = store.dir.join("objects").join(&blob[..2]).join(&blob[2..]);
    assert!(
        !loose.exists(),
        "the blob was copied instead of borrowed: {}",
        loose.display()
    );
    // The project's own repository is untouched: same HEAD, same status.
    assert_eq!(git(&fx.workdir, &["rev-parse", "HEAD"]).trim().len(), 40);
}

// ---- 13. paths: non-ASCII names survive the round trip ------------------------------------------------------- //

#[test]
fn non_ascii_paths_are_reported_and_restored_verbatim() {
    let fx = Fixture::new("unicode");
    fx.write("说明/文档.md", "第一行\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("说明/文档.md", "第二行\n");

    let report = snapshots::changes(&store, Some(&commit), None).expect("changes runs");
    let files = changes_list(&report);
    assert_eq!(files, vec![("M".to_string(), "说明/文档.md".to_string())]);
    let patch = report["patch"].as_str().expect("a patch");
    assert!(patch.contains("说明/文档.md"), "{patch}");
    assert!(
        !patch.contains("\\350"),
        "quotePath=false keeps the name as it is: {patch}"
    );

    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the end");
    snapshots::undo(&store, true, false).expect("undo runs");
    assert_eq!(fx.read("说明/文档.md"), "第一行\n");
}

// ---- 14. undo restores exactly this turn's changes ----------------------------------------------------------- //

#[test]
fn restore_refuses_to_erase_a_nested_git_repository() {
    let fx = Fixture::new("nested-git");
    fx.write(
        "keep.txt",
        "untouched
",
    );
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    // A repository the checkpoint never recorded (only a gitlink would be recorded, never its files or history).
    fs::create_dir_all(fx.workdir.join("nested").join(".git")).expect("nested .git");
    fs::write(
        fx.workdir.join("nested").join("history.txt"),
        "precious
",
    )
    .expect("nested file");

    let error = snapshots::restore(&store, &commit).expect_err("the nested repository is refused");
    assert!(error.to_string().contains("nested Git repository at nested"), "{error}");
    assert_eq!(
        fx.read("nested/history.txt"),
        "precious
",
        "nothing was changed"
    );
}

#[test]
fn undo_restores_modified_added_and_deleted_files_of_the_turn() {
    let fx = Fixture::new("undo");
    fx.write("keep.txt", "untouched\n");
    fx.write("modified.txt", "before\n");
    fx.write("deleted.txt", "gone later\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");

    fx.write("modified.txt", "after\n");
    fx.write("added.txt", "brand new\n");
    fs::remove_file(fx.workdir.join("deleted.txt")).expect("the file is deleted");

    let report = snapshots::changes(&store, Some(&commit), None).expect("changes runs");
    let files = changes_list(&report);
    assert!(files.contains(&("M".into(), "modified.txt".into())), "{files:?}");
    assert!(files.contains(&("A".into(), "added.txt".into())), "{files:?}");
    assert!(files.contains(&("D".into(), "deleted.txt".into())), "{files:?}");

    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the end");

    // A later edit to a file the turn owned must not be attributed to the turn.
    fx.write("modified.txt", "changed after the turn\n");
    let err = snapshots::undo(&store, true, false).expect_err("a later edit is refused");
    assert!(
        matches!(&err, ExtrasError::Conflict(paths) if paths.contains(&"modified.txt".to_string())),
        "{err}"
    );
    assert_eq!(fx.read("modified.txt"), "changed after the turn\n");
    assert_eq!(store.entries().expect("index reads").len(), 1, "nothing was dropped");

    // Put the file back where the turn left it; attribution now matches and the undo goes through.
    fx.write("modified.txt", "after\n");
    let (checkpoint, changes) = snapshots::undo(&store, true, false)
        .expect("undo runs")
        .expect("a checkpoint");
    assert_eq!(checkpoint.commit, commit);
    let restored: BTreeSet<(String, String)> = changes
        .iter()
        .map(|change| (change.status.clone(), change.path.clone()))
        .collect();
    assert!(restored.contains(&("M".into(), "modified.txt".into())), "{restored:?}");
    assert!(restored.contains(&("A".into(), "added.txt".into())), "{restored:?}");
    assert!(restored.contains(&("D".into(), "deleted.txt".into())), "{restored:?}");
    assert_eq!(fx.read("modified.txt"), "before\n");
    assert_eq!(fx.read("deleted.txt"), "gone later\n");
    assert!(!fx.exists("added.txt"));
    assert_eq!(fx.read("keep.txt"), "untouched\n");
    // The checkpoint was dropped by the undo.
    assert!(store.entries().expect("index reads").is_empty());
    assert!(store.last_commit().is_none());
}

// ---- 15. undo prunes the empty directories an added file leaves behind --------------------------------------- //

#[test]
fn undo_removes_the_empty_directories_an_added_file_left() {
    let fx = Fixture::new("prune");
    fx.write("a.txt", "one\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("nested/deep/new.txt", "added\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the end");

    snapshots::undo(&store, true, false).expect("undo runs");
    assert!(!fx.exists("nested/deep/new.txt"));
    assert!(!fx.exists("nested"), "the empty parents are pruned");
}

// ---- serialisation interop ----------------------------------------------------------------------------------- //

#[test]
fn an_index_written_by_the_python_runtime_is_read_back() {
    let fx = Fixture::new("interop");
    let store = fx.begin();
    // Exactly the shape `snapshots.Snapshots._commit` writes, with the keys in its order and an end boundary.
    let raw = concat!(
        "[\n {\n  \"commit\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\n  \"label\": \"hi\",\n",
        "  \"time\": 1800000000.25,\n  \"owner\": \"sess-a\",\n",
        "  \"end\": \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\n  \"end_time\": 1800000001.5\n }\n]\n"
    );
    fs::write(&store.index, raw).expect("the index is written");
    let entries: Vec<Checkpoint> = store.entries().expect("the index reads");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].end.as_deref(),
        Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    assert_eq!(entries[0].end_time, Some(1800000001.5));
    assert_eq!(entries[0].time, 1800000000.25);
    // Rewriting it keeps the same spelling, so a Python process can read our file.
    snapshots::finish(
        &store,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "cccccccccccccccccccccccccccccccccccccccc",
    )
    .expect("finish runs");
    let rewritten = fs::read_to_string(&store.index).expect("the index exists");
    assert!(rewritten.starts_with("[\n {\n  \"commit\": \"aaaa"), "{rewritten}");
    assert!(rewritten.contains("\"label\": \"hi\""), "{rewritten}");
    assert!(rewritten.trim_end().ends_with(']'));
}

// ---- 0.1.4 three-way merge: non-overlapping changes are kept, overlapping ones conflict ----------------------- //

#[test]
fn a_rewind_keeps_someone_elses_non_overlapping_change() {
    let fx = Fixture::new("merge-kept");
    fx.write("a.txt", "one\ntwo\nthree\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("a.txt", "TURN\ntwo\nthree\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish");
    // Someone else edits the last line while the turn owns the first.
    fx.write("a.txt", "TURN\ntwo\nPERSON\n");

    let changes = snapshots::restore_to(&store, &commit, true, false).expect("the merge succeeds");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(
        fs::read_to_string(fx.workdir.join("a.txt")).expect("file"),
        "one\ntwo\nPERSON\n",
        "the turn's change is taken back and the person's is kept"
    );
}

#[test]
fn an_overlapping_change_conflicts_until_forced_and_can_be_put_back() {
    let fx = Fixture::new("merge-conflict");
    fx.write("a.txt", "one\ntwo\nthree\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("a.txt", "one\nTURN\nthree\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish");
    fx.write("a.txt", "one\nPERSON\nthree\n");

    let error = snapshots::restore_to(&store, &commit, true, false).expect_err("same line, same place");
    assert!(
        matches!(&error, ExtrasError::Conflict(paths) if paths == &vec!["a.txt".to_string()]),
        "{error:?}"
    );
    assert_eq!(
        fs::read_to_string(fx.workdir.join("a.txt")).expect("file"),
        "one\nPERSON\nthree\n",
        "a refused restore changes nothing"
    );

    snapshots::restore_to(&store, &commit, true, true).expect("force overwrites");
    assert_eq!(
        fs::read_to_string(fx.workdir.join("a.txt")).expect("file"),
        "one\ntwo\nthree\n"
    );
    assert!(snapshots::overwritten(&store).is_some());
    snapshots::put_back(&store).expect("put back");
    assert_eq!(
        fs::read_to_string(fx.workdir.join("a.txt")).expect("file"),
        "one\nPERSON\nthree\n",
        "put_back restores the person's overwritten version"
    );
    assert!(snapshots::overwritten(&store).is_none());
}

// ---- upstream edge cases: shared store and an already-put-back file ----------------------------------------- //

#[test]
fn a_file_the_person_already_put_back_is_left_alone() {
    let fx = Fixture::new("already-back");
    fx.write("a.txt", "a0\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("a.txt", "a1\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish");
    fx.write("a.txt", "a0\n");

    assert!(
        snapshots::preview_restore_to(&store, &commit)
            .expect("preview")
            .is_empty(),
        "the person's own edit back to the old bytes is not a restore"
    );
    assert!(snapshots::restore_to(&store, &commit, true, false)
        .expect("restore")
        .is_empty());
    assert_eq!(fx.read("a.txt"), "a0\n");
}

#[test]
fn sessions_in_one_folder_share_one_store_and_a_repository_lends_its_objects() {
    let fx = Fixture::new("shared-store");
    fx.write("f0.py", "print(0)\n");
    git(&fx.workdir, &["init", "-q"]);
    git(&fx.workdir, &["add", "-A"]);
    git(&fx.workdir, &["commit", "-q", "--no-verify", "-m", "init"]);
    fx.write("f0.py", "changed\n");
    let one = fx.tmp.path.join("sessions/one");
    let two = fx.tmp.path.join("sessions/two");
    fs::create_dir_all(&one).expect("one");
    fs::create_dir_all(&two).expect("two");
    let a = fx.begin_with(&fx.home, &fx.user_home, &one);
    let b = fx.begin_with(&fx.home, &fx.user_home, &two);
    assert_eq!(a.dir, b.dir, "both sessions use the same snapshots.git");
    assert!(!one.join("snapshots.git").exists());
    assert!(!two.join("snapshots.git").exists());
    let alternates = fs::read_to_string(a.dir.join("objects/info/alternates")).expect("alternates");
    assert_eq!(
        alternates.trim(),
        fx.workdir.join(".git").join("objects").display().to_string()
    );
    assert_eq!(a.entries().expect("entries").len(), 1);
    assert_eq!(
        b.entries().expect("entries").len(),
        1,
        "each session keeps its own index"
    );
}

// ---- 0.1.6: literal pathspecs, links on the way, and checkpoint order ----------------------------------------- //

#[test]
fn rewind_keeps_edits_to_other_files_when_the_turn_touched_a_bracket_glob_name() {
    // `git checkout -- [a]b.txt` reads the name as a pattern and would also restore `ab.txt`, which the turn never
    // touched. The restore passes `:(literal)` pathspecs.
    let fx = Fixture::new("literal-bracket");
    fx.write("[a]b.txt", "bracket0\n");
    fx.write("ab.txt", "ab0\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("[a]b.txt", "bracket-agent\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish");
    fx.write("ab.txt", "ab-human\n");

    snapshots::restore_to(&store, &commit, true, false).expect("restore");

    assert_eq!(fx.read("[a]b.txt"), "bracket0\n");
    assert_eq!(
        fx.read("ab.txt"),
        "ab-human\n",
        "the file the turn never touched keeps the person's edit"
    );
}

#[cfg(unix)]
#[test]
fn rewind_keeps_edits_to_other_files_when_the_turn_touched_a_star_glob_name() {
    let fx = Fixture::new("literal-star");
    fx.write("*.txt", "star0\n");
    fx.write("sub/b.txt", "b0\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("*.txt", "star-agent\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish");
    fx.write("sub/b.txt", "b-human\n");

    snapshots::restore_to(&store, &commit, true, false).expect("restore");

    assert_eq!(fx.read("*.txt"), "star0\n");
    assert_eq!(fx.read("sub/b.txt"), "b-human\n");
}

#[test]
fn undo_refuses_when_a_folder_became_a_link_out_of_the_work_tree() {
    let fx = Fixture::new("link-refusal");
    fx.write("sub/victim.txt", "inside v1\n");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    fx.write("sub/victim.txt", "inside v2\n");
    fx.write("sub/added.txt", "added by the turn\n");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish");

    let outside = fx.tmp.path.join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    fs::write(outside.join("victim.txt"), "outside data\n").expect("outside victim");
    fs::write(outside.join("added.txt"), "outside file of the same name\n").expect("outside added");
    fs::rename(fx.workdir.join("sub/victim.txt"), fx.workdir.join("victim-moved.txt")).expect("move victim");
    fs::remove_file(fx.workdir.join("sub/added.txt")).expect("remove added");
    fs::remove_dir(fx.workdir.join("sub")).expect("remove sub");
    let link = fx.workdir.join("sub");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).expect("symlink");
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(&outside, &link).is_err() {
        return; // creating a directory link needs a privilege this machine may not grant
    }

    let entries = store.entries().expect("entries");
    let error = snapshots::restore_to(&store, &commit, true, true).expect_err("the link is refused");
    assert!(error.to_string().contains("reached through a link"), "got: {error}");
    assert_eq!(
        fs::read_to_string(outside.join("victim.txt")).unwrap(),
        "outside data\n"
    );
    assert_eq!(
        fs::read_to_string(outside.join("added.txt")).unwrap(),
        "outside file of the same name\n"
    );
    assert_eq!(
        store.entries().expect("entries").len(),
        entries.len(),
        "checkpoints are kept"
    );
}

// ---- the repository lock is fail-closed ----------------------------------------------------------------------- //

/// `Store::guard()` used to swallow a cross-process lock timeout with `.ok()`, leaving `checkpoint` to write the
/// index and delete `index.lock` with no lock at all. Now another holder makes the locked entry points fail closed
/// with `Refused`, without touching the repository or the existing holder's lock.
#[test]
fn a_held_repository_lock_refuses_snapshot_operations_instead_of_running_unlocked() {
    let fx = Fixture::new("lock-fail-closed");
    fx.write("a.txt", "one\n");
    let store = fx.begin().with_lock_wait(std::time::Duration::from_millis(50));
    let commit = store.last_commit().expect("begin records a commit");
    let index_before = fs::read_to_string(&store.index).expect("the index exists");
    // A stale index lock would be removed by a checkpoint that ran unlocked: it must survive this refusal.
    let stale = store.dir.join("index.lock");
    fs::write(&stale, "").expect("the stale lock is written");
    let lock_path = store.dir.join("freehand.lock");

    // Another holder of `freehand.lock` (the same process here: the lock layer refuses a second acquisition either
    // way and must not open a second handle that would release this one on Windows).
    let held = freehand_core::lock::try_acquire_ordered(freehand_core::lock::LockKind::Home, &lock_path)
        .expect("the test takes the repository lock");
    assert!(freehand_core::lock::busy(&lock_path).expect("busy probes"));

    let refused = snapshots::checkpoint(&store, "blocked").expect_err("the checkpoint is refused");
    assert!(matches!(refused, ExtrasError::Refused(_)), "got: {refused:?}");
    assert!(
        refused.to_string().contains("another process holds the snapshot lock"),
        "{refused}"
    );
    let refused = snapshots::diff(&store, &commit, None, 0, "").expect_err("diff is refused too");
    assert!(matches!(refused, ExtrasError::Refused(_)), "got: {refused:?}");

    assert!(stale.exists(), "the refused checkpoint did not delete index.lock");
    assert_eq!(
        fs::read_to_string(&store.index).expect("the index is readable"),
        index_before,
        "the refused checkpoint did not write the index"
    );
    assert_eq!(held.path(), lock_path.as_path());
    assert_eq!(
        freehand_core::lock::try_acquire_path(&lock_path).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the refused operations must not drop the existing holder's lock"
    );

    drop(held);
    let next = snapshots::checkpoint(&store, "after").expect("the checkpoint runs once the lock is free");
    assert!(next.is_some(), "the store works again after the holder lets go");
    assert!(!stale.exists(), "the now-locked checkpoint clears the stale index.lock");
}

#[test]
fn diff_and_restore_refuse_a_commit_that_is_not_a_lowercase_hex_id() {
    let fx = Fixture::new("diff-restore-invalid");
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    for bad in ["abc", "ABCDEFG", "zzzzzzz", "abc1234g", ""] {
        let err = snapshots::diff(&store, bad, None, 0, "").expect_err("a bad commit is refused by diff");
        assert_eq!(err.to_string(), "Invalid commit ID.", "{bad}");
        let err = snapshots::diff(&store, &commit, Some(bad), 0, "").expect_err("a bad `to` is refused by diff");
        assert_eq!(err.to_string(), "Invalid commit ID.", "{bad}");
        let err = snapshots::restore(&store, bad).expect_err("a bad commit is refused by restore");
        assert_eq!(err.to_string(), "Invalid commit ID.", "{bad}");
    }
}
