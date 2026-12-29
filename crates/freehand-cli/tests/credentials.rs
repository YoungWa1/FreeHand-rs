//! M4 acceptance for the auth half of the CLI: `auth.json` / `auth.lock` / `host_id`, `status`, `login` (API-key
//! path) and `logout`, compared with `runtime/auth.py` and `cli.read_secret`.
//!
//! The crate has no library target, so the module is compiled into this test binary through `#[path]`. Its
//! dependencies (`serde_json`, `freehand-session`, `freehand-providers`) are normal dependencies of `freehand-cli`
//! and are therefore available to the test target without touching `Cargo.toml`.

#[path = "../src/auth.rs"]
mod auth;

// `auth.rs` names the service presets and the Copilot bridge as `crate::…`; the binary root declares them in
// `main.rs`, so this test crate has to declare the same two modules for the included file to resolve.
#[path = "../src/copilot.rs"]
mod copilot;
#[path = "../src/service.rs"]
mod service;

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use auth::{resolve_api_key, run_login, run_logout, status_lines, LoginArgs, Store};
use freehand_providers::provider::Provider;
use serde_json::json;

/// `GOOGLE_APPLICATION_CREDENTIALS` is process-wide; the tests that set it take this lock.
fn google_env_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `AWS_REGION` / `AWS_BEARER_TOKEN_BEDROCK` are process-wide; the Bedrock tests take this lock while they set them.
fn aws_env_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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

fn login_args(service: &str, project: Option<&str>) -> LoginArgs {
    LoginArgs {
        service: Some(service.to_string()),
        project: project.map(str::to_string),
        ..LoginArgs::default()
    }
}

fn scratch(tag: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let count = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("fh-m4-auth-{tag}-{}-{count}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn write_auth(store: &Store, data: serde_json::Value) {
    fs::create_dir_all(store.root()).unwrap();
    fs::write(store.path(), serde_json::to_string(&data).unwrap()).unwrap();
}

/// 1. `auth.json` round trip: the field names and the exact `indent=1` bytes upstream writes.
#[test]
fn auth_json_round_trips_with_upstream_bytes() {
    // 打包桌面壳会在子进程里设置 FREEHAND_ENCRYPT_AUTH=1；本用例显式设 FREEHAND_ENCRYPT_AUTH=0 关闭 Windows 默认的 DPAPI 加封，固定明文的上游字节。
    let _plaintext = EnvGuard::set("FREEHAND_ENCRYPT_AUTH", "0");
    let dir = scratch("roundtrip");
    let store = Store::at(&dir);
    let data = json!({
        "active": "sub-1",
        "accounts": {"sub-1": {"email": "a@example.com", "refresh_token": "rt"}},
        "api_keys": {"OPENAI_API_KEY": "sk-x"}
    });
    store.save(&data).unwrap();

    let text = fs::read_to_string(store.path()).unwrap();
    assert_eq!(
        text,
        "{\n \"active\": \"sub-1\",\n \"accounts\": {\n  \"sub-1\": {\n   \"email\": \"a@example.com\",\n   \
         \"refresh_token\": \"rt\"\n  }\n },\n \"api_keys\": {\n  \"OPENAI_API_KEY\": \"sk-x\"\n }\n}\n"
    );
    assert_eq!(store.load().unwrap(), data);
    assert_eq!(store.api_keys().get("OPENAI_API_KEY").unwrap(), "sk-x");
    assert_eq!(store.active().unwrap().unwrap().get("email").unwrap(), "a@example.com");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(store.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "auth.json is 0600");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// 2. A missing file is an empty document, not an error (`auth.post_form`).
#[test]
fn a_missing_auth_json_is_empty_not_an_error() {
    let dir = scratch("missing");
    let store = Store::at(&dir);
    assert_eq!(store.load().unwrap(), json!({"active": null, "accounts": {}}));
    assert!(store.active().unwrap().is_none());
    assert!(!store.has_login());
    assert!(store.api_keys().is_empty());
    assert!(!store.path().exists(), "reading must not create the file");
    let _ = fs::remove_dir_all(&dir);
}

/// 3. A corrupt file is reported, while the read-only helpers degrade to empty as upstream's `except` does.
#[test]
fn a_corrupt_auth_json_degrades_without_panicking() {
    let dir = scratch("corrupt");
    let store = Store::at(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(store.path(), "{not json").unwrap();

    let err = store.load().unwrap_err().to_string();
    assert!(err.contains("is not valid JSON"), "{err}");
    assert!(status_lines(&store).is_err(), "status reports the broken file");
    assert!(!store.has_login(), "a broken file is not a login");
    assert!(store.api_keys().is_empty(), "keys degrade to empty");
    let _ = fs::remove_dir_all(&dir);
}

/// 4. `status` over a ChatGPT sign-in: the same four facts upstream prints.
#[test]
fn status_reports_a_signed_in_plan_account() {
    let dir = scratch("status-in");
    let store = Store::at(&dir);
    let expires = auth_now() + 3600.0;
    write_auth(
        &store,
        json!({
            "active": "sub-1",
            "accounts": {"sub-1": {
                "subject": "sub-1", "email": "a@example.com", "refresh_token": "rt",
                "plan_usage": true, "expires_at": expires
            }}
        }),
    );

    let (lines, code) = status_lines(&store).unwrap();
    assert_eq!(lines[0], "Signed in with ChatGPT as a@example.com");
    assert_eq!(lines[1], auth::plan_line());
    assert!(lines[2].starts_with("Access token: valid for "), "{lines:?}");
    assert!(lines[2].ends_with(" min (refreshed automatically)"), "{lines:?}");
    assert_eq!(code, 0);
    assert_eq!(
        lines.last().unwrap(),
        &format!("Credentials: {}", store.path().display())
    );
    assert!(
        lines
            .iter()
            .any(|line| line == "Provider of new sessions: openai-responses"),
        "{lines:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// 5. `status` when nothing is stored, and when `plan_usage` was not granted.
#[test]
fn status_reports_the_unsigned_and_partial_cases() {
    let dir = scratch("status-out");
    let store = Store::at(&dir);
    let (lines, _) = status_lines(&store).unwrap();
    assert_eq!(lines[0], "Not signed in with ChatGPT (`freehand login`).");
    assert!(
        lines.iter().any(|line| line.starts_with("Provider of new sessions: ")),
        "{lines:?}"
    );

    write_auth(
        &store,
        json!({
            "active": "sub-1",
            "accounts": {"sub-1": {
                "subject": "sub-1", "refresh_token": "rt", "plan_usage": false, "expires_at": 0
            }}
        }),
    );
    let (lines, code) = status_lines(&store).unwrap();
    assert_eq!(lines[0], "Signed in with ChatGPT as sub-1");
    assert_eq!(
        lines[1],
        "Plan usage is not enabled for this sign-in; run `freehand login` again and allow it."
    );
    assert_eq!(lines[2], "Access token: expired (refreshed automatically)");
    assert_eq!(code, 0);
    let _ = fs::remove_dir_all(&dir);
}

/// 6. `login <service>` saves the key under the environment variable's name, with upstream's wording.
#[test]
fn login_saves_an_api_key_where_upstream_does() {
    let dir = scratch("login");
    let store = Store::at(&dir);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"  sk-test  \n".to_vec());

    let code = run_login(&store, Some("openai"), None, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        store.api_keys().get("OPENAI_API_KEY").map(String::as_str),
        Some("sk-test")
    );
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains(&format!(
            "Saved in {} (only your account can read it). It is used when OPENAI_API_KEY is not set in the environment.",
            store.path().display()
        )),
        "{out}"
    );
    assert!(!out.contains("Name it in the settings"), "{out}");
    assert!(err.is_empty());

    // A custom name prints the extra "name it in the settings" line (`cli.save_key`).
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"k-2\n".to_vec());
    let code = run_login(
        &store,
        Some("openai"),
        Some("MY_KEY"),
        &mut input,
        &mut out,
        &mut err,
        false,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(store.api_keys().get("MY_KEY").map(String::as_str), Some("k-2"));
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("Name it in the settings that use it: \"api_key_env\": \"MY_KEY\"."),
        "{out}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// 7. An empty key saves nothing; the ChatGPT arm says the browser flow is not implemented.
#[test]
fn login_refuses_an_empty_key_and_says_the_oauth_flow_is_missing() {
    let dir = scratch("login-empty");
    let store = Store::at(&dir);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"\n".to_vec());
    let code = run_login(&store, Some("anthropic"), None, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 1);
    assert_eq!(String::from_utf8(err).unwrap(), "No key given; nothing was saved.\n");
    assert!(store.api_keys().is_empty());

    // The ChatGPT browser sign-in is `login_chatgpt_with` (tested offline in `oauth_login.rs`); this seam only has to
    // reject a name that is not a service. It must not attempt a sign-in here, which would open a browser.
    let mut input = Cursor::new(Vec::new());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let message = run_login(&store, Some("nope"), None, &mut input, &mut out, &mut err, false).unwrap_err();
    assert!(message.contains("unknown service nope"), "{message}");
    let _ = fs::remove_dir_all(&dir);
}

/// 8. `logout <service>` removes the saved key, with upstream's two sentences.
#[test]
fn logout_removes_a_saved_api_key() {
    let dir = scratch("logout-key");
    let store = Store::at(&dir);
    store.set_api_key("OPENAI_API_KEY", Some("sk-x")).unwrap();

    let mut out = Vec::new();
    let code = run_logout(&store, Some("openai"), None, &mut out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(String::from_utf8(out).unwrap(), "Removed the saved OpenAI API key.\n");
    assert!(store.api_keys().is_empty());

    let mut out = Vec::new();
    run_logout(&store, Some("openai"), None, &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "No OpenAI API key is saved.\n");
    let _ = fs::remove_dir_all(&dir);
}

/// 9. `logout` on the ChatGPT arm clears the four token fields and keeps the issued client ID (`auth.logout`).
#[test]
fn logout_clears_tokens_and_keeps_the_issued_client_id() {
    let dir = scratch("logout-chatgpt");
    let store = Store::at(&dir);
    write_auth(
        &store,
        json!({
            "active": "sub-1",
            "accounts": {"sub-1": {
                "subject": "sub-1", "email": "a@example.com", "client_id": "issued-client",
                "ext_agent_host_id": "urn:uuid:x", "access_token": "at", "refresh_token": "rt",
                "id_token": "idt", "expires_at": 1.0, "plan_usage": true
            }}
        }),
    );

    let mut out = Vec::new();
    let code = run_logout(&store, None, None, &mut out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in ChatGPT \
         Settings > Security and login > Sign in with ChatGPT.\n"
    );
    let account = store.active().unwrap().unwrap();
    for cleared in ["access_token", "refresh_token", "id_token", "expires_at"] {
        assert!(account.get(cleared).is_none(), "{cleared} must be cleared");
    }
    assert_eq!(account.get("client_id").unwrap(), "issued-client");
    assert_eq!(account.get("subject").unwrap(), "sub-1");
    assert!(!store.has_login());

    // Nothing to clear is not an error.
    let mut out = Vec::new();
    run_logout(&store, None, None, &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "Not signed in.\n");
    let _ = fs::remove_dir_all(&dir);
}

/// 10. A held `auth.lock` blocks another writer instead of corrupting the file.
#[test]
fn a_held_auth_lock_blocks_a_second_writer() {
    let dir = scratch("lock");
    let store = Store::at(&dir);
    let first = store.lock(0).unwrap();
    let err = store.lock(50).unwrap_err().to_string();
    assert!(err.contains("timed out"), "{err}");
    drop(first);
    assert!(store.set_api_key("OPENAI_API_KEY", Some("sk-x")).is_ok());
    assert_eq!(store.api_keys().get("OPENAI_API_KEY").map(String::as_str), Some("sk-x"));
    let _ = fs::remove_dir_all(&dir);
}

/// 11. `host_id` is a stable `urn:uuid:` line, created once, `0600` on Unix (`auth.Store.host_id`).
#[test]
fn host_id_is_stable_and_urn_uuid_shaped() {
    let dir = scratch("host-id");
    let store = Store::at(&dir);
    let first = store.host_id().unwrap();
    let second = store.host_id().unwrap();
    assert_eq!(first, second, "the id is created once");
    assert!(first.starts_with("urn:uuid:"), "{first}");
    assert_eq!(first.len(), "urn:uuid:".len() + 36, "{first}");
    assert_eq!(first.as_bytes()["urn:uuid:".len() + 14], b'4', "version 4");
    assert_eq!(fs::read_to_string(store.host_id_path()).unwrap(), format!("{first}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(store.host_id_path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let _ = fs::remove_dir_all(&dir);
}

/// 12. Key resolution is explicit, then the environment, then the saved key — the same order as `send::api_key`.
#[test]
fn key_resolution_is_explicit_then_environment_then_saved() {
    let dir = scratch("resolve");
    let store = Store::at(&dir);
    let name = "FREEHAND_M4_TEST_KEY";
    store.set_api_key(name, Some("saved")).unwrap();
    std::env::remove_var(name);

    assert_eq!(
        resolve_api_key(&store, Provider::Responses, None, Some(name)).as_deref(),
        Some("saved")
    );
    std::env::set_var(name, "from-env");
    assert_eq!(
        resolve_api_key(&store, Provider::Responses, None, Some(name)).as_deref(),
        Some("from-env")
    );
    assert_eq!(
        resolve_api_key(&store, Provider::Responses, Some("explicit"), Some(name)).as_deref(),
        Some("explicit")
    );
    std::env::remove_var(name);
    let _ = fs::remove_dir_all(&dir);
}

fn auth_now() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------------------------------------------------------
// `login vertex` / `login vertex-claude` (`cli.ask_places`): nothing is saved but the project and the service.

/// A real `gcloud auth application-default login` file, written to a temporary `GOOGLE_APPLICATION_CREDENTIALS`.
fn write_adc(dir: &PathBuf) -> PathBuf {
    fs::create_dir_all(dir).expect("adc dir");
    let path = dir.join("application_default_credentials.json");
    fs::write(
        &path,
        json!({
            "type": "authorized_user",
            "client_id": "cid.apps.googleusercontent.com",
            "client_secret": "secret",
            "refresh_token": "refresh-token",
        })
        .to_string(),
    )
    .expect("adc file");
    path
}

fn settings_of(store: &Store) -> serde_json::Value {
    let path = freehand_session::paths::settings_path_under(store.root());
    let text = fs::read_to_string(&path).expect("settings.json written by login");
    serde_json::from_str(&text).expect("settings json")
}

/// With a Google sign-in present: the project is asked/filled, the service becomes the default, and nothing about the
/// sign-in is complained about.
#[test]
fn login_vertex_points_new_sessions_at_the_project() {
    let _lock = google_env_lock();
    let dir = scratch("login-vertex");
    let adc = write_adc(&dir.join("gcloud"));
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(Vec::new());

    let args = login_args("vertex", Some("my-project"));
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "",
        "a present sign-in is not a problem"
    );
    let out = String::from_utf8(out).unwrap();
    assert_eq!(
        out, "New sessions use Google Vertex AI in the project my-project.\n",
        "{out}"
    );
    let settings = settings_of(&store);
    assert_eq!(settings["provider"], "openai-chat");
    assert_eq!(settings["auth"], "google");
    assert_eq!(settings["model"], "google/gemini-4-neon");
    assert!(
        settings["api_base"]
            .as_str()
            .expect("api_base")
            .contains("/projects/my-project/locations/global/endpoints/openapi"),
        "{settings}"
    );
    // Nothing was written to auth.json: the credential file stays where Google put it.
    assert!(!store.path().exists(), "login vertex saves no key");

    // The Claude service is the same sign-in, with the Anthropic provider and the location address.
    let mut out = Vec::new();
    let mut err = Vec::new();
    let args = login_args("vertex-claude", Some("my-project"));
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    let settings = settings_of(&store);
    assert_eq!(settings["provider"], "anthropic");
    assert_eq!(settings["auth"], "google");
    assert_eq!(settings["model"], "claude-opus-5-5");
    assert!(String::from_utf8(err).unwrap().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

/// Without a sign-in the project is still pointed at, and upstream's login sentence is printed on stderr with exit 0
/// (`cli.login_google`: only the *install* problem is fatal).
#[test]
fn login_vertex_without_a_sign_in_still_sets_the_project_and_says_what_is_missing() {
    let _lock = google_env_lock();
    let dir = scratch("login-vertex-absent");
    let missing = dir.join("gcloud").join("missing.json");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &missing);
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(Vec::new());

    let args = login_args("vertex", Some("my-project"));
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    // `google_problem()`: the exported variable names a file that is not there, word for word.
    assert_eq!(
        String::from_utf8(err).unwrap(),
        format!(
            "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.\n",
            missing.display()
        )
    );
    assert_eq!(settings_of(&store)["auth"], "google");
    let _ = fs::remove_dir_all(&dir);
}

/// A missing project is the place sentence with ` Pass --project.`, and nothing is written (`cli.read_line`).
#[test]
fn login_vertex_without_a_project_is_the_place_sentence() {
    let _lock = google_env_lock();
    let dir = scratch("login-vertex-noproject");
    let missing = dir.join("gcloud").join("missing.json");
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &missing);
    let _no_project = EnvGuard::remove("GOOGLE_CLOUD_PROJECT");
    let _no_core = EnvGuard::remove("CLOUDSDK_CORE_PROJECT");
    let _no_gcloud = EnvGuard::remove("GCLOUD_PROJECT");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(Vec::new());

    let args = login_args("vertex", None);
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Enter a Google Cloud project ID like my-project. Pass --project.\n"
    );
    assert!(
        !freehand_session::paths::settings_path_under(store.root()).exists(),
        "a refused login writes no settings"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `logout` and `status` have no Google branch upstream (`cli.cmd_login`): the sign-in lives in `gcloud`'s file, so
/// `logout vertex` says "Not signed in." and `status` reports no Google credential line and exits 1 on a machine with
/// only that sign-in. Pinned so a later "helpful" addition does not invent a credential to remove.
#[test]
fn google_sign_in_does_not_change_logout_or_status() {
    let _lock = google_env_lock();
    let dir = scratch("google-status");
    let adc = write_adc(&dir.join("gcloud"));
    let _exported = EnvGuard::set("GOOGLE_APPLICATION_CREDENTIALS", &adc);
    let store = Store::at(dir.join("home"));
    fs::create_dir_all(store.root()).unwrap();
    fs::write(
        freehand_session::paths::settings_path_under(store.root()),
        json!({
            "provider": "openai-chat",
            "auth": "google",
            "api_base": "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/endpoints/openapi",
            "model": "google/gemini-4-neon",
        })
        .to_string(),
    )
    .unwrap();

    let mut out = Vec::new();
    let code = run_logout(&store, Some("vertex"), None, &mut out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(String::from_utf8(out).unwrap(), "Not signed in.\n");
    assert!(!store.path().exists(), "the Google credential file is not touched");

    let (lines, code) = status_lines(&store).unwrap();
    assert_eq!(
        code, 1,
        "a Google sign-in is not one of the credentials `status` counts"
    );
    assert!(
        lines.iter().any(|line| line == "Provider of new sessions: openai-chat"),
        "{lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("Google") || line.contains("Vertex")),
        "status prints no Google line upstream: {lines:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------------------------------------------------------------
// Bedrock and Azure (`cli.KEY_SERVICES`, cli.login_google; upstream tests `tests/test_bedrock.py`, `tests/test_azure.py`).

/// A service with a `{region}` place: `--region` fills the address, the preset's model is written, and the key is
/// saved under `AWS_BEARER_TOKEN_BEDROCK`. Upstream's test asserts the same config and the same "New sessions use"
/// line (`test_bedrock.test_login_bedrock_saves_the_key_and_reaches_claude_in_the_region_named`).
#[test]
fn login_bedrock_writes_the_region_address_and_saves_the_bearer_token() {
    let _serial = aws_env_lock();
    let _no_region = EnvGuard::remove("AWS_REGION");
    let _no_default_region = EnvGuard::remove("AWS_DEFAULT_REGION");
    let dir = scratch("login-bedrock");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"bedrock-key-never-shown\n".to_vec());

    let args = LoginArgs {
        service: Some("bedrock".to_string()),
        region: Some("eu-west-1".to_string()),
        default: true,
        ..LoginArgs::default()
    };
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("New sessions use Amazon Bedrock."), "{text}");
    assert!(
        !text.contains("bedrock-key-never-shown"),
        "the key is never echoed: {text}"
    );
    assert_eq!(
        store.api_keys().get("AWS_BEARER_TOKEN_BEDROCK").map(String::as_str),
        Some("bedrock-key-never-shown")
    );
    let settings = settings_of(&store);
    assert_eq!(settings["provider"], "anthropic");
    assert_eq!(settings["api_key_env"], "AWS_BEARER_TOKEN_BEDROCK");
    assert_eq!(
        settings["api_base"],
        "https://bedrock-runtime.eu-west-1.amazonaws.com/anthropic"
    );
    assert_eq!(settings["model"], "global.anthropic.claude-opus-5-5");
    let _ = fs::remove_dir_all(&dir);
}

/// `AWS_REGION` is offered first for the region (`session.service_places`); a region that is not one saves nothing and
/// prints the place sentence (`test_bedrock.test_the_region_comes_from_the_aws_tools_setting_and_a_wrong_one_saves_nothing`).
#[test]
fn login_bedrock_openai_takes_the_region_from_the_aws_tools_and_refuses_a_bad_one() {
    let _serial = aws_env_lock();
    let _region = EnvGuard::set("AWS_REGION", "ap-southeast-2");
    let dir = scratch("login-bedrock-openai");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"bedrock-key-never-shown\n".to_vec());

    let args = LoginArgs {
        service: Some("bedrock-openai".to_string()),
        default: true,
        ..LoginArgs::default()
    };
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    let settings = settings_of(&store);
    assert_eq!(settings["provider"], "openai-chat");
    assert_eq!(settings["model"], "openai.gpt-oss-120b-1:0");
    assert_eq!(
        settings["api_base"],
        "https://bedrock-runtime.ap-southeast-2.amazonaws.com/openai/v1"
    );

    // A missing or malformed region is a place problem: no key, no settings.
    let dir = scratch("login-bedrock-bad-region");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"bedrock-key-never-shown\n".to_vec());
    let args = LoginArgs {
        service: Some("bedrock".to_string()),
        region: Some("evil.com/x".to_string()),
        ..LoginArgs::default()
    };
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "'evil.com/x' is not a region name like us-east-1.\n"
    );
    assert!(store.api_keys().is_empty(), "a refused login saves no key");
    assert!(
        !freehand_session::paths::settings_path_under(store.root()).exists(),
        "a refused login writes no settings"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Azure: `--resource` fills the host, `--deployment` names the model, and the key is saved under
/// `AZURE_OPENAI_API_KEY` (`test_azure.test_login_azure_names_the_resource_and_the_deployment_the_model_is_called_by`).
#[test]
fn login_azure_names_the_resource_and_the_deployment() {
    let dir = scratch("login-azure");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"azure-key-never-shown\n".to_vec());

    let args = LoginArgs {
        service: Some("azure".to_string()),
        resource: Some("contoso-ai".to_string()),
        deployment: Some("prod-gpt".to_string()),
        default: true,
        ..LoginArgs::default()
    };
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("New sessions use Azure OpenAI."), "{text}");
    assert_eq!(
        store.api_keys().get("AZURE_OPENAI_API_KEY").map(String::as_str),
        Some("azure-key-never-shown")
    );
    let settings = settings_of(&store);
    assert_eq!(settings["provider"], "openai-responses");
    assert_eq!(settings["api_key_env"], "AZURE_OPENAI_API_KEY");
    assert_eq!(settings["api_base"], "https://contoso-ai.openai.azure.com/openai/v1");
    assert_eq!(settings["model"], "prod-gpt");
    let _ = fs::remove_dir_all(&dir);
}

/// Foundry Claude: the deployment name is offered as the preset's Claude model, and the address is the Foundry
/// `/anthropic` one (`test_azure.test_claude_in_foundry_offers_a_deployment_named_for_the_model`).
#[test]
fn login_azure_claude_offers_the_model_as_the_deployment_name() {
    let dir = scratch("login-azure-claude");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"azure-key-never-shown\n".to_vec());

    let args = LoginArgs {
        service: Some("azure-claude".to_string()),
        resource: Some("contoso-ai".to_string()),
        default: true,
        ..LoginArgs::default()
    };
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 0);
    let settings = settings_of(&store);
    assert_eq!(settings["provider"], "anthropic");
    assert_eq!(settings["api_key_env"], "ANTHROPIC_FOUNDRY_API_KEY");
    assert_eq!(
        settings["api_base"],
        "https://contoso-ai.services.ai.azure.com/anthropic"
    );
    assert_eq!(settings["model"], "claude-opus-5-5");
    let _ = fs::remove_dir_all(&dir);
}

/// Without a resource nothing is saved; the sentence names the place and says to pass `--resource`
/// (`test_azure.test_claude_in_foundry_offers_a_deployment_named_for_the_model`).
#[test]
fn login_azure_without_a_resource_saves_nothing_and_names_the_place() {
    let dir = scratch("login-azure-no-resource");
    let store = Store::at(dir.join("home"));
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut input = Cursor::new(b"azure-key-never-shown\n".to_vec());

    let args = LoginArgs {
        service: Some("azure".to_string()),
        ..LoginArgs::default()
    };
    let code = auth::login_with(&store, &args, &mut input, &mut out, &mut err, false).unwrap();
    assert_eq!(code, 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Enter a resource name like my-resource. Pass --resource.\n"
    );
    assert!(store.api_keys().is_empty());
    assert!(!freehand_session::paths::settings_path_under(store.root()).exists());
    let _ = fs::remove_dir_all(&dir);
}

/// `status` counts a Bedrock key like any other service's, and `logout bedrock` removes it with upstream's two
/// sentences (`cli.login_key`, cli.cmd_login).
#[test]
fn bedrock_shows_in_status_and_logs_out() {
    let _serial = aws_env_lock();
    let _no_token = EnvGuard::remove("AWS_BEARER_TOKEN_BEDROCK");
    let dir = scratch("bedrock-status");
    let store = Store::at(dir.join("home"));
    store
        .set_api_key("AWS_BEARER_TOKEN_BEDROCK", Some("bedrock-key-never-shown"))
        .unwrap();

    let (lines, code) = status_lines(&store).unwrap();
    assert_eq!(code, 0);
    assert!(
        lines.contains(&"API key AWS_BEARER_TOKEN_BEDROCK: saved".to_string()),
        "{lines:?}"
    );

    let mut out = Vec::new();
    let code = run_logout(&store, Some("bedrock"), None, &mut out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Removed the saved Amazon Bedrock API key.\n"
    );
    assert!(store.api_keys().is_empty());

    let mut out = Vec::new();
    run_logout(&store, Some("bedrock"), None, &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "No Amazon Bedrock API key is saved.\n");
    let _ = fs::remove_dir_all(&dir);
}
