//! The 0.2.0 export changes: the rewind boundaries (`after_rewinds`), pictures bound by number
//! (`_with_pictures`), the folded turn (`_folded`) and the header's single stats line.
//!
//! Each test builds its own session folder from a journal, so the behaviour is pinned without a golden file.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use freehand_session::store::LocalTime;
use serde_json::{json, Value};

use freehand_workbench::export;

const NOW: LocalTime = LocalTime {
    year: 2025,
    month: 6,
    day: 7,
    hour: 8,
    minute: 9,
    second: 0,
    offset_minutes: 480,
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A throwaway session folder with `events` as its journal and `images` as the files in `images/`.
struct Session {
    root: PathBuf,
    dir: PathBuf,
}

impl Session {
    fn new(tag: &str, events: &[Value], images: &[&str]) -> Session {
        let stamp = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("fh-export020-{}-{stamp}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("session");
        std::fs::create_dir_all(dir.join("log")).expect("create the log folder");
        let journal: String = events
            .iter()
            .map(|event| format!("{}\n", serde_json::to_string(event).unwrap()))
            .collect();
        std::fs::write(dir.join("log").join("journal.jsonl"), journal).expect("write the journal");
        std::fs::write(
            dir.join("session.json"),
            "{\"id\":\"s\",\"cwd\":\"/work\",\"created\":\"2025-03-04T05:06:07+0800\"}\n",
        )
        .expect("write session.json");
        if !images.is_empty() {
            std::fs::create_dir_all(dir.join("images")).expect("create the images folder");
            for name in images {
                std::fs::write(dir.join("images").join(name), b"\x89PNG\r\n\x1a\nx").expect("write an image");
            }
        }
        Session { root, dir }
    }

    fn markdown(&self) -> String {
        export::export_markdown(&self.dir)
    }

    fn html(&self) -> String {
        export::export_html_at(&self.dir, NOW)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn kinds(entries: &[export::TimelineEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| match entry {
            export::TimelineEntry::User { text, .. } => format!("user:{text}"),
            export::TimelineEntry::Shared { text, .. } => format!("shared:{text}"),
            export::TimelineEntry::Assistant { text, .. } => format!("assistant:{text}"),
            export::TimelineEntry::Tool { kind, .. } => format!("tool:{kind}"),
            other => format!("{other:?}"),
        })
        .collect()
}

// -------------------------------------------------------------------------------------------------------------------
// `export.after_rewinds`: a rewound message is gone from the export (#259/#985/#1005).

#[test]
fn after_rewinds_drops_the_messages_a_rewind_took_back_from_the_journal() {
    // `users: 1` is "go back before the second message": the messages the person kept come first.
    let events = vec![
        json!({"kind": "user", "text": "keep me", "ts": 1}),
        json!({"kind": "assistant", "text": "kept answer", "ts": 2}),
        json!({"kind": "user", "text": "taken back", "ts": 3}),
        json!({"kind": "assistant", "text": "gone answer", "ts": 4}),
        json!({"kind": "rewind", "users": 1}),
        json!({"kind": "user", "text": "replacement", "ts": 5}),
    ];
    let kept = export::after_rewinds(&events, 0);
    let texts: Vec<&str> = kept
        .iter()
        .map(|event| event.get("text").and_then(Value::as_str).unwrap_or(""))
        .collect();
    assert_eq!(texts, vec!["keep me", "kept answer", "replacement"]);
    assert!(
        !kept.iter().any(|event| event["kind"] == "rewind"),
        "the markers themselves are not entries: {kept:?}"
    );
}

#[test]
fn a_rewind_past_the_messages_a_page_holds_takes_nothing_back() {
    // 0.1.6 truncated to the end of the list when the rewind named more messages than the page had, which emptied
    // the page. 0.2.0 leaves everything in place: `if n < len(starts)`.
    let events = vec![
        json!({"kind": "user", "text": "one", "ts": 1}),
        json!({"kind": "assistant", "text": "reply", "ts": 2}),
        json!({"kind": "rewind", "users": 50}),
    ];
    assert_eq!(export::after_rewinds(&events, 0).len(), 2);

    let session = Session::new("rewind-past", &events, &[]);
    assert_eq!(
        kinds(&export::timeline(&session.dir)),
        vec!["user:one", "assistant:reply"],
        "the timeline keeps both entries too"
    );
    let page = session.html();
    assert!(page.contains("one") && page.contains("reply"), "{page}");
}

#[test]
fn the_markdown_export_leaves_out_what_the_person_rewound() {
    let events = vec![
        json!({"kind": "user", "text": "keep me", "ts": 1}),
        json!({"kind": "assistant", "text": "kept answer", "ts": 2}),
        json!({"kind": "user", "text": "taken back", "ts": 3}),
        json!({"kind": "assistant", "text": "gone answer", "ts": 4}),
        json!({"kind": "rewind", "users": 1}),
        json!({"kind": "user", "text": "replacement", "ts": 5}),
    ];
    let session = Session::new("md-rewind", &events, &[]);
    let markdown = session.markdown();
    assert!(markdown.contains("keep me"), "{markdown}");
    assert!(markdown.contains("kept answer"), "{markdown}");
    assert!(markdown.contains("replacement"), "{markdown}");
    assert!(
        !markdown.contains("taken back") && !markdown.contains("gone answer"),
        "a rewound message is not in the export: {markdown}"
    );
}

#[test]
fn first_moves_the_rewind_boundary_for_a_page_that_starts_later() {
    // The same journal read from turn 1: `users: 2` is "back before the third message", which is `two`, so the
    // messages this page holds before it — `one` and its answer — stay.
    let events = [
        json!({"kind": "user", "text": "zero", "ts": 0}),
        json!({"kind": "user", "text": "one", "ts": 1}),
        json!({"kind": "assistant", "text": "answer one", "ts": 2}),
        json!({"kind": "user", "text": "two", "ts": 3}),
        json!({"kind": "assistant", "text": "answer two", "ts": 4}),
        json!({"kind": "rewind", "users": 2}),
    ];
    let slice = &events[1..];
    let kept = export::after_rewinds(slice, 1);
    let texts: Vec<&str> = kept
        .iter()
        .map(|event| event.get("text").and_then(Value::as_str).unwrap_or(""))
        .collect();
    assert_eq!(texts, vec!["one", "answer one"]);
}

// -------------------------------------------------------------------------------------------------------------------
// `export._with_pictures`: pictures follow their message (#985).

#[test]
fn pictures_are_bound_by_number_even_when_a_rewound_message_had_one() {
    // A rewind keeps the files: 0001 belongs to the message that was taken back, 0002 to the one that replaced it.
    let events = vec![
        json!({"kind": "user", "text": "first", "images": 1, "ts": 1}),
        json!({"kind": "user", "text": "taken back", "images": 1, "ts": 2}),
        json!({"kind": "rewind", "users": 1}),
        json!({"kind": "user", "text": "replacement", "images": 1, "ts": 3}),
    ];
    let session = Session::new("pictures", &events, &["0001.png", "0002.png", "0003.png"]);
    let entries = export::timeline_full(&session.dir, None, 0, Some(0));
    let pictures: Vec<Vec<String>> = entries
        .iter()
        .filter_map(|entry| match entry {
            export::TimelineEntry::User { pictures, .. } => Some(
                pictures
                    .iter()
                    .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        pictures,
        vec![vec!["0001.png".to_string()], vec!["0003.png".to_string()]],
        "the rewound message still consumed 0002, so the replacement carries 0003"
    );
    // The same is true of the page: the picture under `replacement` is 0003, and 0001 is the message kept.
    let page = session.html();
    assert!(page.contains("alt=\"0001.png\""), "{page}");
    assert!(page.contains("alt=\"0003.png\""), "{page}");
    assert!(
        !page.contains("alt=\"0002.png\""),
        "0002 belongs to the message that was taken back: {page}"
    );
    assert!(
        !page.contains("taken back"),
        "the rewound message is not on the page: {page}"
    );
}

#[test]
fn a_missing_picture_does_not_shift_the_next_message_s_attachment() {
    // 0002 is gone: the first message still takes the numbers 1 and 2 and the second takes 3, so its own picture
    // is not pulled into the gap the missing file left.
    let events = vec![
        json!({"kind": "user", "text": "first", "images": 2, "ts": 1}),
        json!({"kind": "user", "text": "second", "images": 1, "ts": 2}),
    ];
    let session = Session::new("gap", &events, &["0001.png", "0003.png"]);
    let entries = export::timeline_full(&session.dir, None, 0, Some(0));
    let pictures: Vec<Vec<String>> = entries
        .iter()
        .filter_map(|entry| match entry {
            export::TimelineEntry::User { pictures, .. } => Some(
                pictures
                    .iter()
                    .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        pictures,
        vec![vec!["0001.png".to_string()], vec!["0003.png".to_string()]],
        "the second message's picture is 0003, not the number 0002 the gap left free"
    );
}

#[test]
fn a_shared_output_counts_for_the_numbering_without_carrying_pictures() {
    let events = vec![
        json!({"kind": "user", "text": "!/bin/cat x", "context_only": true, "images": 1, "ts": 1}),
        json!({"kind": "user", "text": "with a picture", "images": 1, "ts": 2}),
    ];
    let session = Session::new("shared", &events, &["0001.png", "0002.png"]);
    let entries = export::timeline_full(&session.dir, None, 0, Some(0));
    let shared = entries.iter().find_map(|entry| match entry {
        export::TimelineEntry::Shared { images, .. } => Some(*images),
        _ => None,
    });
    assert_eq!(shared, Some(1), "a shared entry reports its own images");
    let pictures: Vec<String> = entries
        .iter()
        .filter_map(|entry| match entry {
            export::TimelineEntry::User { pictures, .. } => pictures
                .first()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(pictures, vec!["0002.png".to_string()]);
}

#[test]
fn image_offset_skips_the_pictures_of_the_pages_before_this_one() {
    let events = vec![json!({"kind": "user", "text": "later", "images": 1, "ts": 1})];
    let session = Session::new("offset", &events, &["0001.png", "0002.png"]);
    let entries = export::timeline_full(&session.dir, None, 0, Some(1));
    let pictures: Vec<String> = entries
        .iter()
        .filter_map(|entry| match entry {
            export::TimelineEntry::User { pictures, .. } => pictures
                .first()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(pictures, vec!["0002.png".to_string()]);
    // Without the offset the fold does not read the images folder at all.
    let plain = export::timeline(&session.dir);
    assert!(plain.iter().all(|entry| match entry {
        export::TimelineEntry::User { pictures, .. } => pictures.is_empty(),
        _ => true,
    }));
}

// -------------------------------------------------------------------------------------------------------------------
// `export._folded` / `export._tool`: the work of a turn in one line, and what each step is called (#1057).

#[test]
fn a_turn_with_a_reply_after_its_work_folds_closed_and_leaves_the_reply_out() {
    let events = vec![
        json!({"kind": "user", "text": "run it", "ts": 1}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "make"}).to_string(), "ts": 1}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 9, "ts": 10}),
        json!({"kind": "assistant", "text": "done", "ts": 11}),
    ];
    let session = Session::new("folded-closed", &events, &[]);
    let page = session.html();
    assert!(
        page.contains(
            "<details class=\"entry work\"><summary><span>Worked for 10s</span><span>1 step</span></summary>"
        ),
        "{page}"
    );
    assert!(
        page.contains("<div class=\"steps\"><div class=\"entry\"><details class=\"tool\">"),
        "the step lives inside the folded work: {page}"
    );
    // The reply is after the work, so it is not inside the fold.
    let fold = page
        .find("<details class=\"entry work\">")
        .expect("the fold is on the page");
    let reply = page
        .find("<div class=\"entry reply\">")
        .expect("the reply is on the page");
    assert!(reply > fold, "the reply follows the folded work: {page}");
    let between = page[fold..reply].trim_end();
    assert!(
        between.contains("<div class=\"steps\">") && between.ends_with("</details>"),
        "everything between the fold and the reply is the fold itself: {between}"
    );
}

#[test]
fn work_with_no_reply_after_it_stays_open() {
    let events = vec![
        json!({"kind": "user", "text": "run it", "ts": 1}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "make"}).to_string(), "ts": 1}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 1, "duration_s": 2, "ts": 4}),
    ];
    let session = Session::new("folded-open", &events, &[]);
    let page = session.html();
    // Nothing that carries a time came after the message, so the turn's own clock is zero and the label says
    // "Worked" — `'Worked for ' + duration(took) if took >= 1 else 'Worked'`.
    assert!(
        page.contains(
            "<details class=\"entry work\" open><summary><span>Worked</span><span>1 step</span>\
             <span>1 failed</span></summary>"
        ),
        "{page}"
    );
}

#[test]
fn a_step_is_named_by_the_model_s_description_and_shows_its_duration_instead_of_the_exit_code() {
    let events = vec![
        json!({"kind": "user", "text": "run it", "ts": 1}),
        json!({"kind": "tool_call", "tool": "bash",
               "args": json!({"command": "cargo test", "description": "Run   the   tests"}).to_string(), "ts": 1}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 4, "ts": 5}),
    ];
    let session = Session::new("description", &events, &[]);
    let page = session.html();
    assert!(
        page.contains("<span class=\"name\">Run the tests</span><span class=\"side\">4s</span>"),
        "the description is the name, its whitespace collapsed, and the duration replaces `exit 0`: {page}"
    );
    // Without a description the command itself is the name, in a `<code>` (the `code` flag of `_tool`).
    let events = vec![
        json!({"kind": "user", "text": "run it", "ts": 1}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "cargo test"}).to_string(), "ts": 1}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 4, "ts": 5}),
    ];
    let session = Session::new("no-description", &events, &[]);
    let page = session.html();
    assert!(
        page.contains("<span class=\"name\"><code>cargo test</code></span><span class=\"side\">4s</span>"),
        "{page}"
    );
}

#[test]
fn a_command_with_no_result_was_interrupted_and_is_not_marked_failed() {
    let events = vec![
        json!({"kind": "user", "text": "run it", "ts": 1}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "sleep 99"}).to_string(), "ts": 1}),
    ];
    let session = Session::new("interrupted", &events, &[]);
    let page = session.html();
    assert!(page.contains("<span class=\"side\">interrupted</span>"), "{page}");
    assert!(
        !page.contains("<span class=\"side bad\">interrupted</span>"),
        "`failed = bool(r) and not ok`: with no result it did not fail: {page}"
    );
    assert!(
        page.contains("<span>1 step</span>"),
        "and it counts as a step, not a failure: {page}"
    );
}

#[test]
fn a_failed_step_is_marked_bad_and_counted_in_the_fold() {
    let events = vec![
        json!({"kind": "user", "text": "run it", "ts": 1}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "false"}).to_string(), "ts": 1}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 1, "ts": 2}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "true"}).to_string(), "ts": 3}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 0, "ts": 4}),
    ];
    let session = Session::new("failed", &events, &[]);
    let page = session.html();
    assert!(page.contains("<span class=\"side bad\">exit 1</span>"), "{page}");
    assert!(
        page.contains("<span>2 steps</span><span>1 failed</span>"),
        "two steps, one of them failed: {page}"
    );
}

#[test]
fn the_person_s_message_is_a_bubble_on_the_right_and_only_a_queued_one_is_labelled() {
    let events = vec![
        json!({"kind": "user", "text": "typed", "ts": 1}),
        json!({"kind": "user", "text": "while working", "queued": true, "ts": 2}),
    ];
    let session = Session::new("bubble", &events, &[]);
    let page = session.html();
    assert!(
        page.contains("<div class=\"entry mine\"><div class=\"you\">typed</div></div>"),
        "no `You` label any more: {page}"
    );
    assert!(
        page.contains(
            "<div class=\"entry mine\"><div class=\"label\">Sent while the model worked</div>\
             <div class=\"you\">while working</div></div>"
        ),
        "{page}"
    );
}

// -------------------------------------------------------------------------------------------------------------------
// The header's stats line (`export.export_html`).

#[test]
fn the_stats_are_one_line_of_the_header_with_plurals_and_only_a_counted_context_edit() {
    let events = vec![json!({"kind": "user", "text": "hi", "ts": 1})];
    let session = Session::new("stats", &events, &[]);
    std::fs::create_dir_all(session.dir.join(".state")).expect("create the state folder");
    std::fs::write(
        session.dir.join(".state").join("meta.json"),
        json!({
            "model_calls": 1, "tool_calls": 2, "input_tokens": 12345, "cached_tokens": 2345,
            "output_tokens": 1, "cost_usd": 0.5, "cost_known": true, "auth": "api_key",
            "transcript_edits": 0
        })
        .to_string(),
    )
    .expect("write meta.json");
    let page = session.html();
    assert!(
        page.contains(
            "<div class=\"meta\">1 model call · 2 tool calls · 12,345 tokens in (19% cached) · 1 out · $0.50</div>"
        ),
        "a singular count has no `s`, and no context edits means no such stat: {page}"
    );
    assert!(!page.contains("context edit"), "{page}");

    std::fs::write(
        session.dir.join(".state").join("meta.json"),
        json!({
            "model_calls": 3, "tool_calls": 0, "input_tokens": 0, "output_tokens": 0,
            "cost_usd": 1.0, "cost_known": false, "auth": "chatgpt", "transcript_edits": 2
        })
        .to_string(),
    )
    .expect("write meta.json");
    let page = session.html();
    assert!(
        page.contains(
            "<div class=\"meta\">3 model calls · 0 tool calls · 0 tokens in · 0 out · cost unknown · \
             2 context edits</div>"
        ),
        "no input tokens means no cached share, and a plan's cost is unknown here: {page}"
    );

    std::fs::write(
        session.dir.join(".state").join("meta.json"),
        json!({
            "model_calls": 2, "tool_calls": 1, "input_tokens": 1000, "output_tokens": 20,
            "cost_usd": 0.01, "cost_known": true, "auth": "chatgpt", "transcript_edits": 1
        })
        .to_string(),
    )
    .expect("write meta.json");
    let page = session.html();
    assert!(
        page.contains("≈$0.01 at API prices · 1 context edit</div>"),
        "a subscription's cost is at API prices, and one edit is singular: {page}"
    );
}

// -------------------------------------------------------------------------------------------------------------------
// `export._fence` in the page: a code block as the app draws one.

#[test]
fn a_fenced_code_block_in_a_reply_is_drawn_as_the_app_draws_one() {
    let events = vec![
        json!({"kind": "user", "text": "show me", "ts": 1}),
        json!({"kind": "assistant", "text": "```sh\necho <hi>\n```", "ts": 2}),
    ];
    let session = Session::new("fence", &events, &[]);
    let page = session.html();
    assert!(
        page.contains("<div class=\"code\"><div class=\"lang\">sh</div><pre><code>echo &lt;hi&gt;</code></pre></div>"),
        "{page}"
    );
    assert!(
        !page.contains("class=\"language-sh\""),
        "markdown-it's own fence tag is replaced: {page}"
    );
}

// -------------------------------------------------------------------------------------------------------------------
// `export._timeline` 0.2.1: the turn on replies and turn ends, when a tool was called, and `turn_resume`.

#[test]
fn timeline_keeps_the_turn_and_the_tool_call_time_and_turn_resume() {
    let events = vec![
        json!({"kind": "user", "text": "hi", "ts": 1}),
        json!({"ts": 2, "turn": 3, "kind": "assistant", "text": "hello"}),
        json!({"ts": 4, "kind": "tool_call", "tool": "bash", "args": "{\"command\":\"ls\"}"}),
        json!({"ts": 5, "kind": "tool_result", "tool": "bash", "exit_code": 0, "output": ""}),
        json!({"ts": 6, "kind": "turn_resume"}),
        json!({"ts": 7, "turn": 3, "kind": "turn_end", "status": "interrupted", "summary": "stopped"}),
    ];
    let session = Session::new("turn-fields", &events, &[]);
    let entries = export::timeline(&session.dir);
    let mut assistant_turn = None;
    let mut tool_called = None;
    let mut resumed = None;
    let mut end_turn = None;
    for entry in &entries {
        match entry {
            export::TimelineEntry::Assistant { turn, .. } => assistant_turn = Some(turn.clone()),
            export::TimelineEntry::Tool { called, .. } => tool_called = Some(called.clone()),
            export::TimelineEntry::TurnResume { ts } => resumed = Some(ts.clone()),
            export::TimelineEntry::TurnEnd { turn, .. } => end_turn = Some(turn.clone()),
            _ => {}
        }
    }
    assert_eq!(assistant_turn, Some(json!(3)), "{entries:?}");
    assert_eq!(tool_called, Some(json!(4)), "{entries:?}");
    assert_eq!(resumed, Some(json!(6)), "{entries:?}");
    assert_eq!(end_turn, Some(json!(3)), "{entries:?}");
    assert_eq!(entries.len(), 5, "{entries:?}");
    assert!(matches!(entries[0], export::TimelineEntry::User { .. }));
    assert!(matches!(entries[1], export::TimelineEntry::Assistant { .. }));
    assert!(matches!(entries[2], export::TimelineEntry::Tool { .. }));
    assert!(matches!(entries[3], export::TimelineEntry::TurnResume { .. }));
    assert!(matches!(entries[4], export::TimelineEntry::TurnEnd { .. }));
}

#[test]
fn export_does_not_embed_or_read_paths_outside_the_session() {
    let events = vec![
        json!({"kind": "tool_call", "tool": "view_image", "args": json!({"path": "OUTSIDE_IMAGE"}).to_string(), "ts": 1}),
        json!({"kind": "tool_result", "tool": "view_image", "ok": true, "path": "OUTSIDE_IMAGE", "ts": 2}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "cat outside"}).to_string(), "ts": 3}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 1, "output": "OUTSIDE_OUTPUT", "ts": 4}),
    ];
    let session = Session::new("outside-paths", &[], &[]);
    let outside = session.root.join("outside");
    std::fs::create_dir_all(&outside).expect("outside folder");
    let image = outside.join("secret.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\nSECRETIMAGE").expect("outside image");
    let output = outside.join("secret.txt");
    std::fs::write(&output, "$ cat outside\nTOPSECRET_OUTPUT\n").expect("outside output");
    let events: Vec<Value> = events
        .into_iter()
        .map(|event| {
            let text = serde_json::to_string(&event).unwrap();
            let text = text
                .replace("OUTSIDE_IMAGE", &image.to_string_lossy().replace('\\', "\\\\"))
                .replace("OUTSIDE_OUTPUT", &output.to_string_lossy().replace('\\', "\\\\"));
            serde_json::from_str(&text).unwrap()
        })
        .collect();
    let journal: String = events
        .iter()
        .map(|event| format!("{}\n", serde_json::to_string(event).unwrap()))
        .collect();
    std::fs::write(session.dir.join("log").join("journal.jsonl"), journal).expect("write the journal");

    let html = session.html();
    assert!(
        !html.contains("data:image"),
        "the outside image is not embedded: {html}"
    );
    assert!(!html.contains("TOPSECRET_OUTPUT"), "the outside output is not read");
    assert!(html.contains("secret.png"), "the view path is still shown as text");
    assert!(html.contains("secret.txt"), "the output path is still shown as text");

    let markdown = session.markdown();
    assert!(
        !markdown.contains("TOPSECRET_OUTPUT"),
        "the markdown export does not read it either"
    );
    assert!(
        markdown.contains("secret.txt"),
        "the output path is still shown in markdown"
    );
}
