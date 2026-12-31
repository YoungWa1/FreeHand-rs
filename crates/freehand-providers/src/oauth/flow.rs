//! The browser sign-in flow and token lifecycle: `login`, `access_token` (refresh) and `logout`.

use serde_json::{Map, Value};

use freehand_core::py::{py_str, truthy as py_truthy};

use super::callback::CallbackServer;
use super::helpers::{auth_base, check_id_token, error_code, form_urlencode, py_float, utc_stamp};
use super::http::{code_challenge, random_token, Clock, Deps, HttpClient};
use super::policy;
use super::{
    AuthError, LoginStore, AGENT_NAME, DYNAMIC_CLIENT_ID, LOCK_TIMEOUT_MS, PLAN_SCOPE, REFRESH_MARGIN_S, RESOURCE,
    SCOPE, TERMINAL_REFRESH_ERRORS,
};

fn active_account(data: &Value) -> Option<Value> {
    let subject = data.get("active")?.as_str()?;
    data.get("accounts")?
        .get(subject)
        .filter(|account| account.is_object())
        .cloned()
}

fn account_mut(data: &mut Value) -> Option<&mut Value> {
    let subject = data.get("active")?.as_str()?.to_string();
    data.get_mut("accounts")?.get_mut(&subject)
}

// ----------------------------------------------------------------------------------------------------------------- //
// login
// ----------------------------------------------------------------------------------------------------------------- //

/// `auth.login(store, ...)` (`auth.login`): the browser sign-in, returning the account record and whether
/// this registration is the account's first.
pub fn login<S: LoginStore + ?Sized>(store: &S, deps: &Deps) -> Result<(Value, bool), AuthError> {
    let host_id = store.host_id()?;
    let existing = if deps.new_account { None } else { store.active()? };
    let reauth = existing
        .as_ref()
        .map(|account| py_truthy(account.get("client_id").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    let client_id = if reauth {
        existing
            .as_ref()
            .and_then(|account| account.get("client_id"))
            .map(py_str)
            .unwrap_or_else(|| DYNAMIC_CLIENT_ID.to_string())
    } else {
        DYNAMIC_CLIENT_ID.to_string()
    };
    let verifier = random_token(deps.rng);
    let state = random_token(deps.rng);
    let nonce = random_token(deps.rng);
    // The listener starts before the browser opens: a browser that answered faster than the server started would
    // otherwise hit a closed port (`auth.login`).
    let callback = CallbackServer::bind(deps.port, state.clone())?;
    let base = auth_base();
    let mut params: Vec<(&str, String)> = vec![
        ("client_id", client_id.clone()),
        ("response_type", "code".to_string()),
        ("redirect_uri", callback.redirect_uri().to_string()),
        ("scope", SCOPE.to_string()),
        ("resource", RESOURCE.to_string()),
        ("state", state.clone()),
        ("nonce", nonce.clone()),
        ("code_challenge", code_challenge(&verifier)),
        ("code_challenge_method", "S256".to_string()),
        ("ext_agent_host_id", host_id.clone()),
    ];
    if reauth {
        if let Some(email) = existing
            .as_ref()
            .and_then(|account| account.get("email"))
            .filter(|email| py_truthy(email))
        {
            params.push(("login_hint", py_str(email)));
        }
    } else {
        // A hint, not a parameter the service requires: it is what names the registration "Freehand".
        params.push(("agent_name_hint", AGENT_NAME.to_string()));
    }
    let url = format!("{base}/api/accounts/authorize?{}", form_urlencode(&params));
    (deps.notify)(&format!(
        "Continue with ChatGPT in your browser. If it does not open, visit:\n{url}"
    ));
    if let Some(open_browser) = deps.open_browser {
        open_browser(&url);
    }
    let result = callback.wait(deps.timeout)?;
    if let Some(error) = result.get("error") {
        return Err(AuthError::new(format!("ChatGPT sign-in was not completed ({error})")));
    }
    let issued = result
        .get("client_id")
        .filter(|issued| !issued.is_empty())
        .map(str::to_string);
    let issued = if reauth {
        if issued.as_ref().is_some_and(|issued| *issued != client_id) {
            return Err(AuthError::new(
                "the callback returned a different client ID than this registration; not saved",
            ));
        }
        client_id
    } else {
        match issued {
            Some(issued) if issued != DYNAMIC_CLIENT_ID => issued,
            _ => {
                return Err(AuthError::new(
                    "registration incomplete: the callback did not contain an issued client ID",
                ))
            }
        }
    };
    let code = result.get("code").unwrap_or_default().to_string();
    let token = match (deps.http).post_form(
        &format!("{base}/api/accounts/oauth/token"),
        &[
            ("grant_type", "authorization_code".to_string()),
            ("client_id", issued.clone()),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", callback.redirect_uri().to_string()),
            ("resource", RESOURCE.to_string()),
        ],
    ) {
        Ok(token) => token,
        Err(err) => match err.status {
            Some(status) => {
                let code = error_code(&err.body).unwrap_or_else(|| "no error code".to_string());
                return Err(AuthError::new(format!(
                    "code exchange failed (HTTP {status}, {code}); run `freehand login` again"
                )));
            }
            // Upstream lets a transport failure escape; the CLI can only print it, so it is wrapped here.
            None => return Err(AuthError::new(format!("token exchange failed ({})", err.kind))),
        },
    };
    let id_token = match token.get("id_token").filter(|token| py_truthy(token)) {
        Some(token) => py_str(token),
        None => return Err(AuthError::new("token response did not contain an ID token")),
    };
    let claims = check_id_token(&id_token, &issued, &nonce, &base, (deps.clock).now())?;
    let subject = py_str(claims.get("sub").unwrap_or(&Value::Null));
    if reauth {
        if let Some(previous) = existing
            .as_ref()
            .and_then(|account| account.get("subject"))
            .filter(|subject| py_truthy(subject))
        {
            if py_str(previous) != subject {
                return Err(AuthError::new(
                    "signed in as a different account; use `freehand login --new-account` to add it",
                ));
            }
        }
    }
    // 0.2.2.3: load and save under the auth lock so a concurrent refresh rotation cannot be overwritten by a stale
    // snapshot (the refresh path already holds this lock around its own double-checked read-modify-write).
    let _login_guard = store.lock(LOCK_TIMEOUT_MS)?;
    let mut data = store.load()?;
    let mut account = data
        .get("accounts")
        .and_then(|accounts| accounts.get(&subject))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let first = !account.get("client_id").map(py_truthy).unwrap_or(false);
    if let Some(object) = account.as_object_mut() {
        object.insert("subject".to_string(), Value::String(subject.clone()));
        object.insert("email".to_string(), claims.get("email").cloned().unwrap_or(Value::Null));
        object.insert("issuer".to_string(), claims.get("iss").cloned().unwrap_or(Value::Null));
        object.insert("client_id".to_string(), Value::String(issued));
        object.insert("ext_agent_host_id".to_string(), Value::String(host_id.clone()));
    }
    apply_token_response(&mut account, &token, (deps.clock).now())?;
    let object = data
        .as_object_mut()
        .ok_or_else(|| AuthError::new("auth.json must hold a JSON object"))?;
    match object.get_mut("accounts") {
        Some(Value::Object(accounts)) => {
            accounts.insert(subject.clone(), account.clone());
        }
        Some(_) => return Err(AuthError::new("auth.json:accounts must hold a JSON object")),
        None => {
            let mut accounts = Map::new();
            accounts.insert(subject.clone(), account.clone());
            object.insert("accounts".to_string(), Value::Object(accounts));
        }
    }
    object.insert("active".to_string(), Value::String(subject));
    store.save(&data)?;
    Ok((account, first))
}

/// `_apply_token_response` (`auth._apply_token_response`): replace the access token, expiry, scopes and rotated refresh token
/// together, so the file never holds a mismatched pair.
pub fn apply_token_response(account: &mut Value, token: &Value, now: f64) -> Result<(), AuthError> {
    for field in ["access_token", "refresh_token", "expires_in"] {
        let value = token.get(field).unwrap_or(&Value::Null);
        if !py_truthy(value) {
            return Err(AuthError::new(format!("token response is missing {field}")));
        }
    }
    let access_token = py_str(token.get("access_token").unwrap_or(&Value::Null));
    let refresh_token = py_str(token.get("refresh_token").unwrap_or(&Value::Null));
    let expires_in = py_float(token.get("expires_in").unwrap_or(&Value::Null));
    let token_type = match token.get("token_type").filter(|kind| py_truthy(kind)) {
        Some(kind) => py_str(kind),
        None => "Bearer".to_string(),
    };
    // `str(token.get("scope") or "").split() or acct.get("scopes") or []`: a refresh that returns no scope keeps
    // the scopes the sign-in granted (`auth.Store.access_token`).
    let mut scopes: Vec<Value> = match token.get("scope").filter(|scope| py_truthy(scope)) {
        Some(scope) => py_str(scope)
            .split_whitespace()
            .map(|scope| Value::String(scope.to_string()))
            .collect(),
        None => Vec::new(),
    };
    if scopes.is_empty() {
        if let Some(Value::Array(previous)) = account.get("scopes").filter(|scopes| py_truthy(scopes)) {
            scopes = previous.clone();
        }
    }
    let plan_usage = scopes.iter().any(|scope| scope.as_str() == Some(PLAN_SCOPE));
    let object = account
        .as_object_mut()
        .ok_or_else(|| AuthError::new("auth.json account record must hold a JSON object"))?;
    object.insert("access_token".to_string(), Value::String(access_token));
    object.insert("refresh_token".to_string(), Value::String(refresh_token));
    object.insert("token_type".to_string(), Value::String(token_type));
    object.insert("expires_at".to_string(), number(now + expires_in));
    object.insert("scopes".to_string(), Value::Array(scopes));
    object.insert("plan_usage".to_string(), Value::Bool(plan_usage));
    object.insert("saved_at".to_string(), Value::String(utc_stamp(now)));
    if let Some(id_token) = token.get("id_token").filter(|token| py_truthy(token)) {
        object.insert("id_token".to_string(), id_token.clone());
    }
    Ok(())
}

/// `json!(f64)` that keeps an integral float integral, as Python's `json.dumps(1300.0)` does (`1300.0`).
fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// `_clear_tokens` (`auth._clear_tokens`): only these four keys go; the issued client ID and the host ID survive, which
/// is what lets a later sign-in reuse the registration.
pub fn clear_tokens(account: &mut Value) {
    if let Some(object) = account.as_object_mut() {
        for key in ["access_token", "refresh_token", "id_token", "expires_at"] {
            object.remove(key);
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------- //
// access_token: refresh with the 300-second margin and the double check
// ----------------------------------------------------------------------------------------------------------------- //

/// Why an access token could not be produced.
#[derive(Debug)]
pub enum TokenError {
    /// A temporary problem (`auth.AuthError`): the credential is still there.
    Auth(AuthError),
    /// No usable credential (`auth.NeedLogin`): `freehand login` is the only fix.
    NeedLogin(AuthError),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenError::Auth(error) | TokenError::NeedLogin(error) => error.fmt(formatter),
        }
    }
}

impl From<AuthError> for TokenError {
    fn from(error: AuthError) -> Self {
        TokenError::Auth(error)
    }
}

impl TokenError {
    /// The sentence a command prints, without the type distinction.
    pub fn message(&self) -> &str {
        match self {
            TokenError::Auth(error) | TokenError::NeedLogin(error) => error.as_str(),
        }
    }
}

/// `Store.access_token` (`auth.Store.access_token`): a valid access token, refreshed when it is near expiry (or forced).
///
/// The lock and the second `load` are the whole point: refresh tokens rotate, and two processes refreshing at once
/// would invalidate one of them, so a process that finds the token already rotated by another uses that one.
pub fn access_token<S: LoginStore + ?Sized>(
    store: &S,
    http: &dyn HttpClient,
    clock: &dyn Clock,
    force_refresh: bool,
) -> Result<String, TokenError> {
    access_token_from(store, http, clock, force_refresh, None)
}

/// [`access_token`] with the account as a caller already read it (`auth.Store.access_token`'s `acct`).
///
/// The first read is a parameter so the double-check (`auth.Store.access_token`) is observable: a caller that read the
/// account with `Store::active` and then waited for another process can hand that stale copy in, and the function
/// compares it against what the file holds once the lock is taken. The public wrapper reads it itself.
pub fn access_token_from<S: LoginStore + ?Sized>(
    store: &S,
    http: &dyn HttpClient,
    clock: &dyn Clock,
    force_refresh: bool,
    first_read: Option<Value>,
) -> Result<String, TokenError> {
    let account = match first_read {
        Some(account) => account,
        None => match store.active() {
            Ok(Some(account)) => account,
            Ok(None) => return Err(not_signed_in()),
            Err(error) => return Err(TokenError::Auth(error)),
        },
    };
    if !py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)) {
        return Err(not_signed_in());
    }
    if !force_refresh && py_float(account.get("expires_at").unwrap_or(&Value::Null)) - REFRESH_MARGIN_S > clock.now() {
        if let Some(token) = account.get("access_token").filter(|token| py_truthy(token)) {
            return Ok(py_str(token));
        }
    }
    let seen = account.get("access_token").filter(|token| py_truthy(token)).map(py_str);
    let _guard = store.lock(LOCK_TIMEOUT_MS).map_err(TokenError::Auth)?;
    let mut data = store.load().map_err(TokenError::Auth)?;
    let subject = match data.get("active").and_then(Value::as_str) {
        Some(subject) => subject.to_string(),
        None => return Err(not_signed_in()),
    };
    let current = data
        .get("accounts")
        .and_then(|accounts| accounts.get(&subject))
        .filter(|account| account.is_object());
    let current = match current {
        Some(account) if py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)) => account.clone(),
        _ => return Err(not_signed_in()),
    };
    let fresh = py_float(current.get("expires_at").unwrap_or(&Value::Null)) - REFRESH_MARGIN_S > clock.now();
    if fresh {
        let current_token = current.get("access_token").filter(|token| py_truthy(token)).map(py_str);
        // Forced refresh that another process already did: theirs is the valid one, and refreshing again would
        // burn the rotated token.
        if !force_refresh || current_token != seen {
            if let Some(token) = current_token {
                return Ok(token);
            }
        }
    }
    let client_id = py_str(current.get("client_id").unwrap_or(&Value::Null));
    let refresh_token = py_str(current.get("refresh_token").unwrap_or(&Value::Null));
    let token = match http.post_form(
        &format!("{}/api/accounts/oauth/token", auth_base()),
        &[
            ("grant_type", "refresh_token".to_string()),
            ("client_id", client_id),
            ("refresh_token", refresh_token),
            // No scope: refreshing keeps the grant the sign-in made (`auth.Store._locked`).
            ("resource", RESOURCE.to_string()),
        ],
    ) {
        Ok(token) => token,
        Err(error) => match error.status {
            Some(status) => {
                let code = error_code(&error.body);
                match code.as_deref() {
                    Some(code) if TERMINAL_REFRESH_ERRORS.contains(&code) => {
                        if let Some(Value::Object(accounts)) = data.get_mut("accounts") {
                            if let Some(account) = accounts.get_mut(&subject) {
                                clear_tokens(account);
                            }
                        }
                        store.save(&data).map_err(TokenError::Auth)?;
                        return Err(TokenError::NeedLogin(AuthError::new(format!(
                            "the ChatGPT sign-in is no longer valid ({code}); run `freehand login`"
                        ))));
                    }
                    _ => {
                        return Err(TokenError::Auth(AuthError::new(format!(
                            "token refresh failed (HTTP {status}, {})",
                            code.unwrap_or_else(|| "no error code".to_string())
                        ))))
                    }
                }
            }
            None => {
                return Err(TokenError::Auth(AuthError::new(format!(
                    "token refresh failed ({})",
                    error.kind
                ))))
            }
        },
    };
    {
        let Some(Value::Object(accounts)) = data.get_mut("accounts") else {
            return Err(TokenError::Auth(AuthError::new(
                "auth.json:accounts must hold a JSON object",
            )));
        };
        let Some(account) = accounts.get_mut(&subject) else {
            return Err(not_signed_in());
        };
        apply_token_response(account, &token, clock.now()).map_err(TokenError::Auth)?;
        let access = account.get("access_token").map(py_str).unwrap_or_default();
        store.save(&data).map_err(TokenError::Auth)?;
        Ok(access)
    }
}

fn not_signed_in() -> TokenError {
    TokenError::NeedLogin(AuthError::new("not signed in with ChatGPT; run `freehand login`"))
}

// ----------------------------------------------------------------------------------------------------------------- //
// logout: revoke the refresh token, then clear the tokens
// ----------------------------------------------------------------------------------------------------------------- //

/// `auth.logout`: revoke, then clear. Returns whether revocation was confirmed.
///
/// The issued client ID and the host ID survive (that is [`clear_tokens`]'s contract), and the file is saved even
/// when revocation failed — otherwise a credential the service already refused would stay on disk.
pub fn logout<S: LoginStore + ?Sized>(store: &S, http: &dyn HttpClient, clock: &dyn Clock) -> Result<bool, AuthError> {
    let base = auth_base();
    let initial = store.load()?;
    let (refresh_token, client_id) = {
        let account = match active_account(&initial) {
            Some(account) if py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)) => account,
            _ => return Ok(true),
        };
        (
            py_str(account.get("refresh_token").unwrap_or(&Value::Null)),
            py_str(account.get("client_id").unwrap_or(&Value::Null)),
        )
    };
    let mut revoked = false;
    for attempt in 0..3 {
        let endpoint = http
            .get_json(&format!("{base}/.well-known/openid-configuration"), None)
            .ok()
            .and_then(|document| {
                document
                    .get("revocation_endpoint")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            // 0.2.2.3: the revocation endpoint comes from a discovery document; only use it when it is https and
            // on the same origin as the auth base, so tampered discovery cannot receive the refresh token.
            .filter(|endpoint| policy::same_origin_endpoint(endpoint, &base));
        if let Some(endpoint) = endpoint {
            match http.post_form(
                &endpoint,
                &[
                    ("token", refresh_token.clone()),
                    ("token_type_hint", "refresh_token".to_string()),
                    ("client_id", client_id.clone()),
                ],
            ) {
                Ok(_) => {
                    revoked = true;
                    break;
                }
                Err(error) => {
                    // A 4xx is the service saying "this token is not revocable", which retrying cannot fix; only
                    // 5xx and transport failures are worth the 1/2/3-second waits (`auth.logout`).
                    if let Some(status) = error.status {
                        if status < 500 {
                            break;
                        }
                    }
                }
            }
        }
        clock.sleep(1.0 * (attempt + 1) as f64);
    }
    // 0.2.2.3: clearing the tokens is a read-modify-write like the refresh path; do it under the auth lock on a
    // fresh load so a login/refresh that finished during the network call is not lost (or half overwritten).
    let _logout_guard = store.lock(LOCK_TIMEOUT_MS)?;
    let mut data = store.load()?;
    if let Some(account) = account_mut(&mut data) {
        clear_tokens(account);
    }
    store.save(&data)?;
    Ok(revoked)
}
