//! M2 reconciliation for the layer the audit found missing: `Provider.send()` and the registry.
//!
//! Every test drives [`freehand_providers::send::send`] through [`HttpOnce`], a fake that records the request and
//! replays a canned [`Response`]; no socket, no server, no real key. The expected request bodies come from the
//! Python runtime's own fixtures (`tests/fixtures/providers_responses_request.json`, `chat_request.json`,
//! `anthropic_request.json`), which other M2 suites already compare body-by-body; here they pin what `send` actually
//! puts on the wire.
//!
//! The registry truth below was printed by the runtime, not written by hand. Reproduce it with:
//!
//! ```text
//! E:\Agent\FreeHand\.venv\Scripts\python.exe -c ^
//!   "import sys; sys.path.insert(0, r'E:\Agent\FreeHand\src'); \
//!    from freehand.runtime import providers; import json; \
//!    print(json.dumps({'providers': {k: v.__name__ for k, v in providers.PROVIDERS.items()}, \
//!                      'format_names': dict(providers.FORMAT_NAMES), \
//!                      'api_key_env': {k: v.api_key_env for k, v in providers.PROVIDERS.items()}, \
//!                      'api_base': {k: v.api_base for k, v in providers.PROVIDERS.items()}}, indent=2, sort_keys=True))"
//! ```

use std::pin::Pin;
use std::sync::{Arc, Mutex};

use freehand_providers::provider::{format_names, providers, Provider};
use freehand_providers::send::{api_key, body_streamed, normalize_uuid, request_headers, send, HttpOnce, SendConfig};
use freehand_providers::transport::{Response, USER_AGENT};
use serde_json::{json, Value};
mod common;

use common::*;

// --------------------------------------------------------------------------------------------------------------- //
// The fake transport.

#[derive(Debug, Clone, PartialEq)]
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

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().expect("calls").clone()
    }

    fn only(&self) -> Call {
        let calls = self.calls();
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
    reply(200, content_type, &[], body)
}

/// A reply with its status and its own headers, for the error paths (`Retry-After`, a non-2xx status).
fn reply(status: u16, content_type: &str, headers: &[(&str, &str)], body: &str) -> Response {
    let mut map = reqwest::header::HeaderMap::new();
    map.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_str(content_type).expect("content type"),
    );
    for (name, value) in headers {
        map.insert(
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            reqwest::header::HeaderValue::from_str(value).expect("header value"),
        );
    }
    Response {
        status: reqwest::StatusCode::from_u16(status).expect("status"),
        headers: map,
        body: body.to_string(),
    }
}

fn body_json(call: &Call) -> Value {
    serde_json::from_slice(&call.body).expect("request body is JSON")
}

// --------------------------------------------------------------------------------------------------------------- //
// The fixtures.

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).expect("fixture file");
    serde_json::from_str(&text).expect("fixture is JSON")
}

const SESSION: &str = "2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D";
const SESSION_UUID: &str = "2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d";

// --------------------------------------------------------------------------------------------------------------- //
// 1. Responses: the buffered path, compared with the Python request fixture.

#[tokio::test]
async fn responses_call_matches_the_python_request_fixture() {
    let fixtures = fixture("providers_responses_request.json");
    let case = case(&fixtures, "default");
    let config = case["cfg"].clone();
    let items = case["items"].as_array().unwrap().clone();
    let tools = case["tools"].as_array().unwrap().clone();

    let reply = json!({
        "status": "completed",
        "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi"}]}],
        "usage": {"input_tokens": 11, "output_tokens": 2},
    });
    let http = FakeOnce::new(response("application/json", &reply.to_string()));
    let cfg = SendConfig {
        provider: Provider::Responses,
        api_key: Some("sk-test".into()),
        session_id: Some(SESSION.into()),
        ..SendConfig::new(Provider::Responses, config)
    };
    let sent = send(&items, &cfg, &tools, &http).await.expect("send");
    let call = http.only();

    assert_eq!(call.url, "https://api.openai.com/v1/responses");
    assert_eq!(header(&call.headers, "Content-Type"), Some("application/json"));
    // 0.1.3 deleted `Accept` and the browser UA from the provider header lists; the UA is the transport's.
    assert_eq!(header(&call.headers, "Accept"), None);
    assert_eq!(header(&call.headers, "User-Agent"), None);
    assert_eq!(USER_AGENT, concat!("freehand/", env!("CARGO_PKG_VERSION")));
    assert_eq!(header(&call.headers, "Authorization"), Some("Bearer sk-test"));
    // The header is the normalised UUID; `prompt_cache_key` in the body must stay the raw string.
    assert_eq!(header(&call.headers, "session_id"), Some(SESSION_UUID));
    assert_same(&body_json(&call), &case["expected"], "responses.body");
    assert_eq!(body_json(&call)["prompt_cache_key"], "sess-0001");

    assert_eq!(sent.status, "completed");
    assert_eq!(sent.items.len(), 1);
    assert_eq!(sent.items[0]["role"], "assistant");
    assert_eq!(sent.usage["input_tokens"], 11);
}

// --------------------------------------------------------------------------------------------------------------- //
// 2. Chat: the streamed path, compared with the Python request fixture.

#[tokio::test]
async fn chat_streamed_call_matches_the_python_request_fixture() {
    let fixtures = fixture("chat_request.json");
    let case = case(&fixtures, "default");
    let config = case["cfg"].clone();
    let items = case["items"].as_array().unwrap().clone();
    let tools = case["tools"].as_array().unwrap().clone();
    assert_eq!(config["session_id"], "00000000-0000-0000-0000-0000000000aa");

    let stream = [
        "data: {\"model\":\"meta/llama-4-70b\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}",
        "",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\
         \"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}",
        "",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\
         \"function\":{\"arguments\":\"\\\"C:/x.txt\\\"}\"}}]}}]}",
        "",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\
         \"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}",
        "",
        "data: [DONE]",
        "",
    ]
    .join("\n");

    let http = FakeOnce::new(response("text/event-stream", &stream));
    let cfg = SendConfig {
        provider: Provider::Chat,
        api_key: Some("sk-or-test".into()),
        ..SendConfig::new(Provider::Chat, config)
    };
    let sent = send(&items, &cfg, &tools, &http).await.expect("send");
    let call = http.only();

    assert_eq!(call.url, "https://openrouter.ai/api/v1/chat/completions");
    assert_eq!(header(&call.headers, "Authorization"), Some("Bearer sk-or-test"));
    assert_eq!(
        header(&call.headers, "x-session-id"),
        Some("00000000-0000-0000-0000-0000000000aa")
    );
    assert_eq!(header(&call.headers, "x-opencode-session"), None);
    assert_same(&body_json(&call), &case["expected"], "chat.body");

    assert_eq!(sent.status, "completed");
    assert_eq!(sent.items.len(), 1);
    assert_eq!(sent.items[0]["role"], "assistant");
    assert_eq!(sent.items[0]["content"], "hi");
    assert_eq!(sent.items[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        sent.items[0]["tool_calls"][0]["function"]["arguments"],
        "{\"path\":\"C:/x.txt\"}"
    );
    assert_eq!(sent.usage["input_tokens"], 10);
    assert_eq!(sent.usage["output_tokens"], 5);
    assert_eq!(sent.usage["output_tokens_details"]["reasoning_tokens"], 0);
}

#[tokio::test]
async fn chat_stream_distinguishes_reused_and_missing_tool_call_indexes() {
    let stream = [
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"first","type":"function","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
        "",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"\"a\"}"}}]}}]}"#,
        "",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"write","arguments":"{}"}}]}}]}"#,
        "",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"second","type":"function","function":{"name":"exec","arguments":"{}"}}]}}]}"#,
        "",
        r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        "",
        "data: [DONE]",
        "",
    ]
    .join("\n");
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let cfg = SendConfig::new(
        Provider::Chat,
        json!({
            "model": "meta/llama-4-70b",
            "api_base": "https://openrouter.ai/api/v1",
            "prompt": "p",
            "stream": true,
            "session_id": SESSION,
        }),
    );
    let sent = send(&[], &cfg, &[], &http).await.expect("send");
    let calls = sent.items[0]["tool_calls"].as_array().expect("tool calls");
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0]["id"], "first");
    assert_eq!(calls[0]["function"]["arguments"], r#"{"path":"a"}"#);
    // The repeated index 0 is ordered before the unindexed continuation (assigned index 1).
    assert_eq!(calls[1]["id"], "second");
    assert_eq!(calls[1]["function"]["name"], "exec");
    assert_eq!(calls[2]["id"], "call_2");
    assert_eq!(calls[2]["function"]["name"], "write");
}

#[tokio::test]
async fn openrouter_byok_usage_adds_the_upstream_inference_cost() {
    for stream in [false, true] {
        let usage = json!({
            "prompt_tokens": 10,
            "completion_tokens": 2,
            "cost": 0.00001,
            "is_byok": true,
            "cost_details": {"upstream_inference_cost": 0.00007},
        });
        let (content_type, body) = if stream {
            (
                "text/event-stream",
                [
                    r#"data: {"choices":[{"delta":{"content":"done"}}]}"#.to_string(),
                    String::new(),
                    format!(
                        r#"data: {{"choices":[{{"delta":{{}},"finish_reason":"stop"}}],"usage":{}}}"#,
                        usage
                    ),
                    String::new(),
                    "data: [DONE]".to_string(),
                    String::new(),
                ]
                .join("\n"),
            )
        } else {
            (
                "application/json",
                json!({
                    "choices": [{"message": {"role": "assistant", "content": "done"}, "finish_reason": "stop"}],
                    "usage": usage,
                })
                .to_string(),
            )
        };
        let http = FakeOnce::new(response(content_type, &body));
        let cfg = SendConfig::new(
            Provider::Chat,
            json!({
                "model": "anthropic/claude-sonnet-5.5",
                "api_base": "https://openrouter.ai/api/v1",
                "prompt": "p",
                "stream": stream,
                "session_id": SESSION,
            }),
        );
        let sent = send(&[], &cfg, &[], &http).await.expect("send");
        assert!(
            (sent.usage["cost_usd"].as_f64().unwrap() - 0.00001).abs() < 1e-12,
            "stream={stream}: {}",
            sent.usage
        );
        assert!(
            (sent.usage["byok_cost_usd"].as_f64().unwrap() - 0.00008).abs() < 1e-12,
            "stream={stream}: {}",
            sent.usage
        );
    }
}

#[test]
fn context_exhausted_recognises_the_three_provider_reasons_only_when_incomplete() {
    for reason in [
        "model_context_window_exceeded",
        "context_window_exceeded",
        "context_length_exceeded",
    ] {
        assert!(freehand_providers::context_exhausted(&json!({
            "status": "incomplete",
            "incomplete_details": {"reason": reason},
        })));
    }
    assert!(!freehand_providers::context_exhausted(&json!({
        "status": "completed",
        "incomplete_details": {"reason": "model_context_window_exceeded"},
    })));
    assert!(!freehand_providers::context_exhausted(&json!({
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
    })));
}

// --------------------------------------------------------------------------------------------------------------- //
// 3. Anthropic: the Messages request and its SDK-shaped stream.

#[tokio::test]
async fn anthropic_call_sends_the_messages_body_and_assembles_the_stream() {
    let fixtures = fixture("anthropic_request.json");
    let case = case(&fixtures, "text");
    let config = case["cfg"].clone();
    let items = case["items"].as_array().unwrap().clone();
    let tools: Vec<Value> = case["tools"].as_array().cloned().unwrap_or_default();

    let stream = [
        "event: message_start",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"gw/claude-opus-5-5@team-a\",\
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

    let http = FakeOnce::new(response("text/event-stream", &stream));
    let cfg = SendConfig {
        provider: Provider::Anthropic,
        api_key: Some("sk-ant-test".into()),
        ..SendConfig::new(Provider::Anthropic, config)
    };
    let sent = send(&items, &cfg, &tools, &http).await.expect("send");
    let call = http.only();

    // The SDK's path, query included (`anthropic/resources/beta/messages/messages.py:1732`): the base is the
    // configured address and the version is not part of it.
    assert_eq!(call.url, "https://api.anthropic.com/v1/messages?beta=true");
    // The SDK's two headers, not `Authorization` (`providers.Chat.normalize_parts.part`).
    assert_eq!(header(&call.headers, "x-api-key"), Some("sk-ant-test"));
    assert_eq!(header(&call.headers, "anthropic-version"), Some("2023-06-01"));
    assert_eq!(header(&call.headers, "Authorization"), None);
    assert_same(&body_json(&call), &case["expected"], "anthropic.body");

    assert_eq!(sent.status, "completed");
    assert_eq!(sent.items.len(), 1);
    assert_eq!(sent.items[0]["role"], "assistant");
    assert_eq!(sent.items[0]["content"][0]["type"], "text");
    assert_eq!(sent.items[0]["content"][0]["text"], "2+2 is 4.");
    // Anthropic's `input_tokens` excludes the cache, so it is added back (`providers.Anthropic`).
    assert_eq!(sent.usage["input_tokens"], 7);
    assert_eq!(sent.usage["output_tokens"], 5);
}

// --------------------------------------------------------------------------------------------------------------- //
// 3b. `providers.Anthropic.send`: explicit prompt-cache breakpoints from `agent.request_ends`, and its advance.

#[tokio::test]
async fn anthropic_cache_points_mark_earlier_messages_and_advance_request_ends() {
    let items = vec![
        json!({"role": "user", "content": [{"type": "text", "text": "one"}]}),
        json!({"role": "assistant", "content": [{"type": "text", "text": "two"}]}),
        json!({"role": "user", "content": [{"type": "text", "text": "three"}]}),
    ];
    let config = json!({"model": "claude-opus-5-5", "prompt": "p", "stream": true});
    let ends = Arc::new(std::sync::Mutex::new(vec![2usize]));
    let cfg = SendConfig {
        provider: Provider::Anthropic,
        api_key: Some("sk-ant-test".into()),
        request_ends: Arc::clone(&ends),
        ..SendConfig::new(Provider::Anthropic, config)
    };
    let stream = [
        "event: message_start",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-opus-5-5\",\
         \"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}",
        "",
        "event: content_block_start",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}",
        "",
        "event: content_block_delta",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}",
        "",
        "event: content_block_stop",
        "data: {\"type\":\"content_block_stop\",\"index\":0}",
        "",
        "event: message_delta",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}",
        "",
        "event: message_stop",
        "data: {\"type\":\"message_stop\"}",
        "",
    ]
    .join("\n");
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let sent = send(&items, &cfg, &[], &http).await.expect("send");
    assert_eq!(sent.status, "completed");
    let call = http.only();
    let body = body_json(&call);
    assert_eq!(
        body["messages"][1]["content"][0]["cache_control"],
        json!({"type": "ephemeral"}),
        "a breakpoint is placed where the earlier request ended"
    );
    assert!(
        body["messages"][2]["content"][0].get("cache_control").is_none(),
        "the final message keeps the automatic top-level breakpoint only"
    );
    assert_eq!(
        *ends.lock().expect("ends"),
        vec![2, 3],
        "request_ends advances by len(messages) after a reply with a stop reason"
    );
}

// --------------------------------------------------------------------------------------------------------------- //
// 4. A missing key is the upstream 401, word for word, and no request is made.

#[tokio::test]
async fn anthropic_without_a_key_reports_the_upstream_message() {
    let mut config = json!({"model": "claude-opus-5-5", "prompt": "p", "session_id": "s"});
    config["api_key_env"] = json!("M2_SEND_ABSENT_KEY");
    let cfg = SendConfig::new(Provider::Anthropic, config);
    let http = FakeOnce::new(response("text/event-stream", ""));

    let error = send(&[], &cfg, &[], &http).await.expect_err("no key");
    assert_eq!(error.status(), 401);
    assert_eq!(
        error.body(),
        "{\"error\": {\"type\": \"authentication_error\", \"message\": \"set M2_SEND_ABSENT_KEY\"}}"
    );
    assert_eq!(http.calls().len(), 0, "the request is never sent");
}

// --------------------------------------------------------------------------------------------------------------- //
// 5. The Responses session header, and the raw session id in the body.

#[tokio::test]
async fn the_session_id_header_carries_the_normalised_uuid() {
    assert_eq!(normalize_uuid(SESSION).as_deref(), Some(SESSION_UUID));
    assert_eq!(
        normalize_uuid("urn:uuid:2C8A9B4E1D3F4A6B8C7D9E0F1A2B3C4D").as_deref(),
        Some(SESSION_UUID)
    );
    assert_eq!(normalize_uuid("sess-0001"), None);

    let config = json!({
        "model": "gpt-6-astra",
        "prompt": "p",
        "api_base": "https://api.openai.com/v1",
        "session_id": "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
    });
    let reply = json!({"status": "completed", "output": [], "usage": {"input_tokens": 1}});
    let http = FakeOnce::new(response("application/json", &reply.to_string()));
    let cfg = SendConfig {
        provider: Provider::Responses,
        session_id: Some("2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d".into()),
        ..SendConfig::new(Provider::Responses, config)
    };
    send(&[], &cfg, &[], &http).await.expect("send");
    let call = http.only();
    assert_eq!(header(&call.headers, "session_id"), Some(SESSION_UUID));
    assert_eq!(body_json(&call)["prompt_cache_key"], "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d");
}

// --------------------------------------------------------------------------------------------------------------- //
// 6. The OpenCode gateway header, decided by the configured host.

#[tokio::test]
async fn an_opencode_host_sends_the_retained_session_header() {
    let config = json!({
        "model": "deepseek/deepseek-v4",
        "api_base": "https://opencode.ai/zen/v1",
        "prompt": "p",
        "session_id": SESSION,
    });
    let reply = json!({
        "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 1},
    });
    let http = FakeOnce::new(response("application/json", &reply.to_string()));
    let cfg = SendConfig {
        provider: Provider::Chat,
        api_key: Some("sk-oc".into()),
        stream: false,
        ..SendConfig::new(Provider::Chat, config)
    };
    let sent = send(&[], &cfg, &[], &http).await.expect("send");
    let call = http.only();

    // 0.1.5 deleted this header upstream, but the project keeps OpenCode routing as a user requirement.
    assert_eq!(header(&call.headers, "x-opencode-session"), Some(SESSION_UUID));
    assert_eq!(header(&call.headers, "x-session-id"), None);
    assert!(!body_streamed(&body_json(&call)), "stream=false in the body");
    assert_eq!(sent.items[0]["content"], "ok");
}

// --------------------------------------------------------------------------------------------------------------- //
// 7. The OpenRouter header is the other branch, and deepseek gets neither.

#[tokio::test]
async fn only_the_openrouter_host_gets_the_openrouter_header() {
    let mut config = json!({
        "model": "m",
        "api_base": "https://openrouter.ai/api/v1",
        "prompt": "p",
        "session_id": SESSION,
    });
    let reply = json!({"choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}]});
    let http = FakeOnce::new(response("application/json", &reply.to_string()));
    let cfg = SendConfig {
        provider: Provider::Chat,
        stream: false,
        ..SendConfig::new(Provider::Chat, config.clone())
    };
    send(&[], &cfg, &[], &http).await.expect("send");
    let call = http.only();
    assert_eq!(header(&call.headers, "x-session-id"), Some(SESSION_UUID));
    assert_eq!(header(&call.headers, "x-opencode-session"), None);

    // A host that is neither gateway gets no session header at all (`providers.Chat.user`).
    config["api_base"] = json!("https://api.deepseek.com");
    let http = FakeOnce::new(response("application/json", &reply.to_string()));
    let cfg = SendConfig {
        provider: Provider::Chat,
        stream: false,
        ..SendConfig::new(Provider::Chat, config)
    };
    send(&[], &cfg, &[], &http).await.expect("send");
    let call = http.only();
    assert_eq!(header(&call.headers, "x-session-id"), None);
    assert_eq!(header(&call.headers, "x-opencode-session"), None);
}

// --------------------------------------------------------------------------------------------------------------- //
// 8. The registry, compared with the tables the runtime printed.

/// Printed by `freehand.runtime.providers` (see the module comment); not written by hand.
const REGISTRY: &str = r#"{
  "api_base": {
    "anthropic": "https://api.anthropic.com",
    "copilot": "https://api.githubcopilot.com",
    "openai-chat": "",
    "openai-responses": "https://api.openai.com/v1"
  },
  "api_key_env": {
    "anthropic": "ANTHROPIC_API_KEY",
    "copilot": "COPILOT_GITHUB_TOKEN",
    "openai-chat": "OPENAI_API_KEY",
    "openai-responses": "OPENAI_API_KEY"
  },
  "endpoint": {
    "anthropic": "/v1/messages?beta=true",
    "copilot": "",
    "openai-chat": "/chat/completions",
    "openai-responses": "/responses"
  },
  "format_names": {
    "anthropic": "Anthropic Messages",
    "openai-chat": "Chat Completions",
    "openai-responses": "OpenAI Responses"
  },
  "provider_names": {
    "anthropic": "anthropic",
    "copilot": "copilot",
    "openai-chat": "openai-chat",
    "openai-responses": "openai-responses"
  },
  "providers": {
    "anthropic": "Anthropic",
    "copilot": "Copilot",
    "openai-chat": "Chat",
    "openai-responses": "Responses"
  }
}"#;

#[test]
fn the_registry_matches_the_python_tables() {
    let expected: Value = serde_json::from_str(REGISTRY).expect("registry JSON");
    let table = expected["providers"].as_object().unwrap();
    let actual: Value = providers()
        .into_iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert_eq!(actual, expected["providers"], "PROVIDERS");

    let names: Value = format_names()
        .into_iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert_eq!(names, expected["format_names"], "FORMAT_NAMES");

    for name in table.keys() {
        let provider = Provider::parse(name).unwrap_or_else(|| panic!("parse {name}"));
        assert_eq!(provider.name(), expected["provider_names"][name], "name of {name}");
        assert_eq!(provider.endpoint(), expected["endpoint"][name], "endpoint of {name}");
        assert_eq!(
            provider.api_key_env(),
            expected["api_key_env"][name],
            "api_key_env of {name}"
        );
        assert_eq!(provider.api_base(), expected["api_base"][name], "api_base of {name}");
    }
    // `PROVIDERS` now names four implementations; `FORMAT_NAMES` still names the three transcript formats
    // (`providers.FORMAT_NAMES`: Copilot edits a Chat-shaped transcript, so it adds no format of its own).
    assert_eq!(providers().len(), 4);
    assert_eq!(format_names().len(), 3);
}

// --------------------------------------------------------------------------------------------------------------- //
// 9. A buffered Chat reply, and the `400` when there is no api_base.

#[tokio::test]
async fn a_buffered_chat_reply_is_read_without_a_stream() {
    let reply = json!({
        "model": "deepseek-v4",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "done",
                "tool_calls": [{"id": "call_9", "type": "function", "function": {"name": "bash", "arguments": "{}"}}],
                "reasoning_content": "thought",
            },
            "finish_reason": "length",
        }],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 7,
            "prompt_tokens_details": {"cached_tokens": 40},
            "completion_tokens_details": {"reasoning_tokens": 3},
        },
    });
    let config = json!({
        "model": "deepseek-v4",
        "api_base": "https://api.deepseek.com",
        "prompt": "p",
        "stream": false,
        "session_id": SESSION,
    });
    let http = FakeOnce::new(response("application/json", &reply.to_string()));
    let cfg = SendConfig::new(Provider::Chat, config);
    let sent = send(&[], &cfg, &[], &http).await.expect("send");

    assert_eq!(sent.status, "incomplete");
    assert_eq!(sent.items[0]["content"], "done");
    assert_eq!(sent.items[0]["reasoning_content"], "thought");
    assert_eq!(sent.items[0]["tool_calls"][0]["id"], "call_9");
    assert_eq!(sent.usage["input_tokens"], 100);
    assert_eq!(sent.usage["input_tokens_details"]["cached_tokens"], 40);
    assert_eq!(sent.usage["output_tokens_details"]["reasoning_tokens"], 3);
}

#[tokio::test]
async fn chat_without_an_api_base_is_the_upstream_400() {
    let config = json!({"model": "m", "prompt": "p", "session_id": SESSION});
    let http = FakeOnce::new(response("application/json", "{}"));
    let cfg = SendConfig::new(Provider::Chat, config);
    let error = send(&[], &cfg, &[], &http).await.expect_err("no api_base");
    assert_eq!(error.status(), 400);
    assert_eq!(
        error.body(),
        "{\"error\": {\"message\": \"openai-chat needs api_base, e.g. https://openrouter.ai/api/v1\"}}"
    );
    assert_eq!(http.calls().len(), 0);
}

// --------------------------------------------------------------------------------------------------------------- //
// 10. A Responses stream is assembled, and a service-reported failure is a retryable ModelError.

#[tokio::test]
async fn a_responses_stream_is_assembled_into_items() {
    let stream = [
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\
         \"item\":{\"type\":\"message\",\"role\":\"assistant\",\
         \"content\":[{\"type\":\"output_text\",\"text\":\"streamed\"}]}}",
        "",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\
         \"usage\":{\"input_tokens\":4,\"output_tokens\":2}}}",
        "",
    ]
    .join("\n");
    let config = json!({
        "model": "gpt-6-astra",
        "api_base": "https://api.example.test/v1",
        "prompt": "p",
        "session_id": SESSION,
    });
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let cfg = SendConfig::new(Provider::Responses, config);
    let sent = send(&[], &cfg, &[], &http).await.expect("send");
    assert_eq!(sent.status, "completed");
    assert_eq!(sent.items[0]["content"][0]["text"], "streamed");
    assert_eq!(sent.usage["input_tokens"], 4);
}

#[tokio::test]
async fn a_failed_responses_stream_is_a_model_error() {
    let stream = "data: {\"type\":\"error\",\"code\":\"server_error\",\"message\":\"boom\"}\n\n";
    let config = json!({
        "model": "gpt-6-astra",
        "api_base": "https://api.example.test/v1",
        "prompt": "p",
        "session_id": SESSION,
    });
    let http = FakeOnce::new(response("text/event-stream", stream));
    let cfg = SendConfig::new(Provider::Responses, config);
    let error = send(&[], &cfg, &[], &http).await.expect_err("failure");
    assert_eq!(error.status(), 200);
    assert!(error.body().starts_with("server_error: "), "got {}", error.body());
}

// --------------------------------------------------------------------------------------------------------------- //
// 12. `SendReply` carries the normalised extras: model / stop_reason / incomplete_details / refusal.

/// Responses, buffered: `read_stream`'s shape minus the stream. The four extras are in the response object, and the
/// audit's finding was that they were computed and then dropped (`SendReply` had three fields).
#[tokio::test]
async fn a_buffered_responses_reply_keeps_its_model_and_incomplete_details() {
    let body = json!({
        "id": "resp_1",
        "model": "gpt-6-astra",
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi"}]}],
        "usage": {"input_tokens": 9, "output_tokens": 1},
    });
    let config = json!({"model": "gpt-6-astra", "api_base": "https://api.example.test/v1", "prompt": "p"});
    let http = FakeOnce::new(response("application/json", &body.to_string()));
    let sent = send(&[], &SendConfig::new(Provider::Responses, config), &[], &http)
        .await
        .expect("send");

    assert_eq!(sent.status, "incomplete");
    assert_eq!(sent.items.len(), 1);
    // The fields the reply computed and previously threw away.
    assert_eq!(sent.model.as_ref().unwrap(), "gpt-6-astra");
    assert_eq!(
        sent.incomplete_details.as_ref().unwrap(),
        &json!({"reason": "max_output_tokens"})
    );
    // A provider that sends no stop_reason or refusal leaves them `None`, which is Python's `None`, not `""`.
    assert_eq!(sent.stop_reason, None);
    assert_eq!(sent.refusal, None);
}

/// Responses, streamed: `read_stream` returns the final event's whole response object with the items laid over it
/// (`providers.read_stream`), so a model id that only appears there must still reach the reply.
#[tokio::test]
async fn a_streamed_responses_reply_keeps_the_final_response_object() {
    let stream = [
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\
         \"item\":{\"type\":\"message\",\"role\":\"assistant\",\
         \"content\":[{\"type\":\"output_text\",\"text\":\"streamed\"}]}}",
        "",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"status\":\"incomplete\",\
         \"model\":\"gpt-6-astra\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\
         \"output\":[],\"usage\":{\"input_tokens\":4,\"output_tokens\":2}}}",
        "",
    ]
    .join("\n");
    let config = json!({
        "model": "gpt-6-astra",
        "api_base": "https://api.example.test/v1",
        "prompt": "p",
    });
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let sent = send(&[], &SendConfig::new(Provider::Responses, config), &[], &http)
        .await
        .expect("send");

    assert_eq!(sent.status, "incomplete");
    assert_eq!(sent.items[0]["content"][0]["text"], "streamed");
    assert_eq!(sent.model.as_ref().unwrap(), "gpt-6-astra");
    assert_eq!(
        sent.incomplete_details.as_ref().unwrap(),
        &json!({"reason": "max_output_tokens"})
    );
    assert_eq!(sent.usage["input_tokens"], 4);
}

/// A Responses body whose `output` is not a list is unfinished, not a reply: the audit's one-line bug
/// (`map_or(true, …)` accepted a missing key). `check_json_reply` turns it into a retryable interruption.
#[tokio::test]
async fn a_responses_reply_without_an_output_array_is_unfinished() {
    for body in [
        json!({"status": "completed", "usage": {"input_tokens": 1}}),
        json!({"status": "completed", "output": null}),
        json!({"status": "completed", "output": "text"}),
    ] {
        let config = json!({"model": "m", "api_base": "https://api.example.test/v1", "prompt": "p"});
        let http = FakeOnce::new(response("application/json", &body.to_string()));
        let error = send(&[], &SendConfig::new(Provider::Responses, config), &[], &http)
            .await
            .expect_err("not a finished response");
        assert_eq!(error.status(), 200);
        assert!(
            error.body().contains("unfinished response"),
            "for {body}: {}",
            error.body()
        );
    }
}

/// Chat, buffered with `finish_reason: "length"`: `Chat.from_json` builds the same normalised object
/// (`providers.Chat.from_json`), and its `incomplete_details` is how a truncated turn is reported.
#[tokio::test]
async fn a_length_stopped_chat_reply_carries_its_incomplete_details() {
    let body = json!({
        "model": "deepseek-v4",
        "choices": [{
            "message": {"role": "assistant", "content": "half a sent"},
            "finish_reason": "length",
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 2},
    });
    let config =
        json!({"model": "deepseek-v4", "api_base": "https://api.deepseek.com", "prompt": "p", "stream": false});
    let http = FakeOnce::new(response("application/json", &body.to_string()));
    let sent = send(&[], &SendConfig::new(Provider::Chat, config), &[], &http)
        .await
        .expect("send");

    assert_eq!(sent.status, "incomplete");
    assert_eq!(sent.model.as_ref().unwrap(), "deepseek-v4");
    assert_eq!(sent.incomplete_details.as_ref().unwrap(), &json!({"reason": "length"}));
    assert_eq!(sent.refusal, None);
}

/// Chat, streamed: a `content_filter` finish is the refusal marker (`providers.Chat`).
#[tokio::test]
async fn a_content_filtered_chat_stream_carries_the_refusal_marker() {
    let stream = [
        "data: {\"model\":\"meta/llama-4-70b\",\"choices\":[{\"delta\":{\"content\":\"no\"}}]}",
        "",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"content_filter\"}],\
         \"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}",
        "",
        "data: [DONE]",
        "",
    ]
    .join("\n");
    let config = json!({"model": "m", "api_base": "https://openrouter.ai/api/v1", "prompt": "p"});
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let sent = send(&[], &SendConfig::new(Provider::Chat, config), &[], &http)
        .await
        .expect("send");

    assert_eq!(sent.status, "completed");
    assert_eq!(sent.refusal.as_ref().unwrap(), &json!({"type": "refusal"}));
    assert_eq!(sent.model.as_ref().unwrap(), "meta/llama-4-70b");
    assert_eq!(sent.incomplete_details, None);
}

/// Anthropic, streamed, stopped by `max_tokens`: `status`, `stop_reason` and
/// `incomplete_details = {"reason": "max_tokens"}` all come from `providers.Anthropic`, and the model id from the
/// `message_start` event the SDK's message keeps.
#[tokio::test]
async fn an_anthropic_max_tokens_stream_keeps_stop_reason_and_details() {
    let stream = [
        "event: message_start",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"gw/claude-opus-5-5@team-a\",\
         \"usage\":{\"input_tokens\":7,\"output_tokens\":1}}}",
        "",
        "event: content_block_start",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}",
        "",
        "event: content_block_delta",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"cut\"}}",
        "",
        "event: content_block_stop",
        "data: {\"type\":\"content_block_stop\",\"index\":0}",
        "",
        "event: message_delta",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\"},\
         \"usage\":{\"output_tokens\":5}}",
        "",
        "event: message_stop",
        "data: {\"type\":\"message_stop\"}",
        "",
    ]
    .join("\n");
    let config = json!({"model": "claude-opus-5-5", "prompt": "p"});
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let cfg = SendConfig {
        api_key: Some("sk-ant-test".into()),
        ..SendConfig::new(Provider::Anthropic, config)
    };
    let sent = send(&[], &cfg, &[], &http).await.expect("send");

    assert_eq!(sent.status, "incomplete");
    assert_eq!(sent.stop_reason.as_deref(), Some("max_tokens"));
    assert_eq!(
        sent.incomplete_details.as_ref().unwrap(),
        &json!({"reason": "max_tokens"})
    );
    assert_eq!(sent.model.as_ref().unwrap(), "gw/claude-opus-5-5@team-a");
    assert_eq!(sent.refusal, None, "a truncation is not a refusal");
}

/// Anthropic, buffered, stopped by `refusal`: `refusal` is `(stop_details or {"type": "refusal"})` and
/// `incomplete_details` carries the service's `stop_details` when it sent one (`providers.Anthropic`).
#[tokio::test]
async fn an_anthropic_refusal_reply_keeps_both_markers() {
    let body = json!({
        "id": "msg_2",
        "model": "claude-opus-5-5",
        "content": [],
        "stop_reason": "refusal",
        "stop_details": {"type": "refusal", "category": "cyber"},
        "usage": {"input_tokens": 5, "output_tokens": 0},
    });
    let config = json!({"model": "claude-opus-5-5", "prompt": "p"});
    let http = FakeOnce::new(response("application/json", &body.to_string()));
    let cfg = SendConfig {
        api_key: Some("sk-ant-test".into()),
        ..SendConfig::new(Provider::Anthropic, config)
    };
    let sent = send(&[], &cfg, &[], &http).await.expect("send");

    assert_eq!(sent.status, "completed");
    assert_eq!(sent.stop_reason.as_deref(), Some("refusal"));
    assert_eq!(
        sent.refusal.as_ref().unwrap(),
        &json!({"type": "refusal", "category": "cyber"}),
        "the service's own stop_details becomes the refusal marker"
    );
    assert_eq!(
        sent.incomplete_details.as_ref().unwrap(),
        &json!({"reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber"}})
    );

    // Without a `stop_details` the refusal marker is the bare default, and `incomplete_details` has no detail key.
    let body = json!({
        "model": "claude-opus-5-5",
        "content": [],
        "stop_reason": "refusal",
        "usage": {"input_tokens": 1, "output_tokens": 0},
    });
    let http = FakeOnce::new(response("application/json", &body.to_string()));
    let cfg = SendConfig {
        api_key: Some("sk-ant-test".into()),
        ..SendConfig::new(Provider::Anthropic, json!({"model":"m","prompt":"p"}))
    };
    let sent = send(&[], &cfg, &[], &http).await.expect("send");
    assert_eq!(sent.refusal.as_ref().unwrap(), &json!({"type": "refusal"}));
    assert_eq!(sent.incomplete_details.as_ref().unwrap(), &json!({"reason": "refusal"}));
}

/// An HTTP error keeps the `Retry-After` the reply carried (`HTTPStatusError.retry_after`,
/// `providers.HTTPStatusError`), because the caller retries the error and has no reply left to read it from.
#[tokio::test]
async fn an_http_error_keeps_the_retry_after_the_reply_asked_for() {
    let config = json!({"model": "m", "api_base": "https://api.example.test/v1", "prompt": "p"});
    let http = FakeOnce::new(reply(
        429,
        "application/json",
        &[("Retry-After", "2.5")],
        r#"{"error":{"code":"rate_limit_exceeded","message":"slow down"}}"#,
    ));
    let error = send(&[], &SendConfig::new(Provider::Responses, config), &[], &http)
        .await
        .expect_err("429");

    assert_eq!(error.status(), 429);
    assert_eq!(error.code(), Some("rate_limit_exceeded"));
    assert_eq!(error.retry_after(), Some(2.5));
    assert_eq!(error.retry_after(), Some(2.5));

    // A 500 without the header has no advice, and the difference from a zero wait matters.
    let http = FakeOnce::new(reply(500, "application/json", &[], r#"{"error":{"message":"boom"}}"#));
    let error = send(
        &[],
        &SendConfig::new(
            Provider::Responses,
            json!({"model":"m","api_base":"https://api.example.test/v1","prompt":"p"}),
        ),
        &[],
        &http,
    )
    .await
    .expect_err("500");
    assert_eq!(error.status(), 500);
    assert_eq!(error.retry_after(), None);
}

// --------------------------------------------------------------------------------------------------------------- //
// 11. The key precedence: explicit, then the environment, then the saved one.

#[test]
fn the_key_precedence_is_explicit_then_environment_then_saved() {
    let mut cfg = SendConfig {
        provider: Provider::Chat,
        api_key: Some("explicit".into()),
        stored_api_key: Some("saved".into()),
        ..SendConfig::default()
    };
    assert_eq!(api_key(&cfg).as_deref(), Some("explicit"));

    cfg.api_key = None;
    cfg.api_key_env = Some("FREEHAND_M2_SEND_KEY".into());
    // The environment name is unique to this test, so a parallel test never sees this write.
    std::env::set_var("FREEHAND_M2_SEND_KEY", "from-env");
    assert_eq!(api_key(&cfg).as_deref(), Some("from-env"));
    std::env::remove_var("FREEHAND_M2_SEND_KEY");
    assert_eq!(api_key(&cfg).as_deref(), Some("saved"));

    cfg.stored_api_key = None;
    assert_eq!(api_key(&cfg), None);
}

#[tokio::test]
async fn a_traced_send_writes_requests_and_responses() {
    use freehand_providers::calltrace::{Reader, Trace, REQUESTS_FILE};
    let dir = std::env::temp_dir().join(format!("fh-trace-send-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let trace = std::sync::Arc::new(Mutex::new(Some(Trace::new(&dir).expect("trace"))));
    let mut cfg = SendConfig::new(
        Provider::Responses,
        json!({"model": "gpt-6", "api_base": "https://api.openai.com/v1"}),
    );
    cfg.trace = Some(trace);
    cfg.turn = 3;
    let http = FakeOnce::new(response(
        "application/json",
        r#"{"id": "r", "status": "completed", "output": [], "usage": {"input_tokens": 1, "output_tokens": 2}}"#,
    ));
    let out = send(&[], &cfg, &[], &http).await.expect("send");
    assert_eq!(out.status, "completed");

    let reader = Reader::new(&dir).expect("reader");
    reader.verify().expect("the trace is self-consistent");
    assert!(reader.dir().join(REQUESTS_FILE).is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opencode_session_header_reaches_responses_anthropic_and_exact_opencode_hosts() {
    for (provider, api_base, key) in [
        (Provider::Responses, "https://opencode.ai/zen/v1", None),
        (Provider::Chat, "https://api.opencode.ai/v1", Some("key")),
        (Provider::Anthropic, "https://opencode.ai/zen/v1", Some("key")),
    ] {
        let config = json!({
            "model": "m",
            "api_base": api_base,
            "prompt_cache_key": false,
            "session_id": SESSION,
        });
        let headers = request_headers(&SendConfig::new(provider, config), key).expect("headers");
        assert_eq!(
            header(&headers, "x-opencode-session"),
            Some(SESSION_UUID),
            "{provider:?}"
        );
    }

    // The helper is `_opencode_headers`, not a substring match: lookalike hosts receive nothing.
    for host in [
        "https://notopencode.ai/v1",
        "https://opencode.ai.example/v1",
        "https://evil-opencode.ai/v1",
    ] {
        let config = json!({"model": "m", "api_base": host, "session_id": SESSION});
        let headers = request_headers(&SendConfig::new(Provider::Responses, config), None).expect("headers");
        assert_eq!(header(&headers, "x-opencode-session"), None, "{host}");
    }
}

#[tokio::test]
async fn a_chat_stream_id_never_collides_with_an_id_already_in_the_transcript() {
    let items = vec![
        json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{"id": "call_0", "type": "function",
                            "function": {"name": "old", "arguments": "{}"}}],
        }),
        json!({"role": "tool", "tool_call_id": "call_0", "content": "done"}),
        json!({"role": "user", "content": "again"}),
    ];
    let stream = [
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"read","arguments":"{}"}}]}}]}"#,
        "",
        r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        "",
        "data: [DONE]",
        "",
    ]
    .join("\n");
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let cfg = SendConfig::new(
        Provider::Chat,
        json!({
            "model": "m",
            "api_base": "https://openrouter.ai/api/v1",
            "prompt": "p",
            "stream": true,
            "session_id": SESSION,
        }),
    );
    let sent = send(&items, &cfg, &[], &http).await.expect("send");
    assert_eq!(sent.items[0]["tool_calls"][0]["id"], "call_1");
}

#[tokio::test]
async fn anthropic_replies_preserve_input_transformations_for_buffered_and_streamed_calls() {
    let changes = json!([{"type": "thinking_dropped", "index": 3}]);
    let buffered = json!({
        "model": "claude-x",
        "content": [],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 1, "output_tokens": 1},
        "input_transformations": changes,
    });
    let http = FakeOnce::new(response("application/json", &buffered.to_string()));
    let cfg = SendConfig {
        api_key: Some("sk-ant-test".into()),
        ..SendConfig::new(Provider::Anthropic, json!({"model": "claude-x", "prompt": "p"}))
    };
    let reply = send(&[], &cfg, &[], &http).await.expect("buffered Anthropic reply");
    assert_eq!(reply.input_transformations, Some(changes.clone()));

    let stream = [
        "event: message_start",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1},\
         \"input_transformations\":[{\"type\":\"thinking_dropped\",\"index\":3}]}}",
        "",
        "event: message_delta",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\
         \"usage\":{\"output_tokens\":1},\"input_transformations\":null}",
        "",
        "event: message_stop",
        "data: {\"type\":\"message_stop\"}",
        "",
    ]
    .join("\n");
    let http = FakeOnce::new(response("text/event-stream", &stream));
    let reply = send(&[], &cfg, &[], &http).await.expect("streamed Anthropic reply");
    assert_eq!(reply.input_transformations, Some(changes));
}
