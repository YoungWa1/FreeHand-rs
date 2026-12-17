//! Regression tests for the X line-audit fixes (R3 network bounds).

use freehand_providers::retry::{retry_after, MAX_RETRY_AFTER_SECS};
use freehand_providers::transport::{response_timeout, RetryPolicy};
use serde_json::json;

#[test]
fn retry_after_is_bounded_and_never_exceeds_the_cap() {
    for raw in ["1e300", "1e20", "999999999", "3600"] {
        let headers = vec![("Retry-After".to_string(), raw.to_string())];
        let secs = retry_after(&headers).unwrap_or_else(|| panic!("{raw} parses"));
        assert!(
            secs.is_finite() && (0.0..=MAX_RETRY_AFTER_SECS).contains(&secs),
            "{raw} -> {secs}"
        );
    }
    let headers = vec![("Retry-After".to_string(), "7".to_string())];
    assert_eq!(retry_after(&headers), Some(7.0));
    let wait = RetryPolicy::default().wait(0, Some(1e300));
    assert!(wait.is_finite() && wait <= MAX_RETRY_AFTER_SECS, "{wait}");
}

#[test]
fn stream_idle_timeout_is_bounded_and_finite() {
    for value in [json!(1e300), json!("1e300"), json!("inf"), json!(-5), json!(0)] {
        let timeout = response_timeout(Some(&json!({ "stream_idle_timeout_ms": value })));
        assert!(
            timeout.is_finite() && (0.001..=3600.0).contains(&timeout),
            "{value} -> {timeout}"
        );
    }
    assert_eq!(response_timeout(None), 300.0);
}
