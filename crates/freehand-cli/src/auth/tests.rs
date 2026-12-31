    use super::*;
    use super::helpers::load_settings;
    use super::login::key_target;
    use super::logout::logout_copilot;
    use super::credentials::private_temp_name;

    /// `session.refresh_models`: Anthropic lists through the SDK's `client.models.list`, whose
    /// path is `/v1/models` with `limit=1000`; everything else is the plain `GET {api_base}/models` of
    /// `auth.list_models`. A Bedrock or Foundry `/anthropic` base and a gateway's base without `/v1` all get the SDK
    /// path, so their first request is the one upstream would make.
    #[test]
    fn models_url_follows_the_api_the_provider_speaks() {
        assert_eq!(
            models_url("https://api.anthropic.com", "anthropic"),
            "https://api.anthropic.com/v1/models?limit=1000"
        );
        assert_eq!(
            models_url("https://bedrock-runtime.us-east-1.amazonaws.com/anthropic", "anthropic"),
            "https://bedrock-runtime.us-east-1.amazonaws.com/anthropic/v1/models?limit=1000"
        );
        assert_eq!(
            models_url("https://contoso-ai.services.ai.azure.com/anthropic/", "anthropic"),
            "https://contoso-ai.services.ai.azure.com/anthropic/v1/models?limit=1000"
        );
        assert_eq!(
            models_url("https://contoso-ai.openai.azure.com/openai/v1/", "openai-responses"),
            "https://contoso-ai.openai.azure.com/openai/v1/models"
        );
        assert_eq!(
            models_url(
                "https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1",
                "openai-chat"
            ),
            "https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1/models"
        );
    }

    /// 0.2.1 (`auth.Store._write_private`): the temporary file name carries the process id and the thread id.
    #[test]
    fn private_temp_names_are_per_thread() {
        let first = private_temp_name("auth.json");
        let second = std::thread::spawn(|| private_temp_name("auth.json")).join().unwrap();
        assert!(first.starts_with(&format!(".auth.json.{}.", std::process::id())), "{first}");
        assert!(first.ends_with(".tmp"), "{first}");
        assert_ne!(first, second, "two threads must not share a temporary file");
        // Concurrent writes to one target through the per-thread temporary files all succeed.
        let dir = std::env::temp_dir().join(format!("fh-auth-tmp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("auth.json");
        let handle = std::thread::spawn({
            let store = Store::at(&dir);
            let target = target.clone();
            let first = first.clone();
            move || {
                let _ = first;
                store.write_private(&target, r#"{"active": 2}"#).unwrap();
            }
        });
        Store::at(&dir).write_private(&target, r#"{"active": 1}"#).unwrap();
        handle.join().unwrap();
        let text = fs::read_to_string(&target).unwrap();
        assert!(text == r#"{"active": 1}"# || text == r#"{"active": 2}"#, "{text}");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn key_target_prefers_the_custom_name_over_the_service_table() {
        let custom = key_target("openai", Some("MY_KEY")).unwrap();
        assert_eq!(custom.var, "MY_KEY");
        assert!(custom.custom);
        let table = key_target("openai", None).unwrap();
        assert_eq!(table.var, "OPENAI_API_KEY");
        assert_eq!(table.label, "OpenAI");
        assert!(!table.custom);
        assert!(key_target("chatgpt", None).is_none());
    }

    #[test]
    fn a_plain_status_reads_as_upstream_when_nothing_is_stored() {
        let dir = std::env::temp_dir().join(format!("fh-auth-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::at(&dir);
        let (lines, code) = status_lines(&store).unwrap();
        assert_eq!(lines[0], "Not signed in with ChatGPT (`freehand login`).");
        assert!(lines.iter().any(|line| line.starts_with("Credentials: ")));
        assert!(code == 0 || code == 1);
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- `login copilot` / `logout copilot` / `status` with the runtime's operation injected ----------------------

    /// A [`crate::copilot::CopilotInvoke`] that answers with a fixed result and records the operations asked for.
    struct FakeCopilot {
        answer: Result<Value, crate::copilot::CopilotError>,
        notice: Option<Value>,
        seen: Vec<String>,
    }

    impl crate::copilot::CopilotInvoke for FakeCopilot {
        fn invoke(
            &mut self,
            _home: &Path,
            operation: &str,
            notify: Option<&mut dyn FnMut(&Value)>,
            _timeout: std::time::Duration,
        ) -> Result<Value, crate::copilot::CopilotError> {
            self.seen.push(operation.to_string());
            if let (Some(notice), Some(notify)) = (self.notice.clone(), notify) {
                notify(&notice);
            }
            self.answer.clone()
        }
    }

    fn copilot_scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-auth-copilot-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn login_copilot_prints_the_device_code_then_upstreams_success_lines() {
        let dir = copilot_scratch("login");
        let store = Store::at(&dir);
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": true, "login": "octocat"})),
            notice: Some(serde_json::json!({
                "login": {"url": "https://github.com/login/device", "code": "ABCD-1234"}
            })),
            seen: Vec::new(),
        };
        let args = LoginArgs {
            service: Some("copilot".to_string()),
            no_browser: true,
            allow_plaintext: true,
            ..LoginArgs::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 0);
        assert_eq!(invoke.seen, ["login"]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Starting the official Copilot runtime (first use may download it).\n\
             Open https://github.com/login/device and enter code ABCD-1234.\n\
             Signed in with GitHub Copilot as octocat.\n\
             Requests use your Copilot subscription and are subject to its usage limits and billing.\n\
             Use `freehand --provider copilot`, or sign in with --default for new sessions.\n"
        );
        assert!(err.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn login_copilot_default_writes_the_provider_and_skips_the_use_hint() {
        let dir = copilot_scratch("default");
        let store = Store::at(&dir);
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": true, "login": ""})),
            notice: None,
            seen: Vec::new(),
        };
        let args = LoginArgs {
            service: Some("copilot".to_string()),
            default: true,
            no_browser: true,
            allow_plaintext: true,
            ..LoginArgs::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 0);
        let out = String::from_utf8(out).unwrap();
        // An empty `login` falls back to upstream's wording, not to an empty name.
        assert!(
            out.contains("Signed in with GitHub Copilot as your GitHub account."),
            "{out}"
        );
        assert!(!out.contains("Use `freehand --provider copilot`"), "{out}");
        let settings = load_settings(&dir);
        assert_eq!(settings["provider"], serde_json::json!("copilot"));
        assert_eq!(
            settings["connections"][settings["active_connection"].as_str().unwrap()]["name"],
            serde_json::json!("GitHub Copilot")
        );
        assert!(err.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn login_copilot_reports_an_incomplete_sign_in_and_a_runtime_failure() {
        let dir = copilot_scratch("login-fail");
        let store = Store::at(&dir);
        let args = LoginArgs {
            service: Some("copilot".to_string()),
            no_browser: true,
            allow_plaintext: true,
            ..LoginArgs::default()
        };

        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": false})),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "GitHub Copilot sign-in was not completed.\n"
        );
        assert!(!out.is_empty(), "the runtime's starting line is printed first");

        let mut invoke = FakeCopilot {
            answer: Err(crate::copilot::CopilotError::new(crate::copilot::INSTALL)),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("Copilot sign-in failed: {}\n", crate::copilot::INSTALL)
        );
        assert_eq!(
            load_settings(&dir),
            serde_json::json!({}),
            "a failed sign-in changes no settings"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logout_copilot_prints_upstreams_two_or_three_lines() {
        let dir = copilot_scratch("logout");
        let store = Store::at(&dir);

        // Another credential source still active: the second sentence appears.
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": true})),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = logout_copilot(&store, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 0);
        assert_eq!(invoke.seen, ["logout"]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Removed the active Copilot-managed sign-in. Credentials are managed by the official SDK runtime.\n\
             Another credential source remains active; check COPILOT_GITHUB_TOKEN, GH_TOKEN and gh auth.\n\
             To revoke authorization, use GitHub Settings > Applications > Authorized OAuth Apps.\n"
        );
        assert!(err.is_empty());

        // Nothing remains: upstream prints two lines.
        let mut invoke = FakeCopilot {
            answer: Ok(serde_json::json!({"authenticated": false})),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        logout_copilot(&store, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Removed the active Copilot-managed sign-in. Credentials are managed by the official SDK runtime.\n\
             To revoke authorization, use GitHub Settings > Applications > Authorized OAuth Apps.\n"
        );

        // A runtime failure is upstream's sign-out sentence and exit 1.
        let mut invoke = FakeCopilot {
            answer: Err(crate::copilot::CopilotError::new(crate::copilot::INSTALL)),
            notice: None,
            seen: Vec::new(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = logout_copilot(&store, &mut out, &mut err, &mut invoke).unwrap();
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("Copilot sign-out failed: {}\n", crate::copilot::INSTALL)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_key_trims_and_rejects_unexpected_characters() {
        let dir = std::env::temp_dir().join(format!("fh-auth-key-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::at(&dir);
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("  sk-ok  ")).unwrap();
        assert_eq!(
            request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")).unwrap(),
            Some("sk-ok".to_string())
        );
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("sk-bad\u{7f}")).unwrap();
        assert_eq!(
            request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")),
            Err("Invalid API key for FH_TEST_REQUEST_KEY; check the value for unexpected characters.".to_string())
        );
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("sk-é")).unwrap();
        assert!(request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")).is_err());
        // A whitespace-only key is invalid, not "no key".
        store.set_api_key("FH_TEST_REQUEST_KEY", Some("   ")).unwrap();
        assert!(request_key(&store, Provider::Responses, Some("FH_TEST_REQUEST_KEY")).is_err());
        // No key configured at all is not an error.
        assert_eq!(
            request_key(&store, Provider::Responses, Some("FH_TEST_MISSING_KEY")).unwrap(),
            None
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aimlapi_is_listed_next_to_openrouter_in_presets() {
        let ids: Vec<&str> = KEY_SERVICES.iter().map(|entry| entry.0).collect();
        assert_eq!(
            ids.iter().position(|id| *id == "aimlapi"),
            ids.iter().position(|id| *id == "openrouter").map(|at| at + 1)
        );
        let preset = crate::service::preset("aimlapi").expect("aimlapi is a login service");
        assert_eq!(preset.label, "AI/ML API");
        assert_eq!(preset.provider, "openai-chat");
        assert_eq!(preset.api_key_env, Some("AIMLAPI_API_KEY"));
        assert_eq!(preset.api_base, Some("https://api.aimlapi.com/v1"));
        assert_eq!(preset.model, Some("anthropic/claude-opus-5.5"));
    }

    #[test]
    fn status_lists_a_ready_copilot_runtime_and_succeeds_on_it_alone() {
        let dir = copilot_scratch("status");
        let store = Store::at(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(freehand_core::copilot::STATUS_FILE),
            r#"{"authenticated": true, "login": "octocat"}"#,
        )
        .unwrap();
        // The interpreter probe is what `ready` needs; a test cannot install the SDK, so the answer is pinned for the
        // duration of this test and dropped afterwards (the probe would say false again with no variable set).
        freehand_core::copilot::set_available_cache(Some(true));
        let (lines, code) = status_lines(&store).unwrap();
        freehand_core::copilot::set_available_cache(None);
        assert!(
            lines
                .iter()
                .any(|line| line == "GitHub Copilot: configured (official runtime verifies credentials when used)."),
            "{lines:?}"
        );
        assert_eq!(
            code, 0,
            "a Copilot sign-in alone makes `status` succeed (cli.cmd_status)"
        );
        let _ = fs::remove_dir_all(&dir);
    }
