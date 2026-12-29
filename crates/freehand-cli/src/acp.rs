//! ACP v1 over newline-delimited JSON-RPC on stdio (`acp`).
//!
//! The protocol is the contract: `initialize`, `session/new`, `session/load`, `session/prompt` and
//! `session/cancel`, with `session/update` notifications while a prompt runs. The model loop is not changed; this is
//! another interface onto the same `Controller` the web server uses.
//!
//! **Private MCP is implemented cross-platform** (upstream's `acp_mcp.py` relies on `AF_UNIX`/`fcntl`): the client's
//! `mcpServers` are validated and persisted to the session's `.state/acp-mcp.json`, and the model's `freehand mcp`
//! commands read them through `FREEHAND_SESSION` — no Unix socket and no POSIX-only code (`docs/18` L-24).

use freehand_core::keys as k;

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Map, Value};

use freehand_control::control::Controller;

const VERSION: &str = freehand_core::PRODUCT_VERSION;
/// `acp.MAX_BYTES`: one JSON-RPC line, and the unterminated buffer, are capped at 16 MiB.
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn string(object: &Map<String, Value>, key: &str) -> Result<String, RpcError> {
    match object.get(key).and_then(Value::as_str) {
        Some(text) if !text.is_empty() && !text.contains('\0') => Ok(text.to_string()),
        _ => Err(RpcError::new(-32602, format!("{key} must be a nonempty string."))),
    }
}

/// `content` (`acp.content`): ACP prompt blocks as one text and the images the model can see.
fn content(blocks: Option<&Value>) -> Result<(String, Vec<(String, Vec<u8>)>), RpcError> {
    let blocks = blocks
        .and_then(Value::as_array)
        .filter(|blocks| !blocks.is_empty())
        .ok_or_else(|| RpcError::new(-32602, "prompt must be a nonempty list of content blocks."))?;
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for block in blocks {
        let block = block
            .as_object()
            .ok_or_else(|| RpcError::new(-32602, "Content blocks must be objects."))?;
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                let text = block
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::new(-32602, "Text content must be a string."))?;
                texts.push(text.to_string());
            }
            Some("resource_link") => {
                texts.push(format!("{}: {}", string(block, "name")?, string(block, "uri")?));
            }
            Some(kind @ ("image" | "resource")) => {
                let resource = if kind == "image" {
                    block.clone()
                } else {
                    block
                        .get("resource")
                        .and_then(Value::as_object)
                        .cloned()
                        .ok_or_else(|| RpcError::new(-32602, "resource must be an object."))?
                };
                let label = if kind == "image" {
                    "image".to_string()
                } else {
                    string(&resource, "uri")?
                };
                if kind == "resource" {
                    if let Some(text) = resource.get("text").and_then(Value::as_str) {
                        texts.push(format!("{label}:\n{text}"));
                        continue;
                    }
                }
                let key = if kind == "image" { "data" } else { "blob" };
                let data = base64::engine::general_purpose::STANDARD
                    .decode(string(&resource, key)?)
                    .map_err(|_| RpcError::new(-32602, "Invalid base64 content."))?;
                let mime = resource.get("mimeType").and_then(Value::as_str).unwrap_or("");
                if mime.starts_with("image/") && freehand_core::tokens::image_part(&data).is_some() {
                    images.push((label, data));
                } else if kind == "resource" {
                    let text = String::from_utf8(data)
                        .map_err(|_| RpcError::new(-32602, "Binary resources other than images are not supported."))?;
                    texts.push(format!("{label}:\n{text}"));
                } else {
                    return Err(RpcError::new(
                        -32602,
                        "Unsupported image format or mismatched MIME type.",
                    ));
                }
            }
            _ => return Err(RpcError::new(-32602, "Unsupported prompt content type.")),
        }
    }
    let text = texts.join("\n\n");
    if images.len() > 8 || (text.trim().is_empty() && images.is_empty()) {
        return Err(RpcError::new(
            -32602,
            "The prompt is empty or contains too many images (maximum 8).",
        ));
    }
    Ok((text, images))
}

struct Conversation {
    controller: Arc<Controller>,
    #[allow(dead_code)] // the ACP conversation id, kept for the session map's key and for diagnostics
    id: String,
}

struct Server {
    initialized: bool,
    sessions: HashMap<String, Conversation>,
    overrides: Map<String, Value>,
    out: std::io::Stdout,
    tool: Option<String>,
    next_tool: u64,
}

/// `run` (`acp.run`): one JSON object per line in, one per line out; stdout carries protocol only.
pub fn run(overrides: Map<String, Value>) -> Result<i32, String> {
    let mut server = Server {
        initialized: false,
        sessions: HashMap::new(),
        overrides,
        out: std::io::stdout(),
        tool: None,
        next_tool: 0,
    };
    // stdin is read on its own thread so a `session/cancel` that arrives while a prompt is running can still be
    // handled (X C1): the prompt loop selects on this channel together with the session's event subscription.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<String, String>>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        loop {
            let mut buffer = Vec::new();
            let read = {
                // `os.read` + split, with upstream's cap: a line longer than MAX_BYTES is refused, not buffered without
                // bound (`acp.MAX_BYTES`).
                let mut limited = reader.by_ref().take((MAX_BYTES + 1) as u64);
                limited.read_until(b'\n', &mut buffer).unwrap_or(0)
            };
            if read == 0 {
                break;
            }
            if buffer.len() > MAX_BYTES {
                let _ = tx.send(Err("ACP message exceeds 16 MiB.".to_string()));
                break;
            }
            while matches!(buffer.last(), Some(b'\n' | b'\r')) {
                buffer.pop();
            }
            if tx.send(Ok(String::from_utf8_lossy(&buffer).into_owned())).is_err() {
                break;
            }
        }
    });
    let mut deferred: Vec<String> = Vec::new();
    loop {
        let next = if !deferred.is_empty() {
            Some(Ok(deferred.remove(0)))
        } else {
            rx.blocking_recv()
        };
        let line = match next {
            Some(Ok(line)) => line,
            Some(Err(message)) => {
                server.error(Value::Null, -32600, &message);
                break;
            }
            None => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        server.receive_with(&line, &mut rx, &mut deferred);
    }
    Ok(0)
}

impl Server {
    fn send(&mut self, value: Value) {
        if let Ok(text) = serde_json::to_string(&value) {
            let _ = writeln!(self.out, "{text}");
            let _ = self.out.flush();
        }
    }

    fn error(&mut self, id: Value, code: i64, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    fn receive_with(
        &mut self,
        raw: &str,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<Result<String, String>>,
        deferred: &mut Vec<String>,
    ) {
        self.receive_inner(raw, Some(rx), deferred)
    }

    fn receive_inner(
        &mut self,
        raw: &str,
        rx: Option<&mut tokio::sync::mpsc::UnboundedReceiver<Result<String, String>>>,
        deferred: &mut Vec<String>,
    ) {
        let message: Value = match serde_json::from_str(raw) {
            Ok(message) => message,
            Err(_) => {
                self.error(Value::Null, -32700, "Parse error");
                return;
            }
        };
        let Some(object) = message.as_object() else {
            self.error(Value::Null, -32600, "Invalid request");
            return;
        };
        let id = object.get("id").cloned();
        let valid_id = id
            .as_ref()
            .is_none_or(|id| id.is_number() || id.is_string() || id.is_null());
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            self.error(Value::Null, -32600, "Invalid request");
            return;
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || !valid_id {
            self.error(Value::Null, -32600, "Invalid request");
            return;
        }
        let notification = !object.contains_key("id");
        if notification && method != "session/cancel" {
            return;
        }
        let params = match object.get("params") {
            None => Map::new(),
            Some(Value::Object(params)) => params.clone(),
            Some(_) => {
                if !notification {
                    self.error(id.unwrap_or(Value::Null), -32602, "params must be an object.");
                }
                return;
            }
        };
        let result = match rx {
            Some(rx) => self.dispatch_with(method, &params, id.clone(), Some(rx), deferred),
            None => self.dispatch_with(method, &params, id.clone(), None, deferred),
        };
        match result {
            Ok(result) => {
                if !notification {
                    self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
                }
            }
            Err(error) => {
                if !notification {
                    self.error(id.unwrap_or(Value::Null), error.code, &error.message);
                }
            }
        }
    }

    fn dispatch_with(
        &mut self,
        method: &str,
        params: &Map<String, Value>,
        _id: Option<Value>,
        rx: Option<&mut tokio::sync::mpsc::UnboundedReceiver<Result<String, String>>>,
        deferred: &mut Vec<String>,
    ) -> Result<Value, RpcError> {
        if method == "initialize" {
            if self.initialized {
                return Err(RpcError::new(-32600, "Already initialized."));
            }
            if params
                .get("protocolVersion")
                .and_then(Value::as_i64)
                .is_none_or(|version| version < 1)
            {
                return Err(RpcError::new(-32602, "protocolVersion must be a positive integer."));
            }
            if !params.get("clientCapabilities").is_none_or(Value::is_object) {
                return Err(RpcError::new(-32602, "clientCapabilities must be an object."));
            }
            self.initialized = true;
            return Ok(json!({
                "protocolVersion": 1,
                "agentInfo": {"name": "freehand", "version": VERSION},
                "agentCapabilities": {
                    "loadSession": true,
                    "promptCapabilities": {"image": true, "embeddedContext": true},
                    // Private MCP connections are not implemented; the capability says so instead of pretending.
                    "mcpCapabilities": {"http": true, "sse": false},
                },
                "authMethods": [],
            }));
        }
        if !self.initialized {
            return Err(RpcError::new(-32600, "Initialize the connection first."));
        }
        match method {
            "session/new" => self.open(params, false),
            "session/load" => self.open(params, true),
            "session/cancel" => {
                let sid = string(params, "sessionId")?;
                let Some(conversation) = self.sessions.get(&sid) else {
                    return Err(RpcError::new(
                        -32602,
                        "Unknown sessionId; create or load the session first.",
                    ));
                };
                conversation.controller.interrupt();
                Ok(json!({}))
            }
            "session/prompt" => self.prompt(params, rx, deferred),
            _ => Err(RpcError::new(-32601, "Method not found")),
        }
    }

    fn open(&mut self, params: &Map<String, Value>, load: bool) -> Result<Value, RpcError> {
        // `acp.Server.open`: a load of an already-open session does not count against the limit again.
        if self.sessions.len() >= 64
            && (!load
                || !params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .is_some_and(|sid| self.sessions.contains_key(sid)))
        {
            return Err(RpcError::new(
                -32001,
                "Too many open sessions; start another ACP connection.",
            ));
        }
        let cwd = PathBuf::from(string(params, "cwd")?);
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err(RpcError::new(-32602, "cwd must be an existing absolute directory."));
        }
        let cwd = freehand_core::paths::resolve(&cwd);
        // `acp_mcp.validate`: the client's session MCP servers, validated before anything is created.
        let mcp_servers = validate_mcp(params.get("mcpServers"), &cwd)?;
        let directory = if load {
            let sid = string(params, "sessionId")?;
            if !sid.chars().next().is_some_and(|ch| ch.is_ascii_alphanumeric())
                || !sid
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
            {
                return Err(RpcError::new(-32602, "Invalid sessionId."));
            }
            let directory = freehand_session::paths::sessions_dir().join(&sid);
            if !directory.join("config.json").is_file() {
                return Err(RpcError::new(-32602, "Session not found."));
            }
            // `acp.py` (0.2.0): `osutil.read_text`, which waits out the Windows window in which another process is
            // replacing the file instead of reading it as missing.
            let config: Value = freehand_core::fsutil::read_text(&directory.join("config.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(Value::Null);
            let workdir = config.get(k::WORKDIR).and_then(Value::as_str).unwrap_or("");
            if freehand_core::paths::resolve(Path::new(workdir)) != cwd {
                return Err(RpcError::new(-32602, "cwd does not match the saved session directory."));
            }
            if let Some(old) = self.sessions.get(&sid) {
                // `acp.Conversation.cancel`: a running prompt is the other request's work; loading over it would cancel it
                // silently.
                if old.controller.busy() {
                    return Err(RpcError::new(
                        -32000,
                        "Cannot load a session while a prompt is running.",
                    ));
                }
            }
            if let Some(old) = self.sessions.remove(&sid) {
                old.controller.interrupt();
            }
            directory
        } else {
            self.create(&cwd)?
        };
        let id = directory
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut controller = Controller::from_dir(directory.clone(), &cwd);
        controller.set_home(freehand_session::paths::home());
        controller.set_settings_path(Some(freehand_session::paths::settings_path()));
        // `acp.Server.open`: another Freehand process owns the session; opening it here would let two turn engines
        // drive the same transcript.
        if controller.locked_elsewhere() {
            return Err(RpcError::new(-32000, "Session is running in another Freehand process."));
        }
        // `acp_mcp.Broker.bind` and `acp.Server.open`: after the lock check (so a refused load never rewrites the
        // session's MCP file — F38), write the private servers the client supplied for `freehand mcp`, and tell the
        // controller which MCP servers this session has so its first `<context>` lists them (F87/F111).
        let marker = directory.join(".state").join("acp-mcp.json");
        if mcp_servers.is_empty() {
            let _ = std::fs::remove_file(&marker);
        } else {
            let names: Vec<Value> = mcp_servers.keys().cloned().map(Value::String).collect();
            let _ = std::fs::create_dir_all(directory.join(".state"));
            let _ = freehand_core::fsutil::write_atomic_unique(
                &marker,
                &serde_json::to_vec(&json!({"names": names, "servers": mcp_servers})).unwrap_or_default(),
            );
            crate::auth::restrict(&marker, false);
        }
        let mut names = freehand_session::skills::mcp_server_names(&freehand_session::settings::load_settings());
        for name in mcp_servers.keys() {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        controller.set_mcp_names(names.clone());
        if load && !controller.is_fresh() {
            let own = format!("{} mcp", freehand_session::skills::own_command());
            let list = if names.is_empty() {
                "No MCP servers.".to_string()
            } else {
                freehand_session::skills::mcp_note(&names, &own)
            };
            controller.set_mcp_refresh(Some(format!(
                "<context>\nMCP connections have been refreshed for this session. The current server list replaces the earlier list.\n{list}\n</context>"
            )));
        }
        self.sessions.insert(
            id.clone(),
            Conversation {
                controller: Arc::new(controller),
                id: id.clone(),
            },
        );
        if load {
            self.replay(&id, &directory);
        }
        Ok(if load { json!({}) } else { json!({"sessionId": id}) })
    }

    /// `Conversation.replay` (`acp.Conversation.replay`): a loaded session's journal as ACP chunks, in order. Pictures and
    /// tool calls are part of the history an editor redraws, so they are replayed too, not only the text.
    fn replay(&mut self, session: &str, directory: &Path) {
        let history = freehand_control::control::history(directory);
        let Some(events) = history.as_array() else { return };
        let mut tools = 0u64;
        for event in events {
            let text = event.get("text").and_then(Value::as_str).unwrap_or("");
            match event.get("type").and_then(Value::as_str).unwrap_or("") {
                "user" => {
                    self.chunk(session, "user_message_chunk", text);
                    if let Some(names) = event.get("pictures").and_then(Value::as_array) {
                        for name in names.iter().filter_map(Value::as_str) {
                            if let Some((data, mime)) = image_file(directory, name) {
                                self.update(
                                    session,
                                    json!({
                                        "sessionUpdate": "user_message_chunk",
                                        "content": {"type": "image", "mimeType": mime, "data": data},
                                    }),
                                );
                            }
                        }
                    }
                }
                "assistant" => self.chunk(session, "agent_message_chunk", text),
                "thought" => self.chunk(session, "agent_thought_chunk", text),
                "tool" => {
                    tools += 1;
                    let id = format!("tool-replay-{}-{}", std::process::id(), tools);
                    let name = event.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let args = event.get("args").cloned().unwrap_or(Value::Null);
                    let title = args.get("description").and_then(Value::as_str).unwrap_or(name);
                    self.update(
                        session,
                        json!({
                            "sessionUpdate": "tool_call",
                            "toolCallId": id,
                            "title": title,
                            "kind": if name == "bash" { "execute" } else { "other" },
                            "status": "in_progress",
                            "rawInput": args,
                        }),
                    );
                    let ok = event.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    let status = event.get("status").and_then(Value::as_str).unwrap_or("");
                    self.update(
                        session,
                        json!({
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": id,
                            "status": if ok { "completed" } else { "failed" },
                            "content": [{"type": "content", "content": {"type": "text", "text": status}}],
                        }),
                    );
                }
                _ => {}
            }
        }
    }

    fn create(&self, cwd: &Path) -> Result<PathBuf, RpcError> {
        let created = freehand_session::store::LocalTime::now();
        let session = freehand_session::store::create_at(
            &freehand_session::paths::sessions_dir(),
            freehand_session::store::CreateOptions {
                cwd: cwd.to_path_buf(),
                project: Some(cwd.to_path_buf()),
                interactive: true,
                created,
                suffix: freehand_session::store::random_suffix(),
                worktree: None,
                title: String::new(),
                preview: String::new(),
            },
        )
        .map_err(|_| RpcError::new(-32603, "Freehand could not complete the request."))?;
        freehand_core::fsutil::write_atomic_unique(
            &session.dir.join("prompt.md"),
            freehand_core::prompt::session_prompt(false, true).as_bytes(),
        )
        .map_err(|_| RpcError::new(-32603, "Freehand could not complete the request."))?;
        let settings = freehand_session::settings::load_settings();
        let cache = freehand_session::models::models_cache_under(&freehand_session::paths::home());
        let config = freehand_session::config::new_config_with(cwd, true, Some(&self.overrides), &settings, &cache);
        freehand_core::fsutil::write_atomic_unique(
            &session.dir.join("config.json"),
            freehand_session::store::py_dumps_indent_ascii(&Value::Object(config)).as_bytes(),
        )
        .map_err(|_| RpcError::new(-32603, "Freehand could not complete the request."))?;
        Ok(session.dir)
    }

    fn update(&mut self, session: &str, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": session, "update": update},
        }));
    }

    fn chunk(&mut self, session: &str, kind: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        self.update(
            session,
            json!({
                "sessionUpdate": kind,
                "content": {"type": "text", "text": text},
            }),
        );
    }

    fn prompt(
        &mut self,
        params: &Map<String, Value>,
        mut rx: Option<&mut tokio::sync::mpsc::UnboundedReceiver<Result<String, String>>>,
        deferred: &mut Vec<String>,
    ) -> Result<Value, RpcError> {
        let sid = string(params, "sessionId")?;
        let Some(conversation) = self.sessions.get(&sid) else {
            return Err(RpcError::new(
                -32602,
                "Unknown sessionId; create or load the session first.",
            ));
        };
        if conversation.controller.busy() {
            return Err(RpcError::new(-32000, "A prompt is already running in this session."));
        }
        // `acp.Conversation.prompt`: the editor is told to sign in, instead of the turn failing with a provider 401.
        if conversation.controller.credentials_problem().is_some() {
            return Err(RpcError::new(
                -32000,
                "Authentication required. Run `freehand login` in a terminal first.",
            ));
        }
        let (text, images) = content(params.get("prompt"))?;
        // Clone the controller so the prompt loop can interrupt on `session/cancel` without keeping a borrow of
        // `self.sessions` alive across `self.chunk`/`self.update` (X C1).
        let controller = Arc::clone(&conversation.controller);
        let session = controller.session();
        // Subscribe before `send`: a fast first delta must not be missed.
        let mut subscription = session.subscribe(Some(session.seq()));
        let _ = subscription.take_missed();
        // `Controller::send` spawns the turn with `tokio::task::spawn_blocking`, so this thread must be inside a
        // runtime even though ACP itself reads standard input synchronously.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| RpcError::new(-32603, "Freehand could not complete the request."))?;
        {
            let _entered = runtime.enter();
            if let Err(error) = controller.send(&text, images, "steer") {
                return Err(RpcError::new(-32000, route_message(&error)));
            }
        }
        let status = runtime.block_on(async {
            let mut status = String::from("error");
            loop {
                // While the turn runs, keep consuming stdin: `session/cancel` is acted on immediately (X C1), any
                // other line is deferred until this response is sent so request ordering stays valid. There is no
                // idle timeout (X C2): a long bash or subtask legitimately produces no events for minutes, and only
                // `turn_end` decides the stop reason.
                let event = tokio::select! {
                    line = async {
                        match rx.as_deref_mut() {
                            Some(receiver) => receiver.recv().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        match line {
                            Some(Ok(line)) => {
                                let is_cancel = serde_json::from_str::<Value>(&line).ok().is_some_and(|value| {
                                    let Some(object) = value.as_object() else { return false };
                                    if object.get("method").and_then(Value::as_str) != Some("session/cancel") {
                                        return false;
                                    }
                                    object
                                        .get("params")
                                        .and_then(|params| params.get("sessionId"))
                                        .and_then(Value::as_str)
                                        .is_some_and(|session| session == sid.as_str())
                                });
                                if is_cancel {
                                    controller.interrupt();
                                } else {
                                    deferred.push(line);
                                }
                            }
                            Some(Err(_)) => break,
                            // stdin reached EOF and its thread dropped the sender: stop polling it so the select does
                            // not spin at 100% CPU while the turn finishes (C11).
                            None => rx = None,
                        }
                        continue;
                    }
                    event = subscription.recv() => match event {
                        Some(event) => event,
                        None => break,
                    },
                };
                match event.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text" => {
                        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
                        self.chunk(&sid, "agent_message_chunk", delta);
                    }
                    "reasoning" => {
                        let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
                        self.chunk(&sid, "agent_thought_chunk", delta);
                    }
                    "retry" | "transport_fallback" => self.chunk(
                        &sid,
                        "agent_message_chunk",
                        "\n\n[Retrying the model request; partial output may repeat.]\n\n",
                    ),
                    "tool_start" => {
                        self.next_tool += 1;
                        let id = format!("tool-{}-{}", std::process::id(), self.next_tool);
                        self.tool = Some(id.clone());
                        let args = event.get("args").cloned().unwrap_or(Value::Null);
                        let name = event.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let title = args.get("description").and_then(Value::as_str).unwrap_or(name);
                        self.update(
                            &sid,
                            json!({
                                "sessionUpdate": "tool_call",
                                "toolCallId": id,
                                "title": title,
                                "kind": if name == "bash" { "execute" } else { "other" },
                                "status": "in_progress",
                                "rawInput": args,
                            }),
                        );
                    }
                    "tool_end" => {
                        if let Some(id) = self.tool.take() {
                            let output = event.get("output").and_then(Value::as_str).unwrap_or("");
                            let ok = event.get("ok").and_then(Value::as_bool).unwrap_or(false);
                            self.update(
                                &sid,
                                json!({
                                    "sessionUpdate": "tool_call_update",
                                    "toolCallId": id,
                                    "status": if ok { "completed" } else { "failed" },
                                    "content": [{"type": "content", "content": {"type": "text", "text": output}}],
                                }),
                            );
                        }
                    }
                    "turn_end" => {
                        status = event
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("error")
                            .to_string();
                        break;
                    }
                    _ => {}
                }
            }
            status
        });
        let reason = match status.as_str() {
            "replied" | "done" => "end_turn",
            "interrupted" => "cancelled",
            "stopped_refusal" => "refusal",
            "stopped_max_turns" => "max_turn_requests",
            "context_full" => "max_tokens",
            _ => {
                return Err(RpcError::new(
                    -32603,
                    "The Freehand turn failed or reached a usage limit.",
                ));
            }
        };
        Ok(json!({"stopReason": reason}))
    }
}

/// `Controller.image_file` (`control.Controller.image_file`): a picture stored with the session, as base64 + MIME.
fn image_file(directory: &Path, name: &str) -> Option<(String, &'static str)> {
    let path = directory.join("images").join(name);
    let raw = std::fs::read(&path).ok()?;
    let mime = if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        "image/png"
    } else if raw.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if raw.starts_with(b"GIF8") {
        "image/gif"
    } else if raw.len() > 12 && &raw[..4] == b"RIFF" && &raw[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return None;
    };
    Some((base64::engine::general_purpose::STANDARD.encode(raw), mime))
}

/// `acp_mcp.validate`: returns `name -> spec`, refusing with the source's sentences.
fn validate_mcp(raw: Option<&Value>, cwd: &Path) -> Result<Map<String, Value>, RpcError> {
    let Some(raw) = raw else { return Ok(Map::new()) };
    let Some(items) = raw.as_array() else {
        return Err(RpcError::new(
            -32602,
            "mcpServers must be a list of at most 64 servers.",
        ));
    };
    if items.len() > 64 {
        return Err(RpcError::new(
            -32602,
            "mcpServers must be a list of at most 64 servers.",
        ));
    }
    let settings = crate::headless::load_settings();
    let global = crate::entry::mcp_servers(&settings);
    let mut out = Map::new();
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(RpcError::new(-32602, "Each MCP server must be an object."));
        };
        let name = object.get("name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty()
            || name.len() > 128
            || !name.chars().next().is_some_and(|ch| ch.is_ascii_alphanumeric())
            || !name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        {
            return Err(RpcError::new(
                -32602,
                "MCP names must use letters, digits, underscore, dot or hyphen.",
            ));
        }
        if out.contains_key(name) || global.contains_key(name) {
            return Err(RpcError::new(
                -32602,
                "MCP server names must be unique and must not shadow global servers.",
            ));
        }
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("stdio");
        if !matches!(kind, "stdio" | "http") {
            return Err(RpcError::new(
                -32602,
                "Only MCP stdio and Streamable HTTP are supported, not legacy SSE.",
            ));
        }
        let field = if kind == "http" { "headers" } else { "env" };
        let Some(pairs) = object.get(field).and_then(Value::as_array) else {
            return Err(RpcError::new(
                -32602,
                "MCP env/headers must be lists of name/value pairs.",
            ));
        };
        let mut values = Map::new();
        for pair in pairs {
            let Some(pair) = pair.as_object() else {
                return Err(RpcError::new(-32602, "Invalid MCP env/header pair."));
            };
            let key = pair.get("name").and_then(Value::as_str).unwrap_or("");
            let value = pair.get("value").and_then(Value::as_str).unwrap_or("");
            if key.is_empty()
                || key.contains(char::from(0))
                || value.contains(char::from(0))
                || values.contains_key(key)
            {
                return Err(RpcError::new(-32602, "Invalid MCP env/header pair."));
            }
            if kind == "http"
                && (!key
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".contains(ch))
                    || value.contains(char::from(13))
                    || value.contains(char::from(10)))
            {
                return Err(RpcError::new(-32602, "Invalid MCP HTTP header."));
            }
            values.insert(key.to_string(), Value::String(value.to_string()));
        }
        let mut spec = Map::new();
        if kind == "http" {
            let Some(url) = object.get("url").and_then(Value::as_str) else {
                return Err(RpcError::new(-32602, "MCP HTTP servers require a URL."));
            };
            let Ok(parsed) = reqwest::Url::parse(url) else {
                return Err(RpcError::new(
                    -32602,
                    "MCP URLs must use HTTP(S), without userinfo or fragments.",
                ));
            };
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.fragment().is_some()
                || parsed.port() == Some(0)
            {
                return Err(RpcError::new(
                    -32602,
                    "MCP URLs must use HTTP(S), without userinfo or fragments.",
                ));
            }
            spec.insert("url".into(), Value::String(url.to_string()));
            spec.insert("headers".into(), Value::Object(values));
        } else {
            let Some(command) = object
                .get("command")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            else {
                return Err(RpcError::new(
                    -32602,
                    "MCP stdio servers require command, args and env.",
                ));
            };
            let Some(args) = object.get("args").and_then(Value::as_array) else {
                return Err(RpcError::new(
                    -32602,
                    "MCP stdio servers require command, args and env.",
                ));
            };
            if command.contains('\0')
                || args
                    .iter()
                    .any(|arg| arg.as_str().is_none_or(|text| text.contains('\0')))
            {
                return Err(RpcError::new(
                    -32602,
                    "MCP stdio servers require command, args and env.",
                ));
            }
            if kind == "stdio" && values.keys().any(|key| key.contains('=')) {
                return Err(RpcError::new(
                    -32602,
                    "MCP stdio servers require command, args and env.",
                ));
            }
            spec.insert("command".into(), Value::String(command.to_string()));
            spec.insert("args".into(), Value::Array(args.clone()));
            spec.insert("env".into(), Value::Object(values));
            spec.insert("cwd".into(), Value::String(cwd.to_string_lossy().into_owned()));
        }
        spec.insert("_literal".into(), Value::Bool(true));
        out.insert(name.to_string(), Value::Object(spec));
    }
    Ok(out)
}

fn route_message(error: &freehand_control::control::RouteError) -> String {
    use freehand_control::control::RouteError;
    match error {
        RouteError::Settings { message } => message.clone(),
        RouteError::Api { payload, .. } => payload
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Session is busy or unavailable.")
            .to_string(),
    }
}
