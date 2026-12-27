//! `session.json`: what a session is to the sidebar and to `sessions list`.
//!
//! The stored body is the upstream one (`session.set_title`): `id`, `cwd`, `project`, `created`, `interactive`,
//! with `title` appended by `set_title` (`session.set_title`) and `worktree` by a worktree start. Two fields are
//! added on purpose:
//!
//! * `title` — upstream stores it too, but only after someone names the session.
//! * `preview` — the first line of the person's first message. Upstream re-reads `transcript.json` to get it every
//!   time a list is drawn (`session.info`, called from `info`), so a sidebar of 40 sessions parses hundreds of
//!   megabytes. [`list`] here never opens a transcript: it reads this field, and the runtime writes it back when the
//!   first message is sent. This is the performance item the audit accepted (`docs/14-upstream-audit-crossref.md`
//!   row 33): the visible text is unchanged, the O(N x transcript) read is gone.
//!
//! `updated` is **not** stored: upstream derives it from the mtime of `.state/meta.json` when that file holds
//! anything, else from `session.json` (`session.sync_catalog`). Storing it would freeze a value the filesystem owns.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::paths;

/// The session's optional worktree: its own branch and folder, started from a project (`session.refresh_models`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worktree {
    pub branch: String,
    pub base: String,
}

/// The stored summary of one session.
///
/// The first block is written to `session.json`. The second block is derived on every read and never written: it is
/// what the list needs, and keeping it here means callers do not each re-derive it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionMeta {
    // ---- stored in session.json, in this order
    pub id: String,
    pub cwd: String,
    pub project: Option<String>,
    pub created: String,
    pub interactive: bool,
    pub worktree: Option<Worktree>,
    pub title: String,
    /// The first line of the person's first message, stored so listing never parses a transcript.
    pub preview: String,
    // ---- derived on read
    /// `meta.json`'s `turn` (`session.sync_catalog`).
    pub turns: u64,
    /// The last message's `time`, falling back to `updated` when zero (`session.sync_catalog`).
    pub asked: f64,
    /// `meta.json`'s mtime when it holds anything, else `session.json`'s (`session.sync_catalog`).
    pub updated: f64,
    pub has_messages: bool,
}

/// A session on disk.
#[derive(Debug, Clone)]
pub struct Session {
    pub dir: PathBuf,
    pub meta: SessionMeta,
}

// ----------------------------------------------------------------------------------------------------------------------
// Local time: `time.strftime`, without pulling a calendar crate in.

/// A wall-clock instant as the local time zone sees it, plus its UTC offset.
///
/// Injected into [`create_at`] so a test can pin the name and the `created` field; the production path calls
/// [`LocalTime::now`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Minutes east of UTC: `+08:00` is `480`, `-05:00` is `-300`.
    pub offset_minutes: i32,
}

impl LocalTime {
    pub fn now() -> Self {
        platform_time::now()
    }

    /// `time.strftime("%Y%m%d-%H%M%S")` — the first half of a session id, local time, no zone.
    pub fn stamp(&self) -> String {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// `time.strftime("%Y-%m-%dT%H:%M:%S%z")` — `%z` writes `+0800`, **without** a colon (`session.refresh_models`).
    pub fn iso8601(&self) -> String {
        let (sign, absolute) = if self.offset_minutes < 0 {
            ('-', -self.offset_minutes)
        } else {
            ('+', self.offset_minutes)
        };
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{:02}{:02}",
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            sign,
            absolute / 60,
            absolute % 60
        )
    }

    /// `time.strftime("%Y%m%d-%H%M%S") + "-" + uuid.uuid4().hex[:6]` (`session.refresh_models`).
    pub fn session_id(&self, suffix: &str) -> String {
        format!("{}-{}", self.stamp(), suffix)
    }
}

#[cfg(windows)]
mod platform_time {
    //! `GetLocalTime`, with the offset measured by handing the local fields to `LocalFileTimeToFileTime`: the
    //! difference between "local as if UTC" and the UTC it converts to is the zone offset, DST included.

    use super::LocalTime;

    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(out: *mut SystemTime);
        fn SystemTimeToFileTime(st: *const SystemTime, out: *mut FileTime) -> i32;
        fn LocalFileTimeToFileTime(local: *const FileTime, out: *mut FileTime) -> i32;
    }

    fn ticks(ft: FileTime) -> i128 {
        ((ft.high as i128) << 32) | ft.low as i128
    }

    pub(super) fn now() -> LocalTime {
        let mut st = SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        // SAFETY: `st` is a stack `SYSTEMTIME`; the API writes it and returns no error.
        unsafe { GetLocalTime(&mut st) };
        let mut as_utc = FileTime { low: 0, high: 0 };
        let mut utc = FileTime { low: 0, high: 0 };
        // SAFETY: both values are stack structs, and the calls only read `st` and write the two outputs; the
        // success of each is checked before the subtraction.
        let offset_minutes = unsafe {
            if SystemTimeToFileTime(&st, &mut as_utc) != 0 && LocalFileTimeToFileTime(&as_utc, &mut utc) != 0 {
                // 100 ns ticks; a minute is 600_000_000 of them.
                (ticks(as_utc) - ticks(utc)).div_euclid(600_000_000) as i32
            } else {
                0
            }
        };
        LocalTime {
            year: st.year as i32,
            month: st.month as u32,
            day: st.day as u32,
            hour: st.hour as u32,
            minute: st.minute as u32,
            second: st.second as u32,
            offset_minutes,
        }
    }
}

#[cfg(unix)]
mod platform_time {
    //! `localtime_r`, whose `tm_gmtoff` is the offset in seconds.

    use std::os::raw::{c_char, c_int, c_long};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::LocalTime;

    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }

    extern "C" {
        fn localtime_r(timer: *const i64, out: *mut Tm) -> *mut Tm;
    }

    pub(super) fn now() -> LocalTime {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        // SAFETY: `tm` is a zeroed stack `tm`; `localtime_r` writes it and `secs` outlives the call.
        unsafe { localtime_r(&secs, &mut tm) };
        LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
            offset_minutes: (tm.tm_gmtoff / 60) as i32,
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod platform_time {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::LocalTime;

    pub(super) fn now() -> LocalTime {
        // No local-time API is claimed here: UTC, offset zero, and the difference is recorded in the port notes.
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let days = secs / 86_400;
        let rem = secs % 86_400;
        let (year, month, day) = civil_from_days(days as i64);
        LocalTime {
            year,
            month,
            day,
            hour: (rem / 3600) as u32,
            minute: ((rem % 3600) / 60) as u32,
            second: (rem % 60) as u32,
            offset_minutes: 0,
        }
    }

    fn civil_from_days(days: i64) -> (i32, u32, u32) {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let mut year = (yoe + era * 400) as i32;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        if month <= 2 {
            year += 1;
        }
        (year, month, day)
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// session.json

/// The `session.json` body as the runtime writes it, in the upstream key order.
///
/// `title` and `preview` are appended only when non-empty, which is what makes a fresh session's bytes identical to
/// Python's: `create` writes five keys, `set_title` adds a sixth, `preview` a seventh.
pub fn meta_json(meta: &SessionMeta) -> Value {
    let mut map = Map::new();
    map.insert("id".to_string(), Value::String(meta.id.clone()));
    map.insert("cwd".to_string(), Value::String(meta.cwd.clone()));
    map.insert(
        "project".to_string(),
        match &meta.project {
            Some(project) => Value::String(project.clone()),
            None => Value::Null,
        },
    );
    map.insert("created".to_string(), Value::String(meta.created.clone()));
    map.insert("interactive".to_string(), Value::Bool(meta.interactive));
    if let Some(worktree) = &meta.worktree {
        let mut tree = Map::new();
        tree.insert("branch".to_string(), Value::String(worktree.branch.clone()));
        tree.insert("base".to_string(), Value::String(worktree.base.clone()));
        map.insert("worktree".to_string(), Value::Object(tree));
    }
    if !meta.title.is_empty() {
        map.insert("title".to_string(), Value::String(meta.title.clone()));
    }
    if !meta.preview.is_empty() {
        map.insert("preview".to_string(), Value::String(meta.preview.clone()));
    }
    Value::Object(map)
}

/// `json.dumps(value, indent=1, ensure_ascii=True) + "\n"` — the exact bytes Python writes.
///
/// The code-point escaping is `freehand-core`'s (including UTF-16 surrogate pairs for astral characters); this is
/// the same indented writer the transcript layer uses, with `ensure_ascii=True` instead of `False`. Python's
/// indented encoder spells strings exactly as the compact one does, so scalars and keys go through
/// [`py_json_dumps_ascii`].
/// `json.dumps(data, indent=1, ensure_ascii=True)` plus a newline, the exact bytes of every state file.
///
/// The writer lives in `freehand-core::jsonpy` so the provider-side `auth.json` refresh can use the same spelling;
/// here it is the transcript/meta writer upstream calls `json.dumps(..., indent=1)`.
pub fn py_dumps_indent_ascii(value: &Value) -> String {
    freehand_core::jsonpy::dumps_indent_ascii(value)
}

fn read_value(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&text).ok()
}

fn write_meta(dir: &Path, meta: &SessionMeta) -> io::Result<()> {
    let path = paths::session_json(dir);
    fs::create_dir_all(dir)?;
    freehand_core::fsutil::write_atomic(&path, py_dumps_indent_ascii(&meta_json(meta)).as_bytes())
}

/// `session._atomic_write_json`: the exact bytes, through a sibling temporary file.
///
/// Upstream's shape is `json.dumps(data, indent=1, ensure_ascii=False) + "\n"`, written to
/// `.{name}.{pid}.{hex6}.tmp` and moved over the target with `os.replace`. The indented writer is the transcript
/// layer's ([`crate::transcript::py_dumps_indent`]), which already spells `indent=1, ensure_ascii=False` and the
/// trailing newline; only the rename is added here. `os.replace` and [`fs::rename`] both replace an existing file, so
/// a half-written body is never visible: a reader sees the old file or the new one.
///
/// The newline is LF on every platform. Python's text mode writes CRLF on Windows; the port has always written LF
/// (`docs/06-impl-session.md`), and the parity oracle runs on a POSIX host where Python writes LF too.
pub fn atomic_write_json(path: &Path, data: &Value) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // One atomic writer for the workspace: unique temp name + fsync + rename + parent fsync (X A6).
    freehand_core::fsutil::write_atomic_unique(path, crate::transcript::py_dumps_indent(data).as_bytes())
}

/// Read one session directory.
///
/// A missing, unreadable or non-object `session.json` is *not* filled in: `info()` returns `{}` for a body it cannot
/// use (`session.all_sessions`), and the callers then drop the session because it has no `turns` and no
/// `has_messages` (`all_sessions`, `session.all_sessions`). Reading `messages.json`/`meta.json` anyway would make a
/// corrupt `session.json` list as a live session, which is a visible difference from Python. The returned session
/// keeps the directory name as its id so callers can still name the folder; every derived field is zero.
pub fn load(dir: &Path) -> io::Result<Session> {
    let Some(value) = read_value(&paths::session_json(dir)) else {
        return Ok(degraded(dir));
    };
    if !value.is_object() {
        return Ok(degraded(dir));
    }
    let mut meta = SessionMeta::default();
    apply_value(&mut meta, &value);
    if meta.id.is_empty() {
        meta.id = dir_name(dir);
    }
    fill_derived(dir, &mut meta);
    Ok(Session {
        dir: dir.to_path_buf(),
        meta,
    })
}

/// The `info() == {}` case: the directory and nothing else.
fn degraded(dir: &Path) -> Session {
    Session {
        dir: dir.to_path_buf(),
        meta: SessionMeta {
            id: dir_name(dir),
            ..SessionMeta::default()
        },
    }
}

fn apply_value(meta: &mut SessionMeta, value: &Value) {
    meta.id = string_field(value, "id");
    meta.cwd = string_field(value, "cwd");
    // Missing project falls back to cwd and missing interactive defaults to true, as upstream `project_path`
    // and `src.get("interactive", True)` do (F30).
    meta.project = value
        .get("project")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| value.get("cwd").and_then(|v| v.as_str()).map(|s| s.to_string()));
    meta.created = string_field(value, "created");
    meta.interactive = value.get("interactive").and_then(|v| v.as_bool()).unwrap_or(true);
    meta.title = string_field(value, "title");
    meta.preview = string_field(value, "preview");
    if let Some(tree) = value.get("worktree").filter(|v| v.is_object()) {
        meta.worktree = Some(Worktree {
            branch: string_field(tree, "branch"),
            base: string_field(tree, "base"),
        });
    }
}

fn string_field(value: &Value, key: &str) -> String {
    value.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

fn fill_derived(dir: &Path, meta: &mut SessionMeta) {
    let meta_path = paths::meta_json(dir);
    let meta_value = read_value(&meta_path);
    let meta_holds_anything = meta_value
        .as_ref()
        .and_then(|v| v.as_object())
        .map(|map| !map.is_empty())
        .unwrap_or(false);
    meta.turns = meta_value
        .as_ref()
        .and_then(|v| v.get("turn"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let session_path = paths::session_json(dir);
    meta.updated = if meta_holds_anything {
        mtime(&meta_path)
    } else {
        mtime(&session_path)
    };

    // `messages.json` is small (one record per sent message); only the transcript is the file we refuse to open.
    //
    // Python's block is `float(records[-1]["time"])` inside one `try`, whose `except (FileNotFoundError, ValueError,
    // KeyError, TypeError, IndexError)` sets both `asked = 0.0` and `has_messages = False` (`session.sync_catalog`).
    // A record whose `time` is missing or not a number therefore counts as "no messages", not as "a message at 0".
    let (asked, has_messages) = match read_value(&paths::messages_json(dir)) {
        Some(Value::Array(records)) if !records.is_empty() => records
            .last()
            .and_then(|record| record.get("time"))
            .and_then(number)
            .map(|time| (time, true))
            .unwrap_or((0.0, false)),
        _ => (0.0, false),
    };
    meta.has_messages = has_messages;
    // `data["asked"] = data["asked"] or data["updated"]` — `0.0` falls back to the mtime (`session.sync_catalog`).
    meta.asked = if asked == 0.0 { meta.updated } else { asked };
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse::<f64>().ok()))
}

fn mtime(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Every session, newest first, without reading transcripts.
///
/// Only directories holding a `session.json`, and only those that have sent a message or run a model call
/// (`session.model_metadata`). Ties keep `read_dir` order, as Python's stable sort does.
pub fn list(root: &Path) -> io::Result<Vec<Session>> {
    let mut found = Vec::new();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
            continue;
        }
        if !paths::session_json(&path).exists() {
            continue;
        }
        found.push(load(&path)?);
    }
    Ok(sorted(found))
}

fn sorted(mut found: Vec<Session>) -> Vec<Session> {
    found.retain(|session| session.meta.turns > 0 || session.meta.has_messages);
    found.sort_by(|a, b| {
        b.meta
            .asked
            .partial_cmp(&a.meta.asked)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    found
}

/// Sessions started in `cwd` (the interactive ones, unless told otherwise), most recently used first
/// (`session.trash`).
pub fn for_cwd(root: &Path, cwd: &Path, interactive_only: bool) -> io::Result<Vec<Session>> {
    let wanted = normalize_cwd(cwd);
    let mut found = list(root)?;
    found.retain(|session| session.meta.cwd == wanted && (session.meta.interactive || !interactive_only));
    // `list` already dropped the sessions without a message; the order is the same one.
    Ok(found)
}

/// `session.copy_journal` (0.2.0): *src*'s journal into *new*, whole lines only and written in one step.
///
/// Another process may be appending to the source journal, and a trailing line caught mid-write would otherwise join
/// the next record written here onto itself.
pub fn copy_journal(src: &Path, new: &Path) -> io::Result<()> {
    let data = match fs::read(paths::journal_jsonl(src)) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    // `data.rfind(b"\n") + 1`: a line without its newline is one still being written.
    let Some(end) = data.iter().rposition(|byte| *byte == b'\n').map(|at| at + 1) else {
        return Ok(());
    };
    let target = paths::journal_jsonl(new);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    freehand_core::fsutil::write_atomic_unique(&target, &data[..end])
}

/// `session.matching_sessions` (0.2.0): every session folder whose name starts with *prefix*, so that a caller can
/// tell "one match" from "several" before it picks one.
pub fn matching_sessions(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| dir.is_dir())
        .filter(|dir| {
            dir.file_name()
                .map(|name| name.to_string_lossy().starts_with(prefix))
                .unwrap_or(false)
        })
        .collect();
    found.sort();
    found
}

/// The one session whose name starts with `prefix`; none or several both give `None` (`session.for_cwd`).
pub fn find(root: &Path, prefix: &str) -> io::Result<Option<Session>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut matches = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(prefix) && fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false) {
            matches.push(entry.path());
        }
    }
    if matches.len() == 1 {
        Ok(Some(load(&matches[0])?))
    } else {
        Ok(None)
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// Creating

/// Everything [`create_at`] needs, with the clock and the random suffix injected so the bytes are reproducible.
#[derive(Debug, Clone)]
pub struct CreateOptions {
    pub cwd: PathBuf,
    /// The selected project root; `None` is the "no project" session (`project: null` upstream).
    pub project: Option<PathBuf>,
    pub interactive: bool,
    pub created: LocalTime,
    /// Six lowercase hex digits, `uuid.uuid4().hex[:6]`.
    pub suffix: String,
    pub worktree: Option<Worktree>,
    pub title: String,
    pub preview: String,
}

/// Create a session directory and its `session.json`.
///
/// Only the directory and the five-key body are made here; `prompt.md` and `config.json` belong to the agent and
/// settings layers, which write them into the directory this returns. Nothing else is created: no `log/`, no
/// `.state/` (those appear when an `Agent` starts, `agent.Agent`).
pub fn create_at(root: &Path, options: CreateOptions) -> io::Result<Session> {
    let id = options.created.session_id(&options.suffix);
    let dir = root.join(&id);
    fs::create_dir_all(root)?;
    // mkdir(exist_ok=False): an id collision is an error, never a silent overwrite of the existing session (X A2).
    fs::create_dir(&dir)?;
    let meta = SessionMeta {
        id,
        cwd: normalize_cwd(&options.cwd),
        project: options.project.as_deref().map(normalize_cwd),
        created: options.created.iso8601(),
        interactive: options.interactive,
        worktree: options.worktree,
        title: options.title,
        preview: options.preview,
        ..SessionMeta::default()
    };
    write_meta(&dir, &meta)?;
    load(&dir)
}

/// Create a session in `root` (the sessions directory) for `cwd`, now, with a random suffix.
///
/// `task` is the headless task text; it becomes `task.md` in the CLI layer, not part of `session.json`, so that the
/// body stays byte-identical to Python's.
pub fn create(root: &Path, cwd: &Path, _task: &str) -> io::Result<Session> {
    create_at(
        root,
        CreateOptions {
            cwd: cwd.to_path_buf(),
            project: Some(cwd.to_path_buf()),
            interactive: true,
            created: LocalTime::now(),
            suffix: random_suffix(),
            worktree: None,
            title: String::new(),
            preview: String::new(),
        },
    )
}

/// `uuid.uuid4().hex[:6]`: six lowercase hex digits from a random source.
///
/// `RandomState` is seeded per instance from the OS, so hashing a timestamp and the pid gives a fresh suffix per
/// call without adding a random-number crate.
pub fn random_suffix() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = RandomState::new().build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    hasher.write_u128(nanos);
    hasher.write_u32(std::process::id());
    format!("{:06x}", hasher.finish() & 0xff_ffff)
}

// ----------------------------------------------------------------------------------------------------------------------
// Forking

/// `session.fork`: a new session in `src`'s folder holding its conversation.
///
/// What moves: the transcript, the journal it is shown from, the message records, the images and the file snapshots.
/// What does not: `src` itself, and the files in the folder — both sessions work on them. The copy is titled
/// "… (branch)", so the two are told apart in `/resume`.
pub fn fork(src: &Path) -> io::Result<Session> {
    fork_with(src, None, None)
}

/// [`fork`] with the transcript items and message records the caller already holds (`/fork` passes the live ones,
/// `session.fork,579-584`).
pub fn fork_with(src: &Path, items: Option<Vec<Value>>, messages: Option<Value>) -> io::Result<Session> {
    let source = load(src)?;
    let root = src
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the session has no parent folder"))?
        .to_path_buf();
    let created = create_at(
        &root,
        CreateOptions {
            cwd: PathBuf::from(&source.meta.cwd),
            project: source.meta.project.as_ref().map(PathBuf::from),
            interactive: source.meta.interactive,
            created: LocalTime::now(),
            suffix: random_suffix(),
            worktree: None,
            title: String::new(),
            preview: String::new(),
        },
    )?;
    let new = created.dir.clone();

    // A failed fork removes the half-built session again (X A10): no orphan directory that list() would show.
    let filled: io::Result<()> = (|| -> io::Result<()> {
        // `session.new_config`: the settings, the prompt, the snapshots file, the two directories and the journal.
        for name in ["config.json", "prompt.md", "snapshots.json"] {
            let from = src.join(name);
            if from.is_file() {
                fs::copy(&from, new.join(name))?;
            }
        }
        for name in ["images", freehand_core::imagefiles::DIRECTORY, "snapshots.git"] {
            let from = src.join(name);
            if from.is_dir() {
                copy_dir(&from, &new.join(name))?;
            }
        }
        fs::create_dir_all(paths::log_dir(&new))?;
        copy_journal(src, &new)?;

        // The source's `.state/meta.json` carries the counters; the copy starts idle (`session.new_config`).
        let mut meta = read_value(&paths::meta_json(src)).unwrap_or_else(|| Value::Object(Map::new()));
        if let Some(map) = meta.as_object_mut() {
            map.insert("status".to_string(), Value::String("idle".to_string()));
            map.insert("finish_summary".to_string(), Value::Null);
        }

        // `messages.json` first, then `meta.json`, both through `_atomic_write_json` (`session._atomic_write_json`): a crash
        // between them leaves the two files describing one session, never a half-written one.
        let messages = match messages {
            Some(value) => value,
            None => read_value(&paths::messages_json(src)).unwrap_or_else(|| Value::Array(Vec::new())),
        };
        atomic_write_json(&paths::messages_json(&new), &messages)?;
        fs::create_dir_all(paths::state_dir(&new))?;
        atomic_write_json(&paths::meta_json(&new), &meta)?;

        // The transcript with its hash and last-good copy is what `Agent(new)` writes (`session._transcript_items`). The items
        // go through `_transcript_items`, so a fork of a session whose transcript was edited into a bare list works.
        let items = match items {
            Some(items) => items,
            None => transcript_items(src),
        };
        let mut store = crate::transcript::TranscriptStore {
            items,
            ..crate::transcript::TranscriptStore::default()
        };
        crate::transcript::save_transcript(&mut store, &new, &mut meta, true)?;
        // Upstream forks through a fresh Agent (meta t0 = now), so a source without t0 starts elapsed at ~0 (F30).
        let t0 = meta.get("t0").and_then(Value::as_f64).unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs_f64())
                .unwrap_or(0.0)
        });
        crate::transcript::save_meta(&new, &mut meta, t0)?;

        // `session.info`: `src.get("title") or "Untitled"`, where `info()`'s title already fell back to the
        // person's first words (`session.info`). Without that fallback an unnamed session forks as "Untitled (branch)"
        // where Python names it "<first line> (branch)". A body `info()` refused outright gets no transcript fallback
        // either, because upstream's `info()` returns before that line.
        let body_is_object = read_value(&paths::session_json(src))
            .map(|value| value.is_object())
            .unwrap_or(false);
        let source_title = if !source.meta.title.is_empty() {
            source.meta.title.clone()
        } else if body_is_object {
            first_user_text(src)
        } else {
            String::new()
        };
        let title = if source_title.is_empty() {
            "Untitled".to_string()
        } else {
            source_title
        };
        // A branch of a branch keeps a single marker (`session.fork`).
        let title = if title.ends_with("(branch)") {
            title
        } else {
            format!("{title} (branch)")
        };
        set_title(&new, &title)?;
        Ok(())
    })();
    if let Err(error) = filled {
        let _ = fs::remove_dir_all(&new);
        return Err(error);
    }
    load(&new)
}

/// `shutil.copytree` for the two small trees a fork carries (no symlinks in either).
fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = fs::symlink_metadata(entry.path())?.file_type();
        if kind.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing to copy symlink {}", entry.path().display()),
            ));
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------------------------------------------------------
// Writing back the title and the preview

/// Name a session; unknown keys already in the file are kept. Upstream reads the object, sets `title` and rewrites
/// it with `_atomic_write_json` (`session._atomic_write_json`), so the bytes are `indent=1, ensure_ascii=False` and an
/// interrupted write leaves the old name in place.
pub fn set_title(dir: &Path, title: &str) -> io::Result<()> {
    update_body(dir, "title", title)
}

/// Mark the session as named by hand, so an automatic title never replaces it (`.state/title.user`). A name the
/// old build wrote automatically carries no mark, which is how the next naming pass tells a stale auto-title to
/// replace.
pub fn mark_user_title(dir: &Path) -> io::Result<()> {
    let state = dir.join(".state");
    fs::create_dir_all(&state)?;
    fs::write(state.join("title.user"), b"")
}

/// Whether the session was named by hand (see [`mark_user_title`]).
pub fn user_named(dir: &Path) -> bool {
    dir.join(".state").join("title.user").is_file()
}

/// Mark the title as this build's automatic one (`.state/title.auto`), so reopening the session does not name it
/// again.
pub fn mark_auto_title(dir: &Path) -> io::Result<()> {
    let state = dir.join(".state");
    fs::create_dir_all(&state)?;
    fs::write(state.join("title.auto"), b"")
}

/// Whether the automatic naming call already named this session (see [`mark_auto_title`]).
pub fn auto_named(dir: &Path) -> bool {
    dir.join(".state").join("title.auto").is_file()
}

/// Store the first line of the first message, so later lists need no transcript. `preview` is this port's field (see
/// the module docs); it is written through the same atomic writer as the title.
pub fn set_preview(dir: &Path, preview: &str) -> io::Result<()> {
    update_body(dir, "preview", preview)
}

/// Read-modify-write `session.json` under a short-lived per-session lock. The turn holds `.state/session.lock` for
/// its whole length (and another process runs the turn), so mutating the metadata file under that lock made
/// `/rename` freeze for the turn (F23) and was skipped by pin/archive (C14). The custom carrier has its own
/// LockKind::Custom slot, so it may be taken after any of the named locks without bending the global order.
pub fn update_info<F: FnOnce(&mut serde_json::Map<String, Value>)>(dir: &Path, change: F) -> io::Result<()> {
    let path = paths::session_json(dir);
    let lock_path = dir.join(".state").join("session.json.lock");
    let _guard = crate::lock::acquire_ordered(
        crate::lock::LockKind::Custom("session.json.lock"),
        &lock_path,
        crate::lock::DEFAULT_TIMEOUTS,
    )?;
    let text = fs::read_to_string(&path)?;
    let mut body = serde_json::from_str::<Value>(&text)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {err}", path.display())))?;
    let map = body.as_object_mut().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a JSON object", path.display()),
        )
    })?;
    change(map);
    atomic_write_json(&path, &body)
}

fn update_body(dir: &Path, key: &str, value: &str) -> io::Result<()> {
    update_info(dir, |map| {
        map.insert(key.to_string(), Value::String(value.to_string()));
    })
}

/// `clip_title(line, limit=80)`: a first line too long to be a title, ended at a word with an ellipsis
/// (`session.clip_title`). Lengths are code points, not bytes — `"中"` is one character.
pub fn clip_title(line: &str) -> String {
    clip_title_with_limit(line, 80)
}

pub fn clip_title_with_limit(line: &str, limit: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= limit {
        return line.to_string();
    }
    let half = limit / 2;
    let mut cut: Vec<char> = chars[..limit.saturating_sub(1).min(chars.len())].to_vec();
    if let Some(space) = cut.iter().rposition(|c| *c == ' ') {
        if space > half {
            cut.truncate(space);
        }
    }
    let mut out: String = cut.into_iter().collect();
    let trimmed = out.trim_end_matches([' ', ',', ';', ':', '-']).to_string();
    out = trimmed;
    out.push('…');
    out
}

/// `_transcript_items` (`session._transcript_items`): `transcript.json`, whether wrapped in `{"items": [...]}` or edited as
/// a bare list, with every non-object element dropped.
///
/// A missing, unreadable or malformed file is "no transcript", never an error: Python catches
/// `(FileNotFoundError, ValueError, OSError)`. `serde_json` also rejects the `NaN`/`Infinity` Python's `json.loads`
/// accepts, which makes such a file "malformed" here — the same one-line transcript that produced it would be
/// unreadable to every other consumer of the file.
pub fn transcript_items(dir: &Path) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(paths::transcript_json(dir)) else {
        return Vec::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    // `items = data.get("items") if isinstance(data, dict) else data`
    let items = match &data {
        Value::Object(map) => map.get("items"),
        other => Some(other),
    };
    items
        .and_then(Value::as_array)
        .map(|items| items.iter().filter(|item| item.is_object()).cloned().collect())
        .unwrap_or_default()
}

/// `first_user_text` (`session.first_user_text`): the person's first words, without the context block that precedes them.
///
/// Python's `str.strip`/`str.splitlines` know more whitespace and line breaks than Rust's `trim`/`lines` (`\v`, `\f`,
/// `\x1c`-`\x1f`, `\x85`, `\u2028`, `\u2029`), so the first line is cut where Python cuts it. The first line keeps
/// trailing spaces: Python strips the whole tail, not each line.
pub fn first_user_text(dir: &Path) -> String {
    for item in transcript_items(dir) {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        // `content = it.get("content") or []`: Chat Completions keeps a message without images as a bare string,
        // the other APIs as a list of parts. Missing, `null` or any other type is no text.
        let text = match item.get("content") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>(),
            _ => String::new(),
        };
        let tail = text.rsplit("</context>").next().unwrap_or_default();
        let tail = py_strip(tail);
        if tail.is_empty() {
            return String::new();
        }
        return clip_title(py_first_line(tail));
    }
    String::new()
}

/// `str.isspace()` in the places Rust's `char::is_whitespace` differs: Python also counts the C0 separators.
fn is_py_space(ch: char) -> bool {
    ch.is_whitespace() || ('\x1c'..='\x1f').contains(&ch)
}

/// `str.strip()`: both ends, in Python's whitespace set.
fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// `str.splitlines()[0]`: Python breaks on `\v`, `\f`, `\x1c`-`\x1e`, `\x85`, `\u2028` and `\u2029` too, not just
/// on `\n`/`\r\n` as `str::lines` does.
fn py_first_line(text: &str) -> &str {
    match text.char_indices().find(|(_, ch)| py_is_line_break(*ch)) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

fn py_is_line_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// The first line of the person's first message, without the context block that precedes it — the value `info()`
/// falls back to when `session.json` has no title (`session.info`).
///
/// This is the *write* path: the runtime calls it once, when the first message is sent, and stores the result with
/// [`set_preview`]. [`list`] never calls it. Kept under the old name for the callers that already use it as their
/// title fallback (`sessions list`, the web history, `fork`); it is now the same function as [`first_user_text`],
/// which accepts the wrapped and the bare-list transcript alike.
pub fn transcript_preview(dir: &Path) -> String {
    first_user_text(dir)
}

// ----------------------------------------------------------------------------------------------------------------------
// Path spelling: `str(Path(x))`

/// `str(Path(x))`: separators normalised, duplicate and trailing separators dropped, **case kept**.
///
/// Python's `Path` does exactly this much (`PureWindowsPath('C:/Foo//Bar/')` is `'C:\\Foo\\Bar'`) and no more: case
/// is part of the string, so `C:\Foo` and `C:\foo` are different sessions upstream, and comparisons here keep that.
#[cfg(windows)]
pub fn normalize_cwd(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    // A UNC path keeps its leading double backslash (`\\\\server\\share`), unlike repeated separators inside the
    // path (F29). A share root keeps its trailing backslash like a drive root.
    let unc = raw.starts_with("\\\\") && !raw.starts_with("\\\\?\\");
    let body = if unc { &raw[2..] } else { raw.as_str() };
    let mut out = String::with_capacity(raw.len());
    if unc {
        out.push('\\');
        out.push('\\');
    }
    let mut previous_was_separator = unc;
    for ch in body.chars() {
        if ch == '\\' {
            if previous_was_separator {
                continue;
            }
            previous_was_separator = true;
        } else {
            previous_was_separator = false;
        }
        out.push(ch);
    }
    if out.len() > 3 && out.ends_with('\\') {
        let share_root = unc && {
            let parts: Vec<&str> = out.split('\\').filter(|part| !part.is_empty()).collect();
            parts.len() == 2
        };
        if !share_root {
            out.pop();
        }
    }
    out
}

/// `str(Path(x))` on Unix: duplicate and trailing `/` dropped, case kept.
#[cfg(not(windows))]
pub fn normalize_cwd(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len());
    let mut previous_was_separator = false;
    for ch in raw.chars() {
        if ch == '/' {
            if previous_was_separator {
                continue;
            }
            previous_was_separator = true;
        } else {
            previous_was_separator = false;
        }
        out.push(ch);
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

// ----------------------------------------------------------------------------------------------------------------------
// Trash

/// Move a session to `trash/` under Freehand's home (`session.trash`). Nothing is deleted.
///
/// The lock is the upstream one: `.state/` is made first, `session.lock` is opened (created when no turn has ever
/// run in the session) and held *until the folder has moved*, so a turn starting meanwhile is refused instead of
/// writing into a folder that is being taken away. The old code only probed `busy()` and then moved, which a turn
/// starting in that window could win.
///
/// Windows note: `MoveFileEx` refuses to rename a directory that contains *any* open handle, even one opened with
/// `FILE_SHARE_DELETE`, so the held lock file cannot simply stay in place. The file is renamed out of the tree while
/// it is held (renaming a file is allowed), the tree is moved, and the file is renamed back into the moved folder —
/// the session is locked for the whole move and the trashed copy still holds `session.lock`, as upstream leaves it.
pub fn trash(session: &Path) -> io::Result<PathBuf> {
    trash_under(&paths::home(), session)
}

/// How a held-lock trash refusal is spelled (`session.trash`), verbatim.
fn session_busy() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "the model is working in that session in another Freehand; stop it there first",
    )
}

pub fn trash_under(home: &Path, session: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(paths::state_dir(session))?;
    // The carrier is `.state/session.lock`: kind `LockKind::Session`, order 0 (the outermost slot — no other lock is
    // held here). The probe is deliberately the non-blocking one: upstream refuses to trash a session a turn is
    // running in (`session.trash`) instead of waiting for that turn to end, so `acquire_ordered` — which blocks
    // up to a deadline — must not replace it. `try_acquire_ordered` keeps the same no-wait semantics while putting
    // the `Session` kind on the core debug order stack.
    let guard = match crate::lock::try_acquire_ordered(crate::lock::LockKind::Session, &paths::session_lock(session)) {
        Ok(guard) => guard,
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Err(session_busy()),
        Err(err) => return Err(err),
    };
    let name = dir_name(session);
    let mut target = paths::trash_entry_under(home, &name);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if target.exists() {
        // `f"{d.name}-{int(time.time())}"` — seconds, and no retry on a second collision (`session._move_to_trash`).
        target = target.with_file_name(format!("{}-{}", name, epoch_seconds()));
    }
    // `session._move_to_trash`: the timestamp is written *before* the session becomes visible to gc.
    touch(&paths::trashed_at(session))?;
    move_while_locked(home, session, &target, &guard)?;
    drop(guard);
    Ok(target)
}

/// `Path.touch()`: make an empty file when it is missing, refresh the mtime when it exists, never truncate.
fn touch(path: &Path) -> io::Result<()> {
    let file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    // Python's `touch(exist_ok=True)` updates the time first and only then opens the file; the visible result is the
    // same: content untouched, mtime now.
    let _ = file.set_modified(SystemTime::now());
    Ok(())
}

/// [`move_path`] with the session lock held.
#[cfg(not(windows))]
fn move_while_locked(_home: &Path, session: &Path, target: &Path, _guard: &crate::lock::LockGuard) -> io::Result<()> {
    // On Unix an open file does not stop its directory from being renamed, so the lock stays where upstream put it.
    move_path(session, target)
}

/// [`move_path`] with the session lock held, on Windows, where an open file *does* stop its directory from moving.
#[cfg(windows)]
fn move_while_locked(home: &Path, session: &Path, target: &Path, guard: &crate::lock::LockGuard) -> io::Result<()> {
    let parked = home.join(format!(".trash-park-{}.{}.lock", std::process::id(), random_suffix()));
    fs::rename(guard.path(), &parked)?;
    match move_path(session, target) {
        Ok(()) => {
            // Put the lock file back where the runtime and `gc` expect it inside a session folder. If the second
            // rename failed the session has still moved, so the move result is what is returned; the parked carrier
            // is then removed rather than left in the home directory.
            if fs::rename(&parked, paths::session_lock(target)).is_err() {
                let _ = fs::remove_file(&parked);
            }
            Ok(())
        }
        Err(err) => {
            // Restore the file the guard holds before reporting the refusal.
            let _ = fs::rename(&parked, guard.path());
            Err(err)
        }
    }
}

fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_secs())
        .unwrap_or(0)
}

/// `shutil.move`: rename, and on a cross-device error copy the tree and remove the source.
fn move_path(source: &Path, target: &Path) -> io::Result<()> {
    match fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(err) if cross_device(&err) => {
            copy_tree(source, target)?;
            fs::remove_dir_all(source)
        }
        Err(err) => Err(err),
    }
}

fn cross_device(err: &io::Error) -> bool {
    // EXDEV on Unix; ERROR_NOT_SAME_DEVICE (17) on Windows.
    matches!(err.raw_os_error(), Some(18) | Some(17))
}

fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    let file_type = fs::symlink_metadata(source)?.file_type();
    if file_type.is_dir() {
        fs::create_dir_all(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else if file_type.is_symlink() {
        // Copying the link itself is `shutil.move`'s behaviour (`copytree(symlinks=True)`).
        #[cfg(unix)]
        {
            let link = fs::read_link(source)?;
            std::os::unix::fs::symlink(link, target)
        }
        #[cfg(not(unix))]
        {
            fs::copy(source, target).map(|_| ())
        }
    } else {
        fs::copy(source, target).map(|_| ())
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// gc

/// What [`gc`] removed (or would remove), in the wording `freehand gc` prints (`cli.cmd_gc.remove`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    pub freed: u64,
    pub actions: Vec<String>,
    pub dry_run: bool,
}

impl GcReport {
    /// The two closing lines the command prints, or the "nothing to clean" one.
    pub fn summary(&self, days: f64) -> String {
        if self.actions.is_empty() {
            // `f"{args.days:g}"` in Python; Rust's `Display` for `f64` spells 30.0 as `30` and 0.5 as `0.5`.
            return format!("Nothing to clean (threshold: {days} days).");
        }
        format!(
            "{}\n{} {}.",
            self.actions.join("\n"),
            if self.dry_run { "Would free" } else { "Freed" },
            fmt_bytes(self.freed)
        )
    }
}

/// Reclaim disk space under `$FREEHAND_HOME` (`cli.cmd_mcp`): old trash, orphaned traces, old tool outputs,
/// snapshot repositories whose workdir is gone, rotated `web.log.*`.
///
/// The `git gc --auto` that upstream runs on live snapshot repositories is a snapshot-layer action and is not done
/// here; the pruning of dead ones is, because it is the same "workdir no longer exists" test.
pub fn gc(days: f64, dry_run: bool) -> io::Result<GcReport> {
    gc_under(&paths::home(), days, dry_run)
}

pub fn gc_under(home: &Path, days: f64, dry_run: bool) -> io::Result<GcReport> {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs_f64(days.max(0.0) * 86_400.0))
        .unwrap_or(UNIX_EPOCH);
    let mut report = GcReport {
        dry_run,
        ..GcReport::default()
    };

    // 1. Trash entries older than --days (`cli.cmd_doctor`). The retention clock is `.trashed-at`, not the
    // folder's mtime: a session trashed today may have been written to months ago. Older trash was written without
    // the stamp, so the entry's own mtime is the fallback. Entries that stay keep their session id known, because a
    // session can be moved back out of the trash and its trace belongs with it.
    let mut trashed_ids: Vec<String> = Vec::new();
    for entry in sorted_entries(&paths::trash_dir_under(home), false)? {
        let Some(trashed_at) = trash_entry_mtime(&entry) else {
            continue;
        };
        let name = file_name(&entry);
        if trashed_at < cutoff {
            remove(&entry, &format!("trash/{name}"), dry_run, &mut report)?;
        } else {
            // A name clash in the trash adds "-<unix time>" to the session's name (`session.trash`).
            if let Some((head, tail)) = name.rsplit_once('-') {
                if !head.is_empty() && tail.len() == 10 && tail.bytes().all(|byte| byte.is_ascii_digit()) {
                    trashed_ids.push(head.to_string());
                }
            }
            trashed_ids.push(name);
        }
    }

    // 2. Orphaned traces (the session is gone).
    let sessions = paths::sessions_dir_under(home);
    let mut known: Vec<String> = sorted_entries(&sessions, true)?
        .iter()
        .map(|entry| file_name(entry))
        .collect();
    known.extend(trashed_ids);
    for entry in sorted_entries(&paths::trace_dir_under(home), true)? {
        let name = file_name(&entry);
        if !known.contains(&name) {
            remove(&entry, &format!("trace/{name} (orphaned)"), dry_run, &mut report)?;
        }
    }

    // 3. Large tool outputs in sessions older than --days.
    for entry in sorted_entries(&sessions, true)? {
        let outputs = paths::outputs_dir(&entry);
        if !outputs.is_dir() {
            continue;
        }
        let meta = paths::meta_json(&entry);
        let stamp = if meta.exists() { &meta } else { &entry };
        if modified_before(stamp, cutoff) && dir_has_entries(&outputs) {
            remove(
                &outputs,
                &format!("sessions/{}/log/outputs", file_name(&entry)),
                dry_run,
                &mut report,
            )?;
        }
    }

    // 4. Snapshot repositories whose workdir is gone (`cli.cmd_gc`). An unmounted drive looks exactly like a
    // deleted project, so the repository has to be old as well before it is removed; only then is the "missing
    // workdir" label honest.
    for repo in sorted_entries(&paths::snapshots_dir_under(home), true)? {
        let workdir_file = repo.join("workdir");
        if !workdir_file.is_file() {
            continue;
        }
        let target = fs::read(&workdir_file)
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
            .unwrap_or_default();
        // `Path("")` is `.` in Python, which exists: an empty workdir file never reads as a missing folder.
        let missing = !target.is_empty() && !Path::new(&target).exists();
        if missing && modified_before(&repo, cutoff) {
            remove(
                &repo,
                &format!("snapshots/{} (missing workdir)", file_name(&repo)),
                dry_run,
                &mut report,
            )?;
        }
    }

    // 5. Rotated web.log.*.
    if let Ok(entries) = fs::read_dir(home) {
        let mut rotated: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().starts_with("web.log."))
                    .unwrap_or(false)
            })
            .collect();
        rotated.sort();
        for path in rotated {
            let name = file_name(&path);
            remove(&path, &name, dry_run, &mut report)?;
        }
    }

    Ok(report)
}

fn sorted_entries(dir: &Path, dirs_only: bool) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        if dirs_only && !fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false) {
            continue;
        }
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// The retention clock of a trash entry: `.trashed-at`'s mtime, or the entry's own when that is missing
/// (`cli.cmd_doctor`, where a non-directory entry raises `NotADirectoryError` and takes the same fallback).
fn trash_entry_mtime(entry: &Path) -> Option<SystemTime> {
    let is_dir = fs::metadata(entry).map(|meta| meta.is_dir()).unwrap_or(false);
    if is_dir {
        if let Ok(stamped) = fs::metadata(paths::trashed_at(entry)).and_then(|meta| meta.modified()) {
            return Some(stamped);
        }
    }
    fs::metadata(entry).and_then(|meta| meta.modified()).ok()
}

fn modified_before(path: &Path, cutoff: SystemTime) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map(|modified| modified < cutoff)
        .unwrap_or(false)
}

fn remove(path: &Path, label: &str, dry_run: bool, report: &mut GcReport) -> io::Result<()> {
    let size = dir_bytes(path);
    report.freed += size;
    report.actions.push(format!(
        "  {} {label} ({})",
        if dry_run { "would remove" } else { "removed" },
        fmt_bytes(size)
    ));
    if dry_run {
        return Ok(());
    }
    let file_type = fs::symlink_metadata(path)?.file_type();
    if file_type.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn dir_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        total += dir_bytes(&entry.path());
    }
    total
}

fn fmt_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if value < 1024.0 || unit == "GB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{bytes} B")
}

#[cfg(test)]
mod tests;
