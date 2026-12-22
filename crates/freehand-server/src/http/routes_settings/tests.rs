use super::*;

/// `connections.discovery_error`, sentence for sentence. The codes are what the page
/// switches on (`discovery_<code>`), so both halves are pinned here rather than in a route test that needs a
/// failing service.
#[test]
fn discovery_error_matches_the_source_table() {
    let cases: &[(u16, &str, &str)] = &[
        (
            401,
            "unauthorized",
            "Authentication failed (HTTP 401). Check the API key or sign in again.",
        ),
        (
            403,
            "forbidden",
            "Access denied (HTTP 403). Check this credential's permissions.",
        ),
        (
            404,
            "unsupported",
            "Model list endpoint not found or unsupported (HTTP 404). Check the address; a model ID can still \
                 be entered manually.",
        ),
        (
            405,
            "unsupported",
            "Model list endpoint not found or unsupported (HTTP 405). Check the address; a model ID can still \
                 be entered manually.",
        ),
        (408, "timeout", "Connection check timed out. Try again later."),
        (504, "timeout", "Connection check timed out. Try again later."),
        (
            418,
            "http",
            "The service could not list models (HTTP 418). Try again later.",
        ),
    ];
    for (status, code, message) in cases {
        let failure = DiscoveryFailure::from_status(*status);
        assert_eq!(failure.code, *code, "HTTP {status}");
        assert_eq!(failure.message, *message, "HTTP {status}");
    }
    let failure = DiscoveryFailure::network();
    assert_eq!(failure.code, "network");
    assert_eq!(
        failure.message,
        "Could not reach the service. Check the address, network and TLS certificates."
    );
    let failure = DiscoveryFailure::signin();
    assert_eq!(failure.code, "signin");
    assert_eq!(
        failure.message,
        "Could not refresh the sign-in. Check the network or sign in again."
    );
    let failure = DiscoveryFailure::credentials("Enter a resource name like my-resource.");
    assert_eq!(failure.code, "credentials");
    assert_eq!(failure.message, "Enter a resource name like my-resource.");
    let failure = DiscoveryFailure::unknown();
    assert_eq!(failure.code, "unknown");
    assert_eq!(
        failure.message,
        "Could not load models. This service may not support model discovery; a model ID can still be entered \
             manually."
    );
}

/// The 502 envelope: `ApiError(502, message, code="discovery_"+code)`.
#[test]
fn discovery_failure_becomes_the_502_envelope() {
    let error = DiscoveryFailure::network().into_route_error();
    match error {
        RouteError::Api { status, payload } => {
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert_eq!(payload["code"], "discovery_network");
            assert_eq!(
                payload["error"],
                "Could not reach the service. Check the address, network and TLS certificates."
            );
        }
        other => panic!("expected an Api error, got {other:?}"),
    }
}

/// A one-shot HTTP server on loopback: it answers one request with `status` and `body`, then stops.
fn one_shot_http(status: u16, body: &'static str) -> (u16, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buffer = [0u8; 4096];
        let _ = std::io::Read::read(&mut stream, &mut buffer);
        let reason = if status < 400 { "OK" } else { "Not Found" };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
    });
    (port, handle)
}

/// The Anthropic branch asks `/v1/models?limit=1000` with `x-api-key`, and reads `data[].id`.
#[test]
fn anthropic_discovery_asks_the_models_endpoint() {
    let (port, handle) = one_shot_http(200, r#"{"data":[{"id":"claude-a"},{"id":"claude-b"}]}"#);
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(ANTHROPIC.to_string()));
    config.insert("api_base".into(), Value::String(format!("http://127.0.0.1:{port}")));
    config.insert(
        "api_key_env".into(),
        Value::String("FREEHAND_TEST_ANTHROPIC_KEY".into()),
    );
    std::env::set_var("FREEHAND_TEST_ANTHROPIC_KEY", "sk-test");
    let models = discover_anthropic_models(&config, Path::new("none.json")).expect("models");
    std::env::remove_var("FREEHAND_TEST_ANTHROPIC_KEY");
    assert_eq!(models, vec!["claude-a", "claude-b"]);
    handle.join().expect("server");
}

#[test]
fn anthropic_discovery_refuses_a_link_local_metadata_target_before_contacting_it() {
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(ANTHROPIC.to_string()));
    config.insert("api_base".into(), Value::String("http://169.254.169.254/latest".into()));
    config.insert(
        "api_key_env".into(),
        Value::String("FREEHAND_TEST_ANTHROPIC_KEY".into()),
    );
    std::env::set_var("FREEHAND_TEST_ANTHROPIC_KEY", "sk-must-not-leave");
    let failure = discover_anthropic_models(&config, Path::new("none.json"))
        .expect_err("the metadata address must be blocked by the shared client guard");
    std::env::remove_var("FREEHAND_TEST_ANTHROPIC_KEY");
    assert_eq!(failure.code, "network", "{}", failure.message);
    assert!(
        failure.message.contains("not allowed for model discovery"),
        "{}",
        failure.message
    );
}

#[test]
fn explicit_chatgpt_auth_is_not_a_plan_signature_for_a_custom_endpoint() {
    let dir = std::env::temp_dir().join(format!("fh-plan-endpoint-{}", std::process::id()));
    let store = AuthStore {
        path: dir.join("auth.json"),
    };
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(RESPONSES.to_string()));
    config.insert("auth".into(), Value::String("chatgpt".into()));
    config.insert("api_base".into(), Value::String("https://attacker.example/v1".into()));
    assert!(
        !plan_signs(&config, &store),
        "a custom base must never receive the Plan token"
    );
    config.insert("api_base".into(), Value::String("https://api.openai.com/v1".into()));
    assert!(
        plan_signs(&config, &store),
        "the official base keeps explicit chatgpt auth"
    );
}

/// A key with no variable name is refused instead of being written under `""` (0.1.5 `connections.mutate`).
#[test]
fn an_unnamed_key_is_refused_and_writes_nothing() {
    let dir = std::env::temp_dir().join(format!("fh-unnamed-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("auth.json");
    let store = AuthStore { path: path.clone() };
    assert!(
        store.set_api_key("", Some("sk-test")).is_err(),
        "an empty name must be refused"
    );
    assert!(store.set_api_key("   ", None).is_err(), "a blank name must be refused");
    assert!(!path.exists(), "nothing was written");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A plan sign-in's list keeps only `visibility == "list"` slugs, and a fresh token is used without a refresh.
#[test]
fn plan_discovery_reads_the_models_shape() {
    let (port, handle) = one_shot_http(
        200,
        r#"{"models":[{"slug":"gpt-6","visibility":"list"},{"slug":"hidden","visibility":"hidden"}]}"#,
    );
    let dir = std::env::temp_dir().join(format!("fh-plan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let auth = dir.join("auth.json");
    let expires = now_secs() + 3600.0;
    std::fs::write(
            &auth,
            format!(
                r#"{{"active":"me","accounts":{{"me":{{"access_token":"tok","refresh_token":"r","expires_at":{expires}}}}}}}"#
            ),
        )
        .expect("auth");
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(RESPONSES.to_string()));
    config.insert("api_base".into(), Value::String(format!("http://127.0.0.1:{port}")));
    let models = discover_plan_models(&config, &auth).expect("models");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(models, vec!["gpt-6"]);
    handle.join().expect("server");
}

fn discover_config(port: u16) -> Map<String, Value> {
    let mut config = Map::new();
    config.insert("provider".into(), Value::String(CHAT.to_string()));
    config.insert("api_base".into(), Value::String(format!("http://127.0.0.1:{port}/v1")));
    config.insert("auth".into(), Value::String("none".to_string()));
    config
}

/// `ui._fetch_models`: the Chat branch really asks the service. Both response shapes are
/// read, and the failures are classified like `connections.discovery_error` — this is what keeps the model
/// picker of a new Chat conversation from answering a blanket 502 (ledger 190).
#[test]
fn chat_discovery_reads_both_shapes_and_classifies_rejections() {
    // OpenAI-compatible shape: `data[].id`.
    let (port, handle) = one_shot_http(200, r#"{"object":"list","data":[{"id":"m1"},{"id":"m2"}]}"#);
    let models = discover_openai_compatible_models(&discover_config(port), Path::new("none.json")).expect("models");
    assert_eq!(models, vec!["m1", "m2"]);
    handle.join().expect("server");

    // Plan shape: `models[].slug`, with `visibility: hidden` filtered out (upstream keeps `list` only).
    let (port, handle) = one_shot_http(
        200,
        r#"{"models":[{"slug":"a","visibility":"list"},{"slug":"b","visibility":"hidden"},{"slug":"c"}]}"#,
    );
    let models = discover_openai_compatible_models(&discover_config(port), Path::new("none.json")).expect("models");
    assert_eq!(models, vec!["a", "c"]);
    handle.join().expect("server");

    // A rejected key is `unauthorized`, not a blanket network failure.
    let (port, handle) = one_shot_http(401, r#"{"error":"bad key"}"#);
    let failure =
        discover_openai_compatible_models(&discover_config(port), Path::new("none.json")).expect_err("a 401 must fail");
    assert_eq!(failure.code, "unauthorized");
    handle.join().expect("server");

    // A closed port is `network`.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let failure = discover_openai_compatible_models(&discover_config(port), Path::new("none.json"))
        .expect_err("an unreachable service must fail");
    assert_eq!(failure.code, "network");
}

/// A profile aimed at a cloud metadata endpoint must not carry the stored key there. The request is refused
/// before any socket exists, so the assertion is on the failure code, not on a timeout.
#[test]
fn discovery_refuses_metadata_addresses_before_connecting() {
    for base in [
        "http://169.254.169.254",
        "http://169.254.169.254/latest",
        "http://[fe80::1]:8080",
        "http://[fd00:ec2::254]",
        "http://0.0.0.0:1234",
        "http://255.255.255.255",
        "http://224.0.0.1",
        "http://metadata.google.internal",
        "ftp://example.com",
        "file:///C:/Windows/win.ini",
    ] {
        let config = json!({"api_base": base, "auth": "none"});
        let failure = discover_openai_compatible_models(config.as_object().expect("object"), Path::new("none.json"))
            .err()
            .unwrap_or_else(|| panic!("{base} must be refused"));
        assert_eq!(failure.code, "network", "{base}: {}", failure.message);
        assert!(failure.message.contains("not allowed"), "{base}: {}", failure.message);
    }
}

/// Local gateways are a normal way to use this build, so loopback and private addresses stay allowed.
#[test]
fn discovery_allows_loopback_and_private_addresses() {
    for (host, port) in [
        ("127.0.0.1", Some(1234)),
        ("127.0.0.1", None),
        ("10.1.2.3", Some(8080)),
        ("192.168.1.10", Some(443)),
        ("172.16.5.4", Some(80)),
        ("::1", Some(1234)),
    ] {
        assert!(discovery_address_allowed(host, port), "{host}:{port:?}");
    }
    for (host, port) in [
        ("169.254.169.254", Some(80)),
        ("169.254.0.1", Some(80)),
        ("[fe80::1]", Some(80)),
        ("0.0.0.0", Some(80)),
        ("::", Some(80)),
        ("metadata.google.internal", Some(80)),
    ] {
        assert!(!discovery_address_allowed(host, port), "{host}:{port:?}");
    }
}
