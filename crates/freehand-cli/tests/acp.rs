//! ACP v1 over stdio (`acp.py`): initialize, session/new, and the protocol's refusals.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Acp {
    child: std::process::Child,
    reader: BufReader<std::process::ChildStdout>,
}

impl Acp {
    fn start(home: &std::path::Path) -> Acp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_freehand"))
            .arg("acp")
            .env("FREEHAND_HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the binary starts");
        let reader = BufReader::new(child.stdout.take().expect("stdout"));
        Acp { child, reader }
    }

    fn send(&mut self, value: Value) -> Option<Value> {
        let stdin = self.child.stdin.as_mut().expect("stdin");
        writeln!(stdin, "{value}").expect("write");
        stdin.flush().expect("flush");
        let mut line = String::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            line.clear();
            if self.reader.read_line(&mut line).expect("read") == 0 {
                return None;
            }
            if !line.trim().is_empty() {
                return Some(serde_json::from_str(&line).expect("json"));
            }
        }
        panic!("no ACP reply within 20s");
    }
}

impl Drop for Acp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let home = std::env::temp_dir().join(format!("freehand-acp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("home");
    home
}

#[test]
fn initialize_then_new_session_and_refusals() {
    let home = scratch("basic");
    let cwd = home.join("work");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let mut acp = Acp::start(&home);

    // A request before initialize is refused, as is a bad protocolVersion.
    let before = acp
        .send(json!({"jsonrpc":"2.0","id":1,"method":"session/new","params":{"cwd":cwd}}))
        .unwrap();
    assert_eq!(before["error"]["code"], -32600);
    let bad = acp
        .send(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":0}}))
        .unwrap();
    assert_eq!(bad["error"]["code"], -32602);

    let init = acp
        .send(json!({"jsonrpc":"2.0","id":3,"method":"initialize",
        "params":{"protocolVersion":1,"clientCapabilities":{}}}))
        .unwrap();
    assert_eq!(init["result"]["protocolVersion"], 1);
    assert_eq!(init["result"]["agentInfo"]["name"], "freehand");
    assert_eq!(init["result"]["agentCapabilities"]["loadSession"], true);

    let created = acp
        .send(json!({"jsonrpc":"2.0","id":4,"method":"session/new",
        "params":{"cwd":cwd,"mcpServers":[]}}))
        .unwrap();
    let sid = created["result"]["sessionId"].as_str().expect("sessionId");
    assert!(!sid.is_empty());
    let config = std::fs::read_to_string(home.join("sessions").join(sid).join("config.json")).expect("config");
    assert!(config.contains("\"workdir\""), "{config}");

    // Private MCP servers are refused rather than silently ignored.
    let mcp = acp
        .send(json!({"jsonrpc":"2.0","id":5,"method":"session/new",
        "params":{"cwd":cwd,"mcpServers":[{"name":"x","command":"y"}]}}))
        .unwrap();
    assert_eq!(mcp["error"]["code"], -32602);

    // A valid client server is accepted and persisted for `freehand mcp` (run from the model's bash).
    let accepted = acp
        .send(json!({"jsonrpc":"2.0","id":5,"method":"session/new",
        "params":{"cwd":cwd,"mcpServers":[{"name":"client-x","command":"srv","args":[],"env":[]}]}}))
        .unwrap();
    let mcp_sid = accepted["result"]["sessionId"].as_str().expect("sessionId");
    let marker = home.join("sessions").join(mcp_sid).join(".state").join("acp-mcp.json");
    let text = std::fs::read_to_string(&marker).expect("acp-mcp marker");
    assert!(text.contains("client-x"), "{text}");

    let unknown = acp
        .send(json!({"jsonrpc":"2.0","id":6,"method":"nope","params":{}}))
        .unwrap();
    assert_eq!(unknown["error"]["code"], -32601);

    let _ = std::fs::remove_dir_all(&home);
}

/// A tiny OpenAI-chat stream: one text delta, one finish, then `[DONE]`. It answers a few requests so the optional
/// title call after the turn does not hang.
fn fake_chat_server() -> (u16, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut buffer = [0u8; 65536];
            let _ = stream.read(&mut buffer);
            let body = concat!(
                "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,",
                "\"delta\":{\"content\":\"hi from fake\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,",
                "\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, handle)
}

impl Acp {
    /// Send a request and collect every notification that arrives before its response.
    fn collect(&mut self, value: Value) -> (Vec<Value>, Value) {
        let id = value.get("id").cloned();
        let stdin = self.child.stdin.as_mut().expect("stdin");
        writeln!(stdin, "{value}").expect("write");
        stdin.flush().expect("flush");
        let mut notifications = Vec::new();
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line).expect("read") == 0 {
                panic!("ACP closed before the response");
            }
            if line.trim().is_empty() {
                continue;
            }
            let message: Value = serde_json::from_str(&line).expect("json");
            if message.get("id") == id.as_ref() && message.get("method").is_none() {
                return (notifications, message);
            }
            notifications.push(message);
        }
    }
}

#[test]
fn a_prompt_streams_updates_and_ends_the_turn() {
    let (port, _server) = fake_chat_server();
    let home = scratch("prompt");
    let cwd = home.join("work");
    std::fs::create_dir_all(&cwd).expect("cwd");
    std::fs::write(
        home.join("config.json"),
        serde_json::to_vec(&json!({
            "provider": "openai-chat",
            "model": "fake-chat",
            "api_base": format!("http://127.0.0.1:{port}/v1"),
            "auth": "api_key",
            "api_key_env": "PARITY_FAKE_KEY",
        }))
        .unwrap(),
    )
    .expect("config");

    let mut child = Command::new(env!("CARGO_BIN_EXE_freehand"))
        .arg("acp")
        .env("FREEHAND_HOME", &home)
        .env("PARITY_FAKE_KEY", "test-key")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let reader = BufReader::new(child.stdout.take().expect("stdout"));
    let mut acp = Acp { child, reader };

    let _ = acp
        .send(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":1,"clientCapabilities":{}}}))
        .unwrap();
    let created = acp
        .send(json!({"jsonrpc":"2.0","id":2,"method":"session/new",
        "params":{"cwd":cwd,"mcpServers":[]}}))
        .unwrap();
    let sid = created["result"]["sessionId"].as_str().expect("sessionId").to_string();

    let (updates, response) = acp.collect(json!({"jsonrpc":"2.0","id":3,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":[{"type":"text","text":"say hi"}]}}));
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let text: String = updates
        .iter()
        .filter(|update| update["params"]["update"]["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|update| update["params"]["update"]["content"]["text"].as_str())
        .collect();
    assert!(text.contains("hi from fake"), "{text:?} / {updates:?}");

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn mcp_servers_are_validated_before_a_session_is_created() {
    let home = scratch("mcp-validation");
    let cwd = home.join("work");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let mut acp = Acp::start(&home);
    let _ = acp
        .send(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":1,"clientCapabilities":{}}}))
        .unwrap();

    let invalid = [
        json!({"name": "bad name", "command": "x", "args": [], "env": []}),
        json!({"name": "host", "type": "sse", "url": "http://localhost", "headers": []}),
        json!({"name": "host", "type": "http", "url": "file:///etc/hosts", "headers": []}),
        json!({"name": "host", "type": "http", "url": "http://user:pass@localhost", "headers": []}),
        json!({"name": "host", "command": "x", "args": [7], "env": []}),
        json!({"name": "host", "command": "x", "args": [], "env": [{"name": "x=y", "value": "z"}]}),
    ];
    for (index, spec) in invalid.into_iter().enumerate() {
        let reply = acp
            .send(json!({"jsonrpc":"2.0","id":10+index,"method":"session/new",
            "params":{"cwd":cwd,"mcpServers":[spec]}}))
            .unwrap();
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }

    let reply = acp
        .send(json!({"jsonrpc":"2.0","id":30,"method":"session/new",
        "params":{"cwd":cwd,"mcpServers":[{"name":"host","command":"x","args":[],"env":[]}]}}))
        .unwrap();
    assert!(reply["result"]["sessionId"].is_string(), "{reply}");
    let _ = std::fs::remove_dir_all(&home);
}
