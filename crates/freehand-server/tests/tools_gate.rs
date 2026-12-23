//! A-M8-04 from the server's side: a turn's snapshot gate really is installed, and a real command waits for it.
//!
//! The agent tests (`freehand-agent/tests/tools_gate.rs`) prove the loop's half: with a gate on the context, no
//! command runs before it opens, a cancel during the wait runs nothing, and a failed snapshot still releases the
//! command. This file proves the controller's half — that `work()` builds the gate *before* the turn
//! (`control.Controller.shell.started`), hands it to the agent, and that the turn the person started really waits on it.
//!
//! The snapshot is injected through [`Controller::set_tools_gate_factory`]. That is the seam the production path
//! itself goes through: with no factory installed, [`Controller::start_tools_gate`] takes the real checkpoint. The
//! seam makes the snapshot slow enough that a command starting before it would be visible, and lets a failure be
//! injected without breaking the machine's git.
//!
//! The ordering evidence is a shared log file. The snapshot closure appends one line from its own thread; the
//! command appends another from a real `bash`. Reading the file back is reading who went first — a test that only
//! asserted "the command ran" would pass with the gate removed.

use std::collections::VecDeque;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use freehand_agent::agent::{tools_gate_after, ToolsGate};
use freehand_agent::turn::{ModelClient, ModelFailure, ModelReply};
use freehand_providers::jsonpy;
use freehand_server::control::{ClientFactory, Controller, ToolsGateFactory};
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const SID: &str = "20261204-200000-gate01";

// ---------------------------------------------------------------------------------------------------------------------
// the scripted model

struct Scripted {
    script: Mutex<VecDeque<Result<ModelReply, ModelFailure>>>,
}

impl Scripted {
    fn new(script: Vec<Result<ModelReply, ModelFailure>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
        })
    }
}

impl ModelClient for Scripted {
    fn call<'a>(
        &'a self,
        _items: &'a [Value],
        _cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        let next = self
            .script
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
            .unwrap_or_else(|| Err(ModelFailure::new("the script ran out of replies")));
        Box::pin(async move { next })
    }
}

fn bash_reply(command: &str) -> Result<ModelReply, ModelFailure> {
    Ok(ModelReply {
        items: vec![json!({
            "type": "function_call",
            "call_id": "call-1",
            "name": "bash",
            "arguments": jsonpy::dumps(&json!({"command": command})),
        })],
        usage: json!({"input_tokens": 10, "output_tokens": 2}),
        status: "completed".to_string(),
        ..ModelReply::default()
    })
}

fn client_factory(client: Arc<Scripted>) -> Arc<ClientFactory> {
    Arc::new(
        move |_cfg: &Value, _sid: &str, _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
            Ok(Arc::clone(&client) as Arc<dyn ModelClient>)
        },
    )
}

// ---------------------------------------------------------------------------------------------------------------------
// fixtures

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).expect("json")).expect("write");
}

fn record(path: &Path, line: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn append_command(events: &Path, line: &str) -> String {
    let path = events.display().to_string().replace('\\', "/");
    format!("printf '{line}\\n' >> \"{path}\"")
}

struct Fixture {
    hub: Arc<Hub>,
    root: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    /// `script` is built after the workspace exists, because the command it returns has to name that exact log.
    fn new(script: impl FnOnce(&Path) -> Vec<Result<ModelReply, ModelFailure>>) -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-m8gate-{token}"));
        let workspace = root.join("workspace");
        for dir in [&root, &workspace, &root.join("sessions"), &root.join("home")] {
            std::fs::create_dir_all(dir).expect("temp dir");
        }
        let settings = root.join("config.json");
        std::fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");
        let auth = root.join("auth.json");
        std::fs::write(&auth, br#"{}"#).expect("auth");

        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        // The snapshot home is derived from `auth.json`, so this keeps every checkpoint inside the temp folder.
        hub.auth_json = Some(auth);
        let client = Scripted::new(script(&workspace));
        hub.client_factory = Some(client_factory(client));
        Self {
            hub: Arc::new(hub),
            root,
            workspace,
        }
    }

    fn events(&self) -> PathBuf {
        self.workspace.join("events.log")
    }

    fn session_dir(&self) -> PathBuf {
        self.hub.sessions_root().join(SID)
    }

    fn seed(&self) {
        let dir = self.session_dir();
        std::fs::create_dir_all(dir.join("log")).expect("log");
        std::fs::create_dir_all(dir.join(".state")).expect("state");
        let cwd = self.workspace.to_string_lossy().into_owned();
        write_json(
            &dir.join("session.json"),
            &json!({
                "id": SID,
                "cwd": cwd,
                "project": cwd,
                "created": "2026-12-04T20:00:00+0800",
                "interactive": true,
            }),
        );
        write_json(
            &dir.join("config.json"),
            &json!({
                "provider": "openai-responses",
                "model": "gpt-6.1-sol",
                "reasoning_effort": "high",
                "context_window": 500000,
                "auth": "none",
            }),
        );
        write_json(&dir.join(".state/meta.json"), &json!({ "turn": 0 }));
        write_json(&dir.join("transcript.json"), &json!({ "items": [] }));
        std::fs::write(dir.join("log/journal.jsonl"), "").expect("journal");
    }

    fn controller(&self) -> Arc<Controller> {
        self.hub.controller(SID).expect("controller")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Wait for the turn to be over: `busy` clears before `finish_turn` emits `idle`, so both are needed.
async fn idle(controller: &Arc<Controller>) {
    let deadline = SystemTime::now() + Duration::from_secs(30);
    loop {
        let events = controller.subscribe(Some(0)).take_missed();
        let done = !controller.busy() && events.iter().any(|event| event["type"] == json!("idle"));
        if done {
            return;
        }
        assert!(SystemTime::now() < deadline, "the turn never finished: {events:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 1. the turn installs the gate, and the command waits for a slow snapshot

#[test]
fn the_turn_installs_a_gate_and_the_command_waits_for_the_snapshot() {
    let fixture = Fixture::new(|workspace| {
        let events = workspace.join("events.log");
        vec![bash_reply(&append_command(&events, "command")), text_reply("done")]
    });
    fixture.seed();
    let controller = fixture.controller();
    let events = fixture.events();
    let calls = Arc::new(AtomicUsize::new(0));

    // A snapshot that takes 400 ms and writes its own two lines: long enough that a command starting at request time
    // would show up before `snapshot_done`.
    let counted = Arc::clone(&calls);
    let factory: Arc<ToolsGateFactory> = {
        let events = events.clone();
        Arc::new(move |_workdir: &Path, _session: &Path, _label: &str| {
            counted.fetch_add(1, Ordering::SeqCst);
            let events = events.clone();
            tools_gate_after(move || {
                record(&events, "snapshot_start");
                std::thread::sleep(Duration::from_millis(400));
                record(&events, "snapshot_done");
                Ok(())
            })
        })
    };
    controller.set_tools_gate_factory(Some(factory));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        assert_eq!(
            controller
                .send("please fix the build", Vec::new(), "steer")
                .expect("started"),
            "started"
        );
        idle(&controller).await;
    });

    assert_eq!(calls.load(Ordering::SeqCst), 1, "the turn built exactly one gate");
    assert_eq!(
        lines(&events),
        vec!["snapshot_start", "snapshot_done", "command"],
        "the command must run only after the snapshot the turn took before it"
    );
    let events = controller.subscribe(Some(0)).take_missed();
    assert!(
        events.iter().any(|event| event["type"] == json!("turn_end")),
        "the turn finished: {events:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. a failed snapshot still releases the command

#[test]
fn a_failed_snapshot_still_releases_the_command() {
    let fixture = Fixture::new(|workspace| {
        let events = workspace.join("events.log");
        vec![bash_reply(&append_command(&events, "command")), text_reply("done")]
    });
    fixture.seed();
    let controller = fixture.controller();
    let events = fixture.events();
    let seen: Arc<Mutex<Option<Arc<ToolsGate>>>> = Arc::new(Mutex::new(None));
    let record_gate = Arc::clone(&seen);

    let factory: Arc<ToolsGateFactory> = {
        let events = events.clone();
        Arc::new(move |_workdir: &Path, _session: &Path, _label: &str| {
            let events = events.clone();
            let gate = tools_gate_after(move || {
                record(&events, "snapshot_start");
                record(&events, "snapshot_failed");
                Err("the file snapshot could not be taken: git is not installed".to_string())
            });
            *record_gate.lock().unwrap() = Some(Arc::clone(&gate));
            gate
        })
    };
    controller.set_tools_gate_factory(Some(factory));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        assert_eq!(
            controller
                .send("please fix the build", Vec::new(), "steer")
                .expect("started"),
            "started"
        );
        idle(&controller).await;
    });

    let gate = seen
        .lock()
        .unwrap()
        .clone()
        .expect("the factory was asked for the turn's gate");
    assert!(gate.is_open(), "a failure must not leave the turn's commands waiting");
    assert_eq!(
        gate.failure().as_deref(),
        Some("the file snapshot could not be taken: git is not installed"),
        "the failure is recorded, not swallowed"
    );
    assert_eq!(
        lines(&events),
        vec!["snapshot_start", "snapshot_failed", "command"],
        "the command is released after the failure (upstream's finally: done.set())"
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. the real checkpoint (no injected factory) also opens the gate

#[test]
fn the_real_checkpoint_opens_the_gate_for_a_command() {
    let fixture = Fixture::new(|workspace| {
        let events = workspace.join("events.log");
        vec![bash_reply(&append_command(&events, "command")), text_reply("done")]
    });
    fixture.seed();
    let controller = fixture.controller();
    let events = fixture.events();
    let session = fixture.session_dir();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        assert_eq!(
            controller
                .send("snapshot this tree", Vec::new(), "steer")
                .expect("started"),
            "started"
        );
        idle(&controller).await;
    });

    assert_eq!(
        lines(&events),
        vec!["command"],
        "the command ran once the real checkpoint had opened the gate"
    );
    // `checkpoint_async` records the turn's checkpoint, so the session's `snapshots.json` must exist and hold it.
    let index = session.join("snapshots.json");
    let text = std::fs::read_to_string(&index).unwrap_or_else(|error| panic!("the snapshot index is missing: {error}"));
    let entries: Value = serde_json::from_str(&text).expect("snapshots.json");
    let entries = entries.as_array().expect("an array of checkpoints");
    assert_eq!(entries.len(), 1, "one checkpoint for one turn: {text}");
    assert_eq!(entries[0]["label"], json!("snapshot this tree"));
}
