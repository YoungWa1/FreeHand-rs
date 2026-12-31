//! URL and endpoint policy for the sign-in flow (0.2.2.3): only https endpoints are trusted, except plain-http
//! loopback addresses (the local test/relay case); the browser opener only accepts http(s) URLs; a revocation
//! endpoint discovered from the identity provider must share the auth base's origin.

fn loopback_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    host == "localhost" || host == "::1" || host == "127.0.0.1"
}

/// Whether an auth base is acceptable: `https://...`, or `http://` only on a loopback host.
pub(super) fn auth_base_allowed(base: &str) -> bool {
    let Ok(parsed) = url::Url::parse(base) else {
        return false;
    };
    match parsed.scheme() {
        "https" => parsed.host_str().is_some(),
        "http" => parsed.host_str().is_some_and(loopback_host),
        _ => false,
    }
}

/// Whether `open_url` may hand this URL to the operating system's browser/launcher.
pub(super) fn openable_url(url: &str) -> bool {
    url::Url::parse(url)
        .map(|parsed| matches!(parsed.scheme(), "https" | "http") && parsed.host_str().is_some())
        .unwrap_or(false)
}

/// A discovered revocation endpoint is only used when it is https (loopback http allowed) and shares the auth
/// base's scheme/host/port, so a tampered discovery document cannot redirect the refresh token elsewhere.
pub(super) fn same_origin_endpoint(endpoint: &str, base: &str) -> bool {
    let (Ok(endpoint_url), Ok(base_url)) = (url::Url::parse(endpoint), url::Url::parse(base)) else {
        return false;
    };
    let https_or_loopback = endpoint_url.scheme() == "https"
        || (endpoint_url.scheme() == "http" && endpoint_url.host_str().is_some_and(loopback_host));
    https_or_loopback
        && endpoint_url.scheme() == base_url.scheme()
        && endpoint_url.host_str() == base_url.host_str()
        && endpoint_url.port_or_known_default() == base_url.port_or_known_default()
}
