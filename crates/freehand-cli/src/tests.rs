use super::*;

/// `cli.cmd_gc`: the fourteen command names are the compatibility surface, so they are pinned here.
#[test]
fn every_command_keeps_its_upstream_name() {
    let commands = vec![
        "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "acp", "web", "stats", "doctor",
        "gc", "update", "check",
    ];
    assert_eq!(command_names(), commands);
}

/// `first_message` (`cli.first_message`) and the six cases upstream pinned in `test_fullscreen.test_a_task_after_freehand_is_the_first_message`.
#[test]
fn a_first_word_that_is_not_a_command_becomes_the_opener() {
    let commands = command_names();
    let cases: Vec<(Vec<&str>, Vec<&str>, Option<&str>)> = vec![
        (vec!["fix it"], vec![], Some("fix it")),
        (vec!["--model", "m", "fix it"], vec!["--model", "m"], Some("fix it")),
        (vec!["-c", "go on"], vec!["-c"], Some("go on")),
        (vec!["sessions", "--all"], vec!["sessions", "--all"], None),
        (vec!["--resume", "2026"], vec!["--resume", "2026"], None),
        (vec!["-p", "task"], vec!["-p", "task"], None),
        // `--resume`'s optional id is only eaten when it cannot be a command.
        (vec!["--resume", "sessions"], vec!["--resume", "sessions"], None),
        // `--model=m` is not in `VALUE_OPTIONS`, so only the flag is stepped over.
        (vec!["--model=m", "fix it"], vec!["--model=m"], Some("fix it")),
        // `--` stops the scan; nothing is removed.
        (vec!["--", "fix it"], vec!["--", "fix it"], None),
        // Everything is an option: no opener.
        (vec!["--json"], vec!["--json"], None),
    ];
    for (argv, expected_rest, expected_first) in cases {
        let argv: Vec<OsString> = argv.into_iter().map(OsString::from).collect();
        let (rest, first) = first_message(argv.clone(), &commands);
        assert_eq!(
            rest,
            expected_rest.into_iter().map(OsString::from).collect::<Vec<_>>(),
            "rest for {argv:?}"
        );
        assert_eq!(first.as_deref(), expected_first, "first for {argv:?}");
    }
}

/// `freehand help` is a first message upstream; clap's own `help` subcommand must not leak into the contract.
#[test]
fn the_command_set_is_the_fourteen_upstream_names() {
    assert_eq!(
        command_names(),
        vec![
            "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "acp", "web", "stats",
            "doctor", "gc", "update", "check",
        ]
    );
}

#[test]
fn version_is_acted_on_before_unknown_options_are_reported() {
    let commands = command_names();
    let argv = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    assert!(version_requested(&argv(&["--version"]), &commands));
    assert!(version_requested(&argv(&["--days", "--version"]), &commands));
    assert!(!version_requested(&argv(&["-p", "--version"]), &commands));
    assert!(!version_requested(&argv(&["--model", "--version"]), &commands));
    assert!(!version_requested(&argv(&["doctor", "--version"]), &commands));
    assert!(!version_requested(&argv(&["--", "--version"]), &commands));
    assert!(!version_requested(&argv(&["--help", "--version"]), &commands));
}

#[test]
fn fork_session_parses_as_the_fork_flag() {
    let cli = Cli::try_parse_from(["freehand", "--fork-session"]).unwrap();
    assert!(cli.fork);
}

#[test]
fn a_message_in_the_usage_error_is_quoted_the_way_python_repr_quotes_it() {
    assert_eq!(python_repr("y"), "'y'");
    assert_eq!(python_repr("fix it"), "'fix it'");
    assert_eq!(python_repr("don't"), "\"don't\"");
    assert_eq!(python_repr("line\nbreak"), "'line\\nbreak'");
}

/// `cli.main`: `mcp`'s six actions, `_daemon` among them (argparse `SUPPRESS`ed but still a parser).
#[test]
fn every_mcp_action_is_constructible() {
    let actions = vec![
        (McpAction::List, "list"),
        (
            McpAction::Add {
                name: "server".into(),
                url: None,
                header: Vec::new(),
                env: Vec::new(),
                persistent: false,
                argv: vec!["cmd".into()],
            },
            "add",
        ),
        (McpAction::Remove { name: "server".into() }, "remove"),
        (
            McpAction::Login {
                name: "server".into(),
                no_browser: false,
                port: 0,
                timeout: 300.0,
            },
            "login",
        ),
        (McpAction::Logout { name: "server".into() }, "logout"),
        (McpAction::Daemon { name: "server".into() }, "_daemon"),
        (
            McpAction::Tools {
                name: "server".into(),
                tool: None,
                json: false,
                timeout: 120.0,
            },
            "tools",
        ),
        (
            McpAction::Call {
                name: "server".into(),
                tool: "tool".into(),
                arguments: "{}".into(),
                args: None,
                timeout: 120.0,
            },
            "call",
        ),
    ];
    for (action, expected) in actions {
        let spelled = match action {
            McpAction::List => "list",
            McpAction::Add { .. } => "add",
            McpAction::Remove { .. } => "remove",
            McpAction::Login { .. } => "login",
            McpAction::Logout { .. } => "logout",
            McpAction::Daemon { .. } => "_daemon",
            McpAction::Tools { .. } => "tools",
            McpAction::Call { .. } => "call",
        };
        assert_eq!(spelled, expected);
    }
    // `_daemon` parses through the full command line, the way `mcp.py` starts it.
    assert!(matches!(
        Cli::try_parse_from(["freehand", "mcp", "_daemon", "server"])
            .unwrap()
            .command,
        Some(Command::Mcp {
            action: Some(McpAction::Daemon { .. })
        })
    ));
}

/// `cli.main`: every `sessions` flag is on the parser and lands where the command reads it.
#[test]
fn sessions_takes_the_upstream_flags() {
    let cli = Cli::try_parse_from([
        "freehand", "sessions", "list", "--all", "--limit", "5", "-o", "out.md", "--html", "-y",
    ])
    .unwrap();
    let Some(Command::Sessions { flags, action }) = cli.command else {
        panic!("sessions parsed");
    };
    let (action, id) = sessions_choice(action);
    assert_eq!(action.as_deref(), Some("list"));
    assert_eq!(id, None);
    assert!(flags.all);
    assert_eq!(flags.limit, 5);
    assert_eq!(flags.output.as_deref(), Some("out.md"));
    assert!(flags.html);
    assert!(flags.yes);
    // The default action and limit.
    let cli = Cli::try_parse_from(["freehand", "sessions"]).unwrap();
    let Some(Command::Sessions { flags, action }) = cli.command else {
        panic!("sessions parsed");
    };
    let (action, id) = sessions_choice(action);
    assert_eq!(action.as_deref(), Some("list"));
    assert_eq!(id, None);
    assert_eq!(flags.limit, 30);
}

/// `cli.update_command`: login's nine flags.
#[test]
fn login_takes_the_nine_upstream_flags() {
    let cli = Cli::try_parse_from([
        "freehand",
        "login",
        "azure",
        "--key-env",
        "K",
        "--default",
        "--region",
        "us-east-1",
        "--resource",
        "res",
        "--deployment",
        "dep",
        "--project",
        "proj",
        "--new-account",
        "--port",
        "1456",
        "--no-browser",
    ])
    .unwrap();
    let Some(Command::Login {
        service,
        key_env,
        default,
        region,
        resource,
        deployment,
        project,
        new_account,
        port,
        no_browser,
        allow_plaintext: _,
    }) = cli.command
    else {
        panic!("login parsed");
    };
    assert_eq!(service.as_deref(), Some("azure"));
    assert_eq!(key_env.as_deref(), Some("K"));
    assert!(default);
    assert_eq!(region.as_deref(), Some("us-east-1"));
    assert_eq!(resource.as_deref(), Some("res"));
    assert_eq!(deployment.as_deref(), Some("dep"));
    assert_eq!(project.as_deref(), Some("proj"));
    assert!(new_account);
    assert_eq!(port, 1456);
    assert!(no_browser);
    let cli = Cli::try_parse_from(["freehand", "login"]).unwrap();
    let Some(Command::Login { service, port, .. }) = cli.command else {
        panic!("login parsed");
    };
    assert_eq!(service, None);
    assert_eq!(port, auth::DEFAULT_PORT);
}

/// `cli.main`: web's flags, including the hidden `--daemon`.
#[test]
fn web_takes_port_no_open_background_json_and_daemon() {
    let cli = Cli::try_parse_from([
        "freehand",
        "web",
        "--port",
        "8080",
        "--no-open",
        "--background",
        "--json",
    ])
    .unwrap();
    let Some(Command::Web {
        port,
        no_open,
        background,
        json,
        ..
    }) = cli.command
    else {
        panic!("web parsed");
    };
    assert_eq!(port, 8080);
    assert!(no_open);
    assert!(background);
    assert!(json);
    assert!(matches!(
        Cli::try_parse_from(["freehand", "web", "--daemon"]).unwrap().command,
        Some(Command::Web { daemon: true, .. })
    ));
}

/// `cli.main`: stats and gc carry their period flags.
#[test]
fn stats_and_gc_take_their_day_flags() {
    let cli = Cli::try_parse_from(["freehand", "stats", "--days", "3", "--by-model"]).unwrap();
    let Some(Command::Stats { days, by_model }) = cli.command else {
        panic!("stats parsed");
    };
    assert_eq!(days, 3.0);
    assert!(by_model);
    let cli = Cli::try_parse_from(["freehand", "gc", "--days", "2.5", "--dry-run"]).unwrap();
    let Some(Command::Gc { days, dry_run }) = cli.command else {
        panic!("gc parsed");
    };
    assert_eq!(days, 2.5);
    assert!(dry_run);
}

/// `cli.main`: `check`'s service positional and five flags.
#[test]
fn check_takes_its_service_and_flags() {
    let cli = Cli::try_parse_from([
        "freehand",
        "check",
        "gemini",
        "--provider",
        "openai-chat",
        "--api-base",
        "http://127.0.0.1",
        "--api-key-env",
        "K",
        "--model",
        "m",
        "--effort",
        "medium",
    ])
    .unwrap();
    let Some(Command::Check {
        service,
        provider,
        api_base,
        api_key_env,
        model,
        effort,
    }) = cli.command
    else {
        panic!("check parsed");
    };
    assert_eq!(service.as_deref(), Some("gemini"));
    assert_eq!(provider.as_deref(), Some("openai-chat"));
    assert_eq!(api_base.as_deref(), Some("http://127.0.0.1"));
    assert_eq!(api_key_env.as_deref(), Some("K"));
    assert_eq!(model.as_deref(), Some("m"));
    assert_eq!(effort, "medium");
    let cli = Cli::try_parse_from(["freehand", "check"]).unwrap();
    let Some(Command::Check { effort, .. }) = cli.command else {
        panic!("check parsed");
    };
    assert_eq!(effort, "low");
}

#[test]
fn a_task_is_told_apart_from_a_subcommand_even_after_global_options() {
    let words = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
    assert!(is_task_invocation(&words(&[])), "interactive run");
    assert!(is_task_invocation(&words(&["-p", "fix it"])));
    assert!(is_task_invocation(&words(&["fix it"])), "bare opener");
    assert!(
        is_task_invocation(&words(&["-p", "web"])),
        "the opener is not a subcommand"
    );
    assert!(is_task_invocation(&words(&["--resume", "abc"])), "a resumed task");
    assert!(!is_task_invocation(&words(&["sessions"])));
    assert!(!is_task_invocation(&words(&["web", "--help"])));
    // A global option before the subcommand does not turn the subcommand into a task, and an option's value is
    // never mistaken for one either.
    assert!(!is_task_invocation(&words(&["--json", "sessions"])));
    assert!(!is_task_invocation(&words(&["--json", "web", "--help"])));
    assert!(!is_task_invocation(&words(&["--model", "m", "sessions"])));
    assert!(!is_task_invocation(&words(&["--resume", "abc", "sessions"])));
    assert!(
        !is_task_invocation(&words(&["--resume", "sessions"])),
        "the word is the subcommand, not an id"
    );
}

#[test]
fn out_of_range_exit_codes_never_truncate_to_zero() {
    assert_eq!(exit_status_u8(0), 0);
    assert_eq!(exit_status_u8(1), 1);
    assert_eq!(exit_status_u8(2), 2);
    assert_eq!(exit_status_u8(255), 255);
    assert_eq!(
        exit_status_u8(256),
        1,
        "256 used to truncate to 0 and look like success"
    );
    assert_eq!(
        exit_status_u8(0xC000_0135u32 as i32),
        1,
        "a Windows NTSTATUS keeps failing"
    );
    assert_eq!(exit_status_u8(-1), 255, "matches Python sys.exit(-1)");
}
