use super::*;

#[test]
fn the_user_agent_is_freehand_slash_the_running_version() {
    // `agent.user_agent = f"freehand/{VERSION}"` (`agent.VERSION`); VERSION is the workspace version, so the
    // header follows the code, not the session metadata.
    assert_eq!(USER_AGENT, concat!("freehand/", env!("CARGO_PKG_VERSION")));
}

#[test]
fn every_request_carries_two_headers_and_a_caller_can_override_one() {
    let headers = build_headers(&[("Authorization".to_string(), "Bearer t".to_string())]).unwrap();
    assert_eq!(headers.get(CONTENT_TYPE).unwrap(), "application/json");
    assert_eq!(headers.get(USER_AGENT_NAME).unwrap(), USER_AGENT);
    assert_eq!(headers.get("authorization").unwrap(), "Bearer t");
    // 0.1.3 deleted `Accept` from the provider header lists, and `_post` never added one.
    assert_eq!(headers.get("accept"), None);

    // A caller's own User-Agent wins, which is how a provider route bends the default.
    let overridden = build_headers(&[("User-Agent".to_string(), "other".to_string())]).unwrap();
    assert_eq!(overridden.get(USER_AGENT_NAME).unwrap(), "other");
}

#[test]
fn an_illegal_header_is_an_error_not_a_panic() {
    assert!(build_headers(&[("bad header".to_string(), "x".to_string())]).is_err());
    assert!(build_headers(&[("x".to_string(), "bad\nvalue".to_string())]).is_err());
}

#[test]
fn the_policy_waits_the_skeleton_and_prefers_retry_after() {
    let policy = RetryPolicy {
        max_retries: 4,
        scale: 1.0,
        jitter: false,
    };
    assert_eq!(policy.wait(0, None), 0.2);
    assert_eq!(policy.wait(1, None), 0.4);
    assert_eq!(policy.wait(2, None), 0.8);
    // The service's own wait wins over the skeleton.
    assert_eq!(policy.wait(9, Some(0.0)), 0.0);
    assert_eq!(policy.wait(9, Some(12.0)), 12.0);
    // A jittered wait stays inside the [0.9, 1.1] band of the skeleton.
    let jittered = RetryPolicy { jitter: true, ..policy };
    for _ in 0..50 {
        let wait = jittered.wait(0, None);
        assert!((0.18..=0.22).contains(&wait), "got {wait}");
    }
}

/// `providers.response_timeout`:
/// `max(0.001, float(300000 if value is None else value) / 1000)`, in seconds.
/// R7-13: a TLS client that cannot be built is an error, never a silent `unwrap_or_default()` fallback to a
/// default reqwest client (which would follow redirects and lose TLS 1.2+/timeout constraints).
#[test]
fn a_client_that_cannot_be_built_is_an_error_not_a_default_client() {
    let bad = rustls::pki_types::CertificateDer::from(vec![0u8; 32]);
    let err = build_client_with_roots(Duration::from_secs(5), std::slice::from_ref(&bad))
        .expect_err("an unusable root must fail the build instead of yielding a default client");
    assert_eq!(err.status(), 0);
    assert_eq!(err.code(), Some(SSL_CERT_CODE));
    assert!(
        err.body().starts_with("the TLS client could not be configured:"),
        "{}",
        err.body()
    );
}

/// R7-13/R7-15 regression: the client the transport builds keeps `Policy::none()` (a 3xx is returned, not
/// followed) and does not silently lose its invariants.
#[tokio::test(flavor = "multi_thread")]
async fn the_transport_client_reports_a_redirect_instead_of_following_it() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        let mut chunk = [0u8; 1024];
        while !head.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            head.extend_from_slice(&chunk[..read]);
        }
        let reply = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(reply.as_bytes()).await;
        let _ = stream.shutdown().await;
    });
    let response = client(Duration::from_secs(5))
        .expect("the transport client builds with the default roots")
        .post(format!("http://127.0.0.1:{port}/v1/test"))
        .body("{}")
        .send()
        .await
        .expect("the 302 response is returned");
    assert_eq!(response.status().as_u16(), 302);
    let _ = server.await;
}

/// R7-15 decision: the 300 s `Retry-After` cap and the 3600 s idle-timeout cap are intentional hardening
/// (upstream has no upper bound). Pinned here and registered for `docs/18`.
#[test]
fn retry_after_and_stream_idle_timeout_caps_are_pinned() {
    use serde_json::json;

    assert_eq!(retry::MAX_RETRY_AFTER_SECS, 300.0);
    assert_eq!(MAX_RESPONSE_TIMEOUT_SECS, 3600.0);
    let headers = vec![("Retry-After".to_string(), "600".to_string())];
    assert_eq!(retry::retry_after(&headers), Some(300.0));
    let policy = RetryPolicy {
        max_retries: 4,
        scale: 1.0,
        jitter: false,
    };
    assert_eq!(policy.wait(0, Some(600.0)), 300.0);
    // Values below the cap are honoured unchanged.
    assert_eq!(policy.wait(0, Some(120.0)), 120.0);
    assert_eq!(
        response_timeout(Some(&json!({"stream_idle_timeout_ms": 7_200_000}))),
        3600.0
    );
    assert_eq!(
        response_timeout(Some(&json!({"stream_idle_timeout_ms": 600_000}))),
        600.0
    );
}

#[test]
fn the_read_timeout_is_the_sessions_stream_idle_timeout_with_a_millisecond_floor() {
    use serde_json::json;

    // No config at all, and no key in one: the 300 s constant.
    assert_eq!(response_timeout(None), 300.0);
    assert_eq!(response_timeout(Some(&json!({}))), 300.0);
    // `null` is Python's `None`, so it is the default too, not zero.
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": null}))), 300.0);
    // A number is milliseconds -> seconds.
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": 1_000}))), 1.0);
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": 2_500}))), 2.5);
    // `max(0.001, …)`: zero and negatives clamp to one millisecond instead of failing every call instantly.
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": 0}))), 0.001);
    assert_eq!(
        response_timeout(Some(&json!({"stream_idle_timeout_ms": -5_000}))),
        0.001
    );
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": 0.5}))), 0.001);
    // `float(x)`: a numeric string parses (Python would accept it), a boolean is 1/0.
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": "4000"}))), 4.0);
    assert_eq!(response_timeout(Some(&json!({"stream_idle_timeout_ms": true}))), 0.001);
    // A type `float()` rejects falls back to the default instead of failing the call.
    assert_eq!(
        response_timeout(Some(&json!({"stream_idle_timeout_ms": {"ms": 1}}))),
        300.0
    );
    assert_eq!(
        response_timeout(Some(&json!({"stream_idle_timeout_ms": "soon"}))),
        300.0
    );
}

/// A `Retry-After` on the reply is read before the body is consumed, and lands on the error the caller keeps.
#[test]
fn the_retry_after_of_a_reply_is_read_from_any_header_spelling() {
    let mut headers = HeaderMap::new();
    headers.insert("retry-after", HeaderValue::from_static("7"));
    assert_eq!(retry_after_of(&headers), Some(7.0));

    let mut none = HeaderMap::new();
    none.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    assert_eq!(retry_after_of(&none), None);
}

/// `agent.refused_here`: only an address on this machine gets the three-try sentence.
#[test]
fn only_an_address_on_this_machine_is_a_local_refusal() {
    for url in [
        "http://localhost:4000/v1",
        "http://127.0.0.1:4000/v1",
        "http://127.9.8.7/v1",
        "http://[::1]:4000/v1",
        "http://0.0.0.0:8080/v1",
    ] {
        assert!(local_refused_address(url), "{url}");
    }
    for url in [
        "https://api.openai.com/v1",
        "http://192.168.1.4:4000/v1",
        "http://example.test/v1",
    ] {
        assert!(!local_refused_address(url), "{url}");
    }
    assert_eq!(
        local_refused_message("http://127.0.0.1:4000/v1"),
        "nothing is listening at 127.0.0.1:4000 (the connection was refused). That address is on this \
             machine: start the server there (a gateway such as LiteLLM, or Ollama), or point api_base at the \
             right port. Not retried for longer, because waiting does not start a server"
    );
}

/// A URL that happens to contain "certificate" must not turn an ordinary connection failure into the terminal
/// `ssl_cert` verdict: the typed rustls error chain is checked first and the text fallback strips the URL/host.
#[test]
fn a_url_containing_certificate_is_not_mistaken_for_a_tls_failure() {
    let url = "https://cdn.example.test/certificate/v1";
    let text = format!("error sending request for url ({url}): connection closed before message completed");
    let cleaned = error_text_without_url(&text, Some(url)).to_lowercase();
    assert!(!cleaned.contains("certificate"), "{cleaned}");
    assert!(cleaned.contains("<url>"), "{cleaned}");
    // A real certificate failure keeps its wording once the URL is removed.
    let real = format!(
        "error sending request for url ({url}): error trying to connect: invalid peer certificate: UnknownIssuer"
    );
    let cleaned = error_text_without_url(&real, Some(url)).to_lowercase();
    assert!(cleaned.contains("certificate"), "{cleaned}");
    // A host name with "certificate" in it is removed too.
    let host_url = "https://certificate.example.test/v1";
    let dns = "dns error for certificate.example.test: failed to lookup address information";
    let cleaned = error_text_without_url(dns, Some(host_url)).to_lowercase();
    assert!(!cleaned.contains("certificate"), "{cleaned}");
}

/// The typed rustls error chain is recognised directly, including the `io::Error` wrapper hyper-rustls uses.
#[test]
fn a_rustls_certificate_error_is_recognised_through_the_source_chain() {
    let tls = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
    assert!(is_certificate_source(&tls));
    let wrapped = std::io::Error::new(std::io::ErrorKind::InvalidData, tls);
    assert!(is_certificate_source(&wrapped));
    assert!(!is_certificate_source(&rustls::Error::DecryptError));
}

/// End to end with a real reqwest error: a refused connection on a URL whose path says "certificate" stays a
/// plain transport failure, not `ssl_cert`.
#[tokio::test]
async fn a_connection_error_on_a_certificate_url_is_not_marked_ssl_cert() {
    let client = reqwest::Client::builder().no_proxy().build().expect("client");
    let err = client
        .get("http://127.0.0.1:1/certificate")
        .send()
        .await
        .expect_err("nothing listens on the discard port");
    assert!(!is_certificate_error(&err), "{err}");
}

/// Regression: the production client passes `max_retries: 0`. The local-refused rule must still get its three
/// attempts and return the dedicated marker (otherwise the turn's connection layer retries forever).
#[tokio::test]
async fn production_reqwest_turns_a_refused_loopback_port_into_the_local_refused_marker() {
    use crate::send::{HttpOnce, ReqwestHttp};

    let url = "http://127.0.0.1:1/v1/chat/completions";
    assert!(local_refused_address(url));
    let http = ReqwestHttp::new(serde_json::json!({}));
    let error = http
        .post(url, vec![], b"{}".to_vec())
        .await
        .expect_err("nothing listens on the discard port");
    assert_eq!(error.status(), 0);
    assert_eq!(
        error.code(),
        Some(LOCAL_REFUSED_CODE),
        "the real reqwest source chain must be recognised as a refusal, got body {:?}",
        error.body()
    );
    let message = error.display_message();
    assert!(message.contains("nothing is listening at 127.0.0.1:1"), "{message}");
    assert!(message.contains("Not retried for longer"), "{message}");
}

/// A reply stream of newline-free bytes used to grow `StallStream::observed` without bound until a newline
/// arrived. The buffer is now capped at the SSE frame limit: past it the bytes count as reply data (deadline
/// reset) and the buffer is dropped, so it can never grow past the cap.
#[tokio::test]
async fn stall_stream_bounds_its_observed_buffer_for_newline_free_chunks() {
    let inner: Pin<Box<dyn Stream<Item = Result<Vec<u8>, BodyError>> + Send>> = Box::pin(futures_util::stream::empty());
    let mut stall = StallStream::new(inner, Duration::from_secs(60));
    let chunk = vec![b'x'; 64 * 1024];
    let mut total = 0usize;
    while total < crate::sse::MAX_FRAME_BYTES + chunk.len() {
        stall.note_reply_data(&chunk);
        total += chunk.len();
        assert!(
            stall.observed.len() <= crate::sse::MAX_FRAME_BYTES,
            "observed grew to {} bytes",
            stall.observed.len()
        );
    }
    // Exceeding the cap drops the buffered bytes (it was treated as reply data, not kept for a later newline).
    assert!(stall.observed.is_empty());
    // A single oversized chunk is bounded the same way.
    let huge = vec![b'x'; crate::sse::MAX_FRAME_BYTES + 1];
    stall.note_reply_data(&huge);
    assert!(stall.observed.is_empty());
    // A normal complete line is still drained as before.
    stall.note_reply_data(b"data: {\"type\":\"response.completed\"}\n");
    assert!(stall.observed.is_empty());
}
