//! Google Cloud Application Default Credentials (ADC) for Vertex AI.
//!
//! Ported from `auth.login`. Vertex AI takes no API key: a request carries an access token from the
//! person's Google Cloud sign-in, which `gcloud auth application-default login` writes to a well-known file (or which
//! `GOOGLE_APPLICATION_CREDENTIALS` names). Upstream reads and refreshes that file through Google's optional
//! `google-auth` library; this crate has no such library, so it reads the file itself and performs the two grants the
//! ADC file types stand for.
//!
//! What is implemented and what is not:
//!
//! * `authorized_user` (what `gcloud auth application-default login` writes): the refresh-token grant against the
//!   file's `token_uri` (default `https://oauth2.googleapis.com/token`). This is the sign-in `freehand login vertex`
//!   points at.
//! * `service_account`: the RS256 JWT-bearer grant Google's client uses, signed locally with the key in the file
//!   (`ring`; PKCS#8 PEM). Scope is `cloud-platform`, `aud` is the file's `token_uri`; no network call is made here,
//!   the returned [`TokenRequest`] is the POST the caller performs.
//! * `external_account` / `impersonated_service_account` / `gdch_service_account`: google-auth supports them, this
//!   build parses them as present and refuses the refresh with the same honest sentence.
//! * The metadata-server branch (a Google machine with no file): `google_credentials_file()` returns `None` there,
//!   exactly as upstream's does; upstream's `google-auth` would then ask the metadata server, which this build does
//!   not do. Documented, not faked.
//!
//! `google_problem()` is upstream's sentence-for-sentence answer except for one deliberate substitution: upstream
//! returns [`INSTALL`] when the `google.auth` package cannot be imported. Rust never needs that package, so the
//! present/absent test is the file itself — "present" means a credential file exists **and parses**, which is the
//! same state in which upstream's `google.auth.default()` would hand back credentials (spec §7.1). A file that exists
//! but does not parse answers [`LOGIN`], which is the sentence upstream shows when `google.auth.default()` raises
//! `DefaultCredentialsError` for that file.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use freehand_core::jsonnum;

use crate::error::ModelError;
use crate::send::HttpOnce;

/// `auth.GOOGLE_INSTALL`.
///
/// Upstream returns it whenever `google-auth` is not importable. This build never needs the library, so nothing here
/// returns it; it is kept exported so the CLI and the server can compare against it without copying the sentence,
/// and so the documented difference is named in one place.
pub const INSTALL: &str = "Vertex AI needs Google's sign-in library: pip install 'freehand-ai[vertex]'";

/// `auth.GOOGLE_LOGIN`.
pub const LOGIN: &str = "Not signed in to Google Cloud. Run `gcloud auth application-default login`.";

/// `auth.GOOGLE_SCOPES`: the one scope `google.auth.default(scopes=...)` asks for.
pub const SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform";

/// `google.auth._GOOGLE_OAUTH2_TOKEN_ENDPOINT`: the `token_uri` google-auth assumes when an ADC file names none.
pub const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

/// The Vertex AI Claude API version the SDK puts in the request body (`anthropic.lib.vertex.DEFAULT_VERSION`).
pub const VERTEX_ANTHROPIC_VERSION: &str = "vertex-2023-10-16";

/// One ADC file, in the shape the grants need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credentials {
    /// `gcloud auth application-default login`'s file: a refresh token plus the OAuth client it belongs to.
    AuthorizedUser {
        client_id: String,
        client_secret: String,
        refresh_token: String,
        token_uri: String,
    },
    /// A service account key. Present, and signed locally into the JWT-bearer grant.
    ServiceAccount {
        client_email: String,
        private_key: String,
        token_uri: String,
    },
    /// A file type google-auth knows and this build does not: present, refresh refused with [`Credentials::token_request`].
    Other { kind: String },
}

/// The POST a refresh is: the URL and the form fields, in the order google-auth sends them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRequest {
    pub url: String,
    pub form: Vec<(String, String)>,
}

/// A refreshed access token, with the instant it stops being valid (UNIX seconds).
#[derive(Debug, Clone, PartialEq)]
pub struct AccessToken {
    pub token: String,
    pub expires_at: f64,
}

/// Why a token could not be produced, in the two kinds the caller treats differently.
///
/// * [`GoogleError::Login`] is upstream's `NeedLogin`: only a new sign-in fixes it, so it is not retried.
/// * [`GoogleError::Transport`] is upstream's `AuthError`: Google could not be reached, which is worth another attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleError {
    Login(String),
    Transport(String),
}

impl GoogleError {
    pub fn message(&self) -> &str {
        match self {
            GoogleError::Login(message) | GoogleError::Transport(message) => message,
        }
    }

    /// The failure a model call reports when the credential step stops it.
    ///
    /// Upstream raises `NeedLogin`/`AuthError` outside the provider's `HTTPStatusError`, so there is no HTTP status to
    /// mirror. A sign-in problem is given the `401` slug (a credential the service would refuse) and a transport
    /// problem status `0` (no answer at all), which is how this crate already tells those two apart.
    pub fn into_model_error(self) -> ModelError {
        match self {
            GoogleError::Login(message) => ModelError::new(401, message),
            GoogleError::Transport(message) => ModelError::new(0, message),
        }
    }
}

impl std::fmt::Display for GoogleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for GoogleError {}

/// `Path(os.environ.get("GOOGLE_APPLICATION_CREDENTIALS")).expanduser()`-compatible, cheaply: a leading `~` is the
/// person's home. Python's `expanduser` leaves an unknown `~user` alone, which is what this does too.
fn expand_user(text: &str) -> PathBuf {
    let rest = text.strip_prefix('~');
    match rest {
        Some("") => home_dir().unwrap_or_else(|| PathBuf::from(text)),
        Some(rest) if rest.starts_with('/') || rest.starts_with('\\') => match home_dir() {
            Some(home) => home.join(rest.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(text),
        },
        _ => PathBuf::from(text),
    }
}

/// `Path.home()`: `HOME` on Unix and `USERPROFILE`/`HOMEDRIVE`+`HOMEPATH` on Windows, like Python's `ntpath`.
fn home_dir() -> Option<PathBuf> {
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if cfg!(windows) {
        if let Some(profile) = nonempty("USERPROFILE") {
            return Some(PathBuf::from(profile));
        }
        match (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
            (Some(drive), Some(path)) => {
                let mut home = drive;
                home.push(path);
                Some(PathBuf::from(home))
            }
            _ => None,
        }
    } else {
        nonempty("HOME").map(PathBuf::from)
    }
}

/// `auth.google_credentials_file()` (`auth.google_credentials_file`).
///
/// `GOOGLE_APPLICATION_CREDENTIALS` wins wherever it is set (the path is returned even when it does not exist, so
/// [`problem`] can name it). Otherwise Windows reads `%APPDATA%\gcloud\application_default_credentials.json` and every
/// other platform `$CLOUDSDK_CONFIG` or `~/.config/gcloud/...`; the file is returned only when it is a file, which is
/// `found if found.is_file() else None` upstream.
pub fn credentials_file() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|value| !value.is_empty()) {
        return Some(expand_user(&named.to_string_lossy()));
    }
    let root = if cfg!(windows) {
        match std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
            Some(appdata) => PathBuf::from(appdata).join("gcloud"),
            None => home_dir()?.join("AppData").join("Roaming").join("gcloud"),
        }
    } else {
        match std::env::var_os("CLOUDSDK_CONFIG").filter(|value| !value.is_empty()) {
            Some(config) => PathBuf::from(config),
            None => home_dir()?.join(".config").join("gcloud"),
        }
    };
    let found = root.join("application_default_credentials.json");
    found.is_file().then_some(found)
}

/// `auth.google_installed()` as this build can answer it (spec §7.1): the credential file exists **and parses**.
///
/// Upstream asks whether the optional `google.auth` package is importable. Rust carries no such package, so the
/// library half of upstream's test is not a property of this machine at all; what decides "present" here is the state
/// `google.auth.default()` would read, which is the file.
pub fn installed() -> bool {
    credentials_file().is_some_and(|path| read_credentials(&path).is_ok())
}

/// `auth.google_problem()` (`auth.google_problem`), with the documented `google-auth` substitution above.
///
/// Returns the sentence to show, or `None` when a credential file is there and parses. Reads files only: whether the
/// sign-in still works is learned when a token is asked for, exactly as upstream says.
pub fn problem() -> Option<String> {
    if let Some(named) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|value| !value.is_empty()) {
        let path = expand_user(&named.to_string_lossy());
        if !path.is_file() {
            return Some(format!(
                "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.",
                path.display()
            ));
        }
    }
    match credentials_file() {
        Some(path) if read_credentials(&path).is_ok() => None,
        // Upstream's `google_token` turns a `DefaultCredentialsError` from a present-but-unreadable file into the
        // login sentence; the same sentence is the honest answer here.
        Some(_) | None => Some(LOGIN.to_string()),
    }
}

/// [`problem`] is `None`: the state the credentials rows and `login` print as signed in.
pub fn ready() -> bool {
    problem().is_none()
}

/// Read and parse one ADC file. The error is a diagnostic for the report/tests, never shown as-is: [`problem`] maps
/// it to upstream's sentences.
pub fn read_credentials(path: &Path) -> Result<Credentials, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("{} cannot be read ({error})", path.display()))?;
    parse_credentials(&text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Parse ADC JSON text (`google.auth._get_application_default_credential_from_file`).
pub fn parse_credentials(text: &str) -> Result<Credentials, String> {
    let value: Value = serde_json::from_str(text).map_err(|error| format!("not valid JSON ({error})"))?;
    from_value(&value)
}

/// Parse one ADC JSON object. A file whose `type` google-auth does not know counts as absent, which is what
/// `_get_application_default_credential_from_file` raises a `ValueError` for.
pub fn from_value(value: &Value) -> Result<Credentials, String> {
    let Some(object) = value.as_object() else {
        return Err("not a JSON object".to_string());
    };
    let kind = object.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "authorized_user" => Ok(Credentials::AuthorizedUser {
            client_id: required(object, "client_id")?,
            client_secret: required(object, "client_secret")?,
            refresh_token: required(object, "refresh_token")?,
            token_uri: token_uri(object),
        }),
        "service_account" => Ok(Credentials::ServiceAccount {
            client_email: required(object, "client_email")?,
            private_key: required(object, "private_key")?,
            token_uri: token_uri(object),
        }),
        "external_account" | "impersonated_service_account" | "gdch_service_account" => {
            Ok(Credentials::Other { kind: kind.to_string() })
        }
        other => Err(format!("unsupported credentials type {other:?}")),
    }
}

fn required(object: &serde_json::Map<String, Value>, key: &str) -> Result<String, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("the {key:?} field is missing"))
}

fn token_uri(object: &serde_json::Map<String, Value>) -> String {
    object
        .get("token_uri")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_TOKEN_URI)
        .to_string()
}

impl Credentials {
    /// What refreshing these credentials costs. `authorized_user` is the implemented grant; every other type is a
    /// documented gap that says how to get a sign-in that does work.
    pub fn token_request(&self) -> Result<TokenRequest, GoogleError> {
        match self {
            Credentials::AuthorizedUser {
                client_id,
                client_secret,
                refresh_token,
                token_uri,
            } => Ok(TokenRequest {
                url: token_uri.clone(),
                // `google.oauth2.credentials.Credentials.refresh`: the refresh-token grant.
                form: vec![
                    ("grant_type".to_string(), "refresh_token".to_string()),
                    ("refresh_token".to_string(), refresh_token.clone()),
                    ("client_id".to_string(), client_id.clone()),
                    ("client_secret".to_string(), client_secret.clone()),
                ],
            }),
            Credentials::ServiceAccount {
                client_email,
                private_key,
                token_uri,
            } => {
                let assertion = service_account_jwt(client_email, private_key, token_uri)?;
                Ok(TokenRequest {
                    url: token_uri.clone(),
                    // `google.oauth2.service_account.Credentials.refresh`: the JWT-bearer grant (`_grant_type`).
                    form: vec![
                        (
                            "grant_type".to_string(),
                            "urn:ietf:params:oauth:grant-type:jwt-bearer".to_string(),
                        ),
                        ("assertion".to_string(), assertion),
                    ],
                })
            }
            Credentials::Other { kind } => Err(GoogleError::Login(format!(
                "The Google Cloud credential is of type {kind:?}, which this build cannot refresh yet. \
                 Run `gcloud auth application-default login` to use your own sign-in instead."
            ))),
        }
    }
}

/// The scope google-auth's service-account grant requests when none is set.
const CLOUD_PLATFORM_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

fn b64url(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The DER inside a PKCS#8 `PRIVATE KEY` PEM (`google-auth`'s service-account key file).
fn pem_der(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let begin = "-----BEGIN PRIVATE KEY-----";
    let end = "-----END PRIVATE KEY-----";
    let start = pem.find(begin)? + begin.len();
    let stop = pem[start..].find(end)? + start;
    let body: String = pem[start..stop].chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// `google.oauth2.service_account.Credentials._make_authorization_grant_assertion`: RS256 over
/// `{"alg":"RS256","typ":"JWT"}` concatenated with the claims, with the token endpoint as `aud`.
fn service_account_jwt(email: &str, private_key_pem: &str, token_uri: &str) -> Result<String, GoogleError> {
    let der = pem_der(private_key_pem).ok_or_else(|| {
        GoogleError::Login("The Google Cloud service account key is not a PKCS#8 PEM private key.".to_string())
    })?;
    let key = ring::signature::RsaKeyPair::from_pkcs8(&der).map_err(|error| {
        GoogleError::Login(format!(
            "The Google Cloud service account key could not be read: {error}"
        ))
    })?;
    let issued = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let header = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = serde_json::json!({
        "iss": email,
        "scope": CLOUD_PLATFORM_SCOPE,
        "aud": token_uri,
        "iat": issued,
        "exp": issued + 3600,
    });
    let claims = serde_json::to_string(&claims).map_err(|error| {
        GoogleError::Login(format!(
            "The Google Cloud service account claim could not be built: {error}"
        ))
    })?;
    let signing_input = format!("{header}.{}", b64url(claims.as_bytes()));
    let mut signature = vec![0u8; key.public().modulus_len()];
    key.sign(
        &ring::signature::RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        signing_input.as_bytes(),
        &mut signature,
    )
    .map_err(|error| GoogleError::Login(format!("The Google Cloud service account key could not sign: {error}")))?;
    Ok(format!("{signing_input}.{}", b64url(&signature)))
}

/// `google.auth._client._handle_error_response`: the text a refused refresh is rendered with. Google's own client
/// prefers `error_description` and falls back to `error`; a body with neither is rendered as the body text.
fn refresh_error_detail(body: &Value) -> String {
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    text("error_description").or_else(|| text("error")).unwrap_or_else(|| {
        if body.is_null() {
            "unexpected response from the token endpoint".to_string()
        } else {
            body.to_string()
        }
    })
}

/// `google.auth.credentials.Credentials.expiry`: an access token is valid while `expires_at > now`.
pub fn valid_at(token: &AccessToken, now: f64) -> bool {
    token.expires_at > now
}

/// The token a token-endpoint JSON answer carries (`_TokenResponse`), or the refresh-failure detail.
pub fn token_from_response(value: &Value, now: f64) -> Result<AccessToken, String> {
    if let Some(token) = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
    {
        let lifetime = value
            .get("expires_in")
            .and_then(|seconds| jsonnum::as_f64(seconds).or_else(|| seconds.as_str()?.parse().ok()))
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .unwrap_or(3600.0);
        return Ok(AccessToken {
            token: token.to_string(),
            expires_at: now + lifetime,
        });
    }
    Err(refresh_error_detail(value))
}

/// The sentence upstream renders for a refused refresh (`auth.google_problem`).
pub fn refresh_failure(detail: &str) -> String {
    format!("The Google sign-in could not be refreshed ({detail}). Run `gcloud auth application-default login`.")
}

/// The cache of the access token this process last fetched. One entry is enough: the sign-in is one account per
/// machine, and a token is valid for an hour.
struct Cached {
    token: AccessToken,
}

fn cache() -> &'static Mutex<Option<Cached>> {
    static CACHE: OnceLock<Mutex<Option<Cached>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// Forget the cached token, so the next call refreshes even though the old one has not expired yet. This is what a
/// service's `401` means (`agent.Agent.call_model`: `force_refresh = True`).
pub fn forget_token() {
    if let Ok(mut slot) = cache().lock() {
        *slot = None;
    }
}

/// The cached token while it is still valid, for callers that only want to know whether one is held.
pub fn cached_token(now: f64) -> Option<String> {
    let slot = cache().lock().ok()?;
    slot.as_ref()
        .filter(|cached| valid_at(&cached.token, now))
        .map(|cached| cached.token.token.clone())
}

/// `auth.google_token(force_refresh)` (`auth.google_token`) over an injected HTTP call.
///
/// The token is cached for its lifetime. A refused refresh is upstream's `NeedLogin` with the refresh sentence; an
/// unreachable Google is its `AuthError` sentence, worth retrying.
pub async fn access_token(http: &dyn HttpOnce, force_refresh: bool) -> Result<String, GoogleError> {
    if !force_refresh {
        if let Ok(slot) = cache().lock() {
            if let Some(cached) = slot.as_ref().filter(|cached| valid_at(&cached.token, now_secs())) {
                return Ok(cached.token.token.clone());
            }
        }
    }
    let path = credentials_file().ok_or_else(|| GoogleError::Login(LOGIN.to_string()))?;
    let credentials = read_credentials(&path).map_err(|_| GoogleError::Login(LOGIN.to_string()))?;
    let request = credentials.token_request()?;
    let body = form_encode(&request.form);
    let response = http
        .post(
            &request.url,
            vec![(
                "Content-Type".to_string(),
                "application/x-www-form-urlencoded".to_string(),
            )],
            body.into_bytes(),
        )
        .await
        .map_err(|error| {
            GoogleError::Transport(format!(
                "Google's sign-in service could not be reached: {}",
                error.display_message()
            ))
        })?;
    let value: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if !response.status.is_success() {
        forget_token();
        return Err(GoogleError::Login(refresh_failure(&refresh_error_detail(&value))));
    }
    let token = token_from_response(&value, now_secs()).map_err(|detail| {
        forget_token();
        GoogleError::Login(refresh_failure(&detail))
    })?;
    if let Ok(mut slot) = cache().lock() {
        *slot = Some(Cached { token: token.clone() });
    }
    Ok(token.token)
}

/// `urllib.parse.urlencode`: the form the OAuth token endpoint takes, percent-encoded the same way.
pub fn form_encode(fields: &[(String, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in fields {
        serializer.append_pair(name, value);
    }
    serializer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Response;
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
        let jwt = service_account_jwt("a@b.iam.gserviceaccount.com", &pem, DEFAULT_TOKEN_URI)
            .expect("a generated RSA key signs");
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
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
        assert_eq!(b64url(b"hi"), "aGk");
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
}
