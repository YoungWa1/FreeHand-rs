//! The one place a handler hands blocking work to a worker thread.
//!
//! Every route that touches the filesystem, a model client or a session store has to leave the async runtime's
//! thread first: those calls are synchronous, and one of them holding a core through an `await` would stall every
//! other request. Each call site used to repeat the same `JoinError` arm by hand; the helpers below keep that
//! arm in a single place, so a worker that panicked or was cancelled always becomes the same fixed 500 envelope
//! instead of a dropped connection.

use crate::control::RouteError;
use crate::http::reply;

/// Run one fallible blocking closure and return its `io::Result`.
///
/// An `io::Error` becomes the fixed 500 with an `OSError` detail — the shape upstream's catch-all produces when an
/// `OSError` escapes a handler. A caller whose status is not 500 (a 404 for a missing file, say) maps its own error
/// and uses [`run`] instead.
pub async fn io<T: Send + 'static>(f: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> Result<T, RouteError> {
    run(move || f().map_err(|error| reply::unexpected_error(format!("OSError: {error}")))).await
}

/// Run one blocking closure that already returns a [`RouteError`].
///
/// The worker's own result is passed through untouched; only the `JoinError` — a panic or a cancellation, neither of
/// which a route can recover from — becomes the fixed 500 with the `JoinError: {error}` detail the call sites used.
pub async fn run<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, RouteError> + Send + 'static,
) -> Result<T, RouteError> {
    match tokio::task::spawn_blocking(f).await {
        Ok(result) => result,
        Err(error) => Err(reply::unexpected_error(format!("JoinError: {error}"))),
    }
}

/// Run one blocking closure whose failure carries its **own** envelope, translating it with `map`.
///
/// A module error is not a [`RouteError`] — `ExtrasError::NotFound` is a 404 while every other one is a 409
/// `refused`, `CopilotError` is a fixed "unknown" — so the closure returns the module's own type and `map` builds
/// the reply. The `JoinError` arm stays here, exactly as in [`run`].
pub async fn mapped<T: Send + 'static, E: Send + 'static>(
    f: impl FnOnce() -> Result<T, E> + Send + 'static,
    map: impl FnOnce(E) -> RouteError + Send + 'static,
) -> Result<T, RouteError> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(map(error)),
        Err(error) => Err(reply::unexpected_error(format!("JoinError: {error}"))),
    }
}
