//! Upstream 0.2.1 behaviour in `freehand-session`: `session.info` with `include` / `SidebarIndex`, the persistent
//! effort rules, `custom_context`, conversation settings, `session_search` (SQLite projection), `snapshot_gc` and
//! the `gc` integration, and the `agent.Agent.load_state` transcript change.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_session::info;
use freehand_session::models;
use freehand_session::session_search;
use freehand_session::settings;
use freehand_session::skills;
use freehand_session::snapshot_gc::{self, PIN};
use freehand_session::store;
use freehand_session::transcript::TranscriptStore;
use freehand_session::{paths, sidebar::SidebarIndex};

struct Temp {
    path: PathBuf,
}

impl Temp {
    fn new(tag: &str) -> Self {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "fh-021-{tag}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Temp { path }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
}

fn resolved(path: &Path) -> PathBuf {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match target.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => target,
    }
}

// ---- info / SidebarIndex / custom_context / settings ------------------------------------------------ //

#[test]
fn info_with_include_matches_the_upstream_mapping_and_fields() {
    let temp = Temp::new("info");
    let dir = temp.path.join("sessions").join("20261230-000000-aaaaaa");
    fs::create_dir_all(paths::state_dir(&dir)).unwrap();
    write_json(
        &paths::session_json(&dir),
        &json!({"id":"s","cwd":"/tmp","project":"/tmp","created":"2026-12-30T00:00:00+0000","interactive":true}),
    );
    write_json(&paths::meta_json(&dir), &json!({"turn": 3}));
    write_json(&paths::messages_json(&dir), &json!([{"time": 120.5, "text": "hi"}]));
    write_json(
        &paths::transcript_json(&dir),
        &json!({"items":[{"role":"user","content":[{"type":"input_text","text":"<context>\nctx\n</context>\n\nFirst line\nsecond"}]}]}),
    );
    let summary = info::info(&dir);
    assert_eq!(summary["turns"], 3);
    assert_eq!(summary["has_messages"], true);
    assert_eq!(summary["asked"].as_f64(), Some(120.5));
    assert_eq!(summary["title"], "First line");
    assert_eq!(summary["path"], store::normalize_cwd(&dir));
    assert_eq!(summary["meta"]["turn"], 3);
    let keys: Vec<&String> = summary.keys().collect();
    assert_eq!(
        keys,
        [
            "id",
            "cwd",
            "project",
            "created",
            "interactive",
            "turns",
            "updated",
            "asked",
            "has_messages",
            "title",
            "path",
            "meta"
        ]
        .iter()
        .collect::<Vec<_>>()
    );

    assert!(info::info_with(&dir, Some(&|header| header.get("cwd") == Some(&json!("/tmp")))).contains_key("turns"));
    assert!(info::info_with(&dir, Some(&|header| header.get("cwd") == Some(&json!("/other")))).is_empty());

    // A header of `{}` makes `info` return `{}` (falsy upstream), while `session.json` without a title falls back
    // to `first_user_text`.
    let empty = temp.path.join("sessions").join("empty");
    fs::create_dir_all(&empty).unwrap();
    fs::write(paths::session_json(&empty), "{}").unwrap();
    assert!(info::info(&empty).is_empty());

    // SidebarIndex returns the same summary without the full run metadata, and notices file changes.
    let index = SidebarIndex::new();
    let rows = index.read_in(&temp.path.join("sessions"), None);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["turns"], 3);
    assert!(rows[0].get("meta").is_none());
    write_json(&paths::meta_json(&dir), &json!({"turn": 9}));
    let rows = index.read_in(&temp.path.join("sessions"), None);
    assert_eq!(rows[0]["turns"], 9);
}

#[test]
fn custom_context_is_trimmed_and_wrapped_like_upstream() {
    assert_eq!(skills::CUSTOM_CONTEXT_MAX, 20_000);
    let mut settings_map = Map::new();
    assert_eq!(skills::custom_context(&settings_map), "");
    assert_eq!(skills::custom_context_block(&settings_map), "");
    settings_map.insert("custom_context".into(), json!("  remember the style  \n"));
    assert_eq!(skills::custom_context(&settings_map), "remember the style");
    assert_eq!(
        skills::custom_context_block(&settings_map),
        "<custom_context>\nremember the style\n</custom_context>\n\n"
    );
    // A non-string setting reads as unset.
    let mut wrong = Map::new();
    wrong.insert("custom_context".into(), json!(42));
    assert_eq!(skills::custom_context(&wrong), "");
}

#[test]
fn conversation_settings_overlay_booleans_without_breaking_invalid_values() {
    let mut config = Map::new();
    config.insert("progress_updates".into(), json!(true));
    config.insert("next_question".into(), json!(true));
    config.insert("request_user_input".into(), json!(false));
    let mut saved = Map::new();
    saved.insert("progress_updates".into(), json!(false));
    saved.insert("request_user_input".into(), json!("not-a-bool"));
    saved.insert("next_question".into(), json!(false));
    let changed = settings::apply_conversation_settings(&mut config, &saved);
    assert_eq!(changed, vec!["progress_updates", "next_question"]);
    assert_eq!(config["progress_updates"], false);
    assert_eq!(config["next_question"], false);
    assert_eq!(
        config["request_user_input"], false,
        "non-boolean saved value is ignored"
    );
    assert!(settings::conversation_changes_prompt(&changed));
    // Defaults: progress_updates true, request_user_input true, next_question false.
    let mut fresh = Map::new();
    let changed = settings::apply_conversation_settings(&mut fresh, &Map::new());
    assert_eq!(changed, vec!["progress_updates", "request_user_input", "next_question"]);
    assert_eq!(fresh["progress_updates"], true);
    assert_eq!(fresh["request_user_input"], true);
    assert_eq!(fresh["next_question"], false);
}

// ---- session_search ------------------------------------------------------------------------------- //

struct SearchCase {
    _temp: Temp,
    home: PathBuf,
    summaries: Arc<Mutex<Vec<Value>>>,
    index: session_search::Index,
}

impl SearchCase {
    fn new(tag: &str, sessions: Vec<(String, Value)>) -> Self {
        let temp = Temp::new(tag);
        let home = temp.path.join("home");
        fs::create_dir_all(home.join("sessions")).unwrap();
        let mut summaries = Vec::new();
        for (id, journal) in sessions {
            let dir = home.join("sessions").join(&id);
            fs::create_dir_all(dir.join("log")).unwrap();
            let journal = journal
                .as_array()
                .map(|rows| rows.iter().map(|row| format!("{row}\n")).collect::<String>());
            if let Some(text) = journal {
                fs::write(paths::journal_jsonl(&dir), text).unwrap();
            }
            write_json(&paths::session_json(&dir), &json!({"id": id, "cwd": "/work"}));
            summaries.push(json!({"id": id, "cwd": "/work", "path": dir}));
        }
        let shared = Arc::new(Mutex::new(summaries));
        let closure_state = Arc::clone(&shared);
        let index = session_search::Index::with_path(
            move || closure_state.lock().unwrap().clone(),
            home.join("search.sqlite3"),
        );
        SearchCase {
            _temp: temp,
            home,
            summaries: shared,
            index,
        }
    }

    fn session_dir(&self, id: &str) -> PathBuf {
        self.home.join("sessions").join(id)
    }

    fn append(&self, id: &str, record: &Value) {
        let path = paths::journal_jsonl(&self.session_dir(id));
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(file, "{}", serde_json::to_string(record).unwrap()).unwrap();
    }
}

fn line_of(snapshot: &session_search::Snapshot, id: &str) -> Option<String> {
    snapshot.1.get(id).cloned()
}

#[test]
fn search_indexes_user_and_assistant_lines_with_rewinds_and_excerpts() {
    let case = SearchCase::new(
        "search-basic",
        vec![
            (
                "s1".to_string(),
                json!([
                    {"kind":"user","text":"<context>\nproject\n</context>\n\nHello Zebra World","ts":1},
                    {"kind":"assistant","text":"A reply about the unseen","ts":2},
                    {"kind":"user","text":"queued message","queued":true,"ts":3},
                    {"kind":"user","text":"shared command output","context_only":true,"ts":4},
                    {"kind":"tool_call","tool":"bash","args":"-- huge","ts":5}
                ]),
            ),
            (
                "s2".to_string(),
                json!([
                    {"kind":"assistant","text":"这是一个中文句子，用来测试中文搜索。","ts":1}
                ]),
            ),
            (
                "s3".to_string(),
                json!([
                    {"kind":"assistant","text": format!("{}Needle at the end", "x".repeat(60)), "ts":1}
                ]),
            ),
        ],
    );
    // The context block is stripped from user messages, and case is ignored in the index.
    let hit = case.index.lookup("zebra", 40);
    assert_eq!(hit.0.len(), 3, "every session carries cwd");
    assert_eq!(line_of(&hit, "s1").as_deref(), Some("Hello Zebra World"));
    assert_eq!(line_of(&hit, "s2"), None);
    assert_eq!(line_of(&hit, "s3"), None);

    assert_eq!(
        line_of(&case.index.lookup("queued", 40), "s1").as_deref(),
        Some("queued message")
    );
    assert_eq!(line_of(&case.index.lookup("shared command", 40), "s1"), None);
    assert_eq!(line_of(&case.index.lookup("huge", 40), "s1"), None);
    assert_eq!(
        line_of(&case.index.lookup("unseen", 40), "s1").as_deref(),
        Some("A reply about the unseen")
    );

    // Chinese substring and an excerpt prefixed with `…` past 40 characters.
    let chinese = case.index.lookup("中文", 40);
    assert_eq!(
        line_of(&chinese, "s2").as_deref(),
        Some("这是一个中文句子，用来测试中文搜索。")
    );
    let long = line_of(&case.index.lookup("needle", 40), "s3").unwrap();
    assert!(long.starts_with('…'), "{long}");
    assert!(long.ends_with("Needle at the end"), "{long}");

    // The default limit and the database path.
    let limited = case.index.lookup("the", 1);
    assert_eq!(limited.1.len(), 1);
    assert!(case.index.path().exists());
    assert!(case.index.lookup("hello", 40).1.contains_key("s1"));
}

#[test]
fn search_refreshes_incrementally_and_replays_rewinds() {
    let case = SearchCase::new(
        "search-refresh",
        vec![(
            "s1".to_string(),
            json!([
                {"kind":"user","text":"first message alpha","ts":1},
                {"kind":"assistant","text":"first reply beta","ts":2},
                {"kind":"user","text":"second message gamma","ts":3},
                {"kind":"assistant","text":"second reply delta","ts":4}
            ]),
        )],
    );
    let first = case.index.lookup("gamma", 40);
    assert!(line_of(&first, "s1").is_some());
    // Incremental append: only the new line is read, and it is found.
    case.append("s1", &json!({"kind":"user","text":"appended epsilon","ts":5}));
    assert_eq!(
        line_of(&case.index.lookup("epsilon", 40), "s1").as_deref(),
        Some("appended epsilon")
    );
    assert_eq!(
        line_of(&case.index.lookup("alpha", 40), "s1").as_deref(),
        Some("first message alpha")
    );
    // A rewind appended later retracts from the second user message on, using a full replay.
    case.append("s1", &json!({"kind":"rewind","users":1,"ts":6}));
    assert_eq!(line_of(&case.index.lookup("gamma", 40), "s1"), None);
    assert_eq!(line_of(&case.index.lookup("delta", 40), "s1"), None);
    assert_eq!(line_of(&case.index.lookup("epsilon", 40), "s1"), None);
    assert_eq!(
        line_of(&case.index.lookup("alpha", 40), "s1").as_deref(),
        Some("first message alpha")
    );
    assert_eq!(
        line_of(&case.index.lookup("beta", 40), "s1").as_deref(),
        Some("first reply beta")
    );

    // A session removed from the summaries loses its messages and journal row on the next refresh.
    case.summaries.lock().unwrap().clear();
    assert!(case.index.lookup("alpha", 40).1.is_empty());
    let db = rusqlite::Connection::open(case.index.path()).unwrap();
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn search_recovers_from_a_corrupt_database_and_falls_back_to_memory() {
    let case = SearchCase::new(
        "search-corrupt",
        vec![(
            "s1".to_string(),
            json!([{"kind":"user","text":"recoverable methane","ts":1}]),
        )],
    );
    fs::write(case.index.path(), b"not a sqlite database at all").unwrap();
    let found = case.index.lookup("methane", 40);
    assert_eq!(line_of(&found, "s1").as_deref(), Some("recoverable methane"));

    // A cancelled lookup returns nothing without writing the index.
    let cancelled = case.index.lookup_cancelled("methane", 40, &|| true);
    assert!(cancelled.0.is_empty() && cancelled.1.is_empty());

    // When the database path cannot be opened at all, the lookup still answers from memory.
    let broken = SearchCase::new(
        "search-memory",
        vec![(
            "s1".to_string(),
            json!([{"kind":"user","text":"in memory argon","ts":1}]),
        )],
    );
    let _ = fs::remove_file(broken.index.path());
    fs::create_dir(broken.index.path()).unwrap();
    let found = broken.index.lookup("argon", 40);
    assert_eq!(line_of(&found, "s1").as_deref(), Some("in memory argon"));
}

#[test]
fn search_waits_for_a_busy_database_instead_of_falling_back_to_memory() {
    let case = SearchCase::new(
        "search-busy",
        vec![("s1".to_string(), json!([{"kind":"user","text":"seed message","ts":1}]))],
    );
    // Build the on-disk index first so the second writer contends on an existing schema.
    assert!(line_of(&case.index.lookup("seed", 40), "s1").is_some());

    let db_path = case.index.path().to_path_buf();
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        conn.execute_batch("COMMIT").unwrap();
    });
    locked_rx.recv().unwrap();
    case.append("s1", &json!({"kind":"user","text":"waited message","ts":2}));

    let (done_tx, done_rx) = mpsc::channel();
    let index = case.index.clone();
    let lookup_thread = std::thread::spawn(move || {
        let found = index.lookup("waited", 40);
        done_tx.send(found).unwrap();
    });
    assert!(
        done_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "the refresh must wait while the other writer holds the lock"
    );
    release_tx.send(()).unwrap();
    let found = done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the lookup finishes once the lock is released");
    lookup_thread.join().unwrap();
    holder.join().unwrap();
    assert_eq!(line_of(&found, "s1").as_deref(), Some("waited message"));

    // The hit came from the shared file: the row refreshed during the wait persisted on disk.
    let conn = rusqlite::Connection::open(case.index.path()).unwrap();
    let persisted: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE body = 'waited message'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(persisted, 1, "the lookup must not have used the in-memory fallback");
}

#[test]
fn old_cut_replies_are_restored_from_the_transcript() {
    let cut = "x".repeat(4000);
    let full = format!("{cut} and the rest");
    let case = SearchCase::new(
        "search-old-cut",
        vec![("s1".to_string(), json!([{"kind":"assistant","text":cut,"ts":1}]))],
    );
    write_json(
        &paths::transcript_json(&case.session_dir("s1")),
        &json!({"items":[{"role":"assistant","content":[{"type":"output_text","text":full}]}]}),
    );
    let line = line_of(&case.index.lookup("and the rest", 40), "s1").unwrap();
    assert!(line.contains("and the rest"), "{line}");
}

#[test]
fn warm_builds_the_index_in_the_background() {
    let case = SearchCase::new(
        "search-warm",
        vec![("s1".to_string(), json!([{"kind":"user","text":"warm startup","ts":1}]))],
    );
    case.index.warm();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !case.index.path().exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(case.index.path().exists(), "warm thread must build search.sqlite3");
    std::thread::sleep(Duration::from_millis(150));
}

// ---- snapshot_gc ---------------------------------------------------------------------------------- //

fn git_raw(args: &[&str], cwd: &Path, envs: &[(&str, &str)], stdin: Option<&str>) -> String {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    command.env_clear();
    for (name, value) in std::env::vars_os() {
        if !name.to_string_lossy().starts_with("GIT_") {
            command.env(name, value);
        }
    }
    for (name, value) in envs {
        command.env(name, value);
    }
    command.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("git must be installed for snapshot_gc tests");
    if let Some(text) = stdin {
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_snapshot_repo(repo: &Path, workdir: &Path) {
    fs::create_dir_all(repo).unwrap();
    fs::create_dir_all(workdir).unwrap();
    let status = Command::new("git")
        .arg(format!("--git-dir={}", repo.display()))
        .args(["init", "-q"])
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success());
    fs::write(repo.join("workdir"), format!("{}\n", resolved(workdir).display())).unwrap();
    git_raw(&["symbolic-ref", "HEAD", "refs/heads/master"], repo, &[], None);
}

fn commit_at(repo: &Path, workdir: &Path, text: &str, epoch: i64) -> String {
    fs::write(workdir.join("file.txt"), text).unwrap();
    git_raw(
        &[
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            &format!("--git-dir={}", repo.display()),
            &format!("--work-tree={}", workdir.display()),
            "add",
            "-A",
        ],
        workdir,
        &[],
        None,
    );
    let tree = git_raw(
        &[
            &format!("--git-dir={}", repo.display()),
            &format!("--work-tree={}", workdir.display()),
            "write-tree",
        ],
        workdir,
        &[],
        None,
    );
    let tree = tree.trim().to_string();
    let date = format!("{epoch} +0000");
    let commit = git_raw(
        &[
            &format!("--git-dir={}", repo.display()),
            "-c",
            "user.name=freehand",
            "-c",
            "user.email=freehand@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &tree,
        ],
        repo,
        &[
            ("GIT_AUTHOR_DATE", date.as_str()),
            ("GIT_COMMITTER_DATE", date.as_str()),
        ],
        Some("checkpoint\n"),
    );
    commit.trim().to_string()
}

fn pin(repo: &Path, oid: &str) {
    git_raw(
        &[
            &format!("--git-dir={}", repo.display()),
            "update-ref",
            &format!("{PIN}{oid}"),
            oid,
        ],
        repo,
        &[],
        None,
    );
}

fn pins(repo: &Path) -> Vec<String> {
    let out = git_raw(
        &[
            &format!("--git-dir={}", repo.display()),
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            PIN,
        ],
        repo,
        &[],
        None,
    );
    let mut rows: Vec<String> = out
        .lines()
        .map(|line| line.split_whitespace().nth(1).unwrap_or_default().to_string())
        .collect();
    rows.sort();
    rows
}

fn age_file(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_secs() as i64)
        .unwrap_or(0)
}

fn write_session_snapshots(dir: &Path, workdir: &Path, entries: &Value) {
    write_json(
        &dir.join("config.json"),
        &json!({"workdir": resolved(workdir).display().to_string()}),
    );
    write_json(&dir.join("snapshots.json"), entries);
}

#[test]
fn maintain_tracks_live_pins_drops_unused_old_ones_and_cleans_temporaries() {
    let temp = Temp::new("gc-maintain");
    let home = temp.path.join("home");
    let work = temp.path.join("work");
    let repo = paths::snapshot_store_under(&home, &work);
    init_snapshot_repo(&repo, &work);
    let old = 1_000_000_000i64;
    let old_live = commit_at(&repo, &work, "one", old);
    let old_live_end = commit_at(&repo, &work, "one-end", old);
    let old_dead = commit_at(&repo, &work, "dead", old);
    let recent_dead = commit_at(&repo, &work, "recent", now_epoch());
    pin(&repo, &old_live);
    pin(&repo, &old_dead);
    pin(&repo, &recent_dead);
    write_session_snapshots(
        &home.join("sessions").join("s1"),
        &work,
        &json!([
            {"commit": old_live, "time": now_epoch() as f64, "end": old_live_end, "end_time": now_epoch() as f64}
        ]),
    );
    // A session in the trash keeps its entries regardless of age, so its commit stays live.
    let trash_commit = commit_at(&repo, &work, "trashed", old);
    pin(&repo, &trash_commit);
    write_session_snapshots(
        &home.join("trash").join("old-session"),
        &work,
        &json!([{"commit": trash_commit, "time": 1.0}]),
    );
    // Stale and fresh temporaries.
    fs::create_dir_all(repo.join("objects").join("ab")).unwrap();
    let stale = repo.join("objects").join("ab").join("tmp_obj_old");
    fs::write(&stale, b"stale").unwrap();
    age_file(&stale, 2 * 86_400);
    let fresh = repo.join("objects").join("ab").join("tmp_obj_new");
    fs::write(&fresh, b"fresh").unwrap();

    let actions = snapshot_gc::maintain(&repo);
    let kept = pins(&repo);
    assert!(kept.contains(&old_live), "live checkpoint stays pinned");
    assert!(kept.contains(&old_live_end), "live end checkpoint stays pinned");
    assert!(
        kept.contains(&trash_commit),
        "trash entries keep their files until the trash expires"
    );
    assert!(kept.contains(&recent_dead), "recent objects are left alone");
    assert!(!kept.contains(&old_dead), "unused old pin is removed");
    assert!(!stale.exists(), "stale temporary object is removed");
    assert!(fresh.exists(), "fresh temporary object is kept");
    assert!(
        actions.iter().any(|line| line.contains("1 unused snapshot references")),
        "{actions:?}"
    );
}

#[test]
fn maintain_replaces_the_legacy_branch_with_per_checkpoint_pins() {
    let temp = Temp::new("gc-legacy");
    let home = temp.path.join("home");
    let work = temp.path.join("work");
    let repo = paths::snapshot_store_under(&home, &work);
    init_snapshot_repo(&repo, &work);
    let old = 1_000_000_000i64;
    let tip = commit_at(&repo, &work, "legacy", old);
    git_raw(
        &[
            &format!("--git-dir={}", repo.display()),
            "update-ref",
            "refs/heads/master",
            &tip,
        ],
        &repo,
        &[],
        None,
    );
    write_session_snapshots(
        &home.join("sessions").join("s1"),
        &work,
        &json!([{"commit": tip, "time": now_epoch() as f64}]),
    );
    let actions = snapshot_gc::maintain(&repo);
    assert!(
        actions
            .iter()
            .any(|line| line.contains("replace legacy snapshot chain with per-checkpoint references")),
        "{actions:?}"
    );
    assert!(
        pins(&repo).contains(&tip),
        "the live legacy commit is pinned before the branch is deleted"
    );
    let branch = Command::new("git")
        .args([
            format!("--git-dir={}", repo.display()),
            "show-ref".to_string(),
            "--verify".to_string(),
            "refs/heads/master".to_string(),
        ])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(!branch.status.success(), "the legacy branch is deleted");
}

#[test]
fn maintain_skips_invalid_data_dry_runs_and_busy_repositories() {
    let temp = Temp::new("gc-skip");
    let home = temp.path.join("home");
    let work = temp.path.join("work");
    let repo = paths::snapshot_store_under(&home, &work);
    init_snapshot_repo(&repo, &work);
    let old = 1_000_000_000i64;
    let dead = commit_at(&repo, &work, "dead", old);
    pin(&repo, &dead);
    write_session_snapshots(
        &home.join("sessions").join("bad"),
        &work,
        &json!([{"commit": "not-a-checkpoint", "time": now_epoch() as f64}]),
    );
    let actions = snapshot_gc::maintain(&repo);
    assert!(
        actions
            .iter()
            .any(|line| line.contains("skipped snapshot maintenance") && line.contains("invalid checkpoint")),
        "{actions:?}"
    );
    assert!(pins(&repo).contains(&dead), "a skipped sweep changes nothing");

    // Dry run without a lock file returns immediately; with one it reports but changes nothing.
    write_json(&home.join("sessions").join("bad").join("snapshots.json"), &json!([]));
    // The failed sweep above created the lock carrier (`_locked` opens it before reading sessions).
    fs::remove_file(repo.join("freehand.lock")).unwrap();
    assert!(snapshot_gc::maintain_with(&repo, true, None).is_empty());
    fs::write(repo.join("freehand.lock"), b"").unwrap();
    let dry = snapshot_gc::maintain_with(&repo, true, None);
    assert!(
        dry.iter().any(|line| line.contains("unused snapshot references")),
        "{dry:?}"
    );
    assert!(pins(&repo).contains(&dead), "dry run keeps pins");

    // A lock held by another owner is skipped rather than queued behind the next turn.
    let _held =
        freehand_core::lock::try_acquire_ordered(freehand_core::lock::LockKind::Home, &repo.join("freehand.lock"))
            .unwrap();
    let busy = snapshot_gc::maintain(&repo);
    assert!(
        busy.iter().any(|line| line.contains("skipped snapshot maintenance")),
        "{busy:?}"
    );
    drop(_held);
    assert!(!snapshot_gc::maintain(&repo).iter().any(|line| line.contains("skipped")));
}

#[test]
fn schedule_runs_at_most_one_sweep_a_day_in_the_background() {
    let temp = Temp::new("gc-schedule");
    let home = temp.path.join("home");
    let work = temp.path.join("work");
    let repo = paths::snapshot_store_under(&home, &work);
    init_snapshot_repo(&repo, &work);
    let dead = commit_at(&repo, &work, "dead", 1_000_000_000);
    pin(&repo, &dead);
    // The sweep only runs for repositories whose workdir marker is older than a day.
    age_file(&repo.join("workdir"), 2 * 86_400);
    snapshot_gc::schedule(&repo);
    let marker_path = repo.parent().unwrap().join(".last-maintenance");
    assert!(marker_path.exists(), "schedule touches the daily marker");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while pins(&repo).contains(&dead) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !pins(&repo).contains(&dead),
        "the background sweep reconciles unused pins"
    );

    // Not a snapshots root: nothing happens and no marker is written.
    let other = temp.path.join("elsewhere").join("repo");
    fs::create_dir_all(&other).unwrap();
    snapshot_gc::schedule(&other);
    assert!(!other.parent().unwrap().join(".last-maintenance").exists());
}

#[test]
fn gc_reconciles_snapshot_pins_and_reports_stale_temporaries() {
    let temp = Temp::new("gc-flow");
    let home = temp.path.join("home");
    let work = temp.path.join("work");
    let repo = paths::snapshot_store_under(&home, &work);
    init_snapshot_repo(&repo, &work);
    let old = 1_000_000_000i64;
    let live = commit_at(&repo, &work, "live", old);
    let dead = commit_at(&repo, &work, "dead", old);
    pin(&repo, &live);
    pin(&repo, &dead);
    write_session_snapshots(
        &home.join("sessions").join("s1"),
        &work,
        &json!([{"commit": live, "time": now_epoch() as f64}]),
    );
    fs::create_dir_all(repo.join("objects").join("cd")).unwrap();
    let stale = repo.join("objects").join("cd").join("tmp_obj_stale");
    fs::write(&stale, b"0123456789").unwrap();
    age_file(&stale, 2 * 86_400);
    fs::write(repo.join("freehand.lock"), b"").unwrap();

    let dry = store::gc_under(&home, 30.0, true).unwrap();
    let repo_name = repo.file_name().unwrap().to_string_lossy().into_owned();
    let removal_label = format!(
        "snapshots/{repo_name}/{} (stale temporary data)",
        Path::new("objects").join("cd").join("tmp_obj_stale").display()
    );
    assert!(
        dry.actions
            .iter()
            .any(|line| line.contains(&removal_label) && line.contains("would remove")),
        "{:?}",
        dry.actions
    );
    assert!(
        dry.actions
            .iter()
            .any(|line| line.contains("unused snapshot references")),
        "{:?}",
        dry.actions
    );
    assert!(stale.exists() && pins(&repo).contains(&dead), "dry gc changes nothing");

    let report = store::gc_under(&home, 30.0, false).unwrap();
    assert!(!stale.exists(), "stale temporary removed by gc");
    let kept = pins(&repo);
    assert!(kept.contains(&live));
    assert!(!kept.contains(&dead));
    assert!(
        report.actions.iter().all(|line| !line.contains("could not remove")),
        "{:?}",
        report.actions
    );
}

/// Set a path's mtime for a file or a directory (Windows directories need `FILE_FLAG_BACKUP_SEMANTICS`).
#[cfg(windows)]
fn set_modified(path: &Path, when: SystemTime) {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            attributes: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn SetFileTime(
            handle: *mut c_void,
            created: *const FileTime,
            accessed: *const FileTime,
            written: *const FileTime,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    let ticks = when
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .div_euclid(100)
        + 116_444_736_000_000_000;
    let stamp = FileTime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call; the handle is asserted non-null and closed below.
    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            SHARE_ALL,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        );
        assert_ne!(
            handle as isize,
            -1,
            "open {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
        let ok = SetFileTime(handle, std::ptr::null(), std::ptr::null(), &stamp);
        let err = std::io::Error::last_os_error();
        CloseHandle(handle);
        assert!(ok != 0, "set mtime on {}: {err}", path.display());
    }
}

#[cfg(unix)]
fn set_modified(path: &Path, when: SystemTime) {
    let file = fs::File::open(path).unwrap();
    file.set_modified(when).unwrap();
}

fn age_path(path: &Path, days: u64) {
    set_modified(path, SystemTime::now() - Duration::from_secs(days * 86_400));
}

/// Make a directory link (a junction on Windows, which needs no elevation).
fn make_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }
}

#[test]
fn gc_skips_a_path_reached_through_a_linked_intermediate_directory() {
    let temp = Temp::new("gc-link-mid");
    let home = temp.path.join("home");
    fs::create_dir_all(&home).unwrap();
    let outside = temp.path.join("outside");
    let old = outside.join("old-session");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("keep.txt"), b"0123456789").unwrap();
    age_path(&old, 60);
    if !make_dir_link(&outside, &home.join("trash")) {
        return;
    }
    let report = store::gc_under(&home, 30.0, false).unwrap();
    assert_eq!(
        report.actions,
        vec![format!(
            "  skipped trash/old-session: it is reached through a link or is not under {}",
            home.display()
        )]
    );
    assert_eq!(report.freed, 0);
    assert_eq!(fs::read(old.join("keep.txt")).unwrap(), b"0123456789");
}

#[test]
fn gc_gives_a_link_entry_zero_bytes_and_never_follows_links_inside_a_tree() {
    let temp = Temp::new("gc-link-entry");
    let home = temp.path.join("home");
    let trash = paths::trash_dir_under(&home);
    fs::create_dir_all(&trash).unwrap();
    let outside = temp.path.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("big.bin"), b"0123456789".repeat(10)).unwrap();
    age_path(&outside, 60);

    // A real old session holding one real file and a link to the outside folder: only the real file counts.
    let old = trash.join("old-session");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("inner.txt"), b"0123456789").unwrap();
    if !make_dir_link(&outside, &old.join("linked")) {
        return;
    }
    age_path(&old, 60);

    // A link entry itself: removed without following it and reported as zero bytes.
    let top_link = trash.join("top-link");
    if !make_dir_link(&outside, &top_link) {
        return;
    }

    let report = store::gc_under(&home, 30.0, false).unwrap();
    assert_eq!(
        report.actions,
        vec![
            "  removed trash/old-session (10 B)".to_string(),
            "  removed trash/top-link (0 B)".to_string(),
        ]
    );
    assert_eq!(report.freed, 10);
    assert!(!old.exists());
    assert!(
        fs::symlink_metadata(&top_link).is_err(),
        "the link entry itself is removed"
    );
    assert_eq!(
        fs::read(outside.join("big.bin")).unwrap().len(),
        100,
        "the outside target is untouched"
    );
}

// ---- transcript load_state (0.2.1) ----------------------------------------------------------------- //

#[test]
fn load_state_uses_the_last_good_transcript_on_an_offline_edit_or_broken_file() {
    let temp = Temp::new("load-state");
    let dir = temp.path.join("session");
    fs::create_dir_all(paths::state_dir(&dir)).unwrap();
    let good = serde_json::to_string(&json!({"items":[{"role":"user","content":"good"}]})).unwrap() + "\n";
    let edited = serde_json::to_string(&json!({"items":[{"role":"user","content":"offline edit"}]})).unwrap() + "\n";
    fs::write(paths::transcript_json(&dir), &edited).unwrap();
    fs::write(paths::transcript_last_good(&dir), &good).unwrap();
    let meta_value = json!({"turn": 1, "transcript_sha": "different-sha"});
    write_json(&paths::meta_json(&dir), &meta_value);
    let mut meta = Value::Object(Map::new());
    let store = TranscriptStore::load_with_meta(&dir, &mut meta);
    assert_eq!(store.items, vec![json!({"role":"user","content":"good"})]);
    assert_eq!(store.transcript_sha, freehand_core::hash::sha256_hex(good.as_bytes()));
    assert_eq!(store.saved_bytes, good.len());
    assert_eq!(store.saved_len, 1);
    assert_eq!(meta["cost_known"], false, "missing spend is not zero spend");

    // A broken transcript with no `last_good` reads as empty and never claims the broken bytes are ours.
    let broken = temp.path.join("broken");
    fs::create_dir_all(paths::state_dir(&broken)).unwrap();
    fs::write(paths::transcript_json(&broken), b"{not json").unwrap();
    write_json(&paths::meta_json(&broken), &json!({"turn": 1, "transcript_sha": "old"}));
    let mut meta = Value::Object(Map::new());
    let store = TranscriptStore::load_with_meta(&broken, &mut meta);
    assert!(store.items.is_empty());
    assert_eq!(store.transcript_sha, "");

    // Matching bytes keep their hash and byte count.
    let matching = temp.path.join("matching");
    fs::create_dir_all(paths::state_dir(&matching)).unwrap();
    fs::write(paths::transcript_json(&matching), &good).unwrap();
    let sha = freehand_core::hash::sha256_hex(good.as_bytes());
    write_json(&paths::meta_json(&matching), &json!({"turn": 2, "transcript_sha": sha}));
    let mut meta = Value::Object(Map::new());
    let store = TranscriptStore::load_with_meta(&matching, &mut meta);
    assert_eq!(store.items.len(), 1);
    assert_eq!(store.transcript_sha, sha);
    assert_eq!(store.saved_bytes, good.len());
}

// Keep `models` and `HashMap` referenced for follow-up assertions in derived tests.
#[test]
fn synced_efforts_is_the_cached_table() {
    let cache: Map<String, Value> = Map::new();
    let _: HashMap<String, String> = HashMap::new();
    assert!(models::synced_efforts_with(&cache).is_empty());
}
