use super::*;

#[test]
fn base64url_is_unpadded_and_round_trips() {
    assert_eq!(b64url(b""), "");
    assert_eq!(b64url(b"f"), "Zg");
    assert_eq!(b64url(b"fo"), "Zm8");
    assert_eq!(b64url(b"foo"), "Zm9v");
    assert_eq!(b64url(b"foob"), "Zm9vYg");
    assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    for raw in [&b"a"[..], b"ab", b"abc", b"abcd", &[0u8, 255, 128, 1, 2]] {
        assert_eq!(b64url_decode(&b64url(raw)).unwrap(), raw);
    }
}

#[test]
fn the_pkce_challenge_matches_rfc_7636() {
    // RFC 7636 Appendix B: the verifier and the challenge it must produce.
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    assert_eq!(code_challenge(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
}

#[test]
fn form_encoding_is_python_quote_plus() {
    let fields = vec![
        ("scope", SCOPE.to_string()),
        ("redirect_uri", "http://127.0.0.1:56082/auth/callback".to_string()),
        ("resource", RESOURCE.to_string()),
        ("ext_agent_host_id", "urn:uuid:x".to_string()),
    ];
    assert_eq!(
        form_urlencode(&fields),
        "scope=openid+profile+email+offline_access+resource.invoke+chatgpt.tokens.use.direct&\
             redirect_uri=http%3A%2F%2F127.0.0.1%3A56082%2Fauth%2Fcallback&\
             resource=https%3A%2F%2Fapi.openai.com%2Fv1&ext_agent_host_id=urn%3Auuid%3Ax"
    );
    assert_eq!(quote_plus("a~b_c.d-e"), "a~b_c.d-e");
    assert_eq!(quote_plus("\u{4e2d}"), "%E4%B8%AD");
}

#[test]
fn query_parsing_drops_blank_values_and_keeps_the_first() {
    let pairs = parse_query("code=abc&state=x&code=second&empty=&flag");
    assert_eq!(
        pairs,
        vec![
            ("code".to_string(), "abc".to_string()),
            ("state".to_string(), "x".to_string())
        ]
    );
    assert_eq!(percent_decode("a%20b+c"), "a b c");
    assert_eq!(
        split_target("/auth/callback?x=1#frag"),
        ("/auth/callback".to_string(), "x=1".to_string())
    );
}

#[test]
fn error_code_skips_falsy_codes_like_python() {
    // The seven bodies the porting spec measured (docs/06-impl-session.md §3.7).
    assert_eq!(
        error_code(r#"{"error":{"code":"c","type":"t"}}"#),
        Some("c".to_string())
    );
    assert_eq!(
        error_code(r#"{"error":{"code":"","type":"t1"}}"#),
        Some("t1".to_string())
    );
    assert_eq!(error_code(r#"{"error":{"code":0}}"#), None);
    assert_eq!(error_code(r#"{"error":"estr"}"#), Some("estr".to_string()));
    assert_eq!(error_code(r#"{"code":"top"}"#), Some("top".to_string()));
    assert_eq!(error_code("notjson"), None);
    assert_eq!(error_code("[]"), None);
    assert_eq!(error_code(r#"{"error":""}"#), Some(String::new()));
}

#[test]
fn utc_stamp_formats_saved_at_like_strftime() {
    assert_eq!(utc_stamp(0.0), "1970-01-01T00:00:00Z");
    assert_eq!(utc_stamp(1000.0), "1970-01-01T00:16:40Z");
    assert_eq!(utc_stamp(1_767_225_600.0), "2026-01-01T00:00:00Z");
    assert_eq!(utc_stamp(1_767_225_600.9), "2026-01-01T00:00:00Z");
}

#[test]
fn the_id_token_checks_are_the_five_upstream_ones() {
    let claims = serde_json::json!({
        "iss": "https://auth.openai.com", "aud": "issued-client", "exp": 2000.0,
        "nonce": "nonce", "sub": "sub-1", "email": "a@example.com"
    });
    let token = format!(
        "header.{}.signature",
        b64url(serde_json::to_string(&claims).unwrap().as_bytes())
    );
    let base = "https://auth.openai.com";
    assert!(check_id_token(&token, "issued-client", "nonce", base, 1000.0).is_ok());

    let wrong = |key: &str, value: Value| {
        let mut altered = claims.clone();
        altered[key] = value;
        let token = format!(
            "header.{}.signature",
            b64url(serde_json::to_string(&altered).unwrap().as_bytes())
        );
        check_id_token(&token, "issued-client", "nonce", base, 1000.0).unwrap_err()
    };
    assert_eq!(
        wrong("iss", serde_json::json!("https://other")).to_string(),
        "ID token issuer does not match"
    );
    assert_eq!(
        wrong("aud", serde_json::json!("other-client")).to_string(),
        "ID token audience does not match the issued client ID"
    );
    assert_eq!(
        wrong("exp", serde_json::json!(939.0)).to_string(),
        "ID token has expired"
    );
    assert_eq!(
        wrong("nonce", serde_json::json!("other")).to_string(),
        "ID token nonce does not match this sign-in"
    );
    assert_eq!(
        wrong("sub", serde_json::json!("")).to_string(),
        "ID token has no subject"
    );
    // The 60-second allowance: 941 is still accepted at 1000.
    let mut near = claims.clone();
    near["exp"] = serde_json::json!(941.0);
    let token = format!(
        "header.{}.signature",
        b64url(serde_json::to_string(&near).unwrap().as_bytes())
    );
    assert!(check_id_token(&token, "issued-client", "nonce", base, 1000.0).is_ok());
}

#[test]
fn a_connection_that_stalls_before_its_request_is_dropped_without_a_404() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(address).unwrap();
    let (server, _) = listener.accept().unwrap();
    let worker = std::thread::spawn(move || handle_connection(server, "state"));
    // Wait past the 2 s request-head timeout. Under parallel test load the client can be descheduled between
    // `connect` and `write_all`; the server must drop that quiet socket instead of writing `404 Not found.`.
    std::thread::sleep(Duration::from_millis(2_300));
    let mut response = String::new();
    let _ = client.read_to_string(&mut response);
    assert!(worker.join().unwrap().is_none(), "a quiet socket is not a callback");
    assert!(
        !response.contains("404"),
        "a stalled connection received a premature response: {response:?}"
    );
}

#[test]
fn the_callback_page_waits_for_the_credentials_to_be_saved() {
    use std::io::Write;

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        let (server, _) = listener.accept().unwrap();
        handle_connection(server, "expected")
    });
    let mut client = TcpStream::connect(address).unwrap();
    client
        .write_all(
            b"GET /auth/callback?code=ok&state=expected HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    let result = worker.join().unwrap().expect("matching callback");

    assert!(result.get("code") == Some("ok"));
    assert!(response.contains("Return to Freehand to check your sign-in status."));
    assert!(!response.contains("Signed in."));
    assert_eq!(
        result.text,
        "You can close this window. Return to Freehand to check your sign-in status."
    );
}
