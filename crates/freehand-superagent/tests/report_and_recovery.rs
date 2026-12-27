//! Report dual-source resolution and restart recovery (§6.2/§6.5) through the real runtime.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use freehand_superagent::config::{self, SuperAgentConfig};
use freehand_superagent::model::*;
use freehand_superagent::runtime::{Runtime, RuntimeOptions};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_freehand-superagent-fakeworker");

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fh-sa-report-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn setup(tag: &str) -> (PathBuf, PathBuf, std::sync::Arc<Runtime>) {
    let root = temp_dir(tag);
    let state = root.join("state");
    let home = root.join("home");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("auth.json"), "{}").unwrap();
    std::fs::write(
        home.join("extras.json"),
        r#"{"approval":{"enabled":true,"mode":"deny"}}"#,
    )
    .unwrap();
    let mut cfg = SuperAgentConfig::default();
    cfg.policy.sources.localfile.allowed = vec!["youngwa".to_string()];
    cfg.executor.freehand_home = Some(home.to_string_lossy().into_owned());
    cfg.executor.timeout_seconds = 30;
    cfg.executor.grace_seconds = 1;
    cfg.panel.enabled = false;
    cfg.sources.github.enabled = false;
    config::save_config(&state, &cfg).unwrap();
    let runtime = Runtime::new(RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home,
        worker_bin: Some(PathBuf::from(FAKE_BIN)),
        assessor: None,
        clock: None,
        yolo: false,
        panel: false,
    })
    .unwrap();
    (root, state, runtime)
}

fn drop_trigger(state: &Path, name: &str, body: &str) {
    let inbox = state.join("spool").join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let trigger = json!({"actor": "youngwa", "addressed": true, "thread": "demo", "kind": "request", "body": body});
    std::fs::write(inbox.join(format!("{name}.json")), trigger.to_string()).unwrap();
}

async fn run_fake(tag: &str, fake: Value) -> (PathBuf, PathBuf, std::sync::Arc<Runtime>, Value) {
    let (root, state, runtime) = setup(tag);
    drop_trigger(&state, "t", &format!("report case\nFAKE:{fake}"));
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    let id = tickets[0]["id"].as_str().unwrap().to_string();
    let view = runtime.engine.ticket_view(&id).unwrap();
    (root, state, runtime, view)
}

fn health_state(runtime: &Runtime, name: &str) -> String {
    runtime
        .engine
        .health_view()
        .into_iter()
        .find(|item| item["name"] == name)
        .and_then(|item| item["state"].as_str().map(str::to_string))
        .unwrap_or_default()
}

fn now_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

#[tokio::test]
async fn sidecar_wins_on_conflict_and_still_completes() {
    let fake = json!({"status":"ready","summary":"block sum","sidecar_status":"ready","sidecar_summary":"sidecar sum","block_status":"failed","block_summary":"block sum","sleep_ms":10});
    let (root, _state, runtime, view) = run_fake("conflict", fake).await;
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready");
    let report = &view["reports"][0];
    assert_eq!(report["status"], "ready", "{report}");
    assert_eq!(report["source"], "sidecar");
    assert_eq!(report["conflict"], true);
    assert_eq!(report["altStatus"], "failed");
    assert_eq!(report["summary"], "sidecar sum");
    assert_eq!(health_state(&runtime, "report"), "warn");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sidecar_only_completes_with_warn() {
    let fake = json!({"sidecar":true,"block":false,"status":"ready","summary":"side only","sleep_ms":10});
    let (root, _state, runtime, view) = run_fake("side", fake).await;
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready");
    let report = &view["reports"][0];
    assert_eq!(report["source"], "sidecar");
    assert_eq!(report["conflict"], false);
    assert_eq!(report["summary"], "side only");
    assert_eq!(health_state(&runtime, "report"), "warn");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn summary_block_only_completes_with_warn() {
    let fake = json!({"sidecar":false,"block":true,"status":"ready","summary":"block only","sleep_ms":10});
    let (root, _state, runtime, view) = run_fake("block", fake).await;
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready");
    let report = &view["reports"][0];
    assert_eq!(report["source"], "block");
    assert_eq!(report["conflict"], false);
    assert_eq!(report["summary"], "block only");
    assert_eq!(health_state(&runtime, "report"), "warn");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn both_reports_missing_fail_with_report_missing_and_retry_completes() {
    let fake = json!({"sidecar":false,"block":false,"result_status":"done","summary":"","sleep_ms":10});
    let (root, _state, runtime, view) = run_fake("missing", fake).await;
    assert_eq!(view["ticket"]["state"], "open", "{view}");
    assert_eq!(view["ticket"]["stage"], "person/failed");
    let report = &view["reports"][0];
    assert_eq!(report["status"], "failed");
    assert_eq!(report["source"], "none");
    assert!(
        report["summary"].as_str().unwrap().contains("report_missing"),
        "{report}"
    );
    assert_eq!(health_state(&runtime, "report"), "error");
    let ticket_id = view["ticket"]["id"].as_str().unwrap().to_string();
    let assignment = runtime.engine.retry_ticket(&ticket_id, now_f64()).unwrap();
    assert!(!assignment.is_empty());
    runtime.run_once().await.unwrap();
    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready");
    assert_eq!(view["assignments"].as_array().unwrap().len(), 2, "{view}");
    assert_eq!(view["reports"].as_array().unwrap().len(), 2, "{view}");
    assert_eq!(view["reports"][1]["status"], "ready");
    assert_eq!(view["reports"][1]["source"], "sidecar");
    assert_eq!(health_state(&runtime, "report"), "ok");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn restart_recovery_reopens_interrupted_assignment_with_recovery_note_first() {
    let (root, state, runtime) = setup("recover");
    let now = now_f64();
    let trigger = Trigger {
        id: "localfile:recover".into(),
        source_id: "localfile".into(),
        thread_keys: vec!["localfile:rec".into()],
        kind: "request".into(),
        actor: "youngwa".into(),
        actor_kind: "human".into(),
        addressed: true,
        body: "恢复测试\nFAKE:{\"status\":\"ready\",\"summary\":\"recovered\",\"echo_task\":true}".into(),
        raw: json!({"scope": "localfile", "title": "recover"}),
        at: now,
        received_at: now,
        disposition: "new".into(),
    };
    assert_eq!(
        runtime.engine.receive_trigger(trigger, now),
        freehand_superagent::engine::ReceiveOutcome::Stored
    );
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1);
    let ticket_id = tickets[0]["id"].as_str().unwrap().to_string();
    let assignment = runtime.engine.pending_assignment(&ticket_id).unwrap();
    // Simulate a Worker that was running when the daemon was killed: begin_launch marks it running and
    // delivers its Input, but no process in this new runtime owns it.
    let ctx = runtime.engine.begin_launch(&assignment.id, now).unwrap();
    assert_eq!(ctx.inputs.len(), 1);
    runtime.engine.set_assignment_pid(&assignment.id, 0, None, now);
    runtime.run_once().await.unwrap();
    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready");
    let assignments = view["assignments"].as_array().unwrap();
    assert_eq!(assignments.len(), 2, "{view}");
    assert_eq!(assignments[0]["endReason"], "host_restarted", "{assignments:?}");
    assert_eq!(assignments[1]["endReason"], "report");
    let inputs = view["inputs"].as_array().unwrap();
    let kinds: Vec<&str> = inputs.iter().filter_map(|input| input["kind"].as_str()).collect();
    assert!(kinds.contains(&"recovery"), "{kinds:?}");
    assert!(kinds.contains(&"trigger"), "{kinds:?}");
    for input in inputs
        .iter()
        .filter(|input| input["kind"] == "recovery" || input["kind"] == "trigger")
    {
        assert_eq!(input["assignmentId"], assignments[1]["id"], "{input}");
        assert!(input["deliveredAt"].is_number(), "{input}");
    }
    let workdir = PathBuf::from(view["ticket"]["workdir"].as_str().unwrap());
    let short = view["ticket"]["shortName"].as_str().unwrap();
    let assignment_id = assignments[1]["id"].as_str().unwrap();
    let events_path = config::runner_events_path(&state, short, assignment_id);
    assert!(
        !workdir.join(".runner").exists(),
        "runner events must not be written under the Ticket workdir"
    );
    let events = std::fs::read_to_string(&events_path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", events_path.display()));
    let note_at = events
        .find("恢复注记")
        .expect("recovery note missing from the Worker task text");
    let request_at = events
        .find("请求（trigger")
        .expect("original request missing from the Worker task text");
    assert!(
        note_at < request_at,
        "recovery note must be the first input in the task text"
    );
    assert_eq!(view["reports"][0]["summary"], "recovered");
    assert_eq!(health_state(&runtime, "report"), "ok");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}
