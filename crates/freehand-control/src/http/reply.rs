//! The reply envelope. Ported from `server.Handler.reply`.
//!
//! Every response of this server carries `Cache-Control: no-store`, `X-Content-Type-Options: nosniff` and
//! `Referrer-Policy: no-referrer`, and a route may add its own `Cache-Control` on top. Python does that with two
//! `send_header` calls, so the wire really does carry two headers; `HeaderMap::insert` would collapse them, and
//! only `append` reproduces the original.

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

pub const TEXT_PLAIN: &str = "text/plain; charset=utf-8";
pub const JSON_UTF8: &str = "application/json; charset=utf-8";

/// `server.Hub.sign_in.run`.
const UNEXPECTED: &str = "Something went wrong in Freehand's local service. Try again; if it happens again, \
Service health in Settings has diagnostics to copy.";

/// The one reply shape: content type, length, the three always-on headers, `Connection: close` when asked, then
/// the caller's own headers — appended, so a second `Cache-Control` survives.
pub fn reply(status: StatusCode, body: Bytes, ctype: &str, extra: &[(&str, String)], close: bool) -> Response {
    let length = body.len();
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(ctype) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    if let Ok(value) = HeaderValue::from_str(&length.to_string()) {
        headers.insert(header::CONTENT_LENGTH, value);
    }
    headers.append(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if close {
        headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    for (name, value) in extra {
        if let (Ok(name), Ok(value)) = (name.parse::<HeaderName>(), HeaderValue::from_str(value.as_str())) {
            headers.append(name, value);
        }
    }
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

/// `json()` without a connection decision (`server.Handler.json`).
pub fn json(status: StatusCode, payload: Value) -> Response {
    json_with_close(status, payload, false)
}

/// `json()` when the request is being refused before its body is read: the connection cannot carry another
/// request, so it says so (`server.Handler.json`, `963-966`, `970-971`).
pub fn json_with_close(status: StatusCode, payload: Value, close: bool) -> Response {
    let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    reply(status, Bytes::from(body), JSON_UTF8, &[], close)
}

/// The fixed 500: what to do first, with the technical detail kept apart for a bug report (`server.Hub.sign_in.opened`).
pub fn unexpected(detail: impl Into<String>) -> Response {
    unexpected_error(detail).into_response()
}

/// The same fixed 500 as a [`crate::control::RouteError`], for a handler that returns `Result<_, RouteError>`.
///
/// The payload is built here, in the source's key order, rather than through `RouteError::api_with`: that would put
/// `code` before `detail` and change the bytes of a reply the tests compare.
pub fn unexpected_error(detail: impl Into<String>) -> crate::control::RouteError {
    let detail: String = detail.into().chars().take(2000).collect();
    crate::control::RouteError::Api {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        payload: json!({ "error": UNEXPECTED, "detail": detail, "code": "error" }),
    }
}

/// A failure nobody planned for, as a handler return value.
///
/// Handlers return `Result<Response, Unexpected>`: a mapped failure becomes its own reply, and an unmapped one
/// becomes the fixed 500 instead of a dropped connection.
#[derive(Debug)]
pub struct Unexpected(pub String);

impl IntoResponse for Unexpected {
    fn into_response(self) -> Response {
        unexpected(self.0)
    }
}
