//! Upstream 0.2.0 snapshot behaviour: the rewind that must not delete what the person put where a file is to
//! return (#1025/#1033), the single-file restore that refuses a folder in the way, the unknown-commit refusal, the
//! dropped checkpoint, the warm index of the background preparation (#998/#1040) and the snapshot wait that ran out
//! (#1056).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use freehand_workbench::snapshots::{self, Store};
use freehand_workbench::ExtrasError;

// ---- fixture -------------------------------------------------------------------------------------------------- //

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("fh-020-snap-{}-{nanos}-{tag}", std::process::id()));
        fs::create_dir_all(&path).expect("temporary directory is created");
        TempDir { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct Fixture {
    /// Kept for its : the temporary tree has to outlive the paths below it.
    _tmp: TempDir,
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
            _tmp: tmp,
            home,
            user_home,
            workdir,
            session,
        }
    }

    fn begin(&self) -> Store {
        snapshots::begin_under(&self.home, &self.user_home, &self.workdir, &self.session).expect("the store opens")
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

    /// The commit a turn's closing `diff()` produces — upstream's `end` boundary (`control.Controller.turn`).
    fn end_commit(&self, store: &Store, commit: &str) -> String {
        let report = snapshots::diff(store, commit, None, 0, "").expect("the closing diff runs");
        report["to"].as_str().expect("a commit id").to_string()
    }
}

/// The host's own `.gitconfig` decides line endings and the committer identity, so the tests point `HOME` at a
/// throwaway one (`snapshots.ignores_case` strips `GIT_*` from the runtime's calls, so `HOME` is what reaches git).
fn git_home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("fh-020-git-home-{}", std::process::id()));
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

// ---- #1025/#1033: nothing the person put there is deleted ---------------------------------------------------------- //

/// Checkpoint, turn edits (both a file changed and one deleted), turn end recorded. Returns the turn's commit.
fn a_finished_turn(fx: &Fixture, store: &Store) -> String {
    let commit = snapshots::checkpoint(store, "the turn")
        .expect("the checkpoint runs")
        .expect("snapshots are on");
    fx.write("notes.txt", "two\n");
    fs::remove_file(fx.workdir.join("gone.txt")).expect("the turn deleted the file");
    fx.write("added.txt", "new\n");
    let end = fx.end_commit(store, &commit);
    snapshots::finish(store, &commit, &end).expect("finish records the turn end");
    commit
}

fn a_folder_rewind_fixture(tag: &str) -> (Fixture, Store, String) {
    let fx = Fixture::new(tag);
    fx.write("notes.txt", "one\n");
    fx.write("gone.txt", "old\n");
    let store = fx.begin();
    let commit = a_finished_turn(&fx, &store);
    (fx, store, commit)
}

#[test]
fn a_folder_holding_a_file_the_person_put_there_blocks_the_rewind() {
    let (fx, store, _commit) = a_folder_rewind_fixture("blocked-folder");
    // The person deleted `notes.txt` and put a folder with a file of their own in its place.
    fs::remove_file(fx.workdir.join("notes.txt")).expect("the file is removed");
    fx.write("notes.txt/keep.md", "mine\n");

    let error = snapshots::undo(&store, true, false).expect_err("the rewind is refused");
    match &error {
        ExtrasError::Blocked(paths) => assert_eq!(paths, &vec!["notes.txt".to_string()], "{paths:?}"),
        other => panic!("expected Blocked, got {other:?}"),
    }
    assert!(
        error.to_string().contains("in the way of a file the agent removed"),
        "{error}"
    );
    // Forcing the rewind does not get around it: what is in the way is not the turn's work.
    let forced = snapshots::undo(&store, true, true).expect_err("forcing does not force this");
    assert!(matches!(forced, ExtrasError::Blocked(_)), "{forced:?}");

    // Nothing changed: the person's file is there, the turn's file is there, the checkpoint is kept.
    assert_eq!(fx.read("notes.txt/keep.md"), "mine\n");
    assert!(fx.workdir.join("added.txt").exists(), "nothing was removed");
    assert_eq!(
        store.entries().expect("the index reads").len(),
        2,
        "no checkpoint was dropped"
    );
}

#[test]
fn a_folder_holding_a_file_where_the_turn_deleted_one_blocks_the_rewind() {
    let (fx, store, _commit) = a_folder_rewind_fixture("blocked-deleted");
    // The turn deleted `gone.txt`; the person put a folder with a file of their own in its place. The folder's own
    // children are not the file being removed, so nothing can put them back afterwards.
    fx.write("gone.txt/keep.md", "mine\n");

    let error = snapshots::undo(&store, true, false).expect_err("the rewind is refused");
    match &error {
        ExtrasError::Blocked(paths) => assert_eq!(paths, &vec!["gone.txt".to_string()], "{paths:?}"),
        other => panic!("expected Blocked, got {other:?}"),
    }
    assert_eq!(
        fx.read("gone.txt/keep.md"),
        "mine\n",
        "the person's file was left alone"
    );
    assert_eq!(
        store.entries().expect("the index reads").len(),
        2,
        "no checkpoint was dropped"
    );
}

#[test]
fn an_empty_folder_is_a_conflict_the_person_can_force_past() {
    let (fx, store, _commit) = a_folder_rewind_fixture("empty-folder");
    // An empty folder loses nothing by being replaced: the page asks before overwriting it.
    fs::remove_file(fx.workdir.join("notes.txt")).expect("the file is removed");
    fs::create_dir(fx.workdir.join("notes.txt")).expect("the folder is created");

    let error = snapshots::undo(&store, true, false).expect_err("the empty folder is a conflict");
    assert!(matches!(error, ExtrasError::Conflict(_)), "{error:?}");

    let (_, changes) = snapshots::undo(&store, true, true)
        .expect("a forced rewind runs")
        .expect("a checkpoint");
    assert!(changes.iter().any(|change| change.path == "notes.txt"), "{changes:?}");
    assert_eq!(fx.read("notes.txt"), "one\n", "the file is back");
    assert_eq!(fx.read("gone.txt"), "old\n", "the deleted file is back");
    assert!(!fx.workdir.join("added.txt").exists(), "the turn's new file is gone");
}

#[test]
fn rewinding_a_rename_that_only_changed_case_is_not_a_conflict() {
    // By file identity, so that undoing a rename in case only, where case is ignored, is not a conflict. Windows
    // treats `NOTES.md` and `notes.md` as one file, which is exactly what this checks.
    let fx = Fixture::new("case-only");
    fx.write("notes.md", "one\n");
    let store = fx.begin();
    let commit = snapshots::checkpoint(&store, "rename the case")
        .expect("the checkpoint runs")
        .expect("snapshots are on");
    fs::rename(fx.workdir.join("notes.md"), fx.workdir.join("NOTES.md")).expect("the rename runs");
    let end = fx.end_commit(&store, &commit);
    snapshots::finish(&store, &commit, &end).expect("finish records the turn end");

    let result = snapshots::undo(&store, true, false);
    match result {
        Ok(Some((_, _))) => {}
        // On a case-sensitive file system the two names are two files and the old one is simply restored.
        Ok(None) => panic!("a checkpoint was expected"),
        Err(error) => panic!("a case-only rename is not blocked: {error:?}"),
    }
}

#[test]
fn restoring_one_file_refuses_a_folder_in_its_way() {
    let (fx, store, commit) = a_folder_rewind_fixture("restore-folder");
    fs::remove_file(fx.workdir.join("notes.txt")).expect("the file is removed");
    fx.write("notes.txt/keep.md", "mine\n");

    let error =
        snapshots::restore_paths(&store, &commit, &["notes.txt".to_string()]).expect_err("the folder is in the way");
    assert!(
        error
            .to_string()
            .contains("Cannot restore notes.txt: a folder is in the way"),
        "{error}"
    );
    assert_eq!(
        fx.read("notes.txt/keep.md"),
        "mine\n",
        "the children of the folder are left alone"
    );
}

#[test]
fn a_checkpoint_that_an_undo_dropped_cannot_be_rewound_to() {
    let (fx, store, commit) = a_folder_rewind_fixture("unknown-commit");
    assert!(store.has_checkpoint(&commit).expect("the index reads"));
    assert!(
        snapshots::drop_checkpoint(&store, &commit).expect("the drop runs"),
        "the checkpoint was there"
    );
    assert!(!store.has_checkpoint(&commit).expect("the index reads"));
    assert!(
        !snapshots::drop_checkpoint(&store, &commit).expect("the drop runs"),
        "a second drop finds nothing"
    );

    // The message record can outlive the checkpoint: an unknown commit is refused, not read as "everything since".
    for error in [
        snapshots::restore_to(&store, &commit, false, false).expect_err("restore_to refuses"),
        snapshots::preview_restore_to(&store, &commit).expect_err("preview refuses"),
    ] {
        assert!(
            error
                .to_string()
                .contains("That file checkpoint is no longer in this session"),
            "{error}"
        );
    }
    assert_eq!(fx.read("notes.txt"), "two\n", "nothing was restored");
}

#[test]
fn restoring_selected_files_refuses_a_version_the_person_never_reviewed() {
    let (fx, store, commit) = a_folder_rewind_fixture("selected-expected");
    let reviewed = fx.end_commit(&store, &commit);
    // The file changes again after the version the page showed was taken.
    fx.write("added.txt", "changed since\n");
    let error = snapshots::restore_selected(&store, &commit, &["added.txt".to_string()], Some(&reviewed))
        .expect_err("the reviewed version is stale");
    assert!(error.to_string().contains("The selected files changed"), "{error}");
    assert_eq!(fx.read("added.txt"), "changed since\n", "nothing was restored");

    // Against the version as it is now, the restore runs and reports the snapshot it took first.
    let fresh = fx.end_commit(&store, &commit);
    let (before, changes) = snapshots::restore_selected(&store, &commit, &["added.txt".to_string()], Some(&fresh))
        .expect("the reviewed version matches");
    assert!(
        snapshots::diff(&store, &fresh, Some(&before), 0, "added.txt").expect("the two snapshots compare")["files"]
            .as_array()
            .expect("files is an array")
            .is_empty(),
        "the version returned is the one whose files were checked"
    );
    assert_eq!(changes.len(), 1);
    assert!(!fx.workdir.join("added.txt").exists(), "the turn's file is gone");
}

// ---- #998/#1040: the warm index of the background preparation ---------------------------------------------------- //

#[test]
fn the_warm_up_builds_an_index_that_the_next_checkpoint_takes_over() {
    let fx = Fixture::new("warm");
    fx.write("notes.txt", "one\n");
    fx.write("docs/readme.md", "hello\n");
    // The person said this folder is trusted, which is what the warm-up asks for.
    let settings = json!({"projects": {fx.workdir.to_string_lossy(): "trusted"}});
    fs::create_dir_all(&fx.home).unwrap();
    fs::write(fx.home.join("config.json"), settings.to_string()).unwrap();

    let warmed = snapshots::warm(&fx.home, &fx.user_home, &fx.workdir).expect("the warm-up runs");
    assert!(warmed, "a cold store is prepared");
    let store_dir = freehand_session::paths::snapshot_store_under(&fx.home, &fx.workdir);
    assert!(store_dir.join("HEAD").exists(), "the repository is initialised");
    assert!(
        store_dir.join("warm-index").is_file(),
        "the warm index is there to be taken over"
    );
    assert!(
        !store_dir.join("index").exists(),
        "the warm-up records no checkpoint: opening a project must not create an undo point"
    );
    // A second warm-up finds the repository and does nothing.
    assert!(!snapshots::warm(&fx.home, &fx.user_home, &fx.workdir).expect("the second warm-up runs"));

    // The first checkpoint takes over the warm index and commits the same tree.
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    assert!(store.last_commit().is_some(), "{commit}");
    assert!(
        !store_dir.join("warm-index").exists(),
        "the warm index became the index"
    );
    let files = store_git(&store, &["ls-tree", "-r", "--name-only", &commit]);
    let mut files: Vec<&str> = files.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    files.sort_unstable();
    assert_eq!(files, vec!["docs/readme.md", "notes.txt"]);
    // And the checkpoint is a normal one this session can undo.
    assert_eq!(store.entries().expect("the index reads").len(), 1);
}

#[test]
fn the_warm_up_leaves_a_folder_the_person_did_not_trust_alone() {
    let fx = Fixture::new("warm-untrusted");
    fx.write("notes.txt", "one\n");
    fs::write(fx.home.join("config.json"), "{}").unwrap();
    assert!(!snapshots::warm(&fx.home, &fx.user_home, &fx.workdir).expect("the warm-up runs"));
    let store_dir = freehand_session::paths::snapshot_store_under(&fx.home, &fx.workdir);
    assert!(!store_dir.join("HEAD").exists(), "nothing was scanned");
}

#[test]
fn a_file_that_grew_past_the_limit_between_warm_up_and_turn_is_dropped_again() {
    let fx = Fixture::new("warm-grown");
    fx.write("small.txt", "tiny\n");
    fs::write(
        fx.home.join("config.json"),
        json!({"projects": {fx.workdir.to_string_lossy(): "trusted"}}).to_string(),
    )
    .unwrap();
    assert!(snapshots::warm(&fx.home, &fx.user_home, &fx.workdir).expect("the warm-up runs"));

    // While the person is typing, the file grows past the 10 MiB limit.
    fs::write(fx.workdir.join("small.txt"), vec![b'x'; 10 * 1024 * 1024 + 1]).unwrap();
    let store = fx.begin();
    let commit = store.last_commit().expect("a commit");
    let tracked = store_git(&store, &["ls-tree", "-r", "--name-only", &commit]);
    assert!(!tracked.contains("small.txt"), "the grown file is out: {tracked}");
    let message = store_git(&store, &["show", "-s", "--format=%B", &commit]);
    assert!(message.contains("left out: "), "{message}");
    assert!(message.contains("small.txt"), "{message}");
    let exclude = fs::read_to_string(store.dir.join("info").join("exclude")).expect("info/exclude");
    assert!(
        !exclude.contains("/small.txt"),
        "the per-checkpoint list replaces the old absolute exclude: {exclude}"
    );
}

// ---- #1056: the first command's snapshot wait -------------------------------------------------------------------- //

#[test]
fn a_turn_whose_wait_ran_out_records_no_checkpoint_and_says_why_undo_is_off() {
    let fx = Fixture::new("gate");
    fx.write("notes.txt", "one\n");
    let store = fx.begin();
    let before = store.entries().expect("the index reads").len();

    // The gate expires before the command starts: the snapshot worker must not write the turn into the history.
    let gate = snapshots::CheckpointGate::new();
    let expired = snapshots::CheckpointGate::new();
    let deadline = snapshots::TOOL_WAIT_S;
    assert!(deadline >= 2.0, "the wait is at least two seconds: {deadline}");
    assert!(snapshots::SKIPPED.contains("File snapshot timed out"));

    store.skip_undo();
    assert_eq!(store.disabled_reason().as_deref(), Some(snapshots::SKIPPED));
    let report = snapshots::changes(&store, None, None).expect("changes runs");
    assert_eq!(report["off"], json!(snapshots::SKIPPED));

    // With the gate expired inside the worker, the checkpoint is refused and the history is untouched.
    expired.expire(&store);
    assert!(expired.expired());
    let outcome = snapshots::checkpoint_gated(&store, "cancelled turn", Some(expired.clone())).expect("no error");
    assert!(outcome.is_none());
    assert_eq!(
        store.entries().expect("the index reads").len(),
        before,
        "a cancelled turn is not written into the undo history"
    );
    // A gate whose worker finished answers at once, so a command is never held by a finished worker.
    gate.finish(None);
    assert!(!gate.expired(), "a finished worker is not an expired wait");
    assert!(gate.wait(&store, std::time::Duration::from_millis(1)));
    assert!(expired.wait(&store, std::time::Duration::from_millis(1)));
    // And a worker whose gate is still open records its checkpoint as usual.
    let live = snapshots::CheckpointGate::new();
    let recorded = snapshots::checkpoint_gated(&store, "a real turn", Some(live.clone()))
        .expect("no error")
        .expect("the checkpoint is recorded");
    assert_eq!(
        store.entries().expect("the index reads").len(),
        before + 1,
        "a recorded checkpoint lands in the history"
    );
    assert!(!recorded.is_empty());
    assert!(live.wait(&store, std::time::Duration::from_millis(1)));
}

// ---- small helpers ----------------------------------------------------------------------------------------------- //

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
