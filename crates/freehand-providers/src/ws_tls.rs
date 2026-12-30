//! TLS policy shared by the direct WebSocket connection and an HTTPS proxy leg.

use rustls::SupportedProtocolVersion;

/// providers 0.2.2 requires TLS 1.2 or newer. Keeping the version list explicit prevents a future rustls default
/// from silently widening the policy.
pub(crate) const TLS_VERSIONS: &[&SupportedProtocolVersion] = &[&rustls::version::TLS13, &rustls::version::TLS12];

pub(crate) fn tls_config() -> std::sync::Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    std::sync::Arc::new(
        rustls::ClientConfig::builder_with_protocol_versions(TLS_VERSIONS)
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}
