//! TLS policy and the root trust store shared by the HTTPS client, the WebSocket client and the OAuth client.
//!
//! Upstream Python builds every TLS context with `ssl.create_default_context()` (and `wsclient._tls_context`
//! only adds the TLS 1.2 floor). OpenSSL's default verify paths honour the system trust store and the
//! `SSL_CERT_FILE`/`SSL_CERT_DIR` environment variables, so an enterprise or local CA installed there is trusted.
//!
//! This port has no `rustls-native-certs`/`rustls-pemfile` in the local dependency set (and adding a crate would
//! need a network download), so the loader is built from the dependencies already present:
//!
//! * `webpki-roots` stays the baseline store in both clients, exactly as before;
//! * `SSL_CERT_FILE` (PEM file) and `SSL_CERT_DIR` (directory of PEM files) are loaded like OpenSSL does;
//! * on Unix the standard system CA bundle files and `/etc/ssl/certs` are also read best-effort;
//! * on Windows the system certificate stores (`ROOT` and `CA`, current user and local machine) are read through
//!   the CryptoAPI in `ws_tls::certs_windows` best-effort (see [`load_extra_roots_from`]).
//!
//! Every certificate is validated through `rustls::RootCertStore` before it is returned, so both the WebSocket
//! (which adds them to its `RootCertStore`) and reqwest (which adds each DER via `add_root_certificate`) see the
//! same set and neither fails on an ancient unparseable entry in a system bundle.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use rustls::SupportedProtocolVersion;

/// providers 0.2.2 requires TLS 1.2 or newer. Keeping the version list explicit prevents a future rustls default
/// from silently widening the policy.
pub(crate) const TLS_VERSIONS: &[&SupportedProtocolVersion] = &[&rustls::version::TLS13, &rustls::version::TLS12];

/// OpenSSL/Python read these to add (or override) trust anchors.
const SSL_CERT_FILE: &str = "SSL_CERT_FILE";
const SSL_CERT_DIR: &str = "SSL_CERT_DIR";

/// Standard Unix CA bundles OpenSSL builds are compiled with. Missing files are skipped; a bundle that exists is
/// read the way `SSL_CERT_FILE` is read (best-effort, invalid entries ignored).
#[cfg(unix)]
const SYSTEM_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/tls/cacert.pem",
    "/etc/ssl/cert.pem",
];

/// Standard Unix CA directories (`/etc/ssl/certs` holds the hashed OpenSSL links on Debian/Ubuntu and friends).
#[cfg(unix)]
const SYSTEM_CERT_DIRS: &[&str] = &["/etc/ssl/certs"];

/// The Windows CryptoAPI reader for the system certificate stores (`ROOT`, `CA`), best effort.
#[cfg(windows)]
mod certs_windows;

/// A TLS configuration/root-store problem. It is surfaced as a fail-closed error, never replaced by a default
/// client or an empty trust store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TlsError(String);

impl TlsError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for TlsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TlsError {}

type ExtraRoots = Arc<Vec<CertificateDer<'static>>>;

struct RootCache {
    key: (Option<String>, Option<String>),
    roots: Result<ExtraRoots, TlsError>,
}

static EXTRA_ROOTS: OnceLock<Mutex<Option<RootCache>>> = OnceLock::new();

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The current `SSL_CERT_FILE`/`SSL_CERT_DIR` values, used by callers that cache TLS clients so a change to the
/// environment selects a different client rather than reusing one built against the old roots.
pub(crate) fn env_signature() -> String {
    format!(
        "{}|{}",
        non_empty_env(SSL_CERT_FILE).unwrap_or_default(),
        non_empty_env(SSL_CERT_DIR).unwrap_or_default()
    )
}

/// The extra roots (system bundles on Unix, `SSL_CERT_FILE`, `SSL_CERT_DIR`) added on top of `webpki-roots`.
///
/// Cached per environment signature. An explicitly named `SSL_CERT_FILE`/`SSL_CERT_DIR` that cannot be read or
/// contains no usable certificate is an error (OpenSSL raises for the same configuration mistake); system paths
/// are best effort.
pub(crate) fn load_extra_roots() -> Result<ExtraRoots, TlsError> {
    let key = (non_empty_env(SSL_CERT_FILE), non_empty_env(SSL_CERT_DIR));
    let cache = EXTRA_ROOTS.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = guard.as_ref() {
        if entry.key == key {
            return entry.roots.clone();
        }
    }
    let roots = load_extra_roots_from(key.0.as_deref(), key.1.as_deref()).map(Arc::new);
    *guard = Some(RootCache {
        key,
        roots: roots.clone(),
    });
    roots
}

/// The loader without the environment cache, with the two variables passed in explicitly (unit tests drive it
/// directly so they never mutate the process environment).
pub(crate) fn load_extra_roots_from(
    cert_file: Option<&str>,
    cert_dir: Option<&str>,
) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    #[cfg(unix)]
    {
        for bundle in SYSTEM_BUNDLES {
            if let Ok(bytes) = std::fs::read(bundle) {
                add_pem_bytes(&bytes, &mut out, &mut seen);
            }
        }
        for dir in SYSTEM_CERT_DIRS {
            if let Ok(entries) = std::fs::read_dir(dir) {
                add_dir_entries(entries, &mut out, &mut seen);
            }
        }
    }

    #[cfg(windows)]
    for cert in certs_windows::system_roots() {
        if !is_trust_anchor(&cert) {
            continue;
        }
        if seen.insert(cert.as_ref().to_vec()) {
            out.push(cert);
        }
    }

    if let Some(path) = cert_file {
        let bytes = std::fs::read(path)
            .map_err(|err| TlsError::new(format!("could not read {SSL_CERT_FILE} ({path}): {err}")))?;
        let before = out.len();
        add_pem_bytes(&bytes, &mut out, &mut seen);
        if out.len() == before {
            return Err(TlsError::new(format!(
                "{SSL_CERT_FILE} ({path}) contains no usable certificate"
            )));
        }
    }

    if let Some(dirs) = cert_dir {
        for dir in std::env::split_paths(dirs) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let entries = std::fs::read_dir(&dir)
                .map_err(|err| TlsError::new(format!("could not read {SSL_CERT_DIR} ({}): {err}", dir.display())))?;
            add_dir_entries(entries, &mut out, &mut seen);
        }
    }

    Ok(out)
}

fn add_dir_entries(entries: std::fs::ReadDir, out: &mut Vec<CertificateDer<'static>>, seen: &mut HashSet<Vec<u8>>) {
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path_is_file(&path) {
            if let Ok(bytes) = std::fs::read(&path) {
                add_pem_bytes(&bytes, out, seen);
            }
        }
    }
}

/// `Path::is_file`, kept in one place so broken links and unreadable entries are simply skipped.
fn path_is_file(path: &Path) -> bool {
    path.is_file()
}

fn add_pem_bytes(bytes: &[u8], out: &mut Vec<CertificateDer<'static>>, seen: &mut HashSet<Vec<u8>>) {
    // `pem_slice_iter` reports a malformed block and continues with the next one, which is what a system bundle
    // with one ancient entry needs. Certificates rustls cannot use as a trust anchor are filtered out here so
    // reqwest's builder (which fails on an unparseable `add_root_certificate`) gets the same valid set.
    for cert in CertificateDer::pem_slice_iter(bytes).flatten() {
        if !is_trust_anchor(&cert) {
            continue;
        }
        if seen.insert(cert.as_ref().to_vec()) {
            out.push(cert.into_owned());
        }
    }
}

fn is_trust_anchor(cert: &CertificateDer<'_>) -> bool {
    let mut scratch = rustls::RootCertStore::empty();
    let (valid, _) = scratch.add_parsable_certificates(std::iter::once(cert.clone()));
    valid == 1
}

/// The full root store: `webpki-roots` plus the extra roots from [`load_extra_roots`].
pub(crate) fn root_store() -> Result<rustls::RootCertStore, TlsError> {
    let extras = load_extra_roots()?;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // Extras were validated by the loader; `add_parsable_certificates` keeps a later bad file change harmless.
    roots.add_parsable_certificates(extras.iter().cloned());
    Ok(roots)
}

/// The WebSocket/HTTPS-proxy TLS configuration: TLS 1.2+, the shared root store, no client certificate.
pub(crate) fn tls_config() -> Result<Arc<rustls::ClientConfig>, TlsError> {
    let roots = root_store()?;
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_protocol_versions(TLS_VERSIONS)
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

fn reqwest_certificate(cert: &CertificateDer<'_>) -> Result<reqwest::Certificate, TlsError> {
    reqwest::Certificate::from_der(cert.as_ref())
        .map_err(|err| TlsError::new(format!("a root certificate could not be loaded: {err}")))
}

/// [`with_blocking_reqwest_roots`] for the blocking client the OAuth flow uses.
pub(crate) fn with_blocking_reqwest_roots(
    builder: reqwest::blocking::ClientBuilder,
) -> Result<reqwest::blocking::ClientBuilder, TlsError> {
    let extras = load_extra_roots()?;
    let mut builder = builder;
    for cert in extras.iter() {
        builder = builder.add_root_certificate(reqwest_certificate(cert)?);
    }
    Ok(builder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("tls")
            .join(name)
    }

    fn ca_der() -> Vec<u8> {
        CertificateDer::from_pem_file(fixture("ca.crt"))
            .expect("CA fixture parses")
            .into_owned()
            .as_ref()
            .to_vec()
    }

    fn scratch_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("freehand-tls-test-{}-{label}-{unique}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn ssl_cert_file_pem_is_loaded_and_kept_as_a_usable_trust_anchor() {
        let roots =
            load_extra_roots_from(Some(&fixture("ca.crt").to_string_lossy()), None).expect("the fixture CA loads");
        assert!(roots.iter().any(|cert| cert.as_ref() == ca_der().as_slice()));
        // The store builds from webpki-roots plus those extras without error.
        let store = root_store().expect("root store");
        assert!(store.len() >= webpki_roots::TLS_SERVER_ROOTS.len());
    }

    #[test]
    fn an_explicit_ssl_cert_file_that_is_missing_or_empty_is_an_error() {
        assert!(load_extra_roots_from(Some("definitely/not/a/real/ca.pem"), None).is_err());
        let dir = scratch_dir("empty");
        let garbage = dir.join("garbage.pem");
        fs::write(&garbage, b"not a certificate\n").unwrap();
        let err = load_extra_roots_from(Some(&garbage.to_string_lossy()), None)
            .expect_err("a file without certificates is a configuration error");
        assert!(err.to_string().contains("no usable certificate"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ssl_cert_dir_reads_pem_files_and_deduplicates_the_same_certificate() {
        let dir = scratch_dir("dir");
        fs::copy(fixture("ca.crt"), dir.join("ca-a.pem")).unwrap();
        fs::copy(fixture("ca.crt"), dir.join("ca-b.pem")).unwrap();
        fs::write(dir.join("ignored.txt"), b"not a certificate").unwrap();
        let roots = load_extra_roots_from(None, Some(&dir.to_string_lossy())).expect("dir loads");
        let target = ca_der();
        let count = roots.iter().filter(|cert| cert.as_ref() == target.as_slice()).count();
        assert_eq!(count, 1, "the same certificate must appear once");
        let _ = fs::remove_dir_all(&dir);
        assert!(load_extra_roots_from(None, Some("definitely/not/a/real/dir")).is_err());
    }

    #[test]
    fn the_websocket_config_is_tls_12_plus_with_the_shared_roots() {
        // The explicit protocol list is pinned in `ws::tests::websocket_and_proxy_tls_start_at_tls_12`; here the
        // shared loader must yield a usable config without touching the network.
        let _config = tls_config().expect("TLS config builds");
    }

    /// Windows reads the system certificate stores (`ROOT`, `CA`) on top of webpki-roots. Reading them must be
    /// best effort (never an error), and the store must keep at least the webpki baseline. Driven through the
    /// uncached loader so no other test's environment or cache entry is shared.
    #[cfg(windows)]
    #[test]
    fn windows_system_certificate_stores_keep_the_webpki_baseline() {
        let extras = load_extra_roots_from(None, None).expect("the system stores are read best effort");
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let baseline = roots.len();
        roots.add_parsable_certificates(extras);
        assert!(
            roots.len() >= baseline,
            "system certificates may only add to the webpki baseline"
        );
        // The shared store builds too and keeps the baseline.
        let store = root_store().expect("the root store builds with the system certificate stores");
        assert!(store.len() >= webpki_roots::TLS_SERVER_ROOTS.len());
    }
}
