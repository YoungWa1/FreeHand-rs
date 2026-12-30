use super::*;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn freehand_bin_pointing_at_the_runtime_uses_the_embedded_core() {
    let me = std::env::current_exe().expect("current exe");
    assert!(
        core_override_target(&me, Some(&me)).is_none(),
        "FREEHAND_BIN=freehand-rs.exe must not spawn itself again (fork bomb)"
    );
    let explicit = std::env::temp_dir().join(format!("fh-other-core-{}-{}.txt", std::process::id(), 1));
    std::fs::write(&explicit, b"x").expect("write other core file");
    assert_eq!(
        core_override_target(&explicit, Some(&me)),
        Some(explicit.clone()),
        "a different existing executable stays an override"
    );
    let _ = std::fs::remove_file(&explicit);
    assert!(
        core_override_target(&explicit, Some(&me)).is_none(),
        "a missing FREEHAND_BIN path falls back to the embedded core"
    );
}

#[test]
fn freehand_arguments_pass_through_untouched_and_in_order() {
    let inv = parse_args(&args(&["-p", "fix it", "--json", "--provider", "openai-chat"])).unwrap();
    assert_eq!(inv.mode, None);
    assert_eq!(
        inv.passthrough,
        args(&["-p", "fix it", "--json", "--provider", "openai-chat"])
    );
    assert!(!inv.yolo);
    assert_eq!(inv.route, None);
}

#[test]
fn wrapper_flags_are_stripped_and_route_name_is_read_in_both_spellings() {
    let inv = parse_args(&args(&["--yolo", "--route", "gw", "-p", "x"])).unwrap();
    assert!(inv.yolo);
    assert_eq!(inv.route.as_deref(), Some("gw"));
    assert_eq!(inv.passthrough, args(&["-p", "x"]));
    let inv = parse_args(&args(&["--route=backup", "--report"])).unwrap();
    assert_eq!(inv.route.as_deref(), Some("backup"));
    assert_eq!(inv.mode, Some(Mode::Report));
    assert!(parse_args(&args(&["--route"])).is_err(), "--route needs a value");
}

#[test]
fn serve_takes_an_optional_port_and_leaves_other_arguments_alone() {
    let inv = parse_args(&args(&["--serve"])).unwrap();
    assert_eq!(inv.mode, Some(Mode::Serve));
    assert_eq!(inv.serve_port, None);
    assert!(inv.passthrough.is_empty());
    let inv = parse_args(&args(&["--serve=9000"])).unwrap();
    assert_eq!(inv.serve_port, Some(9000));
    let inv = parse_args(&args(&["--serve", "9001", "-p", "hi"])).unwrap();
    assert_eq!(inv.serve_port, Some(9001));
    assert_eq!(inv.passthrough, args(&["-p", "hi"]));
    let inv = parse_args(&args(&["--serve", "-p", "hi"])).unwrap();
    assert_eq!(inv.serve_port, None, "-p is not a port");
    assert_eq!(inv.passthrough, args(&["-p", "hi"]));
    assert!(parse_args(&args(&["--serve=abc"])).is_err());
    assert!(parse_args(&args(&["--serve", "--report"])).is_err());
}

#[test]
fn conflicting_modes_and_double_dash_are_handled() {
    assert!(parse_args(&args(&["--setup", "--doctor"])).is_err());
    let inv = parse_args(&args(&["-p", "--", "--yolo", "--route", "x"])).unwrap();
    assert!(!inv.yolo);
    assert_eq!(inv.passthrough, args(&["-p", "--yolo", "--route", "x"]));
}

#[test]
fn core_option_values_that_look_like_wrapper_flags_are_passed_through() {
    for words in [
        vec!["-p", "--yolo"],
        vec!["--print", "--route"],
        vec!["--provider", "--yolo", "-p", "x"],
        vec!["--api-base", "--yolo", "-p", "x"],
        vec!["--api-key-env", "--yolo", "-p", "x"],
        vec!["--model", "--route", "-p", "x"],
        vec!["--effort", "--yolo", "-p", "x"],
        vec!["--harbor-root", "--yolo", "-p", "x"],
    ] {
        let inv = parse_args(&args(&words)).unwrap();
        assert!(!inv.yolo, "{words:?}: a core value must not become --yolo");
        assert_eq!(inv.route, None, "{words:?}: a core value must not become --route");
        assert_eq!(inv.passthrough, args(&words), "{words:?} must pass through untouched");
    }
    assert!(
        parse_args(&args(&["--yolo", "-p", "--route"])).unwrap().yolo,
        "a real wrapper switch before a core option still works"
    );
}

#[test]
fn the_help_lists_every_optional_switch_and_says_core_is_untouched() {
    let mut out = Vec::new();
    help(&mut out);
    let text = String::from_utf8(out).unwrap();
    for needle in [
        "--setup",
        "--doctor",
        "--routes",
        "--report",
        "--serve [PORT]",
        "--route NAME",
        "--yolo",
        "保持不变",
    ] {
        assert!(text.contains(needle), "help misses {needle}: {text}");
    }
}

#[test]
fn clear_trace_is_a_mode_of_its_own() {
    let inv = parse_args(&args(&["--clear-trace"])).unwrap();
    assert_eq!(inv.mode, Some(Mode::ClearTrace));
    assert!(inv.passthrough.is_empty());
    assert!(
        parse_args(&args(&["--clear-trace", "--doctor"])).is_err(),
        "two modes at once are refused"
    );
}

#[test]
fn core_subcommand_flags_are_passed_through_instead_of_being_claimed_by_the_wrapper() {
    // `web --serve` is the core's hidden daemon mode and `web --help` belongs to the core CLI: after the first
    // pass-through argument a mode-like flag must no longer switch the wrapper into its own mode.
    let inv = parse_args(&args(&["web", "--serve"])).unwrap();
    assert_eq!(inv.mode, None);
    assert_eq!(inv.passthrough, args(&["web", "--serve"]));
    let inv = parse_args(&args(&["web", "--help"])).unwrap();
    assert_eq!(inv.mode, None);
    assert_eq!(inv.passthrough, args(&["web", "--help"]));
    let inv = parse_args(&args(&["sessions", "--version"])).unwrap();
    assert_eq!(inv.mode, None);
    assert_eq!(inv.passthrough, args(&["sessions", "--version"]));
    // Wrapper-only switches still work after the pass-through arguments.
    let inv = parse_args(&args(&["-p", "x", "--yolo"])).unwrap();
    assert!(inv.yolo);
    assert_eq!(inv.passthrough, args(&["-p", "x"]));
    // 0.2.1: `update --rollback` is a core subcommand, never a routed task.
    let inv = parse_args(&args(&["update", "--rollback"])).unwrap();
    assert_eq!(inv.mode, None);
    assert_eq!(inv.passthrough, args(&["update", "--rollback"]));
    assert!(!runs_task_with(&inv.passthrough, false));
}

#[test]
fn only_run_tasks_go_through_the_routing_pool() {
    let task = |words: &[&str]| runs_task_with(&args(words), false);
    assert!(task(&[]), "interactive run");
    assert!(task(&["-p", "fix it"]));
    assert!(task(&["fix it"]), "bare opener");
    assert!(task(&["--json", "-p", "x"]));
    assert!(!task(&["web", "--serve"]));
    assert!(!task(&["sessions"]));
    assert!(!task(&["login", "openai"]));
    // A global option before the subcommand still describes a subcommand, not a task.
    assert!(!task(&["--json", "sessions"]));
    assert!(!task(&["--json", "web", "--help"]));
    assert!(!task(&["--model", "m", "sessions"]));
    // A subtask child inherits its parent's routing; picking the pool again could refuse to start it.
    assert!(!runs_task_with(&args(&["-p", "work"]), true));
    assert!(!runs_task_with(&args(&[]), true));
}

fn cooling_extras() -> (Extras, RouterState) {
    let route = Route {
        name: "a".into(),
        provider: "openai-chat".into(),
        api_base: "http://a.test/v1".into(),
        api_key_env: String::new(),
        model: "a-model".into(),
        priority: 1,
        daily_budget: None,
        cooldown_s: 60,
    };
    let extras = Extras {
        setup_version: 1,
        default_route: Some("a".into()),
        routes: vec![route],
        approval: Default::default(),
    };
    let mut state = RouterState::default();
    state.routes.insert(
        "a".into(),
        freehand_routing::config::RouteState {
            cooldown_until: 10_000,
            ..Default::default()
        },
    );
    (extras, state)
}

#[test]
fn explicit_endpoint_flags_bypass_the_pool_completely() {
    // Y-F1: the docs promise that explicit --provider/--api-base/--api-key-env/--model flags do not use the
    // pool. Even when every route is cooling down (or its budget is spent), such a run must neither be refused
    // nor borrow flags from a route it did not choose.
    let (extras, state) = cooling_extras();
    for words in [
        vec!["--provider", "openai-chat", "-p", "hi"],
        vec!["--provider=openai-chat", "-p", "hi"],
        vec!["--api-base", "http://127.0.0.1:9/v1", "-p", "hi"],
        vec!["--api-key-env=MY_KEY", "-p", "hi"],
        vec!["-p", "hi", "--model", "m"],
        vec!["--model=m", "hi"],
    ] {
        let inv = parse_args(&args(&words)).unwrap();
        assert_eq!(
            pool_route_for(&extras, &state, &inv, false, 1_000).unwrap(),
            PoolRoute::NotUsed,
            "{words:?} must not consult the pool"
        );
    }
}

#[test]
fn a_run_task_without_explicit_flags_is_still_refused_when_the_pool_is_exhausted() {
    let (extras, state) = cooling_extras();
    let inv = parse_args(&args(&["-p", "hi"])).unwrap();
    assert_eq!(
        pool_route_for(&extras, &state, &inv, false, 1_000).unwrap(),
        PoolRoute::Exhausted
    );
    // An explicit --route NAME still wins over the cooldown (F24), as before.
    let forced = parse_args(&args(&["--route", "a", "-p", "hi"])).unwrap();
    assert!(matches!(
        pool_route_for(&extras, &state, &forced, false, 1_000).unwrap(),
        PoolRoute::Route(route) if route.name == "a"
    ));
    // A subtask child and a core subcommand never touch the pool.
    assert_eq!(
        pool_route_for(&extras, &state, &inv, true, 1_000).unwrap(),
        PoolRoute::NotUsed
    );
    let sessions = parse_args(&args(&["sessions"])).unwrap();
    assert_eq!(
        pool_route_for(&extras, &state, &sessions, false, 1_000).unwrap(),
        PoolRoute::NotUsed
    );
    // No configured routes at all: the core runs untouched, not "exhausted".
    assert_eq!(
        pool_route_for(&Extras::default(), &RouterState::default(), &inv, false, 1_000).unwrap(),
        PoolRoute::NotUsed
    );
}

#[test]
fn a_task_word_that_looks_like_an_endpoint_flag_is_not_one() {
    assert!(!explicit_route_flags(&args(&["-p", "--provider", "hi"])));
    assert!(!explicit_route_flags(&args(&["--print", "--model"])));
    assert!(explicit_route_flags(&args(&["--provider", "openai-chat"])));
    assert!(!explicit_route_flags(&args(&["--", "--provider"])));
    let inv = parse_args(&args(&["-p", "--provider"])).unwrap();
    let (extras, state) = cooling_extras();
    assert_eq!(
        pool_route_for(&extras, &state, &inv, false, 1_000).unwrap(),
        PoolRoute::Exhausted
    );
}
