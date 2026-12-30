//! M4 acceptance for the diagnostic commands: `models`, `doctor`, `check`, `gc`, `stats`.
//!
//! Every test drives the real binary against its own `$FREEHAND_HOME` and its own `HOME`, so nothing here reads or
//! writes the developer's `~/.freehand`, `~/.codex` or `~/.claude`. Tests never reach a model API: these commands are
//! offline by design (that is what makes them diagnostics).

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

mod common;

use common::*;

// ----------------------------------------------------------------------------------------------------------------------
// The sandbox: one Freehand home, one user home, one working directory, one binary

struct Sandbox {
    base: PathBuf,
    home: PathBuf,
    user: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("freehand-m4-diag-{name}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let user = base.join("user");
        let work = base.join("work");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&work).unwrap();
        Sandbox { base, home, user, work }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            // Copilot is optional and may be installed on this machine: pin a missing interpreter and hide an
            // installed Copilot CLI so every CLI test sees the "not installed" state.
            .env("FREEHAND_COPILOT_PYTHON", self.base.join("no-such-python.exe"))
            .env_remove("COPILOT_CLI_PATH")
            .env_remove("FREEHAND_COPILOT_BIN")
            // `stats` reads Codex and Claude Code logs from `Path.home()`.
            .env("HOME", &self.user)
            .env("USERPROFILE", &self.user)
            .current_dir(&self.work);
        for name in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "FREEHAND_API_KEY",
            // The Copilot probe reads these; without them the runtime is honestly "not installed" on every machine.
            "FREEHAND_COPILOT_PYTHON",
            "COPILOT_GITHUB_TOKEN",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "VISUAL",
            "EDITOR",
        ] {
            command.env_remove(name);
        }
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("the freehand binary runs")
    }

    fn write(&self, path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    fn write_json(&self, path: &Path, value: &serde_json::Value) {
        self.write(path, &serde_json::to_string(value).unwrap());
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn lines(output: &Output) -> Vec<String> {
    stdout(output).lines().map(str::to_string).collect()
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("the process exited normally")
}

// ----------------------------------------------------------------------------------------------------------------------
// A local catalogue server, so `--sync` is tested without reaching models.dev

struct FakeCatalog {
    port: u16,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeCatalog {
    fn start(status: u16, body: String) -> FakeCatalog {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let port = listener.local_addr().expect("local addr").port();
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let counter = Arc::clone(&requests);
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                serve(stream, status, &body);
            }
        });
        FakeCatalog {
            port,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/api.json", self.port)
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

fn serve(mut stream: TcpStream, status: u16, body: &str) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            if status == 200 { "OK" } else { "Error" },
            body.len()
        )
        .as_bytes(),
    );
    let _ = stream.flush();
}

impl Drop for FakeCatalog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A scripted Chat Completions service for `check`: `GET /models` lists two models; `POST` is answered with SSE —
// a `bash` tool call on the first turn, the final reply once the request carries a tool result. Never a real API.

struct ScriptedChat {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ScriptedChat {
    fn start() -> ScriptedChat {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let port = listener.local_addr().expect("local addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                let _ = serve_chat(stream);
            }
        });
        ScriptedChat {
            port,
            stop,
            thread: Some(thread),
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for ScriptedChat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Read one HTTP/1.1 request: the head up to the blank line and exactly `Content-Length` body bytes.
fn read_full_request(stream: &mut TcpStream) -> std::io::Result<(String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok((String::from_utf8_lossy(&buffer).into_owned(), Vec::new()));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Ok((head, body))
}

fn serve_chat(mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let (head, body) = read_full_request(&mut stream)?;
    let request_line = head.lines().next().unwrap_or("").to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").split('?').next().unwrap_or("");
    let (status, content_type, reply) = if method == "GET" && path == "/models" {
        (
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"alpha-1"},{"id":"beta-2"}]}"#.to_string(),
        )
    } else if method == "POST" {
        let request_text = String::from_utf8_lossy(&body);
        let final_turn = request_text.contains("\"tool_call_id\"") || request_text.contains("\"role\":\"tool\"");
        let reply = if final_turn {
            concat!(
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"The check passed.\"}}]}\n\n",
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],",
                "\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3,\"total_tokens\":15}}\n\n"
            )
            .to_string()
        } else {
            concat!(
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_check\",",
                "\"type\":\"function\",\"function\":{\"name\":\"bash\",",
                "\"arguments\":\"{\\\"command\\\":\\\"echo freehand-check && cat check_token.txt\\\"}\"}}]}}]}\n\n",
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n"
            )
            .to_string()
        };
        ("200 OK", "text/event-stream", reply)
    } else {
        ("404 Not Found", "application/json", "{}".to_string())
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.write_all(reply.as_bytes())?;
    stream.flush()
}

/// The fixture `freehand-workbench` and `freehand-server` compare against: a real `models.dev` response cut to
/// three providers.
fn catalog_fixture() -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../freehand-workbench/tests/fixtures/models.dev.catalog.json"),
    )
    .expect("catalog fixture")
}

/// Backdate a file's mtime, which is the only clock `gc` reads.
fn age_file(path: &Path, days: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
        .unwrap();
}

/// A session as an earlier run would have left it: `session.json`, counters, and one sent message.
fn make_session(sb: &Sandbox, id: &str) -> PathBuf {
    let dir = sb.home.join("sessions").join(id);
    fs::create_dir_all(dir.join(".state")).unwrap();
    fs::create_dir_all(dir.join("log").join("outputs")).unwrap();
    sb.write_json(
        &dir.join("session.json"),
        &json!({"id": id, "cwd": sb.work.to_string_lossy(), "created": "2026-01-01T00:00:00+0800"}),
    );
    sb.write_json(&dir.join(".state").join("meta.json"), &json!({"turn": 1}));
    sb.write_json(&dir.join("messages.json"), &json!([{"time": 1_700_000_000.0}]));
    dir
}

// ----------------------------------------------------------------------------------------------------------------------
// `models`

/// `models` asks the provider's `GET {api_base}/models` with the session's credential and prints `slug` or
/// `slug  (name)` per model (`cli.cmd_models`). A local server stands in for the provider.
#[test]
fn models_lists_the_provider_models() {
    let sb = Sandbox::new("models-live");
    let server = FakeCatalog::start(
        200,
        r#"{"data":[{"id":"alpha-1"},{"id":"beta-2","name":"Beta Two"}]}"#.to_string(),
    );
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({
            "provider": "openai-chat",
            "api_base": format!("http://127.0.0.1:{}", server.port),
            "api_key_env": "FREEHAND_TEST_MODELS_KEY",
        }),
    );

    let output = sb
        .command()
        .env("FREEHAND_TEST_MODELS_KEY", "test-key")
        .arg("models")
        .output()
        .expect("the freehand binary runs");

    assert_eq!(code(&output), 0, "{}", stderr(&output));
    // `auth.list_models`' `{"data": [{"id": ...}]}` branch names every model by its id, so no
    // parenthesised display name is printed here.
    assert_eq!(stdout(&output), "alpha-1\nbeta-2\n");
    assert_eq!(server.requests(), 1);
}

/// A provider whose model list cannot be fetched prints `connections.discovery_error`'s sentence on stderr and exits
/// 1 (`cli.cmd_models`); an unknown `--provider` is argparse's usage error with exit 2.
#[test]
fn models_reports_a_failed_list_and_refuses_an_unknown_provider() {
    let sb = Sandbox::new("models-filter");
    let server = FakeCatalog::start(401, "{}".to_string());
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({
            "provider": "openai-chat",
            "api_base": format!("http://127.0.0.1:{}", server.port),
            "api_key_env": "FREEHAND_TEST_MODELS_KEY",
        }),
    );
    let output = sb
        .command()
        .env("FREEHAND_TEST_MODELS_KEY", "test-key")
        .arg("models")
        .output()
        .expect("the freehand binary runs");
    assert_eq!(code(&output), 1);
    assert_eq!(
        stderr(&output),
        "Authentication failed (HTTP 401). Check the API key or sign in again.\n"
    );

    let unknown = sb.run(&["models", "--provider", "nope"]);
    assert_eq!(code(&unknown), 2);
    assert!(
        stderr(&unknown).contains(
            "argument --provider: invalid choice: 'nope' (choose from openai-responses, openai-chat, anthropic, copilot)"
        ),
        "{}",
        stderr(&unknown)
    );
}

/// #912/#913: the Anthropic SDK falls back to ANTHROPIC_API_KEY or ANTHROPIC_AUTH_TOKEN on its own, so an address
/// that names no key of its own would send the environment's key to it. `cli.cmd_models` refuses instead, and says
/// which variable to set (or that config.json has to name one).
#[test]
fn models_refuses_an_anthropic_address_with_no_key_of_its_own() {
    let sb = Sandbox::new("models-anthropic-key");
    // A gateway address with a named variable that holds nothing: the answer names the variable.
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({
            "provider": "anthropic",
            "api_base": "https://gateway.example/v1",
            "api_key_env": "FREEHAND_TEST_ANTHROPIC_KEY",
        }),
    );
    let output = sb.run(&["models"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert_eq!(stderr(&output), "Set FREEHAND_TEST_ANTHROPIC_KEY.\n");
    assert_eq!(stdout(&output), "", "no request was made");

    // The same address with no variable named at all: config.json has to name one.
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({"provider": "anthropic", "api_base": "https://gateway.example/v1"}),
    );
    let output = sb.run(&["models"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert_eq!(
        stderr(&output),
        "Name the variable that holds the key for this address (\"api_key_env\" in config.json).\n"
    );

    // The provider's own address is a different sentence: there the key has one obvious variable
    // (`session.credentials_problem`), and the guard above never runs.
    sb.write_json(&sb.home.join("config.json"), &json!({"provider": "anthropic"}));
    let output = sb.run(&["models"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert!(stderr(&output).contains("ANTHROPIC_API_KEY"), "{}", stderr(&output));
}

/// Without the optional Python SDK every Copilot command degrades with upstream's one install sentence
/// (`copilot.INSTALL`): `models` and `check` cannot list or run, `login`/`logout` fail, and `status` has no
/// Copilot line. Nothing here fakes a sign-in: the runtime really is absent on a machine that did not install it.
#[test]
fn copilot_commands_degrade_to_the_install_sentence_without_the_runtime() {
    const INSTALL: &str = "Install Copilot support with Python 3.11+: uv tool install --python 3.12 \
                           \"freehand-ai[copilot]\".";
    let sb = Sandbox::new("copilot-missing");

    let models = sb.run(&["models", "--provider", "copilot"]);
    assert_eq!(code(&models), 1, "cli.cmd_models");
    assert_eq!(stdout(&models), "");
    assert_eq!(stderr(&models), format!("Could not list Copilot models: {INSTALL}\n"));

    let check = sb.run(&["check", "--provider", "copilot"]);
    assert_eq!(
        code(&check),
        1,
        "session.credentials_problem refuses before any request"
    );
    assert_eq!(stderr(&check), format!("{INSTALL}\n"));
    assert_eq!(stdout(&check), "");

    let login = sb.run(&["login", "copilot", "--allow-plaintext"]);
    assert_eq!(code(&login), 1, "cli.login_copilot");
    assert_eq!(
        stdout(&login),
        "Starting the official Copilot runtime (first use may download it).\n"
    );
    assert_eq!(stderr(&login), format!("Copilot sign-in failed: {INSTALL}\n"));

    let logout = sb.run(&["logout", "copilot"]);
    assert_eq!(code(&logout), 1, "cli.cmd_login");
    assert_eq!(stderr(&logout), format!("Copilot sign-out failed: {INSTALL}\n"));

    let status = sb.run(&["status"]);
    assert_eq!(code(&status), 1, "only a Copilot sign-in would make this 0");
    assert!(
        !stdout(&status).contains("GitHub Copilot"),
        "cli.cmd_status prints the line only when `ready()` is true: {}",
        stdout(&status)
    );
}

/// `--sync` fetches the catalogue into `models.json` and prints upstream's sentence (`cli.login_copilot`). The URL
/// comes from `config.json`'s `model_catalog_url`, pointed here at a local server.
#[test]
fn models_sync_fetches_the_catalogue_and_reports_the_count() {
    let sb = Sandbox::new("models-sync");
    let server = FakeCatalog::start(200, catalog_fixture());
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({ "model_catalog_url": server.url() }),
    );

    let output = sb.run(&["models", "--sync"]);

    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.starts_with("Synced 16 model entries into "),
        "upstream's sentence: {text}"
    );
    assert!(text.contains("models.json."), "{text}");
    assert!(text.ends_with('\n'), "{text}");
    assert_eq!(stderr(&output), "", "a successful sync says nothing on stderr");
    assert_eq!(server.requests(), 1);

    let cache = fs::read_to_string(sb.home.join("models.json")).expect("models.json written");
    let parsed: serde_json::Value = serde_json::from_str(&cache).expect("valid JSON");
    assert!(parsed["models"]["gpt-5"].is_object(), "{cache}");
    assert!(parsed["catalog_synced"].is_number(), "{cache}");
}

#[test]
fn models_sync_reports_a_failed_fetch_and_exits_one() {
    let sb = Sandbox::new("models-sync-fail");
    let server = FakeCatalog::start(500, "{}".to_string());
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({ "model_catalog_url": server.url() }),
    );

    let output = sb.run(&["models", "--sync"]);

    assert_eq!(code(&output), 1, "upstream returns 1 on a sync error");
    assert!(
        stderr(&output).starts_with("Could not sync model catalog: "),
        "{}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "", "the price table is not printed instead");
    assert!(!sb.home.join("models.json").exists(), "a failed sync writes nothing");
}

/// An empty `model_catalog_url` is upstream's "sync disabled" branch: no request, and the documented sentence.
#[test]
fn models_sync_with_the_setting_disabled_says_so() {
    let sb = Sandbox::new("models-sync-disabled");
    let server = FakeCatalog::start(200, catalog_fixture());
    sb.write_json(&sb.home.join("config.json"), &json!({ "model_catalog_url": "" }));

    let output = sb.run(&["models", "--sync"]);

    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "Catalog sync is disabled (`model_catalog_url` is empty/null) or returned no entries.\n"
    );
    assert_eq!(server.requests(), 0, "a disabled sync never reaches the network");
}

/// `models` with a Vertex service as the default: `ui.Interactive.models` answers with the sign-in problem, or — once the
/// sign-in is there — the guidance to type a model ID. No unauthenticated list request is ever sent.
#[test]
fn models_with_a_vertex_default_reports_the_google_sign_in_or_a_model_id() {
    let sb = Sandbox::new("models-vertex");
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({
            "provider": "openai-chat",
            "auth": "google",
            "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
            "model": "google/gemini-4-neon",
            "model_catalog_url": "",
        }),
    );
    let missing = sb.base.join("gcloud").join("missing.json");
    let mut command = sb.command();
    let output = command
        .env("GOOGLE_APPLICATION_CREDENTIALS", &missing)
        .args(["models"])
        .output()
        .expect("the freehand binary runs");
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert_eq!(
        stderr(&output),
        format!(
            "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.\n",
            missing.display()
        )
    );
    assert_eq!(stdout(&output), "", "no model list is invented");

    // A real ADC file: the sign-in probes clean, and the command says how to name a model by hand.
    let adc = sb.base.join("gcloud").join("application_default_credentials.json");
    sb.write_json(
        &adc,
        &json!({
            "type": "authorized_user",
            "client_id": "cid.apps.googleusercontent.com",
            "client_secret": "secret",
            "refresh_token": "refresh-token",
        }),
    );
    let output = sb
        .command()
        .env("GOOGLE_APPLICATION_CREDENTIALS", &adc)
        .args(["models"])
        .output()
        .expect("the freehand binary runs");
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert_eq!(
        stderr(&output),
        "Vertex AI does not list its models here; enter a model ID, like google/gemini-4-neon or \
         claude-opus-5-5.\n"
    );
}

/// `check` with a Vertex default stops at the credential check with `auth.google_problem()`'s sentence, before any
/// request (the live run would need a real sign-in, so an absent one must not be faked).
#[test]
fn check_with_a_vertex_default_reports_the_google_problem_before_running() {
    let sb = Sandbox::new("check-vertex");
    sb.write_json(
        &sb.home.join("config.json"),
        &json!({
            "provider": "anthropic",
            "auth": "google",
            "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global",
            "model": "claude-opus-5-5",
        }),
    );
    let missing = sb.base.join("gcloud").join("missing.json");
    let output = sb
        .command()
        .env("GOOGLE_APPLICATION_CREDENTIALS", &missing)
        .args(["check"])
        .output()
        .expect("the freehand binary runs");
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert_eq!(
        stderr(&output),
        format!(
            "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.\n",
            missing.display()
        )
    );
    assert_eq!(stdout(&output), "", "nothing is checked without a sign-in");
}

// ----------------------------------------------------------------------------------------------------------------------
// `doctor`

/// A green environment: bash on PATH, a key in the environment, nothing stored. Git is a `!` (warning), not a `✗`.
#[test]
fn doctor_is_green_without_git_and_exits_zero() {
    let sb = Sandbox::new("doctor-green");
    let bin = sb.base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("bash"), "").unwrap();

    let output = sb
        .command()
        .arg("doctor")
        .env("PATH", &bin)
        .env("OPENAI_API_KEY", "not-a-real-key")
        .output()
        .unwrap();
    assert_eq!(code(&output), 0, "{}", stdout(&output));
    let text = stdout(&output);
    let version = freehand_core::PRODUCT_VERSION;
    assert!(text.starts_with(&format!("Freehand {version} doctor (")), "{text}");
    // The runtime tag has to name a version; an empty one was a real bug (upstream prints `Python 3.13.9`).
    assert!(
        text.lines().next().unwrap_or("").ends_with(&format!("Rust {version})")),
        "the first line must carry the build's version: {text}"
    );
    assert!(text.contains("! git"), "{text}");
    assert!(text.contains("✓ shell"), "{text}");
    assert!(text.contains("✓ credentials"), "{text}");
    assert!(text.contains("✓ proxy"), "{text}");
    assert!(text.contains("✓ disk"), "{text}");
    assert!(text.contains("0 B (empty)"), "{text}");
    assert!(!text.contains('✗'), "{text}");
    assert_eq!(lines(&output).len(), 7, "first line plus six rows");
}

/// No bash and no sh is the one environment failure `doctor` reports without trying an API. On Windows the shell is
/// Git Bash, which `osutil.find_bash` looks for by itself, so an empty `PATH` is not "no shell" there (0.2.0).
#[cfg(not(windows))]
#[test]
fn doctor_without_bash_fails_with_a_cross_and_exit_one() {
    let sb = Sandbox::new("doctor-no-shell");
    let bin = sb.base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let output = sb.command().arg("doctor").env("PATH", &bin).output().unwrap();
    assert_eq!(code(&output), 1);
    let text = stdout(&output);
    assert!(text.contains("✗ shell"), "{text}");
    assert!(text.contains("neither bash nor sh found on PATH"), "{text}");
}

/// `cli.cmd_doctor` on Windows: the shell row names the Git Bash the model's commands run in (found through
/// `osutil.find_bash`, not through `PATH`), and when there is none it says what to install — `osutil.NO_BASH`.
#[cfg(windows)]
#[test]
fn doctor_finds_git_bash_without_path_or_says_what_to_install() {
    let sb = Sandbox::new("doctor-windows-shell");
    let bin = sb.base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let output = sb
        .command()
        .arg("doctor")
        .env("PATH", &bin)
        .env("OPENAI_API_KEY", "not-a-real-key")
        .output()
        .unwrap();
    let text = stdout(&output);
    assert!(text.contains("shell"), "{text}");
    if text.contains("✓ shell") {
        assert!(
            text.to_lowercase().contains("bash"),
            "the row names the shell it found: {text}"
        );
    } else {
        assert!(
            text.contains("no bash was found. Install Git for Windows (https://gitforwindows.org)"),
            "{text}"
        );
        assert_eq!(code(&output), 1);
    }
}

/// `cli.cmd_doctor`: Unix mode bits do not describe Windows access lists, so there is no `auth.json` row there. The
/// credentials row is what fails this run (the sandbox has no key).
#[cfg(windows)]
#[test]
fn doctor_has_no_unix_mode_row_on_windows() {
    let sb = Sandbox::new("doctor-open-auth");
    fs::write(sb.home.join("auth.json"), "{}").unwrap();
    let output = sb.run(&["doctor"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    let text = stdout(&output);
    assert!(
        !text.contains("auth.json"),
        "no Unix mode row for a secrets file on Windows: {text}"
    );
    assert!(text.contains("✗ credentials"), "{text}");
}

/// `cli.cmd_doctor` judges an ordinary writable secrets file too open where mode bits mean something, where Python's
/// `stat.S_IMODE` reports `0o666`. The row is a `✗` and `doctor` exits 1.
#[cfg(unix)]
#[test]
fn doctor_flags_a_world_writable_auth_file() {
    let sb = Sandbox::new("doctor-open-auth");
    fs::write(sb.home.join("auth.json"), "{}").unwrap();
    let output = sb.run(&["doctor"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    let text = stdout(&output);
    assert!(text.contains("✗ auth.json"), "{text}");
    assert!(text.contains("(too open; run `chmod 600 "), "{text}");
}

/// `cli.cmd_doctor`: on Windows the clipboard is read through PowerShell, so that is the tool the row names.
#[cfg(windows)]
#[test]
fn doctor_names_powershell_as_the_windows_clipboard() {
    let sb = Sandbox::new("doctor-clipboard");
    let output = sb.run(&["doctor"]);
    let text = stdout(&output);
    assert!(text.contains("clipboard=powershell"), "{text}");
}

// ----------------------------------------------------------------------------------------------------------------------
// `check`

/// `cli.cmd_check`: `check` without a credential stops before any request, with the runtime's own sentence on
/// stderr and exit 1 — it is a live check, not the offline file validation an earlier build had.
#[test]
fn check_without_a_credential_reports_it_and_exits_one() {
    let sb = Sandbox::new("check-empty");
    let output = sb.run(&["check"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert!(stderr(&output).contains("Not signed in."), "{}", stderr(&output));
    assert!(!stdout(&output).contains("All checks passed."), "{}", stdout(&output));
}

/// `cli._tool_outputs`: a service whose address has an open place (Azure's resource) and no `--api-base` is a usage
/// error with exit 2.
#[test]
fn check_with_an_open_place_and_no_api_base_exits_two() {
    let sb = Sandbox::new("check-azure");
    let output = sb.run(&["check", "azure"]);
    assert_eq!(code(&output), 2);
    assert_eq!(
        stderr(&output),
        "Enter a resource name like my-resource. Pass --api-base with the service's address.\n"
    );
    assert_eq!(stdout(&output), "");
}

/// A provider that can be reached lists its models and runs the tiny tool-then-reply conversation: the report lines
/// and the exit code are upstream's (`cli.reasoning_round_trip.call`). A loopback Chat Completions service answers the list and the
/// two streamed turns, so the whole path — discovery, a scripted `bash` tool call, the second model call and the
/// report — runs for real with no network.
#[test]
fn check_lists_models_and_reports_the_run() {
    let sb = Sandbox::new("check-run");
    let server = ScriptedChat::start();
    let base = server.base();
    let output = sb
        .command()
        .env("FREEHAND_TEST_CHECK_KEY", "test-key")
        .args([
            "check",
            "--provider",
            "openai-chat",
            "--api-base",
            &base,
            "--api-key-env",
            "FREEHAND_TEST_CHECK_KEY",
            "--model",
            "alpha-1",
        ])
        .output()
        .expect("the freehand binary runs");
    let text = stdout(&output);
    assert!(
        text.starts_with(&format!(
            "Freehand {} check: openai-chat at {base}",
            freehand_core::PRODUCT_VERSION
        )),
        "{text}\nstderr: {}",
        stderr(&output)
    );
    assert!(text.contains("  ✓ 2 models listed (sample: alpha-1, beta-2)"), "{text}");
    assert!(
        text.contains("  model for the run: alpha-1 (reasoning effort low)"),
        "{text}"
    );
    assert!(
        text.contains("  ✓ agent run: status done after 2 model calls"),
        "{text}"
    );
    assert!(
        text.contains("  ✓ function tool call (bash) accepted and executed"),
        "{text}"
    );
    assert!(
        text.contains("  ✓ multi-turn tool + status round trip accepted (2 model calls)"),
        "{text}"
    );
    assert!(text.contains("  tokens: input "), "{text}");
    assert!(text.ends_with("All checks passed.\n"), "{text}");
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
}

/// `check --effort` offers three levels, not the global six (`cli.main`): anything else is argparse's usage error.
#[test]
fn check_rejects_an_effort_it_does_not_offer() {
    let sb = Sandbox::new("check-effort");
    let output = sb.run(&["check", "openai", "--effort", "xhigh"]);
    assert_eq!(code(&output), 2);
    assert!(
        stderr(&output).contains("argument --effort: invalid choice: 'xhigh' (choose from low, medium, high)"),
        "{}",
        stderr(&output)
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// `gc`

/// `--dry-run` reports the same lines and frees nothing.
#[test]
fn gc_dry_run_reports_without_deleting() {
    let sb = Sandbox::new("gc-dry");
    let entry = sb.home.join("trash").join("old.txt");
    sb.write(&entry, "hello");
    age_file(&entry, 40);

    let output = sb.run(&["gc", "--dry-run"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(stdout(&output), "  would remove trash/old.txt (5 B)\nWould free 5 B.\n");
    assert!(entry.exists(), "a dry run must not delete");
}

/// A real run removes old trash, orphaned traces, old outputs and rotated logs, and keeps live ones.
#[test]
fn gc_removes_only_what_the_rules_select() {
    let sb = Sandbox::new("gc-real");

    let trash = sb.home.join("trash").join("old.txt");
    sb.write(&trash, "hello");
    age_file(&trash, 40);

    // One orphaned trace and one whose session still exists.
    sb.write(&sb.home.join("trace").join("orphan").join("trace.json"), "{}");
    let live = make_session(&sb, "20260101-000000-live00");
    sb.write(
        &sb.home.join("trace").join("20260101-000000-live00").join("trace.json"),
        "{}",
    );

    // An old session's tool output is reclaimed; a recent session keeps its own.
    let old = make_session(&sb, "20260101-000000-old000");
    sb.write(&old.join("log").join("outputs").join("big.txt"), "old");
    age_file(&old.join(".state").join("meta.json"), 40);
    let live_output = live.join("log").join("outputs").join("keep.txt");
    sb.write(&live_output, "keep");

    sb.write(&sb.home.join("web.log.1"), "rotated");

    let output = sb.run(&["gc"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("  removed trash/old.txt (5 B)"), "{text}");
    assert!(text.contains("  removed trace/orphan (orphaned)"), "{text}");
    assert!(
        text.contains("  removed sessions/20260101-000000-old000/log/outputs"),
        "{text}"
    );
    assert!(text.contains("  removed web.log.1 (7 B)"), "{text}");
    assert!(text.contains("Freed "), "{text}");

    assert!(!trash.exists());
    assert!(!sb.home.join("trace").join("orphan").exists());
    assert!(sb.home.join("trace").join("20260101-000000-live00").exists());
    assert!(!old.join("log").join("outputs").exists());
    assert!(live_output.exists(), "a recent session's outputs stay");
    assert!(!sb.home.join("web.log.1").exists());
}

/// Nothing old: the threshold is stated and the exit code is still 0.
#[test]
fn gc_with_nothing_to_clean_says_so() {
    let sb = Sandbox::new("gc-empty");
    let output = sb.run(&["gc"]);
    assert_eq!(code(&output), 0);
    assert_eq!(stdout(&output), "Nothing to clean (threshold: 30 days).\n");
}

/// `--days` moves the threshold (`cli.cmd_doctor,1266`): the same 40-day-old entry is kept at 100 days and removed at
/// 10, and the sentence states the value that was asked for.
#[test]
fn gc_days_moves_the_threshold() {
    let sb = Sandbox::new("gc-days");
    let entry = sb.home.join("trash").join("old.txt");
    sb.write(&entry, "hello");
    age_file(&entry, 40);

    let kept = sb.run(&["gc", "--dry-run", "--days", "100"]);
    assert_eq!(code(&kept), 0);
    assert_eq!(stdout(&kept), "Nothing to clean (threshold: 100 days).\n");
    assert!(entry.exists());

    let removed = sb.run(&["gc", "--dry-run", "--days", "10"]);
    assert_eq!(code(&removed), 0);
    assert_eq!(
        stdout(&removed),
        "  would remove trash/old.txt (5 B)\nWould free 5 B.\n"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// `stats`

/// An empty period still prints the header, then the sentence, and exits 0.
#[test]
fn stats_with_no_records_prints_the_header_and_nothing_recorded() {
    let sb = Sandbox::new("stats-empty");
    let output = sb.run(&["stats"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let rows = lines(&output);
    assert_eq!(
        rows[0],
        "Token use in the last 7 days (Freehand sessions; Codex and Claude Code from their local logs)"
    );
    assert!(rows[1].ends_with("est. cost at API prices"), "{}", rows[1]);
    assert_eq!(rows[2], "Nothing recorded in this period.");
    assert_eq!(rows.len(), 3);
}

/// `--days` is the window in the header and the cutoff (`cli.cmd_check.report`); `--by-model` splits each tool's row per
/// model (`stats.report(by, by_model)`).
#[test]
fn stats_days_and_by_model_reach_the_report() {
    let sb = Sandbox::new("stats-flags");
    let dir = make_session(&sb, "20260101-000000-stat00");
    sb.write_json(&dir.join("config.json"), &json!({"model": "gpt-6-astra"}));
    sb.write_json(
        &dir.join(".state").join("meta.json"),
        &json!({
            "turn": 1,
            "model_calls": 2,
            "input_tokens": 1_000_000,
            "output_tokens": 100_000,
            "cost_known": true,
            "cost_usd": 12.5,
        }),
    );

    let output = sb.run(&["stats", "--days", "3"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        lines(&output)[0],
        "Token use in the last 3 days (Freehand sessions; Codex and Claude Code from their local logs)"
    );

    let output = sb.run(&["stats", "--by-model"]);
    let rows = lines(&output);
    assert!(
        rows.iter().any(|row| row.starts_with("Freehand \u{b7} gpt-6-astra")),
        "{rows:?}"
    );
}
#[test]
fn stats_reports_a_freehand_session() {
    let sb = Sandbox::new("stats-freehand");
    let dir = make_session(&sb, "20260101-000000-stat00");
    sb.write_json(&dir.join("config.json"), &json!({"model": "gpt-6-astra"}));
    sb.write_json(
        &dir.join(".state").join("meta.json"),
        &json!({
            "turn": 1,
            "model_calls": 2,
            "input_tokens": 1_000_000,
            "cached_tokens": 500_000,
            "cache_write_tokens": 0,
            "output_tokens": 100_000,
            "cost_known": true,
            "cost_usd": 12.5,
        }),
    );

    let output = sb.run(&["stats"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let rows = lines(&output);
    assert!(rows[1].starts_with("          sessions"), "{}", rows[1]);
    assert!(
        rows.iter()
            .any(|row| row == "Freehand         1       2     1.00M     50%    0.100M  $12.50"),
        "{rows:?}"
    );
}

/// Codex and Claude Code local logs are summarised too, which is what the title promises.
#[test]
fn stats_reads_codex_and_claude_code_logs() {
    let sb = Sandbox::new("stats-foreign");
    sb.write(
        &sb.user.join(".codex/sessions/a/rollout-1.jsonl"),
        &format!(
            "{}\n{}\n",
            json!({"type": "turn_context", "payload": {"model": "gpt-6-astra"}}),
            json!({"type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {
                "input_tokens": 1_000, "cached_input_tokens": 0, "output_tokens": 10
            }}}})
        ),
    );
    sb.write(
        &sb.user.join(".claude/projects/p/one.jsonl"),
        &format!(
            "{}\n",
            json!({"type": "assistant", "requestId": "r1", "message": {
                "id": "m1", "model": "claude-opus-5-5",
                "usage": {"input_tokens": 1_000, "cache_read_input_tokens": 0,
                          "cache_creation_input_tokens": 0, "output_tokens": 100}
            }})
        ),
    );

    let output = sb.run(&["stats"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let rows = lines(&output);
    let codex = rows.iter().find(|row| row.starts_with("Codex ")).expect("a Codex row");
    assert!(codex.ends_with("$0.01"), "{codex}");
    let claude = rows
        .iter()
        .find(|row| row.starts_with("Claude Code "))
        .expect("a Claude Code row");
    assert!(claude.ends_with("$0.01"), "{claude}");
}

/// The exit-code contract across the five commands: argparse's `2` for a bad choice, `1` for a provider that cannot
/// be reached or a check that does not pass, and `0` where the command answers.
#[test]
fn only_a_bad_file_or_argument_gives_exit_one() {
    let sb = Sandbox::new("exit-codes");
    // `--provider` is an argparse choice: an unknown one is a usage error (`cli.main`).
    assert_eq!(code(&sb.run(&["models", "--provider", "bogus"])), 2);
    // No credential and no reachable provider: `models` says so on stderr and exits 1 (`cli.main`).
    assert_eq!(code(&sb.run(&["models"])), 1);
    assert_eq!(code(&sb.run(&["gc"])), 0);
    assert_eq!(code(&sb.run(&["stats"])), 0);

    // `cli.main`: a `config.json` that is not an object stops every command but `web` with `2`.
    sb.write(&sb.home.join("config.json"), "[1, 2]");
    assert_eq!(code(&sb.run(&["check"])), 2);
    assert_eq!(code(&sb.run(&["doctor"])), 2);
}
