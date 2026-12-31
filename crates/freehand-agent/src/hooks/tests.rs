use super::*;

fn settings(dir: &Path, hooks: Value) -> PathBuf {
    let path = dir.join("config.json");
    std::fs::write(&path, serde_json::to_vec(&json!({ "hooks": hooks })).unwrap()).unwrap();
    path
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "freehand-hooks-{tag}-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn configured_accepts_a_string_an_object_and_a_list() {
    let dir = temp_dir("configured");
    let path = settings(
        &dir,
        json!({
            "pre_bash": "echo one",
            "post_bash": {"command": " echo two ", "timeout_s": 0.1},
            "post_turn": [{"command": "echo three", "timeout_s": 500}, {"nope": 1}],
        }),
    );
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    assert_eq!(
        hooks.configured("pre_bash"),
        vec![HookSpec {
            command: "echo one".into(),
            timeout_s: 15.0
        }]
    );
    assert_eq!(
        hooks.configured("post_bash"),
        vec![HookSpec {
            command: "echo two".into(),
            timeout_s: 1.0
        }]
    );
    assert_eq!(
        hooks.configured("post_turn"),
        vec![HookSpec {
            command: "echo three".into(),
            timeout_s: 120.0
        }]
    );
    assert!(hooks.configured("on_session_start").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn a_blocking_hook_refuses_with_its_stderr_and_stops_the_chain() {
    let dir = temp_dir("pre");
    let path = settings(&dir, json!({ "pre_bash": ["echo no 1>&2 & exit /b 3", "echo second"] }));
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    assert_eq!(hooks.pre_bash("rm -rf /").as_deref(), Some("no"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn an_observational_hook_cannot_refuse_and_still_runs() {
    let dir = temp_dir("post");
    let marker = dir.join("seen.txt");
    let command = "type nul > seen.txt & exit /b 3".to_string();
    let path = settings(&dir, json!({ "post_bash": [command] }));
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    hooks.post_bash("echo hi", 7, 0.25);
    assert!(marker.is_file(), "the observation ran even though it exits 3");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn a_large_event_does_not_block_a_hook_that_never_reads_stdin() {
    let dir = temp_dir("large");
    let path = settings(&dir, json!({ "pre_bash": [{"command": "exit /b 0", "timeout_s": 5}] }));
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    let started = std::time::Instant::now();
    assert_eq!(hooks.pre_bash(&"x".repeat(1_000_000)), None);
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn a_background_process_does_not_keep_a_hook_waiting() {
    let dir = temp_dir("background");
    let path = settings(
        &dir,
        json!({ "pre_bash": [{"command": "start /b ping -n 6 127.0.0.1 >nul & exit /b 0", "timeout_s": 6}] }),
    );
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    let started = std::time::Instant::now();
    assert_eq!(hooks.pre_bash("echo hi"), None);
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn a_timeout_is_the_source_text_for_a_blocking_hook() {
    let dir = temp_dir("timeout");
    let path = settings(
        &dir,
        json!({
            "pre_bash": {"command": "ping -n 6 127.0.0.1 >nul", "timeout_s": 1}
        }),
    );
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    assert_eq!(hooks.pre_bash("x").as_deref(), Some("hook timed out after 1s"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_timed_out_hook_kills_its_process_tree() {
    let dir = temp_dir("tree-timeout");
    let path = settings(
        &dir,
        json!({
            "pre_bash": {"command": "sleep 30 & echo $! > grandchild.pid; wait", "timeout_s": 1}
        }),
    );
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    assert_eq!(hooks.pre_bash("x").as_deref(), Some("hook timed out after 1s"));
    let pid_text = std::fs::read_to_string(dir.join("grandchild.pid")).expect("the grandchild pid was written");
    let pid: i32 = pid_text.trim().parse().expect("numeric pid");
    let mut alive = true;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        // SAFETY: signal 0 only probes whether the pid exists; no pointers or Rust memory are involved.
        let exists = unsafe { libc::kill(pid, 0) } == 0;
        if !exists {
            alive = false;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if alive {
        let mut killer = Command::new("kill");
        killer.args(["-9", &pid.to_string()]);
        freehand_core::win::hide_console(&mut killer);
        let _ = killer.status();
    }
    assert!(!alive, "the grandchild sleep {pid} survived the hook timeout");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn status_line_spec_parses_strings_objects_and_falls_back_to_footer_command() {
    assert_eq!(
        status_line_spec(&json!("  echo hi  ")),
        Some(StatusLineSpec {
            command: "echo hi".into(),
            timeout_s: DEFAULT_FOOTER_TIMEOUT_S,
            refresh_s: None,
        })
    );
    assert_eq!(
        status_line_spec(&json!({"command": "python3 line.py", "timeout_s": 2.5, "refresh_s": 30})),
        Some(StatusLineSpec {
            command: "python3 line.py".into(),
            timeout_s: 2.5,
            refresh_s: Some(30.0),
        })
    );
    assert_eq!(status_line_spec(&json!({"command": "   "})), None);
    assert_eq!(
        status_line_spec(&json!({"command": "echo ok", "timeout_s": "bad", "refresh_s": -5})),
        Some(StatusLineSpec {
            command: "echo ok".into(),
            timeout_s: DEFAULT_FOOTER_TIMEOUT_S,
            refresh_s: None,
        })
    );
    // The boolean status_line of a session's own config is not a command.
    assert_eq!(status_line_spec(&json!(true)), None);
    let settings = json!({"status_line": null, "footer_command": {"command": "echo legacy", "timeout_s": 1.0}});
    assert_eq!(
        status_line_spec_from_settings(&settings),
        Some(StatusLineSpec {
            command: "echo legacy".into(),
            timeout_s: 1.0,
            refresh_s: None,
        })
    );
    // timeout clamps between 0.1 and 120 seconds.
    assert_eq!(
        status_line_spec(&json!({"command": "x", "timeout_s": 0}))
            .unwrap()
            .timeout_s,
        0.1
    );
    assert_eq!(
        status_line_spec(&json!({"command": "x", "timeout_s": 500}))
            .unwrap()
            .timeout_s,
        120.0
    );
}

#[test]
fn periodic_status_refresh_has_a_one_second_floor() {
    for (raw, expected) in [(0.001, Some(1.0)), (0.0, None), (-1.0, None), (2.5, Some(2.5))] {
        for key in ["footer_command", "status_line"] {
            let settings = json!({ key: {"command": "echo ok", "refresh_s": raw} });
            assert_eq!(
                status_line_spec_from_settings(&settings).unwrap().refresh_s,
                expected,
                "{key} with refresh_s={raw}"
            );
        }
    }
}

#[test]
fn status_line_settings_do_not_change_existing_hook_timeouts() {
    let dir = temp_dir("hook-timeouts");
    let path = dir.join("config.json");
    let timeouts: Vec<Value> = [json!(0), json!(-5), json!(0.2), json!(10), json!(300), json!("invalid")]
        .into_iter()
        .map(|t| json!({"command": "echo ok", "timeout_s": t}))
        .collect();
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"hooks": {"post_turn": timeouts}})).unwrap(),
    )
    .unwrap();
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    let got: Vec<f64> = hooks
        .configured("post_turn")
        .into_iter()
        .map(|spec| spec.timeout_s)
        .collect();
    assert_eq!(got, vec![1.0, 1.0, 1.0, 10.0, 120.0, 15.0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn status_line_takes_the_first_line_and_clears_on_error_timeout_or_empty() {
    let dir = temp_dir("status-run");
    let script = dir.join("line.cmd");
    let state = dir.join("state.txt");
    std::fs::write(
        &script,
        "@echo off\r\nset /p data=\r\necho got %data%\r\necho ignored-second-line\r\n",
    )
    .unwrap();
    let spec = StatusLineSpec {
        command: script.display().to_string(),
        timeout_s: 5.0,
        refresh_s: None,
    };
    let mut payload = Map::new();
    payload.insert("model".into(), json!("gpt-6.1-sol"));
    let line = run_status_line_command(&spec, &payload, &dir).expect("exit 0 prints a line");
    assert!(line.starts_with("got {"), "payload reached stdin: {line}");
    assert!(line.contains("\"model\":\"gpt-6.1-sol\""), "payload JSON: {line}");
    assert!(!line.contains("ignored-second-line"));

    // Non-zero exit shows nothing.
    std::fs::write(&script, "@echo off\r\necho ignored error output\r\nexit /b 2\r\n").unwrap();
    assert_eq!(run_status_line_command(&spec, &payload, &dir), None);

    // Empty output shows nothing.
    std::fs::write(&script, "@echo off\r\necho.\r\n").unwrap();
    assert_eq!(run_status_line_command(&spec, &payload, &dir), None);

    // A timeout shows nothing.
    let slow = StatusLineSpec {
        command: "ping -n 6 127.0.0.1 >nul".into(),
        timeout_s: 0.2,
        refresh_s: None,
    };
    let started = Instant::now();
    assert_eq!(run_status_line_command(&slow, &payload, &dir), None);
    assert!(started.elapsed() < Duration::from_secs(3));
    let _ = state;
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn status_line_manager_runs_asynchronously_and_clears_on_failure() {
    let dir = temp_dir("status-manager");
    let script = dir.join("line.cmd");
    std::fs::write(&script, "@echo off\r\necho m=gpt tok=12\r\n").unwrap();
    let settings_path = dir.join("config.json");
    let config = json!({
        "status_line": {"command": script.display().to_string(), "timeout_s": 5.0}
    });
    std::fs::write(&settings_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let updates = Arc::new(AtomicU64::new(0));
    let updates_cb = Arc::clone(&updates);
    let manager = StatusLineCommand::new(
        settings_path.clone(),
        dir.clone(),
        Box::new(|| {
            let mut map = Map::new();
            map.insert("model".into(), json!("gpt"));
            map
        }),
        Box::new(move || {
            updates_cb.fetch_add(1, Ordering::SeqCst);
        }),
        Box::new(|| true),
    );
    let started = Instant::now();
    manager.trigger();
    assert!(started.elapsed() < Duration::from_millis(500), "trigger never blocks");
    let deadline = Instant::now() + Duration::from_secs(5);
    while manager.line().as_deref() != Some("m=gpt tok=12") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(manager.line().as_deref(), Some("m=gpt tok=12"));
    assert!(updates.load(Ordering::SeqCst) >= 1);

    // A failing command clears the line.
    std::fs::write(&script, "@echo off\r\nexit /b 1\r\n").unwrap();
    manager.trigger();
    let deadline = Instant::now() + Duration::from_secs(5);
    while manager.line().is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(manager.line(), None);
    manager.close();
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.0 (#544/#875): `on_session_end` is the fifth event, and it is observational like `post_turn`: its exit
/// status never reaches the caller who is leaving the session.
#[test]
fn on_session_end_is_a_configured_observational_event() {
    assert_eq!(
        EVENTS,
        [
            "on_session_start",
            "on_session_end",
            "pre_bash",
            "post_bash",
            "post_turn"
        ]
    );
    let dir = temp_dir("session-end");
    let marker = dir.join("ended.txt");
    let command = if cfg!(windows) {
        "type nul > ended.txt & exit /b 3".to_string()
    } else {
        "touch ended.txt; exit 3".to_string()
    };
    let path = settings(&dir, json!({ "on_session_end": [command] }));
    let hooks = Hooks {
        settings_path: path,
        session: "sid".into(),
        cwd: dir.clone(),
    };
    assert_eq!(hooks.configured("on_session_end").len(), 1);
    hooks.on_session_end();
    assert!(marker.is_file(), "the end-of-session hook ran even though it exits 3");
    let _ = std::fs::remove_dir_all(&dir);
}
