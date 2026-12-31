//! R7-12: the shared TLS root loader trusts a CA supplied through `SSL_CERT_FILE` / `SSL_CERT_DIR` for both the
//! HTTPS transport and the WebSocket client, while keeping the webpki-roots baseline.
//!
//! Everything runs against local `127.0.0.1` servers built from the `tests/fixtures/tls` self-signed CA and
//! `localhost`/`127.0.0.1` leaf certificate. No test reaches the network. The environment variables are
//! process-global, so the tests in this binary hold one mutex while they change them and restore the old values
//! afterwards; other test binaries are separate processes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::StreamExt;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use freehand_providers::transport::post_json;
use freehand_providers::ws::WsConn;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved_file: Option<OsString>,
    saved_dir: Option<OsString>,
}

impl EnvGuard {
    fn new(cert_file: Option<&Path>, cert_dir: Option<&Path>) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let saved_file = std::env::var_os("SSL_CERT_FILE");
        let saved_dir = std::env::var_os("SSL_CERT_DIR");
        match cert_file {
            Some(path) => std::env::set_var("SSL_CERT_FILE", path),
            None => std::env::remove_var("SSL_CERT_FILE"),
        }
        match cert_dir {
            Some(path) => std::env::set_var("SSL_CERT_DIR", path),
            None => std::env::remove_var("SSL_CERT_DIR"),
        }
        Self {
            _lock: lock,
            saved_file,
            saved_dir,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.saved_file.take() {
            Some(value) => std::env::set_var("SSL_CERT_FILE", value),
            None => std::env::remove_var("SSL_CERT_FILE"),
        }
        match self.saved_dir.take() {
            Some(value) => std::env::set_var("SSL_CERT_DIR", value),
            None => std::env::remove_var("SSL_CERT_DIR"),
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("tls")
        .join(name)
}

fn server_config() -> Arc<rustls::ServerConfig> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(fixture("server.crt"))
        .expect("server certificate fixture")
        .map(|cert| cert.expect("certificate PEM").into_owned())
        .collect();
    let key = PrivateKeyDer::from_pem_file(fixture("server-key.pkcs8")).expect("server key fixture");
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("server TLS config");
    Arc::new(config)
}

/// A local HTTPS server answering every request with `200 {"ok":true}`.
async fn spawn_https_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();
    let acceptor = TlsAcceptor::from(server_config());
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut head = Vec::new();
                let mut buffer = [0u8; 1024];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match tls.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => head.extend_from_slice(&buffer[..read]),
                    }
                }
                let body = r#"{"ok":true}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tls.write_all(response.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    port
}

/// A local `wss://` server accepting the WebSocket upgrade after the TLS handshake.
async fn spawn_ws_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().unwrap().port();
    let acceptor = TlsAcceptor::from(server_config());
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Ok(mut socket) = tokio_tungstenite::accept_async(tls).await else {
                    return;
                };
                while let Some(Ok(_message)) = socket.next().await {}
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn https_transport_trusts_a_custom_ca_only_when_it_is_configured() {
    let port = spawn_https_server().await;
    let url = format!("https://127.0.0.1:{port}/v1/test");

    // Baseline: the private CA is not in webpki-roots, so verification fails with the terminal ssl_cert code.
    {
        let _env = EnvGuard::new(None, None);
        let err = post_json(&url, &[], b"{}".to_vec())
            .await
            .expect_err("the self-signed CA is not a public root");
        assert_eq!(err.code(), Some("ssl_cert"), "{}", err.body());
    }

    // An unrelated CA in SSL_CERT_FILE is loaded but does not make this server trusted.
    {
        let _env = EnvGuard::new(Some(&fixture("other-ca.crt")), None);
        let err = post_json(&url, &[], b"{}".to_vec())
            .await
            .expect_err("an unrelated CA must not trust the server");
        assert_eq!(err.code(), Some("ssl_cert"), "{}", err.body());
    }

    // SSL_CERT_FILE with the issuer CA makes the request succeed.
    {
        let _env = EnvGuard::new(Some(&fixture("ca.crt")), None);
        let response = post_json(&url, &[], b"{}".to_vec())
            .await
            .expect("SSL_CERT_FILE must be trusted by the HTTPS transport");
        assert_eq!(response.status.as_u16(), 200);
        assert_eq!(response.body, r#"{"ok":true}"#);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn https_transport_trusts_a_custom_ca_from_ssl_cert_dir() {
    let port = spawn_https_server().await;
    let url = format!("https://127.0.0.1:{port}/v1/test");
    let dir = std::env::temp_dir().join(format!("freehand-tls-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp cert dir");
    std::fs::copy(fixture("ca.crt"), dir.join("freehand-test-ca.pem")).expect("copy CA");

    let response = {
        let _env = EnvGuard::new(None, Some(&dir));
        post_json(&url, &[], b"{}".to_vec())
            .await
            .expect("SSL_CERT_DIR must be trusted by the HTTPS transport")
    };
    assert_eq!(response.status.as_u16(), 200);
    assert_eq!(response.body, r#"{"ok":true}"#);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn websocket_connect_trusts_a_custom_ca_from_ssl_cert_file() {
    let port = spawn_ws_server().await;
    let url = format!("wss://127.0.0.1:{port}/backend-api");

    {
        let _env = EnvGuard::new(None, None);
        let result = WsConn::connect(&url, &[]).await;
        assert!(
            result.is_err(),
            "the self-signed CA must not be trusted by webpki-roots"
        );
    }

    {
        let _env = EnvGuard::new(Some(&fixture("ca.crt")), None);
        let mut conn = WsConn::connect(&url, &[])
            .await
            .expect("SSL_CERT_FILE must be trusted by the WebSocket client");
        conn.close().await;
    }
}
