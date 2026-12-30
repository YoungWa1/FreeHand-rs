//! Provider hostname matching used by Chat request-shaping branches.

/// Match a DNS hostname exactly or as a proper subdomain.
///
/// A suffix such as `evildeepseek.com` is not a `deepseek.com` host.
pub(crate) fn matches(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

pub(crate) fn any_suffix(text: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suffix| text.ends_with(suffix))
}
