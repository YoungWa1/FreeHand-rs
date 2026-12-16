//! The JSON body, read only after [`AllowedPost`](crate::http::auth::AllowedPost) passed.
//!
//! Ported from `server.Handler.body`. Three refusals carry their own message and close the connection, because the
//! request may have been refused before its body was read (`server.Handler.body`):
//!
//! * a `Content-Length` that is not a non-negative integer → 400;
//! * a declared length above `body_max` → 413;
//! * a body that is not JSON → 400, and one that is JSON but not an object → 400.

use std::sync::Arc;

use axum::async_trait;
use axum::body::Bytes;
use axum::extract::{FromRef, FromRequest, Request};
use axum::http::{header, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use crate::http::reply;
use crate::hub::Hub;

/// The request body as an object: every handler takes `data.get("…")` from it, never a typed struct.
#[derive(Debug)]
pub struct JsonBody(pub serde_json::Map<String, Value>);

impl JsonBody {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }
}

#[async_trait]
impl<S> FromRequest<S> for JsonBody
where
    S: Send + Sync,
    Arc<Hub>: FromRef<S>,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let hub = Arc::<Hub>::from_ref(state);
        let raw = request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("0")
            .trim()
            .to_string();
        let declared: i64 = match raw.parse() {
            Ok(n) if n >= 0 => n,
            _ => return Err(refuse(StatusCode::BAD_REQUEST, "Invalid Content-Length header.")),
        };
        if declared as u64 > hub.config.body_max as u64 {
            return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large."));
        }
        let limit = hub.config.body_max.saturating_add(1);
        let bytes: Bytes = match axum::body::to_bytes(request.into_body(), limit).await {
            Ok(bytes) => bytes,
            Err(_) => return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large.")),
        };
        // `json.loads(b"" or b"{}")`: an absent body is an empty object, not a parse error.
        let value: Value = if bytes.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_) => return Err(refuse(StatusCode::BAD_REQUEST, "The request body is not JSON.")),
            }
        };
        match value {
            Value::Object(map) => Ok(Self(map)),
            _ => Err(refuse(
                StatusCode::BAD_REQUEST,
                "The request body must be a JSON object.",
            )),
        }
    }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    reply::json_with_close(status, json!({ "error": message, "code": "error" }), true)
}
