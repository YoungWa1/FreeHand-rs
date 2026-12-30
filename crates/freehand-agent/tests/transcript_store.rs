//! M3: the transcript persistence primitives of `docs/06-impl-agentloop.md` §2.1.
//!
//! The byte-level expectations come from Python itself: `tests/fixtures/transcript_format.json` is generated with
//! `json.dumps(value, indent=1, ensure_ascii=False) + "\n"` (see the `generator` field in that file), so the first
//! test is a differential check against the real encoder rather than against a hand-written string.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_agent::transcript::{
    link_over, py_dumps_indent, py_dumps_items, save_meta_at, save_transcript, tmp_path, write_json, Edited,
    TranscriptStore,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------------------------------------------------
// helpers

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("freehand-m3-transcript-{tag}-{}-{nanos}", std::process::id()));
        // `Agent.__init__` creates `.state/`, and every state file lives there; a test that builds a store directly
        // has to do the same or it would be testing a layout the runtime never produces.
        std::fs::create_dir_all(path.join(".state")).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn transcript(&self) -> PathBuf {
        self.path.join("transcript.json")
    }

    fn last_good(&self) -> PathBuf {
        self.path.join(".state").join("transcript.last_good.json")
    }

    fn meta(&self) -> PathBuf {
        self.path.join(".state").join("meta.json")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn sha(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn store_with(items: Vec<Value>) -> TranscriptStore {
    TranscriptStore {
        items,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. the byte contract, checked against CPython's own output

#[test]
fn py_dumps_indent_is_byte_identical_to_python() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/transcript_format.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 8, "the fixture must cover every shape");

    for case in cases {
        let name = case["name"].as_str().unwrap();
        let value = &case["value"];
        let expected = case["expected"].as_str().unwrap();
        let got = py_dumps_indent(value);
        // Byte-for-byte: the sha of this string is the transcript's hash, so any spacing change is a bug.
        assert_eq!(got.as_bytes(), expected.as_bytes(), "case {name}");

        // The exact properties the Python encoder has and a naive Rust writer would get wrong.
        assert!(got.ends_with('\n'), "case {name}: exactly one trailing newline");
        assert!(!got.ends_with("\n\n"), "case {name}: not two trailing newlines");
        assert!(
            !got.contains("\\u4e2d") && !got.contains("\\uD83D") && !got.contains("\\ud83d"),
            "case {name}: ensure_ascii=False keeps non-ASCII literal"
        );
    }
}

#[test]
fn py_dumps_indent_uses_one_space_and_python_float_repr() {
    let value = json!({"a": [{"b": 1e16, "c": 1e-5, "d": []}], "e": {}});
    let got = py_dumps_indent(&value);
    assert_eq!(
        got,
        "{\n \"a\": [\n  {\n   \"b\": 1e+16,\n   \"c\": 1e-05,\n   \"d\": []\n  }\n ],\n \"e\": {}\n}\n"
    );
    // Empty top-level containers stay on one line, no indentation.
    assert_eq!(py_dumps_indent(&json!({})), "{}\n");
    assert_eq!(py_dumps_indent(&json!([])), "[]\n");
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. `with_suffix(suffix + ".tmp")` and the atomic write

#[test]
fn write_json_uses_pythons_tmp_name_and_returns_the_written_bytes() {
    // `Path(s).with_suffix(Path(s).suffix + ".tmp")` => the full name plus `.tmp`.
    assert_eq!(
        tmp_path(Path::new("state/transcript.json")),
        PathBuf::from("state/transcript.json.tmp")
    );
    assert_eq!(tmp_path(Path::new("meta.json")), PathBuf::from("meta.json.tmp"));
    // The trap: `Path::with_extension("json.tmp")` would give `transcript.tmp`, i.e. drop `transcript`.
    assert_ne!(tmp_path(Path::new("transcript.json")), PathBuf::from("transcript.tmp"));

    let dir = TempDir::new("write");
    let path = dir.transcript();
    let value = json!({"items": [{"type": "message", "text": "中文 — ok"}]});

    let raw = write_json(&path, &value).unwrap();
    assert_eq!(read(&path), raw, "the returned bytes are the file's bytes");
    assert_eq!(raw, py_dumps_indent(&value).into_bytes());
    assert_eq!(raw.last(), Some(&b'\n'));
    assert!(!tmp_path(&path).exists(), "the .tmp file must have been renamed away");

    // Replacing an existing file (the `os.replace` half of the contract).
    let second = write_json(&path, &json!({"items": []})).unwrap();
    assert_eq!(read(&path), second);
    assert_eq!(read(&path), b"{\n \"items\": []\n}\n");
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. `last_good`: only `good && !edited_pending`

#[test]
fn save_transcript_copies_last_good_only_when_good_and_not_pending() {
    let dir = TempDir::new("good");
    let mut meta = json!({"transcript_sha": "", "transcript_edit_pending": false});
    let mut store = store_with(vec![json!({"a": 1})]);

    // good=true, edited_pending=false -> copy, byte for byte.
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert!(dir.last_good().exists(), "a clean save creates last_good");
    assert_eq!(read(&dir.last_good()), read(&dir.transcript()));
    assert!(
        !dir.path().join("transcript.last_good.json.tmp").exists(),
        "the copy goes through a temp file and renames it, leaving nothing behind"
    );
    let good_after_clean_save = read(&dir.last_good());

    // good=true, edited_pending=true -> no copy; the previous last_good must survive untouched.
    store.items.push(json!({"b": 2}));
    store.edited_pending = true;
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert_eq!(
        read(&dir.last_good()),
        good_after_clean_save,
        "a pending edit is not a last-good state and must not overwrite it"
    );
    assert_eq!(meta["transcript_edit_pending"], json!(true));

    // good=false, edited_pending=false -> still no copy (a crashed turn is never last good).
    store.items.push(json!({"c": 3}));
    store.edited_pending = false;
    save_transcript(&mut store, dir.path(), &mut meta, false).unwrap();
    assert_eq!(read(&dir.last_good()), good_after_clean_save);
    assert_eq!(meta["transcript_edit_pending"], json!(false));
}

// ---------------------------------------------------------------------------------------------------------------------
// 4. sha / saved_len / saved_bytes are computed over the file's bytes

#[test]
fn save_transcript_keeps_sha_length_and_bytes_consistent_with_the_file() {
    let dir = TempDir::new("sha");
    let mut meta = json!({"transcript_sha": "", "transcript_edit_pending": false});
    let mut store = store_with(vec![
        json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "中文"}]}),
        json!({"type": "function_call", "name": "bash", "arguments": "{}", "call_id": "c1"}),
        json!({"type": "function_call_output", "call_id": "c1", "output": "ok"}),
    ]);

    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let on_disk = read(&dir.transcript());

    assert_eq!(store.saved_bytes, on_disk.len());
    assert_eq!(store.saved_len, store.items.len());
    assert_eq!(
        store.transcript_sha,
        sha(&on_disk),
        "sha is over the bytes, not the value"
    );
    assert_eq!(meta["transcript_sha"].as_str().unwrap(), store.transcript_sha);

    // Saving the same items twice is idempotent: the sha does not move (docs §5.1's check).
    let first = store.transcript_sha.clone();
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert_eq!(store.transcript_sha, first);
    assert_eq!(read(&dir.transcript()), on_disk);
}

// ---------------------------------------------------------------------------------------------------------------------
// 5. adopting an edit: disk items + this turn's tail

#[test]
fn adopted_edit_keeps_this_turns_tail_and_counts_once() {
    let dir = TempDir::new("adopt");
    let mut meta = json!({"transcript_edits": 0, "transcript_sha": ""});
    let a = json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "一"}]});
    let b = json!({"type": "function_call", "name": "bash", "arguments": "{}", "call_id": "c1"});
    let a2 = json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "一改"}]});
    let e = json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "编辑新增"}]});
    let c = json!({"type": "function_call_output", "call_id": "c1", "output": "本轮一"});
    let d = json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "本轮二"}]});

    let mut store = store_with(vec![a.clone(), b.clone()]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let bytes_before = read(&dir.transcript());

    // This turn produced two more items that are still only in memory.
    store.items.push(c.clone());
    store.items.push(d.clone());

    // A person edits the file mid-turn: one item rewritten, one added.
    write_json(&dir.transcript(), &json!({"items": [a2.clone(), e.clone()]})).unwrap();
    let disk = read(&dir.transcript());

    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "mid-turn")
        .unwrap();

    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit, got {edited:?}");
    };
    assert_eq!(edit.when, "mid-turn");
    assert_eq!(edit.items_before, 2, "before = saved_len");
    assert_eq!(edit.items_after, 2, "after = len(disk items), without the tail");
    assert_eq!(edit.tail, 2, "the current turn's un-saved items");
    assert_eq!(edit.old, vec![a, b], "old = items[:saved_len]");
    assert_eq!(edit.edited, vec![a2, e]);
    assert_eq!(edit.bytes_before, bytes_before.len());
    assert_eq!(edit.bytes_after, disk.len());

    assert_eq!(
        store.items,
        vec![
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "一改"}]}),
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "编辑新增"}]}),
            json!({"type": "function_call_output", "call_id": "c1", "output": "本轮一"}),
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "本轮二"}]}),
        ],
        "items = disk items + tail"
    );
    assert!(store.edited_pending);
    assert_eq!(meta["transcript_edits"], json!(1));
    assert_eq!(store.transcript_sha, sha(&disk));
    assert_eq!(
        store.saved_len, 2,
        "0.2.2: saved_len moves to what the edited file now holds"
    );
    assert_eq!(
        store.saved_bytes,
        disk.len(),
        "0.2.2: saved_bytes moves to the edited file's bytes"
    );
    assert_eq!(
        meta["transcript_edit_tail"],
        json!([c, d]),
        "the whole raw tail is kept for a rejected edit"
    );
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0],
        "[harness] loaded your edited transcript.json (2 -> 2 items; the 2 items of the current turn were appended after them)."
    );

    // Same turn, called again: the hash matches, so nothing is appended twice.
    let again = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "before the call")
        .unwrap();
    assert_eq!(again, Edited::Unchanged);
    assert_eq!(store.items.len(), 4);
    assert_eq!(notes.len(), 1);
    assert_eq!(meta["transcript_edits"], json!(1));
}

#[test]
fn adoption_without_a_tail_has_no_suffix_in_the_note() {
    let dir = TempDir::new("adopt-notail");
    let mut meta = json!({"transcript_edits": 0});
    let mut store = store_with(vec![json!({"a": 1})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();

    write_json(&dir.transcript(), &json!({"items": [{"a": 2}]})).unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "between turns")
        .unwrap();
    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit");
    };
    assert_eq!(edit.tail, 0);
    assert_eq!(store.items, vec![json!({"a": 2})]);
    assert_eq!(notes[0], "[harness] loaded your edited transcript.json (1 -> 1 items).");
}

/// 0.2.2: an ordinary rewrite moves `saved_len`/`saved_bytes` to the adopted file, so a second edit before the next
/// save takes only the items added after it.
#[test]
fn adoption_moves_saved_len_and_bytes_to_the_adopted_file() {
    let dir = TempDir::new("adopt-move");
    let mut meta = json!({"transcript_edits": 0});
    let a = json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "a"}]});
    let b = json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "b"}]});
    let c = json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "c"}]});
    let mut store = store_with(vec![a.clone(), b.clone()]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    store.items.push(c.clone());
    let disk = write_json(&dir.transcript(), &json!({"items": [a.clone()]})).unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "before the call")
        .unwrap();
    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit, got {edited:?}");
    };
    assert_eq!(edit.items_before, 2);
    assert_eq!(edit.items_after, 1);
    assert_eq!(edit.tail, 1);
    assert_eq!(store.items, vec![a, c]);
    assert_eq!(store.saved_len, 1, "saved_len moves to the edited file's length");
    assert_eq!(store.saved_bytes, disk.len(), "saved_bytes moves to the written file");
    assert_eq!(meta["transcript_edit_tail"], json!([store.items[1].clone()]));
    assert_eq!(
        notes[0],
        "[harness] loaded your edited transcript.json (2 -> 1 items; the 1 items of the current turn were appended after them)."
    );
}

/// 0.2.2: a mid-turn edit's tail starts at `step_len` (the model call began there), the live view drops tail items
/// the edited file already contains, and the rejection tail keeps the whole raw list.
#[test]
fn mid_turn_adoption_starts_tail_at_step_len_and_dedupes_the_live_view() {
    let dir = TempDir::new("adopt-step-len");
    let mut meta = json!({"transcript_edits": 0});
    let u1 = json!({"role": "user", "content": "u1"});
    let u1_edited = json!({"role": "user", "content": "u1 edited"});
    let call = json!({"type": "function_call", "name": "bash", "call_id": "c1", "arguments": "{}"});
    let result = json!({"type": "function_call_output", "call_id": "c1", "output": "one"});
    let mut store = store_with(vec![u1.clone(), call.clone(), result.clone()]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    // Mid-turn saves advanced saved_len to 3, while the model call began when only u1 was saved.
    store.step_len = Some(1);
    store.saved_len = 3;
    store.saved_bytes = 999;
    let disk = write_json(&dir.transcript(), &json!({"items": [u1_edited.clone(), call.clone()]})).unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "mid-turn")
        .unwrap();
    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit, got {edited:?}");
    };
    assert_eq!(edit.items_before, 3, "old = items[:saved_len]");
    assert_eq!(edit.items_after, 2);
    assert_eq!(edit.tail, 1, "only the result is outside the edited file");
    assert_eq!(edit.old, vec![u1, call.clone(), result.clone()]);
    assert_eq!(edit.edited, vec![u1_edited.clone(), call.clone()]);
    assert_eq!(store.items, vec![u1_edited, call.clone(), result]);
    assert_eq!(store.saved_len, 2);
    assert_eq!(store.saved_bytes, disk.len());
    assert_eq!(
        meta["transcript_edit_tail"],
        json!([call, store.items[2].clone()]),
        "the rejection tail keeps the call the editor kept too"
    );
    assert_eq!(
        notes[0],
        "[harness] loaded your edited transcript.json (3 -> 2 items; the 1 items of the current turn were appended after them)."
    );
}

/// 0.2.2: an append-only image edit (`append_view`) follows the current turn's output and leaves `saved_len` /
/// `saved_bytes` alone.
#[test]
fn append_only_image_edit_follows_the_current_output_and_keeps_saved_len() {
    let dir = TempDir::new("adopt-append-view");
    let mut meta = json!({"transcript_edits": 0});
    let first = json!({"role": "user", "content": "check the screenshot"});
    let tail = json!({"type": "reasoning", "id": "rs_1", "summary": []});
    let image = json!({
        "role": "user",
        "content": [
            {"type": "input_text", "text": "viewing image.png"},
            {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
        ]
    });
    let mut store = store_with(vec![first.clone()]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let saved_len = store.saved_len;
    let saved_bytes = store.saved_bytes;
    store.items.push(tail.clone());
    let disk = write_json(&dir.transcript(), &json!({"items": [first.clone(), image.clone()]})).unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "mid-turn")
        .unwrap();
    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit, got {edited:?}");
    };
    assert_eq!(edit.old, vec![first.clone()]);
    assert_eq!(edit.edited, vec![first.clone(), image.clone()]);
    assert_eq!(edit.tail, 1);
    assert_eq!(store.items, vec![first, tail.clone(), image]);
    assert_eq!(store.saved_len, saved_len, "append_view leaves saved_len alone");
    assert_eq!(store.saved_bytes, saved_bytes, "append_view leaves saved_bytes alone");
    assert_eq!(store.transcript_sha, sha(&disk));
    assert_eq!(meta["transcript_edit_tail"], json!([tail]));
    assert_eq!(notes[0], "[harness] loaded your edited transcript.json (1 -> 2 items).");
}

// ---------------------------------------------------------------------------------------------------------------------
// 6. an unparsable edit: warn, sync the hash, keep the previous items

#[test]
fn unloadable_edit_warns_syncs_the_sha_and_leaves_items_alone() {
    let dir = TempDir::new("broken");
    let mut meta = json!({"transcript_edits": 0});
    let mut store = store_with(vec![json!({"a": 1}), json!({"b": 2})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let items_before = store.items.clone();
    let saved_len_before = store.saved_len;
    let saved_bytes_before = store.saved_bytes;

    // Not JSON at all.
    std::fs::write(dir.transcript(), b"{ this is not json").unwrap();
    let broken = read(&dir.transcript());
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "before the call")
        .unwrap();

    let Edited::Unloadable { error } = edited else {
        panic!("expected an unloadable edit");
    };
    assert!(!error.is_empty());
    assert_eq!(store.items, items_before, "the previous transcript is used");
    assert!(!store.edited_pending, "an unparsable edit is not adopted");
    assert_eq!(meta["transcript_edits"], json!(0));
    assert_eq!(store.saved_len, saved_len_before);
    assert_eq!(store.saved_bytes, saved_bytes_before);
    assert_eq!(
        store.transcript_sha,
        sha(&broken),
        "the hash is synced so the same file does not warn every turn"
    );
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].starts_with("[harness] transcript.json was edited but could not be loaded ("),
        "note was {:?}",
        notes[0]
    );
    assert!(
        notes[0].ends_with("); the previous transcript is used."),
        "note was {:?}",
        notes[0]
    );

    // Second look: the hash now matches, so no second warning.
    let again = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "before the call")
        .unwrap();
    assert_eq!(again, Edited::Unchanged);
    assert_eq!(notes.len(), 1);

    // Valid JSON but the wrong shape is the same kind of failure.
    std::fs::write(dir.transcript(), br#"{"items": [1, 2, 3]}"#).unwrap();
    let mut meta = json!({"transcript_edits": 0});
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "before the call")
        .unwrap();
    assert!(matches!(edited, Edited::Unloadable { .. }));
    assert_eq!(store.items, items_before);
}

// ---------------------------------------------------------------------------------------------------------------------
// 7. `load`: meta merge, transcript, last_good fallback, and no panic when last_good is missing/broken

#[test]
fn load_survives_missing_or_broken_last_good() {
    let dir = TempDir::new("load");
    let disk_meta = json!({
        "turn": 3,
        "transcript_edit_pending": true,
        "transcript_edits": 2,
        "status": "idle",
    });
    std::fs::write(dir.meta(), py_dumps_indent(&disk_meta)).unwrap();

    // No transcript at all: the meta is still merged and nothing else is touched.
    let (store, meta) = TranscriptStore::load(dir.path());
    assert!(store.items.is_empty());
    assert_eq!(store.transcript_sha, "");
    assert!(store.edited_pending);
    assert_eq!(meta["turn"], json!(3));

    // A broken transcript with no last_good: use nothing, do not panic, and claim no hash.
    std::fs::write(dir.transcript(), b"{ broken").unwrap();
    let (store, _) = TranscriptStore::load(dir.path());
    assert!(store.items.is_empty());
    assert_eq!(store.transcript_sha, "");
    assert_eq!(store.saved_len, 0);

    // A broken last_good too: still no panic.
    std::fs::write(dir.last_good(), b"also broken").unwrap();
    let (store, _) = TranscriptStore::load(dir.path());
    assert!(store.items.is_empty());
    assert_eq!(store.transcript_sha, "");

    // A usable last_good is what a broken transcript falls back to, with an empty hash.
    write_json(&dir.last_good(), &json!({"items": [{"x": 1}]})).unwrap();
    let (store, _) = TranscriptStore::load(dir.path());
    assert_eq!(store.items, vec![json!({"x": 1})]);
    assert_eq!(store.transcript_sha, "");
    assert_eq!(store.saved_len, 1);

    // A healthy transcript: items, sha over its bytes, saved_len = len(items).
    let raw = write_json(&dir.transcript(), &json!({"items": [{"x": 1}, {"x": 2}]})).unwrap();
    let (store, _) = TranscriptStore::load(dir.path());
    assert_eq!(store.items, vec![json!({"x": 1}), json!({"x": 2})]);
    assert_eq!(store.transcript_sha, sha(&raw));
    assert_eq!(store.saved_len, 2);

    // No meta.json (0.1.6): the transcript still loads, past spending is unknown, and `resumed` is True.
    std::fs::remove_file(dir.meta()).unwrap();
    let (store, meta) = TranscriptStore::load(dir.path());
    assert_eq!(store.items, vec![json!({"x": 1}), json!({"x": 2})]);
    assert_eq!(meta["cost_known"], json!(false));
}

#[test]
fn load_merges_meta_shallowly_over_the_callers_defaults() {
    let dir = TempDir::new("merge");
    std::fs::write(
        dir.meta(),
        py_dumps_indent(&json!({"turn": 7, "transcript_edit_pending": false})),
    )
    .unwrap();

    let mut meta = json!({"turn": 0, "cost_usd": 0.5, "transcript_edits": 0});
    let store = TranscriptStore::load_with_meta(dir.path(), &mut meta);
    assert_eq!(meta["turn"], json!(7), "disk wins for keys it has");
    assert_eq!(meta["cost_usd"], json!(0.5), "keys only the caller has survive");
    assert_eq!(meta["transcript_edits"], json!(0));
    assert!(!store.edited_pending);
}

// ---------------------------------------------------------------------------------------------------------------------
// 8. `save_meta`: whole meta, rounded elapsed, transcript untouched

#[test]
fn save_meta_writes_only_meta_and_rounds_elapsed() {
    let dir = TempDir::new("meta");
    let mut meta = json!({"transcript_sha": "", "transcript_edit_pending": false});
    let mut store = store_with(vec![json!({"a": 1})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let transcript_before = read(&dir.transcript());

    // 5.25 - 0.0 is exactly representable, so `round(x, 1)` is a ties-to-even case: 5.2, not 5.3.
    let raw = save_meta_at(dir.path(), &mut meta, 5.25, 0.0).unwrap();
    assert_eq!(meta["elapsed_s"], json!(5.2), "Python round() ties to even");
    assert_eq!(read(&dir.meta()), raw);
    assert_eq!(raw, py_dumps_indent(&meta).into_bytes());
    assert_eq!(
        read(&dir.transcript()),
        transcript_before,
        "save_meta must not touch transcript.json"
    );
    assert!(dir.last_good().exists());

    // A non-tie case rounds half up on the decimal value, and the sha written by save_transcript survives.
    let raw = save_meta_at(dir.path(), &mut meta, 12.34, 0.0).unwrap();
    assert_eq!(meta["elapsed_s"], json!(12.3));
    assert_eq!(meta["transcript_sha"], json!(store.transcript_sha));
    assert_eq!(read(&dir.meta()), raw);
    assert_eq!(read(&dir.transcript()), transcript_before);

    // The whole meta is written, including keys save_transcript does not know about.
    meta["status"] = json!("done");
    save_meta_at(dir.path(), &mut meta, 60.0, 0.0).unwrap();
    let on_disk: Value = serde_json::from_slice(&read(&dir.meta())).unwrap();
    assert_eq!(on_disk["status"], json!("done"));
    assert_eq!(on_disk["elapsed_s"], json!(60.0));
    assert_eq!(read(&dir.transcript()), transcript_before);
}

// ---------------------------------------------------------------------------------------------------------------------
// 9. a missing transcript is "nothing to adopt", not an error

#[test]
fn missing_transcript_is_not_an_edit() {
    let dir = TempDir::new("missing");
    let mut meta = json!({"transcript_edits": 0});
    let mut store = store_with(vec![json!({"a": 1})]);
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir.path(), &mut meta, &mut notes, "before the call")
        .unwrap();
    assert_eq!(edited, Edited::Missing);
    assert_eq!(store.items.len(), 1);
    assert!(!store.edited_pending);
    assert_eq!(meta["transcript_edits"], json!(0));
    assert!(notes.is_empty());
}

// ---------------------------------------------------------------------------------------------------------------------
// 10. step ① of `save_transcript` is before the write, on purpose

#[test]
fn save_transcript_updates_meta_before_it_tries_to_write() {
    // A directory that does not exist makes `write_json` fail; the in-memory meta must already show the new
    // `transcript_edit_pending`, which is `agent.write_json`'s (deliberately not "optimised") behaviour.
    let missing = TempDir::new("nometa").path().join("does-not-exist");
    let mut meta = json!({"transcript_edit_pending": false, "transcript_sha": "old"});
    let mut store = store_with(vec![json!({"a": 1})]);
    store.edited_pending = true;
    store.transcript_sha = "unchanged".to_string();
    store.saved_bytes = 42;

    let error = save_transcript(&mut store, &missing, &mut meta, true).unwrap_err();
    assert!(!error.to_string().is_empty());
    assert_eq!(
        meta["transcript_edit_pending"],
        json!(true),
        "meta changed even though the write failed"
    );
    assert_eq!(meta["transcript_sha"], json!("old"), "step ⑥ never ran");
    assert_eq!(store.transcript_sha, "unchanged", "step ④ never ran");
    assert_eq!(store.saved_bytes, 42, "step ③ never ran");
    assert!(!missing.join("transcript.json").exists());
}

/// `py_dumps_items` must produce exactly what wrapping the vector in a `Value` produced: the bytes on disk are what
/// a rollback reads, so "same output, one less clone" is the whole claim of the optimisation.
#[test]
fn the_borrowed_writer_produces_the_same_bytes_as_wrapping_the_items() {
    let cases: Vec<Vec<Value>> = vec![
        vec![],
        vec![json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]})],
        vec![
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "a\nb"}]}),
            json!({"type": "function_call", "call_id": "c1", "name": "bash", "arguments": "{}"}),
        ],
        vec![
            json!({"type": "message", "content": [{"type": "input_image", "image_url": "data:image/png;base64,AAAA"}]}),
        ],
    ];
    for items in &cases {
        let wrapped = py_dumps_indent(&json!({ "items": items }));
        assert_eq!(py_dumps_items(items), wrapped, "items: {items:?}");
    }
}

/// The last good copy is a hard link when the filesystem allows it, so the bytes must still be identical — and it
/// must not become an alias of the live transcript once that file is replaced.
#[test]
fn the_last_good_copy_is_identical_and_unaffected_by_the_next_write() {
    let dir = TempDir::new("last-good");
    let live = dir.path.join("transcript.json");
    let last_good = dir.path.join("transcript.last_good.json");
    std::fs::write(&live, b"first").unwrap();
    link_over(&live, &last_good).unwrap();
    assert_eq!(std::fs::read(&last_good).unwrap(), b"first");

    // Every transcript write replaces the file by rename, so the copy keeps the old bytes.
    std::fs::write(tmp_path(&live), b"second").unwrap();
    std::fs::rename(tmp_path(&live), &live).unwrap();
    assert_eq!(std::fs::read(&live).unwrap(), b"second");
    assert_eq!(
        std::fs::read(&last_good).unwrap(),
        b"first",
        "the copy aliased the live file"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 11. no-change skip: identical bytes are not rewritten, but `last_good` is still made to hold them

#[test]
fn save_transcript_repairs_a_stale_last_good_even_when_the_transcript_is_unchanged() {
    let dir = TempDir::new("stale-good");
    let mut meta = json!({"transcript_edit_pending": false, "transcript_sha": ""});
    let mut store = store_with(vec![json!({"a": 1})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let raw = read(&dir.transcript());
    assert_eq!(read(&dir.last_good()), raw);

    // A `last_good` in a byte form the writer would never produce (and with different content): the next clean save
    // has an unchanged transcript, must keep its bytes, and must still replace the stale rollback baseline.
    std::fs::write(dir.last_good(), b"{\"items\":[{\"stale\":true}]}").unwrap();
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert_eq!(read(&dir.transcript()), raw, "transcript bytes are untouched");
    assert_eq!(
        read(&dir.last_good()),
        raw,
        "a stale last_good is repaired on an unchanged save"
    );
    assert_eq!(meta["transcript_sha"].as_str().unwrap(), sha(&raw));
    assert_eq!(store.transcript_sha, sha(&raw));
    assert_eq!(store.saved_bytes, raw.len());
    assert_eq!(store.saved_len, 1);
}

#[test]
fn save_transcript_recreates_a_missing_last_good_on_an_unchanged_save() {
    let dir = TempDir::new("missing-good");
    let mut meta = json!({"transcript_edit_pending": false, "transcript_sha": ""});
    let mut store = store_with(vec![json!({"a": 1})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let raw = read(&dir.transcript());
    std::fs::remove_file(dir.last_good()).unwrap();

    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert_eq!(read(&dir.transcript()), raw);
    assert_eq!(
        read(&dir.last_good()),
        raw,
        "a missing last_good is recreated even when the write is skipped"
    );
}

#[test]
fn save_transcript_rewrites_when_the_file_on_disk_was_changed_externally() {
    let dir = TempDir::new("external");
    let mut meta = json!({"transcript_edit_pending": false, "transcript_sha": ""});
    let mut store = store_with(vec![json!({"a": 1})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let raw = read(&dir.transcript());

    // Another process (or the person) replaces the file; the in-memory items are unchanged. The skip decision is made
    // against the bytes on disk, so the edited file must be written back, never silently left in place.
    std::fs::write(dir.transcript(), b"{\"items\":[{\"edited\":true}]}\n").unwrap();
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert_eq!(
        read(&dir.transcript()),
        raw,
        "the changed file is overwritten with the in-memory transcript"
    );
    assert_eq!(read(&dir.last_good()), raw);
    assert_eq!(meta["transcript_sha"].as_str().unwrap(), sha(&raw));
}

#[test]
fn an_unchanged_pending_edit_is_not_promoted_to_last_good() {
    let dir = TempDir::new("pending");
    let mut meta = json!({"transcript_edit_pending": false, "transcript_sha": ""});
    let mut store = store_with(vec![json!({"accepted": true})]);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    let accepted = read(&dir.last_good());

    // A pending edit is saved (`good=false`, or `good=true` while `edited_pending` is still set) but never becomes
    // last_good; a second save of the same pending bytes skips the transcript write and must still not promote it.
    store.items = vec![json!({"pending": true})];
    store.edited_pending = true;
    save_transcript(&mut store, dir.path(), &mut meta, false).unwrap();
    let pending = read(&dir.transcript());
    assert_ne!(pending, accepted);
    save_transcript(&mut store, dir.path(), &mut meta, true).unwrap();
    assert_eq!(read(&dir.transcript()), pending);
    assert_eq!(
        read(&dir.last_good()),
        accepted,
        "good=true + edited_pending=true never touches last_good"
    );
    assert_eq!(meta["transcript_edit_pending"], json!(true));
}
