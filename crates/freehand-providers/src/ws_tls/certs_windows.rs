//! The Windows certificate stores (`ROOT`, `CA`) as rustls trust anchors.
//!
//! Upstream Python's `ssl.create_default_context()` trusts the Windows system stores through OpenSSL's default
//! verify paths. This port has no `rustls-native-certs`, so the stores are read directly through the CryptoAPI
//! (`crypt32.dll`) exposed by `windows-sys`.
//!
//! Both the current user and the local machine locations are read: `certutil -addstore` run elevated and group
//! policy write the local machine stores, while `CertOpenSystemStoreW` only opens the current user location.
//! Every failure is best effort — a store that cannot be opened or an entry that cannot be copied is skipped, so
//! the shared loader never fails because of one unreadable store. Each DER certificate is validated by the
//! caller's `rustls::RootCertStore` before it is trusted.

use rustls::pki_types::CertificateDer;
use windows_sys::Win32::Security::Cryptography::{
    CertCloseStore, CertEnumCertificatesInStore, CertOpenStore, CertOpenSystemStoreW, CERT_CONTEXT,
    CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG, CERT_SYSTEM_STORE_LOCAL_MACHINE, HCERTSTORE,
};

/// `CertOpenSystemStoreW` / `CertOpenStore` take a NUL-terminated UTF-16 store name.
const ROOT: [u16; 5] = [b'R' as u16, b'O' as u16, b'O' as u16, b'T' as u16, 0];
const CA: [u16; 3] = [b'C' as u16, b'A' as u16, 0];

/// Every encoded certificate in the current user's and local machine's `ROOT` and `CA` stores, in store order.
pub(crate) fn system_roots() -> Vec<CertificateDer<'static>> {
    let mut out = Vec::new();
    for name in [ROOT.as_slice(), CA.as_slice()] {
        // SAFETY: `name` is a valid NUL-terminated UTF-16 string that outlives the call; `0` is the legacy
        // provider handle this API ignores. A null return is handled by `collect_store`.
        let current_user = unsafe { CertOpenSystemStoreW(0, name.as_ptr()) };
        collect_store(current_user, &mut out);
        // The local machine location: group policy and `certutil -addstore` (elevated) install enterprise roots
        // there, which the current-user call above cannot see.
        // SAFETY: `CERT_STORE_PROV_SYSTEM_W` selects a system store whose name is `name` (`pv_para`, a
        // NUL-terminated UTF-16 string); flags select the read-only LocalMachine location, and no provider handle,
        // encoding or other parameter is used. A null return is handled by `collect_store`.
        let local_machine = unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                0,
                0,
                CERT_SYSTEM_STORE_LOCAL_MACHINE | CERT_STORE_READONLY_FLAG,
                name.as_ptr().cast(),
            )
        };
        collect_store(local_machine, &mut out);
    }
    out
}

/// Append the certificates of one open store and close it. A null store is ignored.
fn collect_store(store: HCERTSTORE, out: &mut Vec<CertificateDer<'static>>) {
    if store.is_null() {
        return;
    }
    let mut context: *const CERT_CONTEXT = std::ptr::null();
    loop {
        // SAFETY: `store` is an open store handle. `context` is null on the first call and otherwise the context
        // returned by the previous iteration; `CertEnumCertificatesInStore` frees that previous context before
        // returning the next one, and also on the final null return, so no context is leaked or freed twice.
        let next = unsafe { CertEnumCertificatesInStore(store, context) };
        if next.is_null() {
            break;
        }
        context = next;
        // SAFETY: `next` is a non-null `CERT_CONTEXT` owned by the enumeration until the next call, so
        // `pbCertEncoded`/`cbCertEncoded` describe a readable DER slice for the length of this copy.
        let (encoded, len) = unsafe { ((*next).pbCertEncoded.cast_const(), (*next).cbCertEncoded as usize) };
        if !encoded.is_null() && len > 0 {
            // SAFETY: `encoded` points to `len` initialized bytes owned by the certificate context.
            let der = unsafe { std::slice::from_raw_parts(encoded, len) };
            out.push(CertificateDer::from(der.to_vec()));
        }
    }
    // SAFETY: `store` is an open store handle that no longer has any context checked out; flags 0 closes it and
    // releases its resources.
    unsafe {
        CertCloseStore(store, 0);
    }
}
