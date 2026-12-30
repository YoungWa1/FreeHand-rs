//! Upstream 0.2.2 transcript adoption semantics in `freehand-session`: a mid-turn edit's rejection tail starts at
//! `step_len`, the live view drops tail items the edited file already contains while the raw tail is kept in
//! `meta["transcript_edit_tail"]`, an append-only image edit follows the current output (`append_view`), and
//! `saved_len`/`saved_bytes` move to the adopted file unless it was an append-only image edit.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_session::paths;
use freehand_session::transcript::{save_transcript, write_json, Edited, TranscriptStore};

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
            "fh-edit-022-{tag}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(paths::state_dir(&path)).unwrap();
        Temp { path }
    }

    fn dir(&self) -> &Path {
        &self.path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn user(text: &str) -> Value {
    json!({"role": "user", "content": text})
}

fn image_message(text: &str) -> Value {
    json!({
        "role": "user",
        "content": [
            {"type": "input_text", "text": text},
            {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
        ]
    })
}

fn reasoning() -> Value {
    json!({"type": "reasoning", "id": "rs_1", "summary": []})
}

fn read_bytes(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap()
}

fn store_with(items: Vec<Value>) -> TranscriptStore {
    TranscriptStore {
        items,
        ..TranscriptStore::default()
    }
}

#[test]
fn mid_turn_edit_tail_starts_at_step_len_and_dedupes_items_the_file_already_has() {
    let temp = Temp::new("step-len-dedupe");
    let dir = temp.dir();
    let u1 = user("u1");
    let u1_edited = user("u1 edited");
    let call = json!({"type": "function_call", "name": "bash", "call_id": "c1", "arguments": "{}"});
    let result = json!({"type": "function_call_output", "call_id": "c1", "output": "one"});

    let mut store = store_with(vec![u1.clone(), call.clone(), result.clone()]);
    let mut meta = json!({"transcript_edits": 0});
    save_transcript(&mut store, dir, &mut meta, true).unwrap();
    // The model call began when only `u1` was saved; mid-turn saves later advanced `saved_len` to 3.
    store.step_len = Some(1);
    store.saved_len = 3;
    store.saved_bytes = 999;

    // The edited file rewrites the first item and still holds the call; `result` is not on disk.
    let raw = write_json(
        &paths::transcript_json(dir),
        &json!({"items": [u1_edited.clone(), call.clone()]}),
    )
    .unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "mid-turn")
        .unwrap();
    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit, got {edited:?}");
    };

    // `old = items[:before]` with `before = saved_len` (3), and the tail started at `step_len` (1): `call` is in
    // `items` already and dropped from the live view, while `result` is kept after the edited file.
    assert_eq!(edit.items_before, 3);
    assert_eq!(edit.items_after, 2);
    assert_eq!(edit.tail, 1, "the deduplicated tail has only `result`");
    assert_eq!(edit.old, vec![u1, call.clone(), result.clone()]);
    assert_eq!(edit.edited, vec![u1_edited.clone(), call.clone()]);
    assert_eq!(edit.bytes_after, raw.len());
    assert_eq!(store.items, vec![u1_edited, call.clone(), result]);
    assert_eq!(store.saved_len, 2, "saved_len moves to what the file now holds");
    assert_eq!(store.saved_bytes, raw.len(), "saved_bytes moves to the written file");
    assert!(store.edited_pending);
    assert_eq!(meta["transcript_edits"], 1);
    // The rejection tail keeps the whole raw tail (call + result), not only the deduplicated live tail.
    assert_eq!(meta["transcript_edit_tail"], json!([call, result_clone(&store.items)]));
    assert_eq!(
        notes,
        vec!["[harness] loaded your edited transcript.json (3 -> 2 items; the 1 items of the current turn were appended after them)."]
    );
}

fn result_clone(items: &[Value]) -> Value {
    items
        .iter()
        .find(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
        .cloned()
        .unwrap()
}

#[test]
fn a_second_edit_before_a_save_takes_only_the_items_added_since_the_first_edit() {
    let temp = Temp::new("second-edit");
    let dir = temp.dir();
    let u1 = user("u1");
    let a1 = json!({"role": "assistant", "content": "a1"});
    let u2 = user("u2");
    let a2 = json!({"role": "assistant", "content": "a2"});
    let u3 = user("u3");

    let mut store = store_with(vec![u1.clone(), a1.clone()]);
    let mut meta = json!({"transcript_edits": 0});
    save_transcript(&mut store, dir, &mut meta, true).unwrap();

    // Another process appends two items; this runtime takes them up as an edit.
    let grown = vec![u1.clone(), a1.clone(), u2.clone(), a2.clone()];
    write_json(&paths::transcript_json(dir), &json!({"items": grown})).unwrap();
    let mut notes = Vec::new();
    assert!(store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "between turns")
        .unwrap()
        .is_adopted());
    assert_eq!(store.items, grown);
    assert_eq!(store.saved_len, 4, "0.2.2 moves saved_len to the edited file's length");

    // Current-turn output not yet saved, then the person edits again (shortening history before u2).
    store.items.push(u3.clone());
    write_json(
        &paths::transcript_json(dir),
        &json!({"items": [u1.clone(), a1.clone()]}),
    )
    .unwrap();
    assert!(store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "mid-turn")
        .unwrap()
        .is_adopted());
    assert_eq!(store.items, vec![u1.clone(), a1.clone(), u3.clone()]);
    assert_eq!(store.saved_len, 2);
    assert!(
        meta.get("transcript_edit_tail").is_none(),
        "the first edit had an empty tail and the pending second edit never sets one"
    );
}

#[test]
fn append_only_image_edit_follows_the_current_output_without_moving_saved_len() {
    let temp = Temp::new("append-view");
    let dir = temp.dir();
    let first = user("check the screenshot");
    let tail = reasoning();
    let image = image_message("viewing image.png");
    let note = user("separate message");

    let mut store = store_with(vec![first.clone()]);
    let mut meta = json!({"transcript_edits": 0});
    save_transcript(&mut store, dir, &mut meta, true).unwrap();
    let saved_len = store.saved_len;
    let saved_bytes = store.saved_bytes;
    // Current model output in memory, not in transcript.json yet.
    store.items.push(tail.clone());
    // The person's edit appends an image-only message after the old prefix.
    let raw = write_json(
        &paths::transcript_json(dir),
        &json!({"items": [first.clone(), image.clone()]}),
    )
    .unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "mid-turn")
        .unwrap();
    let Edited::Adopted(edit) = edited else {
        panic!("expected an adopted edit, got {edited:?}");
    };

    assert_eq!(edit.old, vec![first.clone()]);
    assert_eq!(edit.edited, vec![first.clone(), image.clone()]);
    assert_eq!(edit.tail, 1, "the deduplicated raw tail is still counted");
    // `self.items + extra`: the image follows the current turn's reasoning instead of preceding it.
    assert_eq!(store.items, vec![first.clone(), tail.clone(), image.clone()]);
    assert_eq!(store.saved_len, saved_len, "append_view leaves saved_len alone");
    assert_eq!(store.saved_bytes, saved_bytes, "append_view leaves saved_bytes alone");
    assert_eq!(store.transcript_sha, freehand_core::hash::sha256_hex(&raw));
    assert_eq!(meta["transcript_edit_tail"], json!([tail]));
    assert_eq!(
        notes,
        vec!["[harness] loaded your edited transcript.json (1 -> 2 items)."],
        "no 'appended after them' suffix for an append-only image edit"
    );

    // An extra item that is not an image message (or a different when) is an ordinary rewrite: edited + tail.
    for (when, extra) in [("mid-turn", note.clone()), ("before the call", image.clone())] {
        let mut store = store_with(vec![first.clone()]);
        let mut meta = json!({"transcript_edits": 0});
        save_transcript(&mut store, dir, &mut meta, true).unwrap();
        store.items.push(tail.clone());
        write_json(
            &paths::transcript_json(dir),
            &json!({"items": [first.clone(), extra.clone()]}),
        )
        .unwrap();
        let mut notes = Vec::new();
        let edited = store
            .load_transcript_if_edited(dir, &mut meta, &mut notes, when)
            .unwrap();
        assert!(edited.is_adopted(), "{when}");
        assert_eq!(
            store.items,
            vec![first.clone(), extra, tail.clone()],
            "{when}: edited items come before the tail"
        );
        assert_eq!(store.saved_len, 2, "{when}");
        assert!(
            notes[0].contains("the 1 items of the current turn"),
            "{when}: {:?}",
            notes[0]
        );
    }
}

#[test]
fn the_rejection_tail_is_only_set_when_no_edit_was_pending_before() {
    let temp = Temp::new("edit-tail-pending");
    let dir = temp.dir();
    let u1 = user("u1");
    let u2 = user("u2");
    let kept = json!([reasoning()]);

    let mut store = store_with(vec![u1.clone()]);
    let mut meta = json!({"transcript_edits": 2, "transcript_edit_tail": kept.clone()});
    save_transcript(&mut store, dir, &mut meta, true).unwrap();
    store.edited_pending = true;
    store.items.push(u2.clone());
    write_json(&paths::transcript_json(dir), &json!({"items": [user("edited")]})).unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "before the call")
        .unwrap();
    assert!(edited.is_adopted());
    assert_eq!(
        meta["transcript_edit_tail"], kept,
        "an already pending edit keeps the rejection tail saved with it"
    );
    assert_eq!(meta["transcript_edits"], 3);

    // With no pending edit and an empty raw tail the stale key is removed.
    let mut store = store_with(vec![u1.clone()]);
    let mut meta: Map<String, Value> = Map::new();
    meta.insert("transcript_edit_tail".into(), json!([u1.clone()]));
    let mut meta = Value::Object(meta);
    save_transcript(&mut store, dir, &mut meta, true).unwrap();
    write_json(&paths::transcript_json(dir), &json!({"items": [user("rewritten")]})).unwrap();
    store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "between turns")
        .unwrap();
    assert!(meta.get("transcript_edit_tail").is_none());
}

#[test]
fn an_unloadable_edit_still_leaves_the_state_and_tail_alone() {
    let temp = Temp::new("unloadable");
    let dir = temp.dir();
    let mut store = store_with(vec![user("u1")]);
    let mut meta = json!({"transcript_edits": 0});
    save_transcript(&mut store, dir, &mut meta, true).unwrap();
    let saved_len = store.saved_len;
    let saved_bytes = store.saved_bytes;
    fs::write(paths::transcript_json(dir), b"{not json").unwrap();
    let mut notes = Vec::new();
    let edited = store
        .load_transcript_if_edited(dir, &mut meta, &mut notes, "mid-turn")
        .unwrap();
    assert!(matches!(edited, Edited::Unloadable { .. }));
    assert_eq!(store.saved_len, saved_len);
    assert_eq!(store.saved_bytes, saved_bytes);
    assert_eq!(store.items, vec![user("u1")]);
    assert!(meta.get("transcript_edit_tail").is_none());
    assert_eq!(read_bytes(&paths::transcript_json(dir)), b"{not json");
}
