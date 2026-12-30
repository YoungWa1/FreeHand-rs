//! `Agent.failure_text` (`agent.Agent.failure_text`): a failed model call in words the person can act on — who answered,
//! what the status means, the service's own message, and what to do about it. The raw body stays in the call trace.
//!
//! The sentences are upstream's, character for character (including the trailing full stop rules), because they are
//! what the person reads in the terminal and in the browser; a reworded line here is a difference, not a detail.

use freehand_core::keys as k;
use freehand_core::Settings as CfgSettings;

use freehand_core::text::error_detail;
use freehand_providers::provider::Provider;
use freehand_providers::send::key_env;
use freehand_providers::COPILOT;
use serde_json::Value;

use crate::turn::ModelFailure;

/// The default hint when a sign-in or key has to be fixed: the terminal interface replaces it with `/login`
/// (`ui.Interactive.login`), a headless run keeps this one.
pub const LOGIN_HINT: &str = "`freehand login`";

/// `urlparse(api_base).hostname`, or `"the service"` when there is no address.
fn host_of(cfg: &Value) -> String {
    let base = CfgSettings::new(cfg).api_base().unwrap_or("");
    let rest = base.split("://").nth(1).unwrap_or(base);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let after_user = authority.rsplit('@').next().unwrap_or(authority);
    // IPv6 literals keep their brackets; a port is dropped, as `hostname` does.
    let host = if after_user.starts_with('[') {
        after_user
            .split(']')
            .next()
            .map(|text| format!("{text}]"))
            .unwrap_or_default()
    } else {
        after_user.split(':').next().unwrap_or("").to_string()
    };
    if host.is_empty() {
        "the service".to_string()
    } else {
        host
    }
}

/// A sentence ends with a full stop, unless it ends with a link — a stop after a URL breaks the click (`agent.py`).
fn sentence(text: String) -> String {
    if text.ends_with('.') || text.ends_with('!') || text.ends_with('?') {
        return text;
    }
    let last = text.split_whitespace().last().unwrap_or("");
    if (last.starts_with("http://") || last.starts_with("https://")) && !last.ends_with('.') {
        return text;
    }
    format!("{text}.")
}

/// `Agent.failure_text` (`agent.Agent.failure_text`).
///
/// `auth` is `meta["auth"]` (`"chatgpt"`, `"api_key"`, `"google"`, `"none"`); `login_hint` is [`LOGIN_HINT`] unless
/// the interface fixes sign-ins itself.
pub fn failure_text(
    failure: &ModelFailure,
    cfg: &Value,
    provider: &str,
    auth: Option<&str>,
    login_hint: &str,
) -> String {
    // `agent.call_model` lets `auth.NeedLogin` escape instead of wrapping it in `failure_text`: the sentence is the
    // whole answer ("not signed in with ChatGPT; run `freehand login`"), not "No answer from host: ...".
    if failure.code.as_deref() == Some("need_login") {
        return failure.body.clone();
    }
    let host = host_of(cfg);
    let detail = if failure.status == 0 {
        failure.body.clone()
    } else {
        error_detail(&failure.body)
    };
    let detail = sentence(detail);
    let chatgpt = auth == Some("chatgpt");
    let env = Provider::get(Some(provider))
        .ok()
        .and_then(|kind| key_env(cfg, kind))
        .unwrap_or_default();
    let retried = if failure.retried_s > 0.0 {
        format!(", still after retrying for {:.0}s", failure.retried_s)
    } else {
        String::new()
    };
    // `status == 402 or exc.code in ("insufficient_quota", "credit_balance_exhausted")` (`agent.Agent.failure_text`):
    // the code wins over the status.
    if failure.status == 402
        || matches!(
            failure.code.as_deref(),
            Some("insufficient_quota" | "credit_balance_exhausted")
        )
    {
        return format!(
            "{host} says the account has no credit or quota left (HTTP {}): {detail}",
            failure.status
        );
    }
    match failure.status {
        0 => format!("No answer from {host}{retried}: {detail}"),
        401 if provider == COPILOT => {
            "GitHub Copilot sign-in was not accepted. Run `freehand login copilot` to sign in again.".to_string()
        }
        401 => {
            if !chatgpt && env.is_empty() {
                // Nothing was sent to refuse: the provider's own key stays with the provider's own address.
                return format!(
                    "{host} asked for an API key and none was sent (HTTP 401): {detail} Name the variable that \
                     holds the key for this address with --api-key-env (or \"api_key_env\" in config.json)."
                );
            }
            let fix = if chatgpt {
                format!("Run {login_hint} to sign in again.")
            } else {
                format!("Check the key in ${env}, or save a new one with {login_hint}.")
            };
            format!(
                "{host} did not accept the {} (HTTP 401): {detail} {fix}",
                if chatgpt { "ChatGPT sign-in" } else { "API key" }
            )
        }
        402 => format!(
            "{host} says the account has no credit or quota left (HTTP {status}): {detail}",
            status = 402
        ),
        403 => format!("{host} refused the request (HTTP 403): {detail}"),
        404 => format!(
            "{host} does not know the model {} or the address (HTTP 404): {detail} Pick another model with /model, \
             or check api_base.",
            cfg.get(k::MODEL).map(scalar).unwrap_or_default()
        ),
        413 => format!(
            "The request is too large for {host} (HTTP 413): {detail} Earlier images count toward the size limit. Try fewer or smaller attachments, or start a new conversation."
        ),
        429 => format!("{host} is limiting requests from this account (HTTP 429){retried}: {detail}"),
        status if status >= 500 => format!("{host} is failing (HTTP {status}){retried}: {detail}"),
        200 => format!("{host} sent a reply that could not be read{retried}: {detail}"),
        status => format!("{host} answered HTTP {status}: {detail}"),
    }
}

/// `str(value)` for the model, the way `f"{cfg.get('model')!s}"` prints it.
fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(flag) => if *flag { "True" } else { "False" }.to_string(),
        other => other.to_string(),
    }
}

/// The quota arm kept as a named helper for callers that only have the code (`agent.Agent.failure_text`).
pub fn quota_sentence(failure: &ModelFailure, cfg: &Value) -> Option<String> {
    if failure.status != 402
        && !matches!(
            failure.code.as_deref(),
            Some("insufficient_quota" | "credit_balance_exhausted")
        )
    {
        return None;
    }
    let host = host_of(cfg);
    let detail = sentence(error_detail(&failure.body));
    Some(format!(
        "{host} says the account has no credit or quota left (HTTP {}): {detail}",
        failure.status
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failure(status: u16, body: &str) -> ModelFailure {
        ModelFailure {
            status,
            body: body.to_string(),
            ..ModelFailure::new("")
        }
    }

    #[test]
    fn the_sentences_are_upstreams() {
        let cfg = json!({"api_base": "https://api.openai.com/v1", "model": "gpt-6", "api_key_env": "OPENAI_API_KEY"});
        assert_eq!(
            failure_text(
                &failure(403, r#"{"error":{"message":"nope"}}"#),
                &cfg,
                "openai-responses",
                Some("api_key"),
                LOGIN_HINT
            ),
            "api.openai.com refused the request (HTTP 403): nope."
        );
        // A gateway with no variable named: nothing was sent, and the sentence says how to name one.
        let gateway = json!({"api_base": "https://gw.example/v1", "model": "m"});
        assert_eq!(
            failure_text(
                &failure(401, r#"{"error":{"message":"requires a key"}}"#),
                &gateway,
                "openai-chat",
                Some("api_key"),
                LOGIN_HINT
            ),
            "gw.example asked for an API key and none was sent (HTTP 401): requires a key. Name the variable that \
             holds the key for this address with --api-key-env (or \"api_key_env\" in config.json)."
        );
        assert_eq!(
            failure_text(
                &failure(404, "no such model"),
                &cfg,
                "openai-responses",
                Some("api_key"),
                LOGIN_HINT
            ),
            "api.openai.com does not know the model gpt-6 or the address (HTTP 404): no such model. Pick another \
             model with /model, or check api_base."
        );
    }

    #[test]
    fn a_link_is_not_given_a_full_stop() {
        let cfg = json!({"api_base": "https://api.example/v1"});
        let text = failure_text(
            &failure(403, "see https://example.com/help"),
            &cfg,
            "openai-chat",
            Some("api_key"),
            LOGIN_HINT,
        );
        assert!(text.ends_with("help"), "{text}");
    }

    #[test]
    fn anthropic_keeps_its_own_sentence() {
        let cfg = json!({"api_base": "https://api.anthropic.com", "model": "claude-x"});
        let text = failure_text(
            &failure(401, "bad key"),
            &cfg,
            freehand_providers::ANTHROPIC,
            Some("api_key"),
            LOGIN_HINT,
        );
        assert!(text.contains("did not accept the API key"), "{text}");
        assert!(text.contains("Check the key in $"), "{text}");
    }
}
