//! F3 regression: Worker event logs live under the trusted state directory, never in the Ticket workdir.
//!
//! A Ticket workdir may be produced by `executor.prepare` from an untrusted repository, so a pre-existing
//! `.runner/events.ndjson` (regular file, symlink or reparse point) must not be created, appended or followed
//! by the runner. The event stream still has to be captured completely under `$FREEHAND_SUPERAGENT_STATE_DIR`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use freehand_superagent::config::{self, SuperAgentConfig};
use freehand_superagent::engine::ReceiveOutcome;
use freehand_superagent::model::*;
use freehand_superagent::runtime::{Runtime, RuntimeOptions};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_freehand-superagent-fakeworker");

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("fh-sa-f3-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn setup(tag: &str) -> (PathBuf, PathBuf, Arc<Runtime>) {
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

fn now_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

/// Accept one localfile request without launching it yet, so the test can tamper with the workdir first
/// (the same window in which `executor.prepare` would fill it from the repository).
fn accept(runtime: &Runtime, body: &str) -> (String, String, PathBuf) {
    let now = now_f64();
    let trigger = Trigger {
        id: format!("localfile:f3-{}", std::process::id()),
        source_id: "localfile".into(),
        thread_keys: vec![format!("localfile:f3-{}", std::process::id())],
        kind: "request".into(),
        actor: "youngwa".into(),
        actor_kind: "human".into(),
        addressed: true,
        body: body.into(),
        raw: json!({"scope": "localfile", "title": "F3 runner events"}),
        at: now,
        received_at: now,
        disposition: "new".into(),
    };
    assert_eq!(runtime.engine.receive_trigger(trigger, now), ReceiveOutcome::Stored);
    let tickets = runtime.engine.tickets_view();
    assert_eq!(tickets.len(), 1, "{tickets:?}");
    let ticket = &tickets[0];
    let id = ticket["id"].as_str().unwrap().to_string();
    let short = ticket["shortName"].as_str().unwrap().to_string();
    let workdir = PathBuf::from(ticket["workdir"].as_str().unwrap());
    assert!(
        workdir.starts_with(runtime.engine.state_dir().join("work")),
        "unexpected test workdir {}",
        workdir.display()
    );
    (id, short, workdir)
}

fn parsed_events(path: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("bad NDJSON {line:?}: {error}")))
        .collect()
}

fn assert_fake_event_stream(events: &[Value], expected_text: &str, expected_summary: &str) {
    assert!(events.len() >= 3, "expected session + text + result, got {events:?}");
    assert_eq!(events.first().unwrap()["type"], "session", "{events:?}");
    let text_at = events
        .iter()
        .position(|event| event["type"] == "text" && event["delta"].as_str().unwrap_or("").contains(expected_text))
        .unwrap_or_else(|| panic!("text event carrying {expected_text:?} missing from {events:?}"));
    let result_at = events
        .iter()
        .position(|event| event["type"] == "result")
        .unwrap_or_else(|| panic!("result event missing from {events:?}"));
    assert!(text_at < result_at, "text must precede result: {events:?}");
    assert_eq!(events.last().unwrap()["type"], "result", "{events:?}");
    assert!(
        events.last().unwrap()["summary"]
            .as_str()
            .unwrap_or("")
            .contains(expected_summary),
        "result summary missing {expected_summary:?}: {events:?}"
    );
    let session = &events.last().unwrap()["session"];
    assert!(
        !session.as_str().unwrap_or("").is_empty(),
        "session/result event malformed: {events:?}"
    );
}

#[cfg(unix)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_dir(target, link).is_ok()
}

#[cfg(not(any(unix, windows)))]
fn try_symlink_dir(_target: &Path, _link: &Path) -> bool {
    false
}

#[tokio::test]
async fn workdir_runner_events_sentinel_is_not_touched_and_events_go_to_state_dir() {
    let (root, state, runtime) = setup("sentinel");
    let (ticket_id, short, workdir) = accept(
        &runtime,
        "F3 sentinel task\nFAKE:{\"status\":\"ready\",\"summary\":\"sentinel safe\",\"echo_task\":true,\"sleep_ms\":20}",
    );

    // An untrusted repository already carries `.runner/events.ndjson` in the prepared Ticket workdir.
    let runner_dir = workdir.join(".runner");
    std::fs::create_dir_all(&runner_dir).unwrap();
    let sentinel_path = runner_dir.join("events.ndjson");
    let sentinel = b"{\"sentinel\":\"repo-owned-do-not-append\"}\n";
    std::fs::write(&sentinel_path, sentinel).unwrap();
    // Also plant a symlinked sibling file: the runner must not even look at the workdir.
    let sibling_marker = root.join("workdir-marker.txt");
    std::fs::write(&sibling_marker, b"untouched").unwrap();

    runtime.run_once().await.unwrap();

    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready", "{view}");
    assert_eq!(view["reports"][0]["summary"], "sentinel safe", "{view}");
    let assignment_id = view["assignments"][0]["id"].as_str().unwrap();
    assert_eq!(view["assignments"][0]["endReason"], "report", "{view}");

    // The workdir's pre-existing event log stays byte-for-byte identical and no other `.runner` file appears.
    assert_eq!(
        std::fs::read(&sentinel_path).unwrap(),
        sentinel,
        "runner appended to the workdir's .runner/events.ndjson"
    );
    let mut entries: Vec<String> = std::fs::read_dir(&runner_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        vec!["events.ndjson".to_string()],
        "unexpected files in workdir .runner"
    );
    assert_eq!(std::fs::read(&sibling_marker).unwrap(), b"untouched");

    // The real stream is under the trusted state directory and holds the complete NDJSON output.
    let events_path = config::runner_events_path(&state, &short, assignment_id);
    assert_eq!(
        events_path,
        state
            .join("log")
            .join("runner")
            .join(&short)
            .join(format!("{assignment_id}.ndjson"))
    );
    assert!(events_path.is_file(), "event log missing at {}", events_path.display());
    assert!(
        events_path.starts_with(state.join("log").join("runner")),
        "event log escaped the state directory: {}",
        events_path.display()
    );
    assert!(
        !events_path.starts_with(&workdir) && !events_path.starts_with(root.join("home")),
        "event log must not live in the workdir or FreeHand home: {}",
        events_path.display()
    );
    let event_text = std::fs::read_to_string(&events_path).unwrap();
    assert!(!event_text.contains("repo-owned-do-not-append"), "{event_text}");
    let events = parsed_events(&events_path);
    assert_fake_event_stream(&events, "F3 sentinel task", "sentinel safe");

    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn workdir_runner_events_symlink_redirection_is_not_followed() {
    let (root, state, runtime) = setup("symlink");
    let (ticket_id, short, workdir) = accept(
        &runtime,
        "F3 symlink task\nFAKE:{\"status\":\"ready\",\"summary\":\"symlink safe\",\"echo_task\":true,\"sleep_ms\":20}",
    );

    // Model a repository-supplied `.runner` reparse point: `.runner` points outside the workdir to a
    // directory the attacker can read. Creating symlinks needs Developer Mode/root on Windows; when the
    // environment refuses, the regular-file sentinel test above still covers the regression.
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let outside_log = outside.join("events.ndjson");
    let outside_sentinel = b"{\"outside\":\"attacker-owned\"}\n";
    std::fs::write(&outside_log, outside_sentinel).unwrap();
    std::fs::create_dir_all(&workdir).unwrap();
    if !try_symlink_dir(&outside, &workdir.join(".runner")) {
        eprintln!("skipping symlink assertions: cannot create directory symlink in this environment");
        drop(runtime);
        let _ = std::fs::remove_dir_all(&root);
        return;
    }

    runtime.run_once().await.unwrap();

    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready", "{view}");
    let assignment_id = view["assignments"][0]["id"].as_str().unwrap();
    assert_eq!(view["assignments"][0]["endReason"], "report", "{view}");

    // The append target outside the workdir is untouched; no event log was created there.
    assert_eq!(
        std::fs::read(&outside_log).unwrap(),
        outside_sentinel,
        "runner followed the workdir .runner symlink"
    );
    let mut outside_entries: Vec<String> = std::fs::read_dir(&outside)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    outside_entries.sort();
    assert_eq!(outside_entries, vec!["events.ndjson".to_string()]);

    // The event stream still lands under the trusted state directory.
    let events_path = config::runner_events_path(&state, &short, assignment_id);
    assert!(events_path.is_file(), "event log missing at {}", events_path.display());
    let events = parsed_events(&events_path);
    assert_fake_event_stream(&events, "F3 symlink task", "symlink safe");

    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn event_log_failure_does_not_break_worker_collection_or_report() {
    // A regular file where the runner needs a directory makes `create_dir_all` fail; the Worker must still
    // run to completion and its Report must still finalise (log write failures are best-effort).
    let (root, state, runtime) = setup("unwritable");
    std::fs::create_dir_all(state.join("log")).unwrap();
    // `log/runner` is a regular file, so the runner cannot create its event directory; the logger's
    // `log/superagent.log` sibling still works.
    std::fs::write(state.join("log").join("runner"), b"not a directory").unwrap();
    let (ticket_id, short, _workdir) = accept(
        &runtime,
        "F3 log failure task\nFAKE:{\"status\":\"ready\",\"summary\":\"log failure safe\",\"echo_task\":true,\"sleep_ms\":20}",
    );

    runtime.run_once().await.unwrap();

    let view = runtime.engine.ticket_view(&ticket_id).unwrap();
    assert_eq!(view["ticket"]["state"], "ended", "{view}");
    assert_eq!(view["ticket"]["outcome"], "ready", "{view}");
    assert_eq!(view["reports"][0]["summary"], "log failure safe", "{view}");
    let assignment_id = view["assignments"][0]["id"].as_str().unwrap();
    assert_eq!(view["assignments"][0]["endReason"], "report", "{view}");
    let events_path = config::runner_events_path(&state, &short, assignment_id);
    assert!(
        !events_path.exists(),
        "event log should be absent when its directory cannot be created"
    );
    assert_eq!(
        std::fs::read(state.join("log").join("runner")).unwrap(),
        b"not a directory"
    );
    drop(runtime);
    let _ = std::fs::remove_dir_all(&root);
}
