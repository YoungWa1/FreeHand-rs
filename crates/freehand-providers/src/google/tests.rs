use super::*;
use crate::transport::Response;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

/// Environment mutation is process-wide; the tests that set it take this lock.
static ENV: Mutex<()> = Mutex::new(());

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fh-google-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }

    fn remove(key: &'static str) -> Self {
        let previous = std::env::var_os(key);
        std::env::remove_var(key);
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

const AUTHORIZED_USER: &str = r#"{
        "type": "authorized_user",
        "client_id": "cid.apps.googleusercontent.com",
        "client_secret": "secret",
        "refresh_token": "refresh-token"
    }"#;

/// A token endpoint double: it answers the refresh POST and remembers what it was asked.
struct FakeTokenEndpoint {
    status: u16,
    body: String,
    seen: Arc<Mutex<Vec<(String, Vec<(String, String)>, String)>>>,
}

impl FakeTokenEndpoint {
    fn new(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.to_string(),
            seen: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn seen(&self) -> Arc<Mutex<Vec<(String, Vec<(String, String)>, String)>>> {
        Arc::clone(&self.seen)
    }
}

impl HttpOnce for FakeTokenEndpoint {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>> {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap()
                .push((url.to_string(), headers, String::from_utf8_lossy(&body).into_owned()));
            Ok(Response {
                status: reqwest::StatusCode::from_u16(self.status).expect("status"),
                headers: reqwest::header::HeaderMap::new(),
                body: self.body.clone(),
            })
        })
    }
}

#[test]
fn a_service_account_signs_a_jwt_bearer_assertion() {
    // Generate a throwaway key with openssl; skip (not fail) where it is absent.
    let dir = std::env::temp_dir().join(format!("fh-sa-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let key = dir.join("k.pem");
    #[allow(unused_mut)]
    let mut command = std::process::Command::new("openssl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let made = command
        .args([
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
        ])
        .arg(&key)
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !made {
        eprintln!("openssl unavailable; skipping the service-account signing test");
        return;
    }
    let pem = std::fs::read_to_string(&key).expect("key");
    let jwt =
        service_account_jwt("a@b.iam.gserviceaccount.com", &pem, DEFAULT_TOKEN_URI).expect("a generated RSA key signs");
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    use base64::Engine;
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(parts[1])
        .expect("claims");
    let claims: serde_json::Value = serde_json::from_slice(&claims).expect("json");
    assert_eq!(claims["iss"], "a@b.iam.gserviceaccount.com");
    assert_eq!(claims["aud"], DEFAULT_TOKEN_URI);
    assert_eq!(claims["scope"], CLOUD_PLATFORM_SCOPE);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn base64url_is_unpadded_and_url_safe() {
    assert_eq!(crate::oauth::b64url(&[0xfb, 0xff]), "-_8");
    assert_eq!(crate::oauth::b64url(b"hi"), "aGk");
}

#[test]
fn a_pkcs8_pem_holding_non_key_bytes_is_refused_by_the_signer() {
    use base64::Engine;
    let blob = base64::engine::general_purpose::STANDARD.encode(b"not a real key");
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{blob}\n-----END PRIVATE KEY-----\n");
    let error = service_account_jwt("a@b.iam.gserviceaccount.com", &pem, DEFAULT_TOKEN_URI).expect_err("refused");
    assert!(error.message().contains("could not be read"), "{}", error.message());
}

#[test]
fn an_authorized_user_file_parses_and_asks_for_a_refresh_token_grant() {
    let credentials = parse_credentials(AUTHORIZED_USER).expect("parses");
    let request = credentials.token_request().expect("refresh grant");
    assert_eq!(request.url, DEFAULT_TOKEN_URI);
    assert_eq!(
        request.form,
        vec![
            ("grant_type".to_string(), "refresh_token".to_string()),
            ("refresh_token".to_string(), "refresh-token".to_string()),
            ("client_id".to_string(), "cid.apps.googleusercontent.com".to_string()),
            ("client_secret".to_string(), "secret".to_string()),
        ]
    );
}

#[test]
fn a_named_token_uri_and_missing_fields_are_honoured() {
    let named = r#"{"type":"authorized_user","client_id":"c","client_secret":"s","refresh_token":"r",
                        "token_uri":"http://127.0.0.1:9/token"}"#;
    assert_eq!(
        parse_credentials(named).unwrap().token_request().unwrap().url,
        "http://127.0.0.1:9/token"
    );
    let missing = r#"{"type":"authorized_user","client_id":"c","client_secret":"s"}"#;
    assert!(parse_credentials(missing).is_err());
    // Unknown and unparseable files are not credentials at all.
    assert!(parse_credentials(r#"{"type":"not-a-kind"}"#).is_err());
    assert!(parse_credentials("not json").is_err());
    assert!(parse_credentials("[]").is_err());
}

#[test]
fn a_service_account_parses_as_present_but_its_grant_says_what_is_missing() {
    let text = r#"{"type":"service_account","client_email":"a@b.iam.gserviceaccount.com",
                       "private_key":"-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\n"}"#;
    let credentials = parse_credentials(text).expect("parses");
    assert_eq!(
        credentials,
        Credentials::ServiceAccount {
            client_email: "a@b.iam.gserviceaccount.com".to_string(),
            private_key: "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\n".to_string(),
            token_uri: DEFAULT_TOKEN_URI.to_string(),
        }
    );
    let error = credentials.token_request().expect_err("an unreadable key is refused");
    assert!(error.message().contains("service account key"), "{}", error.message());
    // google-auth supports these too, so the file is present; this build refuses the refresh.
    for kind in [
        "external_account",
        "impersonated_service_account",
        "gdch_service_account",
    ] {
        let text = format!(r#"{{"type":"{kind}"}}"#);
        let credentials = parse_credentials(&text).expect("a known type parses");
        assert!(matches!(credentials, Credentials::Other { .. }));
        assert!(credentials.token_request().is_err());
    }
}

#[test]
fn an_exported_variable_wins_over_the_cloudsdk_location() {
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("exported");
    let named = temp.path().join("my-adc.json");
    std::fs::write(&named, AUTHORIZED_USER).expect("ADC file");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &named);
    let _config = EnvGuard::set("CLOUDSDK_CONFIG", temp.path().join("gcloud"));
    assert_eq!(credentials_file().as_deref(), Some(named.as_path()));
    assert_eq!(problem(), None);
    assert!(installed());

    // A named path that does not exist is upstream's GOOGLE_APPLICATION_CREDENTIALS sentence, verbatim.
    let absent = temp.path().join("missing.json");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &absent);
    assert_eq!(
        problem(),
        Some(format!(
            "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.",
            absent.display()
        ))
    );
    assert!(!installed());
}

#[cfg(not(windows))]
#[test]
fn cloudsdk_config_names_the_directory_on_unix() {
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("cloudsdk");
    let config = temp.path().join("gcloud");
    std::fs::create_dir_all(&config).expect("config dir");
    let adc = config.join("application_default_credentials.json");
    std::fs::write(&adc, AUTHORIZED_USER).expect("ADC file");
    let _exported = EnvGuard::remove("GOOGLE_APPLICATION_CREDENTIALS");
    let _config = EnvGuard::set("CLOUDSDK_CONFIG", &config);
    assert_eq!(credentials_file().as_deref(), Some(adc.as_path()));
    assert_eq!(problem(), None);
}

#[test]
fn present_means_the_file_parses_and_absent_is_the_login_sentence() {
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("problem");
    let root = temp.path().join("cloud");
    let _exported = EnvGuard::remove("GOOGLE_APPLICATION_CREDENTIALS");
    // The machine's own configuration directory is pointed at an empty one, so a real sign-in this machine may
    // have cannot leak into the test.
    let _config = if cfg!(windows) {
        EnvGuard::set("APPDATA", &root)
    } else {
        EnvGuard::set("CLOUDSDK_CONFIG", &root)
    };
    // No file anywhere: upstream's login sentence.
    assert_eq!(problem(), Some(LOGIN.to_string()));

    // A file that is not valid JSON: still the login sentence (upstream's `DefaultCredentialsError` branch), and
    // the install sentence is never invented.
    let adc = if cfg!(windows) {
        root.join("gcloud").join("application_default_credentials.json")
    } else {
        root.join("application_default_credentials.json")
    };
    std::fs::create_dir_all(adc.parent().expect("parent")).expect("config dir");
    std::fs::write(&adc, "{not json").expect("broken ADC");
    assert_eq!(problem(), Some(LOGIN.to_string()));
    assert!(!installed());
    assert!(!ready());

    // A Google-compatible file type this build cannot refresh still counts as present, like google-auth's.
    std::fs::write(&adc, r#"{"type":"external_account"}"#).expect("ADC file");
    assert_eq!(problem(), None);
    assert!(installed());
}

#[test]
fn a_valid_token_is_cached_and_a_forced_refresh_asks_again() {
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("token");
    let adc = temp.path().join("adc.json");
    std::fs::write(&adc, AUTHORIZED_USER).expect("ADC file");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    forget_token();
    let endpoint = FakeTokenEndpoint::new(200, r#"{"access_token":"ya29.test","expires_in":3600}"#);
    let seen = endpoint.seen();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let first = runtime.block_on(access_token(&endpoint, false)).expect("a token");
    assert_eq!(first, "ya29.test");
    // The POST is the refresh grant against the file's token_uri, form-encoded.
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, DEFAULT_TOKEN_URI);
    assert_eq!(
        calls[0].1,
        vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string()
        )]
    );
    assert_eq!(
            calls[0].2,
            "grant_type=refresh_token&refresh_token=refresh-token&client_id=cid.apps.googleusercontent.com&client_secret=secret"
        );
    // A valid cached token is reused; *force* asks the endpoint again.
    let again = runtime.block_on(access_token(&endpoint, false)).expect("cached token");
    assert_eq!(again, "ya29.test");
    assert_eq!(seen.lock().unwrap().len(), 1);
    let forced = runtime
        .block_on(access_token(&endpoint, true))
        .expect("refreshed token");
    assert_eq!(forced, "ya29.test");
    assert_eq!(seen.lock().unwrap().len(), 2);
    forget_token();
}

#[test]
fn a_refused_refresh_is_upstreams_sentence_and_is_not_cached() {
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("refused");
    let adc = temp.path().join("adc.json");
    std::fs::write(&adc, AUTHORIZED_USER).expect("ADC file");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    forget_token();
    let endpoint = FakeTokenEndpoint::new(
        400,
        r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let error = runtime.block_on(access_token(&endpoint, false)).expect_err("refused");
    assert_eq!(
        error.message(),
        "The Google sign-in could not be refreshed (Token has been expired or revoked.). Run \
             `gcloud auth application-default login`."
    );
    assert!(matches!(error, GoogleError::Login(_)));
    assert_eq!(error.into_model_error().status(), 401);
    assert_eq!(cached_token(now_secs()), None);
}

#[test]
fn an_unreachable_google_is_the_transport_sentence_and_is_retryable_by_kind() {
    struct Unreachable;
    impl HttpOnce for Unreachable {
        fn post<'a>(
            &'a self,
            _url: &'a str,
            _headers: Vec<(String, String)>,
            _body: Vec<u8>,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>> {
            Box::pin(async move { Err(ModelError::new(0, "connection refused")) })
        }
    }
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("unreachable");
    let adc = temp.path().join("adc.json");
    std::fs::write(&adc, AUTHORIZED_USER).expect("ADC file");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    forget_token();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let error = runtime
        .block_on(access_token(&Unreachable, false))
        .expect_err("unreachable");
    assert_eq!(
        error.message(),
        "Google's sign-in service could not be reached: connection refused"
    );
    assert!(matches!(error, GoogleError::Transport(_)));
    assert_eq!(error.into_model_error().status(), 0);
}

#[test]
fn no_credential_at_all_is_the_login_sentence_before_any_request() {
    let _lock = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("absent");
    let _exported = EnvGuard::remove("GOOGLE_APPLICATION_CREDENTIALS");
    let _config = EnvGuard::set("CLOUDSDK_CONFIG", temp.path().join("nothing"));
    forget_token();
    let endpoint = FakeTokenEndpoint::new(200, r#"{"access_token":"never"}"#);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let error = runtime
        .block_on(access_token(&endpoint, false))
        .expect_err("no credential");
    assert_eq!(error.message(), LOGIN);
    assert!(
        endpoint.seen().lock().unwrap().is_empty(),
        "no request without a credential"
    );
}

#[test]
fn token_responses_keep_google_auths_expiry_rule() {
    let now = 1_700_000_000.0;
    let token = token_from_response(&serde_json::json!({"access_token":"t","expires_in":3600}), now).unwrap();
    assert_eq!(token.token, "t");
    assert_eq!(token.expires_at, now + 3600.0);
    assert!(valid_at(&token, now + 3599.0));
    assert!(!valid_at(&token, now + 3600.0));
    // A missing or nonsense `expires_in` takes google-auth's default hour.
    assert_eq!(
        token_from_response(&serde_json::json!({"access_token":"t"}), now)
            .unwrap()
            .expires_at,
        now + 3600.0
    );
    let detail = token_from_response(&serde_json::json!({"error":"invalid_grant"}), now).unwrap_err();
    assert_eq!(detail, "invalid_grant");
}

#[test]
fn form_encoding_matches_urlencode() {
    assert_eq!(form_encode(&[("a".to_string(), "x y&z".to_string())]), "a=x+y%26z");
}
