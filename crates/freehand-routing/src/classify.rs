//! Classified failure handling for the routing pool: should a failed model call be retried on the same route, switch
//! to the next route, or be returned to the caller untouched?

/// Consecutive retry-class failures on one route before it cools down and the next attempt moves on.
pub const RETRY_FAILURES_BEFORE_COOLDOWN: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    /// The request itself is wrong (validation, context length, content policy): switching providers or cooling the
    /// route would hide the core's own recovery branches (`run_turn` repairs images/reasoning/context). Return as-is.
    Fatal,
    /// The route cannot answer this session's calls (auth, quota, missing model): cool it down and switch now.
    Switch,
    /// Transient (429, 5xx, timeout, connection, stream interruption): let the turn loop's retry budget retry; after
    /// [`RETRY_FAILURES_BEFORE_COOLDOWN`] consecutive failures the route cools and the next retry goes elsewhere.
    Retry,
}

/// Service error codes that mean "this route/key cannot serve", not "the request is bad".
pub const SWITCH_CODES: &[&str] = &[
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
    "model_not_found",
];

/// Codes that describe a bad request: retrying elsewhere would change behaviour the core is meant to repair.
pub const FATAL_CODES: &[&str] = &[
    "invalid_request_error",
    "context_length_exceeded",
    "content_policy_violation",
    "request_too_large",
    "invalid_image",
    "image_too_large",
];

/// Classify one failed model call. `layer` is [`freehand_agent::turn::ModelFailure`]'s `"request"` / `"stream"` /
/// `"connection"` tag: a failure in the stream layer may already have shown text, so it is never switched mid-reply.
pub fn classify(status: u16, code: Option<&str>, layer: Option<&str>) -> FailureClass {
    if layer == Some("stream") {
        return FailureClass::Retry;
    }
    if let Some(code) = code {
        if SWITCH_CODES.contains(&code) {
            return FailureClass::Switch;
        }
        if FATAL_CODES.contains(&code) {
            return FailureClass::Fatal;
        }
    }
    match status {
        // Transport failure that never got a response (`ModelFailure.status == 0`).
        0 => FailureClass::Retry,
        401..=404 => FailureClass::Switch,
        408 | 409 | 425 | 429 => FailureClass::Retry,
        400 | 413 | 415 | 422 => FailureClass::Fatal,
        500..=599 => FailureClass::Retry,
        _ => FailureClass::Fatal,
    }
}

/// The default base cooldown (seconds). The status-derived schedule is a multiple of it, so a route configured with
/// the default `cooldown_s = 60` keeps exactly the documented durations.
pub const DEFAULT_COOLDOWN_S: u64 = 60;

/// How long a route stays out of the pool after a provider-side failure (seconds), for the default base.
pub fn cooldown_secs(class: FailureClass, status: u16) -> u64 {
    match class {
        FailureClass::Switch => match status {
            402 | 404 => 3600,
            401 | 403 => 1800,
            _ => 1800,
        },
        FailureClass::Retry => {
            if status == 429 {
                600
            } else {
                300
            }
        }
        FailureClass::Fatal => 0,
    }
}

/// The cooldown for a route whose configured `cooldown_s` is `base_s` (R-1).
///
/// The status-derived schedule is kept as the default because it is the documented failover policy (401/403 30 min,
/// 402/404 60 min, 429 10 min, other retry 5 min) and `--setup` writes `cooldown_s: 60`. Making that value the base
/// lets a route really tune the wait — `120` doubles every class, `30` halves it, `0` disables cooldown — while the
/// default configuration stays byte-for-byte the same behaviour.
pub fn cooldown_secs_for(base_s: u64, class: FailureClass, status: u16) -> u64 {
    let default = cooldown_secs(class, status);
    if default == 0 {
        return 0;
    }
    let multiplier = (default / DEFAULT_COOLDOWN_S).max(1);
    base_s.saturating_mul(multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_quota_and_missing_model_errors_switch_route() {
        assert_eq!(classify(401, None, Some("request")), FailureClass::Switch);
        assert_eq!(classify(402, None, Some("request")), FailureClass::Switch);
        assert_eq!(classify(403, None, Some("request")), FailureClass::Switch);
        assert_eq!(classify(404, None, Some("request")), FailureClass::Switch);
        assert_eq!(classify(400, Some("insufficient_quota"), None), FailureClass::Switch);
        assert_eq!(
            classify(400, Some("credit_balance_exhausted"), None),
            FailureClass::Switch
        );
        assert_eq!(classify(404, Some("model_not_found"), None), FailureClass::Switch);
    }

    #[test]
    fn request_problems_stay_with_the_core_so_its_recovery_branches_still_run() {
        assert_eq!(classify(400, None, Some("request")), FailureClass::Fatal);
        assert_eq!(
            classify(400, Some("context_length_exceeded"), None),
            FailureClass::Fatal
        );
        assert_eq!(classify(422, Some("invalid_request_error"), None), FailureClass::Fatal);
        assert_eq!(classify(413, None, None), FailureClass::Fatal);
        assert_eq!(
            classify(200, Some("content_policy_violation"), None),
            FailureClass::Fatal
        );
    }

    #[test]
    fn transient_failures_are_retry_class_and_never_switch_mid_stream() {
        assert_eq!(classify(0, None, Some("connection")), FailureClass::Retry);
        assert_eq!(classify(429, None, Some("request")), FailureClass::Retry);
        assert_eq!(classify(503, None, Some("request")), FailureClass::Retry);
        assert_eq!(classify(409, None, Some("request")), FailureClass::Retry);
        assert_eq!(classify(200, None, Some("stream")), FailureClass::Retry);
        // A stream-layer failure is retried in place even if its status would otherwise switch.
        assert_eq!(classify(401, None, Some("stream")), FailureClass::Retry);
    }

    #[test]
    fn cooldown_reflects_the_failure_kind() {
        assert_eq!(cooldown_secs(FailureClass::Switch, 402), 3600);
        assert_eq!(cooldown_secs(FailureClass::Switch, 404), 3600);
        assert_eq!(cooldown_secs(FailureClass::Switch, 401), 1800);
        assert_eq!(cooldown_secs(FailureClass::Retry, 429), 600);
        assert_eq!(cooldown_secs(FailureClass::Retry, 503), 300);
        assert_eq!(cooldown_secs(FailureClass::Fatal, 400), 0);
    }

    #[test]
    fn a_routes_cooldown_s_scales_the_status_schedule_and_keeps_the_default() {
        for (class, status, default) in [
            (FailureClass::Switch, 402, 3600),
            (FailureClass::Switch, 401, 1800),
            (FailureClass::Retry, 429, 600),
            (FailureClass::Retry, 503, 300),
        ] {
            assert_eq!(
                cooldown_secs_for(DEFAULT_COOLDOWN_S, class, status),
                default,
                "the setup default must reproduce the documented schedule"
            );
            assert_eq!(cooldown_secs_for(120, class, status), default * 2);
            assert_eq!(cooldown_secs_for(30, class, status), default / 2);
            assert_eq!(cooldown_secs_for(0, class, status), 0, "zero disables cooldown");
        }
        assert_eq!(cooldown_secs_for(120, FailureClass::Fatal, 400), 0);
    }
}
