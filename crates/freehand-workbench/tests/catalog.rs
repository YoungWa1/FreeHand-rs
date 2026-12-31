//! The catalogue cache: `$FREEHAND_HOME/models.json`, the sync that fills it, and the fallback that keeps a fresh
//! install from having nothing to show.
//!
//! The fixtures come from the source itself: `models.dev.catalog.json` is a real `models.dev/api.json` response cut
//! to three providers, and `models.json` is what `session.sync_catalog()` wrote from it (run once with the Python
//! checkout). The sync tests therefore compare against Python's own output, not against a hand-written expectation.
//!
//! No test reaches the network: [`FakeCatalog`] is a thread and a `TcpListener` on `127.0.0.1:0`.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_workbench::catalog;

// ----------------------------------------------------------------------------------------------------------------------
// A catalogue server on a port the OS picks

struct FakeCatalog {
    port: u16,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeCatalog {
    fn start(status: u16, body: String) -> FakeCatalog {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let port = listener.local_addr().expect("local addr").port();
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let counter = Arc::clone(&requests);
        let flag = Arc::clone(&stop);
        // A blocking accept, woken at drop by a connection to ourselves: a polling loop made these tests flaky
        // when the whole workspace ran at once.
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                serve(stream, status, &body);
            }
        });
        FakeCatalog {
            port,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/api.json", self.port)
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

fn serve(mut stream: TcpStream, status: u16, body: &str) {
    // Read the request headers before answering; closing on a half-read request is what turns a local test into a
    // reset connection under load.
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            if status == 200 { "OK" } else { "Error" },
            body.len()
        )
        .as_bytes(),
    );
    let _ = stream.flush();
}

impl Drop for FakeCatalog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A fresh `$FREEHAND_HOME` per test

struct Home {
    path: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("freehand-catalog-{name}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).expect("home");
        Home { path }
    }

    fn models_json(&self) -> PathBuf {
        self.path.join("models.json")
    }

    fn write_models(&self, text: &[u8]) {
        fs::write(self.models_json(), text).expect("models.json");
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn fixture_catalog() -> String {
    fs::read_to_string(fixtures().join("models.dev.catalog.json")).expect("catalog fixture")
}

fn fixture_models() -> Vec<u8> {
    fs::read(fixtures().join("models.json")).expect("models fixture")
}

fn settings(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn without_timestamps(value: &Value) -> Value {
    let mut object = value.as_object().cloned().unwrap_or_default();
    object.remove("fetched");
    object.remove("catalog_synced");
    Value::Object(object)
}

/// The file with its two timestamp lines removed, for a byte-for-byte comparison of everything else (the two writers
/// call `time.time()` separately, so only those values differ).
fn without_timestamp_lines(text: &str) -> String {
    text.lines()
        .filter(|line| !line.starts_with(" \"fetched\":") && !line.starts_with(" \"catalog_synced\":"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ----------------------------------------------------------------------------------------------------------------------
// The cache

#[test]
fn a_cached_catalogue_is_read_without_any_request() {
    let home = Home::new("cache-hit");
    home.write_models(&fixture_models());
    let server = FakeCatalog::start(200, fixture_catalog());

    let slugs = catalog::ensure_slugs(&home.path, &settings(json!({ "model_catalog_url": server.url() })));

    assert_eq!(slugs.len(), 16, "{slugs:?}");
    assert!(slugs.contains(&"gpt-5".to_string()));
    assert_eq!(server.requests(), 0, "a cache hit must not reach the network");
}

#[test]
fn cached_slugs_are_the_keys_of_the_models_object() {
    let home = Home::new("cache-keys");
    home.write_models(br#"{"fetched":1.0,"models":{"b":{},"a":{},"c":{}}}"#);
    assert_eq!(catalog::cached_slugs(&home.path), vec!["a", "b", "c"]);
}

#[test]
fn a_missing_or_broken_cache_reads_as_empty() {
    let home = Home::new("cache-broken");
    assert!(catalog::cached_slugs(&home.path).is_empty());
    home.write_models(b"not json");
    assert!(catalog::cached_slugs(&home.path).is_empty());
    home.write_models(br#"{"models":[1,2]}"#);
    assert!(catalog::cached_slugs(&home.path).is_empty());
}

// ----------------------------------------------------------------------------------------------------------------------
// The sync, against Python's own output

#[test]
fn sync_writes_the_byte_structure_python_writes() {
    let home = Home::new("sync-shape");
    let server = FakeCatalog::start(200, fixture_catalog());

    let count = catalog::sync_from(&home.path, &server.url()).expect("sync");
    assert_eq!(
        count, 16,
        "six openai + six anthropic + four deepseek, the count `sync_catalog` returns"
    );

    let written = fs::read_to_string(home.models_json()).expect("models.json");
    let parsed: Value = serde_json::from_str(&written).expect("valid JSON");
    let expected: Value = serde_json::from_slice(&fixture_models()).expect("fixture JSON");

    assert_eq!(
        without_timestamps(&parsed),
        without_timestamps(&expected),
        "same keys, nesting and values"
    );
    // Byte-for-byte against what the Python writer produced, timestamps aside: order, indentation, array layout and
    // Python's float spelling are all part of the shared file format.
    assert_eq!(
        without_timestamp_lines(&written),
        without_timestamp_lines(&fs::read_to_string(fixtures().join("models.json")).expect("fixture text")),
        "the sync writer drifted from `session.sync_catalog`"
    );
    // `_atomic_write_json`: indent=1, UTF-8 as-is, a trailing newline.
    assert!(written.starts_with("{\n \"fetched\": "), "{written}");
    assert!(written.contains("\n \"catalog_synced\": "));
    assert!(written.ends_with("}\n"), "{written}");
    // Field order: `modelmetadata.clean`'s capability order, then display_name/pricing (Python's own writer), and
    // Python's float spelling.
    assert!(
        written.contains(
            "\n  \"gpt-4o-mini\": {\n   \"context_window\": 128000,\n   \"max_output_tokens\": 16384,\n   \
             \"input_modalities\": [\n    \"image\",\n    \"pdf\",\n    \"text\"\n   ],\n   \"reasoning\": false,\n   \
             \"display_name\": \"GPT-4o mini\",\n"
        ),
        "{written}"
    );
    assert!(
        written.contains("\"input\": 1.5e-07"),
        "Python writes e-07, not e-7: {written}"
    );
    assert!(written.contains("\"cached_input\": 7.5e-08"), "{written}");
    // The 0.1.3 top-level `efforts` key, from `modelmetadata.build_efforts`.
    assert!(written.contains("\n \"efforts\": {\n  \"anthropic\": {\n"), "{written}");
    assert!(
        written.contains("\n  \"openai\": {\n   \"gpt-5\": \"low medium high\",\n"),
        "{written}"
    );
    assert!(
        !written.contains(".tmp"),
        "the temporary file is renamed, not left behind"
    );
}

#[test]
fn sync_writes_per_service_effort_levels_into_the_cache() {
    let home = Home::new("sync-efforts");
    let server = FakeCatalog::start(200, fixture_catalog());
    catalog::sync_from(&home.path, &server.url()).expect("sync");

    let parsed: Value = serde_json::from_str(&fs::read_to_string(home.models_json()).unwrap()).expect("JSON");
    let efforts = parsed["efforts"].as_object().expect("efforts object");
    assert_eq!(
        efforts["openai"]["gpt-5"],
        json!("low medium high"),
        "the levels the fixture catalogue publishes for gpt-5"
    );
    assert_eq!(efforts["anthropic"]["claude-haiku-4-5"], json!("none high"));
    assert_eq!(
        efforts["api.deepseek.com"]["deepseek-v4-pro"],
        json!("none low high max")
    );
}

#[test]
fn a_catalogue_without_efforts_keeps_what_an_earlier_sync_learned() {
    let home = Home::new("sync-efforts-keep");
    home.write_models(br#"{"fetched":5.0,"models":{"kept":{}},"efforts":{"openai":{"gpt-5":"low high"}}}"#);
    // A catalogue with one priced model but no `reasoning_options`: `build_efforts` is empty.
    let server = FakeCatalog::start(
        200,
        json!({"vendor": {"models": {"plain": {"name": "Plain", "cost": {"input": 1, "output": 2}}}}}).to_string(),
    );
    catalog::sync_from(&home.path, &server.url()).expect("sync");

    let parsed: Value = serde_json::from_str(&fs::read_to_string(home.models_json()).unwrap()).expect("JSON");
    assert_eq!(
        parsed["efforts"],
        json!({"openai": {"gpt-5": "low high"}}),
        "old efforts survive"
    );
}

#[test]
fn sync_keeps_entries_it_does_not_interpret_and_lets_the_catalogue_win() {
    let home = Home::new("sync-merge");
    home.write_models(
        br#"{"fetched":5.0,"models":{"gpt-5":{"display_name":"kept","visibility":"list",
             "input_modalities":["text"],"pricing":{"input":1.0,"cached_input":2.0,"cache_write":3.0,"output":4.0}}}}"#,
    );
    let server = FakeCatalog::start(200, fixture_catalog());
    catalog::sync_from(&home.path, &server.url()).expect("sync");

    let parsed: Value = serde_json::from_str(&fs::read_to_string(home.models_json()).unwrap()).expect("JSON");
    let entry = &parsed["models"]["gpt-5"];
    // The catalogue's own name and capabilities win (`{**prev, **entry}`), but the fields it does not carry survive.
    assert_eq!(entry["display_name"], "GPT-5");
    assert_eq!(entry["visibility"], "list");
    assert_eq!(entry["input_modalities"], json!(["image", "text"]));
    assert_eq!(entry["context_window"], 400_000);
    assert_eq!(entry["max_output_tokens"], 128_000);
    assert_eq!(entry["reasoning"], true);
}

#[test]
fn sync_counts_entries_the_way_the_source_does() {
    let home = Home::new("sync-count");
    // `a/b` is stored twice (`a/b` and `b`), `plain` once, and a model with nothing usable is skipped.
    let catalog_json = json!({
        "vendor": { "models": {
            "a/b": { "name": "Bee", "limit": { "context": 1000 } },
            "plain": { "name": "Plain" },
            "nothing": { "name": "" },
        }},
        "no-models": { "id": "x" },
    });
    let server = FakeCatalog::start(200, catalog_json.to_string());

    let count = catalog::sync_from(&home.path, &server.url()).expect("sync");
    assert_eq!(count, 3, "`a/b`, `b` and `plain`; `nothing` contributes no entry");
    assert_eq!(catalog::cached_slugs(&home.path), vec!["a/b", "b", "plain"]);
}

#[test]
fn a_catalogue_with_no_usable_entries_writes_nothing() {
    let home = Home::new("sync-empty");
    let server = FakeCatalog::start(200, json!({ "vendor": { "models": { "x": {} } } }).to_string());

    assert_eq!(catalog::sync_from(&home.path, &server.url()).expect("sync"), 0);
    assert!(
        !home.models_json().exists(),
        "a zero-entry sync must not create a cache"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// Failure and fallback

#[test]
fn a_failed_sync_falls_back_to_the_price_table() {
    let home = Home::new("sync-fails");
    let server = FakeCatalog::start(500, "{}".to_string());

    let slugs = catalog::ensure_slugs(&home.path, &settings(json!({ "model_catalog_url": server.url() })));
    assert_eq!(
        slugs,
        catalog::fallback_slugs(),
        "the price-table names, in their order"
    );
    assert!(!slugs.is_empty());
    assert!(!home.models_json().exists(), "a failed sync leaves no cache");
    assert_eq!(server.requests(), 1);
}

#[test]
fn an_unreachable_catalogue_falls_back_too() {
    let home = Home::new("sync-unreachable");
    // Port 1 is never a catalogue server. A port taken with `bind("127.0.0.1:0")` and dropped again is reused by
    // another test's `FakeCatalog` under the parallel full run: the request then reached that server, this test
    // synced its fixture (16 slugs) instead of falling back, and the other test counted a second request
    // (2026-12-18 review Z8).
    let url = "http://127.0.0.1:1/api.json".to_string();

    let slugs = catalog::ensure_slugs(&home.path, &settings(json!({ "model_catalog_url": url })));
    assert_eq!(slugs, catalog::fallback_slugs());
}

#[test]
fn an_empty_or_null_catalogue_url_disables_the_sync() {
    let home = Home::new("sync-disabled");
    let server = FakeCatalog::start(200, fixture_catalog());
    // The server is up and would answer; the setting is what stops the request.
    for value in [json!({ "model_catalog_url": "" }), json!({ "model_catalog_url": null })] {
        let slugs = catalog::ensure_slugs(&home.path, &settings(value));
        assert_eq!(slugs, catalog::fallback_slugs());
    }
    assert_eq!(server.requests(), 0, "a disabled sync never reaches the network");
}

#[test]
fn the_catalogue_url_comes_from_the_settings_or_the_default() {
    assert_eq!(
        catalog::catalog_url(&settings(json!({}))),
        Some(catalog::DEFAULT_CATALOG_URL.to_string())
    );
    assert_eq!(
        catalog::catalog_url(&settings(json!({ "model_catalog_url": "http://x/api.json" }))),
        Some("http://x/api.json".to_string())
    );
    assert_eq!(
        catalog::catalog_url(&settings(json!({ "model_catalog_url": "" }))),
        None
    );
    assert_eq!(
        catalog::catalog_url(&settings(json!({ "model_catalog_url": null }))),
        None
    );
}

#[test]
fn a_failed_sync_backs_off_instead_of_asking_again() {
    let home = Home::new("sync-backoff");
    let server = FakeCatalog::start(500, "{}".to_string());
    let settings = settings(json!({ "model_catalog_url": server.url() }));

    assert_eq!(catalog::ensure_slugs(&home.path, &settings), catalog::fallback_slugs());
    assert_eq!(server.requests(), 1);
    // Second and third requests within the backoff window see the attempt timestamp and skip the fetch.
    for _ in 0..3 {
        assert_eq!(catalog::ensure_slugs(&home.path, &settings), catalog::fallback_slugs());
    }
    assert_eq!(
        server.requests(),
        1,
        "requests inside SYNC_BACKOFF must not reach the server"
    );
}

#[test]
fn concurrent_requests_sync_once() {
    let home = Home::new("sync-concurrent");
    let server = FakeCatalog::start(200, fixture_catalog());
    let settings = Arc::new(settings(json!({ "model_catalog_url": server.url() })));

    let mut handles = Vec::new();
    for _ in 0..4 {
        let path = home.path.clone();
        let settings = Arc::clone(&settings);
        handles.push(thread::spawn(move || catalog::ensure_slugs(&path, &settings)));
    }
    let results: Vec<Vec<String>> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();

    assert_eq!(server.requests(), 1, "four concurrent callers, one fetch");
    for slugs in &results {
        assert_eq!(slugs.len(), 16, "{slugs:?}");
    }
}

#[test]
fn a_successful_sync_leaves_only_the_cache_file() {
    let home = Home::new("sync-atomic");
    let server = FakeCatalog::start(200, fixture_catalog());
    catalog::sync_from(&home.path, &server.url()).expect("sync");

    let names: Vec<String> = fs::read_dir(&home.path)
        .expect("home directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name != ".cache")
        .collect();
    assert_eq!(
        names,
        vec!["models.json".to_string()],
        "no temporary files survive the rename"
    );
    // The cross-process lock lives under the home, never the shared temp directory.
    let lock_names: Vec<String> = fs::read_dir(home.path.join(".cache"))
        .expect("home cache directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        lock_names
            .iter()
            .any(|name| name.starts_with("models-") && name.ends_with(".lock")),
        "{lock_names:?}"
    );
}

#[test]
fn a_catalogue_larger_than_the_limit_is_refused_without_writing_a_cache() {
    let home = Home::new("too-large");
    let body = " ".repeat(16 * 1024 * 1024 + 16);
    let server = FakeCatalog::start(200, body);
    let error = catalog::sync_from(&home.path, &server.url()).expect_err("an oversized catalogue is refused");
    assert!(error.contains("exceeded"), "{error}");
    assert!(!home.models_json().exists(), "a refused catalogue leaves no cache");
}

#[test]
fn the_fallback_is_derived_from_the_price_table() {
    let slugs = catalog::fallback_slugs();
    assert!(slugs.contains(&"gpt-6.1-sol".to_string()));
    assert!(slugs.contains(&"claude-opus-5-5".to_string()));
    let unique: std::collections::HashSet<&String> = slugs.iter().collect();
    assert_eq!(unique.len(), slugs.len(), "no duplicate ids");
}
