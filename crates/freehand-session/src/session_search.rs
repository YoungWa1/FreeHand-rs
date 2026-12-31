//! `session_search.py` (0.2.1): a disposable, local projection of journal messages for the web and desktop search
//! boxes.
//!
//! The SQLite file is `<home>/search.sqlite3`; it is rebuilt from the journals when deleted or corrupt, and a
//! read-only home falls back to an in-memory database so conversations stay searchable. The schema and the
//! incremental `journals.stamp` contract ([`crate::stamp::FileStamp`]) are shared with the Python runtime.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value;

use crate::paths;
use crate::py::truthy;
use crate::stamp::{file_stamp, FileStamp};

/// The default number of sessions a search returns (`server.SEARCH_LIMIT` / `lookup(limit=40)`).
pub const DEFAULT_LIMIT: usize = 40;
/// `export.OLD_TEXT_CUT`: before 0.1 the journal kept this many characters of a reply.
const OLD_TEXT_CUT: usize = 4000;

/// What `workspace.search` calls a snapshot: the sessions searched and the excerpt per matching session id.
pub type Snapshot = (Vec<Value>, HashMap<String, String>);

struct Inner {
    lock: Mutex<()>,
    summaries: Box<dyn Fn() -> Vec<Value> + Send + Sync>,
    path: PathBuf,
    home: PathBuf,
}

/// `session_search.Index`: one per server, serialising refreshes so all windows share the same SQLite build.
#[derive(Clone)]
pub struct Index {
    inner: Arc<Inner>,
}

impl Index {
    /// [`with_path`](Self::with_path) at `$FREEHAND_HOME/search.sqlite3`.
    pub fn new<F>(summaries: F) -> Self
    where
        F: Fn() -> Vec<Value> + Send + Sync + 'static,
    {
        let home = paths::home();
        Self::with_path(summaries, home.join("search.sqlite3"))
    }

    /// An index whose database lives at *path*; the sessions root is `path.parent()/sessions` unless a summary
    /// carries its own `path`.
    pub fn with_path<F>(summaries: F, path: PathBuf) -> Self
    where
        F: Fn() -> Vec<Value> + Send + Sync + 'static,
    {
        let home = path.parent().map(Path::to_path_buf).unwrap_or_else(paths::home);
        Index {
            inner: Arc::new(Inner {
                lock: Mutex::new(()),
                summaries: Box::new(summaries),
                path,
                home,
            }),
        }
    }

    /// The database file this index maintains.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// `Index.lookup(needle, limit=40, cancelled=…)`.
    pub fn lookup(&self, needle: &str, limit: usize) -> Snapshot {
        self.lookup_cancelled(needle, limit, &|| false)
    }

    /// [`lookup`](Self::lookup) with the default limit of [`DEFAULT_LIMIT`].
    pub fn lookup_default(&self, needle: &str) -> Snapshot {
        self.lookup(needle, DEFAULT_LIMIT)
    }

    /// [`lookup`](Self::lookup) with a cancellation probe checked before the refresh starts.
    pub fn lookup_cancelled(&self, needle: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> Snapshot {
        let _guard = self.inner.lock.lock().unwrap_or_else(|error| error.into_inner());
        if cancelled() {
            return (Vec::new(), HashMap::new());
        }
        let found: Vec<Value> = (self.inner.summaries)()
            .into_iter()
            .filter(|session| session.get("cwd").is_some_and(truthy))
            .collect();
        // The index stores lowercase text; the public lookup accepts any case (F91).
        let needle = needle.to_lowercase();
        let lines = match self.query_file(&found, &needle, limit) {
            Ok(lines) => lines,
            Err(error) => {
                if is_corrupt(&error) {
                    let _ = fs::remove_file(&self.inner.path);
                    if let Ok(lines) = self.query_file(&found, &needle, limit) {
                        return (found, lines);
                    }
                }
                // A read-only home or unavailable cache must not make conversations unsearchable.
                self.query_memory(&found, &needle, limit).unwrap_or_default()
            }
        };
        (found, lines)
    }

    /// `Index.warm`: index in the background when the sessions folder exists.
    pub fn warm(&self) {
        if !paths::sessions_dir_under(&self.inner.home).is_dir() {
            return;
        }
        let index = self.clone();
        let _ = std::thread::Builder::new()
            .name("freehand-search".to_string())
            .spawn(move || {
                let _ = index.lookup("", DEFAULT_LIMIT);
            });
    }

    fn session_dir(&self, session: &Value) -> Option<PathBuf> {
        if let Some(path) = session
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
        {
            return Some(PathBuf::from(path));
        }
        let id = session.get("id").and_then(Value::as_str)?;
        Some(paths::sessions_dir_under(&self.inner.home).join(id))
    }

    fn query_file(&self, found: &[Value], needle: &str, limit: usize) -> Result<HashMap<String, String>, QueryError> {
        let mut db = Connection::open(&self.inner.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.inner.path, fs::Permissions::from_mode(0o600))?;
        }
        self.query_connection(&mut db, found, needle, limit)
    }

    fn query_memory(&self, found: &[Value], needle: &str, limit: usize) -> Result<HashMap<String, String>, QueryError> {
        let mut db = Connection::open_in_memory()?;
        self.query_connection(&mut db, found, needle, limit)
    }

    fn query_connection(
        &self,
        db: &mut Connection,
        found: &[Value],
        needle: &str,
        limit: usize,
    ) -> Result<HashMap<String, String>, QueryError> {
        // Python's `sqlite3.connect` defaults to a 5-second busy timeout; without it a second Hub refreshing the
        // same file fails `BEGIN IMMEDIATE` with SQLITE_BUSY and silently falls back to the in-memory database.
        db.busy_timeout(std::time::Duration::from_millis(5000))?;
        db.execute_batch("PRAGMA secure_delete=ON")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.refresh(&tx, found)?;
        tx.commit()?;
        if needle.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(self.lines(db, found, needle, limit)?)
    }

    fn refresh(&self, tx: &Transaction<'_>, found: &[Value]) -> Result<(), QueryError> {
        tx.execute(
            "CREATE TABLE IF NOT EXISTS journals (sid TEXT PRIMARY KEY, stamp TEXT)",
            [],
        )?;
        tx.execute(
            "CREATE TABLE IF NOT EXISTS messages (sid TEXT, body TEXT, folded BLOB)",
            [],
        )?;
        tx.execute("CREATE INDEX IF NOT EXISTS by_session ON messages(sid)", [])?;
        let mut known: HashMap<String, Option<String>> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT sid, stamp FROM journals")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            for row in rows {
                let (sid, stamp) = row?;
                known.insert(sid, stamp);
            }
        }
        for session in found {
            let Some(sid) = session.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(dir) = self.session_dir(session) else {
                continue;
            };
            let journal = paths::journal_jsonl(&dir);
            let Some(stamp) = file_stamp(&journal) else {
                continue;
            };
            let encoded = stamp.to_json().to_string();
            let old = known.get(sid).cloned().flatten();
            if old.as_deref() == Some(encoded.as_str()) {
                known.remove(sid);
                continue;
            }
            let mut offset = 0u64;
            if let Some(old) = old.as_deref() {
                if let Some((inode, size)) = FileStamp::inode_and_size(old) {
                    if inode == stamp.ino && size < stamp.size {
                        offset = size;
                    }
                }
            }
            let Ok((messages, used_offset, complete)) = read_messages(&dir, offset, stamp.size) else {
                continue;
            };
            known.remove(sid);
            if used_offset == 0 {
                tx.execute("DELETE FROM messages WHERE sid=?", params![sid])?;
            }
            {
                let mut insert = tx.prepare("INSERT INTO messages VALUES (?, ?, ?)")?;
                for text in &messages {
                    let folded = text.to_lowercase().into_bytes();
                    insert.execute(params![sid, text, folded])?;
                }
            }
            let stored: Option<&str> = if complete { Some(encoded.as_str()) } else { None };
            tx.execute("INSERT OR REPLACE INTO journals VALUES (?, ?)", params![sid, stored])?;
        }
        for sid in known.keys() {
            tx.execute("DELETE FROM messages WHERE sid=?", params![sid])?;
            tx.execute("DELETE FROM journals WHERE sid=?", params![sid])?;
        }
        Ok(())
    }

    fn lines(
        &self,
        db: &Connection,
        found: &[Value],
        needle: &str,
        limit: usize,
    ) -> Result<HashMap<String, String>, rusqlite::Error> {
        let mut matches = HashMap::new();
        let mut stmt =
            db.prepare_cached("SELECT body FROM messages WHERE sid=? AND instr(folded, ?) ORDER BY rowid LIMIT 1")?;
        let encoded = needle.as_bytes();
        // The UI needs the entire match in the preview to highlight it (0.2.2).
        let width = 80.max(needle.chars().count());
        for session in found {
            let Some(sid) = session.get("id").and_then(Value::as_str) else {
                continue;
            };
            let body: Option<String> = stmt.query_row(params![sid, encoded], |row| row.get(0)).optional()?;
            if let Some(body) = body {
                for line in py_splitlines(&body) {
                    let line = py_strip(&line);
                    let lower = line.to_lowercase();
                    if let Some(at) = char_find(&lower, needle) {
                        let chars: Vec<char> = line.chars().collect();
                        let start = at.saturating_sub(40).min(chars.len());
                        let end = (at + width).min(chars.len());
                        let mut excerpt = String::new();
                        if at > 40 {
                            excerpt.push('…');
                        }
                        excerpt.extend(chars[start..end].iter());
                        matches.insert(sid.to_string(), excerpt);
                        break;
                    }
                }
            }
            if matches.len() >= limit {
                break;
            }
        }
        Ok(matches)
    }
}

enum QueryError {
    Sqlite(rusqlite::Error),
    Io,
}

impl From<rusqlite::Error> for QueryError {
    fn from(error: rusqlite::Error) -> Self {
        QueryError::Sqlite(error)
    }
}

impl From<io::Error> for QueryError {
    fn from(_: io::Error) -> Self {
        QueryError::Io
    }
}

fn is_corrupt(error: &QueryError) -> bool {
    let QueryError::Sqlite(error) = error else {
        return false;
    };
    if let rusqlite::Error::SqliteFailure(failure, _) = error {
        if matches!(failure.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) {
            return true;
        }
    }
    let text = error.to_string();
    text.contains("file is not a database") || text.contains("database disk image is malformed")
}

// ----------------------------------------------------------------------------------------------------------------------
// Journal reading and the message projection

/// `session_search._messages`: texts of user/assistant timeline entries from *offset* to *size*.
///
/// Journal writes append, even a rewind. Never continue from a boundary a writer may still be finishing, so a line
/// without its newline leaves the session's stamp unset and the next refresh replays it whole.
fn read_messages(dir: &Path, offset: u64, size: u64) -> io::Result<(Vec<String>, u64, bool)> {
    let mut stream = File::open(paths::journal_jsonl(dir))?;
    stream.seek(SeekFrom::Start(offset))?;
    let mut reader = std::io::BufReader::new(stream);
    let mut remaining = size.saturating_sub(offset);
    let mut pending: Vec<u8> = Vec::new();
    let mut events: Vec<Value> = Vec::new();
    let mut complete = true;
    loop {
        let line: Option<(Vec<u8>, bool)> = if let Some(at) = pending.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = pending.drain(..=at).collect();
            line.shrink_to_fit();
            Some((line, true))
        } else if remaining == 0 {
            if pending.is_empty() {
                None
            } else {
                Some((std::mem::take(&mut pending), false))
            }
        } else {
            let want = remaining.min(8192) as usize;
            let mut buf = vec![0u8; want];
            let read = reader.read(&mut buf)?;
            if read == 0 {
                return Err(io::Error::other("Journal changed during search"));
            }
            remaining -= read as u64;
            pending.extend_from_slice(&buf[..read]);
            continue;
        };
        let Some((raw, ended_with_newline)) = line else {
            break;
        };
        complete = ended_with_newline;
        if let Some(kind) = journal_kind(&raw) {
            if !matches!(kind.as_slice(), b"user" | b"assistant" | b"rewind") {
                continue;
            }
        }
        let Ok(Value::Object(event)) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let Some(kind) = event.get("kind").and_then(Value::as_str) else {
            continue;
        };
        if !matches!(kind, "user" | "assistant" | "rewind") {
            continue;
        }
        if offset != 0 && kind == "rewind" {
            // This may retract earlier turns. Replay this journal alone, using the normal rewind boundaries.
            return read_messages(dir, 0, size);
        }
        events.push(Value::Object(event));
    }
    let texts = timeline_texts(dir, &events);
    Ok((texts, offset, complete))
}

/// The stored messages: `[e["text"] for e in export.timeline(d, events) if e["kind"] in ("user", "assistant")]`.
fn timeline_texts(dir: &Path, events: &[Value]) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    let mut known: Option<HashMap<String, String>> = None;
    for event in events {
        match event.get("kind").and_then(Value::as_str).unwrap_or_default() {
            "rewind" => {
                let users = int_like(event.get("users")).max(0) as usize;
                if users < starts.len() {
                    entries.truncate(starts[users]);
                    starts.truncate(users);
                }
            }
            "user" => {
                let text = match event.get("text") {
                    None => String::new(),
                    Some(value) => crate::py::py_str(value),
                };
                if event.get("context_only").is_some_and(truthy) {
                    continue;
                }
                let queued = event.get("queued").is_some_and(truthy);
                entries.push(user_text(&text));
                if !queued {
                    starts.push(entries.len() - 1);
                }
            }
            "assistant" => {
                let text = match event.get("text") {
                    None => String::new(),
                    Some(value) => crate::py::py_str(value),
                };
                let mut whole = text.clone();
                if text.chars().count() == OLD_TEXT_CUT {
                    if known.is_none() {
                        known = Some(known_calls(dir));
                    }
                    if let Some(found) = known.as_ref().and_then(|table| table.get(&format!("text:{text}"))) {
                        whole = found.clone();
                    }
                }
                entries.push(whole);
            }
            _ => {}
        }
    }
    entries
}

/// `export.user_text`: without the `<context>` block Freehand put before the first message.
fn user_text(text: &str) -> String {
    let text = if text.starts_with("<context>") {
        match text.split_once("</context>") {
            Some((_, rest)) => rest,
            None => "",
        }
    } else {
        text
    };
    py_strip(text).to_string()
}

/// `export._known_calls`: replies still in `transcript.json`, keyed by the 4000-character journal cut.
fn known_calls(dir: &Path) -> HashMap<String, String> {
    let Ok(text) = freehand_core::fsutil::read_text(paths::transcript_json(dir)) else {
        return HashMap::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return HashMap::new();
    };
    let items = match &data {
        Value::Object(map) => map.get("items").and_then(Value::as_array),
        Value::Array(items) => Some(items),
        _ => None,
    };
    let mut out = HashMap::new();
    for item in items.into_iter().flatten() {
        let Some(item) = item.as_object() else {
            continue;
        };
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(content) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        let mut reply = String::new();
        for part in content {
            let Some(part) = part.as_object() else {
                continue;
            };
            if let Some(value) = part.get("text").filter(|value| truthy(value)) {
                reply.push_str(&crate::py::py_str(value));
            }
        }
        if reply.chars().count() > OLD_TEXT_CUT {
            let cut: String = reply.chars().take(OLD_TEXT_CUT).collect();
            out.insert(format!("text:{cut}"), reply);
        }
    }
    out
}

fn int_like(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float.trunc() as i64))
            .unwrap_or(0),
        Some(Value::Bool(flag)) => {
            if *flag {
                1
            } else {
                0
            }
        }
        Some(Value::String(text)) => text.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

/// `export.journal_kind`: the kind when the record starts with the documented prefix, without decoding the line.
fn journal_kind(raw: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0usize;
    skip_space_fn(raw, &mut at);
    if !take_lit(raw, &mut at, b"{") {
        return None;
    }
    let body = at;
    // `_KIND_JOURNAL`: `"ts": <scalar>, ["turn": <scalar>,] "kind": "<kind>"`.
    if let Some(kind) = journal_kind_with_ts(raw, body) {
        return Some(kind);
    }
    // `_KIND_FIRST`: `"kind": "<kind>"`.
    let mut at = body;
    skip_space_fn(raw, &mut at);
    if !take_lit(raw, &mut at, b"\"kind\"") {
        return None;
    }
    kind_value(raw, &mut at)
}

fn journal_kind_with_ts(raw: &[u8], start: usize) -> Option<Vec<u8>> {
    let mut at = start;
    skip_space_fn(raw, &mut at);
    if !take_lit(raw, &mut at, b"\"ts\"") {
        return None;
    }
    skip_space_fn(raw, &mut at);
    if !take_lit(raw, &mut at, b":") {
        return None;
    }
    skip_space_fn(raw, &mut at);
    take_scalar(raw, &mut at)?;
    skip_space_fn(raw, &mut at);
    if !take_lit(raw, &mut at, b",") {
        return None;
    }
    skip_space_fn(raw, &mut at);
    let mut at = if take_lit(raw, &mut at, b"\"turn\"") {
        skip_space_fn(raw, &mut at);
        if !take_lit(raw, &mut at, b":") {
            return None;
        }
        skip_space_fn(raw, &mut at);
        take_scalar(raw, &mut at)?;
        skip_space_fn(raw, &mut at);
        if !take_lit(raw, &mut at, b",") {
            return None;
        }
        at
    } else {
        at
    };
    skip_space_fn(raw, &mut at);
    if !take_lit(raw, &mut at, b"\"kind\"") {
        return None;
    }
    kind_value(raw, &mut at)
}

fn take_scalar(raw: &[u8], at: &mut usize) -> Option<()> {
    let start = *at;
    while *at < raw.len() && !matches!(raw[*at], b',' | b'}') && !raw[*at].is_ascii_whitespace() {
        *at += 1;
    }
    (*at > start).then_some(())
}

fn skip_space_fn(raw: &[u8], at: &mut usize) {
    while *at < raw.len() && matches!(raw[*at], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        *at += 1;
    }
}

fn take_lit(raw: &[u8], at: &mut usize, literal: &[u8]) -> bool {
    if raw.get(*at..).is_some_and(|rest| rest.starts_with(literal)) {
        *at += literal.len();
        true
    } else {
        false
    }
}

fn kind_value(raw: &[u8], at: &mut usize) -> Option<Vec<u8>> {
    skip_space_fn(raw, at);
    if !take_lit(raw, at, b":") {
        return None;
    }
    skip_space_fn(raw, at);
    if !take_lit(raw, at, b"\"") {
        return None;
    }
    let start = *at;
    while *at < raw.len() && raw[*at] != b'"' && raw[*at] != b'\\' {
        *at += 1;
    }
    if *at < raw.len() && raw[*at] == b'"' {
        Some(raw[start..*at].to_vec())
    } else {
        None
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// Python string helpers (splitlines / strip / find)

fn is_py_space(ch: char) -> bool {
    ch.is_whitespace() || ('\x1c'..='\x1f').contains(&ch)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

fn is_py_line_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn py_splitlines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            lines.push(std::mem::take(&mut current));
        } else if is_py_line_break(ch) {
            lines.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn char_find(haystack: &str, needle: &str) -> Option<usize> {
    let hay: Vec<char> = haystack.chars().collect();
    let find: Vec<char> = needle.chars().collect();
    if find.is_empty() {
        return Some(0);
    }
    if find.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - find.len()).find(|&start| hay[start..start + find.len()] == find[..])
}
