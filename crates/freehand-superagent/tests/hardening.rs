//! Regression tests for the second-round review findings: process identity before `kill_tree` (R1/S-3), the
//! task text on stdin instead of argv (R2), bounded Worker output (R3), the per-launch approval gate (S-1) and
//! owner-only state (S-2).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use freehand_superagent::config::{self, SuperAgentConfig};
use freehand_superagent::model::*;
use freehand_superagent::process_id;
use freehand_superagent::runtime::{Runtime, RuntimeOptions};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_freehand-superagent-fakeworker");

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fh-sa-harden-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write_home(home: &Path, extras: Option<&str>) {
    std::fs::create_dir_all(home).unwrap();
    std::fs::write(home.join("auth.json"), "{}").unwrap();
    if let Some(extras) = extras {
        std::fs::write(home.join("extras.json"), extras).unwrap();
    }
}

const DENY_EXTRAS: &str = r#"{"approval":{"enabled":true,"mode":"deny"}}"#;

fn setup(tag: &str, extras: Option<&str>) -> (PathBuf, PathBuf, PathBuf, Arc<Runtime>) {
    let root = temp_dir(tag);
    let state = root.join("state");
    let home = root.join("home");
    std::fs::create_dir_all(&state).unwrap();
    write_home(&home, extras);
    let mut cfg = SuperAgentConfig::default();
    cfg.policy.sources.localfile.allowed = vec!["youngwa".to_string()];
    cfg.executor.freehand_home = Some(home.to_string_lossy().into_owned());
    cfg.executor.timeout_seconds = 30;
    cfg.executor.max_workers = 2;
    cfg.executor.grace_seconds = 1;
    cfg.panel.enabled = false;
    cfg.sources.github.enabled = false;
    config::save_config(&state, &cfg).unwrap();
    let runtime = Runtime::new(RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home.clone(),
        worker_bin: Some(PathBuf::from(FAKE_BIN)),
        assessor: None,
        clock: None,
        yolo: false,
        panel: false,
    })
    .unwrap();
    (root, state, home, runtime)
}

fn drop_trigger(state: &Path, name: &str, body: &str) {
    let inbox = state.join("spool").join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let trigger = json!({
        "actor": "youngwa", "addressed": true, "thread": name, "kind": "request", "body": body
    });
    std::fs::write(inbox.join(format!("{name}.json")), trigger.to_string()).unwrap();
}

fn now_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

/// A long-running process that is definitely not a FreeHand Worker (this test's own child).
fn unrelated_child() -> Child {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("ping");
        command.args(["-n", "60", "127.0.0.1"]);
        command
    } else {
        let mut command = Command::new("sleep");
        command.arg("60");
        command
    };
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group, so `kill_tree` (`kill(-pid)`) reaches it when the test *wants* a kill.
        command.process_group(0);
    }
    command.spawn().expect("spawn an unrelated child process")
}

fn event_kinds(state: &Path) -> Vec<String> {
    let store = freehand_superagent::store::Store::open(&config::db_path(state)).unwrap();
    let kinds: Vec<String> = store
        .conn()
        .prepare("SELECT kind FROM events ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .flatten()
        .collect();
    kinds
}

/// R1/S-3: `recover()` must not kill whatever now happens to own a pid that a running Assignment recorded.
#[tokio::test]
async fn recover_skips_a_pid_that_is_not_the_worker_this_daemon_started() {
    let (root, state, _home, runtime) = setup("stale-pid", Some(DENY_EXTRAS));
    let mut unrelated = unrelated_child();
    let pid = unrelated.id();
    let now = now_f64();
    let trigger = Trigger {
        id: "localfile:stale".into(),
        source_id: "localfile".into(),
        thread_keys: vec!["localfile:stale".into()],
        kind: "request".into(),
        actor: "youngwa".into(),
        actor_kind: "human".into(),
        addressed: true,
        body: "stale pid".into(),
        raw: json!({"scope": "localfile"}),
        at: now,
        received_at: now,
        disposition: "new".into(),
    };
    runtime.engine.receive_trigger(trigger, now);
    let ticket_id = runtime.engine.tickets_view()[0]["id"].as_str().unwrap().to_string();
    let assignment = runtime.engine.pending_assignment(&ticket_id).unwrap();
    runtime.engine.begin_launch(&assignment.id, now).unwrap();
    // The Assignment looks like a Worker that was running when the host went down: the pid in the database
    // now belongs to this test's own `ping`/`sleep` child (no identity recorded, as an older build left it).
    runtime.engine.set_assignment_pid(&assignment.id, pid, None, now);
    assert!(runtime.engine.recover(now + 1.0).unwrap() >= 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        unrelated.try_wait().unwrap().is_none(),
        "recover() killed pid {pid}, which is not a Worker this daemon started"
    );
    assert_eq!(
        runtime.engine.ticket_view(&ticket_id).unwrap()["assignments"][0]["endReason"],
        "host_restarted"
    );
    let _ = unrelated.kill();
    let _ = unrelated.wait();
    drop(runtime);
    let kinds = event_kinds(&state);
    assert!(kinds.iter().any(|kind| kind == "assignment.pid_stale"), "{kinds:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// R1/S-3, positive half: a pid whose recorded identity still matches *is* killed.
#[tokio::test]
async fn recover_kills_a_pid_whose_recorded_identity_still_matches() {
    let (root, _state, _home, runtime) = setup("matching-pid", Some(DENY_EXTRAS));
    let mut worker_command = Command::new(FAKE_BIN);
    worker_command
        .args(["-p", "FAKE:{\"sleep_ms\":60000}"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        worker_command.process_group(0);
    }
    let mut worker = worker_command.spawn().expect("spawn the fake worker");
    let pid = worker.id();
    let identity = process_id::capture(pid).expect("the fake worker must be inspectable");
    let now = now_f64();
    let trigger = Trigger {
        id: "localfile:matching".into(),
        source_id: "localfile".into(),
        thread_keys: vec!["localfile:matching".into()],
        kind: "request".into(),
        actor: "youngwa".into(),
        actor_kind: "human".into(),
        addressed: true,
        body: "matching pid".into(),
        raw: json!({"scope": "localfile"}),
        at: now,
        received_at: now,
        disposition: "new".into(),
    };
    runtime.engine.receive_trigger(trigger, now);
    let ticket_id = runtime.engine.tickets_view()[0]["id"].as_str().unwrap().to_string();
    let assignment = runtime.engine.pending_assignment(&ticket_id).unwrap();
    runtime.engine.begin_launch(&assignment.id, now).unwrap();
    runtime
        .engine
        .set_assignment_pid(&assignment.id, pid, Some(&identity), now);
    runtime.engine.recover(now + 1.0).unwrap();
    let mut killed = false;
    for _ in 0..100 {
        if worker.try_wait().unwrap().is_some() {
            killed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(killed, "recover() left a verified Worker pid {pid} running");
    let _ = worker.kill();
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

/// R2: a task far above the 32,767-character Windows command-line limit still reaches the Worker, and it
/// arrives on stdin — never in argv.
#[tokio::test]
async fn a_task_longer_than_the_windows_command_line_limit_travels_on_stdin() {
    let (root, state, _home, runtime) = setup("long-task", Some(DENY_EXTRAS));
    let padding = "y".repeat(40_000);
    let body = format!(
        "{padding}\nFAKE:{{\"status\":\"ready\",\"summary\":\"long task ok\",\"echo_task\":true,\"argv_echo\":true}}"
    );
    drop_trigger(&state, "long", &body);
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    assert_eq!(tickets[0]["outcome"], "ready", "{tickets:?}");
    let view = runtime.engine.ticket_view(tickets[0]["id"].as_str().unwrap()).unwrap();
    let short = view["ticket"]["shortName"].as_str().unwrap();
    let assignment_id = view["assignments"][0]["id"].as_str().unwrap();
    let events_path = config::runner_events_path(&state, short, assignment_id);
    let events: Vec<Value> = std::fs::read_to_string(&events_path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let echoes: Vec<&str> = events
        .iter()
        .filter(|event| event["type"] == "text")
        .filter_map(|event| event["delta"].as_str())
        .collect();
    assert_eq!(echoes.len(), 2, "echo_task and argv_echo expected: {echoes:?}");
    assert!(
        echoes[0].len() > 40_000,
        "the whole task must reach the Worker on stdin ({} bytes)",
        echoes[0].len()
    );
    assert!(
        echoes[1].len() < 200,
        "argv was {} bytes: {}",
        echoes[1].len(),
        echoes[1]
    );
    assert!(echoes[1].contains("-p -"), "{}", echoes[1]);
    assert!(
        !echoes[1].contains("yyy"),
        "the task text must never be an argument: {}",
        echoes[1]
    );
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

/// R3: a Worker that writes one multi-megabyte line and megabytes of stderr is still collected and reported.
#[tokio::test]
async fn a_flooding_worker_is_bounded_and_still_reported() {
    let (root, state, _home, runtime) = setup("flood", Some(DENY_EXTRAS));
    let body = "flood\nFAKE:{\"status\":\"ready\",\"summary\":\"survived\",\"huge_line_bytes\":3145728,\"stderr_bytes\":8388608}";
    drop_trigger(&state, "flood", body);
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    assert_eq!(tickets[0]["outcome"], "ready", "{tickets:?}");
    let view = runtime.engine.ticket_view(tickets[0]["id"].as_str().unwrap()).unwrap();
    assert_eq!(view["reports"][0]["summary"], "survived");
    let short = view["ticket"]["shortName"].as_str().unwrap();
    let assignment_id = view["assignments"][0]["id"].as_str().unwrap();
    let events_path = config::runner_events_path(&state, short, assignment_id);
    let text = std::fs::read_to_string(&events_path).unwrap();
    let longest = text.lines().map(str::len).max().unwrap_or(0);
    assert!(
        longest < 1_100_000,
        "a 3 MiB line must not be buffered whole into the event log (longest line {longest})"
    );
    assert!(
        std::fs::metadata(&events_path).unwrap().len() < 1_100_000,
        "the truncated flood line must not be appended"
    );
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

/// S-1: the approval gate is re-read before every launch, not only when the daemon starts.
#[tokio::test]
async fn a_gate_that_disappears_after_startup_refuses_the_next_worker() {
    let (root, state, home, runtime) = setup("gate-gone", Some(DENY_EXTRAS));
    // The daemon started with a valid gate; `extras.json` is removed while it runs.
    std::fs::remove_file(home.join("extras.json")).unwrap();
    drop_trigger(
        &state,
        "gone",
        "gate check\nFAKE:{\"status\":\"ready\",\"summary\":\"should not run\"}",
    );
    runtime.run_once().await.unwrap();
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    assert_eq!(
        tickets[0]["state"], "open",
        "the Ticket must not be reported ready: {tickets:?}"
    );
    let view = runtime.engine.ticket_view(tickets[0]["id"].as_str().unwrap()).unwrap();
    assert_eq!(view["assignments"][0]["endReason"], "failed_launch", "{view}");
    assert_eq!(view["reports"][0]["status"], "failed", "{view}");
    let summary = view["reports"][0]["summary"].as_str().unwrap();
    assert!(summary.contains("approval gate is not enforcing"), "{summary}");
    assert!(summary.contains("extras.json"), "{summary}");
    let (state, detail, _) = runtime.engine.health("gate").expect("gate health row");
    assert_eq!(state, "error");
    assert!(detail.contains("extras.json"), "{detail}");
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

/// S-2: the state directory, its database and the log are owner-only even without the panel (`--once`).
#[cfg(unix)]
#[tokio::test]
async fn state_directory_database_and_log_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let (root, state, _home, runtime) = setup("perms", Some(DENY_EXTRAS));
    assert_eq!(
        std::fs::metadata(&state).unwrap().permissions().mode() & 0o777,
        0o700,
        "state directory must be 0700"
    );
    assert_eq!(
        std::fs::metadata(config::db_path(&state)).unwrap().permissions().mode() & 0o777,
        0o600,
        "the database must be 0600"
    );
    runtime.logger.info("permissions check");
    assert_eq!(
        std::fs::metadata(config::log_path(&state))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
        "the log file must be 0600"
    );
    assert_eq!(
        std::fs::metadata(config::log_path(&state).parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700,
        "the log directory must be 0700"
    );
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}
