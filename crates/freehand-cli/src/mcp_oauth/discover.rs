//! `mcp_oauth` discovery half (0.2.0): RFC 9728 protected-resource metadata, RFC 8414 authorization-server metadata,
//! the `WWW-Authenticate` challenge parser and the URL/loopback rules they share.
//!
//! Split out of `mcp_oauth.rs` so the production file stays under the IT-13 1,000-line ceiling (AGENTS.md).

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// discovery

/// `urllib.request.parse_http_list`: one header value as its comma-separated items, with quoted strings kept whole.
fn parse_http_list(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut part = String::new();
    let mut escape = false;
    let mut quote = false;
    for ch in value.chars() {
        if escape {
            part.push(ch);
            escape = false;
            continue;
        }
        if quote {
            if ch == '\\' {
                escape = true;
                continue;
            } else if ch == '"' {
                quote = false;
            }
            part.push(ch);
            continue;
        }
        if ch == ',' {
            out.push(part.trim().to_string());
            part.clear();
            continue;
        }
        if ch == '"' {
            quote = true;
        }
        part.push(ch);
    }
    if !part.is_empty() {
        out.push(part.trim().to_string());
    }
    out
}

/// `mcp_oauth.bearer_challenge`: the `Bearer` authentication scheme and its parameters from a `WWW-Authenticate`
/// header, or `""` when the header carries no bearer challenge.
pub fn bearer_challenge(value: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for item in parse_http_list(value) {
        // `if parts and not re.match(r"^[\w.-]+\s*=", item): break` — the challenge ends where the next scheme
        // starts, and its first item (`Bearer`, or a bare `realm=...`) is kept.
        if !parts.is_empty() && !starts_parameter(&item) {
            break;
        }
        if !parts.is_empty() || starts_bearer(&item) {
            parts.push(item);
        }
    }
    parts.join(", ")
}

/// `re.match(r"^[\w.-]+\s*=", item)`: an auth parameter rather than another scheme.
fn starts_parameter(item: &str) -> bool {
    let name: String = item
        .chars()
        .take_while(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        .collect();
    if name.is_empty() {
        return false;
    }
    item[name.len()..].trim_start().starts_with('=')
}

/// `re.match(r"(?i)^bearer(?:\s|$)", item)`.
fn starts_bearer(item: &str) -> bool {
    let lower = item.to_ascii_lowercase();
    match lower.strip_prefix("bearer") {
        Some(rest) => rest.is_empty() || rest.starts_with(|ch: char| ch.is_whitespace()),
        None => false,
    }
}

/// `mcp_oauth._param`: the `key=value` parameter of a bearer challenge, with its quotes dropped.
pub fn param(header: &str, key: &str) -> Option<String> {
    // `header[len("Bearer"):].lstrip()`: the scheme word is the first six characters of the challenge.
    let rest = header.get(6..).unwrap_or("").trim_start();
    for item in parse_http_list(rest) {
        let Some((name, value)) = item.split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(key) {
            return Some(value.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// Where to sign in: `mcp_oauth.discover`'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub scope: String,
}

/// `mcp_oauth.challenge`: the server's `WWW-Authenticate` header, from a request that carries no credentials.
pub fn challenge(url: &str) -> Result<String, OAuthError> {
    let ping = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "freehand", "version": freehand_core::PRODUCT_VERSION}},
    });
    let answer = fetch(
        url,
        None,
        Some(&ping),
        &[("Accept", "application/json, text/event-stream")],
        FETCH_TIMEOUT_S,
    )?;
    if answer.status != 401 {
        return Err(OAuthError::new(format!(
            "the server answered HTTP {} without credentials, so it does not ask for a sign-in",
            answer.status
        )));
    }
    Ok(bearer_challenge(
        answer.headers.get("www-authenticate").map(String::as_str).unwrap_or(""),
    ))
}

/// `mcp_oauth.discover`: the server's authorization server and its endpoints (RFC 9728, then RFC 8414).
pub fn discover(url: &str, header: &str) -> Result<Discovered, OAuthError> {
    validate_url(url)?;
    let parts = split_url(url).ok_or_else(|| OAuthError::new("invalid OAuth host or port"))?;
    let root = format!("{}://{}", parts.scheme, parts.authority);
    let path = parts.path.trim_end_matches('/').to_string();
    let mut resource: Vec<String> = Vec::new();
    if let Some(found) = param(header, "resource_metadata").filter(|value| !value.is_empty()) {
        resource.push(found);
    }
    if !path.is_empty() {
        resource.push(format!("{root}/.well-known/oauth-protected-resource{path}"));
    }
    resource.push(format!("{root}/.well-known/oauth-protected-resource"));
    // A server without resource metadata is its own issuer.
    let mut issuer = root.clone();
    let mut scopes: Vec<String> = Vec::new();
    for candidate in &resource {
        let answer = fetch(candidate, None, None, &[], FETCH_TIMEOUT_S)?;
        let meta = answer.body.as_ref().and_then(Value::as_object);
        let Some(meta) = meta.filter(|_| answer.status == 200) else {
            continue;
        };
        let Some(servers) = meta.get("authorization_servers").filter(|value| truthy(value)) else {
            continue;
        };
        let Some(servers) = servers.as_array() else {
            return Err(OAuthError::new("expected a list of OAuth authorization servers"));
        };
        let first = servers.first().map(py_str).unwrap_or_default();
        validate_url(&first)?;
        if first.contains('?') {
            return Err(OAuthError::new("the OAuth issuer cannot contain a query"));
        }
        issuer = first;
        scopes = meta
            .get("scopes_supported")
            .and_then(Value::as_array)
            .map(|items| items.iter().map(py_str).collect())
            .unwrap_or_default();
        break;
    }
    let issuer_parts = split_url(&issuer).ok_or_else(|| OAuthError::new("invalid OAuth host or port"))?;
    let issuer_root = format!("{}://{}", issuer_parts.scheme, issuer_parts.authority);
    let issuer_path = issuer_parts.path.trim_end_matches('/').to_string();
    let mut candidates: Vec<String> = ["oauth-authorization-server", "openid-configuration"]
        .iter()
        .map(|kind| format!("{issuer_root}/.well-known/{kind}{issuer_path}"))
        .collect();
    candidates.push(format!("{issuer_root}/.well-known/oauth-authorization-server"));
    candidates.push(format!("{issuer_root}{issuer_path}/.well-known/openid-configuration"));
    // `dict.fromkeys(urls)`: each candidate once, in order.
    let mut seen: Vec<String> = Vec::new();
    for candidate in candidates {
        if seen.contains(&candidate) {
            continue;
        }
        seen.push(candidate.clone());
        let answer = fetch(&candidate, None, None, &[], FETCH_TIMEOUT_S)?;
        let Some(meta) = answer
            .body
            .as_ref()
            .and_then(Value::as_object)
            .filter(|_| answer.status == 200)
        else {
            continue;
        };
        let authorization = meta.get("authorization_endpoint").map(py_str).unwrap_or_default();
        let token = meta.get("token_endpoint").map(py_str).unwrap_or_default();
        if authorization.is_empty() || token.is_empty() {
            continue;
        }
        if meta.get("issuer").map(py_str).unwrap_or_default() != issuer {
            return Err(OAuthError::new(
                "the authorization server metadata does not match the discovered issuer",
            ));
        }
        for key in ["authorization_endpoint", "token_endpoint", "registration_endpoint"] {
            if let Some(value) = meta.get(key) {
                validate_url(&py_str(value))?;
            }
        }
        if let Some(methods) = meta.get("code_challenge_methods_supported") {
            if !methods.is_null() {
                let supported = methods
                    .as_array()
                    .map(|items| items.iter().any(|item| item.as_str() == Some("S256")))
                    .unwrap_or(false);
                if !supported {
                    return Err(OAuthError::new(format!(
                        "{issuer} does not support PKCE with S256, which the sign-in needs"
                    )));
                }
            }
        }
        let scope = param(header, "scope").unwrap_or_else(|| scopes.join(" "));
        return Ok(Discovered {
            issuer,
            authorization_endpoint: authorization,
            token_endpoint: token,
            registration_endpoint: meta
                .get("registration_endpoint")
                .map(py_str)
                .filter(|value| !value.is_empty()),
            scope,
        });
    }
    Err(OAuthError::new(format!(
        "found no OAuth server for {url}; looked at {issuer}"
    )))
}
