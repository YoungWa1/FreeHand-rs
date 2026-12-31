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
    "credit_balance_exhausted",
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

/// Upper bound on a server-supplied retry wait (X B1).
///
/// Without it a header like `Retry-After: 1e300` reaches `Duration::from_secs_f64` (which panics on overflow)
/// and `999999999` turns into an uncancellable sleep.
///
/// **Recorded deviation (R7-15):** upstream only applies `max(0.0, seconds)` and has no upper bound, so a
/// `Retry-After: 600` is honoured in full there while this port retries after 300 s. The cap is intentional
/// hardening; it is registered for `docs/18` and pinned by tests — re-check it when tracking a new upstream
/// release rather than reverting it as an accident.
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
mod tests;
