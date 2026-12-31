use super::*;

#[test]
fn display_keeps_the_http_prefix_and_cuts_the_body() {
    let e = ModelError::new(429, "x".repeat(3000));
    assert!(e.display_message().starts_with("HTTP 429: "));
    assert_eq!(e.display_message().chars().count(), "HTTP 429: ".len() + 2000);
    let none = ModelError::new(0, "the connection failed");
    assert_eq!(none.display_message(), "the connection failed");
}

#[test]
fn error_codes_skip_falsy_values() {
    assert_eq!(
        error_code(r#"{"error":{"code":"insufficient_quota"}}"#).as_deref(),
        Some("insufficient_quota")
    );
    assert_eq!(
        error_code(r#"{"error":{"type":"invalid_request_error"}}"#).as_deref(),
        Some("invalid_request_error")
    );
    assert_eq!(error_code(r#"{"error":{"code":0}}"#), None);
    assert_eq!(error_code(r#"{"error":{"code":""}}"#), None);
    assert_eq!(error_code("not json"), None);
}

#[test]
fn a_stream_failure_keeps_message_code_body_and_wait_apart() {
    let body = r#"{"error": {"code": "rate_limit_exceeded", "message": "slow down"}}"#;
    let failure = StreamFailure::new(Some("rate_limit_exceeded".into()), body);

    // Round trip: the rendered line is upstream's `f"{code or 'error'}: {body[:2000]}"` (`providers._StallWatch.error`).
    assert_eq!(failure.message, format!("rate_limit_exceeded: {body}"));
    assert_eq!(failure.to_string(), failure.message);
    // …and the three parts it was rendered from are still there, each on its own.
    assert_eq!(failure.code.as_deref(), Some("rate_limit_exceeded"));
    assert_eq!(failure.body, body);
    assert_eq!(failure.retry_after, None);

    // No code: the line says `error`, the field says `None`.
    let unnamed = StreamFailure::new(None, "boom");
    assert_eq!(unnamed.message, "error: boom");
    assert_eq!(unnamed.code, None);
    assert_eq!(unnamed.body, "boom");
    // An empty code is falsy upstream and also renders as `error`.
    assert_eq!(
        StreamFailure::new(Some(String::new()), "boom").to_string(),
        "error: boom"
    );
}

#[test]
fn the_message_still_cuts_the_body_at_2000_characters() {
    let failure = StreamFailure::new(Some("server_error".into()), "x".repeat(3000));
    assert_eq!(failure.message.chars().count(), "server_error: ".len() + 2000);
    // The whole body is kept, not the cut copy: the request-side check (`"stream_options" in exc.body`) and the
    // retry rule read the field.
    assert_eq!(failure.body.chars().count(), 3000);
}

#[test]
fn context_overflow_is_classified_from_the_code_or_the_service_body() {
    assert!(ModelError::new(400, r#"{"error":{"code":"context_length_exceeded"}}"#).is_context_overflow());
    assert!(ModelError::new(500, r#"{"error":{"message":"maximum context length exceeded"}}"#).is_context_overflow());
    assert!(!ModelError::new(500, r#"{"error":{"message":"request entity too large"}}"#).is_context_overflow());
    assert!(!ModelError::new(429, "too many requests; maximum context length exceeded").is_context_overflow());
}

#[test]
fn the_stream_s_own_retry_after_ms_is_read_from_the_body() {
    let failure = StreamFailure::new(
        Some("server_overloaded".into()),
        r#"{"type": "error", "error": {"retry_after_ms": 1500}}"#,
    );
    assert_eq!(failure.retry_after, Some(1.5));
    // `_retry_after` semantics: a negative wait clamps to zero, a non-finite one is no advice.
    let negative = StreamFailure::new(None, r#"{"error": {"retry_after_ms": -500}}"#);
    assert_eq!(negative.retry_after, Some(0.0));
    let infinite = StreamFailure::new(None, r#"{"error": {"retry_after_ms": 1e999}}"#);
    assert_eq!(infinite.retry_after, None);
    // Malformed bodies are not an error: they simply carry no wait.
    assert_eq!(StreamFailure::new(None, "not json").retry_after, None);
}

#[test]
fn a_header_wait_fills_a_missing_retry_after_only() {
    // `Retry-After: 7`: the transport's second source (`providers._StallWatch._run`).
    let headers = vec![("Retry-After".to_string(), "7".to_string())];
    let mut failure = StreamFailure::new(Some("server_overloaded".into()), "overloaded");
    failure.fill_retry_after(crate::retry::retry_after(&headers));
    assert_eq!(failure.retry_after, Some(7.0));

    // A wait the stream itself carried wins; the header is the fallback, never an override.
    let mut streamed = StreamFailure::new(
        Some("server_overloaded".into()),
        r#"{"error": {"retry_after_ms": 1500}}"#,
    );
    streamed.fill_retry_after(Some(7.0));
    assert_eq!(streamed.retry_after, Some(1.5));
}

/// `HTTPStatusError.retry_after` (`providers.HTTPStatusError`) has a home on the error now: a 429's `Retry-After` no
/// longer disappears when the reply is turned into a `ModelError`.
#[test]
fn a_model_error_carries_the_retry_after_the_reply_asked_for() {
    // Constructed without advice: the field is `None`, not a zero wait.
    let plain = ModelError::new(429, r#"{"error":{"code":"rate_limit_exceeded"}}"#);
    assert_eq!(plain.retry_after(), None);
    assert_eq!(plain.code(), Some("rate_limit_exceeded"), "the code is still read");

    // The transport fills the header's value in, and the getter and the field agree.
    let waited = plain.clone().with_retry_after(Some(2.5));
    assert_eq!(waited.retry_after(), Some(2.5));
    // The three earlier parts are untouched by the builder.
    assert_eq!(waited.status(), 429);
    assert_eq!(waited.code(), Some("rate_limit_exceeded"));
    assert_eq!(waited.body(), plain.body());
    // A zero wait is a real wait (`Retry-After: 0`), distinct from no advice.
    assert_eq!(plain.clone().with_retry_after(Some(0.0)).retry_after(), Some(0.0));
    // Displaying the error does not depend on the wait.
    assert_eq!(waited.display_message(), plain.display_message());
}

/// `error_code` reads the error body through typed structs; the wire shapes below are the ones the old
/// `Value` walk handled and the ones the number matrix warns about. `1.0`/`1e3` are *not* integers for
/// `as_i64`, but a truthy numeric code keeps its raw literal; `0`, `0.0`, `1e-400` and `1e999` are falsy;
/// a bool code is skipped; an array `error` is not an object and falls through to the bare top-level `code`.
#[test]
fn error_code_reads_typed_scalars_and_truthiness_like_the_old_walk() {
    let rows: &[(&str, Option<&str>)] = &[
        (r#"{"error":{"code":123}}"#, Some("123")),
        (r#"{"error":{"code":9007199254740993}}"#, Some("9007199254740993")),
        (r#"{"error":{"type":1e3}}"#, Some("1e+3")),
        (r#"{"error":{"code":1.0}}"#, Some("1.0")),
        (r#"{"error":{"code":1e999}}"#, None),
        (r#"{"error":{"code":0}}"#, None),
        (r#"{"error":{"code":0.0}}"#, None),
        (r#"{"error":{"code":-0.0}}"#, None),
        (r#"{"error":{"code":0,"type":"t"}}"#, Some("t")),
        (r#"{"error":{"code":0.0,"type":"t"}}"#, Some("t")),
        (r#"{"error":{"code":true,"type":"t"}}"#, Some("t")),
        (r#"{"error":{"code":true}}"#, None),
        (r#"{"error":{"code":""}}"#, None),
        (r#"{"error":{"code":[],"type":"t"}}"#, Some("t")),
        (r#"{"error":[1],"code":"top"}"#, Some("top")),
        (r#"{"error":[1]}"#, None),
        (r#"{"error":"boom","code":"top"}"#, Some("top")),
        (r#"{"error":"boom"}"#, None),
        (r#"{"error":{"code":"a"},"code":"top"}"#, Some("a")),
        (r#"{"error":null,"code":"top"}"#, Some("top")),
        (r#"{"error":{},"code":"top"}"#, Some("top")),
        (r#"{"code":42}"#, Some("42")),
        (r#"{"code":0}"#, None),
    ];
    for (body, expected) in rows {
        assert_eq!(error_code(body).as_deref(), *expected, "error_code({body})");
    }
}

/// `retry_after_from_body` deserialises the envelope, both `retry_after_ms` spellings and the
/// number/string/bool leaves as typed structs. These rows pin the shapes where a naive `f64` field would
/// fail (`1e3`, `1e999`, 30-digit integers) and where the Python `error or data` fallback decides which
/// member is read (`error: false`, `0.0`, `{}`, `""` fall back; a truthy non-object does not).
#[test]
fn retry_after_reads_typed_leaves_and_the_error_or_data_fallback() {
    let rows: &[(&str, Option<f64>)] = &[
        (r#"{"error":{"retry_after_ms":1500}}"#, Some(1.5)),
        (r#"{"error":{"retry_after_ms":1500.0}}"#, Some(1.5)),
        (r#"{"error":{"retry_after_ms":1e3}}"#, Some(1.0)),
        (r#"{"error":{"retry_after_ms":"1500"}}"#, Some(1.5)),
        (r#"{"error":{"retry_after_ms":" 1500 "}}"#, Some(1.5)),
        (r#"{"error":{"retry_after_ms":"1.5"}}"#, Some(0.0015)),
        (r#"{"error":{"retry_after_ms":"soon"}}"#, None),
        (r#"{"error":{"retry_after_ms":true}}"#, Some(0.001)),
        (r#"{"error":{"retry_after_ms":false}}"#, Some(0.0)),
        (r#"{"error":{"retry_after_ms":-500}}"#, Some(0.0)),
        (r#"{"error":{"retry_after_ms":-0.0}}"#, Some(0.0)),
        (r#"{"error":{"retry_after_ms":1e999}}"#, None),
        (r#"{"error":{"retry_after_ms":1e309}}"#, None),
        (r#"{"error":{"retry_after_ms":1e308}}"#, Some(300.0)), // clamped to MAX_RETRY_AFTER_SECS
        (r#"{"error":{"retry_after_ms":null}}"#, None),
        (r#"{"error":{"retry_after_ms":[]}}"#, None),
        (r#"{"error":{"retry_after_ms":{}}}"#, None),
        // The nested `error` member wins over a top-level `retry_after_ms`.
        (r#"{"error":{"retry_after_ms":1500},"retry_after_ms":99}"#, Some(1.5)),
        // `error` falsy: `error = data`, so the top-level field is read.
        (r#"{"retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":false,"retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":null,"retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":0,"retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":0.0,"retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":"","retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":{},"retry_after_ms":1500}"#, Some(1.5)),
        (r#"{"error":[],"retry_after_ms":1500}"#, Some(1.5)),
        // `error` present and truthy but not an object: `.get` fails upstream, no wait and no fallback.
        (r#"{"error":"boom","retry_after_ms":1500}"#, None),
        (r#"{"error":["boom"],"retry_after_ms":1500}"#, None),
        (r#"{"error":1.5,"retry_after_ms":1500}"#, None),
        (r#"{"error":true,"retry_after_ms":1500}"#, None),
        (r#"{"error":{"message":"x"},"retry_after_ms":1500}"#, None),
        (r#"{"error":{"retry_after_ms":null},"retry_after_ms":1500}"#, None),
    ];
    for (body, expected) in rows {
        assert_eq!(retry_after_from_body(body), *expected, "retry_after({body})");
    }
}

#[test]
fn model_errors_redact_url_userinfo_before_it_reaches_the_trace_or_the_ui() {
    let error = ModelError::transport(
        "error sending request for url (https://user:secret@gateway.example/v1/models): connection reset",
    );
    assert!(!error.body().contains("secret"), "{}", error.body());
    assert!(error.body().contains("***@gateway.example"), "{}", error.body());
    let parsed = ModelError::new(
        0,
        "failed https://user:pass@gw.test:8443/v1 (mail: someone@example.test)",
    );
    assert!(!parsed.body().contains("pass"), "{}", parsed.body());
    assert!(
        parsed.body().contains("someone@example.test"),
        "plain e-mail addresses stay: {}",
        parsed.body()
    );
}
