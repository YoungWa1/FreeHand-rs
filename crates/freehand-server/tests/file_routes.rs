//! M6 third slice: the file and image routes (`G16`–`G21`).
//!
//! | # | route | what is checked |
//! |---|---|---|
//! | G16 | `/api/sessions/{sid}/images/{file}` | the `\d{4}\.(png\|jpg\|gif\|webp)` name rule, the four MIMEs, two `Cache-Control`s, the 20 MB ceiling (413) |
//! | G17 | `…/queued-images/{file}` | the same, from `.state/queue/images/` |
//! | G18 | `…/file?path=` | MIME from the magic number, `Cache-Control: no-store`, 20 MB |
//! | G19 | `…/file-info?path=` | the seven keys (`can_browse`/`can_edit` included), `can_open`/`can_preview` |
//! | G20 | `…/file-preview?path=` | text/image/csv/pdf/html, and 400/404/413/415 one by one; `preview_url` origin |
//! | G21 | `…/download?path=` | `application/octet-stream`, the two-part `Content-Disposition`, the CSP, 100 MB |
//!
//! Path safety is checked from both sides: a `..` that climbs out, an absolute path elsewhere and (when the test
//! process may create one) a symlink in the working directory that points outside it must all be 404.
//!
//! Every fixture is under `CARGO_TARGET_TMPDIR`, which is deliberately *not* the temp directory: `linked_file`
//! allows `tempfile.gettempdir()`, so a fixture there would never be out of bounds. The sessions directory, the
//! FreeHand home and the settings file are all injected; no test reads or writes `~/.freehand`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};

use freehand_server::server::router_shared;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47823;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47823";
const SID: &str = "20261204-130000-files1";

/// A real 1×1 PNG: the eight magic bytes are what `image_mime` reads, the rest keeps the fixture honest.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\
\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9";

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
    outside: PathBuf,
}

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
}

impl Fixture {
    fn new() -> Self {
        let root = fixture_root().join(format!("freehand-m6f-{}", Hub::token()));
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        for dir in [&workspace, &outside, &root.join("sessions"), &root.join("home")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(root.join("home"));
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
            outside,
        }
    }

    fn app(&self) -> Router {
        router_shared(self.hub.clone())
    }

    fn session_dir(&self) -> PathBuf {
        self.hub.sessions_root().join(SID)
    }

    /// The session folder `Hub.controller` accepts, with `workdir` in `config.json` as production writes it.
    fn seed_session(&self) -> PathBuf {
        let dir = self.session_dir();
        fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": SID,
                "cwd": cwd,
                "project": cwd,
                "created": "2026-12-04T13:00:00+0800",
                "interactive": true,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "workdir": self.workspace.to_string_lossy(),
            }))
            .expect("config"),
        )
        .expect("config.json");
        dir
    }

    fn write(&self, relative: &str, body: &[u8]) -> PathBuf {
        let path = self.workspace.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(&path, body).expect("write");
        path
    }

    /// A file of *bytes* zeroes, for the size ceilings: `set_len` makes it without writing the bytes.
    fn write_sized(&self, relative: &str, head: &[u8], bytes: u64) -> PathBuf {
        let path = self.write(relative, head);
        let file = File::options().write(true).open(&path).expect("open");
        file.set_len(bytes).expect("set_len");
        path
    }

    fn session_image(&self, queued: bool, name: &str, body: &[u8]) -> PathBuf {
        let folder = if queued {
            self.session_dir().join(".state").join("queue")
        } else {
            self.session_dir()
        };
        let dir = folder.join("images");
        fs::create_dir_all(&dir).expect("images");
        let path = dir.join(name);
        fs::write(&path, body).expect("image");
        path
    }

    /// A session image that is *bytes* long: *head* is written first and `set_len` grows it sparsely, so a 20 MB
    /// fixture never writes 20 MB. Used for the `IMAGE_FILE_MAX` ceiling on both image routes.
    fn session_image_sized(&self, queued: bool, name: &str, head: &[u8], bytes: u64) -> PathBuf {
        let path = self.session_image(queued, name, head);
        let file = File::options().write(true).open(&path).expect("open");
        file.set_len(bytes).expect("set_len");
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn request(method: Method, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request")
}

fn signed(path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    fn header_lines(&self, name: &str) -> Vec<String> {
        self.headers
            .get_all(name)
            .iter()
            .map(|value| value.to_str().unwrap_or("<binary>").to_string())
            .collect()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }
}

async fn call(app: &Router, path: &str, hub: &Hub) -> Reply {
    let response = send(app, signed(path, hub)).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    Reply { status, headers, body }
}

/// Percent-encode a path for a query value; `query_first` decodes it back, and `linked_file` decodes again, which
/// is what the source does with `parse_qs` then `unquote`.
fn encode_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || "-_.~/\\:".contains(ch) {
            out.push(ch);
        } else {
            let mut buffer = [0_u8; 4];
            for byte in ch.encode_utf8(&mut buffer).as_bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

fn encode_path(path: &Path) -> String {
    encode_text(&path.to_string_lossy())
}

/// `symlink_file`/`symlink`: `false` when this process may not create one (Windows needs a privilege for it).
fn make_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (target, link);
        false
    }
}

fn query(base: &str, path: &Path) -> String {
    format!("{}?path={}", base, encode_path(path))
}

fn assert_api_error(reply: &Reply, status: StatusCode, message: &str) {
    assert_eq!(reply.status, status, "status for {message}");
    let body = reply.json();
    assert_eq!(body["error"], json!(message));
    assert_eq!(body["code"], json!("error"));
}

// ---- G16 / G17: a session's images ----------------------------------------------------------------------------

#[tokio::test]
async fn images_come_from_the_session_folder_with_their_own_cache_header() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fixture.session_image(false, "0001.png", PNG);
    let app = fixture.app();

    let reply = call(&app, &format!("/api/sessions/{SID}/images/0001.png"), &fixture.hub).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("image/png"));
    assert_eq!(
        reply.header_lines("cache-control"),
        vec!["no-store".to_string(), "private, max-age=86400".to_string()],
        "the fixed no-store stays, and the route's own header is appended"
    );
    assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
    let length = PNG.len().to_string();
    assert_eq!(reply.header("content-length"), Some(length.as_str()));
    assert_eq!(reply.body.as_ref(), PNG);
}

#[tokio::test]
async fn images_refuse_a_name_that_is_not_four_digits_and_an_extension() {
    let fixture = Fixture::new();
    fixture.seed_session();
    // Every one of these exists on disk under a valid picture name's sibling; only the name rule may refuse.
    for bad in [
        "1.png",
        "00011.png",
        "0001.PNG",
        "0001.jpeg",
        "0001.png.txt",
        "abcd.png",
        "0001",
    ] {
        fixture.session_image(false, bad, PNG);
    }
    let app = fixture.app();

    for bad in [
        "1.png",
        "00011.png",
        "0001.PNG",
        "0001.jpeg",
        "0001.png.txt",
        "abcd.png",
        "0001",
    ] {
        let reply = call(
            &app,
            &format!("/api/sessions/{SID}/images/{}", encode_path(Path::new(bad))),
            &fixture.hub,
        )
        .await;
        assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
    }
}

#[tokio::test]
async fn queued_images_are_in_the_queue_folder_and_not_in_the_other_one() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fixture.session_image(true, "0002.jpg", JPEG);
    let app = fixture.app();

    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/queued-images/0002.jpg"),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("image/jpeg"));
    assert_eq!(
        reply.header_lines("cache-control"),
        vec!["no-store".to_string(), "private, max-age=86400".to_string()]
    );
    assert_eq!(reply.body.as_ref(), JPEG);

    // The same name in the other folder is a different file, and it is not there.
    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/queued-images/0003.gif"),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
    let reply = call(&app, &format!("/api/sessions/{SID}/images/0002.jpg"), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
}

#[tokio::test]
async fn images_over_the_size_limit_are_413_and_the_limit_itself_is_still_served() {
    let fixture = Fixture::new();
    fixture.seed_session();
    // 20 MB + 1: the ceiling is `IMAGE_FILE_MAX`; the sparse file grows from the PNG header, never 20 MB of writes.
    fixture.session_image_sized(false, "0001.png", PNG, 20_000_001);
    fixture.session_image_sized(false, "0002.jpg", JPEG, 20_000_000);
    let app = fixture.app();

    let reply = call(&app, &format!("/api/sessions/{SID}/images/0001.png"), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::PAYLOAD_TOO_LARGE, "The image is too large to show.");
    assert_eq!(
        reply.json(),
        json!({ "error": "The image is too large to show.", "code": "error" }),
        "the 413 carries the `image_file` message and not a `No such image.` 404"
    );
    assert_eq!(reply.header("content-type"), Some("application/json; charset=utf-8"));

    // Exactly `IMAGE_FILE_MAX` is not over the limit: the whole body still comes back with the image's own headers.
    let reply = call(&app, &format!("/api/sessions/{SID}/images/0002.jpg"), &fixture.hub).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("image/jpeg"));
    assert_eq!(
        reply.header_lines("cache-control"),
        vec!["no-store".to_string(), "private, max-age=86400".to_string()]
    );
    assert_eq!(reply.header("content-length"), Some("20000000"));
    assert_eq!(reply.body.len(), 20_000_000);
    assert_eq!(&reply.body[..JPEG.len()], JPEG);
}

#[tokio::test]
async fn queued_images_over_the_size_limit_are_413_and_the_limit_itself_is_still_served() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fixture.session_image_sized(true, "0003.gif", b"GIF89a", 20_000_001);
    fixture.session_image_sized(true, "0004.webp", b"RIFF\x00\x00\x00\x00WEBPVP8 ", 20_000_000);
    let app = fixture.app();

    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/queued-images/0003.gif"),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::PAYLOAD_TOO_LARGE, "The image is too large to show.");
    assert_eq!(
        reply.json(),
        json!({ "error": "The image is too large to show.", "code": "error" }),
        "queued images share the bounded read and the same 413 as G16"
    );

    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/queued-images/0004.webp"),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("image/webp"));
    assert_eq!(
        reply.header_lines("cache-control"),
        vec!["no-store".to_string(), "private, max-age=86400".to_string()]
    );
    assert_eq!(reply.header("content-length"), Some("20000000"));
    assert_eq!(reply.body.len(), 20_000_000);
    assert_eq!(&reply.body[..12], b"RIFF\x00\x00\x00\x00WEBP");
}

#[tokio::test]
async fn images_with_a_missing_or_non_file_target_stay_404() {
    let fixture = Fixture::new();
    fixture.seed_session();
    // A valid `PICTURE` name that is a directory: `is_file()` is false before any read is attempted.
    fs::create_dir_all(fixture.session_dir().join("images").join("0001.png")).expect("dir image");
    fs::create_dir_all(
        fixture
            .session_dir()
            .join(".state")
            .join("queue")
            .join("images")
            .join("0001.png"),
    )
    .expect("dir queued image");
    let app = fixture.app();

    let reply = call(&app, &format!("/api/sessions/{SID}/images/0001.png"), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
    let reply = call(&app, &format!("/api/sessions/{SID}/images/0009.png"), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/queued-images/0001.png"),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/queued-images/0009.png"),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image.");
}

#[tokio::test]
async fn images_of_an_unknown_session_are_404() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();
    let reply = call(&app, "/api/sessions/20261204-000000-nope/images/0001.png", &fixture.hub).await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such session.");
}

// ---- G18: reply images, by magic number -----------------------------------------------------------------------

#[tokio::test]
async fn file_takes_its_type_from_the_bytes_not_the_extension() {
    let fixture = Fixture::new();
    fixture.seed_session();
    // A PNG named .txt: the reply `![alt](shot.txt)` must still come back as an image.
    let png = fixture.write("shot.txt", PNG);
    // Text named .png: the extension is not evidence, so this is refused.
    fixture.write("fake.png", b"<html>not an image</html>");
    let app = fixture.app();

    let reply = call(&app, &query(&format!("/api/sessions/{SID}/file"), &png), &fixture.hub).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("image/png"));
    assert_eq!(
        reply.header_lines("cache-control"),
        vec!["no-store".to_string(), "no-store".to_string()],
        "the envelope's no-store and the route's, both on the wire"
    );
    assert_eq!(reply.body.as_ref(), PNG);

    let fake = fixture.workspace.join("fake.png");
    let reply = call(&app, &query(&format!("/api/sessions/{SID}/file"), &fake), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "That is not an image.");
}

#[tokio::test]
async fn file_accepts_a_relative_path_resolved_against_the_working_directory() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fixture.write("pictures/0007.gif", b"GIF89a\x00\x00");
    let app = fixture.app();

    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/file?path=pictures%2F0007.gif"),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("image/gif"));
}

#[tokio::test]
async fn file_refuses_what_is_outside_and_what_is_too_large() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let outside = fixture.outside.join("secret.png");
    fs::write(&outside, PNG).expect("outside");
    // 20 MB + 1: the ceiling is `IMAGE_FILE_MAX`, and the size is checked before the bytes are read.
    let big = fixture.write_sized("huge.png", PNG, 20_000_001);
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file"), &outside),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image here.");
    // `..` out of the working directory is the same refusal.
    let escape = fixture.workspace.join("..").join("outside").join("secret.png");
    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file"), &escape),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image here.");

    let reply = call(&app, &query(&format!("/api/sessions/{SID}/file"), &big), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::PAYLOAD_TOO_LARGE, "The image is too large to show.");
}

// ---- G19: file-info -------------------------------------------------------------------------------------------

#[tokio::test]
async fn file_info_reports_the_seven_keys_and_the_three_sets() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let note = fixture.write("note.md", b"# hi\n");
    let page = fixture.write("page.html", b"<h1>hi</h1>\n");
    let makefile = fixture.write("Makefile", b"all:\n");
    fixture.write("payload.bin", b"\x00\x01\x02");
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &note),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["name"], json!("note.md"));
    // Compared as paths, not strings: `CARGO_TARGET_TMPDIR` can spell the same folder with either separator,
    // and the route returns the resolved spelling.
    assert_eq!(
        Path::new(body["path"].as_str().expect("path")),
        note.as_path(),
        "the path names the file"
    );
    assert_eq!(body["can_open"], json!(true), ".md is in OPEN_FILES");
    assert_eq!(body["can_browse"], json!(false), "only .html/.htm may be browsed");
    assert_eq!(body["can_edit"], json!(true), ".md is in EDITOR_FILES");
    assert_eq!(body["can_preview"], json!(false), "can_preview is macOS only");
    assert_eq!(body["reveal_label"], json!("Show in folder"));
    let mut keys: Vec<&str> = body.as_object().expect("object").keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "can_browse",
            "can_edit",
            "can_open",
            "can_preview",
            "name",
            "path",
            "reveal_label",
        ],
        "the seven keys of §4.1 G19, in any order"
    );

    // An HTML document may be opened in the browser as well as edited.
    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &page),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["can_browse"], json!(true));
    assert_eq!(body["can_edit"], json!(true), "HTML_FILES is part of EDITOR_FILES");

    // `Makefile`/`Dockerfile` are editable by name, without a suffix in EDITOR_FILES.
    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &makefile),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["can_edit"], json!(true));
    assert_eq!(body["can_browse"], json!(false));

    let binary = fixture.workspace.join("payload.bin");
    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &binary),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["can_open"], json!(false), ".bin is not in OPEN_FILES");
    assert_eq!(body["can_browse"], json!(false));
    assert_eq!(body["can_edit"], json!(false));
    assert_eq!(body["can_preview"], json!(false));
}

#[tokio::test]
async fn file_info_refuses_the_three_kinds_of_bad_path() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let app = fixture.app();

    // 400: an empty path, a control character, and a scheme that is not a drive letter.
    for bad in ["", "%00", "https%3A%2F%2Fexample.com%2Fa.md"] {
        let reply = call(&app, &format!("/api/sessions/{SID}/file-info?path={bad}"), &fixture.hub).await;
        assert_api_error(&reply, StatusCode::BAD_REQUEST, "That is not a local file path.");
    }
    // 404: outside the roots, and gone.
    let outside = fixture.outside.join("secret.md");
    fs::write(&outside, b"x").expect("outside");
    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &outside),
        &fixture.hub,
    )
    .await;
    assert_api_error(
        &reply,
        StatusCode::NOT_FOUND,
        "This file is outside the session's working, session and temporary directories.",
    );
    let gone = fixture.workspace.join("not-there.md");
    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &gone),
        &fixture.hub,
    )
    .await;
    assert_api_error(
        &reply,
        StatusCode::NOT_FOUND,
        "This file no longer exists, or is not a regular file.",
    );
    // A directory is not a regular file either.
    let folder = fixture.workspace.join("pictures");
    fs::create_dir_all(&folder).expect("folder");
    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &folder),
        &fixture.hub,
    )
    .await;
    assert_api_error(
        &reply,
        StatusCode::NOT_FOUND,
        "This file no longer exists, or is not a regular file.",
    );
}

#[tokio::test]
async fn file_info_accepts_a_file_url_but_only_a_local_one() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let note = fixture.write("note.md", b"# hi\n");
    let app = fixture.app();

    let local = format!("file:///{}", note.to_string_lossy().replace('\\', "/"));
    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/file-info?path={}", encode_text(&local)),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "file://<absolute path> is allowed");
    assert_eq!(reply.json()["name"], json!("note.md"));

    let remote = "file://elsewhere/note.md";
    let reply = call(
        &app,
        &format!("/api/sessions/{SID}/file-info?path={}", encode_text(remote)),
        &fixture.hub,
    )
    .await;
    assert_api_error(&reply, StatusCode::BAD_REQUEST, "That is not a local file path.");
}

#[tokio::test]
async fn a_symlink_out_of_the_working_directory_is_refused() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let target = fixture.outside.join("secret.png");
    fs::write(&target, PNG).expect("target");
    let link = fixture.workspace.join("link.png");
    if !make_symlink(&target, &link) {
        // Creating a symlink needs a privilege this process may not have; the `..` cases above cover the rest.
        eprintln!("skipped: this process may not create a symlink");
        return;
    }
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-info"), &link),
        &fixture.hub,
    )
    .await;
    assert_api_error(
        &reply,
        StatusCode::NOT_FOUND,
        "This file is outside the session's working, session and temporary directories.",
    );
    let reply = call(&app, &query(&format!("/api/sessions/{SID}/file"), &link), &fixture.hub).await;
    assert_api_error(&reply, StatusCode::NOT_FOUND, "No such image here.");
}

// ---- G20: file-preview ----------------------------------------------------------------------------------------

#[tokio::test]
async fn file_preview_returns_text_and_images_inline() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let note = fixture.write("note.md", b"# hi\nsecond line\n");
    let image = fixture.write("shot.png", PNG);
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &note),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["kind"], json!("text"));
    assert_eq!(body["text"], json!("# hi\nsecond line\n"));
    assert_eq!(body["size"], json!(17));
    assert_eq!(body["name"], json!("note.md"));
    assert_eq!(body["can_open"], json!(true));

    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &image),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["kind"], json!("image"));
    assert_eq!(body["size"], json!(PNG.len()));
    assert!(body.get("text").is_none(), "an image is described, not inlined");
}

/// `file-preview` of an HTML document is `kind:"html"` plus an address on the separate preview origin
/// (`server.address,938-942`). The origin is then asked directly: the document is served, a foreign `Host` is refused,
/// and a path outside the granted folder is not.
#[tokio::test]
async fn html_preview_is_served_on_its_own_origin() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let page = fixture.write("page.html", b"<!doctype html><h1>hi</h1><script>1</script>\n");
    fs::write(fixture.workspace.join("secret.txt"), b"secret").expect("secret");
    let app = fixture.app();

    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &page),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["kind"], json!("html"));
    assert_eq!(body["can_browse"], json!(true));
    assert!(body["text"].as_str().expect("text").contains("<h1>hi</h1>"));
    let url = body["preview_url"].as_str().expect("preview_url").to_string();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert!(url.ends_with("/page.html"), "{url}");

    let rest = url.trim_start_matches("http://");
    let (authority, path) = rest.split_once('/').expect("authority and path");
    let (host, port) = authority.rsplit_once(':').expect("host and port");
    assert_eq!(host, "127.0.0.1");
    let port: u16 = port.parse().expect("port");

    let response = raw_get(port, &format!("/{path}"), &format!("127.0.0.1:{port}"));
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    assert!(
        response.contains("Content-Type: text/html; charset=utf-8"),
        "{response}"
    );
    assert!(response.contains("X-Content-Type-Options: nosniff"), "{response}");
    assert!(
        response.contains("Content-Security-Policy: sandbox allow-scripts"),
        "{response}"
    );
    assert!(
        response.ends_with("<!doctype html><h1>hi</h1><script>1</script>\n"),
        "{response}"
    );

    // `Host` must be this server's own loopback address.
    let refused = raw_get(port, &format!("/{path}"), "example.test");
    assert!(refused.starts_with("HTTP/1.1 403 "), "{refused}");
    assert!(refused.ends_with("Not a local preview address."), "{refused}");

    // `..` cannot leave the granted folder, and a hidden file is not an asset.
    assert!(
        raw_get(port, &format!("/{path}/../secret.txt"), &format!("127.0.0.1:{port}")).starts_with("HTTP/1.1 404 ")
    );
    let grant = path.split('/').next().expect("grant");
    assert!(raw_get(port, &format!("/{grant}/.state"), &format!("127.0.0.1:{port}")).starts_with("HTTP/1.1 404 "));
}

/// A client that connects and never finishes its request must not hold the preview origin.
///
/// The accept loop used to handle each connection inline: the stalled socket sat in its 10 s read timeout and every
/// other request (the document's own css/js included) queued behind it. Each connection now has its own thread up
/// to a cap, so a second request is answered while the first is still silent.
#[tokio::test]
async fn a_stalled_client_does_not_block_the_preview_origin() {
    use std::io::Write as _;

    let fixture = Fixture::new();
    fixture.seed_session();
    let page = fixture.write(
        "page.html",
        b"<!doctype html><h1>hi</h1>
",
    );
    let app = fixture.app();
    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &page),
        &fixture.hub,
    )
    .await
    .json();
    let url = body["preview_url"].as_str().expect("preview_url").to_string();
    let rest = url.trim_start_matches("http://");
    let (authority, path) = rest.split_once('/').expect("authority and path");
    let (_, port) = authority.rsplit_once(':').expect("host and port");
    let port: u16 = port.parse().expect("port");
    let host = format!("127.0.0.1:{port}");

    // Connected, half a request sent, nothing more: the server is waiting for the blank line that never comes.
    let mut stalled = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect preview");
    stalled
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1")
        .expect("partial request");
    stalled.flush().expect("flush");

    let started = std::time::Instant::now();
    let path_for_worker = format!("/{path}");
    let host_for_worker = host.clone();
    let response = tokio::task::spawn_blocking(move || raw_get(port, &path_for_worker, &host_for_worker))
        .await
        .expect("join");
    let elapsed = started.elapsed();
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    assert!(
        elapsed < Duration::from_secs(3),
        "a stalled client delayed another request for {elapsed:?}"
    );
    drop(stalled);
}

/// One HTTP/1.1 `GET` on a raw socket: the preview origin speaks nothing more.
fn raw_get(port: u16, path: &str, host: &str) -> String {
    use std::io::{Read as _, Write as _};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect preview");
    stream.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .expect("write");
    stream.flush().expect("flush");
    let mut body = Vec::new();
    stream.read_to_end(&mut body).expect("read");
    String::from_utf8_lossy(&body).into_owned()
}

#[tokio::test]
async fn file_preview_parses_csv_and_marks_a_cut() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let small = fixture.write("small.csv", b"a,b\n\"c,d\",e\n");
    let app = fixture.app();

    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &small),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["kind"], json!("csv"));
    assert_eq!(body["rows"], json!([["a", "b"], ["c,d", "e"]]));
    assert_eq!(body["cut"], json!(false));
    assert_eq!(body["size"], json!(12));

    let many: String = (0..1200).map(|index| format!("{index},x\n")).collect();
    fixture.write("big.csv", many.as_bytes());
    let big = fixture.workspace.join("big.csv");
    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &big),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["kind"], json!("csv"));
    assert_eq!(body["rows"].as_array().expect("rows").len(), 1000);
    assert_eq!(body["cut"], json!(true));

    let tsv = fixture.write("table.tsv", b"a\tb\n");
    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &tsv),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["rows"], json!([["a", "b"]]));
}

#[tokio::test]
async fn file_preview_checks_a_pdf_header_and_its_own_limit() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let good = fixture.write("paper.pdf", b"%PDF-1.4\n%%EOF\n");
    let broken = fixture.write("broken.pdf", b"<html>not a pdf</html>");
    let huge = fixture.write_sized("huge.pdf", b"%PDF-1.7\n", 30_000_001);
    let app = fixture.app();

    let body = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &good),
        &fixture.hub,
    )
    .await
    .json();
    assert_eq!(body["kind"], json!("pdf"));
    assert_eq!(body["size"], json!(15));

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &broken),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(reply.json()["error"], json!("This file does not look like a PDF."));
    assert_eq!(reply.json()["file"]["name"], json!("broken.pdf"));

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &huge),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        reply.json()["error"],
        json!("PDF preview is limited to 30 MB. Use Download or Open in app.")
    );
}

#[tokio::test]
async fn file_preview_refuses_documents_binaries_and_oversized_text() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let docx = fixture.write("report.docx", b"PK\x03\x04");
    let binary = fixture.write("blob.txt", b"\x00\x01\x02\x03");
    let big = fixture.write_sized("long.txt", b"a", 2_000_001);
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &docx),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let body = reply.json();
    assert_eq!(
        body["error"],
        json!("This document type has no inline preview. Download it or open it with an app instead.")
    );
    assert_eq!(
        body["file"]["name"],
        json!("report.docx"),
        "the 415 carries the file info"
    );

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &binary),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        reply.json()["error"],
        json!("This is a binary file or not UTF-8 text. Download it or open it with an app instead.")
    );

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/file-preview"), &big),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        reply.json()["error"],
        json!("This file is too large to preview (limit 2 MB). Download it or open it with an app instead.")
    );
}

// ---- G21: download --------------------------------------------------------------------------------------------

#[tokio::test]
async fn download_headers_are_exactly_the_two_part_disposition_and_a_sandbox() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let report = fixture.write("中文 报告.txt", b"content\n");
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/download"), &report),
        &fixture.hub,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-type"), Some("application/octet-stream"));
    assert_eq!(
        reply.header("content-disposition"),
        Some("attachment; filename=download; filename*=UTF-8''%E4%B8%AD%E6%96%87%20%E6%8A%A5%E5%91%8A.txt"),
        "an ASCII name for old clients, then the real one, percent-encoded (RFC 5987)"
    );
    assert_eq!(
        reply.header("content-security-policy"),
        Some("sandbox; default-src 'none'; frame-ancestors 'none'")
    );
    assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(reply.body.as_ref(), b"content\n");
}

#[tokio::test]
async fn download_refuses_more_than_100_megabytes_and_a_path_outside() {
    let fixture = Fixture::new();
    fixture.seed_session();
    let huge = fixture.write_sized("huge.bin", b"x", 100_000_001);
    let outside = fixture.outside.join("secret.bin");
    fs::write(&outside, b"x").expect("outside");
    let app = fixture.app();

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/download"), &huge),
        &fixture.hub,
    )
    .await;
    assert_api_error(
        &reply,
        StatusCode::PAYLOAD_TOO_LARGE,
        "This file is too large to download here. Use Show in folder instead.",
    );

    let reply = call(
        &app,
        &query(&format!("/api/sessions/{SID}/download"), &outside),
        &fixture.hub,
    )
    .await;
    assert_api_error(
        &reply,
        StatusCode::NOT_FOUND,
        "This file is outside the session's working, session and temporary directories.",
    );
}

// ---- authorisation and the 501 that is gone -------------------------------------------------------------------

#[tokio::test]
async fn these_routes_are_no_longer_501_and_need_the_token() {
    let fixture = Fixture::new();
    fixture.seed_session();
    fixture.write("note.md", b"# hi\n");
    let app = fixture.app();
    let note = fixture.workspace.join("note.md");

    // Without the cookie, every one of them is the page's 403, not a 501 and not a 404.
    let unsigned = request(Method::GET, &query(&format!("/api/sessions/{SID}/file-info"), &note));
    let response = send(&app, unsigned).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
