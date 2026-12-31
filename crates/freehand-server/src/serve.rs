//! Starting the router on a real loopback socket, which `router` alone cannot do.
//!
//! `server.py` has `make_server` (bind → `ThreadingHTTPServer`) and `address` (the URL with the token). This module
//! is those two, plus the one ordering rule the cookie and `Host` check depend on: the hub must learn its **real**
//! port *after* `bind(0)` hands one out and *before* the first request arrives, because `Hub::cookie_name` and
//! `auth::host_is_own` both embed it (`server.make_server`, `667-669`).
//!
//! The idle watchdog and the `web.json` bookkeeping stay in the caller (`freehand-cli/src/web.rs`): upstream keeps
//! them in `daemon.py`, not in `server.py`, and a foreground `freehand web` must not have them at all.

use std::io::Read;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};

use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::Notify;

use crate::hub::Hub;

/// A bound, not-yet-running server: the listener exists, so the port is known and can be advertised.
pub struct BoundServer {
    hub: Arc<Hub>,
    listener: TcpListener,
    local_addr: SocketAddr,
    shutdown: Arc<Notify>,
}

impl BoundServer {
    /// Bind `addr` (`127.0.0.1:0` for any free port), then publish the real port on the hub.
    pub async fn bind(hub: Hub, addr: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        hub.set_port(local_addr.port());
        let hub = Arc::new(hub);
        // `server.make_server` (0.2.1): `hub.search_index.warm()` indexes in the background when the sessions
        // folder exists, so the first search does not wait for the initial SQLite build.
        if hub.freehand_home().join("sessions").is_dir() || hub.sessions_root().is_dir() {
            hub.warm_search_index();
        }
        Ok(Self {
            hub,
            listener,
            local_addr,
            shutdown: Arc::new(Notify::new()),
        })
    }

    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// `server.address(httpd, hub)` (`server.address`): the address the terminal prints and the desktop shell
    /// asserts on — loopback, the real port, and the token as the first query parameter.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/?token={}", self.local_addr.port(), self.hub.token)
    }

    /// How `POST /api/shutdown` stops this server once the caller has stored it on the hub.
    ///
    /// Cheap to spawn a second watcher with (the idle timer does): `Notify` keeps one permit, and a second
    /// notification is harmless — `run` is already on its way out.
    pub fn shutdown_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let notify = Arc::clone(&self.shutdown);
        Arc::new(move || notify.notify_one())
    }

    /// Serve until [`BoundServer::shutdown_handle`] is called, then let in-flight responses finish.
    pub async fn run(self) -> std::io::Result<()> {
        let BoundServer {
            hub,
            listener,
            shutdown,
            ..
        } = self;
        let previews = Arc::clone(&hub);
        // Both the shutdown handle and the hub: when the handle fires, end every SSE stream too (F45/F83).
        let hub_signal = Arc::clone(&hub);
        let result = axum::serve(listener, crate::server::router_shared(hub))
            .with_graceful_shutdown(async move {
                shutdown.notified().await;
                hub_signal.begin_shutdown();
            })
            .await;
        // `server.Hub.sign_in.opened`: closing the server closes the preview origin it opened.
        previews.html_previews.close();
        result
    }
}

/// Bind and serve until shutdown: the one-line entry for a caller with no early URL to print.
pub async fn serve(hub: Hub, addr: SocketAddr) -> std::io::Result<()> {
    BoundServer::bind(hub, addr).await?.run().await
}

/// What this installation's code is: 16 hex characters that change with the binary.
///
/// `daemon.serve` hashes the package files, or the executable when frozen. A Rust build *is* the executable, so
/// that is the whole input. `FREEHAND_WEB_BUILD` overrides it the same way it does upstream — that is how a test
/// gets two builds out of one installation.
pub fn build_id() -> String {
    if let Ok(value) = std::env::var("FREEHAND_WEB_BUILD") {
        if !value.is_empty() {
            return value;
        }
    }
    // The executable is immutable for the process lifetime, so hash it once instead of once per Hub/build call.
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            let mut hasher = Sha256::new();
            match std::fs::File::open(std::env::current_exe().unwrap_or_default()) {
                Ok(mut file) => {
                    let mut block = vec![0_u8; 64 * 1024];
                    loop {
                        match file.read(&mut block) {
                            Ok(0) => break,
                            Ok(read) => hasher.update(&block[..read]),
                            Err(_) => break,
                        }
                    }
                }
                // An executable that cannot be read has no identity to hash; the version is the honest fallback.
                Err(_) => hasher.update(env!("CARGO_PKG_VERSION").as_bytes()),
            }
            hasher
                .finalize()
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02x}"))
                .collect()
        })
        .clone()
}
