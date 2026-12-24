use super::*;
use std::io::Write;

#[test]
fn history_cache_invalidates_when_the_journal_grows_and_matches_a_fresh_build() {
    let dir = std::env::temp_dir().join(format!("fh-history-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("log")).unwrap();
    let journal = dir.join("log").join("journal.jsonl");
    std::fs::write(&journal, "{\"kind\":\"user\",\"text\":\"one\",\"at\":1}\n").unwrap();
    let first = history(&dir);
    assert_eq!(first.as_array().unwrap().len(), 1, "{first}");
    let again = history(&dir);
    assert_eq!(again, first, "unchanged journal returns the same value");
    let mut file = std::fs::OpenOptions::new().append(true).open(&journal).unwrap();
    writeln!(file, "{{\"kind\":\"assistant\",\"text\":\"two\",\"at\":2}}").unwrap();
    file.flush().unwrap();
    let grown = history(&dir);
    assert_eq!(grown.as_array().unwrap().len(), 2, "{grown}");
    assert_eq!(grown, build_history(&dir), "cached path equals a fresh rebuild");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_session_without_a_title_prefers_the_stored_preview_over_parsing_the_transcript() {
    let dir = std::env::temp_dir().join(format!("fh-title-preview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("session.json"),
        r#"{"id":"s","cwd":"/w","project":"/w","created":"2026-01-01T00:00:00+0000","interactive":true,"preview":"first line preview"}"#,
    )
    .unwrap();
    // A transcript whose first user text differs: the stored preview wins.
    std::fs::write(
        dir.join("transcript.json"),
        r#"{"items":[{"role":"user","content":"<context>x</context>\n\ntranscript text"}]}"#,
    )
    .unwrap();
    let info = read_session(&dir).expect("session");
    assert_eq!(info["title"], "first line preview");

    // Without a preview the transcript is still the fallback (sessions written before the field existed).
    std::fs::write(
        dir.join("session.json"),
        r#"{"id":"s","cwd":"/w","project":"/w","created":"2026-01-01T00:00:00+0000","interactive":true}"#,
    )
    .unwrap();
    let info = read_session(&dir).expect("session");
    assert_eq!(info["title"], "transcript text");
    let _ = std::fs::remove_dir_all(&dir);
}
