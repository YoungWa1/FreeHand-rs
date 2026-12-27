//! Eval (`observe`/`auto`/`off`, stub assessment, unavailable), handback, policy change and stall watchdog.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

use freehand_superagent::assess::{AssessInput, Assessment, Assessor};
use freehand_superagent::config::{self, RuntimeClock, SuperAgentConfig};
use freehand_superagent::model::AcceptMode;
use freehand_superagent::policy::Rule;
use freehand_superagent::runtime::{Runtime, RuntimeOptions};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_freehand-superagent-fakeworker");

fn now_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fh-sa-eval-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

struct StubAssessor {
    matched: Vec<String>,
    fail: bool,
    calls: AtomicUsize,
}

impl StubAssessor {
    fn new(matched: Vec<&str>, fail: bool) -> Arc<StubAssessor> {
        Arc::new(StubAssessor {
            matched: matched.into_iter().map(str::to_string).collect(),
            fail,
            calls: AtomicUsize::new(0),
        })
    }
}

impl Assessor for StubAssessor {
    fn assess<'a>(
        &'a self,
        _input: &'a AssessInput,
    ) -> Pin<Box<dyn Future<Output = Result<Assessment, String>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let matched = self.matched.clone();
        let fail = self.fail;
        Box::pin(async move {
            if fail {
                return Err("stub assessment failed".to_string());
            }
            Ok(Assessment {
                matched_rules: matched,
                verdict: "accept".into(),
                intent: "clear".into(),
            })
        })
    }
}

fn fake_clock(start: f64) -> (RuntimeClock, Arc<Mutex<f64>>) {
    let value = Arc::new(Mutex::new(start));
    let handle = Arc::clone(&value);
    (
        Arc::new(move || *handle.lock().unwrap_or_else(|e| e.into_inner())),
        value,
    )
}

fn bump(clock: &Arc<Mutex<f64>>, delta: f64) {
    *clock.lock().unwrap_or_else(|e| e.into_inner()) += delta;
}

fn setup_eval(
    tag: &str,
    tweak: impl FnOnce(&mut SuperAgentConfig),
    assessor: Option<Arc<dyn Assessor>>,
    clock: Option<RuntimeClock>,
) -> (PathBuf, PathBuf, Arc<Runtime>) {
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
    cfg.executor.max_workers = 1;
    cfg.executor.grace_seconds = 1;
    cfg.panel.enabled = false;
    cfg.sources.github.enabled = false;
    tweak(&mut cfg);
    config::save_config(&state, &cfg).unwrap();
    let runtime = Runtime::new(RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home,
        worker_bin: Some(PathBuf::from(FAKE_BIN)),
        assessor,
        clock,
        yolo: false,
        panel: false,
    })
    .unwrap();
    (root, state, runtime)
}

fn drop_trigger(state: &Path, name: &str, thread: &str, body: &str, addressed: bool) {
    let inbox = state.join("spool").join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let trigger =
        json!({"actor": "youngwa", "addressed": addressed, "thread": thread, "kind": "request", "body": body});
    std::fs::write(inbox.join(format!("{name}.json")), trigger.to_string()).unwrap();
}

fn fix_rule() -> Rule {
    Rule {
        id: "fix".into(),
        title: "修复登录".into(),
        when: "修复登录 bug".into(),
        instructions: "只改登录代码".into(),
        enabled: true,
    }
}

#[tokio::test]
async fn inferred_candidate_observes_then_auto_accepts_and_off_ignores() {
    let assessor = StubAssessor::new(vec!["fix"], false);
    let (root, state, runtime) = setup_eval(
        "observe",
        |cfg| {
            cfg.policy.rules.push(fix_rule());
            cfg.eval.accept_mode = AcceptMode::Observe;
        },
        Some(assessor.clone() as Arc<dyn Assessor>),
        None,
    );
    drop_trigger(&state, "a", "obs", "修复登录 bug", false);
    runtime.run_once().await.unwrap();
    assert!(
        runtime.engine.tickets_view().is_empty(),
        "observe must not create a Ticket"
    );
    let decisions = runtime.engine.decisions_view(10);
    let decided = decisions
        .iter()
        .find(|decision| decision["triggerIds"] == json!(["localfile:a"]))
        .expect("decision missing");
    assert_eq!(decided["kind"], "ignore");
    assert_eq!(decided["wouldAccept"], true, "{decided}");
    assert_eq!(decided["rules"], json!(["fix"]));
    assert_eq!(decided["assessor"], "model");
    assert_eq!(decided["strength"], "inferred");
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.engine.triggers_view(10)[0]["disposition"], "observed");

    let mut cfg = config::load_config(&state).unwrap();
    cfg.eval.accept_mode = AcceptMode::Auto;
    config::save_config(&state, &cfg).unwrap();
    runtime.engine.set_config(cfg, now_f64()).unwrap();
    let outcome = runtime.engine.reevaluate_trigger("localfile:a", now_f64()).unwrap();
    assert_eq!(outcome, "pending");
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    assert_eq!(tickets[0]["state"], "ended");
    assert_eq!(tickets[0]["outcome"], "ready");
    let view = runtime.engine.ticket_view(tickets[0]["id"].as_str().unwrap()).unwrap();
    assert_eq!(view["mandate"]["strength"], "inferred");
    assert_eq!(view["mandate"]["rules"], json!(["fix"]));
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 2);

    let mut cfg = config::load_config(&state).unwrap();
    cfg.eval.accept_mode = AcceptMode::Off;
    config::save_config(&state, &cfg).unwrap();
    runtime.engine.set_config(cfg, now_f64()).unwrap();
    drop_trigger(&state, "b", "off", "修复登录 bug", false);
    runtime.run_once().await.unwrap();
    assert_eq!(runtime.engine.tickets_view().len(), 1);
    assert_eq!(
        assessor.calls.load(Ordering::SeqCst),
        2,
        "acceptMode=off must not call the assessor"
    );
    let decision = runtime
        .engine
        .decisions_view(20)
        .into_iter()
        .find(|decision| decision["triggerIds"] == json!(["localfile:b"]))
        .unwrap();
    assert_eq!(decision["kind"], "ignore");
    assert_eq!(decision["assessor"], "gate");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn failing_assessment_retries_then_records_unavailable() {
    let assessor = StubAssessor::new(vec!["fix"], true);
    let (clock, handle) = fake_clock(100.0);
    let (root, state, runtime) = setup_eval(
        "unavailable",
        |cfg| {
            cfg.policy.rules.push(fix_rule());
            cfg.eval.accept_mode = AcceptMode::Auto;
        },
        Some(assessor.clone() as Arc<dyn Assessor>),
        Some(clock),
    );
    drop_trigger(&state, "a", "obs", "修复登录 bug", false);
    // Tick 1: poll, schedule and run the first assessment attempt (backoff -> due at 102).
    runtime.tick().await;
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.engine.triggers_view(10)[0]["disposition"], "pending");
    // Attempt 2 after the 2 s backoff.
    bump(&handle, 5.0);
    runtime.tick().await;
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 2);
    assert_eq!(runtime.engine.triggers_view(10)[0]["disposition"], "pending");
    // Attempt 3: unavailable decision, no Ticket, health error.
    bump(&handle, 5.0);
    runtime.tick().await;
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 3);
    assert!(
        runtime.engine.tickets_view().is_empty(),
        "an unavailable Eval must not create a Ticket"
    );
    let trigger = &runtime.engine.triggers_view(10)[0];
    assert_eq!(trigger["disposition"], "unavailable", "{trigger}");
    let decision = runtime
        .engine
        .decisions_view(10)
        .into_iter()
        .find(|decision| decision["triggerIds"] == json!(["localfile:a"]))
        .unwrap();
    assert_eq!(decision["kind"], "unavailable", "{decision}");
    assert_eq!(decision["assessor"], "model");
    assert!(
        decision["reason"]
            .as_str()
            .unwrap()
            .contains("unavailable after 3 attempts"),
        "{decision}"
    );
    assert_eq!(
        runtime
            .engine
            .health_view()
            .into_iter()
            .find(|item| item["name"] == "assess")
            .unwrap()["state"],
        "error"
    );
    // A further tick does not call the assessor again.
    bump(&handle, 10.0);
    runtime.tick().await;
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 3);
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn handback_true_returns_the_persons_message_to_eval() {
    let (root, state, runtime) = setup_eval("handback", |_| {}, None, None);
    drop_trigger(
        &state,
        "a",
        "demo",
        "失败任务\nFAKE:{\"status\":\"failed\",\"summary\":\"nope\"}",
        true,
    );
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    let first_id = tickets[0]["id"].as_str().unwrap().to_string();
    assert_eq!(tickets[0]["state"], "open");
    // A person's follow-up on the same Thread, reported with handback=true by the Worker.
    drop_trigger(
        &state,
        "b",
        "demo",
        "再看一下\nFAKE:{\"status\":\"ready\",\"summary\":\"not mine\",\"handback\":true}",
        true,
    );
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 2, "{tickets:?}");
    let first = runtime.engine.ticket_view(&first_id).unwrap();
    assert_eq!(first["ticket"]["state"], "ended", "{first}");
    assert_eq!(first["ticket"]["outcome"], "ready");
    assert!(
        runtime
            .engine
            .decisions_view(20)
            .iter()
            .any(|decision| decision["triggerIds"] == json!(["localfile:b"]) && decision["kind"] == "accept"),
        "handback must return the trigger to Eval and accept it as its own Ticket"
    );
    let second = tickets.iter().find(|ticket| ticket["id"] != first_id.as_str()).unwrap();
    let second_view = runtime.engine.ticket_view(second["id"].as_str().unwrap()).unwrap();
    assert_eq!(second_view["ticket"]["originTrigger"], "localfile:b");
    assert_eq!(second_view["ticket"]["state"], "ended", "{second_view}");
    assert_eq!(second_view["reports"][0]["status"], "ready");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn policy_change_adds_input_and_retry_delivers_it() {
    let (root, state, runtime) = setup_eval("policy", |_| {}, None, None);
    drop_trigger(
        &state,
        "a",
        "pol",
        "失败的任务\nFAKE:{\"status\":\"failed\",\"summary\":\"nope\"}",
        true,
    );
    runtime.run_once().await.unwrap();
    let ticket = runtime
        .engine
        .tickets_view()
        .into_iter()
        .find(|ticket| ticket["title"] == "失败的任务")
        .unwrap();
    let id = ticket["id"].as_str().unwrap().to_string();
    assert_eq!(ticket["state"], "open");
    assert_eq!(ticket["stage"], "person/failed");
    let old_version = ticket["mandate"]["policyVersion"].as_str().unwrap().to_string();

    let mut cfg = config::load_config(&state).unwrap();
    cfg.policy.rules.push(Rule {
        id: "new-rule".into(),
        title: "新规则".into(),
        when: "整理目录".into(),
        instructions: "只整理，不改代码".into(),
        enabled: true,
    });
    config::save_config(&state, &cfg).unwrap();
    runtime.engine.set_config(cfg, now_f64()).unwrap();
    let view = runtime.engine.ticket_view(&id).unwrap();
    let new_version = view["ticket"]["mandate"]["policyVersion"].as_str().unwrap().to_string();
    assert_ne!(new_version, old_version, "the Mandate records the new Policy version");
    let policy_input = view["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|input| input["kind"] == "policy_changed")
        .expect("policy_changed input missing");
    assert!(
        policy_input["body"].as_str().unwrap().contains("Policy 已更新"),
        "{policy_input}"
    );
    // A non-human Input does not wake a failed Ticket by itself.
    runtime.tick().await;
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["assignments"].as_array().unwrap().len(), 1, "{view}");
    // A person's retry opens the next Assignment with both Inputs.
    runtime.engine.retry_ticket(&id, now_f64()).unwrap();
    runtime.run_once().await.unwrap();
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    let second = view["assignments"][1]["id"].as_str().unwrap();
    let kinds: Vec<&str> = view["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|input| input["assignmentId"] == second)
        .filter_map(|input| input["kind"].as_str())
        .collect();
    // The policy change was held while the Ticket waited for a person and stays recorded but undelivered
    // (prototype Tickets.addInput: automated inputs are not released by a retry).
    assert!(kinds.contains(&"retry"), "{kinds:?}");
    assert!(!kinds.contains(&"policy_changed"), "{kinds:?}");
    let held = view["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|input| input["kind"] == "policy_changed")
        .unwrap();
    assert_eq!(held["held"], true, "{held}");
    assert!(held["assignmentId"].is_null(), "{held}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stall_watchdog_warns_then_stops_the_worker_after_two_thresholds() {
    let (clock, handle) = fake_clock(100.0);
    let (root, state, runtime) = setup_eval(
        "stall",
        |cfg| {
            cfg.executor.max_workers = 1;
            cfg.executor.stall_seconds = 1;
            cfg.executor.auto_kill_stalled = true;
            cfg.executor.timeout_seconds = 3600;
        },
        None,
        Some(clock),
    );
    drop_trigger(
        &state,
        "a",
        "st",
        "卡住的任务\nFAKE:{\"status\":\"ready\",\"summary\":\"slow\",\"sleep_ms\":30000}",
        true,
    );
    runtime.tick().await;
    for _ in 0..100 {
        if runtime.worker_count() > 0
            && runtime
                .engine
                .tickets_view()
                .first()
                .map(|ticket| ticket["stage"] == "working")
                .unwrap_or(false)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(runtime.worker_count() > 0, "worker not tracked");
    // Let the Worker's first session event register at the injected clock before jumping time.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let ticket_id = runtime.engine.tickets_view()[0]["id"].as_str().unwrap().to_string();
    // Past stallSeconds but below 2x: warn only.
    bump(&handle, 1.5);
    runtime.tick().await;
    let health = runtime
        .engine
        .health_view()
        .into_iter()
        .find(|item| item["name"] == "executor")
        .unwrap();
    assert_eq!(health["state"], "warn", "{health}");
    assert!(runtime.engine.ticket_view(&ticket_id).unwrap()["reports"]
        .as_array()
        .unwrap()
        .is_empty());
    // Past 2x stallSeconds: stop the Worker and record failed(stalled).
    bump(&handle, 1.0);
    runtime.tick().await;
    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["assignments"][0]["status"], "ended", "{view}");
    assert_eq!(view["assignments"][0]["endReason"], "stalled");
    let report = &view["reports"][0];
    assert_eq!(report["status"], "failed");
    assert!(report["summary"].as_str().unwrap().contains("no progress"), "{report}");
    assert_eq!(view["ticket"]["stage"], "person/failed");
    // The failed result reply reaches the outbox on a later tick.
    for _ in 0..100 {
        runtime.tick().await;
        if state.join("spool/outbox/st.md").is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let out = std::fs::read_to_string(state.join("spool/outbox/st.md")).unwrap_or_default();
    assert!(out.contains("失败"), "{out}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}
