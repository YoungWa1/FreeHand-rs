//! Bedrock and Azure: the four hosted services of 0.1.3, on the wire.
//!
//! Upstream adds no provider class for them: `session.SERVICES` names a `provider`, an
//! `api_base` and an `api_key_env`, and the ordinary `Responses` / `Chat` / `Anthropic` senders do the rest. These
//! tests pin what that means at the transport boundary, against an injected [`HttpOnce`] (no socket, no AWS/Azure).
//!
//! Expected values come from the upstream tests, which are the recorded wire contract:
//!
//! * `tests/test_bedrock.py`: `srv.paths[0].startswith("/anthropic/v1/messages")`,
//!   `srv.headers[0]["x-api-key"] == KEY`, `srv.requests[0]["model"] == "global.anthropic.claude-opus-5-5"`;
//!   for the Chat route `srv.paths[0] == "/openai/v1/chat/completions"`,
//!   `srv.headers[0]["authorization"] == f"Bearer {KEY}"`, the model id keeps its colon.
//! * `tests/test_azure.py`: `srv.paths[0] == "/openai/v1/responses"`, `srv.headers[0]["Authorization"]` is the
//!   bearer the key is sent as, `srv.requests[0]["model"] == "prod-gpt"` (the deployment), `store` false; Foundry
//!   Claude posts to `"/anthropic/v1/messages"` with `x-api-key`.
//!
//! The Messages-API path itself is the SDK's `POST {base_url}/v1/messages?beta=true`
//! (`anthropic/resources/beta/messages/messages.py:1732`), because upstream's `Anthropic.send` goes through
//! `client.beta.messages.stream` (`providers.Anthropic.send`).
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, OnceLock};

use freehand_providers::provider::Provider;
use freehand_providers::send::{send, HttpOnce, SendConfig};
use freehand_providers::transport::Response;
use serde_json::{json, Value};
mod common;

use common::*;

const BEDROCK_KEY: &str = "bedrock-key-never-shown";
const AZURE_KEY: &str = "azure-key-never-shown";

/// The process environment is shared by every test in this binary; the ones that set a key variable take turns.
fn env_serial() -> MutexGuard<'static, ()> {
    static SERIAL: OnceLock<Mutex<()>> = OnceLock::new();
    SERIAL
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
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

#[derive(Debug, Clone)]
struct Call {
    url: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

struct FakeOnce {
    calls: Mutex<Vec<Call>>,
    reply: Response,
}

impl FakeOnce {
    fn new(reply: Response) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            reply,
        }
    }

    fn only(&self) -> Call {
        let calls = self.calls.lock().expect("calls").clone();
        assert_eq!(calls.len(), 1, "exactly one request");
        calls.into_iter().next().unwrap()
    }
}

impl HttpOnce for FakeOnce {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, freehand_providers::ModelError>> + Send + 'a>> {
        self.calls.lock().expect("calls").push(Call {
            url: url.to_string(),
            headers,
            body,
        });
        let reply = self.reply.clone();
        Box::pin(async move { Ok(reply) })
    }
}

fn response(content_type: &str, body: &str) -> Response {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_str(content_type).expect("content type"),
    );
    Response {
        status: reqwest::StatusCode::OK,
        headers,
        body: body.to_string(),
    }
}

fn body_json(call: &Call) -> Value {
    serde_json::from_slice(&call.body).expect("request body is JSON")
}

/// A Messages-API stream the SDK's assembler turns into one text block (`providers.Anthropic.pair_calls`).
fn anthropic_stream(text: &str) -> String {
    [
        "event: message_start".to_string(),
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\
             \"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}"
            .to_string(),
        String::new(),
        "event: content_block_start".to_string(),
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}"
            .to_string(),
        String::new(),
        "event: content_block_delta".to_string(),
        format!(
            "data: {{\"type\":\"content_block_delta\",\"index\":0,\
             \"delta\":{{\"type\":\"text_delta\",\"text\":\"{text}\"}}}}"
        ),
        String::new(),
        "event: content_block_stop".to_string(),
        "data: {\"type\":\"content_block_stop\",\"index\":0}".to_string(),
        String::new(),
        "event: message_delta".to_string(),
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\
         \"usage\":{\"output_tokens\":5}}"
            .to_string(),
        String::new(),
        "event: message_stop".to_string(),
        "data: {\"type\":\"message_stop\"}".to_string(),
        String::new(),
    ]
    .join("\n")
}

/// A Chat Completions stream that finishes: one content chunk, a finish reason, usage and `[DONE]`.
fn chat_stream(text: &str) -> String {
    [
        format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"{text}\"}}}}]}}"),
        String::new(),
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}".to_string(),
        String::new(),
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}".to_string(),
        String::new(),
        "data: [DONE]".to_string(),
        String::new(),
    ]
    .join("\n")
}

/// A Responses stream that finishes: the complete item, then `response.completed`.
fn responses_stream(text: &str) -> String {
    [
        format!(
            "data: {{\"type\":\"response.output_item.done\",\"output_index\":0,\
             \"item\":{{\"type\":\"message\",\"role\":\"assistant\",\
             \"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}}}"
        ),
        String::new(),
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\
         \"usage\":{\"input_tokens\":4,\"output_tokens\":2}}}"
            .to_string(),
        String::new(),
    ]
    .join("\n")
}

/// Claude on Bedrock: the address is Bedrock's `/anthropic` endpoint and the SDK's own suffix is appended to it once;
/// the key rides as `x-api-key` (upstream's recorded header), and the model id goes in the body verbatim.
#[tokio::test]
async fn claude_on_bedrock_posts_the_sdks_messages_path_with_x_api_key() {
    let _serial = env_serial();
    let _env = EnvGuard::set("AWS_BEARER_TOKEN_BEDROCK", BEDROCK_KEY);
    let http = FakeOnce::new(response("text/event-stream", &anthropic_stream("bedrock ok")));
    let config = json!({
        "provider": "anthropic",
        "api_base": "https://bedrock-runtime.eu-west-1.amazonaws.com/anthropic",
        "api_key_env": "AWS_BEARER_TOKEN_BEDROCK",
        "model": "global.anthropic.claude-opus-5-5",
        "prompt": "p",
        "workdir": "/app",
    });
    let cfg = SendConfig::new(Provider::Anthropic, config);
    let items = vec![json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})];
    let sent = send(&items, &cfg, &[], &http).await.expect("send");
    let call = http.only();

    assert_eq!(
        call.url,
        "https://bedrock-runtime.eu-west-1.amazonaws.com/anthropic/v1/messages?beta=true"
    );
    assert_eq!(header(&call.headers, "x-api-key"), Some(BEDROCK_KEY));
    assert_eq!(header(&call.headers, "anthropic-version"), Some("2023-06-01"));
    assert_eq!(header(&call.headers, "Authorization"), None);
    let body = body_json(&call);
    assert_eq!(body["model"], "global.anthropic.claude-opus-5-5");
    assert_eq!(body["stream"], true);
    // A plain Messages request, not the Vertex wire shape: no `anthropic_version` in the body.
    assert_eq!(body.get("anthropic_version"), None);
    assert_eq!(sent.items[0]["content"][0]["text"], "bedrock ok");
}

/// Foundry Claude: the same Messages sender and SDK path on Microsoft's `/anthropic` endpoint, keyed by
/// `ANTHROPIC_FOUNDRY_API_KEY` (`session.SERVICES`).
#[tokio::test]
async fn claude_in_foundry_posts_the_sdks_messages_path_with_x_api_key() {
    let http = FakeOnce::new(response("text/event-stream", &anthropic_stream("foundry ok")));
    let config = json!({
        "provider": "anthropic",
        "api_base": "https://contoso-ai.services.ai.azure.com/anthropic",
        "api_key_env": "ANTHROPIC_FOUNDRY_API_KEY",
        "model": "claude-opus-5-5",
        "prompt": "p",
        "workdir": "/app",
    });
    // The key saved by `freehand login azure-claude` (`auth.json`), not one in the environment.
    let cfg = SendConfig {
        stored_api_key: Some(AZURE_KEY.to_string()),
        ..SendConfig::new(Provider::Anthropic, config)
    };
    let sent = send(&[], &cfg, &[], &http).await.expect("send");
    let call = http.only();

    assert_eq!(
        call.url,
        "https://contoso-ai.services.ai.azure.com/anthropic/v1/messages?beta=true"
    );
    assert_eq!(header(&call.headers, "x-api-key"), Some(AZURE_KEY));
    assert_eq!(header(&call.headers, "Authorization"), None);
    assert_eq!(body_json(&call)["model"], "claude-opus-5-5");
    assert_eq!(sent.items[0]["content"][0]["text"], "foundry ok");
}

/// gpt-oss on Bedrock: the Chat Completions route at `.../openai/v1`, the key as a bearer token, and the Bedrock
/// model id with its colon passed through untouched.
#[tokio::test]
async fn gpt_oss_on_bedrock_is_a_bearer_chat_call_with_the_colon_model_id() {
    let _serial = env_serial();
    let _env = EnvGuard::set("AWS_BEARER_TOKEN_BEDROCK", BEDROCK_KEY);
    let http = FakeOnce::new(response("text/event-stream", &chat_stream("chat ok")));
    let config = json!({
        "provider": "openai-chat",
        "api_base": "https://bedrock-runtime.ap-southeast-2.amazonaws.com/openai/v1",
        "api_key_env": "AWS_BEARER_TOKEN_BEDROCK",
        "model": "openai.gpt-oss-120b-1:0",
        "prompt": "p",
    });
    let cfg = SendConfig::new(Provider::Chat, config);
    let items = vec![json!({"role": "user", "content": "hi"})];
    let sent = send(&items, &cfg, &[], &http).await.expect("send");
    let call = http.only();

    assert_eq!(
        call.url,
        "https://bedrock-runtime.ap-southeast-2.amazonaws.com/openai/v1/chat/completions"
    );
    let bearer = format!("Bearer {BEDROCK_KEY}");
    assert_eq!(header(&call.headers, "Authorization"), Some(bearer.as_str()));
    assert_eq!(header(&call.headers, "x-api-key"), None);
    assert_eq!(body_json(&call)["model"], "openai.gpt-oss-120b-1:0");
    assert_eq!(sent.items[0]["content"], "chat ok");
}

/// Azure OpenAI: the Responses route at `.../openai/v1`, the key as a bearer token over plain HTTP (upstream's own
/// recorded header, `tests/test_azure.py`), and the deployment name as the model.
#[tokio::test]
async fn azure_openai_is_a_bearer_responses_call_naming_the_deployment() {
    let _serial = env_serial();
    let _env = EnvGuard::set("AZURE_OPENAI_API_KEY", AZURE_KEY);
    let http = FakeOnce::new(response("text/event-stream", &responses_stream("azure ok")));
    let config = json!({
        "provider": "openai-responses",
        "auth": "auto",
        "api_base": "https://contoso-ai.openai.azure.com/openai/v1",
        "api_key_env": "AZURE_OPENAI_API_KEY",
        "model": "prod-gpt",
        "prompt": "p",
        "session_id": "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
    });
    let cfg = SendConfig::new(Provider::Responses, config);
    let sent = send(&[], &cfg, &[], &http).await.expect("send");
    let call = http.only();

    assert_eq!(call.url, "https://contoso-ai.openai.azure.com/openai/v1/responses");
    let bearer = format!("Bearer {AZURE_KEY}");
    assert_eq!(header(&call.headers, "Authorization"), Some(bearer.as_str()));
    assert_eq!(header(&call.headers, "api-key"), None);
    let body = body_json(&call);
    assert_eq!(body["model"], "prod-gpt");
    assert_eq!(body["store"], false);
    assert_eq!(sent.items[0]["content"][0]["text"], "azure ok");
}
