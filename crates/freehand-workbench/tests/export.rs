//! M8 export acceptance: the Markdown and HTML documents match the upstream Python byte for byte, the file name
//! follows `server.Handler.get`, and the timeline fold's rules hold.
//!
//! The fixtures come from `tests/fixtures/export/generate.py`, which runs the real `freehand` package in
//! `E:\Agent\FreeHand\.venv` and writes what it produced. The only normalization is the footer's clock (`{{NOW}}`),
//! the temporary project path (`{{PROJECT}}`) and the platform's path separator; everything else is compared as bytes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use freehand_session::store::LocalTime;
use serde_json::{json, Value};

use freehand_workbench::export;

/// The clock the footer is pinned to. `expected.html` stores `{{NOW}}` where it goes.
const NOW: LocalTime = LocalTime {
    year: 2025,
    month: 6,
    day: 7,
    hour: 8,
    minute: 9,
    second: 0,
    offset_minutes: 480,
};
const NOW_TEXT: &str = "2025-06-07 08:09";

/// The fixtures the generator writes, in the order the report lists them.
const CASES: [&str; 5] = ["basic", "tools", "legacy", "empty", "long-title"];

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("export")
}

/// A throwaway `project/` with a copy of one fixture's `session/` tree, its `{{PROJECT}}` paths filled in.
struct Copy {
    root: PathBuf,
}

impl Copy {
    fn new(tag: &str, case: &str, dir_name: &str) -> Copy {
        let stamp = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("fh-export-{}-{stamp}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        let session = project.join(dir_name);
        std::fs::create_dir_all(&session).expect("create the fixture tree");
        copy_tree(&fixtures().join(case).join("session"), &session);
        // The fixtures spell the project with `/`, which a JSON string and a Unix path both accept.
        let project = project.to_string_lossy().replace('\\', "/");
        replace_in_tree(&session, "{{PROJECT}}", &project);
        Copy { root }
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn session(&self) -> PathBuf {
        self.project().join("session")
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("read the fixture tree") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture type").is_dir() {
            std::fs::create_dir_all(&target).expect("create a fixture directory");
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy a fixture file");
        }
    }
}

fn replace_in_tree(root: &Path, from: &str, to: &str) {
    for entry in std::fs::read_dir(root).expect("read the fixture tree") {
        let entry = entry.expect("fixture entry");
        let path = entry.path();
        if entry.file_type().expect("fixture type").is_dir() {
            replace_in_tree(&path, from, to);
            continue;
        }
        let Ok(raw) = std::fs::read(&path) else { continue };
        let Ok(text) = String::from_utf8(raw) else { continue };
        if text.contains(from) {
            std::fs::write(&path, text.replace(from, to)).expect("fill in the project path");
        }
    }
}

/// The page and the file's Markdown, with the parts every platform spells differently normalized.
fn normalize(text: &str, project: &Path) -> String {
    text.replace("{{PROJECT}}", &project.to_string_lossy())
        .replace("{{NOW}}", NOW_TEXT)
        .replace("session\\images", "session/images")
        .replace('\\', "/")
}

fn expected(case: &str, name: &str, project: &Path) -> String {
    let raw = std::fs::read_to_string(fixtures().join(case).join(name)).expect("read the expected artifact");
    // The fixtures are upstream artifacts written in Python text mode, which spells newlines CRLF on Windows; the
    // port writes the bytes its own writers emit (LF). Compare the text, not the platform's newline spelling.
    let text = raw.replace("\r\n", "\n");
    normalize(&text, project)
}

/// The first difference between two strings, as a readable position and window.
fn first_difference(actual: &str, expected: &str) -> String {
    let left: Vec<char> = actual.chars().collect();
    let right: Vec<char> = expected.chars().collect();
    let at = left
        .iter()
        .zip(right.iter())
        .position(|(a, b)| a != b)
        .unwrap_or(left.len().min(right.len()));
    let window = |chars: &[char]| -> String {
        let start = at.saturating_sub(60);
        let end = (at + 60).min(chars.len());
        chars[start..end].iter().collect()
    };
    format!(
        "first difference at character {at} (actual {} chars, expected {} chars)\n  actual:   …{}…\n  expected: …{}…",
        left.len(),
        right.len(),
        window(&left),
        window(&right)
    )
}

// -------------------------------------------------------------------------------------------------------------------
// The two documents, byte for byte, for every fixture.

#[test]
fn markdown_export_matches_upstream_for_every_fixture() {
    for case in CASES {
        let copy = Copy::new(&format!("md-{case}"), case, "session");
        let (body, name) = export::render_at(&copy.session(), "md", NOW).expect("render the Markdown");
        let actual = normalize(&body, &copy.project());
        let want = expected(case, "expected.md", &copy.project());
        assert_eq!(
            actual,
            want,
            "Markdown for `{case}` differs: {}",
            first_difference(&actual, &want)
        );
        let names: Value = serde_json::from_str(
            &std::fs::read_to_string(fixtures().join(case).join("expected-name.json")).expect("read the names"),
        )
        .expect("parse the names");
        assert_eq!(
            name, names["names"]["md"]["filename"],
            "the filename `render` returns for `{case}`"
        );
    }
}

#[test]
fn html_export_matches_upstream_for_every_fixture() {
    for case in CASES {
        let copy = Copy::new(&format!("html-{case}"), case, "session");
        let (body, _) = export::render_at(&copy.session(), "html", NOW).expect("render the HTML");
        let actual = normalize(&body, &copy.project());
        let want = expected(case, "expected.html", &copy.project());
        assert_eq!(
            actual,
            want,
            "HTML for `{case}` differs: {}",
            first_difference(&actual, &want)
        );
    }
}

#[test]
fn the_stylesheet_is_the_upstream_stylesheet() {
    let want = expected("basic", "expected.html", Path::new("/unused"));
    let start = want.find("<style>").expect("the style element") + "<style>".len();
    let end = want.find("</style>").expect("the style close tag");
    assert_eq!(
        export::css(),
        &want[start..end],
        "the stylesheet drifted from `export.CSS`"
    );
}

// -------------------------------------------------------------------------------------------------------------------
// The file name: `freehand-{title}.{md|html}`, an ASCII fallback, and the `filename*` spelling.

#[test]
fn file_names_match_the_handler_for_every_fixture() {
    for case in CASES {
        let copy = Copy::new(&format!("name-{case}"), case, "session");
        let raw = std::fs::read_to_string(fixtures().join(case).join("expected-name.json")).expect("read the names");
        let want: Value = serde_json::from_str(&raw).expect("parse the names");
        assert_eq!(want["version"], export::VERSION);
        for format in ["md", "html"] {
            let row = &want["names"][format];
            assert_eq!(
                export::filename(&copy.session(), format),
                row["filename"],
                "filename for `{case}` {format}"
            );
            assert_eq!(
                export::filename_ascii(&copy.session(), format),
                row["ascii"],
                "ASCII filename for `{case}` {format}"
            );
            assert_eq!(
                export::content_disposition(&copy.session(), format),
                row["disposition"],
                "Content-Disposition for `{case}` {format}"
            );
        }
    }
}

#[test]
fn file_names_follow_the_slug_rules() {
    let raw = std::fs::read_to_string(fixtures().join("expected-names.json")).expect("read the name cases");
    let want: Value = serde_json::from_str(&raw).expect("parse the name cases");
    for case in want["cases"].as_array().expect("the name cases") {
        let dir_name = case["dir"].as_str().expect("a directory name");
        let copy = Copy::new("slug", "empty", dir_name);
        let session = copy.project().join(dir_name);
        // The fixture's own `session.json` is replaced by the case's title, so this is the same read `info()` does.
        std::fs::write(
            session.join("session.json"),
            format!(
                "{{\"id\":\"x\",\"cwd\":{},\"created\":\"2025-01-01T00:00:00+0000\",\"title\":{}}}\n",
                Value::String(copy.project().to_string_lossy().into_owned()),
                Value::String(case["title"].as_str().unwrap_or_default().to_string())
            ),
        )
        .expect("write the case session");
        for format in ["md", "html"] {
            let row = &case[format];
            assert_eq!(
                export::filename(&session, format),
                row["filename"],
                "filename for {:?}",
                case["title"]
            );
            assert_eq!(
                export::filename_ascii(&session, format),
                row["ascii"],
                "ASCII filename for {:?}",
                case["title"]
            );
            assert_eq!(
                export::content_disposition(&session, format),
                row["disposition"],
                "Content-Disposition for {:?}",
                case["title"]
            );
        }
    }
}

#[test]
fn a_long_title_is_cut_at_eighty_characters_before_the_dashes_are_trimmed() {
    let copy = Copy::new("long", "long-title", "session");
    let name = export::filename(&copy.session(), "md");
    let title = name
        .strip_prefix("freehand-")
        .and_then(|rest| rest.strip_suffix(".md"))
        .expect("the freehand- prefix and the .md suffix");
    assert_eq!(
        title.chars().count(),
        80,
        "the slug is cut at 80 characters, not 80 bytes"
    );
}

#[test]
fn a_missing_session_is_refused_instead_of_exported() {
    let missing = std::env::temp_dir().join("fh-export-does-not-exist").join("session");
    let error = export::render_at(&missing, "md", NOW).expect_err("a folder that is not there is refused");
    assert!(matches!(error, freehand_workbench::ExtrasError::NotFound(_)));
    assert!(error.to_string().contains("no session at"));
}

#[test]
fn quote_percent_encodes_like_urllib() {
    assert_eq!(export::quote("freehand-a b.md"), "freehand-a%20b.md");
    assert_eq!(export::quote("中文.md"), "%E4%B8%AD%E6%96%87.md");
    assert_eq!(export::quote("_.-~"), "_.-~");
    assert_eq!(export::quote("a/b"), "a%2Fb");
}

// -------------------------------------------------------------------------------------------------------------------
// The pieces underneath, pinned where the fixture files cannot show the input.

#[test]
fn markdown_rendering_matches_markdown_it() {
    let raw = std::fs::read_to_string(fixtures().join("expected-markdown.json")).expect("read the Markdown cases");
    let cases: Value = serde_json::from_str(&raw).expect("parse the Markdown cases");
    for case in cases.as_array().expect("the Markdown cases") {
        let source = case["source"].as_str().expect("a source");
        let want = case["html"].as_str().expect("the rendered HTML");
        assert_eq!(
            export::markdown_to_html(source),
            want,
            "markdown_it(commonmark) differs for {source:?}"
        );
    }
}

#[test]
fn tool_arguments_follow_the_three_step_fallback() {
    let raw = std::fs::read_to_string(fixtures().join("expected-args.json")).expect("read the argument cases");
    let cases: Value = serde_json::from_str(&raw).expect("parse the argument cases");
    for case in cases.as_array().expect("the argument cases") {
        let known = match &case["known"] {
            Value::Object(map) => map.clone(),
            _ => serde_json::Map::new(),
        };
        let found = export::tool_args(case["raw"].as_str().expect("a raw argument"), &known);
        assert_eq!(
            Value::Object(found),
            case["args"],
            "the argument fallback differs for {}",
            case["raw"]
        );
    }
}

#[test]
fn a_rewind_takes_back_the_entries_after_its_user_message() {
    let raw = std::fs::read_to_string(fixtures().join("expected-timeline.json")).expect("read the timeline cases");
    let cases: Value = serde_json::from_str(&raw).expect("parse the timeline cases");
    for case in cases.as_array().expect("the timeline cases") {
        let copy = Copy::new("timeline", "empty", "session");
        let journal = case["journal"].as_str().expect("a journal");
        std::fs::create_dir_all(copy.session().join("log")).expect("create the log folder");
        std::fs::write(copy.session().join("log").join("journal.jsonl"), journal).expect("write the journal");
        let entries = export::timeline(&copy.session());
        let kinds: Vec<String> = entries.iter().map(kind_name).collect();
        let want: Vec<&str> = case["kinds"]
            .as_array()
            .expect("the kinds")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(kinds, want, "the fold differs for {}", case["label"]);
    }
}

fn kind_name(entry: &export::TimelineEntry) -> String {
    match entry {
        export::TimelineEntry::User { .. } => "user",
        export::TimelineEntry::Shared { .. } => "shared",
        export::TimelineEntry::Assistant { .. } => "assistant",
        export::TimelineEntry::Reasoning { .. } => "reasoning",
        export::TimelineEntry::Tool { kind, .. } => return kind.clone(),
        export::TimelineEntry::Finish { .. } => "finish",
        export::TimelineEntry::Edit { .. } => "edit",
        export::TimelineEntry::Compaction { .. } => "compaction",
        export::TimelineEntry::Interrupt { .. } => "interrupt",
        export::TimelineEntry::Changes { .. } => "changes",
        export::TimelineEntry::Refusal { .. } => "refusal",
        export::TimelineEntry::TurnResume { .. } => "turn_resume",
        export::TimelineEntry::TurnEnd { .. } => "turn_end",
        export::TimelineEntry::Step { .. } => "step",
    }
    .to_string()
}

#[test]
fn an_empty_session_still_returns_a_document_and_a_name() {
    let copy = Copy::new("empty-check", "empty", "session");
    let (body, name) = export::render_at(&copy.session(), "html", NOW).expect("render the empty session");
    // `export.export_html` (0.2.0): the counts are one line of the header, so a session with no `meta.json` simply
    // has no second line — the chips' always-written `<div class="stats"></div>` wrapper is gone.
    assert!(
        !body.contains("class=\"stats\""),
        "no stats line when `meta.json` is absent"
    );
    assert!(!body.contains("<div class=\"entry\""), "no entries in an empty journal");
    assert!(
        body.contains("<footer>Exported from Freehand"),
        "the footer is always there"
    );
    assert_eq!(name, "freehand-session.html");
    let (markdown, _) = export::render_at(&copy.session(), "md", NOW).expect("render the empty Markdown");
    assert!(!markdown.contains("---"), "no statistics footnote without meta");
    assert!(markdown.starts_with("# session\n\nFreehand session `session` · "));
}

#[test]
fn bash_output_falls_back_to_dropping_the_first_line() {
    let copy = Copy::new("bash", "basic", "session");
    let mut args = serde_json::Map::new();
    args.insert("command".to_string(), Value::String("echo hello".to_string()));
    let mut result = serde_json::Map::new();
    result.insert(
        "output".to_string(),
        Value::String(
            copy.session()
                .join("log")
                .join("bash-1.txt")
                .to_string_lossy()
                .into_owned(),
        ),
    );
    // `$ ls -la\n...` does not start with `$ echo hello\n`, so the first line goes, as `export.bash_output` says.
    assert_eq!(export::bash_output(&args, Some(&result)), "total 8\ndrwxr-xr-x  src\n");
    let missing = serde_json::Map::new();
    assert_eq!(export::bash_output(&args, Some(&missing)), "");
}

#[test]
fn only_an_image_with_a_known_signature_becomes_a_data_uri() {
    let copy = Copy::new("image", "basic", "session");
    let png = copy.session().join("images").join("0001.png");
    assert!(export::image_tag(&png).starts_with("<img class=\"att\" alt=\"0001.png\" src=\"data:image/png;base64,"));
    assert_eq!(
        export::image_tag(&copy.session().join("images").join("missing.png")),
        ""
    );
}

#[test]
fn notes_and_formatting_helpers_answer_like_the_terminal() {
    assert_eq!(export::kfmt(48_200.0), "48.2K");
    assert_eq!(export::kfmt(9_600.0), "9.6K");
    assert_eq!(export::kfmt(999.0), "999");
    assert_eq!(export::kfmt(1_500_000.0), "1.5M");
    let viewed = serde_json::json!([{"w": 1400, "h": 954}, {"kb": 12}]);
    assert_eq!(export::viewed_note(&viewed), "2 images · 1400×954, 12 KB");
    assert_eq!(
        export::viewed_note(&serde_json::json!([{"w": 1, "h": 2}])),
        "1 image · 1×2"
    );
    assert_eq!(
        export::edit_note(
            Some(&serde_json::json!(48200)),
            Some(&serde_json::json!(9600)),
            Some(&serde_json::json!(100)),
            Some(&serde_json::json!(5)),
            Some(&serde_json::json!(2)),
            Some(&serde_json::json!(1)),
        ),
        "48.2K → ≈9.6K tokens (-80%) · -1 image"
    );
    assert_eq!(export::thousands(1_234_567), "1,234,567");
    assert_eq!(export::clip_title(&"x".repeat(100), 80), format!("{}…", "x".repeat(79)));
}

#[test]
fn a_link_with_a_script_scheme_is_plain_text_and_images_keep_only_safe_sources() {
    let html = export::markdown_to_html("[click](javascript:alert(1))");
    assert!(!html.contains("href="), "{html}");
    assert!(html.contains("click"), "the words stay: {html}");

    let html = export::markdown_to_html("![x](data:text/html;base64,PHNjcmlwdD4=)");
    assert!(!html.contains("src="), "{html}");
    assert!(html.contains('x'), "the alt text stays: {html}");

    for ok in ["https://example.com/x", "mailto:a@b.c", "#frag"] {
        let html = export::markdown_to_html(&format!("[x]({ok})"));
        assert!(html.contains("href="), "{ok}: {html}");
    }
    // `export._link` (0.2.0): a link to a file of the project leads nowhere from a page that was sent to someone,
    // so only its words are kept — a relative path is no longer clickable.
    for dropped in ["/docs/x", "notes/a.md", "./a.md", "file:///C:/notes/x.md"] {
        let html = export::markdown_to_html(&format!("[x]({dropped})"));
        assert!(!html.contains("href="), "{dropped} is not a link any more: {html}");
        assert!(html.contains("<p>x</p>"), "the words stay for {dropped}: {html}");
    }
    // A data image is how an attached picture is embedded; it must survive.
    let html = export::markdown_to_html("![x](data:image/png;base64,AA==)");
    assert!(html.contains("src=\"data:image/png"), "{html}");
}

#[test]
fn angle_bracket_autolinks_obey_the_same_scheme_allowlist_as_markdown_links() {
    for bad in [
        "<javascript:alert(1)>",
        "<JavaScript:alert(1)>",
        "<data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==>",
        "<vbscript:msgbox(1)>",
    ] {
        let html = export::markdown_to_html(bad);
        assert!(!html.contains("href="), "{bad} produced a clickable link: {html}");
        assert!(!html.contains("<a "), "the escaped text must stay plain text: {html}");
    }
    let html = export::markdown_to_html("<https://example.com/a?b=1&c=2>");
    assert!(
        html.contains("href=\"https://example.com/a?b=1&amp;c=2\""),
        "a normal autolink still works: {html}"
    );
    let html = export::markdown_to_html("<user@example.com>");
    assert!(html.contains("href=\"mailto:user@example.com\""), "{html}");
}

#[test]
fn explicit_file_links_reject_host_and_unc_forms() {
    for target in [
        "file://attacker/share/x",
        "file:////attacker/share/x",
        "file://localhost/C:/x",
        // `export._link` (0.2.0): every `file:` link is dropped, host or not — a local file the reader does not
        // have leads nowhere from a page that was sent to them.
        "file:///C:/notes/x.md",
        "file:/tmp/x.md",
    ] {
        let html = export::markdown_to_html(&format!("[x]({target})"));
        assert!(!html.contains("href="), "{target} must not become a link: {html}");
    }
}

/// `export.store_image`: the next image number is one past the highest stem, and an existing file is never
/// overwritten. Counting directory entries (the old behaviour) re-used a number as soon as an earlier image was
/// deleted, and two racing uploads both took `count + 1`.
#[test]
fn a_new_image_never_overwrites_an_existing_one() {
    let dir = std::env::temp_dir().join(format!(
        "freehand-store-image-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let session = dir.join("session");
    let images = session.join("images");
    std::fs::create_dir_all(&images).unwrap();

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfirst";
    let one = export::store_image(&session, PNG).unwrap();
    assert_eq!(one.file_name().unwrap(), "0001.png");
    let two = export::store_image(&session, PNG).unwrap();
    assert_eq!(two.file_name().unwrap(), "0002.png");

    // Delete the first image: the next number must still be 0003, not 0002 again.
    std::fs::remove_file(&one).unwrap();
    let three = export::store_image(&session, PNG).unwrap();
    assert_eq!(three.file_name().unwrap(), "0003.png");
    assert_eq!(std::fs::read(&two).unwrap(), PNG, "0002 was overwritten");

    // A non-numeric stem is not part of the count.
    std::fs::write(images.join("notes.txt"), b"x").unwrap();
    let four = export::store_image(&session, PNG).unwrap();
    assert_eq!(four.file_name().unwrap(), "0004.png");

    let _ = std::fs::remove_dir_all(&dir);
}

fn journal_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "freehand-journal-{}-{}-{tag}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("log")).unwrap();
    dir
}

fn append_events(dir: &Path, lines: &[String]) {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log").join("journal.jsonl"))
        .unwrap();
    for line in lines {
        file.write_all(line.as_bytes()).unwrap();
        file.write_all(b"\n").unwrap();
    }
}

fn timeline_user_count(dir: &Path) -> usize {
    export::timeline(dir)
        .iter()
        .filter(|entry| matches!(entry, export::TimelineEntry::User { queued: false, .. }))
        .count()
}

#[test]
fn asked_count_matches_the_timeline_across_journal_edges() {
    let dir = journal_dir("edges");
    let events = [
        json!({"kind": "user", "text": "one", "ts": 1}),
        json!({"kind": "user", "text": "typed while working", "queued": true, "ts": 2}),
        json!({"kind": "user", "text": "[harness] shared", "context_only": true, "ts": 3}),
        json!({"kind": "assistant", "text": "answer", "ts": 4}),
        json!({"kind": "tool_call", "tool": "bash", "args": json!({"command": "true"}).to_string()}),
        json!({"kind": "tool_result", "tool": "bash", "exit_code": 0}),
        json!({"kind": "reasoning", "text": "thinking"}),
        json!({"kind": "transcript_edit", "when": "between turns", "items_before": 4, "items_after": 2}),
        json!({"kind": "user", "text": "two", "ts": 5}),
        json!({"kind": "user", "text": "three", "ts": 6}),
        json!({"kind": "rewind", "users": 1}),
        json!({"kind": "user", "text": "replacement", "ts": 7}),
        json!({"kind": "rewind", "users": 50}),
        json!({"kind": "rewind", "users": 0}),
        json!({"kind": "user", "text": "four", "ts": 8}),
        json!({"kind": "user", "text": "queued after", "queued": true, "ts": 9}),
    ];
    let lines: Vec<String> = events
        .iter()
        .map(|event| serde_json::to_string(event).unwrap())
        .collect();
    append_events(&dir, &lines);
    assert_eq!(export::asked_count(&dir), 1);
    assert_eq!(export::asked_count(&dir), timeline_user_count(&dir));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn asked_count_matches_the_timeline_for_missing_empty_and_malformed_journals() {
    let missing = std::env::temp_dir().join(format!(
        "freehand-journal-missing-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    assert_eq!(export::asked_count(&missing), 0);
    assert_eq!(timeline_user_count(&missing), 0);
    let empty = journal_dir("empty");
    std::fs::write(empty.join("log/journal.jsonl"), "").unwrap();
    assert_eq!(export::asked_count(&empty), 0);
    assert_eq!(timeline_user_count(&empty), 0);
    let dir = journal_dir("malformed");
    let cut_off = serde_json::to_string(&json!({"kind": "user", "text": "cut off"})).unwrap();
    let cut_off = cut_off[..cut_off.len() - 1].to_string();
    append_events(
        &dir,
        &[
            String::new(),
            "not json".to_string(),
            cut_off,
            json!({"kind": "unknown"}).to_string(),
            json!({"no_kind": true}).to_string(),
            json!({"kind": "user", "text": "first"}).to_string(),
            json!({"kind": "rewind", "users": null}).to_string(),
            r#"{"text": "odd order", "kind": "user"}"#.to_string(),
            r#"{"kind":"user","text":"compact"}"#.to_string(),
        ],
    );
    assert_eq!(export::asked_count(&dir), 2);
    assert_eq!(export::asked_count(&dir), timeline_user_count(&dir));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&empty);
}

#[test]
fn journal_reads_raw_bytes_lines_and_keeps_unicode_line_separators_inside_a_record() {
    let dir = journal_dir("bytes");
    let path = dir.join("log/journal.jsonl");
    // U+2028 is a Python `str.splitlines` separator but not a binary readline separator; a message carrying one
    // must stay a single JSONL record.
    let raw = "{\"kind\":\"user\",\"text\":\"line\u{2028}one\"}\r\n{\"kind\":\"assistant\",\"text\":\"ok\"}\n";
    std::fs::write(&path, raw.as_bytes()).unwrap();
    let events = export::journal(&dir);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0]["text"], json!("line\u{2028}one"));
    assert_eq!(export::asked_count(&dir), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timeline_with_respects_first_for_rewinds_and_updates_events() {
    let dir = journal_dir("timeline-first");
    let events = [
        json!({"kind": "user", "text": "zero", "ts": 0}),
        json!({"kind": "assistant", "text": "a0", "ts": 1}),
        json!({"kind": "user", "text": "one", "ts": 2}),
        json!({"kind": "rewind", "users": 1}),
        json!({"kind": "user", "text": "replacement", "ts": 3}),
    ];
    // Starting at turn 1, users=1 rewinds before the slice's first turn, dropping "one".
    let slice = &events[2..];
    let entries = export::timeline_with(&dir, slice, 1);
    let texts: Vec<(&str, String)> = entries
        .iter()
        .map(|entry| match entry {
            export::TimelineEntry::User { text, .. } => ("user", text.clone()),
            export::TimelineEntry::Assistant { text, .. } => ("assistant", text.clone()),
            _ => ("other", String::new()),
        })
        .collect();
    assert_eq!(
        texts,
        vec![("user", "replacement".to_string())],
        "the first user was rewound out of the slice"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
