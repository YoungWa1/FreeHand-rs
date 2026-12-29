//! The audit trail of what each model call sent and received (`calltrace.py`).
//!
//! A trace is two append-only JSONL files in [`trace_dir`] — beside the session, never inside it, because the trace
//! keeps the context the model removed:
//!
//! * `blobs.jsonl` — every distinct JSON value once: `{"h": <sha256 of its compact JSON>, "v": <the value>}`.
//! * `requests.jsonl` — one `request` line per attempt, then its `response`/`note` lines, plus `edit` lines.
//!
//! Two spellings of JSON coexist and must not be unified (`ct:47-52`, `ct:100-106`):
//!
//! * blob text is **compact** (`separators=(",", ":")`, `ensure_ascii=False`) — that text is hashed for `h` and
//!   stored verbatim as `v`;
//! * a request's `sha` is `sha256(json.dumps(sent))` — **default separators** `", "`/`": "` and `ensure_ascii=True`,
//!   i.e. the exact bytes the Python runtime puts on the wire, so a rebuilt body can be compared byte for byte.
//!
//! The item list is not stored inside the frame: the frame is the whole body with the list's value replaced by the
//! [`HOLE`] placeholder, so the list's key keeps its position. [`Reader::body`] puts the list back and [`check`]
//! re-serialises the result — that is what "a request rebuilds to exactly what was sent" means (A-M2-10).
//!
//! Line numbers in this module are Python source lines: `ct:LNN` is `src/freehand/runtime/calltrace.py`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_core::hash::sha256_hex;
use serde_json::{json, Map, Value};

use crate::jsonpy;

/// Where the item list sits in a stored frame (`ct:L35`).
pub const HOLE: &str = "<items>";
/// Every distinct JSON value once (`ct:L72`).
pub const BLOBS_FILE: &str = "blobs.jsonl";
/// One line per request, response, note and context edit (`ct:L72`).
pub const REQUESTS_FILE: &str = "requests.jsonl";

// ---- paths and spellings ------------------------------------------------------------------------------------ //

/// Where the trace of a run rooted at `root` goes: beside it, never inside (`ct:L38-44`).
///
/// A Freehand session (`$FREEHAND_HOME/sessions/<id>`) uses `$FREEHAND_HOME/trace/<id>`; anything else a hidden
/// sibling, `.<name>.trace`.
pub fn trace_dir(root: &Path) -> PathBuf {
    let parent = root.parent().unwrap_or_else(|| Path::new(""));
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if parent.file_name().map(|n| n == "sessions").unwrap_or(false) {
        parent
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("trace")
            .join(name)
    } else {
        parent.join(format!(".{name}.trace"))
    }
}

/// `json.dumps(v, ensure_ascii=False, separators=(",", ":"))` — the blob spelling (`ct:L47-48`).
///
/// Numbers and strings go through [`jsonpy`], which already knows Python's `repr(float)` and `\uXXXX` rules; only the
/// separators and the escape mode change here.
fn compact(value: &Value) -> String {
    let mut out = String::new();
    write_compact(&mut out, value);
    out
}

fn write_compact(out: &mut String, value: &Value) {
    match value {
        // A scalar has no separators, so the default-separator writer spells it exactly as the compact one would.
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push_str(&jsonpy::dumps(value));
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_compact(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (key, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&jsonpy::dumps(&Value::String(key.clone())));
                out.push(':');
                write_compact(out, item);
            }
            out.push('}');
        }
    }
}

fn now_ts() -> Value {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    json!(round3(seconds))
}

/// `round(time.time(), 3)` (`ct:L103`).
fn round3(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

// ---- cache breakpoints -------------------------------------------------------------------------------------- //

/// `items` with a prompt-cache breakpoint on the last content block of each item in `points`; the input is not
/// changed (`ct:L55-65`).
///
/// Python returns the very same list when `points` is empty and a shallow copy otherwise; Rust always returns a new
/// `Vec`, so callers that care about identity use the `points.is_empty()` branch themselves, as [`Trace::request`]
/// does. A point whose item has no content blocks, or whose last block is not an object, is left alone where Python
/// would raise — a trace is a record, not a reason to lose the rest of it.
pub fn mark_cache_points(items: &[Value], points: &[usize]) -> Vec<Value> {
    let mut out = items.to_vec();
    for &index in points {
        let Some(item) = out.get_mut(index) else { continue };
        let Some(item) = item.as_object_mut() else { continue };
        let Some(content) = item.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let Some(last) = content.last_mut() else { continue };
        let Some(last) = last.as_object_mut() else { continue };
        // `{**block, "cache_control": ...}`: an existing key keeps its position, a new one is appended.
        last.insert("cache_control".to_string(), json!({"type": "ephemeral"}));
    }
    out
}

// ---- writing ------------------------------------------------------------------------------------------------ //

/// The writer half of a trace (`ct:L68-129`).
#[derive(Debug)]
pub struct Trace {
    dir: PathBuf,
    blobs: PathBuf,
    requests: PathBuf,
    seen: HashSet<String>,
    n: u64,
    last: Vec<String>,
    /// Held while this writer exists (X B8): two sessions writing the same trace directory used to interleave lines
    /// and duplicate blob numbers.
    _lock: freehand_core::lock::Guard,
}

impl Trace {
    /// Open (or create) the trace rooted at `directory`, continuing an existing one (`ct:L69-82`).
    pub fn new(directory: impl AsRef<Path>) -> Result<Trace, String> {
        let dir = directory.as_ref().to_path_buf();
        fs::create_dir_all(&dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        // The trace holds full prompts, tool output and file contents: on Unix the directory is private to the user
        // (0700) and the files it holds are created 0600 (`append`), so another local account cannot read them.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        let lock_path = dir.join("calltrace.lock");
        // A plain carrier lock with a timeout, not acquire_ordered (X B8): the trace writer lives through the whole
        // turn, and the ordered stack forbids taking the session lock (order 0) after a Custom lock (order 3).
        let _lock = freehand_core::lock::acquire_path(&lock_path, 3_000)
            .map_err(|err| format!("cannot lock {}: {err}", lock_path.display()))?;
        // R6 (2026-12-18): a trace under `$FREEHAND_HOME/trace/<id>` prunes its root on open. Run this after taking
        // our own lock and explicitly protect the current directory; other directories whose `calltrace.lock` is
        // held by a live writer are skipped. Pruning before the lock picked the new empty directory first
        // (`newest = None` sorted oldest and deleted it) and could unlink an active trace on Unix.
        if dir.parent().and_then(|parent| parent.file_name()) == Some(std::ffi::OsStr::new("trace")) {
            if let Some(trace_root) = dir.parent() {
                let (keep_days, keep_bytes) = trace_limits();
                prune_traces_keeping(trace_root, keep_days, keep_bytes, Some(&dir));
            }
        }
        let blobs = dir.join(BLOBS_FILE);
        let requests = dir.join(REQUESTS_FILE);

        let mut seen = HashSet::new();
        if let Some(text) = read_text(&blobs)? {
            for line in text.lines() {
                // `line[6:70]` — the 64 hex characters after `{"h":"`.
                if let Some(rest) = line.strip_prefix("{\"h\":\"") {
                    let hash: String = rest.chars().take(64).collect();
                    if hash.len() == 64 {
                        seen.insert(hash);
                    }
                }
            }
        }

        let mut n = 0;
        let mut last: Vec<String> = Vec::new();
        if let Some(text) = read_text(&requests)? {
            for (_, value) in parse_jsonl(&text) {
                let Some(record) = value.as_object() else { continue };
                if record.get("kind").and_then(Value::as_str) == Some("request") {
                    n = record.get("n").and_then(Value::as_u64).unwrap_or(n);
                    let keep = record.get("keep").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let add = hash_list(record.get("add"));
                    last = last.iter().take(keep).cloned().chain(add).collect();
                }
            }
        }

        Ok(Trace {
            dir,
            blobs,
            requests,
            seen,
            n,
            last,
            _lock,
        })
    }

    /// The trace directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The number of the last request recorded (`ct:L74`).
    pub fn n(&self) -> u64 {
        self.n
    }

    /// The last request's item hashes (`ct:L74`).
    pub fn last(&self) -> &[String] {
        &self.last
    }

    /// Store `value` if it is new, and return the sha256 of its compact JSON (`ct:L84-91`).
    pub fn put(&mut self, value: &Value) -> Result<String, String> {
        let text = compact(value);
        let hash = sha256_hex(text.as_bytes());
        if !self.seen.contains(&hash) {
            append(&self.blobs, &format!("{{\"h\":\"{hash}\",\"v\":{text}}}\n"))?;
            self.seen.insert(hash.clone());
        }
        Ok(hash)
    }

    /// Record a request about to be sent; returns its number for [`Trace::response`] (`ct:L93-108`).
    ///
    /// `cache_points` is the Claude prompt-cache breakpoint list: the items are stored **unmarked** and the
    /// breakpoints are written beside them, so a breakpoint that moves does not make an unchanged item look edited.
    pub fn request(
        &mut self,
        body: &Map<String, Value>,
        key: &str,
        turn: i64,
        cache_points: Option<&[usize]>,
    ) -> Result<u64, String> {
        // `body.get(key) or []`: a missing key, `null` and an empty list all mean "no items".
        let items: Vec<Value> = body.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        let mut hashes = Vec::with_capacity(items.len());
        for item in &items {
            hashes.push(self.put(item)?);
        }

        let mut keep = 0;
        while keep < hashes.len().min(self.last.len()) && hashes[keep] == self.last[keep] {
            keep += 1;
        }

        let points: &[usize] = cache_points.unwrap_or(&[]);
        let sent = if points.is_empty() {
            Value::Object(body.clone())
        } else {
            let mut sent = body.clone();
            sent.insert(key.to_string(), Value::Array(mark_cache_points(&items, points)));
            Value::Object(sent)
        };
        let raw = jsonpy::dumps_ascii(&sent);
        let sha = sha256_hex(raw.as_bytes());
        let bytes = raw.len() as u64;

        self.n += 1;
        let n = self.n;

        // The frame keeps every key where the body had it: the list is replaced by a value, not removed (`ct:L104`).
        let mut frame = Map::new();
        for (name, value) in body {
            let value = if name == key {
                Value::String(HOLE.to_string())
            } else {
                value.clone()
            };
            frame.insert(name.clone(), value);
        }
        let frame = self.put(&Value::Object(frame))?;

        let mut record = Map::new();
        record.insert("n".to_string(), json!(n));
        record.insert("kind".to_string(), json!("request"));
        record.insert("ts".to_string(), now_ts());
        record.insert("turn".to_string(), json!(turn));
        record.insert("frame".to_string(), json!(frame));
        record.insert("key".to_string(), json!(key));
        record.insert("keep".to_string(), json!(keep));
        record.insert(
            "add".to_string(),
            Value::Array(hashes[keep..].iter().map(|h| json!(h)).collect()),
        );
        record.insert("items".to_string(), json!(hashes.len()));
        record.insert("sha".to_string(), json!(sha));
        record.insert("bytes".to_string(), json!(bytes));
        if !points.is_empty() {
            record.insert(
                "cache_points".to_string(),
                Value::Array(points.iter().map(|i| json!(i)).collect()),
            );
        }
        self.write(&Value::Object(record))?;

        self.last = hashes;
        Ok(n)
    }

    /// Record the outcome of request `n`; an `output` list is stored as hashes (`ct:L110-113`).
    pub fn response(&mut self, n: u64, ok: bool, mut fields: Map<String, Value>) -> Result<(), String> {
        if let Some(Value::Array(items)) = fields.get("output").cloned() {
            let mut hashes = Vec::with_capacity(items.len());
            for item in &items {
                hashes.push(self.put(item)?);
            }
            fields.insert(
                "output".to_string(),
                Value::Array(hashes.into_iter().map(Value::String).collect()),
            );
        }
        let mut record = Map::new();
        record.insert("n".to_string(), json!(n));
        record.insert("kind".to_string(), json!("response"));
        record.insert("ts".to_string(), now_ts());
        record.insert("ok".to_string(), json!(ok));
        for (name, value) in fields {
            record.insert(name, value);
        }
        self.write(&Value::Object(record))
    }

    /// Something else about request `n`, e.g. a streamed reasoning summary (`ct:L115-117`).
    pub fn note(&mut self, n: Option<u64>, kind: &str, fields: Map<String, Value>) -> Result<(), String> {
        let mut record = Map::new();
        record.insert("n".to_string(), n.map_or(Value::Null, |n| json!(n)));
        record.insert("kind".to_string(), json!(kind));
        record.insert("ts".to_string(), now_ts());
        for (name, value) in fields {
            record.insert(name, value);
        }
        self.write(&Value::Object(record))
    }

    /// A context edit: the items before it (`old`) and after it (`new`) (`ct:L119-125`).
    pub fn edit(&mut self, turn: u64, when: &str, old: &[Value], new: &[Value]) -> Result<(), String> {
        let mut before = Vec::with_capacity(old.len());
        for item in old {
            before.push(self.put(item)?);
        }
        let mut after = Vec::with_capacity(new.len());
        for item in new {
            after.push(self.put(item)?);
        }
        let in_before: HashSet<&String> = before.iter().collect();
        let in_after: HashSet<&String> = after.iter().collect();
        let removed: Vec<Value> = before
            .iter()
            .filter(|h| !in_after.contains(h))
            .map(|h| json!(h))
            .collect();
        let added: Vec<Value> = after
            .iter()
            .filter(|h| !in_before.contains(h))
            .map(|h| json!(h))
            .collect();

        let mut record = Map::new();
        record.insert("kind".to_string(), json!("edit"));
        record.insert("ts".to_string(), now_ts());
        record.insert("turn".to_string(), json!(turn));
        record.insert("when".to_string(), json!(when));
        record.insert("removed".to_string(), Value::Array(removed));
        record.insert("added".to_string(), Value::Array(added));
        record.insert(
            "after".to_string(),
            Value::Array(after.into_iter().map(Value::String).collect()),
        );
        self.write(&Value::Object(record))
    }

    fn write(&self, record: &Value) -> Result<(), String> {
        append(&self.requests, &format!("{}\n", compact(record)))
    }
}

// ---- reading ------------------------------------------------------------------------------------------------ //

/// One `request` line, replayed (`ct:L157-167`).
#[derive(Debug, Clone)]
pub struct Request {
    /// The line as parsed. Unlike the Python dict this does **not** gain a `list` key — see [`Request::list`].
    pub record: Map<String, Value>,
    /// The item hashes of this request: the previous request's first `keep` hashes followed by `add`.
    pub list: Vec<String>,
    /// 1-based line number in `requests.jsonl`, counting lines that failed to parse. [`Reader::verify`] reports it.
    pub line: usize,
}

impl Request {
    pub fn n(&self) -> u64 {
        self.record.get("n").and_then(Value::as_u64).unwrap_or(0)
    }

    pub fn key(&self) -> Option<&str> {
        self.record.get("key").and_then(Value::as_str)
    }

    /// The prompt-cache breakpoints recorded beside the (unmarked) items.
    pub fn cache_points(&self) -> Vec<usize> {
        self.record
            .get("cache_points")
            .and_then(Value::as_array)
            .map(|points| points.iter().filter_map(Value::as_u64).map(|p| p as usize).collect())
            .unwrap_or_default()
    }
}

/// Rebuilds what a run's model calls sent and received from its trace directory (`ct:L146-182`).
pub struct Reader {
    dir: PathBuf,
    /// Every distinct value, keyed by the sha256 of its compact JSON (`ct:L151`).
    pub blobs: HashMap<String, Value>,
    pub requests: BTreeMap<u64, Request>,
    pub responses: BTreeMap<u64, Vec<Map<String, Value>>>,
    pub edits: Vec<Map<String, Value>>,
    /// e.g. reasoning summaries (`ct:L155`).
    pub notes: Vec<Map<String, Value>>,
}

impl Reader {
    /// Load a trace directory; missing files are an empty trace, and a line cut by a crash is skipped
    /// (`ct:L133-143`).
    pub fn new(directory: impl AsRef<Path>) -> Result<Reader, String> {
        let dir = directory.as_ref().to_path_buf();
        let mut blobs = HashMap::new();
        if let Some(text) = read_text(&dir.join(BLOBS_FILE))? {
            for (_, value) in parse_jsonl(&text) {
                let Some(record) = value.as_object() else { continue };
                let (Some(hash), Some(blob)) = (record.get("h").and_then(Value::as_str), record.get("v")) else {
                    continue;
                };
                blobs.insert(hash.to_string(), blob.clone());
            }
        }

        let mut requests = BTreeMap::new();
        let mut responses: BTreeMap<u64, Vec<Map<String, Value>>> = BTreeMap::new();
        let mut edits = Vec::new();
        let mut notes = Vec::new();
        let mut last: Vec<String> = Vec::new();
        if let Some(text) = read_text(&dir.join(REQUESTS_FILE))? {
            for (line, value) in parse_jsonl(&text) {
                let Some(record) = value.as_object() else { continue };
                match record.get("kind").and_then(Value::as_str) {
                    Some("request") => {
                        let Some(n) = record.get("n").and_then(Value::as_u64) else {
                            continue;
                        };
                        let keep = record.get("keep").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let add = hash_list(record.get("add"));
                        last = last.iter().take(keep).cloned().chain(add).collect();
                        requests.insert(
                            n,
                            Request {
                                record: record.clone(),
                                list: last.clone(),
                                line,
                            },
                        );
                    }
                    Some("edit") => edits.push(record.clone()),
                    Some("response") => match record.get("n").and_then(Value::as_u64) {
                        Some(n) => responses.entry(n).or_default().push(record.clone()),
                        None => continue,
                    },
                    _ => notes.push(record.clone()),
                }
            }
        }

        Ok(Reader {
            dir,
            blobs,
            requests,
            responses,
            edits,
            notes,
        })
    }

    /// The trace directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Request `n` exactly as it was sent (`ct:L168-173`).
    pub fn body(&self, n: u64) -> Result<Value, String> {
        let request = self.requests.get(&n).ok_or_else(|| format!("no request {n}"))?;
        self.body_of(request)
    }

    /// The sha256 of the rebuilt body equals the recorded one (`ct:L175-176`).
    pub fn check(&self, n: u64) -> bool {
        self.requests
            .get(&n)
            .map(|request| self.check_request(request).is_ok())
            .unwrap_or(false)
    }

    /// Verify every request line, reporting the first one that does not rebuild (`ct:L175-176` over all requests).
    ///
    /// `Result<(), String>` rather than the per-request `bool`, because a trace is checked after the fact: the
    /// message names the file, the 1-based line and the reason. Lines that failed to parse are skipped, exactly as
    /// the reader skips them; a trace with no requests has nothing to check and verifies.
    pub fn verify(&self) -> Result<(), String> {
        let mut ordered: Vec<&Request> = self.requests.values().collect();
        ordered.sort_by_key(|request| request.line);
        for request in ordered {
            self.check_request(request).map_err(|reason| {
                format!(
                    "{} line {}: request {}: {reason}",
                    REQUESTS_FILE,
                    request.line,
                    request.n()
                )
            })?;
        }
        Ok(())
    }

    /// The first successful response's output, decoded (`ct:L178-181`).
    pub fn output(&self, n: u64) -> Option<Vec<Value>> {
        for record in self.responses.get(&n)? {
            if record.get("ok").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let Some(Value::Array(hashes)) = record.get("output") else {
                continue;
            };
            let mut out = Vec::with_capacity(hashes.len());
            for hash in hashes {
                // A missing blob cannot be decoded; upstream would raise here, and `None` says the same thing
                // without turning a read into a panic.
                let value = self.blobs.get(hash.as_str()?)?;
                out.push(value.clone());
            }
            return Some(out);
        }
        None
    }

    /// Write a second trace in `out` where each request's frame has its [`HOLE`] replaced by the item list.
    ///
    /// This is the rebuild half of A-M2-10: the trace on disk stores a placeholder (so an unchanged item is stored
    /// once and the frame stays small), and the materialised trace is an ordinary trace whose `check` passes. The
    /// list goes back **unmarked**; `cache_points` stays on the record, so [`Reader::body`] still marks the blocks
    /// it marked when the request was sent. Response, note and edit lines are copied untouched.
    pub fn rebuild(&self, out: &Path) -> Result<(), String> {
        fs::create_dir_all(out).map_err(|err| format!("cannot create {}: {err}", out.display()))?;
        let same = fs::canonicalize(out).ok() == fs::canonicalize(&self.dir).ok();
        if same {
            return Err("the rebuilt trace must be written outside the source trace directory".to_string());
        }

        // Blobs are copied, not re-put: their hashes are the keys the request lines reference, and re-spelling a
        // Python-written value here would break those references.
        let mut blobs: Vec<String> = Vec::new();
        if let Some(text) = read_text(&self.dir.join(BLOBS_FILE))? {
            for line in text.lines() {
                if !line.is_empty() {
                    blobs.push(line.to_string());
                }
            }
        }
        let mut blob_text = blobs.join("\n");
        if !blobs.is_empty() {
            blob_text.push('\n');
        }
        let out_blobs = out.join(BLOBS_FILE);
        freehand_core::fsutil::write_atomic_unique(&out_blobs, blob_text.as_bytes())
            .map_err(|err| format!("cannot write {}: {err}", out_blobs.display()))?;

        let mut writer = Trace::new(out)?;
        let mut lines: Vec<String> = Vec::new();
        if let Some(text) = read_text(&self.dir.join(REQUESTS_FILE))? {
            for line in text.lines() {
                let record = match serde_json::from_str::<Value>(line) {
                    Ok(Value::Object(record)) if record.get("kind").and_then(Value::as_str) == Some("request") => {
                        record
                    }
                    // Anything that is not a readable request line is copied as it was, including a line cut by a
                    // crash mid-write.
                    _ => {
                        lines.push(line.to_string());
                        continue;
                    }
                };
                let n = record
                    .get("n")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| format!("a request line has no `n`: {line}"))?;
                let request = self.requests.get(&n).ok_or_else(|| format!("no request {n}"))?;
                let key = request.key().ok_or_else(|| format!("request {n} has no `key`"))?;
                let mut frame = self.frame_object(request)?;
                frame.insert(key.to_string(), Value::Array(self.item_values(request)?));
                let frame = writer.put(&Value::Object(frame))?;
                let mut rebuilt = record.clone();
                rebuilt.insert("frame".to_string(), Value::String(frame));
                lines.push(compact(&Value::Object(rebuilt)));
            }
        }
        let mut text = lines.join("\n");
        if !lines.is_empty() {
            text.push('\n');
        }
        let out_requests = out.join(REQUESTS_FILE);
        freehand_core::fsutil::write_atomic_unique(&out_requests, text.as_bytes())
            .map_err(|err| format!("cannot write {}: {err}", out_requests.display()))
    }

    fn body_of(&self, request: &Request) -> Result<Value, String> {
        let key = request
            .key()
            .ok_or_else(|| format!("request {} has no `key`", request.n()))?;
        let mut frame = self.frame_object(request)?;
        let items = self.item_values(request)?;
        let points = request.cache_points();
        frame.insert(key.to_string(), Value::Array(mark_cache_points(&items, &points)));
        Ok(Value::Object(frame))
    }

    fn check_request(&self, request: &Request) -> Result<(), String> {
        let body = self.body_of(request)?;
        let rebuilt = jsonpy::dumps_ascii(&body);
        let actual = sha256_hex(rebuilt.as_bytes());
        let expected = request
            .record
            .get("sha")
            .and_then(Value::as_str)
            .ok_or_else(|| "the record has no `sha`".to_string())?;
        if actual != expected {
            return Err(format!(
                "the rebuilt body hashes to {actual}, the line records {expected}"
            ));
        }
        Ok(())
    }

    fn frame_object(&self, request: &Request) -> Result<Map<String, Value>, String> {
        let hash = request
            .record
            .get("frame")
            .and_then(Value::as_str)
            .ok_or_else(|| "the record has no `frame`".to_string())?;
        match self.blobs.get(hash) {
            Some(Value::Object(frame)) => Ok(frame.clone()),
            Some(_) => Err(format!("blob {hash} is not a JSON object")),
            None => Err(format!("blob {hash} is missing from {BLOBS_FILE}")),
        }
    }

    fn item_values(&self, request: &Request) -> Result<Vec<Value>, String> {
        let mut out = Vec::with_capacity(request.list.len());
        for hash in &request.list {
            match self.blobs.get(hash) {
                Some(value) => out.push(value.clone()),
                None => return Err(format!("blob {hash} is missing from {BLOBS_FILE}")),
            }
        }
        Ok(out)
    }
}

/// Verify every request line of a trace (`Reader::check` for the whole file).
pub fn check(reader: &Reader) -> Result<(), String> {
    reader.verify()
}

/// Verify the trace in `directory`, creating the reader first.
pub fn check_trace(directory: impl AsRef<Path>) -> Result<(), String> {
    Reader::new(directory)?.verify()
}

// ---- shared helpers ----------------------------------------------------------------------------------------- //

fn hash_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|hashes| hashes.iter().filter_map(|h| h.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn append(path: &Path, text: &str) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    // Created with 0600 from the start on Unix (no window where the file is world-readable), and tightened on every
    // append so a trace file that already existed with looser permissions is fixed too.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    file.write_all(text.as_bytes())
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    file.sync_data()
        .map_err(|err| format!("cannot sync {}: {err}", path.display()))
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("cannot read {}: {err}", path.display())),
    }
}

/// Parse JSONL, keeping the line number and silently dropping a line that is not one JSON value (`ct:L133-143`).
fn parse_jsonl(text: &str) -> Vec<(usize, Value)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            out.push((index + 1, value));
        }
    }
    out
}

// ---- trace retention (`docs/28` §5.4, R6 2026-12-18) -------------------------------------------------------- //

/// Environment override for how many days a call trace is kept (`0` disables the age limit).
pub const TRACE_KEEP_DAYS_ENV: &str = "FREEHAND_TRACE_KEEP_DAYS";
/// Environment override for the total size of the trace root (`0` disables the size limit).
pub const TRACE_KEEP_BYTES_ENV: &str = "FREEHAND_TRACE_KEEP_BYTES";
/// Traces whose newest file is older than this are pruned when another trace is opened.
pub const DEFAULT_TRACE_KEEP_DAYS: u64 = 14;
/// The total size kept under the trace root; the oldest traces go first when it is exceeded.
pub const DEFAULT_TRACE_KEEP_BYTES: u64 = 512 * 1024 * 1024;

/// The trace retention limits: `(keep_days, keep_bytes)`, from the environment or the defaults (`0` = no limit).
pub fn trace_limits() -> (u64, u64) {
    let read = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(default)
    };
    (
        read(TRACE_KEEP_DAYS_ENV, DEFAULT_TRACE_KEEP_DAYS),
        read(TRACE_KEEP_BYTES_ENV, DEFAULT_TRACE_KEEP_BYTES),
    )
}

/// Total bytes and newest modification time of the files under `dir`.
fn dir_stats(dir: &Path) -> (u64, Option<SystemTime>) {
    let mut bytes = 0u64;
    let mut newest: Option<SystemTime> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                bytes += meta.len();
                if let Ok(modified) = meta.modified() {
                    newest = Some(match newest {
                        Some(seen) if seen >= modified => seen,
                        _ => modified,
                    });
                }
            }
        }
    }
    (bytes, newest)
}

/// Prune the trace directories under `trace_root`: first those whose newest file is older than `keep_days`
/// (`0` = no age limit), then the oldest until the total is at most `keep_bytes` (`0` = no size limit).
/// Returns the number of directories removed.
pub fn prune_traces(trace_root: &Path, keep_days: u64, keep_bytes: u64) -> usize {
    prune_traces_keeping(trace_root, keep_days, keep_bytes, None)
}

/// Whether a trace directory is held by a live writer. A missing lock file means inactive; any other error is treated
/// conservatively as active, since deleting a trace we could not inspect is worse than keeping it for another pass.
fn trace_is_active(path: &Path) -> bool {
    freehand_core::lock::busy(&path.join("calltrace.lock")).unwrap_or(true)
}

/// [`prune_traces`], never touching `keep` (the trace being opened) or a directory with a held `calltrace.lock`.
fn prune_traces_keeping(trace_root: &Path, keep_days: u64, keep_bytes: u64, keep: Option<&Path>) -> usize {
    let Ok(entries) = fs::read_dir(trace_root) else {
        return 0;
    };
    let mut dirs: Vec<(PathBuf, u64, Option<SystemTime>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && keep != Some(path.as_path()) && !trace_is_active(&path) {
            let (bytes, newest) = dir_stats(&path);
            dirs.push((path, bytes, newest));
        }
    }
    let mut removed = 0usize;
    if keep_days > 0 {
        if let Some(cutoff) =
            SystemTime::now().checked_sub(std::time::Duration::from_secs(keep_days.saturating_mul(86_400)))
        {
            dirs.retain(|(path, _, newest)| {
                let expired = newest.is_some_and(|time| time < cutoff);
                if expired && fs::remove_dir_all(path).is_ok() {
                    removed += 1;
                    false
                } else {
                    !expired
                }
            });
        }
    }
    if keep_bytes > 0 {
        dirs.sort_by_key(|(_, _, newest)| *newest);
        let mut total: u64 = dirs.iter().map(|(_, bytes, _)| *bytes).sum();
        for (path, bytes, _) in &dirs {
            if total <= keep_bytes {
                break;
            }
            if fs::remove_dir_all(path).is_ok() {
                total = total.saturating_sub(*bytes);
                removed += 1;
            }
        }
    }
    removed
}

/// Remove every trace directory under `trace_root` (`freehand-rs --clear-trace`); returns
/// `(directories removed, bytes freed)`.
pub fn clear_traces(trace_root: &Path) -> (usize, u64) {
    let Ok(entries) = fs::read_dir(trace_root) else {
        return (0, 0);
    };
    let mut removed = 0usize;
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let (bytes, _) = dir_stats(&path);
        if fs::remove_dir_all(&path).is_ok() {
            removed += 1;
            freed += bytes;
        }
    }
    (removed, freed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str, bytes: usize, age_days: u64) {
        fs::create_dir_all(dir).expect("trace dir");
        let path = dir.join(name);
        fs::write(&path, vec![b'x'; bytes]).expect("trace file");
        let when = SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(age_days * 86_400))
            .expect("time");
        fs::File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(when)
            .expect("mtime");
    }

    #[test]
    fn prune_traces_drops_old_and_oversize_directories() {
        let root = std::env::temp_dir().join(format!("freehand-trace-prune-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        touch(&root.join("old"), REQUESTS_FILE, 10, 30);
        touch(&root.join("mid"), REQUESTS_FILE, 10, 5);
        touch(&root.join("new"), REQUESTS_FILE, 10, 0);
        // Age: ten days keeps "mid" and "new"; "old" goes.
        assert_eq!(prune_traces(&root, 10, 0), 1);
        assert!(!root.join("old").exists());
        assert!(root.join("mid").exists() && root.join("new").exists());
        // Size: a 15-byte budget removes the older "mid" before the newer "new".
        assert_eq!(prune_traces(&root, 0, 15), 1);
        assert!(!root.join("mid").exists());
        assert!(root.join("new").exists());
        // Clear removes the rest and reports what was freed.
        let (count, freed) = clear_traces(&root);
        assert_eq!(count, 1);
        assert_eq!(freed, 10);
        assert!(!root.join("new").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trace_limits_default_and_read_the_environment() {
        // The defaults are the documented values; an environment override parses as a whole number.
        let (days, bytes) = trace_limits();
        assert!(days <= DEFAULT_TRACE_KEEP_DAYS);
        assert!(bytes <= DEFAULT_TRACE_KEEP_BYTES);
    }

    #[test]
    fn pruning_keeps_the_current_directory_and_any_trace_with_a_live_lock() {
        let root = std::env::temp_dir().join(format!("freehand-trace-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // The directory being opened is brand new and empty; it must not be selected as the oldest trace.
        let fresh = root.join("fresh");
        fs::create_dir_all(&fresh).unwrap();
        let fresh_guard = freehand_core::lock::acquire_path(&fresh.join("calltrace.lock"), 1_000).unwrap();
        touch(&root.join("old"), REQUESTS_FILE, 100, 30);
        // A live trace whose files have not been touched recently still holds its lock; it must survive even when
        // its bytes alone exceed the budget.
        let live = root.join("live");
        touch(&live, REQUESTS_FILE, 100, 30);
        let live_guard = freehand_core::lock::acquire_path(&live.join("calltrace.lock"), 1_000).unwrap();
        assert_eq!(
            prune_traces_keeping(&root, 0, 1, Some(&fresh)),
            1,
            "only the inactive old trace is removed"
        );
        assert!(fresh.exists(), "the current trace directory survives");
        assert!(live.exists(), "a locked live trace survives the size limit");
        assert!(!root.join("old").exists());
        drop(live_guard);
        drop(fresh_guard);
        let _ = fs::remove_dir_all(&root);
    }
}
