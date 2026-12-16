//! `limits.py`: the branches, the cache and the installer contract, driven without installing anything.
//!
//! The expected JSON strings and numbers come from running the upstream Python (`freehand.limits`) against the same
//! inputs: the `missing`/`error`/`signed_out` shapes, the window clamping rules, the fixed npm argv and the copy of
//! every refusal. Only the `ok` branch needs the probe to be injected, which is what [`limits::chatgpt_with`] is for;
//! the real entry points are exercised too, and on a machine without codex they answer `missing` — never a made-up
//! success.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde_json::{json, Map, Value};

use freehand_workbench::limits;

/// The cache is process-global (`limits._cache`), so the cases that drive it must not interleave: Rust runs the
/// tests of one binary on several threads.
fn cache_guard() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn snapshot(value: Value) -> Map<String, Value> {
    object(value)
}

/// One `account/rateLimits/read` reply pair, the way `_rpc` returns them.
fn replies(limits: Value) -> Vec<Value> {
    vec![json!({"id": 0}), limits]
}

fn chatgpt(replies: Vec<Value>) -> Value {
    let codex = Path::new("codex");
    let mut runner = |_: &Path| Ok(replies.clone());
    limits::chatgpt_with(Some(codex), Some(Path::new("npm")), &mut runner)
}

// ----------------------------------------------------------------------------------------------------------------------
// Constants and the window rules (`limits.chatgpt`)

#[test]
fn the_copy_constants_are_the_upstream_ones() {
    assert_eq!(limits::CODEX_TIMEOUT_S, 15);
    assert_eq!(limits::INSTALL_TIMEOUT_S, 300);
    assert_eq!(limits::CACHE_S, 60.0);
    assert_eq!(limits::CODEX_INSTALL, "npm install -g @openai/codex");
    assert_eq!(limits::CODEX_LOGIN, "codex login");
    assert_eq!(limits::USAGE_URL, "https://chatgpt.com/settings/usage");
}

#[test]
fn windows_clamp_percent_and_leave_non_positive_minutes_and_resets_null() {
    let normal = snapshot(json!({
        "primary": {"usedPercent": 4.0, "windowDurationMins": 300, "resetsAt": 1796487151.0},
        "secondary": {"usedPercent": 41.5, "windowDurationMins": 10080, "resetsAt": 1797074431.0},
    }));
    assert_eq!(
        serde_json::to_string(&limits::codex_windows(&normal)).unwrap(),
        r#"[{"id":"primary","used_percent":4.0,"minutes":300,"resets_at":1796487151.0},{"id":"secondary","used_percent":41.5,"minutes":10080,"resets_at":1797074431.0}]"#
    );

    // `max(0, min(100, …))`, and `minutes`/`resets_at` only when positive (upstream's own expectations).
    let clamp = snapshot(json!({
        "primary": {"usedPercent": -3, "windowDurationMins": 0, "resetsAt": 0},
        "secondary": {"usedPercent": 140.25, "windowDurationMins": -5, "resetsAt": -1},
    }));
    assert_eq!(
        serde_json::to_string(&limits::codex_windows(&clamp)).unwrap(),
        r#"[{"id":"primary","used_percent":0.0,"minutes":null,"resets_at":null},{"id":"secondary","used_percent":100.0,"minutes":null,"resets_at":null}]"#
    );

    // Only `primary`/`secondary`, and only with a numeric `usedPercent`.
    let skip = snapshot(json!({
        "primary": {"usedPercent": "x"},
        "secondary": {"usedPercent": 10},
        "tertiary": {"usedPercent": 5},
    }));
    assert_eq!(
        serde_json::to_string(&limits::codex_windows(&skip)).unwrap(),
        r#"[{"id":"secondary","used_percent":10.0,"minutes":null,"resets_at":null}]"#
    );
    assert_eq!(limits::codex_windows(&snapshot(json!({}))), Vec::<Value>::new());
    assert_eq!(
        limits::codex_windows(&snapshot(json!({"planType": "plus"}))),
        Vec::<Value>::new()
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The five reply states (`limits._rpc.reply`)

#[test]
fn no_codex_is_the_upstream_missing_shape() {
    // `find_codex()` is None and `find_npm()` is None: the page gets the install/login instructions, no windows.
    let mut never_called = |_: &Path| panic!("the RPC must not run when codex is missing");
    let missing = limits::chatgpt_with(None, None, &mut never_called);
    assert_eq!(
        serde_json::to_string(&missing).unwrap(),
        r#"{"source":"Codex CLI","manage":"https://chatgpt.com/settings/usage","service":"ChatGPT plan","state":"missing","install":"npm install -g @openai/codex","login":"codex login","can_install":false}"#
    );
    // `can_install` is exactly `find_npm() is not None`.
    let npm = Path::new("npm");
    let with_npm = limits::chatgpt_with(None, Some(npm), &mut never_called);
    assert_eq!(with_npm["can_install"], true);
    assert!(with_npm.get("windows").is_none());
    assert!(with_npm.get("plan").is_none());
}

#[test]
fn an_rpc_failure_is_the_error_state_with_the_first_200_characters() {
    let codex = Path::new("codex");
    let mut runner = |_: &Path| Err("the app server closed before it answered".to_string());
    let reply = limits::chatgpt_with(Some(codex), None, &mut runner);
    assert_eq!(reply["state"], "error");
    assert_eq!(reply["detail"], "the app server closed before it answered");
    assert!(
        reply.get("login").is_none(),
        "the RPC-failure branch carries no login hint"
    );
}

#[test]
fn ok_reads_the_limits_by_limit_id_with_the_upstream_key_order() {
    let reply = chatgpt(replies(json!({"id": 2, "result": {"rateLimitsByLimitId": {"codex": {
        "primary": {"usedPercent": 4.0, "windowDurationMins": 300, "resetsAt": 1796487151.0},
        "secondary": {"usedPercent": 41.5, "windowDurationMins": 10080, "resetsAt": 1797074431.0},
        "planType": "plus"
    }}}})));
    assert_eq!(
        serde_json::to_string(&reply).unwrap(),
        r#"{"source":"Codex CLI","manage":"https://chatgpt.com/settings/usage","service":"ChatGPT plan","state":"ok","plan":"plus","windows":[{"id":"primary","used_percent":4.0,"minutes":300,"resets_at":1796487151.0},{"id":"secondary","used_percent":41.5,"minutes":10080,"resets_at":1797074431.0}]}"#
    );
}

#[test]
fn ok_falls_back_to_the_flat_rate_limits_object() {
    let reply = chatgpt(replies(json!({"id": 2, "result": {"rateLimits": {
        "primary": {"usedPercent": 1.25, "windowDurationMins": 60, "resetsAt": 1796480000},
        "planType": "pro"
    }}})));
    assert_eq!(reply["state"], "ok");
    assert_eq!(reply["plan"], "pro");
    assert_eq!(
        serde_json::to_string(&reply["windows"]).unwrap(),
        r#"[{"id":"primary","used_percent":1.25,"minutes":60,"resets_at":1796480000.0}]"#
    );
}

#[test]
fn a_401_style_error_is_signed_out_and_keeps_the_login_hint() {
    let reply = chatgpt(replies(
        json!({"id": 2, "error": {"message": "HTTP 401 Unauthorized: bad token"}}),
    ));
    assert_eq!(
        serde_json::to_string(&reply).unwrap(),
        r#"{"source":"Codex CLI","manage":"https://chatgpt.com/settings/usage","service":"ChatGPT plan","state":"signed_out","login":"codex login","detail":"HTTP 401 Unauthorized: bad token"}"#
    );

    // The other three signed-out words, and only the first line of a multi-line message.
    for (message, detail) in [
        ("You are not logged in.\nRun codex login.", "You are not logged in."),
        ("unauthorized", "unauthorized"),
        ("Auth token expired", "Auth token expired"),
    ] {
        let reply = chatgpt(replies(json!({"id": 2, "error": {"message": message}})));
        assert_eq!(reply["state"], "signed_out", "{message}");
        assert_eq!(reply["login"], "codex login");
        assert_eq!(reply["detail"], detail);
    }
}

#[test]
fn any_other_rpc_error_is_error_with_the_login_hint() {
    let reply = chatgpt(replies(json!({"id": 2, "error": {"message": "Internal server error"}})));
    assert_eq!(reply["state"], "error");
    assert_eq!(reply["login"], "codex login");
    assert_eq!(reply["detail"], "Internal server error");
    // An empty message keeps the upstream empty detail, not a made-up sentence.
    let reply = chatgpt(replies(json!({"id": 2, "error": {}})));
    assert_eq!(reply["detail"], "");
}

#[test]
fn an_account_without_windows_is_an_error() {
    let reply = chatgpt(replies(
        json!({"id": 2, "result": {"rateLimits": {"planType": "plus"}}}),
    ));
    assert_eq!(
        serde_json::to_string(&reply).unwrap(),
        r#"{"source":"Codex CLI","manage":"https://chatgpt.com/settings/usage","service":"ChatGPT plan","state":"error","detail":"Codex returned no limits for this account."}"#
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The cache and the 60-second window (`limits.read`)

#[test]
fn read_caches_for_sixty_seconds_and_fresh_refetches() {
    let _guard = cache_guard();
    limits::clear_cache();
    let mut calls = 0;
    let first = limits::read_with("chatgpt", false, 100.0, &mut || {
        calls += 1;
        json!({"state": "ok", "plan": "plus"})
    })
    .expect("a reader exists for chatgpt");
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        r#"{"state":"ok","plan":"plus","checked":100.0}"#
    );
    assert_eq!(calls, 1);

    // Inside the window the cached object comes back, old `checked` included, and the service is not asked again.
    let mut forbidden = || {
        calls += 1;
        json!({"state": "ok"})
    };
    let second = limits::read_with("chatgpt", false, 120.0, &mut forbidden).expect("cached");
    assert_eq!(second, first);
    assert_eq!(calls, 1, "no second read inside CACHE_S");

    // At the boundary (>= 60s) it refetches.
    let mut again = 0;
    let third = limits::read_with("chatgpt", false, 160.0, &mut || {
        again += 1;
        json!({"state": "ok", "plan": "pro"})
    })
    .expect("refetched");
    assert_eq!(third["checked"], 160.0);
    assert_eq!(again, 1);

    // `fresh=True` skips the cache and overwrites it.
    let fourth = limits::read_with("chatgpt", true, 161.0, &mut || json!({"state": "missing"})).expect("fresh read");
    assert_eq!(fourth["checked"], 161.0);
    assert_eq!(fourth["state"], "missing");

    // A service without a reader is `None`, and the reader is never consulted.
    let mut called = false;
    assert!(limits::read_with("anthropic", false, 100.0, &mut || {
        called = true;
        json!({})
    })
    .is_none());
    assert!(!called);
}

#[test]
fn install_clears_the_cache_and_refuses_a_service_without_an_installer() {
    let _guard = cache_guard();
    limits::clear_cache();
    let mut first = 0;
    limits::read_with("chatgpt", false, 100.0, &mut || {
        first += 1;
        json!({"state": "missing"})
    })
    .expect("cached");
    assert_eq!(first, 1);

    // `install()` pops the cache whatever the installer returns (`limits.install`).
    let mut installer = || json!({"ok": false, "detail": "boom"});
    let result = limits::install_with("chatgpt", &mut installer);
    assert_eq!(result, json!({"ok": false, "detail": "boom"}));

    let mut second = 0;
    limits::read_with("chatgpt", false, 150.0, &mut || {
        second += 1;
        json!({"state": "ok"})
    })
    .expect("cached");
    assert_eq!(second, 1, "the cache was dropped before the install finished");

    // No installer for the service: the fixed upstream sentence, and no cache touch.
    assert_eq!(
        serde_json::to_string(&limits::install("anthropic")).unwrap(),
        r#"{"ok":false,"detail":"Nothing to install for this service."}"#
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The installer (`limits.install_codex`)

#[test]
fn install_codex_without_npm_is_the_upstream_sentence() {
    let mut never = |_: &Path, _: &[&str]| panic!("no process without npm");
    assert_eq!(
        serde_json::to_string(&limits::install_codex_with(None, &mut never)).unwrap(),
        r#"{"ok":false,"detail":"npm was not found. Install Node.js first, then try again."}"#
    );
}

#[test]
fn install_codex_runs_the_fixed_argv_and_reports_the_output_tail() {
    let npm = Path::new("npm");
    let mut argv: Vec<String> = Vec::new();
    let mut run = |_: &Path, arguments: &[&str]| {
        argv = arguments.iter().map(|value| (*value).to_string()).collect();
        Ok(limits::InstallOutcome::Done(limits::InstallRun {
            code: 0,
            stdout: "all done".to_string(),
            stderr: String::new(),
        }))
    };
    let reply = limits::install_codex_with(Some(npm), &mut run);
    assert_eq!(argv, vec!["install", "-g", "@openai/codex"], "the command is fixed");
    // `ok = rc == 0 and find_codex() is not None`: this machine's probe decides, never a hard-coded true.
    assert_eq!(reply["ok"], limits::find_codex().is_some());
    assert_eq!(reply["detail"], "all done");

    // Only the last six lines, which is what the page shows.
    let mut tail_run = |_: &Path, _: &[&str]| {
        Ok(limits::InstallOutcome::Done(limits::InstallRun {
            code: 1,
            stdout: String::new(),
            stderr: "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\n".to_string(),
        }))
    };
    let reply = limits::install_codex_with(Some(npm), &mut tail_run);
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["detail"], "l3\nl4\nl5\nl6\nl7\nl8");
}

#[test]
fn install_codex_reports_a_timeout_and_an_os_error() {
    let npm = Path::new("npm");
    let mut timeout = |_: &Path, _: &[&str]| Ok(limits::InstallOutcome::TimedOut);
    assert_eq!(
        serde_json::to_string(&limits::install_codex_with(Some(npm), &mut timeout)).unwrap(),
        r#"{"ok":false,"detail":"The installation did not finish in time."}"#
    );
    let mut failed = |_: &Path, _: &[&str]| Err("permission denied".to_string());
    assert_eq!(
        serde_json::to_string(&limits::install_codex_with(Some(npm), &mut failed)).unwrap(),
        r#"{"ok":false,"detail":"permission denied"}"#
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The real probes on this machine

#[test]
fn the_real_read_answers_missing_when_codex_is_absent() {
    let _guard = cache_guard();
    if limits::find_codex().is_some() {
        // A machine with Codex cannot be asserted as missing; every branch is pinned through the injection above.
        return;
    }
    limits::clear_cache();
    let reply = limits::read("chatgpt", true).expect("chatgpt has a reader");
    assert_eq!(reply["state"], "missing");
    assert_eq!(reply["source"], "Codex CLI");
    assert_eq!(reply["service"], "ChatGPT plan");
    assert!(reply["checked"].is_f64());
    assert_eq!(limits::find_npm().is_some(), reply["can_install"]);
    assert!(limits::read("anthropic", true).is_none());
}

#[test]
fn found_paths_are_real_files() {
    for path in [limits::find_codex(), limits::find_npm()].into_iter().flatten() {
        assert!(path.is_file(), "{} is not a file", path.display());
    }
}
