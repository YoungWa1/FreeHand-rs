//! 完整面板接口集成测试：真实回环监听、带鉴权的请求、过滤、搜索、设置、提示词与部署检查。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use freehand_superagent::config::SuperAgentConfig;
use freehand_superagent::engine::Engine;
use freehand_superagent::model::*;
use freehand_superagent::panel;
use freehand_superagent::policy::Rule;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn now_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("fh-sa-panel-full-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn enc(text: &str) -> String {
    text.bytes().map(|byte| format!("%{byte:02X}")).collect()
}

async fn call(port: u16, method: &str, path: &str, token: &str, body: Option<&Value>) -> (u16, Value) {
    let payload = body.map(|value| value.to_string());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut text = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n"
    );
    if let Some(payload) = &payload {
        text.push_str("Content-Type: application/json\r\n");
        text.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    text.push_str("\r\n");
    if let Some(payload) = &payload {
        text.push_str(payload);
    }
    stream.write_all(text.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    let response = String::from_utf8_lossy(&buf).into_owned();
    let status: u16 = response
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let body_text = response.split("\r\n\r\n").nth(1).unwrap_or("");
    let value: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    (status, value)
}

async fn raw_get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let text = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(text.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    String::from_utf8_lossy(&buf).into_owned()
}

fn trigger(id: &str, thread: &str, actor: &str, actor_kind: &str, addressed: bool, body: &str, at: f64) -> Trigger {
    Trigger {
        id: id.to_string(),
        source_id: "localfile".to_string(),
        thread_keys: vec![format!("localfile:{thread}")],
        kind: "request".to_string(),
        actor: actor.to_string(),
        actor_kind: actor_kind.to_string(),
        addressed,
        body: body.to_string(),
        raw: json!({"title": "panel-test-ticket", "url": "local://panel"}),
        at,
        received_at: at,
        disposition: "new".to_string(),
    }
}

fn setup(tag: &str) -> (PathBuf, Arc<Engine>) {
    let dir = temp_dir(tag);
    let mut cfg = SuperAgentConfig::default();
    cfg.policy.sources.localfile.allowed = vec!["youngwa".to_string()];
    cfg.policy.rules.push(Rule {
        id: "fix".into(),
        title: "修复登录".into(),
        when: "修复登录".into(),
        instructions: "只改登录代码".into(),
        enabled: true,
    });
    let now = now_f64();
    let engine = Engine::open(&dir, cfg, now).unwrap();
    (dir, engine)
}

#[tokio::test]
async fn panel_overview_threads_tickets_and_search() {
    let (dir, engine) = setup("flow");
    let handle = panel::start(Arc::clone(&engine), 0).await.unwrap();
    let port = handle.port;
    let token = handle.token.clone();

    let (status, overview) = call(port, "GET", "/api/superagent/overview", &token, None).await;
    assert_eq!(status, 200);
    assert!(overview["serverNow"].is_number(), "{overview}");
    assert!(overview["problems"].is_array(), "{overview}");
    assert!(overview["flow"].is_object(), "{overview}");
    assert!(overview["load"]["idle"].is_number(), "{overview}");

    let now = now_f64();
    let accepted = engine.receive_trigger(
        trigger("localfile:p1", "demo", "youngwa", "human", true, "面板测试任务", now),
        now,
    );
    assert_eq!(accepted, freehand_superagent::engine::ReceiveOutcome::Stored);

    let (status, threads) = call(port, "GET", "/api/superagent/threads?filter=subscribed", &token, None).await;
    assert_eq!(status, 200);
    let list = threads["threads"].as_array().unwrap();
    let demo = list
        .iter()
        .find(|item| item["key"] == "localfile:demo")
        .expect("subscribed thread missing");
    assert_eq!(demo["title"], "panel-test-ticket", "{demo}");
    assert!(!demo["subscriptions"].as_array().unwrap().is_empty(), "{demo}");

    let path = format!("/api/superagent/thread?key={}", enc("localfile:demo"));
    let (status, thread) = call(port, "GET", &path, &token, None).await;
    assert_eq!(status, 200);
    assert_eq!(thread["thread"]["key"], "localfile:demo", "{thread}");
    assert!(
        thread["triggers"]
            .as_array()
            .map(|items| items.len() == 1)
            .unwrap_or(false),
        "{thread}"
    );
    assert!(thread["decisions"].is_array(), "{thread}");

    let (status, working) = call(port, "GET", "/api/superagent/tickets?state=working", &token, None).await;
    assert_eq!(status, 200);
    assert_eq!(working["tickets"].as_array().unwrap().len(), 1, "{working}");
    assert!(working["counts"]["working"].as_u64().unwrap() >= 1, "{working}");
    let (_, ended) = call(port, "GET", "/api/superagent/tickets?state=ended", &token, None).await;
    assert!(ended["tickets"].as_array().unwrap().is_empty(), "{ended}");

    let search_path = format!("/api/superagent/search?q={}", enc("panel-test-ticket"));
    let (status, found) = call(port, "GET", &search_path, &token, None).await;
    assert_eq!(status, 200);
    assert!(!found["tickets"].as_array().unwrap().is_empty(), "{found}");
    assert!(!found["threads"].as_array().unwrap().is_empty(), "{found}");
    assert!(!found["triggers"].as_array().unwrap().is_empty(), "{found}");

    let pages = raw_get(port, "/panel-pages.js").await;
    assert!(pages.starts_with("HTTP/1.1 200"), "{pages}");
    assert!(pages.contains("SuperAgentPages"), "{pages}");

    handle.task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn panel_decisions_filters_settings_prompts_and_setup() {
    let (dir, engine) = setup("flows2");
    let handle = panel::start(Arc::clone(&engine), 0).await.unwrap();
    let port = handle.port;
    let token = handle.token.clone();

    // A message from a sender outside the allow-list is recorded as an ignore Decision.
    let now = now_f64();
    engine.receive_trigger(
        trigger("localfile:o1", "outside", "stranger", "human", false, "名单外消息", now),
        now,
    );
    let (status, decisions) = call(port, "GET", "/api/superagent/decisions?kind=ignore", &token, None).await;
    assert_eq!(status, 200);
    let ignored = decisions["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "ignore")
        .expect("ignore decision missing")
        .clone();
    assert_eq!(ignored["dismissed"], false, "{ignored}");
    let ignore_id = ignored["id"].as_str().unwrap().to_string();

    // Only `unavailable` Decisions may be dismissed.
    let path = format!("/api/superagent/decisions/{ignore_id}/dismiss");
    let (status, refused) = call(port, "POST", &path, &token, Some(&json!({}))).await;
    assert_eq!(status, 400, "{refused}");

    // An unaddressed allow-list message that hits an enabled rule waits for assessment (`pending`).
    engine.receive_trigger(
        trigger(
            "localfile:pending1",
            "triage",
            "youngwa",
            "human",
            false,
            "修复登录 问题",
            now,
        ),
        now,
    );
    let (status, evaluating) = call(port, "GET", "/api/superagent/threads?filter=evaluating", &token, None).await;
    assert_eq!(status, 200);
    assert!(
        evaluating["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["key"] == "localfile:triage"),
        "{evaluating}"
    );
    assert!(engine
        .apply_assessment_failure("localfile:pending1", "评估服务不可用", 3, now_f64())
        .unwrap());
    let (_, after) = call(port, "GET", "/api/superagent/threads?filter=evaluating", &token, None).await;
    assert!(
        !after["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["key"] == "localfile:triage"),
        "{after}"
    );
    let (status, unavailable) = call(port, "GET", "/api/superagent/decisions?kind=unavailable", &token, None).await;
    assert_eq!(status, 200);
    let decision = unavailable["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "unavailable")
        .expect("unavailable decision missing")
        .clone();
    assert_eq!(decision["dismissed"], false, "{decision}");
    let decision_id = decision["id"].as_str().unwrap().to_string();
    let dismiss_path = format!("/api/superagent/decisions/{decision_id}/dismiss");
    let (status, dismissed) = call(port, "POST", &dismiss_path, &token, Some(&json!({}))).await;
    assert_eq!(status, 200, "{dismissed}");
    assert_eq!(dismissed["decision"]["dismissed"], true, "{dismissed}");
    let (_, option) = call(port, "GET", "/api/superagent/overview", &token, None).await;
    assert!(
        !option["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "eval-unavailable"),
        "{option}"
    );

    let (status, sources) = call(port, "GET", "/api/superagent/sources", &token, None).await;
    assert_eq!(status, 200);
    let local = sources["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "localfile")
        .expect("localfile source missing")
        .clone();
    assert!(local["flow"].is_object(), "{local}");
    assert!(local["problems"].is_array(), "{local}");

    let (status, synced) = call(
        port,
        "POST",
        "/api/superagent/policy-sync/localfile",
        &token,
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, 200, "{synced}");
    assert!(synced["policy"]["version"].is_string(), "{synced}");

    let (status, history) = call(port, "GET", "/api/superagent/settings-history", &token, None).await;
    assert_eq!(status, 200);
    assert!(!history["history"].as_array().unwrap().is_empty(), "{history}");

    let (status, prompts) = call(port, "GET", "/api/superagent/prompts", &token, None).await;
    assert_eq!(status, 200);
    assert!(prompts["defaults"]["worker"].is_string(), "{prompts}");
    assert!(prompts["maxBytes"].is_number(), "{prompts}");

    let preview_body = json!({"value": {"workerExtra": "EXTRA-W", "assessExtra": "EXTRA-A"}});
    let (status, preview) = call(
        port,
        "POST",
        "/api/superagent/prompts/preview",
        &token,
        Some(&preview_body),
    )
    .await;
    assert_eq!(status, 200, "{preview}");
    let worker_text = preview["worker"].as_str().unwrap_or("");
    let assess_text = preview["assess"].as_str().unwrap_or("");
    assert!(
        worker_text.contains("附加执行要求") && worker_text.contains("EXTRA-W"),
        "{preview}"
    );
    assert!(
        assess_text.contains("附加评估要求") && assess_text.contains("EXTRA-A"),
        "{preview}"
    );

    let (status, settings) = call(port, "GET", "/api/superagent/settings", &token, None).await;
    assert_eq!(status, 200);
    let revision = settings["revision"].as_str().unwrap().to_string();
    let save_body = json!({
        "revision": revision,
        "value": {"workerExtra": "W2", "assessExtra": "A2"}
    });
    let (status, saved) = call(
        port,
        "PUT",
        "/api/superagent/settings/prompts",
        &token,
        Some(&save_body),
    )
    .await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["config"]["prompts"]["workerExtra"], "W2", "{saved}");
    let revision = saved["revision"].as_str().unwrap().to_string();
    let bad_body = json!({"revision": revision, "value": {"maxWorkers": 0}});
    let (status, refused) = call(
        port,
        "PUT",
        "/api/superagent/settings/executor",
        &token,
        Some(&bad_body),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"], "invalid settings", "{refused}");

    let (status, setup) = call(port, "POST", "/api/superagent/setup/check", &token, Some(&json!({}))).await;
    assert_eq!(status, 200, "{setup}");
    assert!(setup["checks"].is_array(), "{setup}");
    assert!(setup["stateDir"].is_string(), "{setup}");

    handle.task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
