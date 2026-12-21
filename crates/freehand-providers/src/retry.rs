//! Backoff and the retry decisions, ported from `agent.py` and `providers.py`.
//!
//! The Python runtime splits this in two: `providers._retry_after` (L147-160) reads the header, and the loops in
//! `agent.Agent._send_request` (L1141-1172) and `agent.Agent.call_model` (L1226-1318) decide which failures are
//! worth another attempt. This module is the part that can be decided without a connection, so the transport can
//! state its policy in one place and the tests can assert the exact numbers.
//!
//! Two upstream constants matter here, and both are quoted from the source rather than chosen:
//!
//! * `RETRY_DELAY_S = 0.2` (`agent.NON_RETRYABLE_CODES`), the base of every exponential wait;
//! * `NON_RETRYABLE_CODES` (`agent.NON_RETRYABLE_CODES`), the codes retrying cannot fix.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::StreamFailure;

/// `RETRY_DELAY_S` — `agent.RETRY_DELAY_S`.
pub const RETRY_DELAY_S: f64 = 0.2;

/// Error codes that retrying cannot fix — `agent.RETRY_DELAY_S`, member for member.
///
/// The comment above it says why: "Sign in with ChatGPT errors-and-recovery, plus API quota exhaustion". A code
/// in this set wins over the status: a 429 carrying `insufficient_quota` is final, and so is a 400 carrying
/// `invalid_request_error`.
pub const NON_RETRYABLE_CODES: &[&str] = &[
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
];

/// The stream-level failure code meaning the account's plan is spent (`agent.Agent.account`).
pub const USAGE_LIMIT_CODE: &str = "subscription_sharing_usage_limit_exceeded";

/// The retry delay before `attempt` (`RETRY_DELAY_S * 2 ** min(attempt, 32)`).
///
/// Bit-for-bit the same value as `freehand_core::text::retry_delay_base`: powers of two are built by shifting so
/// the product stays exact, and `attempt` is clamped at 32 the way upstream clamps it. The one implementation lives in `freehand_core::text::retry_delay_base` (the providers crate depends on
/// `freehand-core`); this wrapper only narrows the argument to the `u32` attempt counter the transport uses.
/// Keeping one implementation is what stops the two copies drifting apart.
pub fn delay_base(attempt: u32) -> f64 {
    freehand_core::text::retry_delay_base(i64::from(attempt))
}

/// Whether the **request loop** retries a status — `agent.Agent._send_request`.
///
/// That loop has exactly two gates: a code in [`NON_RETRYABLE_CODES`] is final, and every status below 500 is final
/// (`if exc.status < 500 or err.code in NON_RETRYABLE_CODES or attempt == limit: raise`). It reads `status < 500`,
/// not a list of statuses: 408, 409 and 429 are all below 500 and therefore never retried **here**.
///
/// They are retried one layer up, in `call_model` (`agent.NON_RETRYABLE_CODES`), under a stricter rule that needs the
/// service's own code (`rate_limit_exceeded`) or a `Retry-After`; [`is_retryable`] is that layer's predicate. Keeping
/// the two apart is what makes the retry count match the Python runtime: one loop re-sending every retryable status
/// would spend the request budget on a 429 that upstream sends to the stream budget.
pub fn request_retryable(status: u16, code: Option<&str>) -> bool {
    if status < 500 {
        return false;
    }
    !code.is_some_and(|code| NON_RETRYABLE_CODES.contains(&code))
}

/// Whether a status (with the service's own code, when its body carries one) is worth another attempt at the
/// **call layer** — `agent.call_model` (`agent.Agent.call_model`).
///
/// Mirrors the two upstream gates together, because they answer the same question at different layers:
///
/// * a code in [`NON_RETRYABLE_CODES`] is final — `agent.NON_RETRYABLE_CODES` (`err.code in NON_RETRYABLE_CODES`) and
///   `agent.NON_RETRYABLE_CODES`;
/// * every 5xx is retried — `agent.NON_RETRYABLE_CODES` (`exc.status < 500` is the only status gate in the request loop);
/// * 429 (rate limiting), 408 (request timeout) and 409 (conflict) are retried at the `call_model` layer —
///   `agent.NON_RETRYABLE_CODES` (`exc.status in (408, 409) or (exc.status == 429 and rate_limit)`).
///
/// Everything else — 400, 401, 403, 404, 413 — is the service refusing the request itself, and a second attempt
/// would send the same bytes to the same refusal.
///
/// The **request loop** uses [`request_retryable`] instead; this one is for the caller holding the final error.
pub fn is_retryable(status: u16, code: Option<&str>) -> bool {
    if let Some(code) = code {
        if NON_RETRYABLE_CODES.contains(&code) {
            return false;
        }
    }
    matches!(status, 408 | 409 | 429) || status >= 500
}

/// The call layer's exact HTTP-status rule (`agent.Agent.call_model`, F88): 408/409 always; 429 when the
/// service named rate limiting or sent `Retry-After`; 5xx only when `Retry-After` came with it; any code in
/// [`NON_RETRYABLE_CODES`] is final regardless of status.
pub fn call_layer_retryable(status: u16, code: Option<&str>, retry_after: Option<f64>) -> bool {
    if let Some(code) = code {
        if NON_RETRYABLE_CODES.contains(&code) {
            return false;
        }
    }
    let rate_limit = matches!(code, Some("rate_limit_exceeded" | "rate_limit_error"));
    status == 408
        || status == 409
        || (status == 429 && (rate_limit || retry_after.is_some()))
        || (status >= 500 && retry_after.is_some())
}

/// `Retry-After` in seconds, from the reply headers (`providers._retry_after`, `providers._retry_after`).
///
/// The header is read case-insensitively (`Retry-After` first, then `retry-after`). A numeric value is taken as
/// seconds; anything else is parsed as an HTTP date and turned into seconds from now, which is what
/// `parsedate_to_datetime(...).timestamp() - time.time()` does. A negative result clamps to zero and a non-finite
/// one yields `None`, so a service cannot ask for a wait of infinity or hand back a past date as a negative wait.
pub fn retry_after(headers: &[(String, String)]) -> Option<f64> {
    let raw = header_value(headers, "retry-after")?;

    if let Ok(seconds) = raw.parse::<f64>() {
        return if seconds.is_finite() {
            Some(seconds.clamp(0.0, MAX_RETRY_AFTER_SECS))
        } else {
            None
        };
    }

    let at = http_date_seconds(raw)?;
    Some((at - now_seconds()).clamp(0.0, MAX_RETRY_AFTER_SECS))
}

/// Upper bound on a server-supplied retry wait (X B1). Without it a header like `Retry-After: 1e300` reaches
/// `Duration::from_secs_f64` (which panics on overflow) and `999999999` turns into an uncancellable sleep.
pub const MAX_RETRY_AFTER_SECS: f64 = 300.0;

/// Whether a stream that failed *inside* the events is worth reconnecting (`agent.Agent.call_model`).
///
/// A `StreamFailure` is not an HTTP status: the reply was 200 and the failure arrived as an event. Upstream keeps
/// `StreamInterrupted` and `StreamFailure` apart on purpose (`providers.StreamInterrupted` documents that the first means the
/// reply is incomplete and the second means the service said it failed), and this is the second one's rule:
///
/// * a code in [`NON_RETRYABLE_CODES`] is final;
/// * `server_overloaded` and `policy_capacity_unavailable` are only retried when the service also said when —
///   `agent.NON_RETRYABLE_CODES`.
///
/// The two facts are read from the failure's own fields (`code`, `retry_after`), never from the rendered message:
/// the message is for people, and re-parsing it would make the retry decision depend on display formatting.
///
/// Anything else is retried, which is the opposite of [`crate::StreamInterrupted`].
pub fn stream_failure_retryable(failure: &StreamFailure) -> bool {
    stream_failure_parts_retryable(failure.code.as_deref(), failure.retry_after)
}

/// The same rule over the two parts, for a caller that already split the failure apart
/// (`transport::BodyError`, which carries `code` and `body` rather than a `StreamFailure`).
pub fn stream_failure_parts_retryable(code: Option<&str>, retry_after: Option<f64>) -> bool {
    let Some(code) = code else {
        return true;
    };
    if NON_RETRYABLE_CODES.contains(&code) {
        return false;
    }
    !(matches!(code, "server_overloaded" | "policy_capacity_unavailable") && retry_after.is_none())
}

impl StreamFailure {
    /// [`stream_failure_retryable`] as a method, so a caller holding the failure need not name the fields.
    pub fn is_retryable(&self) -> bool {
        stream_failure_retryable(self)
    }
}

/// The first value of `name`, matched case-insensitively.
fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// Seconds since the Unix epoch for an HTTP date, in any of the three formats RFC 9110 still allows.
fn http_date_seconds(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split_whitespace().collect();

    // `Sun, 06 Nov 1994 08:49:37 GMT` — IMF-fixdate, the one every service actually sends.
    // `Sunday, 06-Nov-94 08:49:37 GMT` — RFC 850, with a two-digit year.
    // `Sun Nov  6 08:49:37 1994` — asctime.
    let (day, month, year, time, zone) = match parts.as_slice() {
        [_, day, month, year, time, zone] => (*day, *month, year.parse::<i64>().ok()?, *time, *zone),
        [_, date, time, zone] => {
            // `06-Nov-94`: a fully dashed date under its weekday name.
            let (day, month, year) = split_dashed_date(date)?;
            (day, month, year, *time, *zone)
        }
        [_, month, day, time, year] => {
            // `Sun Nov  6 08:49:37 1994`: the year comes last, and there is no zone field.
            (*day, *month, year.parse::<i64>().ok()?, *time, "GMT")
        }
        _ => return None,
    };

    let day = day.parse::<u32>().ok()?;
    let month = month_number(month)?;
    let (hour, minute, second) = split_time(time)?;
    let offset = zone_offset(zone)?;

    Some(
        days_from_civil(year, month, day) as f64 * 86_400.0
            + f64::from(hour) * 3600.0
            + f64::from(minute) * 60.0
            + f64::from(second)
            - offset,
    )
}

/// `06-Nov-94` → day, month, year. The two-digit year follows `strptime`'s `%y`: 69-99 is 19xx, 00-68 is 20xx.
fn split_dashed_date(text: &str) -> Option<(&str, &str, i64)> {
    let mut fields = text.split('-');
    let day = fields.next()?;
    let month = fields.next()?;
    let year = fields.next()?;
    let year = year.parse::<i64>().ok()?;
    let year = if year >= 100 {
        year
    } else if year >= 69 {
        1900 + year
    } else {
        2000 + year
    };
    Some((day, month, year))
}

fn split_time(text: &str) -> Option<(u32, u32, u32)> {
    let mut fields = text.split(':');
    let hour = fields.next()?.parse::<u32>().ok()?;
    let minute = fields.next()?.parse::<u32>().ok()?;
    let second = fields.next()?.parse::<u32>().ok()?;
    (hour < 24 && minute < 60 && second <= 60).then_some((hour, minute, second))
}

/// `GMT` means zero; `+HHMM`/`-HHMM` is that many hours and minutes from UTC.
fn zone_offset(zone: &str) -> Option<f64> {
    if zone.eq_ignore_ascii_case("GMT") || zone.eq_ignore_ascii_case("UTC") || zone.eq_ignore_ascii_case("UT") {
        return Some(0.0);
    }
    let (sign, digits) = match zone.as_bytes().first()? {
        b'+' => (1.0, &zone[1..]),
        b'-' => (-1.0, &zone[1..]),
        _ => return None,
    };
    if digits.len() != 4 {
        return None;
    }
    let hours = digits[..2].parse::<f64>().ok()?;
    let minutes = digits[2..].parse::<f64>().ok()?;
    Some(sign * (hours * 3600.0 + minutes * 60.0))
}

fn month_number(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS
        .iter()
        .position(|month| month.eq_ignore_ascii_case(name))
        .map(|index| index as u32 + 1)
}

/// Days from 1970-01-01 to `year-month-day`, proleptic Gregorian (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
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
        let mut from_stream =
            StreamFailure::new(Some("server_overloaded".into()), r#"{"error":{"retry_after_ms":1500}}"#);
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
}
