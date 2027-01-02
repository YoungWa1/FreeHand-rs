//! Who is asking. Ported from `server.Hub.remove`.
//!
//! The four checks are, in order: `Host` must be a loopback origin with *this* port, `Origin` (when present) the
//! same, a changing request's `Content-Type` media type (before the semicolon) must be `application/json`, compared
//! ASCII case-insensitively (RFC 9110 8.3.1), and the `Bearer` token (scheme case-insensitive) must equal the
//! server's token in constant time. A browser on another origin can send neither the token nor a JSON content type
//! by form, which is the CSRF boundary.
//!
//! [`AllowedGet`] and [`AllowedPost`] are separate types because their refusals differ: text for a navigation,
//! JSON plus `Connection: close` for a request whose body is not read. Being the first handler argument is what
//! keeps the body unread — an extractor to the right of them only runs after the check passed.

use std::sync::Arc;

use axum::async_trait;
use axum::body::Bytes;
use axum::extract::{FromRef, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::json;

use crate::http::reply;
use crate::hub::Hub;

/// `server.Hub.create`.
pub const GET_DENIED: &[u8] = b"Open Freehand with the address `freehand web` printed; this one carries no sign-in.\n";

/// `server.Hub.create`.
pub const POST_DENIED: &str = "This request did not come from Freehand's own page.";

/// `server.Hub.create`.
pub const BAD_LINK: &[u8] = b"This link is not valid for the running server.\n";
/// `server.Hub.create` (0.1.4): the Host header is not this server's own.
pub const HOST_DENIED: &[u8] = b"Not this server's host.\n";

/// `own_origin()`: the two loopback spellings with the real listening port (`server.Hub.create`).
pub fn own_origin(hub: &Hub) -> [String; 2] {
    let port = hub.port();
    [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}")]
}

/// `Host` alone (`server.Handler.own_origin`): missing means `http://`, which matches nothing.
///
/// Only the exact lowercase loopback spellings `127.0.0.1:<port>` and `localhost:<port>` are accepted (X D18);
/// `[::1]` and mixed-case hosts are refused, matching the upstream `own_origin()` list.
pub fn host_is_own(headers: &HeaderMap, hub: &Hub) -> bool {
    let host = header_text(headers, header::HOST).unwrap_or("");
    let origin = format!("http://{host}");
    own_origin(hub).contains(&origin)
}

/// `allowed(changing)` (`server.Handler.allowed`).
pub fn allowed(headers: &HeaderMap, hub: &Hub, changing: bool) -> bool {
    if !host_is_own(headers, hub) {
        return false;
    }
    if let Some(origin) = header_text(headers, header::ORIGIN) {
        if !own_origin(hub).iter().any(|own| own == origin) {
            return false;
        }
    }
    if changing {
        let ctype = header_text(headers, header::CONTENT_TYPE).unwrap_or("");
        // The media type is ASCII case-insensitive (RFC 9110 8.3.1); parameters after `;` are still ignored.
        if !ctype
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
        {
            return false;
        }
    }
    // 0.1.4 removed the cookie: the page keeps the token in this origin's storage and sends `Bearer`.
    let mut given = String::new();
    if let Some(value) = header_text(headers, header::AUTHORIZATION) {
        if let Some(token) = strip_prefix_ascii_case(value, "Bearer ") {
            given = token.to_string();
        }
    }
    constant_time_eq(given.as_bytes(), hub.token.as_bytes())
}

/// `allowed(changing=False, query, path)` (`server.Handler.allowed`, 0.1.4): a GET may also use a ticket.
///
/// The model-icon SVGs are public brand assets (still behind the Host check). Everything else needs the cookie,
/// the `Bearer` token, or a ticket valid for exactly this path.
pub fn allowed_read(headers: &HeaderMap, uri: &axum::http::Uri, hub: &Hub) -> bool {
    if !host_is_own(headers, hub) {
        return false;
    }
    let path = uri.path();
    if path.starts_with("/api/model-icons/") && path.ends_with(".svg") {
        return true;
    }
    if let Some(query) = uri.query() {
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if key == "ticket" && !value.is_empty() && hub.ticket_allows(value, path) {
                return true;
            }
        }
    }
    allowed(headers, hub, false)
}

/// `hmac.compare_digest`: compare everything, not up to the first difference.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// ASCII case-insensitive prefix test for header values: HTTP auth schemes and media types are case-insensitive
/// (RFC 9110 11.6.2, 8.3.1), so `Bearer`/`bearer` are the same scheme.
fn strip_prefix_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        value.get(prefix.len()..)
    } else {
        None
    }
}

fn header_text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// A read-only request: a refusal is `text/plain`, so the desktop shell's navigation branch can show it.
pub struct AllowedGet;

#[async_trait]
impl<S> FromRequestParts<S> for AllowedGet
where
    S: Send + Sync,
    Arc<Hub>: FromRef<S>,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let hub = Arc::<Hub>::from_ref(state);
        if !host_is_own(&parts.headers, &hub) {
            return Err(reply::reply(
                StatusCode::FORBIDDEN,
                Bytes::from_static(HOST_DENIED),
                reply::TEXT_PLAIN,
                &[],
                false,
            ));
        }
        if allowed_read(&parts.headers, &parts.uri, &hub) {
            Ok(Self)
        } else {
            Err(reply::reply(
                StatusCode::FORBIDDEN,
                Bytes::from_static(GET_DENIED),
                reply::TEXT_PLAIN,
                &[],
                false,
            ))
        }
    }
}

/// A changing request: a refusal is the JSON envelope and closes the connection, because the body is not read.
pub struct AllowedPost;

#[async_trait]
impl<S> FromRequestParts<S> for AllowedPost
where
    S: Send + Sync,
    Arc<Hub>: FromRef<S>,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let hub = Arc::<Hub>::from_ref(state);
        if allowed(&parts.headers, &hub, true) {
            Ok(Self)
        } else {
            Err(reply::json_with_close(
                StatusCode::FORBIDDEN,
                json!({ "error": POST_DENIED, "code": "forbidden" }),
                true,
            ))
        }
    }
}
