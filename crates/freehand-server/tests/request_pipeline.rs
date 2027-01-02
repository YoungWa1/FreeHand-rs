//! M6 first slice: the request pipeline (authorisation), static files, `/api/ping`, and the SSE first frame,
//! heartbeat and replay.
//!
//! The router is driven with `tower::ServiceExt::oneshot`, so no port is opened and the tests run in parallel.
//! Timing-sensitive behaviour (the 50 ms ping) is the only place a real clock is used, and its assertion is a
//! range rather than an exact instant.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};

use freehand_server::http::auth::{self, AllowedPost};
use freehand_server::http::body::JsonBody;
use freehand_server::http::reply;
use freehand_server::r#static as page;
use freehand_server::server::router_shared;
use freehand_server::sse::Session;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47821;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47821";

fn test_hub_with(settings: Option<Value>, ping: Duration) -> Arc<Hub> {
    let config = ServerConfig {
        ping,
        web_dir: page_dir(),
        ..ServerConfig::default()
    };
    let mut hub = Hub::new(PathBuf::from(r"C:\work"), "test-build", "0.1.3", config);
    hub.set_port(PORT);
    let dir = std::env::temp_dir().join(format!("freehand-m6-{}", hub.token));
    fs::create_dir_all(&dir).expect("temp dir");
    let settings_path = dir.join("config.json");
    if let Some(value) = settings {
        fs::write(&settings_path, serde_json::to_vec(&value).expect("settings")).expect("write settings");
    }
    hub.settings_path = Some(settings_path);
    Arc::new(hub)
}

fn test_hub() -> Arc<Hub> {
    test_hub_with(Some(json!({ "web_theme": "dark" })), Duration::from_millis(50))
}

fn request(method: Method, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .expect("request")
}

fn signed(method: Method, path: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

fn post(path: &str, hub: &Hub, ctype: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, ctype)
        .header(header::CONTENT_LENGTH, body.len().to_string())
        .body(Body::from(body.to_string()))
        .expect("request")
}

async fn text_of(response: Response) -> String {
    String::from_utf8(bytes_of(response).await.to_vec()).expect("utf-8")
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&bytes_of(response).await).expect("json")
}

// ---- the token ------------------------------------------------------------------------------------------------

#[test]
fn token_is_24_random_bytes_as_urlsafe_base64() {
    let a = Hub::token();
    let b = Hub::token();
    assert_eq!(a.len(), 32, "token_urlsafe(24) is exactly 32 characters");
    assert_eq!(b.len(), 32);
    assert_ne!(a, b);
    assert!(a
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));
}

// ---- /api/ping and the four authorisation checks --------------------------------------------------------------

#[tokio::test]
async fn ping_shape_and_the_unauthenticated_text_refusal() {
    let hub = test_hub();
    let app = router_shared(hub.clone());

    let refused = send(&app, request(Method::GET, "/api/ping")).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(refused.headers()[header::CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(text_of(refused).await, String::from_utf8_lossy(auth::GET_DENIED));

    let response = send(&app, signed(Method::GET, "/api/ping", &hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    let values: Vec<_> = response
        .headers()
        .get_all(header::CACHE_CONTROL)
        .iter()
        .map(|value| value.to_str().expect("ascii"))
        .collect();
    assert_eq!(values, ["no-store"], "ping has no second Cache-Control");

    let body = json_of(response).await;
    let keys: Vec<&str> = body.as_object().expect("object").keys().map(String::as_str).collect();
    assert_eq!(keys, ["build", "version", "busy", "pid"]);
    assert_eq!(body["build"], "test-build");
    assert_eq!(body["version"], freehand_core::APP_VERSION);
    assert_eq!(body["busy"], false);
    assert!(body["pid"].as_u64().expect("pid") > 0);
}

#[tokio::test]
async fn host_origin_content_type_and_token_are_all_checked() {
    let hub = test_hub();
    let app = router_shared(hub.clone());

    // Host: a different port is not this server.
    let foreign_host = Request::builder()
        .uri("/api/ping")
        .header(header::HOST, "127.0.0.1:1")
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, foreign_host).await.status(), StatusCode::FORBIDDEN);

    // Host: missing is `http://`, which matches nothing (a 403, not a 400).
    let missing_host = Request::builder()
        .uri("/api/ping")
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, missing_host).await.status(), StatusCode::FORBIDDEN);

    // Origin: present and foreign is refused; absent is allowed (non-browser clients).
    let foreign_origin = Request::builder()
        .uri("/api/ping")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::ORIGIN, "http://evil.example")
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, foreign_origin).await.status(), StatusCode::FORBIDDEN);

    let null_origin = Request::builder()
        .uri("/api/ping")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::ORIGIN, "null")
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, null_origin).await.status(), StatusCode::FORBIDDEN);

    // Content-Type: a form post (what another origin can actually send) is refused.
    let form = post("/nonsense", &hub, "text/plain", "x");
    let refused = send(&app, form).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        refused.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    assert_eq!(refused.headers()[header::CONNECTION], "close");
    let body = json_of(refused).await;
    assert_eq!(body["code"], "forbidden");
    assert_eq!(body["error"], auth::POST_DENIED);

    // Content-Type: the media type is ASCII case-insensitive (RFC 9110 8.3.1); the exact `application/json` name
    // before the semicolon is still required, and a form post is still refused above.
    let other_case = post("/nonsense", &hub, "Application/JSON", "{}");
    assert_eq!(
        send(&app, other_case).await.status(),
        StatusCode::NOT_FOUND,
        "an accepted content type passes the guard; /nonsense itself does not exist"
    );

    // 0.1.4 reads only Bearer: a cookie carrying the same token is refused.
    let cookie_only = Request::builder()
        .uri("/api/ping")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::COOKIE, format!("freehand_token_{PORT}={}", hub.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        send(&app, cookie_only).await.status(),
        StatusCode::FORBIDDEN,
        "the 0.1.4 server no longer reads cookies"
    );
}

// ---- the token in "/" is validated, the page is served, and auth.js keeps it (0.1.4) ---------------------------

#[tokio::test]
async fn index_accepts_the_printed_token_without_a_cookie() {
    let hub = test_hub();
    let app = router_shared(hub.clone());

    // The address `freehand web` prints: no cookie exists, yet the page is served. `web/auth.js` keeps the token in
    // this origin's storage and strips it from the address.
    let response = send(&app, request(Method::GET, &format!("/?token={}", hub.token))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers().get(header::SET_COOKIE).is_none(),
        "0.1.4 keeps no ambient cookie"
    );
    assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert!(String::from_utf8_lossy(&bytes_of(response).await).contains("<html"));

    // A wrong token is the link message, not a page.
    let wrong = send(&app, request(Method::GET, "/?token=wrong")).await;
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);
    assert_eq!(text_of(wrong).await, String::from_utf8_lossy(auth::BAD_LINK));

    // An empty `token=` is not a token key to Python's parse_qs; `/` is a public static file in 0.1.4.
    let empty = send(&app, request(Method::GET, "/?token=")).await;
    assert_eq!(empty.status(), StatusCode::OK);

    // A foreign Host is refused before the static table (DNS rebinding).
    let foreign = Request::builder()
        .uri(format!("/?token={}", hub.token))
        .header(header::HOST, "evil.example")
        .body(Body::empty())
        .unwrap();
    let response = send(&app, foreign).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(text_of(response).await, String::from_utf8_lossy(auth::HOST_DENIED));
}

// ---- static files ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn static_manifest_is_served_whole_and_nothing_else_is() {
    let Some(web) = page_dir() else {
        eprintln!("no upstream web/ directory; static assertions skipped");
        return;
    };
    let hub = test_hub();
    let app = router_shared(hub.clone());

    let mut expected: Vec<(String, PathBuf, &'static str)> = Vec::new();
    for entry in fs::read_dir(&web).expect("web dir") {
        let path = entry.expect("entry").path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        // Hard-coded, not taken from `page::TYPES`: a wrong MIME must fail here, not agree with itself.
        let ctype = match ext {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "svg" => "image/svg+xml",
            _ => continue,
        };
        let name = path.file_name().and_then(|n| n.to_str()).expect("name");
        let address = if name == "index.html" {
            "/".to_string()
        } else {
            format!("/{name}")
        };
        expected.push((address, path, ctype));
    }

    // 24 addresses in 0.1.4: `index.html` is served at `/`, 23 files keep their names (auth.js is new);
    // 25 since `sessions-panel.js` (the sidebar section split out of `app.js`) joined the page;
    // 26 since `transcript.js` (the typed view/event reducer split) joined as a local addition;
    // 40 in 0.2.1: 14 `locale-*.js` language packs joined the page. They are kept in `LANGUAGE_PACKS`
    // (`StaticFiles::language_packs`), not in `STATIC`, so the page table itself stays at 26.
    assert_eq!(expected.len(), 40);
    let packs: Vec<&String> = expected
        .iter()
        .map(|(address, _, _)| address)
        .filter(|address| address.starts_with("/locale-") && address.ends_with(".js"))
        .collect();
    assert_eq!(packs.len(), 14);
    assert_eq!(hub.static_files.len(), 26);
    assert_eq!(hub.static_files.language_packs().count(), 14);
    for pack in &packs {
        assert!(hub.static_files.language_pack(pack).is_some(), "{pack}");
    }

    for (address, path, ctype) in &expected {
        let response = send(&app, signed(Method::GET, address, &hub)).await;
        assert_eq!(response.status(), StatusCode::OK, "{address}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], *ctype, "{address}");
        // Only the page document names the HTML preview listener's exact origin in frame-src (M3); every other
        // static asset carries the tightened base policy unchanged.
        let expected_csp = if address == "/" {
            page::csp(false, hub.html_previews.origin().as_deref())
        } else {
            page::CSP.to_string()
        };
        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            expected_csp.as_str(),
            "{address}"
        );
        let body = bytes_of(response).await;
        if address == "/" {
            let raw = fs::read(path).expect("index");
            assert!(
                String::from_utf8_lossy(&body).contains("<html lang=\"en\" data-theme=\"dark\">"),
                "the theme is on the first paint"
            );
            assert_eq!(
                body.len(),
                raw.len() + "<html lang=\"en\" data-theme=\"dark\">".len() - "<html lang=\"en\">".len()
            );
        } else {
            assert_eq!(body.as_ref(), fs::read(path).expect("file").as_slice(), "{address}");
        }
    }

    // `/index.html` is not in the table, and there is no SPA fallback.
    let index = send(&app, signed(Method::GET, "/index.html", &hub)).await;
    assert_eq!(index.status(), StatusCode::NOT_FOUND);
    assert_eq!(index.headers()[header::CONTENT_TYPE], "application/json; charset=utf-8");
    let body = json_of(index).await;
    assert_eq!(body["error"], "Not found.");
    assert_eq!(body["code"], "error");

    let unknown = send(&app, signed(Method::GET, "/nonsense", &hub)).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

    // The licence files are not part of the page.
    let licence = send(&app, signed(Method::GET, "/file-icons.LICENSE", &hub)).await;
    assert_eq!(licence.status(), StatusCode::NOT_FOUND);

    // 0.1.4 serves static before authorisation (behind the Host check): a page asset needs no cookie.
    let public = send(&app, request(Method::GET, "/app.js")).await;
    assert_eq!(public.status(), StatusCode::OK);
    assert_eq!(public.headers()[header::CONTENT_TYPE], "text/javascript; charset=utf-8");

    // `POST /anything` is a 404 once authorised, not a 405.
    let posted = send(&app, post("/nonsense", &hub, "application/json", "{}")).await;
    assert_eq!(posted.status(), StatusCode::NOT_FOUND);
}

#[test]
fn themed_injects_once_and_leaves_system_alone() {
    // The base CSP is the upstream literal with frame-src tightened to no loopback port at all (M3: `page::csp`
    // adds the exact HTML preview listener port for the page document only).
    assert_eq!(
        page::CSP,
        "default-src 'self'; img-src 'self' data: blob: https://www.google.com https://*.gstatic.com; \
frame-src 'self' blob:; frame-ancestors 'none'"
    );
    assert_eq!(
        page::csp(false, Some("http://127.0.0.1:50538")),
        "default-src 'self'; img-src 'self' data: blob: https://www.google.com https://*.gstatic.com; \
frame-src 'self' blob: http://127.0.0.1:50538; frame-ancestors 'none'"
    );
    assert_eq!(page::csp(false, None), page::CSP);
    assert_eq!(page::csp(true, None), page::CSP);
    let raw = b"<html lang=\"en\"><body>page</body></html>";
    let light = page::themed(raw, Some("light"));
    assert_eq!(
        light.as_ref(),
        b"<html lang=\"en\" data-theme=\"light\"><body>page</body></html>".as_slice()
    );
    assert_eq!(page::themed(raw, None).as_ref(), raw.as_slice());
    assert_eq!(page::themed(raw, Some("system")).as_ref(), raw.as_slice());

    // Settings that cannot be read fall back to dark; `system` is valid and injects nothing.
    let dir = std::env::temp_dir().join(format!("freehand-theme-{}", Hub::token()));
    fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("config.json");
    fs::write(&path, br#"{"web_theme": "system"}"#).expect("write");
    assert_eq!(page::theme_for(Some(&path)), None);
    fs::write(&path, br#"{"web_theme": "light"}"#).expect("write");
    assert_eq!(page::theme_for(Some(&path)), Some("light".to_string()));
    fs::write(&path, br#"{"web_theme": 5}"#).expect("write");
    assert_eq!(page::theme_for(Some(&path)), None);
    fs::write(&path, b"not json").expect("write");
    assert_eq!(page::theme_for(Some(&path)), Some("dark".to_string()));
    assert_eq!(page::theme_for(None), Some("dark".to_string()));
}

#[tokio::test]
async fn desktop_query_no_longer_changes_the_page_csp() {
    let hub = test_hub();
    let app = router_shared(hub.clone());
    let origin = hub.html_previews.origin().expect("the preview listener origin");
    let desktop = send(&app, signed(Method::GET, "/?desktop=1", &hub)).await;
    assert_eq!(desktop.status(), StatusCode::OK);
    assert_eq!(
        desktop.headers()[header::CONTENT_SECURITY_POLICY],
        page::csp(false, Some(&origin)),
        "L-7: the Tauri desktop CSP variant is gone"
    );
    assert!(!page::CSP.contains("ipc:"));
}

#[tokio::test]
async fn the_bundled_model_icon_index_serves_known_icons_without_an_env_override() {
    let hub = test_hub();
    let app = router_shared(hub.clone());
    let response = send(&app, signed(Method::GET, "/api/model-icons/openai.svg", &hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(
        response.headers()[header::CONTENT_SECURITY_POLICY],
        "sandbox; default-src 'none'; style-src 'unsafe-inline'"
    );
    let body = String::from_utf8_lossy(&bytes_of(response).await).into_owned();
    assert!(
        body.contains("<svg"),
        "the bundled index must carry the OpenAI icon: {body:.80}"
    );
    let missing = send(&app, signed(Method::GET, "/api/model-icons/no-such-icon.svg", &hub)).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

// ---- SSE: first frame, heartbeat, replay ----------------------------------------------------------------------

struct Frame {
    id: Option<u64>,
    data: Option<String>,
}

fn parse_frame(raw: &str) -> Frame {
    let mut id = None;
    let mut data = String::new();
    for line in raw.split('\n') {
        if let Some(rest) = line.strip_prefix("id: ") {
            id = rest.parse().ok();
        } else if let Some(rest) = line.strip_prefix("data: ") {
            data.push_str(rest);
        }
    }
    Frame {
        id,
        data: (!data.is_empty()).then_some(data),
    }
}

async fn next_frame<S>(stream: &mut S, buffer: &mut String) -> Frame
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Unpin,
{
    loop {
        if let Some(at) = buffer.find("\n\n") {
            let raw = buffer[..at].to_string();
            buffer.drain(..at + 2);
            if raw.starts_with(':') {
                continue;
            }
            return parse_frame(&raw);
        }
        let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("an SSE frame within three seconds")
            .expect("stream open")
            .expect("chunk");
        buffer.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn first_frame_is_hello_with_state_resumed_and_seq() {
    let hub = test_hub();
    hub.register_session(
        "s1",
        Session::new("s1", json!({ "id": "s1", "title": "hello", "busy": false })),
    );
    let app = router_shared(hub.clone());

    let response = send(&app, signed(Method::GET, "/api/sessions/s1/events", &hub)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()[header::CONNECTION], "close");
    assert!(
        response.headers().get(header::CONTENT_LENGTH).is_none(),
        "a stream has no length"
    );

    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let frame = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(frame.id, Some(0));
    let data: Value = serde_json::from_str(frame.data.as_deref().expect("data")).expect("json");
    assert_eq!(data["type"], "hello");
    assert_eq!(data["resumed"], false);
    assert_eq!(data["seq"], 0);
    assert_eq!(data["state"]["id"], "s1");
    assert_eq!(data.as_object().expect("object").len(), 4);

    // An unknown session is a 404, and the 404 is after authorisation.
    let missing = send(&app, signed(Method::GET, "/api/sessions/nope/events", &hub)).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn idle_stream_sends_a_ping_comment_each_interval() {
    let hub = test_hub();
    hub.register_session("s1", Session::new("s1", json!({ "id": "s1" })));
    let app = router_shared(hub.clone());

    let response = send(&app, signed(Method::GET, "/api/sessions/s1/events", &hub)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut seen = String::new();
    let _ = tokio::time::timeout(Duration::from_millis(320), async {
        while let Some(chunk) = stream.next().await {
            seen.push_str(&String::from_utf8_lossy(&chunk.expect("chunk")));
        }
    })
    .await;
    assert!(seen.starts_with("id: 0\n"), "{seen}");
    let pings = seen.matches(": ping\n\n").count();
    assert!(
        pings >= 3,
        "expected at least three pings in 320 ms at 50 ms, saw {pings}: {seen}"
    );
    assert!(!seen.contains("data: ") || seen.find("data: ").unwrap() < seen.find(": ping").unwrap());
}

#[tokio::test]
async fn replay_follows_last_event_id_and_has_no_gap_or_repeat() {
    let hub = test_hub();
    let session = Session::new("s1", json!({ "id": "s1" }));
    hub.register_session("s1", Arc::clone(&session));
    let app = router_shared(hub.clone());

    // Open once to learn the sequence starts at 0, then close.
    let first = send(&app, signed(Method::GET, "/api/sessions/s1/events", &hub)).await;
    assert_eq!(first.status(), StatusCode::OK);
    drop(first);

    for delta in ["a", "b", "c"] {
        session.emit(json!({ "type": "text", "delta": delta }));
    }

    let response = Request::builder()
        .method(Method::GET)
        .uri("/api/sessions/s1/events")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header("last-event-id", "0")
        .body(Body::empty())
        .unwrap();
    let response = send(&app, response).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello = next_frame(&mut stream, &mut buffer).await;
    let hello: Value = serde_json::from_str(hello.data.as_deref().expect("hello")).expect("json");
    assert_eq!(hello["resumed"], true);
    assert_eq!(hello["seq"], 3);
    let ids: Vec<u64> = vec![
        next_frame(&mut stream, &mut buffer).await.id.expect("id 1"),
        next_frame(&mut stream, &mut buffer).await.id.expect("id 2"),
        next_frame(&mut stream, &mut buffer).await.id.expect("id 3"),
    ];
    assert_eq!(ids, [1, 2, 3]);
}

#[tokio::test]
async fn after_query_and_header_precedence() {
    let hub = test_hub_with(None, Duration::from_millis(50));
    let session = Session::new("s1", json!({ "id": "s1" }));
    hub.register_session("s1", Arc::clone(&session));
    let app = router_shared(hub.clone());
    for delta in ["a", "b"] {
        session.emit(json!({ "type": "text", "delta": delta }));
    }

    let response = send(&app, signed(Method::GET, "/api/sessions/s1/events?after=1", &hub)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello: Value =
        serde_json::from_str(next_frame(&mut stream, &mut buffer).await.data.as_deref().unwrap()).unwrap();
    assert_eq!(hello["resumed"], true);
    assert_eq!(hello["seq"], 2);
    assert_eq!(next_frame(&mut stream, &mut buffer).await.id, Some(2));

    let both = Request::builder()
        .method(Method::GET)
        .uri("/api/sessions/s1/events?after=0")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header("last-event-id", "1")
        .body(Body::empty())
        .unwrap();
    let response = send(&app, both).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello: Value =
        serde_json::from_str(next_frame(&mut stream, &mut buffer).await.data.as_deref().unwrap()).unwrap();
    assert_eq!(hello["resumed"], true);
    let first = next_frame(&mut stream, &mut buffer).await;
    assert_eq!(first.id, Some(2), "the header names the cursor, not the query");
}

#[tokio::test]
async fn non_numeric_and_future_cursors_are_not_resumed() {
    let hub = test_hub_with(None, Duration::from_millis(50));
    let session = Session::new("s1", json!({ "id": "s1" }));
    hub.register_session("s1", Arc::clone(&session));
    let app = router_shared(hub.clone());
    session.emit(json!({ "type": "text", "delta": "a" }));

    for cursor in ["abc", "-1", "1.5", "", "999999"] {
        let response = send(
            &app,
            signed(Method::GET, &format!("/api/sessions/s1/events?after={cursor}"), &hub),
        )
        .await;
        let mut stream = response.into_body().into_data_stream();
        let mut buffer = String::new();
        let hello: Value =
            serde_json::from_str(next_frame(&mut stream, &mut buffer).await.data.as_deref().unwrap()).unwrap();
        assert_eq!(hello["resumed"], false, "cursor {cursor:?}");
    }
}

#[tokio::test]
async fn replay_window_boundaries() {
    let hub = test_hub_with(None, Duration::from_millis(50));
    let session = Session::new("s1", json!({ "id": "s1" }));
    hub.register_session("s1", Arc::clone(&session));
    let app = router_shared(hub.clone());

    // Starting from the current seq is "resumed, nothing missed".
    let same = send(&app, signed(Method::GET, "/api/sessions/s1/events?after=0", &hub)).await;
    let mut stream = same.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello: Value =
        serde_json::from_str(next_frame(&mut stream, &mut buffer).await.data.as_deref().unwrap()).unwrap();
    assert_eq!(hello["resumed"], true);
    assert_eq!(hello["seq"], 0);
    assert!(
        tokio::time::timeout(Duration::from_millis(120), next_frame(&mut stream, &mut buffer))
            .await
            .is_err(),
        "nothing to replay"
    );

    // More events than the 500-event window: the gap is too old to continue from 0.
    for index in 0..501 {
        session.emit(json!({ "type": "text", "delta": index }));
    }
    let response = send(&app, signed(Method::GET, "/api/sessions/s1/events?after=0", &hub)).await;
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let hello: Value =
        serde_json::from_str(next_frame(&mut stream, &mut buffer).await.data.as_deref().unwrap()).unwrap();
    assert_eq!(hello["resumed"], false);
    assert_eq!(hello["seq"], 501);
}

#[tokio::test]
async fn listeners_do_not_leak_across_reconnections() {
    let hub = test_hub_with(None, Duration::from_millis(50));
    let session = Session::new("s1", json!({ "id": "s1" }));
    hub.register_session("s1", Arc::clone(&session));
    let app = router_shared(hub.clone());
    let baseline = session.listeners();

    for _ in 0..100 {
        let response = send(&app, signed(Method::GET, "/api/sessions/s1/events", &hub)).await;
        drop(response);
    }
    assert_eq!(
        session.listeners(),
        baseline,
        "every dropped stream unregisters its listener"
    );
}

// ---- POST body errors and the unexpected-error reply ----------------------------------------------------------

async fn echo(_: AllowedPost, JsonBody(body): JsonBody) -> Response {
    reply::json(StatusCode::OK, Value::Object(body))
}

fn post_router(hub: Arc<Hub>) -> Router {
    Router::new()
        .route("/api/echo", axum::routing::post(echo))
        .with_state(hub)
}

#[tokio::test]
async fn post_body_errors_are_400_and_413() {
    let hub = test_hub();
    let app = post_router(hub.clone());

    let bad_length = Request::builder()
        .method(Method::POST)
        .uri("/api/echo")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, "abc")
        .body(Body::empty())
        .unwrap();
    let response = send(&app, bad_length).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.headers()[header::CONNECTION], "close");
    let body = json_of(response).await;
    assert_eq!(body["error"], "Invalid Content-Length header.");
    assert_eq!(body["code"], "error");

    let not_json = post("/api/echo", &hub, "application/json", "not json");
    let response = send(&app, not_json).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_of(response).await["error"], "The request body is not JSON.");

    let not_object = post("/api/echo", &hub, "application/json", "[]");
    let response = send(&app, not_object).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_of(response).await["error"],
        "The request body must be a JSON object."
    );

    let too_large = Request::builder()
        .method(Method::POST)
        .uri("/api/echo")
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, "999999999")
        .body(Body::empty())
        .unwrap();
    let response = send(&app, too_large).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(json_of(response).await["error"], "The request is too large.");

    // A good body still goes through: the refusals above are not a blanket block.
    let good = post("/api/echo", &hub, "application/json; charset=utf-8", r#"{"n": 1}"#);
    let response = send(&app, good).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["n"], 1);
}

async fn boom() -> Result<Response, reply::Unexpected> {
    Err(reply::Unexpected("io::Error: disk gone".to_string()))
}

#[tokio::test]
async fn unmapped_handler_failure_is_the_fixed_500() {
    let app: Router = Router::new().route("/api/boom", get(boom));
    let response = send(&app, request(Method::GET, "/api/boom")).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    let body = json_of(response).await;
    assert_eq!(body["code"], "error");
    assert!(body["error"]
        .as_str()
        .expect("error text")
        .starts_with("Something went wrong in Freehand's local service."));
    assert_eq!(body["detail"], "io::Error: disk gone");
    assert_eq!(body.as_object().expect("object").len(), 3);
}

#[tokio::test]
async fn reply_keeps_two_cache_control_headers_in_order() {
    let response = reply::reply(
        StatusCode::OK,
        Bytes::new(),
        reply::TEXT_PLAIN,
        &[("Cache-Control", "max-age=604800".to_string())],
        false,
    );
    let values: Vec<_> = response
        .headers()
        .get_all(header::CACHE_CONTROL)
        .iter()
        .map(|value| value.to_str().expect("ascii"))
        .collect();
    assert_eq!(values, ["no-store", "max-age=604800"]);
    assert_eq!(response.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
    assert!(response.headers().get(header::CONNECTION).is_none());

    let closing = reply::reply(
        StatusCode::FORBIDDEN,
        Bytes::from_static(b"x"),
        reply::TEXT_PLAIN,
        &[],
        true,
    );
    assert_eq!(closing.headers()[header::CONNECTION], "close");
    assert_eq!(closing.headers()[header::CONTENT_LENGTH], "1");
}

#[tokio::test]
async fn trailing_slash_and_empty_segments_are_the_same_route() {
    let hub = test_hub();
    let app = router_shared(hub.clone());
    assert_eq!(
        send(&app, signed(Method::GET, "/api/ping/", &hub)).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        send(&app, signed(Method::GET, "//api//ping", &hub)).await.status(),
        StatusCode::OK
    );
    // `/` is still `/` after normalisation.
    assert_eq!(
        send(&app, signed(Method::GET, "/", &hub)).await.status(),
        StatusCode::OK
    );
}
