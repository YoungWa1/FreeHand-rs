//! M1 acceptance flows through the real runtime, SQLite store and the scripted fake Worker binary.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use freehand_superagent::assess::Assessor;
use freehand_superagent::config::{self, RuntimeClock, SuperAgentConfig};
use freehand_superagent::policy::Rule;
use freehand_superagent::runtime::{Runtime, RuntimeOptions};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_freehand-superagent-fakeworker");

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fh-sa-flow-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write_home(home: &Path) {
    std::fs::create_dir_all(home).unwrap();
    std::fs::write(home.join("auth.json"), "{}").unwrap();
    std::fs::write(
        home.join("extras.json"),
        r#"{"approval":{"enabled":true,"mode":"deny"}}"#,
    )
    .unwrap();
}

fn setup_with(
    tag: &str,
    tweak: impl FnOnce(&mut SuperAgentConfig),
    assessor: Option<Arc<dyn Assessor>>,
    clock: Option<RuntimeClock>,
) -> (PathBuf, PathBuf, Arc<Runtime>) {
    let root = temp_dir(tag);
    let state = root.join("state");
    let home = root.join("home");
    std::fs::create_dir_all(&state).unwrap();
    write_home(&home);
    let mut cfg = SuperAgentConfig::default();
    cfg.policy.sources.localfile.allowed = vec!["youngwa".to_string()];
    cfg.executor.freehand_home = Some(home.to_string_lossy().into_owned());
    cfg.executor.timeout_seconds = 30;
    cfg.executor.max_workers = 2;
    cfg.executor.grace_seconds = 1;
    cfg.panel.enabled = false;
    cfg.sources.github.enabled = false;
    tweak(&mut cfg);
    config::save_config(&state, &cfg).unwrap();
    let options = RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home.clone(),
        worker_bin: Some(PathBuf::from(FAKE_BIN)),
        assessor,
        clock,
        yolo: false,
        panel: false,
    };
    let runtime = Runtime::new(options).unwrap();
    (root, state, runtime)
}

fn drop_trigger(state: &Path, name: &str, trigger: Value) {
    let inbox = state.join("spool").join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(inbox.join(format!("{name}.json")), trigger.to_string()).unwrap();
}

fn local_trigger(thread: &str, body: &str, addressed: bool) -> Value {
    json!({"actor": "youngwa", "addressed": addressed, "thread": thread, "kind": "request", "body": body})
}

#[tokio::test]
async fn localfile_explicit_trigger_runs_fake_worker_and_replies_once() {
    let (root, state, runtime) = setup_with(
        "flow",
        |cfg| {
            cfg.policy.rules.push(Rule {
                id: "fix-login".into(),
                title: "登录问题".into(),
                when: "修复登录 bug".into(),
                instructions: "只改登录相关代码。".into(),
                enabled: true,
            });
        },
        None,
        None,
    );
    drop_trigger(
        &state,
        "demo",
        local_trigger(
            "demo-1",
            "修复登录 bug\nFAKE:{\"status\":\"ready\",\"summary\":\"fixed login\",\"sleep_ms\":50}",
            true,
        ),
    );
    let ticks = runtime.run_once().await.unwrap();
    assert!(ticks >= 1, "run_once should tick at least once");
    assert!(!state.join("spool/inbox/demo.json").exists());
    assert!(state.join("spool/processed/demo.json").is_file());
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    let ticket = &tickets[0];
    assert_eq!(ticket["state"], "ended", "{ticket:?}");
    assert_eq!(ticket["outcome"], "ready", "{ticket:?}");
    assert!(
        ticket["sessionId"].as_str().unwrap_or("").starts_with("fake-"),
        "{ticket:?}"
    );
    let id = ticket["id"].as_str().unwrap().to_string();
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["mandate"]["rules"], json!(["fix-login"]), "{view}");
    assert_eq!(view["reports"][0]["status"], "ready", "{view}");
    assert_eq!(view["reports"][0]["source"], "sidecar");
    assert_eq!(view["reports"][0]["conflict"], false);
    assert_eq!(view["reports"][0]["summary"], "fixed login");
    assert_eq!(view["assignments"][0]["endReason"], "report", "{view}");
    let workdir = PathBuf::from(view["ticket"]["workdir"].as_str().unwrap());
    let short = view["ticket"]["shortName"].as_str().unwrap();
    let assignment_id = view["assignments"][0]["id"].as_str().unwrap();
    let events_path = config::runner_events_path(&state, short, assignment_id);
    assert!(
        events_path.is_file(),
        "events.ndjson missing at {}",
        events_path.display()
    );
    assert!(
        events_path.starts_with(state.join("log").join("runner")),
        "event log must live under the trusted state directory: {}",
        events_path.display()
    );
    assert!(
        !workdir.join(".runner").exists(),
        "runner events must not be written under the Ticket workdir"
    );
    let events_text = std::fs::read_to_string(&events_path).unwrap();
    let events: Vec<Value> = events_text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("bad NDJSON {line:?}: {error}")))
        .collect();
    assert_eq!(events.first().unwrap()["type"], "session", "{events:?}");
    assert_eq!(events.last().unwrap()["type"], "result", "{events:?}");
    assert!(events.iter().all(|event| event["type"].is_string()), "{events:?}");
    let out = std::fs::read_to_string(state.join("spool/outbox/demo-1.md")).unwrap();
    assert!(out.contains("已受理工单"), "{out}");
    assert!(out.contains("已完成"), "{out}");
    assert!(out.contains("fixed login"), "{out}");
    let replies = view["replies"].as_array().unwrap();
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert!(replies.iter().all(|reply| reply["state"] == "sent"), "{replies:?}");
    assert_eq!(replies[0]["purpose"], "ack");
    assert_eq!(replies[1]["purpose"], "result");
    // Replaying the same trigger file creates no second ticket or assignment.
    drop_trigger(
        &state,
        "demo",
        local_trigger(
            "demo-1",
            "修复登录 bug\nFAKE:{\"status\":\"ready\",\"summary\":\"again\"}",
            true,
        ),
    );
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(
        tickets.len(),
        1,
        "duplicate trigger created another ticket: {tickets:?}"
    );
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["assignments"].as_array().unwrap().len(), 1);
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn max_workers_queue_holds_the_second_ticket_as_working_queued() {
    let (root, state, runtime) = setup_with("queue", |cfg| cfg.executor.max_workers = 1, None, None);
    drop_trigger(
        &state,
        "a",
        local_trigger(
            "qa",
            "first\nFAKE:{\"status\":\"ready\",\"summary\":\"one\",\"sleep_ms\":600}",
            true,
        ),
    );
    drop_trigger(
        &state,
        "b",
        local_trigger(
            "qb",
            "second\nFAKE:{\"status\":\"ready\",\"summary\":\"two\",\"sleep_ms\":100}",
            true,
        ),
    );
    // First tick polls both files and launches at most one Worker (maxWorkers=1).
    runtime.tick().await;
    let mut running = false;
    for _ in 0..100 {
        let tickets = runtime.engine.tickets_view();
        if tickets.iter().any(|ticket| ticket["stage"] == "working") {
            running = true;
            break;
        }
        runtime.tick().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        running,
        "first worker never reached running: {:?}",
        runtime.engine.tickets_view()
    );
    let tickets = runtime.engine.tickets_view();
    let first = tickets.iter().find(|ticket| ticket["title"] == "first").unwrap();
    let second = tickets.iter().find(|ticket| ticket["title"] == "second").unwrap();
    assert_eq!(first["stage"], "working", "{first}");
    assert_eq!(second["stage"], "working/queued", "{second}");
    let mut both_done = false;
    for _ in 0..300 {
        runtime.tick().await;
        let tickets = runtime.engine.tickets_view();
        if tickets.len() == 2 && tickets.iter().all(|ticket| ticket["state"] == "ended") {
            both_done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(
        both_done,
        "queued work never completed: {:?}",
        runtime.engine.tickets_view()
    );
    let first_id = first["id"].as_str().unwrap();
    let second_id = second["id"].as_str().unwrap();
    let first_view = runtime.engine.ticket_view(first_id).unwrap();
    let second_view = runtime.engine.ticket_view(second_id).unwrap();
    let first_started = first_view["assignments"][0]["startedAt"].as_f64().unwrap_or(0.0);
    let first_ended = first_view["assignments"][0]["endedAt"].as_f64().unwrap_or(0.0);
    let second_started = second_view["assignments"][0]["startedAt"].as_f64().unwrap_or(0.0);
    // The second Assignment did not start before the first one ended (a slot was held by the first).
    assert!(
        second_started >= first_ended && first_ended >= first_started,
        "{first_view} {second_view}"
    );
    assert_eq!(first_view["assignments"].as_array().unwrap().len(), 1);
    assert_eq!(second_view["assignments"].as_array().unwrap().len(), 1);
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stop_kills_the_worker_and_ends_the_ticket_as_person() {
    let (root, state, runtime) = setup_with("stop", |cfg| cfg.executor.max_workers = 1, None, None);
    drop_trigger(
        &state,
        "slow",
        local_trigger(
            "slow",
            "slow job\nFAKE:{\"status\":\"ready\",\"summary\":\"never\",\"sleep_ms\":60000}",
            true,
        ),
    );
    runtime.tick().await;
    let mut ticket_id = String::new();
    for _ in 0..150 {
        let tickets = runtime.engine.tickets_view();
        if let Some(ticket) = tickets.iter().find(|ticket| ticket["title"] == "slow job") {
            if ticket["stage"] == "working" && ticket["runningAssignment"].is_string() {
                ticket_id = ticket["id"].as_str().unwrap().to_string();
                let view = runtime.engine.ticket_view(&ticket_id).unwrap();
                if view["assignments"][0]["pid"].as_u64().unwrap_or(0) > 0 {
                    break;
                }
            }
        }
        runtime.tick().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !ticket_id.is_empty(),
        "worker never started: {:?}",
        runtime.engine.tickets_view()
    );
    let started = std::time::Instant::now();
    runtime.engine.stop_ticket(&ticket_id, 1000.0).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "stop took {:?}",
        started.elapsed()
    );
    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["endedBy"], "person");
    assert_eq!(view["ticket"]["outcome"], "stopped");
    assert_eq!(view["assignments"][0]["status"], "ended");
    assert_eq!(view["assignments"][0]["endReason"], "stopped");
    // The killed Worker winds down without overwriting the stop (no Report appears).
    for _ in 0..100 {
        runtime.tick().await;
        if runtime.worker_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert!(view["reports"].as_array().unwrap().is_empty(), "{view}");
    assert_eq!(view["ticket"]["state"], "ended");
    let outbox = state.join("spool/outbox/slow.md");
    assert!(!outbox.exists() || !std::fs::read_to_string(&outbox).unwrap().contains("已完成"));
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}
