use super::*;

#[test]
fn truncation_counts_characters_not_bytes() {
    assert_eq!(truncate_middle("abcdefg", 6, None), "abc\n…[1 chars truncated]…\nefg");
    assert_eq!(
        truncate_middle("abcdefghij", 6, Some("/x/o.txt")),
        "abc\n…[4 chars truncated; full output: /x/o.txt]…\nhij"
    );
    assert_eq!(
        truncate_middle("中文字符串测试内容", 7, Some("/x/o.txt")),
        "中文字\n…[2 chars truncated; full output: /x/o.txt]…\n测试内容"
    );
    assert_eq!(truncate_middle("abcdef", 6, None), "abcdef");
    assert_eq!(truncate_middle("abcdef", 0, None), "abcdef");
    assert_eq!(truncate_middle("abcdefg", -1, None), "abcdefg");
    assert_eq!(truncate_middle("abcdef", 5, None), "ab\n…[1 chars truncated]…\ndef");
}

#[test]
fn error_bodies_unwrap_the_way_python_does() {
    assert_eq!(error_detail(r#"{"error": {"message": "boom", "type": "x"}}"#), "boom");
    assert_eq!(error_detail(r#"{"error": "plain string error"}"#), "plain string error");
    assert_eq!(
        error_detail(r#"[{"error": {"message": "google style"}}]"#),
        "google style"
    );
    assert_eq!(error_detail(r#"{"message": "top message"}"#), "top message");
    assert_eq!(error_detail(r#"{"detail": "detail msg"}"#), "detail msg");
    assert_eq!(error_detail(r#"{"error": {"detail": "inner detail"}}"#), "inner detail");
    assert_eq!(
        error_detail("<html><head><title>502 Bad Gateway</title></head><body>x</body></html>"),
        "502 Bad Gateway"
    );
    assert_eq!(error_detail("<html><body><h1>oops</h1></body></html>"), "oops");
    assert_eq!(
        error_detail(
            r#"{"error":"litellm.APIError: failed {\"error\": {\"message\": \"quota exceeded\"}} model group failed"}"#
        ),
        "quota exceeded"
    );
    assert_eq!(error_detail(""), "no details");
    assert_eq!(error_detail("not json at all"), "not json at all");
}

#[test]
fn retry_backoff_skeleton_is_exact_and_jitter_stays_in_range() {
    let expected: [f64; 6] = [0.2, 0.4, 0.8, 1.6, 3.2, 6.4];
    for (attempt, value) in expected.iter().enumerate() {
        assert_eq!(retry_delay_base(attempt as i64).to_bits(), value.to_bits());
    }
    assert_eq!(retry_delay_base(40).to_bits(), 858_993_459.2f64.to_bits());
    for attempt in 0..6 {
        for unit in [0.0, 0.5, 0.999_999] {
            let delay = retry_delay(attempt, || unit);
            let base = retry_delay_base(attempt);
            assert!(
                (0.9 * base..=1.1 * base).contains(&delay),
                "attempt={attempt} unit={unit}"
            );
        }
    }
}

#[test]
fn context_overflow_matches_the_runtime_phrases_and_rate_limits_win() {
    for body in [
        r#"{"error":{"message":"maximum context length exceeded"}}"#,
        "The input token count (130000) exceeds the model token limit (128000)",
        "Please reduce the length of the messages and try again.",
        "This model's maximum context window exceeds the limit",
    ] {
        assert!(context_overflow(body), "{body}");
    }
    for body in [
        r#"{"error":{"message":"HTTP 413 request entity too large"}}"#,
        "Too many requests: maximum context length exceeded? retry later",
        "the service is temporarily unavailable",
    ] {
        assert!(!context_overflow(body), "{body}");
    }
}

/// A gateway can nest the service body inside its own message. `error_detail`/`innermost` call each other once per
/// layer, so the recursion is capped: past the limit the text is returned as it is instead of growing the stack.
///
/// The nesting is built by wrapping (each level escapes the previous one, so the text doubles), which is why a
/// real body only reaches a dozen layers — the cap is a backstop, not the working limit.
#[test]
fn a_deeply_nested_error_body_does_not_overflow_the_stack() {
    let mut body = "the gateway refused".to_string();
    for _ in 0..12 {
        body = format!(r#"{{"error":{:?}}}"#, body);
    }
    let detail = error_detail(&body);
    assert!(!detail.is_empty());
    assert!(detail.chars().count() <= 400, "{}", detail.chars().count());
    // Two layers is what a real gateway sends, and it still surfaces the innermost sentence.
    let two = r#"{"error":"{\"error\":\"the service refused\"}"}"#;
    assert_eq!(error_detail(two), "the service refused");
}
