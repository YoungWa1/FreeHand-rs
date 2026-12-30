//! The ChatGPT (OpenAI plan) OAuth token the runtime sends instead of an API key.
//!
//! Upstream `Agent.credentials` (`agent.Agent.credentials`) treats a sign-in as a credential when
//! `plan_signs(config)` is true: `auth.Store().access_token(force_refresh)` reads `auth.json`, returns a valid token,
//! or refreshes it with the 300-second margin. The token is then sent as `Authorization: Bearer` and the Responses
//! body is built with `plan` true, which also forces streaming.
//!
//! This module is the provider-side half: it reads and writes the same `auth.json` the CLI's `Store` writes, with
//! the same Python `indent=1` bytes, and performs the same refresh grant. The caller passes the file path, so the
//! agent, the server and the CLI all use one implementation and none of them has to depend on another crate.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_core::jsonnum;
use freehand_core::lock::{acquire_ordered, LockKind, DEFAULT_TIMEOUTS};
use serde_json::{Map, Value};

use crate::error::{error_code, ModelError};
use crate::send::HttpOnce;

/// `auth.REFRESH_MARGIN_S`: refresh this long before expiry.
pub const REFRESH_MARGIN_S: f64 = 300.0;
/// `auth.RESOURCE` (`auth.REFRESH_MARGIN_S`): the API the access token is for.
pub const RESOURCE: &str = "https://api.openai.com/v1";
/// `auth.PLAN_SCOPE` (`auth.REFRESH_MARGIN_S`): the scope that lets the token draw on the plan.
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// `auth.TERMINAL_REFRESH_ERRORS`: the errors that mean the token set is gone.
pub const TERMINAL_REFRESH_ERRORS: &[&str] = &[
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];

/// Why a token could not be produced. [`Error::NeedLogin`] is upstream's `NeedLogin`: no refresh will help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NeedLogin(String),
    Auth(String),
}

impl Error {
    pub fn message(&self) -> &str {
        match self {
            Error::NeedLogin(message) | Error::Auth(message) => message,
        }
    }

    /// The failure the turn loop sees. `status == 0` with the `need_login` code keeps the sentence whole through
    /// `failure_text` (upstream lets `NeedLogin` escape `credentials()` the same way).
    pub fn into_model_error(self) -> ModelError {
        let code = match self {
            Error::NeedLogin(_) => Some("need_login"),
            Error::Auth(_) => Some("auth_refresh"),
        };
        ModelError::new(0, self.message().to_string()).with_code(code.map(str::to_string))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for Error {}

/// `auth.auth_base()`: `$FREEHAND_AUTH_BASE` or `https://auth.openai.com`, without a trailing slash.
pub fn auth_base() -> String {
    let configured = std::env::var("FREEHAND_AUTH_BASE").unwrap_or_default();
    let base = if configured.trim().is_empty() {
        "https://auth.openai.com".to_string()
    } else {
        configured
    };
    base.trim_end_matches('/').to_string()
}

/// The account `data["accounts"][data["active"]]`, or `None` (`auth.Store.active`).
fn active_account(data: &Value) -> Option<&Value> {
    let subject = data.get("active")?.as_str()?;
    data.get("accounts")?.get(subject).filter(|account| account.is_object())
}

/// `Store.has_login` (`auth.Store.has_login`): a refresh token *and* the plan scope.
pub fn has_login(auth_json: &Path) -> bool {
    let data = match read_document(auth_json) {
        Ok(data) => data,
        Err(_) => return false,
    };
    active_account(&data)
        .map(|account| truthy(account.get("refresh_token")) && truthy(account.get("plan_usage")))
        .unwrap_or(false)
}

/// `Store.load`: a missing file is an empty document; a file that is not an object is an error.
///
/// The read goes through [`freehand_core::fsutil::read_text`] (`auth.Store.load` → `osutil.read_text`, 0.2.0): on
/// Windows a state file being replaced by another process can refuse a read for a moment, and that is not a corrupt
/// sign-in.
pub fn read_document(auth_json: &Path) -> Result<Value, Error> {
    let mut data = match freehand_core::fsutil::read_text(auth_json) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|error| {
            Error::Auth(format!(
                "{} is not valid JSON ({error}). Fix it, or move the file away.",
                auth_json.display()
            ))
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => {
            return Err(Error::Auth(format!(
                "{} cannot be read ({error}).",
                auth_json.display()
            )))
        }
    };
    let object = data.as_object_mut().ok_or_else(|| {
        Error::Auth(format!(
            "{} must hold a JSON object ({{...}}). Fix it, or move the file away.",
            auth_json.display()
        ))
    })?;
    object.entry("active").or_insert(Value::Null);
    object.entry("accounts").or_insert_with(|| Value::Object(Map::new()));
    // R3 (2026-12-18): unseal the credential fields (Windows DPAPI envelopes; legacy plain values pass through).
    freehand_core::secrets::reveal_document(&mut data);
    if freehand_core::secrets::has_unrevealed_secrets(&data) {
        return Err(Error::Auth(format!(
            "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
            auth_json.display()
        )));
    }
    Ok(data)
}

/// The temporary name for one writer (`auth.Store._write_private`, 0.2.1): pid plus a thread-specific tag.
fn save_temporary_path(auth_json: &Path) -> PathBuf {
    static NEXT_THREAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    thread_local! {
        static THREAD_TAG: u64 = NEXT_THREAD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let name = auth_json
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "auth.json".to_string());
    let thread = THREAD_TAG.with(|tag| *tag);
    auth_json.with_file_name(format!(".{name}.{}.{thread}.tmp", std::process::id()))
}

/// `Store.save`: Python's `indent=1` bytes through a sibling temporary file.
fn save_document(auth_json: &Path, data: &Value) -> Result<(), Error> {
    if let Some(parent) = auth_json.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::Auth(format!("{} cannot be created ({error}).", parent.display())))?;
        // `auth.home`: the home is 0700 and the file 0600 on POSIX. Windows has no equivalent mode bits.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    // R3: seal the credential fields on save only when `FREEHAND_ENCRYPT_AUTH=1`; the default keeps the
    // upstream plain byte contract (`docs/18` L-79). Reading always accepts sealed values.
    let mut stored = data.clone();
    freehand_core::secrets::protect_for_save(&mut stored, Some(auth_json)).map_err(Error::Auth)?;
    let text = freehand_core::jsonpy::dumps_indent_ascii(&stored);
    let temp = save_temporary_path(auth_json);
    let mut file = std::fs::File::create(&temp)
        .map_err(|error| Error::Auth(format!("{} cannot be written ({error}).", temp.display())))?;
    use std::io::Write;
    file.write_all(text.as_bytes())
        .map_err(|error| Error::Auth(format!("{} cannot be written ({error}).", temp.display())))?;
    // `os.fsync` after the write: a token that is reported as saved must survive a power cut.
    let _ = file.sync_all();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    drop(file);
    std::fs::rename(&temp, auth_json).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        Error::Auth(format!("{} cannot be replaced ({error}).", auth_json.display()))
    })?;
    Ok(())
}

/// `Store.lock_path()`: the empty carrier file next to `auth.json` (`auth.Store`).
fn lock_path(auth_json: &Path) -> PathBuf {
    auth_json.with_file_name("auth.lock")
}

/// `Store.access_token(force_refresh)` (`auth.Store.access_token`).
pub async fn access_token(http: &dyn HttpOnce, auth_json: &Path, force_refresh: bool) -> Result<String, Error> {
    access_token_from(http, auth_json, force_refresh, None).await
}

/// [`access_token`] with an account already read by the caller (`auth.Store.access_token`'s second read).
pub async fn access_token_from(
    http: &dyn HttpOnce,
    auth_json: &Path,
    force_refresh: bool,
    first_read: Option<Value>,
) -> Result<String, Error> {
    let account = match first_read {
        Some(account) => account,
        None => {
            let data = read_document(auth_json)?;
            active_account(&data).cloned().ok_or_else(not_signed_in)?
        }
    };
    if !truthy(account.get("refresh_token")) {
        return Err(not_signed_in());
    }
    let now = now_secs();
    if !force_refresh && number(account.get("expires_at")) - REFRESH_MARGIN_S > now {
        if let Some(token) = account.get("access_token").filter(|token| truthy(Some(token))) {
            return Ok(py_text(token));
        }
    }
    let seen = account
        .get("access_token")
        .filter(|token| truthy(Some(token)))
        .map(py_text);

    // Refresh tokens rotate: a second refresh at the same time would invalidate one of them. The lock and the
    // reload are upstream's whole point; the guard is dropped when this function returns.
    //
    // `auth.lock` is a `LockKind::Custom` carrier: no named layer is held while a refresh runs, and custom
    // carriers share the last slot of the global order (`Session` < `Home` < `Config` < `Custom`). The deadline is
    // this site's old 10 s, now spelled as the shared `DEFAULT_TIMEOUTS` (10 s open + 10 s wait).
    let _guard = acquire_ordered(LockKind::Custom("auth.lock"), &lock_path(auth_json), DEFAULT_TIMEOUTS)
        .map_err(|error| Error::Auth(format!("could not lock {} ({error})", auth_json.display())))?;
    let mut data = read_document(auth_json)?;
    let subject = data
        .get("active")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(not_signed_in)?;
    let current = data
        .get("accounts")
        .and_then(|accounts| accounts.get(&subject))
        .filter(|account| account.is_object())
        .filter(|account| truthy(account.get("refresh_token")))
        .cloned()
        .ok_or_else(not_signed_in)?;
    let fresh = number(current.get("expires_at")) - REFRESH_MARGIN_S > now;
    if fresh {
        let current_token = current
            .get("access_token")
            .filter(|token| truthy(Some(token)))
            .map(py_text);
        // A forced refresh that another process already did: theirs is the valid one.
        if !force_refresh || current_token != seen {
            if let Some(token) = current_token {
                return Ok(token);
            }
        }
    }
    let client_id = py_text(current.get("client_id").unwrap_or(&Value::Null));
    let refresh_token = py_text(current.get("refresh_token").unwrap_or(&Value::Null));
    let form = crate::google::form_encode(&[
        ("grant_type".to_string(), "refresh_token".to_string()),
        ("client_id".to_string(), client_id),
        ("refresh_token".to_string(), refresh_token),
        // No scope: refreshing keeps the grant the sign-in made (`auth.Store._locked`).
        ("resource".to_string(), RESOURCE.to_string()),
    ]);
    let reply = http
        .post(
            &format!("{}/api/accounts/oauth/token", auth_base()),
            vec![
                (
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string(),
                ),
                ("Accept".to_string(), "application/json".to_string()),
            ],
            form.into_bytes(),
        )
        .await
        .map_err(|error| Error::Auth(format!("token refresh failed ({})", error.display_message())))?;
    if !reply.status.is_success() {
        let status = reply.status.as_u16();
        let code = error_code(&reply.body);
        if let Some(code) = code.as_deref().filter(|code| TERMINAL_REFRESH_ERRORS.contains(code)) {
            if let Some(Value::Object(accounts)) = data.get_mut("accounts") {
                if let Some(account) = accounts.get_mut(&subject) {
                    clear_tokens(account);
                }
            }
            save_document(auth_json, &data)?;
            return Err(Error::NeedLogin(format!(
                "the ChatGPT sign-in is no longer valid ({code}); run `freehand login`"
            )));
        }
        return Err(Error::Auth(format!(
            "token refresh failed (HTTP {status}, {})",
            code.unwrap_or_else(|| "no error code".to_string())
        )));
    }
    let token: Value = serde_json::from_str(reply.body.trim())
        .map_err(|error| Error::Auth(format!("token refresh failed (unreadable answer: {error})")))?;
    {
        let Some(Value::Object(accounts)) = data.get_mut("accounts") else {
            return Err(Error::Auth("auth.json:accounts must hold a JSON object".to_string()));
        };
        let Some(account) = accounts.get_mut(&subject) else {
            return Err(not_signed_in());
        };
        apply_token_response(account, &token, now)?;
        let access = account.get("access_token").map(py_text).unwrap_or_default();
        save_document(auth_json, &data)?;
        Ok(access)
    }
}

fn not_signed_in() -> Error {
    Error::NeedLogin("not signed in with ChatGPT; run `freehand login`".to_string())
}

/// `_apply_token_response` (`auth._apply_token_response`): access token, expiry, scopes and rotated refresh token together.
pub fn apply_token_response(account: &mut Value, token: &Value, now: f64) -> Result<(), Error> {
    for field in ["access_token", "refresh_token", "expires_in"] {
        if !truthy(token.get(field)) {
            return Err(Error::Auth(format!("token response is missing {field}")));
        }
    }
    let access_token = py_text(token.get("access_token").unwrap_or(&Value::Null));
    let refresh_token = py_text(token.get("refresh_token").unwrap_or(&Value::Null));
    let expires_in = number(token.get("expires_in"));
    let token_type = match token.get("token_type").filter(|kind| truthy(Some(kind))) {
        Some(kind) => py_text(kind),
        None => "Bearer".to_string(),
    };
    let mut scopes: Vec<Value> = match token.get("scope").filter(|scope| truthy(Some(scope))) {
        Some(scope) => py_text(scope)
            .split_whitespace()
            .map(|scope| Value::String(scope.to_string()))
            .collect(),
        None => Vec::new(),
    };
    if scopes.is_empty() {
        if let Some(Value::Array(previous)) = account.get("scopes").filter(|scopes| truthy(Some(scopes))) {
            scopes = previous.clone();
        }
    }
    let plan_usage = scopes.iter().any(|scope| scope.as_str() == Some(PLAN_SCOPE));
    let object = account
        .as_object_mut()
        .ok_or_else(|| Error::Auth("auth.json account record must hold a JSON object".to_string()))?;
    object.insert("access_token".to_string(), Value::String(access_token));
    object.insert("refresh_token".to_string(), Value::String(refresh_token));
    object.insert("token_type".to_string(), Value::String(token_type));
    object.insert("expires_at".to_string(), number_value(now + expires_in));
    object.insert("scopes".to_string(), Value::Array(scopes));
    object.insert("plan_usage".to_string(), Value::Bool(plan_usage));
    object.insert("saved_at".to_string(), Value::String(utc_stamp(now)));
    if let Some(id_token) = token.get("id_token").filter(|token| truthy(Some(token))) {
        object.insert("id_token".to_string(), id_token.clone());
    }
    Ok(())
}

/// `_clear_tokens` (`auth._clear_tokens`): only the four token fields go.
pub fn clear_tokens(account: &mut Value) {
    if let Some(object) = account.as_object_mut() {
        for key in ["access_token", "refresh_token", "id_token", "expires_at"] {
            object.remove(key);
        }
    }
}

fn truthy(value: Option<&Value>) -> bool {
    freehand_core::py::truthy_opt(value)
}

fn number(value: Option<&Value>) -> f64 {
    value
        .and_then(|value| match value {
            Value::Number(_) => jsonnum::as_f64(value),
            Value::String(text) => text.parse::<f64>().ok(),
            _ => None,
        })
        .unwrap_or(0.0)
}

fn number_value(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn py_text(value: &Value) -> String {
    freehand_core::py::py_str(value)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// `auth._utc`: the ISO-8601 stamp `saved_at` carries.
fn utc_stamp(now: f64) -> String {
    let seconds = now.max(0.0) as u64;
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    let (year, month, day) = freehand_core::civil::civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Response;
    use std::pin::Pin;
    use std::sync::Mutex;

    struct Fake {
        reply: Response,
        calls: Mutex<Vec<String>>,
    }

    impl HttpOnce for Fake {
        fn post<'a>(
            &'a self,
            url: &'a str,
            _headers: Vec<(String, String)>,
            body: Vec<u8>,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<Response, ModelError>> + Send + 'a>> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("{url} {}", String::from_utf8_lossy(&body)));
                Ok(self.reply.clone())
            })
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-chatgpt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("auth.json")
    }

    #[test]
    fn concurrent_writers_get_thread_specific_temporary_names() {
        let path = std::path::PathBuf::from("home").join("auth.json");
        let main = save_temporary_path(&path);
        let child_path = path.clone();
        let child = std::thread::spawn(move || save_temporary_path(&child_path))
            .join()
            .expect("worker finishes");
        assert_ne!(main, child);
        let prefix = format!(".auth.json.{}.", std::process::id());
        assert!(main.file_name().unwrap().to_string_lossy().starts_with(&prefix));
        assert!(child.file_name().unwrap().to_string_lossy().starts_with(&prefix));
        assert!(main.file_name().unwrap().to_string_lossy().ends_with(".tmp"));
        assert!(child.file_name().unwrap().to_string_lossy().ends_with(".tmp"));
    }

    fn write_login(path: &Path, expires_at: f64, plan: bool) {
        let value = serde_json::json!({
            "active": "acct",
            "accounts": {"acct": {
                "access_token": "old-token",
                "refresh_token": "refresh-1",
                "client_id": "client",
                "expires_at": expires_at,
                "plan_usage": plan,
                "scopes": ["openid", PLAN_SCOPE],
            }},
            "api_keys": {},
        });
        std::fs::write(path, freehand_core::jsonpy::dumps_indent_ascii(&value)).unwrap();
    }

    #[test]
    fn has_login_needs_a_refresh_token_and_the_plan_scope() {
        let path = scratch("has");
        write_login(&path, 9_999_999_999.0, true);
        assert!(has_login(&path));
        write_login(&path, 9_999_999_999.0, false);
        assert!(!has_login(&path));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn a_valid_token_is_returned_without_a_request() {
        let path = scratch("valid");
        write_login(&path, now_secs() + 3600.0, true);
        let http = Fake {
            reply: Response {
                status: reqwest::StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: "{}".to_string(),
            },
            calls: Mutex::new(Vec::new()),
        };
        assert_eq!(access_token(&http, &path, false).await.unwrap(), "old-token");
        assert!(http.calls.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn an_expired_token_is_refreshed_and_the_rotated_refresh_token_is_saved() {
        let path = scratch("refresh");
        write_login(&path, now_secs() - 1.0, true);
        let http = Fake {
            reply: Response {
                status: reqwest::StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::json!({
                    "access_token": "new-token",
                    "refresh_token": "refresh-2",
                    "expires_in": 3600,
                    "token_type": "Bearer",
                    "scope": "openid chatgpt.tokens.use.direct",
                })
                .to_string(),
            },
            calls: Mutex::new(Vec::new()),
        };
        assert_eq!(access_token(&http, &path, false).await.unwrap(), "new-token");
        let calls = http.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("/api/accounts/oauth/token"));
        assert!(calls[0].contains("refresh_token=refresh-1"));
        drop(calls);
        let saved = read_document(&path).unwrap();
        let account = &saved["accounts"]["acct"];
        assert_eq!(account["refresh_token"], "refresh-2");
        assert_eq!(account["access_token"], "new-token");
        assert_eq!(account["plan_usage"], true);
        // The writer is still Python's indent=1 shape.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("{\n \"active\":"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn a_terminal_refresh_error_clears_the_tokens_and_asks_for_login() {
        let path = scratch("need-login");
        write_login(&path, now_secs() - 1.0, true);
        let http = Fake {
            reply: Response {
                status: reqwest::StatusCode::BAD_REQUEST,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::json!({"error": {"code": "invalid_grant"}}).to_string(),
            },
            calls: Mutex::new(Vec::new()),
        };
        let error = access_token(&http, &path, true).await.unwrap_err();
        assert!(error.message().contains("no longer valid (invalid_grant)"));
        let saved = read_document(&path).unwrap();
        assert!(saved["accounts"]["acct"].get("refresh_token").is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
    #[cfg(unix)]
    #[test]
    fn saved_credentials_are_private_to_their_owner() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("freehand-auth-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auth.json");
        save_document(&path, &serde_json::json!({"active": "a", "accounts": {}})).unwrap();
        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(file_mode, 0o600, "auth.json must not be world-readable");
        assert_eq!(dir_mode, 0o700, "the home must not be world-traversable");
    }
}
