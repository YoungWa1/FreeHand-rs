//! Ticket semantics aligned with the official prototype (`docs/SuperAgent 接入 FreeHand-rs 设计方案.md` §8.2.3 P0):
//! blocked/failed waits for a person, held automated Inputs, attention lifecycle, retry eligibility, thread rows and
//! thread context, and restart recovery's settled rule.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use freehand_superagent::assess::{AssessInput, Assessment, Assessor};
use freehand_superagent::config::{self, SuperAgentConfig};
use freehand_superagent::engine::ReceiveOutcome;
use freehand_superagent::model::*;
use freehand_superagent::policy::Rule;
use freehand_superagent::runtime::{Runtime, RuntimeOptions};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_freehand-superagent-fakeworker");

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fh-sa-sem-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn setup(tag: &str) -> (PathBuf, PathBuf, Arc<Runtime>) {
    setup_with(tag, PathBuf::from(FAKE_BIN), |_| {})
}

fn setup_with(
    tag: &str,
    worker_bin: PathBuf,
    tweak: impl FnOnce(&mut SuperAgentConfig),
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
    cfg.executor.max_workers = 2;
    cfg.executor.grace_seconds = 1;
    cfg.panel.enabled = false;
    cfg.sources.github.enabled = false;
    tweak(&mut cfg);
    config::save_config(&state, &cfg).unwrap();
    let runtime = Runtime::new(RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home,
        worker_bin: Some(worker_bin),
        assessor: None,
        clock: None,
        yolo: false,
        panel: false,
    })
    .unwrap();
    (root, state, runtime)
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
        raw: json!({"title": "阻塞任务", "thread_kind": "request", "url": "local://demo"}),
        at,
        received_at: at,
        disposition: "new".to_string(),
    }
}

fn only_ticket(runtime: &Runtime) -> Value {
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    tickets[0].clone()
}

fn now_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

#[tokio::test]
async fn blocked_holds_automated_inputs_until_a_person_follows_up() {
    let (root, _state, runtime) = setup("held");
    let blocked = "阻塞的任务\nFAKE:{\"status\":\"blocked\",\"summary\":\"等人类决定\"}";
    let outcome = runtime.engine.receive_trigger(
        trigger("localfile:t1", "demo", "youngwa", "human", true, blocked, now_f64()),
        now_f64(),
    );
    assert_eq!(outcome, ReceiveOutcome::Stored);
    runtime.run_once().await.unwrap();
    let ticket = only_ticket(&runtime);
    assert_eq!(ticket["stage"], "person/blocked", "{ticket}");
    assert_eq!(ticket["waitsForPerson"], true, "{ticket}");
    assert_eq!(ticket["canRetry"], true, "{ticket}");
    let id = ticket["id"].as_str().unwrap().to_string();

    // An automated Input while waiting for a person is recorded but held back (not delivered, no new Assignment).
    let bot = runtime.engine.receive_trigger(
        trigger(
            "localfile:t2",
            "demo",
            "ci-bot",
            "bot",
            false,
            "机器人补充：CI 也失败了",
            now_f64(),
        ),
        now_f64(),
    );
    assert_eq!(bot, ReceiveOutcome::Stored);
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["assignments"].as_array().unwrap().len(), 1, "{view}");
    let held = view["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|input| input["held"] == true)
        .expect("held input missing");
    assert_eq!(held["human"], false, "{held}");
    assert!(held["assignmentId"].is_null(), "{held}");
    assert_eq!(view["ticket"]["stage"], "person/blocked", "{view}");

    // A person's follow-up lifts the wait: the held Input is released with the new Assignment.
    let human = "人类跟进：用 main 分支\nFAKE:{\"status\":\"ready\",\"summary\":\"完成\"}";
    let resumed = runtime.engine.receive_trigger(
        trigger("localfile:t3", "demo", "youngwa", "human", true, human, now_f64()),
        now_f64(),
    );
    assert_eq!(resumed, ReceiveOutcome::Stored);
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["ticket"]["waitsForPerson"], false, "{view}");
    assert_eq!(view["ticket"]["stage"], "working/queued", "{view}");
    assert!(
        view["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|input| input["held"] == false),
        "{view}"
    );
    runtime.run_once().await.unwrap();
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready", "{view}");
    let second = view["assignments"][1]["id"].as_str().unwrap();
    let delivered: Vec<&str> = view["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|input| input["assignmentId"] == second)
        .filter_map(|input| input["kind"].as_str())
        .collect();
    assert_eq!(delivered, vec!["trigger", "trigger"], "{view}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn attention_answers_when_present_and_clears_on_a_ready_report() {
    let (root, _state, runtime) = setup("attention");
    let question = "需要选分支\nFAKE:{\"status\":\"blocked\",\"summary\":\"卡住了\",\"question\":\"用哪个分支发布？\"}";
    runtime.engine.receive_trigger(
        trigger("localfile:q1", "att", "youngwa", "human", true, question, now_f64()),
        now_f64(),
    );
    runtime.run_once().await.unwrap();
    let ticket = only_ticket(&runtime);
    assert_eq!(ticket["stage"], "person/answer", "{ticket}");
    assert_eq!(ticket["attention"]["question"], "用哪个分支发布？", "{ticket}");
    assert_eq!(ticket["waitsForPerson"], true, "{ticket}");
    let id = ticket["id"].as_str().unwrap().to_string();

    let answer = "人类回答：main\nFAKE:{\"status\":\"ready\",\"summary\":\"完成\"}";
    runtime.engine.receive_trigger(
        trigger("localfile:q2", "att", "youngwa", "human", true, answer, now_f64()),
        now_f64(),
    );
    runtime.run_once().await.unwrap();
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready", "{view}");
    assert!(view["ticket"]["attention"].is_null(), "{view}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn retry_is_limited_to_waiting_blocked_or_failed_without_follow_up() {
    let (root, _state, runtime) = setup("retry");
    let waiting = "等待的任务\nFAKE:{\"status\":\"waiting\",\"summary\":\"等回复\"}";
    runtime.engine.receive_trigger(
        trigger("localfile:w1", "wait", "youngwa", "human", true, waiting, now_f64()),
        now_f64(),
    );
    runtime.run_once().await.unwrap();
    let waiting_ticket = runtime
        .engine
        .tickets_view()
        .into_iter()
        .find(|ticket| ticket["originTrigger"] == "localfile:w1")
        .unwrap();
    assert_eq!(waiting_ticket["stage"], "idle", "{waiting_ticket}");
    assert_eq!(waiting_ticket["canRetry"], false, "{waiting_ticket}");
    let waiting_id = waiting_ticket["id"].as_str().unwrap().to_string();
    let error = runtime.engine.retry_ticket(&waiting_id, now_f64()).unwrap_err();
    assert!(error.contains("不可重试"), "{error}");

    let blocked = "受阻的任务\nFAKE:{\"status\":\"blocked\",\"summary\":\"需要帮助\"}";
    runtime.engine.receive_trigger(
        trigger("localfile:b1", "block", "youngwa", "human", true, blocked, now_f64()),
        now_f64(),
    );
    runtime.run_once().await.unwrap();
    let blocked_ticket = runtime
        .engine
        .tickets_view()
        .into_iter()
        .find(|ticket| ticket["originTrigger"] == "localfile:b1")
        .unwrap();
    assert_eq!(blocked_ticket["stage"], "person/blocked", "{blocked_ticket}");
    assert_eq!(blocked_ticket["canRetry"], true, "{blocked_ticket}");
    let blocked_id = blocked_ticket["id"].as_str().unwrap().to_string();
    // The retry opens a fresh Assignment; the fake Worker's default report is ready.
    let new_assignment = runtime.engine.retry_ticket(&blocked_id, now_f64()).unwrap();
    runtime.run_once().await.unwrap();
    let view = runtime.engine.ticket_view(&blocked_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready", "{view}");
    assert_eq!(view["assignments"][1]["id"], new_assignment.as_str(), "{view}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn failed_launch_shows_delivery_failure_and_allows_retry() {
    let root = temp_dir("delivery");
    let not_executable = root.join("not-an-executable.txt");
    std::fs::write(&not_executable, "not a program").unwrap();
    let (_root, _state, runtime) = setup_with("delivery-run", not_executable, |_| {});
    runtime.engine.receive_trigger(
        trigger(
            "localfile:d1",
            "deliver",
            "youngwa",
            "human",
            true,
            "交付任务",
            now_f64(),
        ),
        now_f64(),
    );
    runtime.run_once().await.unwrap();
    let ticket = only_ticket(&runtime);
    assert_eq!(ticket["state"], "open", "{ticket}");
    assert_eq!(ticket["stage"], "person/delivery", "{ticket}");
    assert!(ticket["delivery"]["error"].is_string(), "{ticket}");
    assert_eq!(ticket["canRetry"], true, "{ticket}");
    let id = ticket["id"].as_str().unwrap().to_string();
    runtime.engine.retry_ticket(&id, now_f64()).unwrap();
    let view = runtime.engine.ticket_view(&id).unwrap();
    assert_eq!(view["assignments"][1]["status"], "pending", "{view}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

struct CapturingAssessor {
    matched: Vec<String>,
    last: Mutex<Option<String>>,
    calls: AtomicUsize,
}

impl Assessor for CapturingAssessor {
    fn assess<'a>(
        &'a self,
        input: &'a AssessInput,
    ) -> Pin<Box<dyn Future<Output = Result<Assessment, String>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let snapshot = format!(
            "trigger={}\ncontext={}",
            input.trigger_summary,
            input.thread_context.join(" || ")
        );
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
        let matched = self.matched.clone();
        Box::pin(async move {
            Ok(Assessment {
                matched_rules: matched,
                verdict: "accept".into(),
                intent: "clear".into(),
            })
        })
    }
}

fn setup_assessor(
    tag: &str,
    tweak: impl FnOnce(&mut SuperAgentConfig),
    assessor: Arc<dyn Assessor>,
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
    cfg.executor.max_workers = 2;
    cfg.executor.grace_seconds = 1;
    cfg.panel.enabled = false;
    cfg.sources.github.enabled = false;
    tweak(&mut cfg);
    config::save_config(&state, &cfg).unwrap();
    let runtime = Runtime::new(RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home,
        worker_bin: Some(PathBuf::from(FAKE_BIN)),
        assessor: Some(assessor),
        clock: None,
        yolo: false,
        panel: false,
    })
    .unwrap();
    (root, state, runtime)
}

#[tokio::test]
async fn threads_are_recorded_and_their_context_reaches_assessment_and_panel() {
    let assessor = Arc::new(CapturingAssessor {
        matched: vec!["fix".into()],
        last: Mutex::new(None),
        calls: AtomicUsize::new(0),
    });
    let (root, state, runtime) = setup_assessor(
        "threads",
        |cfg| {
            cfg.policy.rules.push(Rule {
                id: "fix".into(),
                title: "修复登录".into(),
                when: "修复登录 bug".into(),
                instructions: "只改登录代码".into(),
                enabled: true,
            });
            cfg.eval.accept_mode = AcceptMode::Observe;
        },
        assessor.clone() as Arc<dyn Assessor>,
    );
    // Local outbox history that the Thread context should carry into assessment.
    let outbox = state.join("spool").join("outbox");
    std::fs::create_dir_all(&outbox).unwrap();
    std::fs::write(outbox.join("demo.md"), "上一轮对话：请修复登录问题，分支用 main。").unwrap();

    let at = now_f64();
    runtime.engine.receive_trigger(
        trigger("localfile:ev1", "demo", "youngwa", "human", false, "修复登录 bug", at),
        at,
    );
    let thread = runtime.engine.thread("localfile:demo").expect("thread row missing");
    assert_eq!(thread.source_id, "localfile");
    assert_eq!(thread.last_at, at);
    assert_eq!(thread.meta["lastTrigger"], "localfile:ev1");

    runtime.run_once().await.unwrap();
    assert_eq!(assessor.calls.load(Ordering::SeqCst), 1);
    let captured = assessor.last.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap();
    assert!(captured.contains("上一轮对话：请修复登录问题"), "{captured}");
    assert!(captured.contains("localfile:demo"), "{captured}");

    // An explicit Ticket on another Thread exposes the Thread row, its subscriptions and its context in the panel.
    let explicit = "点名任务\nFAKE:{\"status\":\"ready\",\"summary\":\"完成\"}";
    runtime.engine.receive_trigger(
        trigger("localfile:ex1", "demo2", "youngwa", "human", true, explicit, now_f64()),
        now_f64(),
    );
    runtime.run_once().await.unwrap();
    let ticket = runtime
        .engine
        .tickets_view()
        .into_iter()
        .find(|ticket| ticket["originTrigger"] == "localfile:ex1")
        .expect("explicit ticket missing");
    let id = ticket["id"].as_str().unwrap().to_string();
    let view = runtime.engine.ticket_view(&id).unwrap();
    let threads = view["threads"].as_array().expect("threads missing");
    assert_eq!(threads.len(), 1, "{view}");
    assert_eq!(threads[0]["key"], "localfile:demo2", "{view}");
    assert_eq!(threads[0]["subscriptions"], json!([id.clone()]), "{view}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}
