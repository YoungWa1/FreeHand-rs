//! `mcp`: the configured servers, their tools, and calling one.
//!
//! Ported from `cli.cmd_mcp` (`cmd_mcp`) and the parts of `mcp.py` it prints through: `servers` (58-61),
//! `describe` (64-67), `result_text` (403-435) and `open_client` (396-400). The command surface, the sentences and the
//! exit codes are a script contract (0 done, 1 not found / the server failed, 2 usage or input error), so they are
//! ported literally: `repr()` quoting, Python truthiness and `json.dumps(indent=1)` spelling included.
//!
//! Servers are reached from here, never turned into tools of the model — that is the MCP design upstream chose and
//! this port keeps.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use freehand_workbench::mcp::{self as engine, Client, Server};
use freehand_workbench::workbench::read_settings;
use serde_json::{Map, Value};

use crate::McpAction;
use freehand_core::py::py_repr;
use freehand_core::py::py_str;
use freehand_core::py::truthy_opt as truthy;

/// `mcp.TIMEOUT_S`: what `--timeout` defaults to on `tools` and `call`.
const DEFAULT_TIMEOUT_S: f64 = 120.0;

/// `session.CONNECTION_SETTINGS`, which `save_setting` copies into the active profile.
const CONNECTION_SETTINGS: [&str; 11] = [
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
];

/// `cmd_mcp` (`cli.cmd_mcp`). The dispatch is a table: every arm returns its own exit code.
pub fn run(action: McpAction) -> Result<i32, String> {
    let home = freehand_session::home();
    let mut settings = match read_settings(&home) {
        Ok(settings) => settings,
        // `SettingsError` reaches `main` and exits 2 (`cli.main`): a settings file we cannot read is a usage
        // error, not a crash, and nothing may be written over it.
        Err(message) => {
            eprintln!("{message}");
            return Ok(2);
        }
    };
    let raw = settings
        .get("mcp_servers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut known = servers(&settings);
    // ACP session MCP (`acp_mcp.py`): the model's bash inherits `FREEHAND_SESSION`; merge the client-supplied
    // servers so `freehand mcp tools/call` can reach them without making them global.
    for (name, spec) in session_servers() {
        known.entry(name).or_insert(spec);
    }
    match action {
        McpAction::List => list(&known),
        McpAction::Add {
            name,
            url,
            header,
            env,
            persistent,
            argv,
        } => add(&home, &mut settings, &raw, &name, url, header, env, persistent, argv),
        McpAction::Remove { name } => remove(&home, &mut settings, &raw, &name),
        McpAction::Login {
            name,
            no_browser,
            port,
            timeout,
        } => login(&home, &known, &name, no_browser, port, timeout),
        McpAction::Logout { name } => {
            // `cli.cmd_mcp`: signing out needs no server entry — a removed server can still have a token.
            println!(
                "{}",
                if crate::mcp_oauth::forget(&home, &name) {
                    format!("Signed out of {name}.")
                } else {
                    format!("Not signed in to {name}.")
                }
            );
            Ok(0)
        }
        McpAction::Tools {
            name,
            tool,
            json,
            timeout,
        } => tools(&home, &known, &name, tool.as_deref(), json, timeout),
        McpAction::Call {
            name,
            tool,
            arguments,
            args,
            timeout,
        } => call(
            &home,
            &known,
            &name,
            &tool,
            args.as_deref().unwrap_or(&arguments),
            timeout,
        ),
        // `cli.cmd_mcp`: `_daemon` is the persistent proxy's own entry point, not a person-facing action.
        McpAction::Daemon { name } => daemon(&home, &known, &name),
    }
}

/// `cli.cmd_mcp` → `mcp.serve_daemon`: the long-lived proxy that `--persistent` clients start. Upstream serves an
/// `AF_UNIX` socket (POSIX-only); this port serves a loopback TCP socket guarded by a per-state token, so persistent
/// MCP works on Windows too (`docs/18` L-24, `docs/audit/O` §2.2).
fn daemon(home: &Path, known: &Map<String, Value>, name: &str) -> Result<i32, String> {
    let Some(spec) = known.get(name) else {
        eprintln!("{}", unknown_server(name, known));
        return Ok(2);
    };
    let server = server(name, spec, DEFAULT_TIMEOUT_S);
    let mut client = Client::open(&server).map_err(|error| error.to_string())?;
    client.initialize().map_err(|error| error.to_string())?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|error| error.to_string())?;
    listener.set_nonblocking(true).map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    // A bearer token for a loopback endpoint must not be derivable from the clock and pid (F35); the helper is
    // the same 32-byte system-random token the OAuth flows use.
    let token = freehand_providers::oauth::random_token(&freehand_providers::oauth::SystemRng);
    let state = persistent_state(home, name, spec);
    if let Some(parent) = state.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = serde_json::json!({"port": port, "token": token, "pid": std::process::id()});
    // Atomic replacement: a client that reads while a new daemon takes over must not see half a document. The file
    // carries the daemon's bearer token, so it is restricted to this user like auth.json (X C14).
    let _ = freehand_core::fsutil::write_atomic_unique(&state, body.to_string().as_bytes());
    crate::auth::restrict(&state, false);
    let started = std::time::Instant::now();
    let mut last = std::time::Instant::now();
    while last.elapsed() < Duration::from_secs(300) && started.elapsed() < Duration::from_secs(3600) {
        // `mcp.py`'s persistent daemon is tied to its child: when the server exits while idle, the daemon exits too,
        // so the next call starts a fresh process instead of talking to a closed pipe.
        if !client.process_alive() {
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                last = std::time::Instant::now();
                let _ = serve_one(&mut client, stream, &token);
                if !client.process_alive() {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => break,
        }
    }
    client.close();
    if std::fs::read_to_string(&state)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("pid").and_then(Value::as_u64))
        == Some(std::process::id() as u64)
    {
        let _ = std::fs::remove_file(state);
    }
    Ok(0)
}

fn serve_one(client: &mut Client, stream: std::net::TcpStream, token: &str) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};
    // The daemon handles one connection at a time, so a client that connects and never sends must not hold the
    // accept loop for minutes, and a single line must not be read without bound (F35).
    const MAX_REQUEST_BYTES: u64 = 1_048_576;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.take(MAX_REQUEST_BYTES + 1).read_line(&mut line)?;
    if line.len() as u64 > MAX_REQUEST_BYTES {
        let mut stream = stream;
        let _ = stream.write_all(b"{\"error\":\"request too large\"}\n");
        let _ = stream.flush();
        return Ok(());
    }
    let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let reply = if request.get("token").and_then(Value::as_str) != Some(token) {
        serde_json::json!({"error": "bad token"})
    } else {
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let result = match method {
            "tools" => client.list_tools().map(Value::Array).map_err(|error| error.to_string()),
            "call" => client
                .call_tool(
                    request.get("tool").and_then(Value::as_str).unwrap_or(""),
                    request
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({})),
                )
                .map_err(|error| error.to_string()),
            _ => Err("unknown persistent request".to_string()),
        };
        match result {
            Ok(value) => serde_json::json!({"result": value}),
            Err(error) => serde_json::json!({"error": error}),
        }
    };
    let mut stream = stream;
    stream.write_all(
        format!(
            "{reply}
"
        )
        .as_bytes(),
    )?;
    stream.flush()
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp list` (`cli.pick_session`)

fn list(known: &Map<String, Value>) -> Result<i32, String> {
    let home = freehand_session::home();
    for (name, spec) in known {
        let mut tag: String = if truthy(spec.get("persistent")) {
            " (persistent)".to_string()
        } else {
            String::new()
        };
        // `cli.cmd_mcp`: a server with a saved OAuth sign-in says so (`mcp_oauth.entry`, 0.2.0).
        if let Some(url) = spec.get("url").map(py_str) {
            if crate::mcp_oauth::entry(&home, name, &url).is_some() {
                tag.push_str(" (signed in)");
            }
        }
        println!("{name}  {}{tag}", describe(spec));
    }
    if known.is_empty() {
        println!(
            "No MCP servers. Add one with `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME \
             --url URL`."
        );
    }
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp add` (`cli.pick_session`)

#[allow(clippy::too_many_arguments)]
fn add(
    home: &Path,
    settings: &mut Map<String, Value>,
    raw: &Map<String, Value>,
    name: &str,
    url: Option<String>,
    header: Vec<String>,
    env: Vec<String>,
    persistent: bool,
    argv: Vec<String>,
) -> Result<i32, String> {
    // `for kind, items in (("env", args.env), ("headers", args.header))`: env is checked first, so a bad `--env`
    // is the one reported when both are wrong.
    let mut pairs: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
    for (kind, items) in [("env", &env), ("headers", &header)] {
        if let Some(bad) = items.iter().find(|item| !item.contains('=')) {
            eprintln!("{} is not NAME=VALUE.", py_repr(bad));
            return Ok(2);
        }
        pairs.insert(
            kind,
            items
                .iter()
                .map(|item| {
                    let (key, value) = item.split_once('=').unwrap_or((item.as_str(), ""));
                    (key.to_string(), value.to_string())
                })
                .collect(),
        );
    }
    // `re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", args.server)`
    if !valid_server_name(name) {
        eprintln!("A server's name is letters, digits, `_`, `.` and `-`.");
        return Ok(2);
    }
    // `bool(args.url) == bool(args.argv)`: exactly one of the two ways to start a server.
    let url = url.filter(|url| !url.is_empty());
    if url.is_some() == !argv.is_empty() {
        eprintln!("Give either --url URL or, after `--`, the command that starts the server.");
        return Ok(2);
    }
    let headers = pairs.remove("headers").unwrap_or_default();
    let env_pairs = pairs.remove("env").unwrap_or_default();
    let mut spec = Map::new();
    match url {
        Some(url) => {
            spec.insert("url".to_string(), Value::String(url));
            if !headers.is_empty() {
                spec.insert("headers".to_string(), pairs_object(headers));
            }
        }
        None => {
            let mut command = argv.into_iter();
            spec.insert("command".to_string(), Value::String(command.next().unwrap_or_default()));
            spec.insert("args".to_string(), Value::Array(command.map(Value::String).collect()));
            if !env_pairs.is_empty() {
                spec.insert("env".to_string(), pairs_object(env_pairs));
            }
            if persistent {
                spec.insert("persistent".to_string(), Value::Bool(true));
            }
        }
    }
    let mut servers = raw.clone();
    servers.insert(name.to_string(), Value::Object(spec.clone()));
    save(home, settings, Value::Object(servers))?;
    println!(
        "Added {name}: {}\nNew sessions are told about it; `freehand mcp tools {name}` checks that it answers.",
        describe(&Value::Object(spec))
    );
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp remove` (`cli.cmd_gc.remove`)

fn remove(home: &Path, settings: &mut Map<String, Value>, raw: &Map<String, Value>, name: &str) -> Result<i32, String> {
    if !raw.contains_key(name) {
        eprintln!("No MCP server is called {}.", py_repr(name));
        return Ok(1);
    }
    let kept: Map<String, Value> = raw
        .iter()
        .filter(|(known, _)| known.as_str() != name)
        .map(|(known, spec)| (known.clone(), spec.clone()))
        .collect();
    save(home, settings, Value::Object(kept))?;
    // `cli.cmd_mcp`: the token goes with the server it was made for.
    crate::mcp_oauth::forget(home, name);
    println!("Removed {name}.");
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp login` (`cli.cmd_mcp`)

/// `cli.cmd_mcp`'s `login` action (`mcp_oauth.login`, 0.2.0): the browser sign-in, then one line saying whether the
/// token renews itself.
fn login(
    home: &Path,
    known: &Map<String, Value>,
    name: &str,
    no_browser: bool,
    port: u16,
    timeout: f64,
) -> Result<i32, String> {
    let Some(spec) = known.get(name) else {
        eprintln!("{}", unknown_server(name, known));
        return Ok(2);
    };
    // Only a server reached over HTTP with no `_acp_socket` can ask for a sign-in; an ACP session server's address
    // is the client's own.
    let url = spec.get("url").map(py_str).filter(|url| !url.is_empty());
    if url.is_none() || spec.get("_acp_socket").is_some_and(|value| truthy(Some(value))) {
        eprintln!("{name} is not reached over HTTP, so there is nothing to sign in to.");
        return Ok(2);
    }
    // A header of the person's own is used instead of a sign-in, so a sign-in would never be read.
    let has_authorization = spec
        .get("headers")
        .and_then(Value::as_object)
        .map(|headers| headers.keys().any(|key| key.eq_ignore_ascii_case("authorization")))
        .unwrap_or(false);
    if has_authorization {
        eprintln!("{name} has an Authorization header in config.json, which is used instead of a sign-in.");
        return Ok(2);
    }
    let say = |text: &str| println!("{text}");
    let done = crate::mcp_oauth::login(
        home,
        name,
        spec,
        &crate::mcp_oauth::LoginOptions {
            open_browser: !no_browser,
            port,
            timeout,
            say: &say,
            header: None,
        },
    );
    match done {
        Ok(done) => {
            let left = if done.refreshable {
                "; it is renewed by itself"
            } else {
                "; sign in again when it stops working"
            };
            println!("Signed in to {name}{left}.\n`freehand mcp tools {name}` checks that it answers.");
            Ok(0)
        }
        Err(error) => {
            eprintln!("{name}: {}", error.message());
            Ok(1)
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp tools` (`cli.cmd_gc.remove`)

fn tools(
    home: &Path,
    known: &Map<String, Value>,
    name: &str,
    tool: Option<&str>,
    json: bool,
    timeout: f64,
) -> Result<i32, String> {
    let Some(spec) = known.get(name) else {
        eprintln!("{}", unknown_server(name, known));
        return Ok(2);
    };
    let mut found = if truthy(spec.get("persistent")) && spec.get("url").is_none() {
        match persistent_request(home, name, spec, serde_json::json!({"method": "tools"}), timeout) {
            Ok(Value::Array(found)) => found,
            Ok(_) => Vec::new(),
            Err(error) => {
                eprintln!("{name}: {error}");
                return Ok(1);
            }
        }
    } else {
        let server = server(name, spec, timeout);
        match engine::list_tools(&server) {
            Ok(found) => found,
            Err(error) => {
                eprintln!("{name}: {error}");
                return Ok(1);
            }
        }
    };
    // Prints in name order so a script's diff is stable from run to run; the server's own order is incidental.
    found.sort_by(|left, right| tool_name(left).cmp(tool_name(right)));
    if json {
        print!("{}", py_json(&Value::Array(found)) + "\n");
        return Ok(0);
    }
    match tool {
        Some(wanted) => {
            let Some(selected) = found.iter().find(|item| tool_name(item) == wanted) else {
                let names: Vec<&str> = found.iter().map(tool_name).collect();
                eprintln!("{name} has no tool {}; it has: {}.", py_repr(wanted), names.join(", "));
                return Ok(1);
            };
            let description = selected.get("description").map(py_str).unwrap_or_default();
            let schema = selected
                .get("inputSchema")
                .cloned()
                .unwrap_or(Value::Object(Map::new()));
            println!(
                "{}\n{}\n\nInput schema:\n{}",
                tool_name(selected),
                description.trim(),
                py_json(&schema)
            );
        }
        None => {
            for item in &found {
                let description = item.get("description").map(py_str).unwrap_or_default();
                let first = description.trim().lines().next().unwrap_or("");
                println!("{}  {}", tool_name(item), first.chars().take(160).collect::<String>());
            }
            if found.is_empty() {
                println!("{name} offers no tools.");
            }
        }
    }
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp call` (`cli.reasoning_round_trip.call`)

fn call(
    home: &Path,
    known: &Map<String, Value>,
    name: &str,
    tool: &str,
    arguments: &str,
    timeout: f64,
) -> Result<i32, String> {
    let Some(spec) = known.get(name) else {
        eprintln!("{}", unknown_server(name, known));
        return Ok(2);
    };
    let text = if arguments == "-" {
        let mut text = String::new();
        if let Err(error) = std::io::stdin().read_to_string(&mut text) {
            eprintln!("The arguments are not valid JSON ({error}).");
            return Ok(2);
        }
        text
    } else {
        arguments.to_string()
    };
    let text = if text.is_empty() { "{}".to_string() } else { text };
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("The arguments are not valid JSON ({error}).");
            return Ok(2);
        }
    };
    let Value::Object(arguments) = parsed else {
        eprintln!("The arguments must be a JSON object, e.g. '{{\"path\": \"README.md\"}}'.");
        return Ok(2);
    };
    if truthy(spec.get("persistent")) && spec.get("url").is_none() {
        let request = serde_json::json!({"method": "call", "tool": tool, "arguments": Value::Object(arguments)});
        return match persistent_request(home, name, spec, request, timeout) {
            Ok(result) => {
                println!("{}", result_text(&result));
                Ok(if truthy(result.get("isError")) { 1 } else { 0 })
            }
            Err(error) => {
                eprintln!("{name}: {error}");
                Ok(1)
            }
        };
    }
    let server = server(name, spec, timeout);
    let mut client = match Client::open(&server) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("{name}: {error}");
            return Ok(1);
        }
    };
    let result = client
        .initialize()
        .and_then(|_| client.call_tool(tool, Value::Object(arguments)));
    client.close();
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{name}: {error}");
            return Ok(1);
        }
    };
    println!("{}", result_text(&result));
    Ok(if truthy(result.get("isError")) { 1 } else { 0 })
}

// ----------------------------------------------------------------------------------------------------------------------
// `mcp.py` helpers

/// `mcp.servers`: only entries that are objects and say how to start the server.
/// The ACP client's private servers for this session, from `FREEHAND_SESSION/.state/acp-mcp.json`.
fn session_servers() -> Map<String, Value> {
    let Some(dir) = std::env::var_os("FREEHAND_SESSION").filter(|value| !value.is_empty()) else {
        return Map::new();
    };
    let path = Path::new(&dir).join(".state").join("acp-mcp.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Map::new();
    };
    data.get("servers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// `mcp.servers` (`mcp.py:...`): the settings entries that say how to start, in their file order.
pub(crate) fn servers(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut known = Map::new();
    let Some(found) = settings.get("mcp_servers").and_then(Value::as_object) else {
        return known;
    };
    for (name, spec) in found {
        let Some(object) = spec.as_object() else {
            continue;
        };
        if truthy(object.get("command")) || truthy(object.get("url")) {
            known.insert(name.clone(), spec.clone());
        }
    }
    known
}

/// `mcp.describe`: the url, or the command followed by its arguments.
fn describe(spec: &Value) -> String {
    if let Some(url) = spec.get("url").filter(|url| truthy(Some(url))) {
        return py_str(url);
    }
    let mut parts = vec![spec.get("command").map(py_str).unwrap_or_default()];
    if let Some(args) = spec.get("args").and_then(Value::as_array) {
        parts.extend(args.iter().map(py_str));
    }
    parts.join(" ")
}

/// `mcp.result_text`: text parts as they are, anything else by what it is or where it went.
pub fn result_text(result: &Value) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in result.get("content").and_then(Value::as_array).into_iter().flatten() {
        let Some(part) = part.as_object() else { continue };
        match part.get("type").and_then(Value::as_str) {
            Some("text") => out.push(part.get("text").map(py_str).unwrap_or_default()),
            Some(kind @ ("image" | "audio")) if truthy(part.get("data")) => {
                let mime = part
                    .get("mimeType")
                    .map(py_str)
                    .filter(|mime| !mime.is_empty())
                    .unwrap_or_else(|| "application/octet-stream".to_string());
                let subtype = mime.split_once('/').map(|(_, sub)| sub).unwrap_or(&mime);
                let raw_ext = subtype
                    .split_once('+')
                    .map(|(head, _)| head)
                    .unwrap_or(subtype)
                    .split_once(';')
                    .map(|(head, _)| head)
                    .unwrap_or(subtype)
                    .trim()
                    .to_lowercase();
                let ext = if safe_extension(&raw_ext) {
                    raw_ext
                } else {
                    "bin".to_string()
                };
                let folder = scratch_dir();
                let path = folder.join(format!("{kind}-{}.{ext}", out.len() + 1));
                let data = part.get("data").map(py_str).unwrap_or_default();
                match decode_base64(&data).map(|bytes| std::fs::write(&path, bytes)) {
                    Some(Ok(())) => out.push(format!("[{kind} ({mime}) saved to {}]", path.display())),
                    Some(Err(error)) => out.push(format!("[{kind} ({mime}) could not be saved: {error}]")),
                    None => out.push(format!(
                        "[{kind} ({mime}) could not be saved: the payload is not valid base64]"
                    )),
                }
            }
            Some("resource") => match part.get("resource").filter(|resource| resource.is_object()) {
                Some(resource) => match resource.get("text") {
                    Some(text) if !text.is_null() => out.push(py_str(text)),
                    _ => out.push(format!(
                        "[resource {}]",
                        py_str(resource.get("uri").unwrap_or(&Value::Null))
                    )),
                },
                None => out.push(freehand_providers::jsonpy::dumps(&Value::Object(part.clone()))),
            },
            Some("resource_link") => out.push(format!(
                "[resource {}]",
                py_str(part.get("uri").unwrap_or(&Value::Null))
            )),
            _ => out.push(freehand_providers::jsonpy::dumps(&Value::Object(part.clone()))),
        }
    }
    if out.is_empty() {
        if let Some(structured) = result.get("structuredContent").filter(|value| !value.is_null()) {
            out.push(py_json(structured));
        }
    }
    out.join("\n")
}

/// `mcp.open_client`: a fresh client for this call (a persistent server goes through
/// [`persistent_request`], which starts or reaches the loopback daemon).
fn server(name: &str, spec: &Value, timeout: f64) -> Server {
    let mut built = Server {
        name: name.to_string(),
        ..Server::default()
    };
    if let Some(url) = spec.get("url").and_then(Value::as_str).filter(|url| !url.is_empty()) {
        built.url = Some(url.to_string());
    }
    if let Some(command) = spec
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty())
    {
        let mut argv = vec![command.to_string()];
        if let Some(args) = spec.get("args").and_then(Value::as_array) {
            argv.extend(args.iter().map(py_str));
        }
        built.command = Some(argv);
    }
    built.env = string_map(spec.get("env"));
    built.headers = string_map(spec.get("headers"));
    built.literal = spec.get("_literal").is_some_and(|value| match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    });
    let seconds = if timeout.is_finite() {
        timeout.max(0.0)
    } else {
        DEFAULT_TIMEOUT_S
    };
    built.timeout = Some(Duration::from_secs_f64(seconds));
    built
}

fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|pairs| pairs.iter().map(|(key, value)| (key.clone(), py_str(value))).collect())
        .unwrap_or_default()
}

fn pairs_object(pairs: Vec<(String, String)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect(),
    )
}

/// `No MCP server is called {name!r}` plus what is set up instead (`cli.run_interactive`).
fn unknown_server(name: &str, known: &Map<String, Value>) -> String {
    if known.is_empty() {
        format!(
            "No MCP server is called {}; none is set up (`freehand mcp add`).",
            py_repr(name)
        )
    } else {
        let names: Vec<&str> = known.keys().map(String::as_str).collect();
        format!(
            "No MCP server is called {}; there are: {}.",
            py_repr(name),
            names.join(", ")
        )
    }
}

/// `session.save_setting`: one key, the active profile kept in step, the file written whole.
fn save(home: &Path, settings: &mut Map<String, Value>, servers: Value) -> Result<(), String> {
    // Under config.lock (F37): apply the change to the current file so a concurrent save of another key is kept.
    let saved = freehand_session::settings::update_settings_under(home, |current| {
        current.insert("mcp_servers".to_string(), servers.clone());
        sync_connection(current);
    })
    .map_err(|error| format!("could not write the settings ({error})"))?;
    *settings = saved;
    Ok(())
}

/// `session.sync_connection`: the active profile's `config` mirrors the connection keys.
fn sync_connection(settings: &mut Map<String, Value>) {
    let Some(cid) = settings
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let config: Map<String, Value> = CONNECTION_SETTINGS
        .iter()
        .filter_map(|key| settings.get(*key).map(|value| (key.to_string(), value.clone())))
        .collect();
    let Some(profile) = settings
        .get_mut("connections")
        .and_then(Value::as_object_mut)
        .and_then(|profiles| profiles.get_mut(&cid))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    profile.insert("config".to_string(), Value::Object(config));
}

/// `json.dumps(value, ensure_ascii=False, indent=1)` without the newline the state files add.
fn py_json(value: &Value) -> String {
    let text = freehand_agent::transcript::py_dumps_indent(value);
    text.strip_suffix('\n').map(str::to_string).unwrap_or(text)
}

fn tool_name(tool: &Value) -> &str {
    tool.get("name").and_then(Value::as_str).unwrap_or("")
}

/// `re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", name)`.
fn valid_server_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

/// `_SAFE_EXT` (`mcp._SAFE_EXT`): only a short, lowercase, alphanumeric extension names the saved file.
fn safe_extension(ext: &str) -> bool {
    !ext.is_empty() && ext.len() <= 10 && ext.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
}

/// `tempfile.mkdtemp(prefix="freehand-mcp-")`: a fresh folder per call, never the same path twice.
fn scratch_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    let folder = std::env::temp_dir().join(format!("freehand-mcp-{}-{stamp}", std::process::id()));
    let _ = std::fs::create_dir_all(&folder);
    folder
}

/// `base64.b64decode` for the standard alphabet, ignoring whitespace. Written out rather than pulled in so this
/// crate keeps its dependency list (the decoder is only used for a tool result that carries an image).
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    // Strict enough not to silently truncate (X C12): whitespace is ignored, but the length must be a multiple of 4
    // and '=' may appear only as up to two trailing padding characters.
    let compact: Vec<u8> = text
        .bytes()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .collect();
    if compact.is_empty() || !compact.len().is_multiple_of(4) {
        return None;
    }
    let padding = compact.iter().rev().take_while(|&&byte| byte == b'=').count();
    if padding > 2 || compact[..compact.len() - padding].contains(&b'=') {
        return None;
    }
    let mut out = Vec::with_capacity(compact.len() / 4 * 3);
    let mut bits: u32 = 0;
    let mut held = 0u32;
    for &byte in &compact[..compact.len() - padding] {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    Some(out)
}

/// `mcp._socket_path`-equivalent state for the loopback daemon: one JSON file per server/spec.
fn persistent_state(home: &Path, name: &str, spec: &Value) -> PathBuf {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    hasher.update(spec.to_string().as_bytes());
    let digest = hasher.finalize();
    let key: String = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    home.join("mcp").join(format!("{key}.json"))
}

/// One request over the daemon's loopback socket (`mcp.PersistentClient.request`).
fn persistent_request(home: &Path, name: &str, spec: &Value, request: Value, timeout: f64) -> Result<Value, String> {
    use std::io::{BufRead, BufReader, Write};
    let state = persistent_state(home, name, spec);
    let read_state = |path: &Path| -> Result<(u16, String), String> {
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        let value: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        let port = value.get("port").and_then(Value::as_u64).ok_or("no port")? as u16;
        let token = value
            .get("token")
            .and_then(Value::as_str)
            .ok_or("no token")?
            .to_string();
        Ok((port, token))
    };
    let spawn_daemon = || -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut command = freehand_core::win::command(exe);
        command
            .args(["mcp", "_daemon", name])
            .env("FREEHAND_HOME", home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // The daemon outlives this call. Our stdout/stderr arrived marked inheritable, and `Command` passes every
            // inheritable handle on, so without this a parent capturing our output would wait for the daemon to exit.
            crate::web::clear_std_handle_inheritance();
            command.creation_flags(crate::web::WINDOWS_DETACHED);
        }
        command.spawn().map_err(|error| error.to_string())?;
        Ok(())
    };

    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut spawned = false;
    loop {
        if let Ok((port, token)) = read_state(&state) {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Ok(mut stream) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs_f64(timeout.max(1.0) + 2.0)))
                        .map_err(|error| error.to_string())?;
                    let mut body = request;
                    if let Some(object) = body.as_object_mut() {
                        object.insert("token".into(), Value::String(token));
                    }
                    stream
                        .write_all(
                            format!(
                                "{body}
"
                            )
                            .as_bytes(),
                        )
                        .map_err(|error| error.to_string())?;
                    stream.flush().map_err(|error| error.to_string())?;
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).map_err(|error| error.to_string())?;
                    let reply: Value = serde_json::from_str(&line)
                        .map_err(|_| "the persistent MCP proxy returned an invalid reply".to_string())?;
                    return match reply.get("error") {
                        Some(error) => Err(error.as_str().unwrap_or("the persistent MCP proxy failed").to_string()),
                        None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
                    };
                }
                Err(_) => {
                    // The daemon exited (or was killed) leaving its state file behind: drop it and start a new one.
                    let _ = std::fs::remove_file(&state);
                }
            }
        }
        if !spawned {
            spawn_daemon()?;
            spawned = true;
        }
        if std::time::Instant::now() >= deadline {
            return Err("the persistent server did not start in time".to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests;
