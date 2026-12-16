//! Helpers shared by the server integration tests.
//!
//! Only helpers whose bodies were byte-for-byte identical in every file that had them live here; a per-file
//! variant (a different signature, a different message, a per-file `PORT`) stays in its own test file.

#![allow(dead_code)] // each test binary sees the whole module but only calls part of it

use std::path::{Path, PathBuf};

use axum::body::{Body, Bytes};
use axum::http::Request;
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use freehand_agent::turn::{ModelFailure, ModelReply};

/// Drive one request through the router and hand back the response.
pub async fn send(app: &Router, request: Request<Body>) -> Response {
    app.clone().oneshot(request).await.expect("response")
}

/// The page the server hands out: the crate-local copy when present, else the upstream checkout.
pub fn page_dir() -> Option<PathBuf> {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    if local.is_dir() {
        return Some(local);
    }
    let upstream = PathBuf::from(r"E:\Agent\FreeHand\src\freehand\web");
    upstream.is_dir().then_some(upstream)
}

/// Collect a response body as raw bytes.
pub async fn bytes_of(response: Response) -> Bytes {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
}

/// Parse a response body as JSON.
pub async fn json_of(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

/// The canned assistant text reply the scripted model hands out.
pub fn text_reply(text: &str) -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: vec![json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        })],
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

/// Percent-encode a path for a query value the way a browser would; `query_first` decodes it back.
pub fn encode_path(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || "-_.~/".contains(ch) {
                ch.to_string()
            } else {
                format!("%{:02X}", ch as u32)
            }
        })
        .collect()
}
