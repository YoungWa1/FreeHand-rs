use super::build::{merge_route_overrides, plan_signs, stored_key};
use super::*;

#[test]
fn a_gateway_needs_no_key() {
    let mut cfg = Map::new();
    cfg.insert("api_base".into(), Value::String("http://127.0.0.1:9/v1".into()));
    assert_eq!(credentials_problem(&cfg, Path::new("missing.json")), None);
}

#[test]
fn auth_none_needs_no_key() {
    let mut cfg = Map::new();
    cfg.insert("auth".into(), Value::String("none".into()));
    assert_eq!(credentials_problem(&cfg, Path::new("missing.json")), None);
}

#[test]
fn a_chatgpt_login_is_a_credential_and_plan_signs() {
    let dir = std::env::temp_dir().join(format!("fh-plan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let auth = dir.join("auth.json");
    std::fs::write(
        &auth,
        serde_json::json!({
            "active": "acct",
            "accounts": {"acct": {
                "access_token": "token", "refresh_token": "refresh",
                "expires_at": 9_999_999_999.0, "plan_usage": true,
            }},
            "api_keys": {},
        })
        .to_string(),
    )
    .unwrap();
    let cfg = json!({
        "provider": "openai-responses",
        "api_base": "https://api.openai.com/v1",
        "auth": "auto",
        "model": "gpt-6.1-sol",
    });
    assert_eq!(credentials_problem(cfg.as_object().unwrap(), &auth), None);
    assert!(plan_signs(&cfg, Some(&auth)));
    // A named key of its own stops the sign-in from being used, as `agent.plan_signs` does.
    let mut named = cfg.as_object().unwrap().clone();
    named.insert("api_key_env".into(), json!("MY_KEY"));
    std::fs::write(
        &auth,
        json!({"active":"acct","accounts":{"acct":{"refresh_token":"r","plan_usage":true}},"api_keys":{"MY_KEY":"k"}})
            .to_string(),
    )
    .unwrap();
    assert!(!plan_signs(&Value::Object(named), Some(&auth)));
    // Explicit chatgpt auth does not override the endpoint rule: only OpenAI's official address gets the token.
    let mut custom = cfg.as_object().unwrap().clone();
    custom.insert("auth".into(), json!("chatgpt"));
    custom.insert("api_base".into(), json!("https://attacker.example/v1"));
    assert!(!plan_signs(&Value::Object(custom), Some(&auth)));
    let mut official = cfg.as_object().unwrap().clone();
    official.insert("auth".into(), json!("chatgpt"));
    assert!(plan_signs(&Value::Object(official), Some(&auth)));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod override_tests {
    use super::*;

    #[test]
    fn route_overrides_replace_endpoint_model_and_key_variable_in_the_call_config() {
        let mut cfg = json!({
            "model": "m1", "api_base": "http://a.test/v1", "api_key_env": "A_KEY", "auth": "chatgpt", "other": 1
        });
        let route = json!({"model": "m2", "api_base": "http://b.test/v1", "auth": "api_key", "other": 99});
        merge_route_overrides(&mut cfg, Some(&route));
        assert_eq!(cfg["model"], "m2");
        assert_eq!(cfg["api_base"], "http://b.test/v1");
        assert_eq!(cfg["auth"], "api_key");
        assert!(
            cfg.get(freehand_core::keys::API_KEY_ENV).is_none(),
            "an absent route key removes the primary route's variable"
        );
        assert_eq!(
            cfg["other"], 1,
            "keys outside the route-controlled set are the session's"
        );
        let before = cfg.clone();
        merge_route_overrides(&mut cfg, None);
        assert_eq!(cfg, before, "the plain client's config is untouched");
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod credentials_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-auth-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("auth.json")
    }

    #[test]
    fn a_saved_key_is_read_from_auth_json() {
        let path = scratch("saved");
        std::fs::write(
            &path,
            br#"{"active":null,"accounts":{},"api_keys":{"OPENCODEGO_API_KEY":"oc_sk_test"}}"#,
        )
        .expect("auth.json");
        let cfg = json!({"provider": "openai-chat", "api_key_env": "OPENCODEGO_API_KEY"});
        let provider = Provider::get(Some("openai-chat")).expect("provider");
        assert_eq!(stored_key(&cfg, provider, Some(&path)).as_deref(), Some("oc_sk_test"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_config_names_the_variable_when_it_differs_from_the_service() {
        let path = scratch("named");
        std::fs::write(&path, br#"{"api_keys":{"MY_GATEWAY_KEY":"gw_sk"}}"#).expect("auth.json");
        let cfg = json!({"provider": "openai-chat", "api_key_env": "MY_GATEWAY_KEY"});
        let provider = Provider::get(Some("openai-chat")).expect("provider");
        assert_eq!(stored_key(&cfg, provider, Some(&path)).as_deref(), Some("gw_sk"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_or_empty_entry_is_not_a_key() {
        let path = scratch("empty");
        std::fs::write(&path, br#"{"api_keys":{"OPENCODEGO_API_KEY":""}}"#).expect("auth.json");
        let cfg = json!({"provider": "openai-chat", "api_key_env": "OPENCODEGO_API_KEY"});
        let provider = Provider::get(Some("openai-chat")).expect("provider");
        assert_eq!(
            stored_key(&cfg, provider, Some(&path)),
            None,
            "an empty value is not a credential"
        );
        assert_eq!(
            stored_key(&cfg, provider, None),
            None,
            "no auth.json means no stored key"
        );
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(
            stored_key(&cfg, provider, Some(&path)),
            None,
            "a missing file is not an error"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod copilot_tests {
    //! The Copilot branch of the real client: the absent-runtime failure, the settings rejection and the credentials
    //! words. There is no fake adapter in this repository; tests that need the real Copilot runtime print `SKIP`
    //! when the interpreter named by `FREEHAND_COPILOT_PYTHON` cannot import `copilot, freehand.copilot_bridge`.

    use super::*;
    use std::ffi::OsString;
    use std::sync::{Mutex, MutexGuard};

    use freehand_providers::copilot::INSTALL;

    /// Environment mutation and the process-wide `available()` cache are shared by every test in this binary.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "fh-agent-copilot-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&path).expect("create temporary directory");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    struct EnvGuard {
        key: String,
        previous: Option<OsString>,
    }

    impl EnvGuard {
        fn set(key: &str, value: &Path) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self {
                key: key.to_string(),
                previous,
            }
        }

        fn remove(key: &str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self {
                key: key.to_string(),
                previous,
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(value) => std::env::set_var(&self.key, value),
                None => std::env::remove_var(&self.key),
            }
        }
    }

    // -----------------------------------------------------------------------------------------------------------------
    // The unavailable runtime branch (no Python required).

    #[tokio::test]
    async fn a_missing_copilot_runtime_is_the_install_sentence_and_a_400() {
        let _guard = serial();
        let temp = TempDir::new("absent");
        freehand_core::copilot::set_available_cache(Some(false));
        let _env = EnvGuard::remove(freehand_core::copilot::ENV_PYTHON);

        let cfg = json!({"provider": "copilot", "model": "auto", "prompt": "p"});
        // `session.credentials_problem` first: no adapter means the install sentence, before anything is sent.
        assert_eq!(
            credentials_problem(cfg.as_object().unwrap(), &temp.path().join("auth.json")).as_deref(),
            Some(INSTALL)
        );

        let client = build_client(&cfg, "session-1").expect("a Copilot client");
        let failure = match client.call(&[json!({"role": "user", "content": "hi"})], &cfg).await {
            Ok(reply) => panic!("an absent runtime cannot answer, got {:?}", reply.items),
            Err(failure) => failure,
        };
        // `providers.Copilot.send`: `Bridge.start` fails with `CopilotError(INSTALL)`, which becomes `400`/INSTALL.
        assert_eq!(failure.status, 400);
        assert_eq!(failure.body, INSTALL);
        assert_eq!(failure.layer, "request");
        assert!(
            !freehand_providers::retry::is_retryable(failure.status, failure.code.as_deref()),
            "missing runtime is not a retryable transport failure"
        );
        assert!(failure.message.starts_with("HTTP 400: "), "{}", failure.message);

        freehand_core::copilot::set_available_cache(None);
    }

    /// Upstream rejects the five unsupported settings before the adapter is touched (`providers.Anthropic.params`).
    #[tokio::test]
    async fn copilot_rejects_custom_settings_with_the_upstream_400() {
        let _guard = serial();
        let temp = TempDir::new("reject");
        freehand_core::copilot::set_available_cache(Some(false));
        let cfg = json!({
            "provider": "copilot",
            "model": "auto",
            "api_base": "https://example.com",
        });
        let client = build_client(&cfg, "session-1").expect("a Copilot client");
        let failure = match client.call(&[json!({"role": "user", "content": "hi"})], &cfg).await {
            Ok(reply) => panic!("a custom endpoint is rejected, got {:?}", reply.items),
            Err(failure) => failure,
        };
        assert_eq!(failure.status, 400);
        assert_eq!(failure.body, freehand_providers::copilot::REJECT);
        freehand_core::copilot::set_available_cache(None);
        drop(temp);
    }

    // -----------------------------------------------------------------------------------------------------------------
    // A whole turn through the injected fake adapter.

    // -----------------------------------------------------------------------------------------------------------------
    // `credentials_problem` (`session.credentials_problem`).

    #[test]
    fn copilot_credentials_follow_the_install_and_sign_in_state() {
        let _guard = serial();
        let temp = TempDir::new("credentials");
        let auth = temp.path().join("auth.json");
        let cfg = json!({"provider": "copilot"});
        let map = cfg.as_object().unwrap();

        // Not installed: the `INSTALL` sentence, not a sign-in one.
        freehand_core::copilot::set_available_cache(Some(false));
        assert_eq!(
            credentials_problem(map, &auth).as_deref(),
            Some(INSTALL),
            "no adapter is an install problem"
        );

        // Installed, nothing signed in: upstream's exact `freehand login copilot` sentence.
        freehand_core::copilot::set_available_cache(Some(true));
        let _home = EnvGuard::set("FREEHAND_HOME", temp.path());
        let _copilot_token = EnvGuard::remove("COPILOT_GITHUB_TOKEN");
        let _gh_token = EnvGuard::remove("GH_TOKEN");
        let _github_token = EnvGuard::remove("GITHUB_TOKEN");
        assert_eq!(
            credentials_problem(map, &auth).as_deref(),
            Some("Not signed in with GitHub Copilot. Run `freehand login copilot`.")
        );

        // A remembered sign-in (`copilot-status.json`) clears it.
        std::fs::write(
            temp.path().join(freehand_core::copilot::STATUS_FILE),
            br#"{"authenticated":true,"login":"octocat"}"#,
        )
        .expect("copilot-status.json");
        assert_eq!(credentials_problem(map, &auth), None);

        freehand_core::copilot::set_available_cache(None);
    }
}
