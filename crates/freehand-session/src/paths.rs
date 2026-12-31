//! Paths inside `~/.freehand/` and inside a session directory.
//!
//! Every function here is a byte-for-byte port of the path the Python runtime builds (`session.py`, `auth.py`,
//! `agent.py`, `snapshots.py`). The names are part of the cross-runtime contract: the CLI, the web backend and the
//! desktop shell all read the same tree, so `.state/`, `log/` and `snapshots.git` are spelled here exactly as they
//! are there.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The environment variable that moves the whole tree elsewhere.
pub const HOME_ENV: &str = "FREEHAND_HOME";

/// `auth.home()`: `FREEHAND_HOME` when set and non-empty, else `~/.freehand`.
///
/// Python is `Path(os.environ.get("FREEHAND_HOME") or (Path.home() / ".freehand"))` (`auth.home`), so an empty
/// variable counts as unset — the `or` is not an `is not None`. No `~` expansion, no canonicalisation.
pub fn home() -> PathBuf {
    home_from(|name| env::var_os(name), &user_home())
}

/// `auth.home()/history` — the shared input history (`inputs.ProjectHistory`, `inputs.ProjectHistory`).
pub fn history_file() -> PathBuf {
    home().join("history")
}

/// [`home`] with the environment and the user's home directory injected, so the rule can be tested without
/// mutating process-global state.
pub fn home_from<F>(getenv: F, user_home: &Path) -> PathBuf
where
    F: Fn(&str) -> Option<OsString>,
{
    match getenv(HOME_ENV) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => user_home.join(".freehand"),
    }
}

/// `Path.home()`: `$HOME` on Unix and Git Bash, `%USERPROFILE%` on Windows (then `%HOMEDRIVE%%HOMEPATH%`).
///
/// A host with none of them falls back to `.` instead of raising as Python does; the tree is only created under a
/// directory the person can name, and a missing home is not recoverable by guessing.
pub fn user_home() -> PathBuf {
    let nonempty = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    // Python `Path.home()` on Windows is `USERPROFILE` (then `HOMEDRIVE`+`HOMEPATH`, with `HOME` taking over
    // only in that branch); on Unix it is `HOME` (F29). Checking `HOME` first on Windows split from the Python
    // sessions a Git Bash user shares.
    #[cfg(windows)]
    {
        if let Some(value) = nonempty("USERPROFILE") {
            return PathBuf::from(value);
        }
        if nonempty("HOMEPATH").is_some() {
            if let Some(home) = nonempty("HOME") {
                return PathBuf::from(home);
            }
            let mut joined = nonempty("HOMEDRIVE").unwrap_or_default();
            joined.push(nonempty("HOMEPATH").unwrap_or_default());
            return PathBuf::from(joined);
        }
        if let Some(value) = nonempty("HOME") {
            return PathBuf::from(value);
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(value) = nonempty("HOME") {
            return PathBuf::from(value);
        }
        if let Some(value) = nonempty("USERPROFILE") {
            return PathBuf::from(value);
        }
        if let (Some(drive), Some(path)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
            let mut joined = drive;
            joined.push(path);
            return PathBuf::from(joined);
        }
    }
    PathBuf::from(".")
}

// ---- under `$FREEHAND_HOME` -------------------------------------------------------------------------------------- //

pub fn sessions_dir() -> PathBuf {
    sessions_dir_under(&home())
}

pub fn sessions_dir_under(home: &Path) -> PathBuf {
    home.join("sessions")
}

pub fn session_dir(sid: &str) -> PathBuf {
    sessions_dir().join(sid)
}

/// `config.json` — the person's settings (`session.settings_path`, `session.settings_path`).
pub fn settings_path() -> PathBuf {
    settings_path_under(&home())
}

pub fn settings_path_under(home: &Path) -> PathBuf {
    home.join("config.json")
}

/// `config.lock` — the settings read-modify-write lock; always empty, only a flock carrier (`session.load_settings`).
pub fn config_lock() -> PathBuf {
    config_lock_under(&home())
}

pub fn config_lock_under(home: &Path) -> PathBuf {
    home.join("config.lock")
}

pub fn auth_json() -> PathBuf {
    auth_json_under(&home())
}

pub fn auth_json_under(home: &Path) -> PathBuf {
    home.join("auth.json")
}

/// `auth.lock` — token-refresh serialisation (`auth.Store.api_keys`).
pub fn auth_lock() -> PathBuf {
    auth_lock_under(&home())
}

pub fn auth_lock_under(home: &Path) -> PathBuf {
    home.join("auth.lock")
}

/// `host_id` — one `urn:uuid:...` line (`auth.Store.host_id`).
pub fn host_id() -> PathBuf {
    host_id_under(&home())
}

pub fn host_id_under(home: &Path) -> PathBuf {
    home.join("host_id")
}

/// `models.json` — the model catalogue cache (`session.save_setting`).
pub fn models_json() -> PathBuf {
    models_json_under(&home())
}

pub fn models_json_under(home: &Path) -> PathBuf {
    home.join("models.json")
}

/// The person's own instructions for every session (`session.user_file`, `session.user_file`).
pub fn user_agents_md() -> PathBuf {
    user_agents_md_under(&home())
}

pub fn user_agents_md_under(home: &Path) -> PathBuf {
    home.join("AGENTS.md")
}

pub fn skills_dir() -> PathBuf {
    skills_dir_under(&home())
}

pub fn skills_dir_under(home: &Path) -> PathBuf {
    home.join("skills")
}

pub fn workspaces_dir() -> PathBuf {
    workspaces_dir_under(&home())
}

pub fn workspaces_dir_under(home: &Path) -> PathBuf {
    home.join("workspaces")
}

/// The default working directory of a session started with no project (`session.refresh_models`).
pub fn workspace_dir(sid: &str) -> PathBuf {
    workspaces_dir().join(sid)
}

pub fn workspace_dir_under(home: &Path, sid: &str) -> PathBuf {
    workspaces_dir_under(home).join(sid)
}

pub fn trash_dir() -> PathBuf {
    trash_dir_under(&home())
}

pub fn trash_dir_under(home: &Path) -> PathBuf {
    home.join("trash")
}

/// `trash/<original name>` — a deleted session is moved here, never deleted (`session.trash`).
pub fn trash_entry(name: &str) -> PathBuf {
    trash_dir().join(name)
}

pub fn trash_entry_under(home: &Path, name: &str) -> PathBuf {
    trash_dir_under(home).join(name)
}

/// `session.TRASHED_AT`: when a session went to the trash, written before it becomes visible to
/// `gc` so the retention window starts at the move, not at the last turn (`session.TRASHED_AT`).
pub const TRASHED_AT: &str = ".trashed-at";

/// `d / TRASHED_AT` — the timestamp file inside a session, before and after it is moved to `trash/`.
pub fn trashed_at(session: &Path) -> PathBuf {
    session.join(TRASHED_AT)
}

/// `trace/<session id>` — the headless call trace, outside the session tree (`cli.reasoning_round_trip.call`).
pub fn trace_dir() -> PathBuf {
    trace_dir_under(&home())
}

pub fn trace_dir_under(home: &Path) -> PathBuf {
    home.join("trace")
}

/// `snapshots/` — one private git repository per folder ever worked in (`snapshots.SnapshotError`).
pub fn snapshots_dir() -> PathBuf {
    snapshots_dir_under(&home())
}

pub fn snapshots_dir_under(home: &Path) -> PathBuf {
    home.join("snapshots")
}

/// `snapshots/<workdir name>-<sha256(realpath(workdir))[:16]>` (`snapshots.SnapshotConflict`).
///
/// The key is over the resolved path, so two names for one folder share a store. `resolve()` is Python's
/// `Path.resolve()`, strict by default in 3.13; a missing folder keeps the path as given here, because this only
/// builds a name and must not fail the caller.
pub fn snapshot_store(workdir: &Path) -> PathBuf {
    snapshot_store_under(&home(), workdir)
}

pub fn snapshot_store_under(home: &Path, workdir: &Path) -> PathBuf {
    // Windows canonicalize returns a verbatim path; Python's Path.resolve() does not, and one folder must map to
    // one store key on both runtimes (X A1).
    let resolved =
        freehand_core::paths::strip_verbatim_path(&workdir.canonicalize().unwrap_or_else(|_| workdir.to_path_buf()));
    let key = hex16(&resolved.to_string_lossy());
    let name = resolved
        .file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .filter(|part| !part.is_empty())
        .unwrap_or_else(|| "root".to_string());
    snapshots_dir_under(home).join(format!("{name}-{key}"))
}

fn hex16(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

// ---- inside one session directory -------------------------------------------------------------------------------- //

pub fn prompt_md(session: &Path) -> PathBuf {
    session.join("prompt.md")
}

pub fn config_json(session: &Path) -> PathBuf {
    session.join("config.json")
}

pub fn session_json(session: &Path) -> PathBuf {
    session.join("session.json")
}

/// `task.md` — headless only: `context_block + task + "\n"` (`cli.cmd_check`).
pub fn task_md(session: &Path) -> PathBuf {
    session.join("task.md")
}

pub fn transcript_json(session: &Path) -> PathBuf {
    session.join("transcript.json")
}

pub fn messages_json(session: &Path) -> PathBuf {
    session.join("messages.json")
}

pub fn log_dir(session: &Path) -> PathBuf {
    session.join("log")
}

pub fn journal_jsonl(session: &Path) -> PathBuf {
    log_dir(session).join("journal.jsonl")
}

pub fn harness_log(session: &Path) -> PathBuf {
    log_dir(session).join("harness.log")
}

pub fn outputs_dir(session: &Path) -> PathBuf {
    log_dir(session).join("outputs")
}

pub fn result_md(session: &Path) -> PathBuf {
    log_dir(session).join("result.md")
}

pub fn state_dir(session: &Path) -> PathBuf {
    session.join(".state")
}

pub fn meta_json(session: &Path) -> PathBuf {
    state_dir(session).join("meta.json")
}

/// `.state/transcript.last_good.json` — the last transcript the API accepted (`agent.Agent.handle_refusal`).
pub fn transcript_last_good(session: &Path) -> PathBuf {
    state_dir(session).join("transcript.last_good.json")
}

/// The per-session mutual exclusion (`agent.Agent.tool_bash`) under the current FreeHand home.
///
/// POSIX keeps `.state/session.lock` inside the session; Windows uses `<home>/locks/<name>-<hash>.lock` so the
/// session folder can move to the trash while locked (`osutil.session_lock_path`, 0.2.0).
pub fn session_lock(session: &Path) -> PathBuf {
    session_lock_in(session, &home())
}

/// [`session_lock`] with the home supplied explicitly (needed by `trash_under` and tests using a temp home).
pub fn session_lock_in(session: &Path, home: &Path) -> PathBuf {
    freehand_core::lock::session_lock_path_in(session, home)
}

pub fn images_dir(session: &Path) -> PathBuf {
    session.join("images")
}

pub fn snapshots_json(session: &Path) -> PathBuf {
    session.join("snapshots.json")
}

/// `snapshots.git/` — a session from before the shared store keeps its own repository (`snapshots.SnapshotConflict.__init__`).
pub fn snapshots_git(session: &Path) -> PathBuf {
    session.join("snapshots.git")
}

/// `log/outputs/compaction-{turn:04d}-{hex8}.json` — the transcript archived before a compaction
/// (`agent.Agent.compact_context`).
pub fn compaction_archive(session: &Path, turn: u64, hex8: &str) -> PathBuf {
    outputs_dir(session).join(format!("compaction-{turn:04}-{hex8}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freehand_home_wins_and_empty_counts_as_unset() {
        let user_home = Path::new("C:\\Users\\Ada");
        let set = home_from(|_| Some(OsString::from("D:\\state")), user_home);
        assert_eq!(set, Path::new("D:\\state"));
        let empty = home_from(|_| Some(OsString::new()), user_home);
        assert_eq!(empty, user_home.join(".freehand"));
        let unset = home_from(|_| None, user_home);
        assert_eq!(unset, user_home.join(".freehand"));
    }

    #[test]
    fn snapshot_store_names_carry_the_workdir_and_eight_bytes_of_sha256() {
        let dir = std::env::temp_dir().join(format!("fh-paths-snap-{}", std::process::id()));
        let home = dir.join("home");
        let workdir = dir.join("demo");
        std::fs::create_dir_all(&workdir).unwrap();
        let store = snapshot_store_under(&home, &workdir);
        let name = store.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("demo-"), "{name}");
        let key = name.rsplit('-').next().unwrap();
        assert_eq!(key.len(), 16, "{name}");
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
        // The same folder through another spelling resolves to the same store.
        let through_dot = workdir.join(".");
        assert_eq!(snapshot_store_under(&home, &through_dot), store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
