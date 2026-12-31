//! Transcript persistence: the five primitives of `docs/06-impl-agentloop.md` §2.1.
//!
//! These are not "save and load" helpers. Each one exists because a specific ordering in the Python runtime is
//! observable — a stale `transcript_sha` makes the next turn believe the file was edited, a `save_meta` before
//! `save_transcript` persists the previous turn's hash, and so on. The sequencing lives in the caller; this module
//! must not reorder anything on its own.
//!
//! The module lives in `freehand-session` rather than in `freehand-agent` because these are *session state*: listing
//! or forking a session (`store.rs`) writes `transcript.json`/`meta.json` without ever starting a turn, and the old
//! location made every such caller link the whole provider/network stack. `freehand-agent::transcript` re-exports this
//! module unchanged, so the public paths and the bytes on disk are the same as before.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_core::hash::sha256_hex;
use freehand_core::jsonpy;
use serde_json::{Map, Value};

use crate::paths;
use crate::py::truthy as py_truthy;

/// `json.dumps(data, indent=1, ensure_ascii=False) + "\n"` — the exact bytes of every session state file.
///
/// The writer itself is [`freehand_core::jsonpy::dumps_indent`] so the runtime and the session layer cannot drift;
/// this alias is the historical name the rest of the port calls it by.
pub use freehand_core::jsonpy::dumps_indent as py_dumps_indent;

// ---- write instrumentation (measurement only; changes nothing about what is written) ---------------------------------

/// Payload writes that actually reached `write_atomic` through [`write_json`] / [`write_items`], and their byte count.
///
/// `link_over` is not counted: on a filesystem with hard links it is a link plus a rename and writes no payload bytes;
/// a caller that wants the `last_good` copy included can see the copy as a separate rename, never as transcript bytes.
static WRITES: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
/// `save_transcript` calls whose bytes already matched `transcript.json` and therefore skipped the rewrite.
static SKIPPED: AtomicU64 = AtomicU64::new(0);
/// The bytes those skipped calls would have written (the `raw` payload they serialised).
static SKIPPED_BYTES: AtomicU64 = AtomicU64::new(0);

/// `(writes, bytes)` of state-file payloads written through [`write_json`] / [`write_items`] since the last reset.
///
/// The counters are process-wide, so a measurement that asserts them must live in its own test binary (nothing else
/// running in the same process writes state files).
pub fn write_stats() -> (u64, u64) {
    (WRITES.load(Ordering::Relaxed), BYTES.load(Ordering::Relaxed))
}

/// `(skipped_saves, skipped_bytes)`: [`save_transcript`] calls that skipped the rewrite because the bytes on disk were
/// already identical, and the payload size they would have written. `writes + skipped_saves` is therefore the number of
/// save operations the unconditional (upstream-style) writer would have performed, which is what "before" means in the
/// measurement test.
pub fn skipped_write_stats() -> (u64, u64) {
    (SKIPPED.load(Ordering::Relaxed), SKIPPED_BYTES.load(Ordering::Relaxed))
}

/// Zero [`write_stats`] and [`skipped_write_stats`]. Call before the measured window.
pub fn reset_write_stats() {
    WRITES.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    SKIPPED.store(0, Ordering::Relaxed);
    SKIPPED_BYTES.store(0, Ordering::Relaxed);
}

/// The one place a payload reaches the disk: after `write_atomic` succeeded, count it.
fn write_raw(path: &Path, raw: &[u8]) -> io::Result<()> {
    freehand_core::fsutil::write_atomic(path, raw)?;
    WRITES.fetch_add(1, Ordering::Relaxed);
    BYTES.fetch_add(raw.len() as u64, Ordering::Relaxed);
    Ok(())
}

/// Whether `path` already holds exactly `raw`. A length mismatch answers `false` without reading the old file; a
/// missing or unreadable file also answers `false`, so the caller takes the normal write path and its error, if any.
fn disk_matches(path: &Path, raw: &[u8]) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() == raw.len() as u64 => std::fs::read(path).map(|disk| disk == raw).unwrap_or(false),
        _ => false,
    }
}

/// The transcript and the state it implies, as the runtime holds them in memory.
#[derive(Debug, Clone, Default)]
pub struct TranscriptStore {
    pub items: Vec<Value>,
    /// SHA-256 (hex) of the exact bytes last written or last accepted from disk.
    pub transcript_sha: String,
    /// How many items were on disk at the last save; the tail after it is this turn's new items.
    pub saved_len: usize,
    /// `agent.Agent.step_len` (0.2.2): `saved_len` when the current model call began. A mid-turn edit's rejection
    /// tail starts here, not at the `saved_len` the mid-turn saves have advanced since.
    pub step_len: Option<usize>,
    pub saved_bytes: usize,
    pub edited_pending: bool,
    /// Set when `transcript.json` exists but could not be read (an I/O error other than `NotFound`).
    /// `save_transcript` refuses to write while set, so a read failure cannot become an overwrite (X A3).
    pub read_failed: Option<String>,
}

/// `py_dumps_indent({"items": items})` without cloning `items`.
///
/// The transcript is the biggest value the runtime writes (images live inline, so it is routinely several megabytes)
/// and the only reason it was ever built as a `Value` was to wrap the vector: this writes the wrapper directly.
pub fn py_dumps_items(items: &[Value]) -> String {
    let mut out = String::new();
    out.push_str("{\n ");
    out.push_str(&jsonpy::dumps(&Value::String("items".to_string())));
    out.push_str(": ");
    write_array(&mut out, items, 1);
    out.push_str("\n}\n");
    out
}

fn write_indented(out: &mut String, value: &Value, level: usize) {
    match value {
        Value::Array(items) => write_array(out, items, level),
        Value::Object(map) if !map.is_empty() => {
            out.push_str("{\n");
            for (i, (key, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                push_spaces(out, level + 1);
                // A key is spelled by the same string rule as a value, so reuse it rather than re-deriving it.
                out.push_str(&jsonpy::dumps(&Value::String(key.clone())));
                out.push_str(": ");
                write_indented(out, item, level + 1);
            }
            out.push('\n');
            push_spaces(out, level);
            out.push('}');
        }
        // Scalars and the empty containers (`{}` / `[]`), whose spelling is already exact in `jsonpy`.
        leaf => out.push_str(&jsonpy::dumps(leaf)),
    }
}

/// The array half of [`write_indented`], usable on a borrowed slice (the empty array is `[]`, as in `jsonpy`).
fn write_array(out: &mut String, items: &[Value], level: usize) {
    if items.is_empty() {
        out.push_str("[]");
        return;
    }
    out.push_str("[\n");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(",\n");
        }
        push_spaces(out, level + 1);
        write_indented(out, item, level + 1);
    }
    out.push('\n');
    push_spaces(out, level);
    out.push(']');
}

fn push_spaces(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push(' ');
    }
}

/// `path.with_suffix(path.suffix + ".tmp")` from `agent.write_json`, which is `transcript.json` -> `transcript.json.tmp`.
///
/// `with_suffix` drops the existing suffix and appends `suffix + ".tmp"`, i.e. it re-appends exactly the text it
/// removed, so the result is always the original path with `.tmp` appended — *not* `transcript.tmp` (which is what
/// Rust's `Path::with_extension("json.tmp")` would produce for `transcript.json`).
pub fn tmp_path(path: &Path) -> PathBuf {
    freehand_core::fsutil::tmp_path(path)
}

/// `write_json(path, data)`: write `tmp_path(path)`, then rename over `path`.
///
/// Returns the bytes written, because the sha and the length are computed over these bytes, not over the value.
pub fn write_json(path: &Path, data: &Value) -> io::Result<Vec<u8>> {
    let raw = py_dumps_indent(data).into_bytes();
    // `os.replace`, plus the `fsync` upstream never called: atomic *and* durable (`freehand_core::fsutil`).
    write_raw(path, &raw)?;
    Ok(raw)
}

/// [`write_json`] for the transcript's own shape (`{"items": […]}`), serialising the items where they live.
///
/// Same bytes as `write_json(path, &json!({"items": items}))`, without the deep clone of every item — the transcript
/// carries inline images, so that clone was the largest single allocation a turn made.
pub fn write_items(path: &Path, items: &[Value]) -> io::Result<Vec<u8>> {
    let raw = py_dumps_items(items).into_bytes();
    write_raw(path, &raw)?;
    Ok(raw)
}

/// Give `to` the bytes of `from` cheaply: a hard link when the filesystem has them, a byte copy otherwise.
///
/// `save_transcript` uses it for `transcript.last_good.json`. Both files are only ever replaced by `rename`, so the
/// link is not aliasing a file that later mutates in place: the next transcript write installs a new inode and the
/// last good copy keeps the bytes the API accepted. The copy stays as the fallback because FAT and some network
/// mounts refuse `hard_link`.
pub fn link_over(from: &Path, to: &Path) -> io::Result<()> {
    let tmp = tmp_path(to);
    let _ = std::fs::remove_file(&tmp);
    match std::fs::hard_link(from, &tmp) {
        Ok(()) => match std::fs::rename(&tmp, to) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                Err(error)
            }
        },
        Err(_) => copy_over(from, to),
    }
}

/// Copy `from` over `to` through `tmp_path(to)`, so a crash leaves either the old file or the new one.
///
/// `save_transcript` uses this for `transcript.last_good.json`: a plain `std::fs::copy` truncates the destination
/// first, and a process that dies between the truncation and the last byte would leave the rollback baseline
/// shorter than the transcript it is supposed to restore. The bytes are copied, not re-serialised, because a
/// rollback must read exactly what the API accepted.
pub fn copy_over(from: &Path, to: &Path) -> io::Result<()> {
    let bytes = std::fs::read(from)?;
    freehand_core::fsutil::write_atomic(to, &bytes)
}

/// `save_transcript(good)`: write, then update sha/length, then copy `last_good` when allowed.
///
/// The steps are the seven of `agent.sha`, including the one that looks wrong: `meta` is changed *before*
/// the write, so a write failure leaves the in-memory meta updated while the disk is untouched.
///
/// Two write-avoidance steps leave every observable byte and the order in which saves happen unchanged:
///
/// * **No change, no write.** The serialised bytes are compared with `transcript.json` itself (not with a cached hash:
///   the file may have been replaced by another process or by hand since the last save). Only when the file on disk
///   is byte-for-byte `raw` is the rewrite skipped; every in-memory field (`saved_bytes`, `transcript_sha`,
///   `saved_len`) and `meta["transcript_sha"]` still advance exactly as after a write, and the bytes at rest are the
///   same either way. A missing/unreadable/different file always takes the normal write path, so the skip can never
///   mask a lost or externally edited transcript.
/// * **`last_good` only when it would change.** Upstream copies `transcript.json` over `transcript.last_good.json`
///   whenever `good && !edited_pending`. The copy is skipped only if `last_good` already holds exactly `raw`; a missing
///   or stale copy (for example the compact form a rejected-edit test installs) still goes through [`link_over`], so
///   the rollback baseline is always the bytes the API accepted, never an older inode with different bytes.
pub fn save_transcript(store: &mut TranscriptStore, dir: &Path, meta: &mut Value, good: bool) -> io::Result<()> {
    if let Some(error) = &store.read_failed {
        return Err(io::Error::other(format!(
            "transcript.json could not be read earlier ({error}); refusing to overwrite it"
        )));
    }
    let meta_map = meta
        .as_object_mut()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "meta must be a JSON object"))?;

    // ① `meta["transcript_edit_pending"] = edited_pending` — before the write, deliberately (see above).
    meta_map.insert("transcript_edit_pending".to_string(), Value::Bool(store.edited_pending));

    // ② `raw = write_json(transcript.json, {"items": items})` — same bytes, without cloning the items first.
    //    The disk is read first so an unchanged transcript is not rewritten; see the two bullets above.
    let path = paths::transcript_json(dir);
    let raw = py_dumps_items(&store.items).into_bytes();
    let unchanged = disk_matches(&path, &raw);
    if unchanged {
        SKIPPED.fetch_add(1, Ordering::Relaxed);
        SKIPPED_BYTES.fetch_add(raw.len() as u64, Ordering::Relaxed);
    } else {
        write_raw(&path, &raw)?;
    }
    // ③
    store.saved_bytes = raw.len();
    // ④
    store.transcript_sha = sha256_hex(&raw);
    // ⑤ `saved_len` is updated here and nowhere else (docs §5.2).
    store.saved_len = store.items.len();
    // ⑥
    meta_map.insert(
        "transcript_sha".to_string(),
        Value::String(store.transcript_sha.clone()),
    );

    // ⑦ Only a transcript the API has accepted becomes "last good"; a crashed turn or a pending edit never does.
    //    Copied from the already-replaced file, not from `items`, so the bytes match what a rollback reads.
    if good && !store.edited_pending {
        let last_good = TranscriptStore::last_good_path(dir);
        let already_good = disk_matches(&last_good, &raw);
        if !already_good {
            link_over(&path, &last_good)?;
        }
    }
    Ok(())
}

/// `save_meta()`: `elapsed_s = round(now - t0, 1)`, then write the whole meta. Never touches the transcript.
///
/// `t0` is supplied by the caller because the runtime keeps it in `meta["t0"]` (`agent.now`); the wall clock is
/// read here. [`save_meta_at`] takes the clock too, which is what makes the rounding testable.
pub fn save_meta(dir: &Path, meta: &mut Value, t0: f64) -> io::Result<Vec<u8>> {
    save_meta_at(dir, meta, now_secs(), t0)
}

/// [`save_meta`] with the clock injected.
pub fn save_meta_at(dir: &Path, meta: &mut Value, now: f64, t0: f64) -> io::Result<Vec<u8>> {
    let elapsed = py_round_1(now - t0);
    let map = meta
        .as_object_mut()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "meta must be a JSON object"))?;
    map.insert("elapsed_s".to_string(), elapsed);
    write_json(&paths::meta_json(dir), meta)
}

/// What [`TranscriptStore::load_transcript_if_edited`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Edited {
    /// There is no `transcript.json` to compare against.
    Missing,
    /// The bytes on disk are the bytes we last wrote (or last accepted).
    Unchanged,
    /// Different and unparsable: a warning was appended and its hash adopted so the warning is not repeated.
    Unloadable { error: String },
    /// Adopted. The caller must journal/observe `transcript_edit` and re-estimate the context with these numbers
    /// (`agent.Agent.observe`); that work needs `freehand_core::tokens`, which lives outside the session layer.
    Adopted(TranscriptEdit),
}

impl Edited {
    pub fn is_adopted(&self) -> bool {
        matches!(self, Edited::Adopted(_))
    }
}

/// The numbers `save_transcript`/`load_transcript_if_edited` report to the journal and the token estimator.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptEdit {
    /// "before the call", "mid-turn", "between turns".
    pub when: String,
    /// `items[:saved_len]` before the edit — the part the edit replaced (`agent.Agent.load_transcript_if_edited`).
    pub old: Vec<Value>,
    /// The edited items read from disk, *without* this turn's tail (`agent.Agent.load_transcript_if_edited`).
    pub edited: Vec<Value>,
    pub items_before: usize,
    pub items_after: usize,
    pub tail: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
}

/// `agent.Agent._recover_turn` (0.1.6): the largest turn named by `log/outputs/t<n>_c*.txt` or a journal record
/// with an integer `turn`.
/// `agent.Agent._recover_turn` (0.1.6): the largest turn named by `log/outputs/t<n>_c*.txt` or a journal record
/// with an integer `turn`.
fn recover_turn(dir: &Path) -> i64 {
    let mut last = 0i64;
    if let Ok(entries) = std::fs::read_dir(dir.join("log").join("outputs")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(rest) = name.strip_prefix('t') else { continue };
            let Some((turn, tail)) = rest.split_once("_c") else {
                continue;
            };
            let Some(count) = tail.strip_suffix(".txt") else {
                continue;
            };
            if !turn.is_empty()
                && turn.bytes().all(|b| b.is_ascii_digit())
                && !count.is_empty()
                && count.bytes().all(|b| b.is_ascii_digit())
            {
                if let Ok(turn) = turn.parse::<i64>() {
                    last = last.max(turn);
                }
            }
        }
    }
    if let Ok(text) = freehand_core::fsutil::read_text(dir.join("log").join("journal.jsonl")) {
        for line in text.lines() {
            if let Ok(Value::Object(record)) = serde_json::from_str::<Value>(line) {
                if let Some(turn) = record.get("turn").and_then(Value::as_i64) {
                    last = last.max(turn);
                }
            }
        }
    }
    last
}

impl TranscriptStore {
    /// `load_state()`: `meta.update(disk)` (shallow), then the transcript, falling back to `last_good`.
    ///
    /// The returned meta is the merged one: this is the whole state a fresh runtime starts from.
    pub fn load(dir: &Path) -> (Self, Value) {
        let mut meta = Value::Object(Map::new());
        let store = Self::load_with_meta(dir, &mut meta);
        (store, meta)
    }

    /// [`load`](Self::load) with the caller's in-memory defaults as the merge base, like `self.meta.update(meta)`.
    ///
    /// Returns the (default) state when `meta.json` is absent or unreadable, matching `load_state()` returning
    /// `False` before it touches the transcript.
    pub fn load_with_meta(dir: &Path, meta: &mut Value) -> Self {
        let mut store = Self::default();
        // 0.1.6: a missing, unreadable or non-object meta.json is `{}`; the transcript may still exist.
        let disk = read_json(&paths::meta_json(dir)).unwrap_or(Value::Null);
        let disk_map = match disk {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        if !meta.is_object() {
            *meta = Value::Object(Map::new());
        }
        if let Some(map) = meta.as_object_mut() {
            for (key, value) in &disk_map {
                map.insert(key.clone(), value.clone());
            }
        }

        // `edited_pending = bool(meta.get("transcript_edit_pending"))`
        store.edited_pending = py_truthy(meta.get("transcript_edit_pending").unwrap_or(&Value::Null));

        // 0.1.6 `_recover_turn`: a crash can leave the conversation on disk before its counters. A missing or
        // invalid turn is recovered from output names and journal records; missing spend is not zero spend.
        let turn_ok = disk_map
            .get("turn")
            .and_then(Value::as_i64)
            .is_some_and(|turn| turn >= 0);
        if !turn_ok {
            let recovered = recover_turn(dir);
            if let Some(map) = meta.as_object_mut() {
                map.insert("turn".to_string(), Value::from(recovered));
            }
        }

        let path = paths::transcript_json(dir);
        if path.exists() {
            let read = std::fs::read(&path);
            if let Ok(mut raw) = read {
                let mut raw_sha = sha256_hex(&raw);
                let good = TranscriptStore::last_good_path(dir);
                let saved_sha = disk_map
                    .get("transcript_sha")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                // 0.2.1 (`agent.Agent.load_state`): an offline edit leaves the counters behind. Start from the
                // last accepted context so the usual between-turn edit path can validate the change and keep
                // the new user message on rejection.
                if !saved_sha.is_empty() && saved_sha != raw_sha && good.is_file() {
                    if let Ok(good_raw) = std::fs::read(&good) {
                        raw = good_raw;
                        raw_sha = sha256_hex(&raw);
                    }
                }
                match parse_transcript_items(&raw) {
                    Ok(items) => {
                        store.items = items;
                        store.transcript_sha = raw_sha;
                    }
                    Err(_) => {
                        // A broken transcript is recoverable only from `last_good`, and the hash must not claim
                        // the broken bytes are ours (`agent.Agent.load_state`).
                        if let Ok(good_raw) = std::fs::read(&good) {
                            raw = good_raw;
                        }
                        store.items = parse_transcript_items(&raw).unwrap_or_default();
                        store.transcript_sha = String::new();
                    }
                }
                store.saved_bytes = raw.len();
                store.saved_len = store.items.len();
            } else if let Err(error) = read {
                store.read_failed = Some(error.to_string());
                store.items = read_last_good_items(dir).unwrap_or_default();
                store.transcript_sha = String::new();
                store.saved_len = store.items.len();
            }
        }
        if !store.items.is_empty() && !disk_map.contains_key("cost_usd") {
            if let Some(map) = meta.as_object_mut() {
                map.insert("cost_known".to_string(), Value::Bool(false));
            }
        }
        store
    }

    /// `load_transcript_if_edited(when)`: adopt an edited `transcript.json`, keeping this turn's tail.
    ///
    /// 0.2.2 (matching `agent.Agent.load_transcript_if_edited` and the agent turn loop):
    ///
    /// * a mid-turn edit's tail starts at `self.step_len` when the model call began (`self.saved_len` otherwise), so
    ///   items added by mid-turn saves are kept as the tail;
    /// * the live view drops tail items the edited file already contains (`item not in items`) while the rejection
    ///   tail (`meta["transcript_edit_tail"]`) keeps the whole raw list;
    /// * an append-only image edit (`append_view`: the edited file is the old prefix plus only image messages at
    ///   `when == "mid-turn"`) is placed after the current output instead of before it, preserving the reasoning
    ///   prefix, and leaves `saved_len`/`saved_bytes` alone;
    /// * otherwise `saved_len`/`saved_bytes` move to what the file now holds, so a second edit before the next save
    ///   takes only the items added after it.
    ///
    /// `meta` receives `transcript_edits += 1` and, when no edit was pending before, the raw tail under
    /// `transcript_edit_tail`. `notes` receives the exact warning/success text. The `trace.edit`, `journal` and
    /// `observe` calls around it belong to the caller, which is why the numbers come back in [`Edited::Adopted`].
    pub fn load_transcript_if_edited(
        &mut self,
        dir: &Path,
        meta: &mut Value,
        notes: &mut Vec<String>,
        when: &str,
    ) -> io::Result<Edited> {
        let path = paths::transcript_json(dir);
        let raw = match std::fs::read(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Edited::Missing),
            Err(error) => return Err(error),
        };

        let disk_sha = sha256_hex(&raw);
        if disk_sha == self.transcript_sha {
            return Ok(Edited::Unchanged);
        }

        let edited = match parse_transcript_items(&raw) {
            Ok(items) => items,
            Err(error) => {
                notes.push(format!(
                    "[harness] transcript.json was edited but could not be loaded ({error}); the previous transcript is used."
                ));
                // Adopt the hash anyway: the same broken file must not warn on every turn.
                self.transcript_sha = disk_sha;
                return Ok(Edited::Unloadable { error });
            }
        };

        // `before = self.saved_len; bytes_before = self.saved_bytes; old = self.items[:before]`
        let items_before = self.saved_len;
        let bytes_before = self.saved_bytes;
        let old: Vec<Value> = self.items[..items_before.min(self.items.len())].to_vec();
        // `start = self.step_len if when == "mid-turn" and self.step_len is not None else self.saved_len`
        let start = if when == "mid-turn" {
            self.step_len.unwrap_or(items_before)
        } else {
            items_before
        };
        let raw_tail: Vec<Value> = self.items[start.min(self.items.len())..].to_vec();
        let head = &edited[..items_before.min(edited.len())];
        let extra: Vec<Value> = edited[items_before.min(edited.len())..].to_vec();
        // `append_view = when == "mid-turn" and bool(extra) and items[:before] == old and all(_image_message(...))`
        let append_view =
            when == "mid-turn" && !extra.is_empty() && head == old.as_slice() && extra.iter().all(image_message);
        if !self.edited_pending {
            // Rejection discards the entire edit, including calls the editor kept. Only deduplicate the live view.
            set_edit_tail(meta, &raw_tail);
        }
        // `tail = [item for item in tail if item not in items]`
        let tail: Vec<Value> = raw_tail.into_iter().filter(|item| !edited.contains(item)).collect();
        let items_after = edited.len();
        let tail_len = tail.len();
        // `self.items = self.items + extra if append_view else items + tail`
        self.items = if append_view {
            let mut merged = self.items.clone();
            merged.extend(extra);
            merged
        } else {
            let mut merged = edited.clone();
            merged.extend(tail);
            merged
        };
        self.transcript_sha = disk_sha;
        if !append_view {
            // What the file now holds, so that a second edit before the next save takes only the items added after it.
            self.saved_len = items_after;
            self.saved_bytes = raw.len();
        }
        self.edited_pending = true;
        if let Some(map) = meta.as_object_mut() {
            let next = map.get("transcript_edits").and_then(Value::as_i64).unwrap_or(0) + 1;
            map.insert("transcript_edits".to_string(), Value::from(next));
        }

        let kept = if tail_len > 0 && !append_view {
            format!("; the {tail_len} items of the current turn were appended after them")
        } else {
            String::new()
        };
        notes.push(format!(
            "[harness] loaded your edited transcript.json ({items_before} -> {items_after} items{kept})."
        ));

        Ok(Edited::Adopted(TranscriptEdit {
            when: when.to_string(),
            old,
            edited,
            items_before,
            items_after,
            tail: tail_len,
            bytes_before,
            bytes_after: raw.len(),
        }))
    }

    /// Where the last known good copy lives.
    pub fn last_good_path(dir: &Path) -> PathBuf {
        paths::transcript_last_good(dir)
    }
}

/// `read_json(path, default)`: the parsed file, or `None` for a missing/unparsable one.
fn read_json(path: &Path) -> Option<Value> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// `_image_message(item)` (`agent._image_message`, 0.2.0): a user message holding images and nothing but images
/// and text — the only shape an append-only mid-turn edit may add (`agent.Agent.load_transcript_if_edited`).
fn image_message(item: &Value) -> bool {
    if item.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let kind = item.get("type");
    if !matches!(kind, None | Some(Value::Null) | Some(Value::String(_)))
        || matches!(kind.and_then(Value::as_str), Some(kind) if kind != "message")
    {
        return false;
    }
    let mut images = false;
    fn walk(value: &Value, images: &mut bool) -> bool {
        match value {
            Value::String(_) | Value::Null => true,
            Value::Bool(_) | Value::Number(_) => false,
            Value::Array(items) => items.iter().all(|item| walk(item, images)),
            Value::Object(map) => {
                let kind = map.get("type").and_then(Value::as_str);
                if kind.is_some_and(|kind| freehand_core::tokens::IMAGE_TYPES.contains(&kind)) {
                    *images = true;
                    return true;
                }
                let is_text = match kind {
                    None => true,
                    Some(kind) => matches!(kind, "text" | "input_text" | "output_text"),
                };
                is_text && map.get("text").is_some_and(Value::is_string) && !map.contains_key("content")
            }
        }
    }
    let content = item.get("content").unwrap_or(&Value::Null);
    walk(content, &mut images) && images
}

/// `self._edit_tail` in this port: the current turn's raw items kept in `meta["transcript_edit_tail"]` while an edit
/// is pending, so a rejected edit still has what the turn produced (`turn.set_edit_tail`).
fn set_edit_tail(meta: &mut Value, tail: &[Value]) {
    let Some(map) = meta.as_object_mut() else {
        return;
    };
    if tail.is_empty() {
        map.remove("transcript_edit_tail");
    } else {
        map.insert("transcript_edit_tail".to_string(), Value::Array(tail.to_vec()));
    }
}

/// `data["items"] if isinstance(data, dict) else data`, plus the "list of dicts" check of `agent.read_json`.
fn parse_transcript_items(raw: &[u8]) -> Result<Vec<Value>, String> {
    let data: Value = serde_json::from_slice(raw).map_err(|error| error.to_string())?;
    let candidate = match data {
        Value::Object(mut map) => map
            .remove("items")
            .ok_or_else(|| "expected {\"items\": [ {...}, ... ]}".to_string())?,
        other => other,
    };
    let Value::Array(items) = candidate else {
        return Err("expected {\"items\": [ {...}, ... ]}".to_string());
    };
    if !items.iter().all(Value::is_object) {
        return Err("expected {\"items\": [ {...}, ... ]}".to_string());
    }
    Ok(items)
}

/// `json.loads(last_good.read_text())["items"]` — `None` when the file is missing, unparsable or shaped differently.
fn read_last_good_items(dir: &Path) -> Option<Vec<Value>> {
    let raw = std::fs::read(TranscriptStore::last_good_path(dir)).ok()?;
    let data: Value = serde_json::from_slice(&raw).ok()?;
    match data {
        Value::Object(mut map) => map.remove("items")?.as_array().cloned(),
        _ => None,
    }
}

/// `round(value, 1)`: CPython rounds a float to the nearest decimal with ties to even, which is what Rust's
/// `{:.1}` formatting (correctly rounded decimal output) does. The result is parsed back into a JSON number that
/// keeps the exact literal, so `py_dumps_indent` re-spells it with `repr(float)`.
fn py_round_1(value: f64) -> Value {
    // A non-finite elapsed time cannot be represented in JSON; write 0.0 rather than a silent `null` (X A16).
    if !value.is_finite() {
        return Value::from(0.0);
    }
    serde_json::from_str(&format!("{value:.1}")).unwrap_or(Value::from(0.0))
}

/// `time.time()` in seconds with a fractional part.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}
