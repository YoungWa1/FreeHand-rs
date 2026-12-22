use super::*;

#[test]
fn delay_base_doubles_and_stops_at_the_clamp() {
    assert_eq!(delay_base(0), 0.2);
    assert_eq!(delay_base(1), 0.4);
    assert_eq!(delay_base(2), 0.8);
    assert_eq!(delay_base(3), 1.6);
    assert_eq!(delay_base(4), 3.2);
    // The clamp is at 32, not at 63: one more attempt does not move the value.
    assert_eq!(delay_base(32), 0.2 * 4_294_967_296.0);
    assert_eq!(delay_base(33), delay_base(32));
    // Exact, not just close: the value is a power of two times 0.2.
    assert_eq!(delay_base(40).to_bits(), (0.2f64 * 4_294_967_296.0f64).to_bits());
}

#[test]
fn retryable_statuses_follow_the_two_upstream_gates() {
    // 5xx: `agent.Agent._send_once` retries every status that is not below 500.
    assert!(is_retryable(500, None));
    assert!(is_retryable(502, None));
    assert!(is_retryable(504, None));
    // 429/408/409: `agent.Agent._send_once`.
    assert!(is_retryable(429, None));
    assert!(is_retryable(408, None));
    assert!(is_retryable(409, None));
    // A plain 4xx is the service refusing the request itself.
    assert!(!is_retryable(400, None));
    assert!(!is_retryable(401, None));
    assert!(!is_retryable(403, None));
    assert!(!is_retryable(404, None));
    assert!(!is_retryable(413, None));
}

/// The request loop's own gate (`agent.Agent._send_once`): only `>= 500` may be retried there, and only when the code does
/// not name a failure waiting cannot fix. 408/409/429 belong to the call layer, so the request layer must say no
/// to them even though [`is_retryable`] (that other layer) says yes.
#[test]
fn the_request_layer_retries_5xx_only() {
    assert!(request_retryable(500, None));
    assert!(request_retryable(502, None));
    assert!(request_retryable(503, None));
    assert!(request_retryable(599, None));
    // Everything below 500 is final at this layer, the call-layer statuses included.
    for status in [200, 400, 401, 404, 408, 409, 413, 429] {
        assert!(!request_retryable(status, None), "{status} must not be retried here");
    }
    // A 5xx carrying a final code is still final (`err.code in NON_RETRYABLE_CODES`).
    assert!(!request_retryable(500, Some("invalid_api_key")));
    assert!(!request_retryable(503, Some("insufficient_quota")));
    assert!(request_retryable(500, Some("server_error")));

    // The two predicates differ exactly on the three statuses the call layer owns, which is the whole point of
    // splitting them: 408/409/429 are `is_retryable` but not `request_retryable`.
    for status in [408, 409, 429] {
        assert!(
            is_retryable(status, None) && !request_retryable(status, None),
            "{status}"
        );
    }
    // …and agree on 5xx.
    assert!(is_retryable(500, None) && request_retryable(500, None));
}

#[test]
fn a_non_retryable_code_wins_over_the_status() {
    // A 429 that says the quota is gone is final (`agent.Agent._send_once`, `agent.Agent.call_model`).
    assert!(!is_retryable(429, Some("insufficient_quota")));
    assert!(!is_retryable(500, Some("invalid_api_key")));
    assert!(!is_retryable(200, Some("context_length_exceeded")));
    // A code outside the set leaves the status in charge.
    assert!(is_retryable(429, Some("rate_limit_exceeded")));
    assert!(!is_retryable(400, Some("rate_limit_exceeded")));
}

#[test]
fn the_non_retryable_set_is_the_upstream_one() {
    // Verbatim from `agent.NON_RETRYABLE_CODES`: any drift here changes which failures are final.
    assert_eq!(NON_RETRYABLE_CODES.len(), 19);
    for code in [
        "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_user_not_eligible",
        "subscription_sharing_unsupported_capability",
        "subscription_sharing_route_not_supported",
        "subscription_sharing_invalid_user",
        "chatpass_v2_scope_not_authorized",
        "chatpass_v2_invalid_authorization_context",
        "insufficient_quota",
        "quota_exceeded",
        "usage_limit_reached",
        "billing_hard_limit_reached",
        "invalid_api_key",
        "authentication_error",
        "permission_error",
        "invalid_request_error",
        "context_length_exceeded",
        "model_not_found",
        "content_policy_violation",
        "invalid_prompt",
    ] {
        assert!(NON_RETRYABLE_CODES.contains(&code), "{code} missing");
    }
    assert_eq!(USAGE_LIMIT_CODE, "subscription_sharing_usage_limit_exceeded");
}

#[test]
fn retry_after_reads_seconds() {
    let headers = |name: &str, value: &str| vec![(name.to_string(), value.to_string())];
    assert_eq!(retry_after(&headers("Retry-After", "0")), Some(0.0));
    assert_eq!(retry_after(&headers("retry-after", "1.5")), Some(1.5));
    // Negative clamps to zero (`providers._retry_after`).
    assert_eq!(retry_after(&headers("Retry-After", "-3")), Some(0.0));
    // Non-finite and unparsable are the same answer: no advice.
    assert_eq!(retry_after(&headers("Retry-After", "inf")), None);
    assert_eq!(retry_after(&headers("Retry-After", "nan")), None);
    assert_eq!(retry_after(&headers("Retry-After", "soon")), None);
    assert_eq!(retry_after(&[]), None);
}

#[test]
fn retry_after_reads_http_dates() {
    // A date in the past clamps to zero, exactly like `test_retry_after_accepts_dates_and_rejects_nonfinite_values`
    // in `FreeHand/tests/test_retry.py` (a 1970 date yields 0, not a negative wait).
    let past = vec![("Retry-After".to_string(), "Thu, 01 Jan 1970 00:16:40 GMT".to_string())];
    assert_eq!(retry_after(&past), Some(0.0));

    // A date one hour ahead is clamped to the cap (X B1): no server-supplied wait may exceed it.
    let ahead = now_seconds() + 3600.0;
    let date = http_date_from_seconds(ahead);
    let headers = vec![("Retry-After".to_string(), date)];
    let seconds = retry_after(&headers).expect("an HTTP date parses");
    assert!(
        (MAX_RETRY_AFTER_SECS - 1.0..=MAX_RETRY_AFTER_SECS).contains(&seconds),
        "got {seconds}"
    );

    // The three formats RFC 9110 allows all parse.
    assert_eq!(http_date_seconds("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777.0));
    assert_eq!(http_date_seconds("Sunday, 06-Nov-94 08:49:37 GMT"), Some(784_111_777.0));
    assert_eq!(http_date_seconds("Sun Nov  6 08:49:37 1994"), Some(784_111_777.0));
    // A numeric zone offset is subtracted.
    assert_eq!(
        http_date_seconds("Sun, 06 Nov 1994 08:49:37 +0100"),
        Some(784_111_777.0 - 3600.0)
    );
    assert_eq!(http_date_seconds("not a date"), None);
}

#[test]
fn a_stream_failure_is_retried_unless_the_service_says_it_cannot_help() {
    // `StreamFailure` is retryable by default, unlike `StreamInterrupted`. The decision reads `code` and
    // `retry_after` from the failure's fields — `message` is never parsed.
    assert!(stream_failure_retryable(&StreamFailure::new(None, "")));
    assert!(stream_failure_retryable(&StreamFailure::new(
        Some("server_error".into()),
        ""
    )));
    assert!(!stream_failure_retryable(&StreamFailure::new(
        Some("insufficient_quota".into()),
        ""
    )));
    // These two need an explicit wait (`agent.Agent.call_model`).
    assert!(!stream_failure_retryable(&StreamFailure::new(
        Some("server_overloaded".into()),
        ""
    )));
    assert!(stream_failure_retryable(&StreamFailure::new(
        Some("server_overloaded".into()),
        r#"{"error":{"retry_after_ms":1000}}"#
    )));
    assert!(!stream_failure_retryable(&StreamFailure::new(
        Some("policy_capacity_unavailable".into()),
        ""
    )));
    assert!(stream_failure_retryable(&StreamFailure::new(
        Some("policy_capacity_unavailable".into()),
        r#"{"error":{"retry_after_ms":0}}"#
    )));
}

/// The wait the service asked for with `Retry-After: 7` reaches `StreamFailure.retry_after`, and only then does
/// the method agree with the free function; the message text plays no part in either answer.
#[test]
fn a_retry_after_header_fills_the_failure_and_drives_the_decision() {
    let headers = vec![("Retry-After".to_string(), "7".to_string())];
    let mut failure = StreamFailure::new(Some("server_overloaded".into()), "overloaded");
    assert!(!failure.is_retryable(), "no wait yet: not retryable");

    failure.fill_retry_after(retry_after(&headers));
    assert_eq!(failure.retry_after, Some(7.0));
    assert!(failure.is_retryable());
    assert_eq!(failure.message, "server_overloaded: overloaded");

    // A wait the stream already carried is not overwritten (`providers._StallWatch._run`).
    let mut from_stream = StreamFailure::new(Some("server_overloaded".into()), r#"{"error":{"retry_after_ms":1500}}"#);
    assert_eq!(from_stream.retry_after, Some(1.5));
    from_stream.fill_retry_after(Some(7.0));
    assert_eq!(from_stream.retry_after, Some(1.5));
}

/// An IMF-fixdate for `seconds` since the epoch, for the round-trip test above.
fn http_date_from_seconds(seconds: f64) -> String {
    let days = (seconds / 86_400.0).floor() as i64;
    let rest = seconds - days as f64 * 86_400.0;
    let (year, month, day) = civil_from_days(days);
    let hour = (rest / 3600.0) as u32;
    let minute = ((rest - f64::from(hour) * 3600.0) / 60.0) as u32;
    let second = (rest - f64::from(hour) * 3600.0 - f64::from(minute) * 60.0) as u32;
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(days.rem_euclid(7)) as usize];
    let month_name = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(month - 1) as usize];
    format!("{weekday}, {day:02} {month_name} {year} {hour:02}:{minute:02}:{second:02} GMT")
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (if month <= 2 { year + 1 } else { year }, month as u32, day as u32)
}
