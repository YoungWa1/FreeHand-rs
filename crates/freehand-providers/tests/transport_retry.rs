//! M2 reconciliation for the HTTP transport (`crate::transport`, `crate::retry`).
//!
//! Every expectation here is a fact about the Python runtime, cited per test. The two sources are
//! `src/freehand/runtime/providers.py` (`_post` at L597-618, `_retry_after` at L153-166) and
//! `src/freehand/runtime/agent.py` (`_send_request` at L1147-1178, `call_model` at L1232-1318).
//!
//! The retries are asserted on the wire — how many times the server was hit — and on the wait sequence the policy
//! recorded, because "it retried" and "it retried after 0.4s" are different claims and only the second one catches
//! a backoff that skips a step.

#[path = "fake_server.rs"]
mod fake_server;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fake_server::{FakeServer, Script};
use freehand_providers::transport::{
    post_json, post_json_with, post_stream_with, BodyError, RetryLog, RetryPolicy, USER_AGENT,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// `agent.user_agent` (`agent.VERSION`): `f"freehand/{VERSION}"`, typed out again on purpose.
///
/// This is the A-M2-11 reconciliation item: the header the Rust transport sends must be the upstream string
/// character for character. Writing it twice (here and in the module) means a drift on either side fails.
const UPSTREAM_USER_AGENT: &str = "freehand/0.1.6";

/// A policy that retries promptly and without jitter, so the recorded waits are exact numbers.
fn tight(max_retries: u32) -> RetryPolicy {
    RetryPolicy {
        max_retries,
        scale: 0.001,
        jitter: false,
    }
}

// ----------------------------------------------------------------------------------------------------------------- //
// A retry needs a *sequence* of replies, which the shared fake server cannot express: it serves one script on every
// connection. This is the same idea with a queue — one script per connection, in order, `Connection: close` so the
// connection index is the request index. Request bytes are recorded the same way, so the assertions stay the same
// shape as `fake_server`'s own.
// ----------------------------------------------------------------------------------------------------------------- //

struct SequencedServer {
    url: String,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl SequencedServer {
    /// Serve `scripts` in order. The last script repeats, so a "always 500" case is a one-element list.
    async fn start(scripts: Vec<Script>) -> Self {
        assert!(!scripts.is_empty(), "a server needs at least one script");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let accept = tokio::spawn(async move {
            let mut index = 0usize;
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let script = scripts[index.min(scripts.len() - 1)].clone();
                index += 1;
                let log = Arc::clone(&log);
                tokio::spawn(async move { serve_one(stream, script, log).await });
            }
        });
        Self {
            url: format!("http://{addr}"),
            requests,
            accept,
        }
    }

    fn url(&self) -> &str {
        &self.url
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn request_text(&self, n: usize) -> String {
        let bytes = self.requests.lock().unwrap();
        String::from_utf8_lossy(&bytes[n]).into_owned()
    }
}

impl Drop for SequencedServer {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn serve_one(mut stream: tokio::net::TcpStream, script: Script, log: Arc<Mutex<Vec<Vec<u8>>>>) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        match stream.read(&mut tmp).await {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if complete(&buf) {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    log.lock().unwrap().push(buf);

    let body = script.body();
    let mut head = format!("HTTP/1.1 {} {}\r\n", script.status, reason(script.status));
    for (name, value) in &script.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&body).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

/// Whether the buffer already holds a full request (head complete, body at its Content-Length).
fn complete(buf: &[u8]) -> bool {
    let Some(head_end) = buf.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    match length {
        Some(length) => buf.len() >= head_end + 4 + length,
        None => true,
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

// ----------------------------------------------------------------------------------------------------------------- //
// Header lookup on the raw request bytes.
// ----------------------------------------------------------------------------------------------------------------- //

/// One header's value from a raw request, matched case-insensitively (`Hyper` lowercases the names it sends).
fn header(request: &str, name: &str) -> Option<String> {
    request.lines().skip(1).find_map(|line| {
        if line.is_empty() {
            return None;
        }
        let (header, value) = line.split_once(':')?;
        header
            .trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

fn request_line(request: &str) -> &str {
    request.lines().next().unwrap_or_default()
}

// ----------------------------------------------------------------------------------------------------------------- //
// Retries.
// ----------------------------------------------------------------------------------------------------------------- //

/// A 429 is **not** retried by the request layer: `_send_request` raises everything below 500 (`agent.Agent._send_request`),
/// and only `call_model` may decide to try again (`agent.Agent._send_request`). What the request layer must do instead is keep
/// the `Retry-After` so that decision can see it (`providers.HTTPStatusError.retry_after`, `providers.HTTPStatusError`).
#[tokio::test]
async fn a_429_is_final_here_and_carries_its_retry_after_to_the_caller() {
    let srv = SequencedServer::start(vec![
        Script::json(r#"{"error":{"message":"slow down"}}"#)
            .status(429)
            .header("Retry-After", "0"),
        Script::json(r#"{"ok":true}"#),
    ])
    .await;

    let log = RetryLog::default();
    let err = post_json_with(
        srv.url(),
        &[],
        br#"{"stream":false}"#.to_vec(),
        &RetryPolicy {
            scale: 1.0,
            jitter: false,
            ..tight(2)
        },
        Some(&log),
    )
    .await
    .expect_err("the request layer must not spend its retries on a 429");

    assert_eq!(err.status(), 429);
    // The wait the service asked for survives on the error, not on a reply the caller no longer has.
    assert_eq!(err.retry_after(), Some(0.0));
    assert_eq!(err.retry_after(), Some(0.0));
    // One request: the 200 waiting behind it is never reached.
    assert_eq!(srv.request_count(), 1);
    assert!(log.events().is_empty(), "no retry happened, so nothing was logged");
}

/// 408 and 409 are in the same position as the 429: below 500, so the request loop refuses them and the call layer
/// is the one that may retry (`agent.Agent.call_model` — `exc.status in (408, 409)`).
#[tokio::test]
async fn a_408_or_409_is_not_retried_by_the_request_layer() {
    for status in [408u16, 409] {
        let srv = SequencedServer::start(vec![
            Script::json(r#"{"error":{"message":"retry later"}}"#)
                .status(status)
                .header("Retry-After", "1"),
            Script::json(r#"{"ok":true}"#),
        ])
        .await;
        let err = post_json_with(srv.url(), &[], br#"{}"#.to_vec(), &tight(3), None)
            .await
            .expect_err("below 500 is final at this layer");
        assert_eq!(err.status(), status);
        assert_eq!(err.retry_after(), Some(1.0), "{status} keeps its Retry-After");
        assert_eq!(srv.request_count(), 1, "{status} must not be re-sent here");
    }
}

/// The retries that *do* belong here: a 5xx. A 500 that stops for good must still carry the header's wait, because
/// the call layer reads the error it is handed (`exc.retry_after` at `agent.Agent.call_model`).
#[tokio::test]
async fn a_given_up_500_keeps_the_retry_after_header_and_was_retried() {
    let srv = SequencedServer::start(vec![Script::json(r#"{"error":{"message":"boom"}}"#)
        .status(503)
        .header("Retry-After", "3")])
    .await;

    let log = RetryLog::default();
    let err = post_json_with(srv.url(), &[], br#"{}"#.to_vec(), &tight(2), Some(&log))
        .await
        .expect_err("a permanent 503 is an error");

    assert_eq!(err.status(), 503);
    assert_eq!(err.retry_after(), Some(3.0));
    // Three requests (first + two retries) and the service's own wait each time.
    assert_eq!(srv.request_count(), 3);
    assert_eq!(log.waits(), vec![3.0, 3.0]);
    // A retry re-sends the same request: it does not re-derive it.
    assert_eq!(srv.request_text(0), srv.request_text(2));
}

/// A 5xx is retried until `request_max_retries` is spent, then the last failure is returned as-is
/// (`agent.Agent._send_once` — `for attempt in range(limit + 1)`, `agent.Agent._send_once` — raise at `attempt == limit`).
#[tokio::test]
async fn a_500_is_retried_up_to_the_limit() {
    let srv = SequencedServer::start(vec![Script::json(r#"{"error":{"message":"boom"}}"#).status(500)]).await;

    let log = RetryLog::default();
    let policy = tight(3);
    let err = post_json_with(srv.url(), &[], br#"{}"#.to_vec(), &policy, Some(&log))
        .await
        .expect_err("a permanent 500 is an error");

    assert_eq!(err.status(), 500);
    assert!(err.body().contains("boom"));
    // max_retries = 3 means four requests: the first, plus three retries.
    assert_eq!(srv.request_count(), 4);
    // The waits are the exponential skeleton, one step per retry, and Retry-After was absent.
    let expected: Vec<f64> = (0..3)
        .map(|attempt| freehand_providers::retry::delay_base(attempt) * policy.scale)
        .collect();
    assert_eq!(log.waits(), expected);
    assert_eq!(expected, vec![0.0002, 0.0004, 0.0008]);
}

/// A 400 is the service refusing the request itself, so the same bytes would be refused again: no retry
/// (`agent.Agent._send_once` — every status below 500 that is not 408/409/429 is final).
#[tokio::test]
async fn a_400_fails_immediately_without_a_retry() {
    let srv = SequencedServer::start(vec![
        Script::json(r#"{"error":{"message":"bad input","code":"invalid_request_error"}}"#).status(400),
        Script::json(r#"{"ok":true}"#),
    ])
    .await;

    let log = RetryLog::default();
    let err = post_json_with(srv.url(), &[], br#"{}"#.to_vec(), &tight(4), Some(&log))
        .await
        .expect_err("a 400 is final");

    assert_eq!(err.status(), 400);
    assert_eq!(err.code(), Some("invalid_request_error"));
    // One request only: the 200 waiting behind it is never reached.
    assert_eq!(srv.request_count(), 1);
    assert!(log.events().is_empty());
}

/// A code in `NON_RETRYABLE_CODES` wins over a retryable status, so a 429 that says the quota is gone is final
/// (`agent.NON_RETRYABLE_CODES` composes exactly these two conditions).
#[tokio::test]
async fn a_429_with_a_non_retryable_code_is_final() {
    let srv = SequencedServer::start(vec![
        Script::json(r#"{"error":{"code":"insufficient_quota"}}"#).status(429),
        Script::json(r#"{"ok":true}"#),
    ])
    .await;

    let err = post_json_with(srv.url(), &[], br#"{}"#.to_vec(), &tight(4), None)
        .await
        .expect_err("quota exhaustion is not fixed by waiting");

    assert_eq!(err.status(), 429);
    assert_eq!(err.code(), Some("insufficient_quota"));
    assert_eq!(srv.request_count(), 1);
}

/// The plain `post_json` entry point retries with its own default policy, so a caller that spells nothing still
/// gets the upstream behaviour. One 5xx with `Retry-After: 0` keeps the test fast — that is the retry the request
/// layer owns (`agent.Agent._send_once`), unlike a 429.
#[tokio::test]
async fn post_json_retries_with_the_default_policy() {
    let srv = SequencedServer::start(vec![
        Script::json(r#"{}"#).status(503).header("Retry-After", "0"),
        Script::json(r#"{"attempt":2}"#),
    ])
    .await;
    let reply = post_json(srv.url(), &[], br#"{}"#.to_vec()).await.expect("retried");
    assert_eq!(reply.json().expect("JSON")["attempt"], 2);
    assert_eq!(srv.request_count(), 2);
}

// ----------------------------------------------------------------------------------------------------------------- //
// Headers.
// ----------------------------------------------------------------------------------------------------------------- //

/// The two headers every provider request carries, compared field by field.
///
/// `providers._post` and providers.Chat.strip_reasoning build `{"Content-Type": "application/json"}`; `_post` adds the `User-Agent`
/// (`providers.Chat.strip_reasoning`, `agent.user_agent = f"freehand/{VERSION}"` at `agent.VERSION`) and 0.1.3 no longer
/// sends `Accept` at all.
#[tokio::test]
async fn the_request_carries_the_upstream_headers_field_by_field() {
    let srv = FakeServer::start(Script::json(r#"{"ok":true}"#)).await;

    let reply = post_json(
        srv.url(),
        &[("Authorization".to_string(), "Bearer sk-test".to_string())],
        br#"{"model":"m"}"#.to_vec(),
    )
    .await
    .expect("200");

    assert!(reply.status.is_success());
    assert!(srv.wait_for_requests(1, Duration::from_secs(5)).await);
    let request = srv.request_text(0).expect("the request is UTF-8");

    // The request line: POST to the url's path, HTTP/1.1.
    assert_eq!(request_line(&request), "POST / HTTP/1.1");

    // Content-Type as upstream spells it; the wire also carries reqwest's seeded `Accept: */*`, a documented
    // transport-library deviation (U-7) — the provider list itself has no `Accept` any more.
    assert_eq!(header(&request, "Content-Type").as_deref(), Some("application/json"));
    assert_eq!(header(&request, "Accept").as_deref(), Some("*/*"));

    // The User-Agent: `freehand/<VERSION>`, the running code's version, typed out again on purpose.
    let sent_agent = header(&request, "User-Agent").expect("a User-Agent is sent");
    assert_eq!(sent_agent, UPSTREAM_USER_AGENT);
    assert_eq!(USER_AGENT, UPSTREAM_USER_AGENT);

    // A caller's own header rides along, and the body is the bytes given, with its length.
    assert_eq!(header(&request, "Authorization").as_deref(), Some("Bearer sk-test"));
    assert_eq!(header(&request, "Content-Length").as_deref(), Some("13"));
    assert!(request.ends_with(r#"{"model":"m"}"#));
}

/// A body that is not JSON is reported, not panicked on (`agent.Agent.call_model`).
#[tokio::test]
async fn a_non_javascript_body_is_a_reported_error() {
    let srv = FakeServer::start(Script::json("not json")).await;
    let reply = post_json(srv.url(), &[], br#"{}"#.to_vec())
        .await
        .expect("a 200 is a 200");
    let err = reply.json().expect_err("not JSON");
    assert_eq!(err.status(), 200);
    assert!(err.body().contains("could not be parsed"), "got {}", err.body());
}

// ----------------------------------------------------------------------------------------------------------------- //
// Streams.
// ----------------------------------------------------------------------------------------------------------------- //

/// A reply cut off after its headers is a `StreamInterrupted`, and it is **not** retried by the transport:
/// upstream only reconnects a lost connection *before* the response started (`agent.StreamInterrupted`, which is what
/// makes `StreamInterrupted` a call-layer decision rather than a transport one).
#[tokio::test]
async fn an_interrupted_stream_is_not_retried() {
    // Long enough that the truncated reply still carries a complete head: that is what makes this an interrupted
    // body rather than a lost connection, which *would* be retried.
    let body = "event: response.output_text.delta\ndata: {\"delta\":\"hello\"}\n\n".repeat(20);
    let srv = FakeServer::start(Script::sse(body).truncate_at(220)).await;

    let (status, headers, stream) = post_stream_with(srv.url(), &[], br#"{"stream":true}"#.to_vec(), &tight(4), None)
        .await
        .expect("the headers arrived");

    assert_eq!(status.as_u16(), 200);
    assert_eq!(
        headers.get("content-type").map(|value| value.to_str().unwrap()),
        Some("text/event-stream")
    );

    // Draining the stream reaches the interruption.
    let mut stream = std::pin::pin!(stream);
    let mut failure = None;
    let mut chunks = 0usize;
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        chunks += 1;
        if let Err(err) = chunk {
            failure = Some(err);
            break;
        }
    }
    let failure = failure.expect("the body stops short of its Content-Length");

    match &failure {
        BodyError::Interrupted(message) => {
            assert!(message.contains("cut before the reply was finished"), "got {message}")
        }
        other => panic!("a lost body is an interruption, not a service failure: {other}"),
    }
    // The point of the test: an interruption is thrown away, never re-issued behind the caller's back.
    assert!(!failure.is_retryable());
    assert_eq!(
        srv.requests().len(),
        1,
        "an interrupted stream must not open a second connection"
    );
    assert!(chunks >= 1);
}

/// A stream that completes hands back its bytes untouched, so the SSE parser sees exactly what was sent.
#[tokio::test]
async fn a_completed_stream_yields_its_bytes() {
    let body = "event: response.completed\ndata: {\"type\":\"response.completed\"}\n\n";
    let srv = FakeServer::start(Script::sse(body)).await;

    let (status, _headers, stream) = post_stream_with(srv.url(), &[], br#"{"stream":true}"#.to_vec(), &tight(4), None)
        .await
        .expect("200");

    assert_eq!(status.as_u16(), 200);
    let mut collected = Vec::new();
    let mut stream = std::pin::pin!(stream);
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        collected.extend_from_slice(&chunk.expect("no interruption"));
    }
    assert_eq!(String::from_utf8(collected).expect("UTF-8"), body);
}

/// A stream-level failure is a different animal: the service said it failed, and upstream retries it
/// (`agent.Agent.call_model`), unlike an interruption.
#[tokio::test]
async fn a_stream_failure_is_retryable_where_an_interruption_is_not() {
    let failure = BodyError::Failure {
        code: Some("server_error".to_string()),
        body: r#"{"error":{"code":"server_error"}}"#.to_string(),
    };
    assert!(failure.is_retryable());

    // The two codes that need the service to also say when (`agent.Agent.call_model`).
    let overloaded = BodyError::Failure {
        code: Some("server_overloaded".to_string()),
        body: "{}".to_string(),
    };
    assert!(!overloaded.is_retryable());

    // A quota code is final even inside a stream.
    let quota = BodyError::Failure {
        code: Some("insufficient_quota".to_string()),
        body: "{}".to_string(),
    };
    assert!(!quota.is_retryable());

    // Converting to the provider error uses the upstream statuses (`agent.Agent.call_model`): only the ChatGPT usage-limit
    // code becomes a 429, every other stream failure is a 200 with the service's own body.
    let usage_limit = BodyError::Failure {
        code: Some("subscription_sharing_usage_limit_exceeded".to_string()),
        body: "{}".to_string(),
    };
    assert_eq!(freehand_providers::ModelError::from(usage_limit).status(), 429);
    assert_eq!(freehand_providers::ModelError::from(quota).status(), 200);
    assert_eq!(freehand_providers::ModelError::from(failure).status(), 200);
    assert_eq!(
        freehand_providers::ModelError::from(BodyError::Interrupted("gone".into())).status(),
        200
    );
}
