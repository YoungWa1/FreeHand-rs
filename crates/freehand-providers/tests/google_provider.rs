//! Vertex AI: the Google Cloud sign-in as the credential, and the two wire shapes it signs.
//!
//! Every test drives [`freehand_providers::send::send`] through an injected [`HttpOnce`]: the OAuth token endpoint and
//! the model endpoint are both fakes, so nothing here reaches Google. The ADC file is a temporary
//! `authorized_user` file named by `GOOGLE_APPLICATION_CREDENTIALS`; no real sign-in is required or faked.
//!
//! Expected text comes from `auth.GOOGLE_LOGIN` (`GOOGLE_LOGIN`, the refresh-failure sentence) and from
//! `anthropic.lib.vertex._client` (the `:streamRawPredict` path, `anthropic_version`, the `Authorization` header).
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_providers::google;
use freehand_providers::provider::Provider;
use freehand_providers::send::{send, HttpOnce, SendConfig};
use freehand_providers::transport::Response;
use serde_json::{json, Value};
mod common;

use common::*;

/// The env and the token cache are process-wide; every test that touches them runs one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: OnceLock<Mutex<()>> = OnceLock::new();
    SERIAL
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("fh-google-provider-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("temporary directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }

    fn remove(key: &'static str) -> Self {
        let previous = std::env::var_os(key);
        std::env::remove_var(key);
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

const TOKEN_URI: &str = "http://127.0.0.1:9/token";

/// A temporary ADC file for `gcloud auth application-default login`, with the token endpoint pointed at the fake.
fn adc_file(temp: &TempDir) -> std::path::PathBuf {
    let path = temp.0.join("application_default_credentials.json");
    let text = json!({
        "type": "authorized_user",
        "client_id": "cid.apps.googleusercontent.com",
        "client_secret": "secret",
        "refresh_token": "refresh-token",
        "token_uri": TOKEN_URI,
    });
    std::fs::write(&path, serde_json::to_string(&text).expect("ADC JSON")).expect("ADC file");
    path
}

#[derive(Debug, Clone)]
struct Call {
    url: String,
    headers: Vec<(String, String)>,
    body: String,
}

/// The fake Google: a token endpoint and a model endpoint, with scripted answers per request.
struct FakeGoogle {
    calls: Mutex<Vec<Call>>,
    token_replies: Mutex<Vec<Response>>,
    model_replies: Mutex<Vec<Response>>,
}

impl FakeGoogle {
    fn new(token_replies: Vec<Response>, model_replies: Vec<Response>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            token_replies: Mutex::new(token_replies),
            model_replies: Mutex::new(model_replies),
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().expect("calls").clone()
    }

    fn model_calls(&self) -> Vec<Call> {
        self.calls().into_iter().filter(|call| call.url != TOKEN_URI).collect()
    }

    fn token_calls(&self) -> Vec<Call> {
        self.calls().into_iter().filter(|call| call.url == TOKEN_URI).collect()
    }
}

impl HttpOnce for FakeGoogle {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, freehand_providers::ModelError>> + Send + 'a>> {
        self.calls.lock().expect("calls").push(Call {
            url: url.to_string(),
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
        let reply = if url == TOKEN_URI {
            self.token_replies.lock().expect("token replies").remove(0)
        } else {
            self.model_replies.lock().expect("model replies").remove(0)
        };
        Box::pin(async move { Ok(reply) })
    }
}

fn reply(status: u16, content_type: &str, body: &str) -> Response {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_str(content_type).expect("content type"),
    );
    Response {
        status: reqwest::StatusCode::from_u16(status).expect("status"),
        headers,
        body: body.to_string(),
    }
}

fn token_reply(token: &str) -> Response {
    reply(
        200,
        "application/json",
        &json!({"access_token": token, "expires_in": 3600}).to_string(),
    )
}

fn chat_reply() -> Response {
    reply(
        200,
        "application/json",
        &json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "model": "google/gemini-4-neon",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hello"},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5},
        })
        .to_string(),
    )
}

fn claude_stream() -> Response {
    let stream = [
        "event: message_start",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-opus-5-5\",\
         \"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}",
        "",
        "event: content_block_start",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}",
        "",
        "event: content_block_delta",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\
         \"text\":\"2+2 is 4.\"}}",
        "",
        "event: content_block_stop",
        "data: {\"type\":\"content_block_stop\",\"index\":0}",
        "",
        "event: message_delta",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\
         \"usage\":{\"output_tokens\":5}}",
        "",
        "event: message_stop",
        "data: {\"type\":\"message_stop\"}",
        "",
    ]
    .join("\n");
    reply(200, "text/event-stream", &stream)
}

#[tokio::test]
async fn vertex_gemini_chat_is_signed_with_the_google_access_token() {
    let _guard = serial();
    let temp = TempDir::new("chat");
    let adc = adc_file(&temp);
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    google::forget_token();

    let http = FakeGoogle::new(vec![token_reply("ya29.test-token")], vec![chat_reply()]);
    let mut config = json!({
        "model": "google/gemini-4-neon",
        "provider": "openai-chat",
        "auth": "google",
        "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
        "stream": false,
    });
    config["api_key_env"] = json!("GOOGLE_VERTEX_HAS_NO_KEY"); // no such variable: the sign-in is the credential
    let cfg = SendConfig::new(Provider::Chat, config);
    let items = [json!({"role": "user", "content": "hi"})];
    let sent = send(&items, &cfg, &[], &http).await.expect("send");

    // The token first: the refresh-token grant against the ADC file's token_uri.
    let tokens = http.token_calls();
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        tokens[0].body,
        "grant_type=refresh_token&refresh_token=refresh-token&client_id=cid.apps.googleusercontent.com&client_secret=secret"
    );
    // Then the Vertex OpenAI-compatible endpoint, with the access token as a Bearer credential and no API key.
    let calls = http.model_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].url,
        "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi/chat/completions"
    );
    assert_eq!(
        header(&calls[0].headers, "Authorization"),
        Some("Bearer ya29.test-token")
    );
    assert_eq!(header(&calls[0].headers, "x-api-key"), None);
    let body: Value = serde_json::from_str(&calls[0].body).expect("chat body");
    assert_eq!(body["model"], "google/gemini-4-neon");
    assert_eq!(sent.status, "completed");
}

#[tokio::test]
async fn vertex_claude_uses_the_publishers_path_and_the_vertex_body() {
    let _guard = serial();
    let temp = TempDir::new("claude");
    let adc = adc_file(&temp);
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    google::forget_token();

    let http = FakeGoogle::new(vec![token_reply("ya29.claude-token")], vec![claude_stream()]);
    let config = json!({
        "model": "claude-opus-5-5",
        "provider": "anthropic",
        "auth": "google",
        "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global",
        "prompt": "You are helpful.",
    });
    let cfg = SendConfig::new(Provider::Anthropic, config);
    let items = [json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})];
    let sent = send(&items, &cfg, &[], &http).await.expect("send");
    assert_eq!(sent.status, "completed");
    assert_eq!(sent.items[0]["content"][0]["text"], "2+2 is 4.");

    let calls = http.model_calls();
    assert_eq!(calls.len(), 1);
    // `anthropic.lib.vertex._prepare_options`: the model moves into the path and the call always streams.
    assert_eq!(
        calls[0].url,
        "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/publishers/anthropic/models/\
         claude-opus-5-5:streamRawPredict"
    );
    // `AnthropicVertex._prepare_request` + the SDK's default headers.
    assert_eq!(
        header(&calls[0].headers, "Authorization"),
        Some("Bearer ya29.claude-token")
    );
    assert_eq!(header(&calls[0].headers, "anthropic-version"), Some("2023-06-01"));
    assert_eq!(header(&calls[0].headers, "x-api-key"), None);
    let body: Value = serde_json::from_str(&calls[0].body).expect("claude body");
    assert_eq!(body.get("model"), None, "the model is in the path, not the body");
    assert_eq!(body["anthropic_version"], json!("vertex-2023-10-16"));
    assert_eq!(body["stream"], json!(true));
    assert_eq!(body["system"], json!("You are helpful."));
}

#[tokio::test]
async fn a_401_refreshes_the_google_token_once_and_retries() {
    let _guard = serial();
    let temp = TempDir::new("refresh");
    let adc = adc_file(&temp);
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    google::forget_token();

    let http = FakeGoogle::new(
        vec![token_reply("ya29.first"), token_reply("ya29.second")],
        vec![
            reply(
                401,
                "application/json",
                r#"{"error":"Request had invalid authentication credentials."}"#,
            ),
            chat_reply(),
        ],
    );
    let mut config = json!({
        "model": "google/gemini-4-neon",
        "provider": "openai-chat",
        "auth": "google",
        "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
        "stream": false,
    });
    config["api_key_env"] = json!("GOOGLE_VERTEX_HAS_NO_KEY");
    let cfg = SendConfig::new(Provider::Chat, config);
    let sent = send(&[json!({"role": "user", "content": "hi"})], &cfg, &[], &http)
        .await
        .expect("the retried call succeeds");

    let tokens = http.token_calls();
    assert_eq!(tokens.len(), 2, "the 401 forces a second refresh");
    let calls = http.model_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(header(&calls[0].headers, "Authorization"), Some("Bearer ya29.first"));
    assert_eq!(header(&calls[1].headers, "Authorization"), Some("Bearer ya29.second"));
    assert_eq!(sent.status, "completed");
}

#[tokio::test]
async fn no_google_sign_in_is_upstreams_login_sentence_before_any_request() {
    let _guard = serial();
    let temp = TempDir::new("absent");
    let root = temp.0.join("cloud");
    std::fs::create_dir_all(&root).expect("root");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", root.join("missing.json"));
    google::forget_token();
    let http = FakeGoogle::new(vec![], vec![]);
    let cfg = SendConfig::new(
        Provider::Chat,
        json!({
            "model": "google/gemini-4-neon",
            "provider": "openai-chat",
            "auth": "google",
            "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
        }),
    );
    let error = send(&[json!({"role": "user", "content": "hi"})], &cfg, &[], &http)
        .await
        .expect_err("no credential");
    // `auth.google_token`: `google.auth.default` failing is `NeedLogin(GOOGLE_LOGIN)`; the
    // `GOOGLE_APPLICATION_CREDENTIALS names …, which does not exist.` sentence belongs to the pre-flight
    // `google_problem()` check the CLI/server make, not to the send layer.
    assert_eq!(
        error.body(),
        "Not signed in to Google Cloud. Run `gcloud auth application-default login`."
    );
    assert!(error.status() == 401, "a sign-in problem is refused before any request");
    assert!(http.calls().is_empty(), "no request without a credential");
}

#[tokio::test]
async fn a_refused_refresh_is_the_upstream_sentence() {
    let _guard = serial();
    let temp = TempDir::new("refused");
    let adc = adc_file(&temp);
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    google::forget_token();
    let http = FakeGoogle::new(
        vec![reply(
            400,
            "application/json",
            r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
        )],
        vec![],
    );
    let cfg = SendConfig::new(
        Provider::Chat,
        json!({
            "model": "google/gemini-4-neon",
            "provider": "openai-chat",
            "auth": "google",
            "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
        }),
    );
    let error = send(&[json!({"role": "user", "content": "hi"})], &cfg, &[], &http)
        .await
        .expect_err("refused refresh");
    assert_eq!(
        error.body(),
        "The Google sign-in could not be refreshed (Token has been expired or revoked.). Run \
         `gcloud auth application-default login`."
    );
}

#[tokio::test]
async fn a_non_vertex_address_is_upstreams_value_error_text() {
    let _guard = serial();
    let http = FakeGoogle::new(vec![], vec![]);
    let cfg = SendConfig {
        api_key: Some("token".to_string()),
        ..SendConfig::new(
            Provider::Anthropic,
            json!({
                "model": "claude-opus-5-5",
                "auth": "google",
                "api_base": "https://example.com/anthropic",
            }),
        )
    };
    let error = send(
        &[json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})],
        &cfg,
        &[],
        &http,
    )
    .await
    .expect_err("not a vertex address");
    assert_eq!(error.status(), 400);
    assert_eq!(
        error.body(),
        "https://example.com/anthropic is not a Vertex AI address like \
         https://aiplatform.googleapis.com/v1/projects/<project>/locations/global"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The real HTTP transport against a local fake OAuth + model server: no socket ever reaches Google.

/// One recorded HTTP/1.1 request from [`freehand_providers::send::ReqwestHttp`].
#[derive(Debug, Clone)]
struct WireRequest {
    request_line: String,
    headers: Vec<(String, String)>,
    body: String,
}

/// A one-shot local server for the token endpoint and the model endpoint. It answers `POST /token` with the access
/// token and every other POST with the canned model reply, recording both requests.
fn local_google(token: &str, model_body: String) -> (String, std::thread::JoinHandle<Vec<WireRequest>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
    let port = listener.local_addr().expect("local addr").port();
    let token = token.to_string();
    let handle = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut raw = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let Ok(read) = stream.read(&mut buffer) else {
                    return seen;
                };
                if read == 0 {
                    break;
                }
                raw.extend_from_slice(&buffer[..read]);
                if let Some(end) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]).replace("\r\n", "\n");
                    let mut lines = head.lines();
                    let request_line = lines.next().unwrap_or_default().to_string();
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|line| line.split_once(':'))
                        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
                        .collect();
                    let length = headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, value)| value.parse::<usize>().ok())
                        .unwrap_or(0);
                    while raw.len() < end + 4 + length {
                        let Ok(read) = stream.read(&mut buffer) else { break };
                        if read == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buffer[..read]);
                    }
                    let body = String::from_utf8_lossy(&raw[end + 4..(end + 4 + length).min(raw.len())]).into_owned();
                    let is_token = request_line.starts_with("POST /token ");
                    seen.push(WireRequest {
                        request_line,
                        headers,
                        body,
                    });
                    let response_body = if is_token {
                        json!({"access_token": token, "expires_in": 3600}).to_string()
                    } else {
                        model_body.clone()
                    };
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                             Connection: close\r\n\r\n{}",
                            response_body.len(),
                            response_body
                        )
                        .as_bytes(),
                    );
                    break;
                }
            }
        }
        seen
    });
    (format!("http://127.0.0.1:{port}"), handle)
}

fn wire_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[tokio::test]
async fn the_real_transport_posts_the_refresh_grant_to_a_local_oauth_server() {
    let _guard = serial();
    let temp = TempDir::new("socket");
    let _no_proxy = [
        EnvGuard::remove("HTTP_PROXY"),
        EnvGuard::remove("HTTPS_PROXY"),
        EnvGuard::remove("ALL_PROXY"),
    ];
    let _no_proxy_lower = [
        EnvGuard::remove("http_proxy"),
        EnvGuard::remove("https_proxy"),
        EnvGuard::remove("all_proxy"),
    ];
    let (base, server) = local_google(
        "ya29.local-socket",
        json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "model": "google/gemini-4-neon",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hello from the local server"},
                "finish_reason": "stop",
            }],
        })
        .to_string(),
    );
    let adc = temp.0.join("application_default_credentials.json");
    std::fs::write(
        &adc,
        json!({
            "type": "authorized_user",
            "client_id": "cid.apps.googleusercontent.com",
            "client_secret": "secret",
            "refresh_token": "refresh-token",
            "token_uri": format!("{base}/token"),
        })
        .to_string(),
    )
    .expect("ADC file");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    google::forget_token();

    let cfg = SendConfig::new(
        Provider::Chat,
        json!({
            "model": "google/gemini-4-neon",
            "provider": "openai-chat",
            "auth": "google",
            "api_base": format!("{base}/v1/projects/my-project/locations/global/endpoints/openapi"),
            "stream": false,
        }),
    );
    let http = freehand_providers::send::ReqwestHttp::new(json!({}));
    let sent = send(&[json!({"role": "user", "content": "hi"})], &cfg, &[], &http)
        .await
        .expect("the local service answers both requests");
    assert_eq!(sent.status, "completed");

    let seen = server.join().expect("server thread");
    assert_eq!(seen.len(), 2, "{seen:?}");
    // The OAuth POST: the refresh-token grant against the ADC file's token_uri.
    assert_eq!(seen[0].request_line, "POST /token HTTP/1.1");
    assert_eq!(
        wire_header(&seen[0].headers, "content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        seen[0].body,
        "grant_type=refresh_token&refresh_token=refresh-token&client_id=cid.apps.googleusercontent.com&client_secret=secret"
    );
    // The model POST: the access token in `Authorization`, the Vertex OpenAI-compatible path.
    assert_eq!(
        seen[1].request_line,
        "POST /v1/projects/my-project/locations/global/endpoints/openapi/chat/completions HTTP/1.1"
    );
    assert_eq!(
        wire_header(&seen[1].headers, "authorization"),
        Some("Bearer ya29.local-socket")
    );
    let body: Value = serde_json::from_str(&seen[1].body).expect("model body");
    assert_eq!(body["model"], "google/gemini-4-neon");
}
