//! Settings, models and credentials: `GET /api/settings` (G11), `GET /api/models` (G7), and the four POSTs that
//! change them — `/api/settings` (P7), `/api/login` (P8), `/api/provider` (P9), `/api/logout` (P10).
//!
//! Ported from `server.Hub.current_service` (`credentials`, `current_service`, `settings`, `save_key`, `use_service`,
//! `preset`, `sign_out`, `sign_in`) and `session.write_settings` (`read_settings`/`write_settings`), with the service
//! table of `session.write_settings` and the value table of `server.Hub.current_service`.
//!
//! Three deliberate differences, each visible to a caller and recorded in the report:
//!
//! * **ChatGPT browser sign-in** runs the shared OAuth flow (`freehand_providers::oauth::login`, the same
//!   PKCE/loopback code as `freehand login`): `POST /api/login` starts it, records the authorize URL in
//!   `hub.signin` for the page to open, and updates `done`/`error` when the callback finishes (polled through
//!   `GET /api/settings`, like the Copilot flow).
//! * **The model list falls back to the public catalogue.** `GET /api/models` first asks an OpenAI-compatible
//!   service for its own list (`GET {api_base}/models`, `auth.list_models`); when that cannot be asked (another
//!   provider, no address, a network error) it reads the list a previous fetch cached in
//!   `$FREEHAND_HOME/models.json`, syncs `models.dev/api.json` into that file (at most once per minute, never once
//!   per request) and finally falls back to the price table's model names, so a fresh install gets a list instead
//!   of the old 502. A non-empty `model_catalog_url` in `config.json` is honoured; `""`/`null` disables the sync.
//! * **No connection profiles beyond what `config.json` holds.** `current`, `connection_name` and
//!   `connection_credential` are computed from the settings as saved; switching a provider writes the profile
//!   structure `connections.py` uses (`connections`, `active_connection`), but not its migration notices.

use std::collections::BTreeMap;
use std::fs;
use std::net::{IpAddr, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Map, Value};

use crate::control::{self, RouteError};
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::hub::{Hub, SignInState};
// The one service table (`session.SERVICES`). `credentials()`, `preset()`, `current_service()` and the workbench's
// connections panel all read it, so a 0.1.3 service is added in one place.
use freehand_core::py::py_repr;
use freehand_core::py::py_str_opt as py_str;
use freehand_core::py::py_str_or_empty_opt as py_str_or_empty;
pub(crate) use freehand_core::py::truthy_opt as truthy;
use freehand_session::presets::{Service, SERVICES};

/// `providers`.
pub const RESPONSES: &str = "openai-responses";
pub const ANTHROPIC: &str = "anthropic";
pub const CHAT: &str = "openai-chat";

/// `providers.Anthropic` (`Responses`) and `providers.Anthropic` (`Anthropic`); `OpenAICompatible` has no default.
const RESPONSES_API_BASE: &str = "https://api.openai.com/v1";
const RESPONSES_API_KEY_ENV: &str = "OPENAI_API_KEY";
const ANTHROPIC_API_BASE: &str = "https://api.anthropic.com";
const ANTHROPIC_API_KEY_ENV: &str = "ANTHROPIC_API_KEY";

/// `server.Hub.settings`: the only keys `POST /api/settings` may set, and what each may hold. `null` always means
/// "remove the key and go back to the default" (`server.Hub.settings`).
pub const SETTINGS: [(&str, &[&str]); 6] = [
    ("show_thinking", &["titles", "full", "off"]),
    ("web_theme", &["system", "light", "dark"]),
    ("notify", &["bell", "system", "off"]),
    ("progress_updates", &[]),
    ("next_question", &[]),
    ("context_prompt", &[]),
];

/// `session.PROVIDER_SETTINGS` + `CONNECTION_SETTINGS` (`session.CONNECTION_SETTINGS`, `217`), for profile switching.
const CONNECTION_SETTINGS: [&str; 13] = [
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
    "compaction",
];

/// `KEYS` (`server.KEYS`): only the presets that save an API key. The two Google sign-in services are *not*
/// rows of `KEYS`, so `save_key`/`sign_out`/`use_service` refuse them (upstream's 400), while `credentials()`,
/// `preset()` and `current_service()` still know them.
fn key_service_for(id: &str) -> Option<&'static Service> {
    SERVICES
        .iter()
        .find(|spec| spec.id == id && spec.auth != Some("google"))
}

/// `copilot.INSTALL`, the sentence every unavailable path shows.
pub(crate) const COPILOT_INSTALL: &str =
    "Install Copilot support with Python 3.11+: uv tool install --python 3.12 \"freehand-ai[copilot]\".";

/// `copilot.INSTALL`: the provider name, as `providers.COPILOT`.
pub(crate) const COPILOT: &str = "copilot";

/// `copilot.invoke`'s default (`copilot.INSTALL`): the long operations' idle budget.
const COPILOT_TIMEOUT: Duration = Duration::from_secs(300);

/// `cli.login_copilot` / `server.Hub.preset`: the browser sign-in's budget.
const COPILOT_LOGIN_TIMEOUT: Duration = Duration::from_secs(600);

/// `copilot.available()` (`copilot.available`, Rust spec §7.2): the interpreter named by
/// `FREEHAND_COPILOT_PYTHON` really can `import copilot, freehand.copilot_bridge`. The probe is honest on a machine
/// with no SDK, which is what makes the settings row report "not available" instead of pretending.
fn copilot_available() -> bool {
    freehand_core::copilot::available()
}

/// `copilot.ready()` (`copilot.available`): available **and** signed in (a cached status file under *home*, or
/// a GitHub token in the environment).
fn copilot_ready(home: &Path) -> bool {
    freehand_core::copilot::ready(home)
}

/// `copilot.cached_status()` (`copilot.cached_status`): the display metadata the last sign-in wrote.
fn copilot_cached_status(home: &Path) -> Map<String, Value> {
    freehand_core::copilot::cached_status(home)
}

/// `copilot.invoke("logout")` (`copilot.CopilotError`); `Err` is upstream's `CopilotError` message, which
/// `sign_out` turns into a 400.
fn copilot_logout(home: &Path) -> Result<(), String> {
    freehand_core::copilot::invoke(home, "logout", None, COPILOT_TIMEOUT)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// `auth.google_problem()` (`auth.google_problem`): why there is no Google Cloud sign-in to use, in the person's words;
/// `None` when there seems to be one. The present/absent rule is `freehand_providers::google`'s (the credential file
/// exists and parses — spec §7.1's substitution for upstream's optional `google-auth` import).
pub(crate) fn google_problem() -> Option<String> {
    freehand_providers::google::problem()
}

/// `session.SERVICES` as a whole, including the two Google sign-in presets.
fn all_services() -> impl Iterator<Item = &'static Service> {
    SERVICES.iter()
}

/// `providers.get(name)`: the default address and key variable of a known provider (`providers.get`,
/// `1084`, `767`, `1514-1515`). An unknown name is `None`, which `current_service` reads as "not one of the rows".
fn provider(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        RESPONSES => Some((RESPONSES_API_BASE, RESPONSES_API_KEY_ENV)),
        ANTHROPIC => Some((ANTHROPIC_API_BASE, ANTHROPIC_API_KEY_ENV)),
        CHAT => Some(("", "")),
        // The address is `providers.Copilot.api_base`, used only by `connections.identity` (the official SDK is
        // never posted to); the variable is what its runtime falls back to for an ambient GitHub token.
        COPILOT => Some(("https://api.githubcopilot.com", "COPILOT_GITHUB_TOKEN")),
        _ => None,
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// The handlers

/// `GET /api/settings` (G11, `server.Hub.settings`): the settings panel's one document.
pub(crate) async fn g_settings(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let location = query_location(&hub, &uri)?;
    Ok(reply::json(StatusCode::OK, settings_body(&hub, location.as_deref())))
}

/// `GET /api/models` (G7, `server.Handler.do_GET`): what a session started here could switch to, the model it would start
/// with, and the picker identity (`models_scope`) plus the efforts each listed model takes.
///
/// `?connection=<cid>` answers for a saved connection without activating it (`connections.picker_config`); a
/// connection that is not saved is 404 "Connection not found." Upstream discovers from the service; this build reads
/// the public catalogue for a not-yet-started session (the recorded difference), so this route never fails with a
/// discovery error.
pub(crate) async fn g_models(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let location = query_location(&hub, &uri)?;
    let settings = control::load_settings(hub.settings_path.as_deref());
    let cwd = location.as_deref().unwrap_or(&hub.cwd);
    let query = crate::server::query_first(&uri);
    let config = match query.get("connection") {
        Some(cid) if !cid.is_empty() => picker_config(cid, cwd, &settings, &hub.freehand_home())?,
        _ => {
            let cache = freehand_session::models::models_cache_under(&hub.freehand_home());
            freehand_session::config::new_config_with(cwd, true, None, &settings, &cache)
        }
    };
    let body = models_reply(&hub, &config, &settings, false).await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `POST /api/settings` (P7, `server.SETTINGS`): one key, validated against [`SETTINGS`], then the whole
/// document back.
pub(crate) async fn p_settings(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let key = py_str(data.get("key"));
    let value = data.get("value").cloned().unwrap_or(Value::Null);
    if !settings_key_allowed(&key, &value) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            format!("{key} cannot be set to that here."),
        ));
    }
    let Some(path) = hub.settings_path.clone() else {
        // No settings file to write: the document is still what the panel gets, as upstream's `load_settings`
        // would answer over a missing `config.json`.
        let location = body_location(&hub, &data)?;
        return Ok(reply::json(StatusCode::OK, settings_body(&hub, location.as_deref())));
    };
    // Writing takes config.lock (up to a 10 s wait) and reads/writes JSON on disk: keep it off the async worker.
    let body = blocking::run(move || {
        let written = if value.is_null() {
            control::read_settings(Some(&path)).and_then(|mut kept| {
                kept.remove(&key);
                control::write_settings(&path, &kept)
            })
        } else {
            control::save_setting(&path, &key, value)
        };
        written?;
        let location = body_location(&hub, &data)?;
        Ok(settings_body(&hub, location.as_deref()))
    })
    .await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `POST /api/login` (P8, `server.Handler.get`): an API key typed into the page, or the ChatGPT sign-in.
pub(crate) async fn p_login(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    if data.get("service").and_then(Value::as_str) == Some("chatgpt") {
        // `sign_in` waits up to 20 s for the authorize URL on a channel; keep that off the async worker (F41/F82).
        let worker = Arc::clone(&hub);
        let signin = blocking::run(move || Ok(sign_in(&worker))).await?;
        return Ok(reply::json(StatusCode::OK, json!({ "signin": signin })));
    }
    if data.get("service").and_then(Value::as_str) == Some(COPILOT) {
        let allow_plaintext = data.get("allow_plaintext") == Some(&Value::Bool(true));
        let worker = Arc::clone(&hub);
        let state = blocking::run(move || sign_in_copilot(worker, allow_plaintext)).await?;
        return Ok(reply::json(StatusCode::OK, json!({ "signin": state })));
    }
    let service = py_str(data.get("service"));
    let key = py_str_or_empty(data.get("key"));
    let make_default = truthy(data.get("default"));
    {
        // Saving a key reads models.json, takes auth.lock and may write settings (up to its 10 s lock wait).
        let worker_hub = Arc::clone(&hub);
        let worker_service = service.clone();
        let worker_key = key.clone();
        blocking::run(move || {
            save_key(&worker_hub, &worker_service, &worker_key, make_default)?;
            Ok(())
        })
        .await?;
    }
    let body = blocking::run(move || {
        let location = body_location(&hub, &data)?;
        Ok(settings_body(&hub, location.as_deref()))
    })
    .await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `POST /api/provider` (P9, `server.Handler.get`): make a configured service the default for new sessions.
pub(crate) async fn p_provider(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let service = py_str_or_empty(data.get("service"));
    let body = blocking::run(move || {
        use_service(&hub, &service)?;
        let location = body_location(&hub, &data)?;
        Ok(settings_body(&hub, location.as_deref()))
    })
    .await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `POST /api/logout` (P10, `server.Handler.get`): drop one saved credential, then show the whole document.
pub(crate) async fn p_logout(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let service = py_str(data.get("service"));
    // The ChatGPT branch revokes the refresh token over the network; keep it off the async worker.
    let body = blocking::run(move || {
        sign_out(&hub, &service)?;
        let location = body_location(&hub, &data)?;
        Ok(settings_body(&hub, location.as_deref()))
    })
    .await?;
    Ok(reply::json(StatusCode::OK, body))
}

// ----------------------------------------------------------------------------------------------------------------------
// `settings()` (server.Hub.settings)

/// `Hub.settings` (`server.Hub.settings`), every field in its place.
pub fn settings_body(hub: &Hub, location: Option<&Path>) -> Value {
    let settings = control::load_settings(hub.settings_path.as_deref());
    let store = AuthStore::new(hub);
    let cwd = location.map(Path::to_path_buf).unwrap_or_else(|| hub.cwd.clone());
    let project = location
        .map(|path| control::trust_for(path, &settings) == Some(true))
        .unwrap_or(false);
    let config = control::new_config(&cwd, &settings, project);
    let mut values = Map::new();
    for (key, _) in SETTINGS {
        values.insert(key.to_string(), settings.get(key).cloned().unwrap_or(Value::Null));
    }
    let paths = hub
        .settings_path
        .clone()
        .unwrap_or_else(freehand_session::paths::settings_path);
    json!({
        "credentials": credentials(&store, &hub.freehand_home()),
        "signin": hub.signin_snapshot().as_json(),
        "provider": settings
            .get("provider")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or(RESPONSES),
        "model": config.get("model").cloned().unwrap_or(Value::Null),
        "current": current_service(&settings, &store),
        "gateway": truthy(settings.get("gateway")),
        "api_base": settings.get("api_base").cloned().unwrap_or(Value::Null),
        "connection_name": connection_name(&settings),
        "connection_credential": credential(&settings, &store, &hub.freehand_home()),
        "values": values,
        "mcp": mcp_rows(&settings),
        "skills": skills(hub, location, project),
        "instructions": instructions(hub),
        "home": hub.freehand_home().to_string_lossy(),
        "version": hub.version,
        "paths": {
            "config": paths.to_string_lossy(),
            "sessions": hub.sessions_root().to_string_lossy(),
        },
    })
}

/// `Hub.credentials` (`server.Hub.credentials`): every credential Freehand could use, never the credentials themselves.
/// *home* is `auth.home()`, where `copilot-status.json` lives.
fn credentials(store: &AuthStore, home: &Path) -> Value {
    let account = store.active();
    let signed_in = account
        .as_ref()
        .map(|account| truthy(account.get("refresh_token")))
        .unwrap_or(false);
    let detail = if signed_in {
        account
            .as_ref()
            .and_then(|account| {
                account
                    .get("email")
                    .filter(|value| truthy(Some(*value)))
                    .or_else(|| account.get("plan").filter(|value| truthy(Some(*value))))
            })
            .map(py_str_of_value)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let saved = store.api_keys();
    // `server.Hub.ready`: the Copilot row precedes every key service. `present` is `copilot.ready()`; `detail` is the
    // GitHub login the runtime remembered, which is empty until the first sign-in (upstream keeps it even when the
    // row is not present).
    let copilot_ready = copilot_ready(home);
    let copilot_detail = copilot_cached_status(home)
        .get("login")
        .cloned()
        .unwrap_or(Value::String(String::new()));
    let mut rows = vec![
        json!({
            "id": "chatgpt",
            "label": "ChatGPT",
            "name": "ChatGPT",
            "present": signed_in,
            "source": if signed_in { "sign-in" } else { "" },
            "detail": detail,
            "primary": true,
        }),
        json!({
            "id": "copilot",
            "name": "GitHub Copilot",
            "label": "GitHub Copilot",
            "present": copilot_ready,
            "source": if copilot_ready { "sign-in" } else { "" },
            "detail": copilot_detail,
            "provider": COPILOT,
            "primary": true,
        }),
    ];
    for spec in SERVICES.iter() {
        // `server.Hub.credentials`: the Vertex rows are the sign-in rows below, not key rows.
        if spec.auth == Some("google") {
            continue;
        }
        let Some(env) = spec.api_key_env else {
            continue;
        };
        let source = if std::env::var_os(env).is_some() {
            "environment"
        } else if saved.contains_key(env) {
            "saved"
        } else {
            ""
        };
        rows.push(json!({
            "id": spec.id,
            "label": format!("{} API key", spec.label),
            "name": spec.label,
            "present": !source.is_empty(),
            "source": source,
            "detail": env,
            "provider": spec.provider,
            "primary": spec.id == "openai" || spec.id == "anthropic",
        }));
    }
    // `server.Hub.credentials`: Vertex AI uses the Google Cloud sign-in, not a key row.
    let google = google_problem().is_none();
    for spec in SERVICES.iter().filter(|spec| spec.auth == Some("google")) {
        rows.push(json!({
            "id": spec.id,
            "label": spec.label,
            "name": spec.label,
            "present": google,
            "source": if google { "sign-in" } else { "" },
            "detail": "Google Cloud sign-in",
            "provider": spec.provider,
            "primary": false,
        }));
    }
    Value::Array(rows)
}

/// `Hub.current_service` (`server.Hub.current_service`): which row of [`credentials`] new sessions use, `null` for a gateway
/// or an endpoint of the person's own.
fn current_service(settings: &Map<String, Value>, store: &AuthStore) -> Value {
    if truthy(settings.get("gateway")) {
        return Value::Null;
    }
    let name = settings
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    // `server.Hub.current_service`: a provider this table does not know is not one of the rows (upstream's `except`).
    let Some((own, _)) = provider(name) else {
        return Value::Null;
    };
    let own = own.trim_end_matches('/');
    let base = settings
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(own)
        .trim_end_matches('/')
        .to_string();
    // `server.address`: Copilot is its row whatever its address says.
    if name == COPILOT {
        return Value::String(COPILOT.to_string());
    }
    // `server.address`: only an address that *is* OpenAI's own answers openai/chatgpt; any other address (an
    // Azure resource, a gateway, the person's own endpoint) falls through to `service_of`, which names the hosted
    // service it belongs to or `null`.
    if name == RESPONSES && base == own {
        return Value::String(if plan_signs(settings, store) {
            "chatgpt".to_string()
        } else {
            "openai".to_string()
        });
    }
    // `session.service_of`: the preset an address belongs to, in whichever region/resource/
    // project it names. The session crate owns that rule (place patterns included).
    match freehand_session::presets::service_of(name, &base) {
        Some(found) => Value::String(found.to_string()),
        None => Value::Null,
    }
}

/// `(settings["connections"][active_connection] or {}).get("name")` (`server.Hub.settings`).
fn connection_name(settings: &Map<String, Value>) -> Value {
    let Some(active) = settings.get("active_connection").and_then(Value::as_str) else {
        return Value::Null;
    };
    settings
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(active))
        .and_then(Value::as_object)
        .and_then(|profile| profile.get("name"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// `connections.credential`: where this config's credential comes from, and whether there is
/// one. Never the credential itself. *home* is `auth.home()` (`copilot.ready()` reads its status file there).
fn credential(settings: &Map<String, Value>, store: &AuthStore, home: &Path) -> Value {
    let name = settings
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    // `connections.credential`: Copilot signs through the official SDK, so it has no saved key and one variable.
    if name == COPILOT {
        let ready = copilot_ready(home);
        return json!({
            "source": if ready { "sign-in" } else { "" },
            "variable": "COPILOT_GITHUB_TOKEN",
            "ready": ready,
            "saved": false,
        });
    }
    let mode = settings
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    // `connections.credential`: Vertex AI signs with the Google Cloud sign-in, never a saved key; `ready` is the
    // sign-in's own probe, and `variable` is empty because there is no environment variable to paste.
    if mode == "google" {
        let ready = google_problem().is_none();
        return json!({
            "source": if ready { "sign-in" } else { "" },
            "variable": "",
            "ready": ready,
            "saved": false,
        });
    }
    // 0.1.5 `providers.key_env`: a gateway's own variable or the config's named one, otherwise only the
    // provider's own address may fall back to the provider's variable.
    let mut key_cfg = settings.clone();
    if let Some(gateway) = settings.get("gateway").and_then(Value::as_object) {
        if let Some(base) = gateway.get("api_base").filter(|value| truthy(Some(value))) {
            key_cfg.insert("api_base".into(), base.clone());
        }
        if let Some(env) = gateway.get("api_key_env").filter(|value| truthy(Some(value))) {
            key_cfg.insert("api_key_env".into(), env.clone());
        }
    }
    let env = freehand_session::presets::key_env(&key_cfg, name).unwrap_or_default();
    let saved = store.api_keys().contains_key(&env);
    let source = if mode == "none" {
        "none"
    } else if plan_signs(settings, store) {
        if store.has_login() {
            "sign-in"
        } else {
            ""
        }
    } else if std::env::var_os(&env).is_some() {
        "environment"
    } else if saved {
        "saved"
    } else {
        ""
    };
    json!({
        "source": source,
        "variable": env,
        "ready": !source.is_empty(),
        "saved": saved,
    })
}

/// `mcp.servers(settings)` as the rows `settings()` sends (`server.Hub.settings`, `mcp.py:servers`/`describe`): only a
/// server with a `command` or a `url` is one at all.
fn mcp_rows(settings: &Map<String, Value>) -> Value {
    let servers = settings
        .get("mcp_servers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let rows: Vec<Value> = servers
        .iter()
        .filter(|(_, spec)| {
            let command = spec.get("command").filter(|value| truthy(Some(value)));
            let url = spec.get("url").filter(|value| truthy(Some(value)));
            command.is_some() || url.is_some()
        })
        .map(|(name, spec)| {
            let url = spec.get("url").and_then(Value::as_str).filter(|text| !text.is_empty());
            let target = match url {
                Some(url) => url.to_string(),
                None => {
                    let command = spec
                        .get("command")
                        .map(py_str_of_value)
                        .unwrap_or_else(|| "None".to_string());
                    let args: Vec<String> = spec
                        .get("args")
                        .and_then(Value::as_array)
                        .map(|items| items.iter().map(py_str_of_value).collect())
                        .unwrap_or_default();
                    std::iter::once(command).chain(args).collect::<Vec<_>>().join(" ")
                }
            };
            json!({
                "name": name,
                "target": target,
                "kind": if url.is_some() { "url" } else { "command" },
            })
        })
        .collect();
    Value::Array(rows)
}

/// `session.user_file()` (`session.py:...`): the person's own `AGENTS.md`, told to the page by its path.
fn instructions(hub: &Hub) -> Value {
    let file = hub.freehand_home().join("AGENTS.md");
    if file.is_file() {
        Value::String(file.to_string_lossy().into_owned())
    } else {
        Value::Null
    }
}

/// `session.skills(cwd or home(), project=...)` (`session.py:...`): one row per skill, later directories winning.
fn skills(hub: &Hub, location: Option<&Path>, project: bool) -> Value {
    let home = hub.freehand_home();
    let root = location.map(Path::to_path_buf).unwrap_or_else(|| home.clone());
    let mut dirs = vec![home.join("skills")];
    if project {
        let resolved = control::resolve_path(&root);
        let mut bases = Vec::new();
        if let Some(git) = control::git_root(&resolved) {
            bases.push(git);
        }
        bases.push(resolved);
        let mut seen = Vec::new();
        for base in bases {
            if seen.contains(&base) {
                continue;
            }
            seen.push(base.clone());
            dirs.push(base.join(".agents").join("skills"));
            dirs.push(base.join(".freehand").join("skills"));
        }
    }
    let mut found: Vec<(String, Value)> = Vec::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = match fs::read_dir(&dir) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("SKILL.md"))
                .filter(|file| file.is_file())
                .collect(),
            Err(_) => continue,
        };
        files.sort();
        for file in files {
            let text = match fs::read_to_string(&file) {
                Ok(text) => text.chars().take(8000).collect::<String>(),
                Err(_) => continue,
            };
            let meta = front_matter(&text);
            let name = meta
                .get("name")
                .filter(|name| !name.is_empty())
                .cloned()
                .or_else(|| {
                    file.parent()
                        .and_then(|parent| parent.file_name())
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let description: String = meta
                .get("description")
                .map(|text| collapse(text))
                .unwrap_or_default()
                .chars()
                .take(500)
                .collect();
            let row = json!({
                "name": name,
                "description": description,
                "path": file.to_string_lossy(),
            });
            match found.iter_mut().find(|(known, _)| *known == name) {
                Some((_, existing)) => *existing = row,
                None => found.push((name, row)),
            }
        }
    }
    Value::Array(found.into_iter().map(|(_, row)| row).collect())
}

/// `session.front_matter` (`session.py:...`): the `key: value` lines between the opening `---` lines. A value may be
/// quoted, or run over indented lines after `>` / `|`. Nothing else of YAML is read.
fn front_matter(text: &str) -> BTreeMap<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = BTreeMap::new();
    let Some(first) = lines.first() else {
        return out;
    };
    if first.trim() != "---" {
        return out;
    }
    let mut key: Option<String> = None;
    for line in lines.iter().skip(1) {
        if line.trim() == "---" {
            break;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if let (Some(current), true) = (key.as_deref(), indented) {
            let merged = format!("{} {}", out.get(current).cloned().unwrap_or_default(), line.trim());
            out.insert(current.to_string(), merged.trim().to_string());
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().is_empty() || name.trim_start().starts_with('#') {
            continue;
        }
        let value = value.trim();
        let stored = if [">", "|", ">-", "|-"].contains(&value) {
            String::new()
        } else {
            value.trim_matches(['"', '\'']).to_string()
        };
        key = Some(name.trim().to_string());
        out.insert(name.trim().to_string(), stored);
    }
    out
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `plan_signs` (`agent.plan_signs`): whether the ChatGPT sign-in signs this config's calls. Only OpenAI's own
/// address gets it, and not when the config names a key of its own.
fn plan_signs(settings: &Map<String, Value>, store: &AuthStore) -> bool {
    let name = settings
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    if name != RESPONSES {
        return false;
    }
    let mode = settings
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    if !matches!(mode, "auto" | "chatgpt") {
        return false;
    }
    let base = settings
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES_API_BASE)
        .trim_end_matches('/');
    if base != RESPONSES_API_BASE.trim_end_matches('/') {
        return false;
    }
    if mode == "chatgpt" {
        return true;
    }
    if let Some(env) = settings
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        if env != RESPONSES_API_KEY_ENV && resolve_api_key(store, env).is_some() {
            return false;
        }
    }
    store.has_login()
}

/// `providers.api_key(env)` (`providers.py:...`): the environment's key, else the one saved under that name.
fn resolve_api_key(store: &AuthStore, env: &str) -> Option<String> {
    match std::env::var_os(env) {
        Some(value) if !value.is_empty() => Some(value.to_string_lossy().into_owned()),
        _ => store.api_keys().get(env).cloned(),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// The changes: `save_key`, `use_service`, `preset`, `sign_out`, `sign_in`

/// `Hub.save_key` (`server.Hub.save_key`): keep the key the way `freehand login <service>` keeps it, and make it the
/// default when asked or when nothing else signs.
///
/// The membership test is `KEYS`, not `session.SERVICES`: a Google sign-in row takes no key (upstream's 400).
fn save_key(hub: &Hub, service: &str, key: &str, make_default: bool) -> Result<(), RouteError> {
    let Some(spec) = key_service_for(service) else {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "No key was given."));
    };
    if key.trim().is_empty() {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "No key was given."));
    }
    let store = AuthStore::new(hub);
    // `server.Hub.ready`: `others = store.has_login() or copilot.ready() or any(providers.api_key(...))`.
    let others = store.has_login()
        || copilot_ready(&hub.freehand_home())
        || SERVICES
            .iter()
            .filter(|spec| spec.auth != Some("google"))
            .filter_map(|spec| spec.api_key_env)
            .any(|env| resolve_api_key(&store, env).is_some());
    // `preset = self.preset(service) if make_default or not others else None` — fetched before the write, so a bad
    // place in a service address fails the request before the key is stored.
    let preset = if make_default || !others {
        Some(preset(service)?)
    } else {
        None
    };
    store.set_api_key(spec.api_key_env.unwrap_or_default(), Some(key.trim()))?;
    if let Some(preset) = preset {
        set_default_provider(hub, spec.provider, &preset)?;
    }
    Ok(())
}

/// `Hub.use_service` (`server.Hub.use_service`).
fn use_service(hub: &Hub, service: &str) -> Result<(), RouteError> {
    if service == COPILOT {
        // `server.Hub.use_service`: no preset keys; the sign-in is the credential.
        return set_default_provider(hub, COPILOT, &Map::new());
    }
    if service == "chatgpt" {
        return set_default_provider(hub, RESPONSES, &preset(service)?);
    }
    let Some(spec) = key_service_for(service) else {
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            format!("Unknown service {}.", py_repr(service)),
        ));
    };
    set_default_provider(hub, spec.provider, &preset(service)?)
}

/// `Hub.preset` (`server.Hub.preset`): the settings that pick *service* out of the others on its provider.
///
/// For every key service but OpenAI the values come from `session.service_settings`, so an address with a
/// `{region}`/`{resource}`/`{project}` place is filled from the environment or reported as a 400.
fn preset(service: &str) -> Result<Map<String, Value>, RouteError> {
    let mut out = Map::new();
    if service == "chatgpt" {
        out.insert("auth".into(), json!("auto"));
        return Ok(out);
    }
    if service == "openai" {
        out.insert("auth".into(), json!("api_key"));
        return Ok(out);
    }
    freehand_session::presets::service_settings(service, None, None).map_err(|problem| {
        RouteError::api(
            StatusCode::BAD_REQUEST,
            format!("{problem} Add it in Settings → Models."),
        )
    })
}

/// `Hub.sign_out` (`server.Hub.sign_out`): forget one saved key, the ChatGPT tokens or the Copilot sign-in.
fn sign_out(hub: &Hub, service: &str) -> Result<(), RouteError> {
    let store = AuthStore::new(hub);
    if let Some(spec) = key_service_for(service) {
        return store.set_api_key(spec.api_key_env.unwrap_or_default(), None);
    }
    if service == COPILOT {
        return match copilot_logout(&hub.freehand_home()) {
            Ok(()) => Ok(()),
            Err(message) => Err(RouteError::api(StatusCode::BAD_REQUEST, message)),
        };
    }
    if service == "chatgpt" {
        // `server.Hub.sign_out`: `auth.logout(store)` revokes the refresh token, then clears the tokens (C8).
        let chatgpt = ServerAuthStore::new(&hub.freehand_home());
        return freehand_providers::oauth::logout(
            &chatgpt,
            &freehand_providers::oauth::REAL_HTTP,
            &freehand_providers::oauth::SYSTEM_CLOCK,
        )
        .map(|_| ())
        .map_err(|error| RouteError::api(StatusCode::BAD_REQUEST, error.to_string()));
    }
    Err(RouteError::api(StatusCode::BAD_REQUEST, "There is no such credential."))
}

/// `Hub.sign_in_copilot` (`server.Hub.sign_in_copilot`): start the official runtime's device-code sign-in on a worker thread,
/// republish its state — the verification URL and code as they arrive, then `done` or `error` — on the hub, and
/// answer the page after at most a second.
///
/// The first check is upstream's, and it is what makes every path on a machine without the optional Python SDK a
/// plain 400 with [`COPILOT_INSTALL`]; nothing can be faked, because `available()` is the real import probe.
fn sign_in_copilot(hub: Arc<Hub>, allow_plaintext: bool) -> Result<Value, RouteError> {
    if !copilot_available() {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, COPILOT_INSTALL));
    }
    // `server.Hub.sign_in_copilot` (0.1.4): the page is asked first, so no device code is issued for a sign-in the runtime
    // could only keep in a file the person never agreed to.
    if !allow_plaintext {
        let consent = hub.freehand_home().join("copilot-sdk");
        return Ok(json!({
            "service": COPILOT,
            "consent": consent.to_string_lossy(),
            "url": Value::Null,
            "code": Value::Null,
            "error": Value::Null,
            "done": false,
        }));
    }
    // `server.Hub.sign_in_copilot`: an unfinished Copilot sign-in is answered as it stands rather than started twice.
    let current = hub.signin_snapshot();
    let running = current.service.as_deref() == Some(COPILOT) && current.done != Some(true) && current.error.is_none();
    if running {
        return Ok(current.as_json());
    }

    let state = SignInState {
        url: None,
        code: None,
        error: None,
        done: Some(false),
        service: Some(COPILOT.to_string()),
    };
    hub.set_signin(state.clone());

    let (sender, receiver) = std::sync::mpsc::channel::<()>();
    let worker = Arc::clone(&hub);
    let notice = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("freehand-copilot-signin".to_string())
        .spawn(move || {
            // `notify` (`server.Hub.sign_in_copilot.notify`): `state.update(message["login"])` for the device code; only the two
            // documented display fields (`url`, `code`) are kept, never a credential.
            let home = worker.freehand_home();
            let outcome = {
                let mut notify = |message: &Value| {
                    let Some(login) = message.get("login").filter(|value| truthy(Some(value))) else {
                        return;
                    };
                    let mut next = worker.signin_snapshot();
                    if let Some(url) = login.get("url").filter(|value| truthy(Some(value))) {
                        next.url = Some(py_str_of_value(url));
                    }
                    if let Some(code) = login.get("code").filter(|value| truthy(Some(value))) {
                        next.code = Some(py_str_of_value(code));
                    }
                    worker.set_signin(next);
                    let _ = notice.send(());
                };
                let mut data = serde_json::Map::new();
                data.insert("allow_plaintext".to_string(), Value::Bool(true));
                freehand_core::copilot::invoke_with(
                    &home,
                    "login",
                    Some(&data),
                    Some(&mut notify),
                    COPILOT_LOGIN_TIMEOUT,
                )
            };
            // `server.Hub.sign_in_copilot`: a completed sign-in is `done`; a runtime failure is its message; an unauthenticated
            // answer is the fixed sentence upstream raises as a `CopilotError`.
            let mut final_state = worker.signin_snapshot();
            match outcome {
                Ok(result) if truthy(result.get("authenticated")) => final_state.done = Some(true),
                Ok(_) => {
                    final_state.error = Some("GitHub Copilot sign-in was not completed.".to_string());
                }
                Err(error) => final_state.error = Some(error.to_string()),
            }
            worker.set_signin(final_state);
            let _ = sender.send(());
        });
    if spawned.is_err() {
        let mut failed = hub.signin_snapshot();
        failed.error =
            Some("Could not sign in with GitHub Copilot. Check the SDK installation and network.".to_string());
        hub.set_signin(failed);
        return Ok(hub.signin_snapshot().as_json());
    }
    // `ready.wait(1)`: long enough for the device code, never a whole browser sign-in.
    let _ = receiver.recv_timeout(Duration::from_secs(1));
    Ok(hub.signin_snapshot().as_json())
}

/// The `auth.json` store the server's OAuth flow writes to: the hub's FreeHand home, the same files and bytes
/// the CLI's `Store` uses (`$FREEHAND_HOME/auth.json`, `auth.lock`, `host_id`).
struct ServerAuthStore {
    root: PathBuf,
}

impl ServerAuthStore {
    fn new(root: &Path) -> Self {
        ServerAuthStore {
            root: root.to_path_buf(),
        }
    }

    fn auth_path(&self) -> PathBuf {
        freehand_session::paths::auth_json_under(&self.root)
    }

    fn lock_path(&self) -> PathBuf {
        freehand_session::paths::auth_lock_under(&self.root)
    }

    fn host_id_path(&self) -> PathBuf {
        freehand_session::paths::host_id_under(&self.root)
    }
}

/// `0600` on Unix; on Windows the profile directory's ACL is already user-private.
fn private_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

impl freehand_providers::oauth::LoginStore for ServerAuthStore {
    fn host_id(&self) -> Result<String, freehand_providers::oauth::AuthError> {
        let path = self.host_id_path();
        if let Ok(text) = std::fs::read_to_string(&path) {
            let value = text.trim();
            if value.starts_with("urn:uuid:") {
                return Ok(value.to_string());
            }
        }
        let _ = std::fs::create_dir_all(&self.root);
        let value = format!("urn:uuid:{}", freehand_providers::oauth::uuid4());
        freehand_core::fsutil::write_atomic_unique(
            &path,
            format!(
                "{value}
"
            )
            .as_bytes(),
        )
        .map_err(freehand_providers::oauth::AuthError::from)?;
        private_permissions(&path);
        Ok(value)
    }

    fn active(&self) -> Result<Option<Value>, freehand_providers::oauth::AuthError> {
        let data = self.load()?;
        Ok(data
            .get("active")
            .and_then(Value::as_str)
            .and_then(|subject| data.get("accounts").and_then(|accounts| accounts.get(subject)))
            .filter(|account| account.is_object())
            .cloned())
    }

    fn load(&self) -> Result<Value, freehand_providers::oauth::AuthError> {
        let path = self.auth_path();
        let mut data = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Value>(&text).map_err(|error| {
                freehand_providers::oauth::AuthError::new(format!(
                    "{} is not valid JSON ({error}). Fix it, or move the file away.",
                    path.display()
                ))
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(serde_json::Map::new()),
            Err(error) => {
                return Err(freehand_providers::oauth::AuthError::new(format!(
                    "{} cannot be read ({error}).",
                    path.display()
                )))
            }
        };
        freehand_core::secrets::reveal_document(&mut data);
        if freehand_core::secrets::has_unrevealed_secrets(&data) {
            return Err(freehand_providers::oauth::AuthError::new(format!(
                "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
                path.display()
            )));
        }
        let Some(object) = data.as_object_mut() else {
            return Err(freehand_providers::oauth::AuthError::new(format!(
                "{} must hold a JSON object ({{...}}). Fix it, or move the file away.",
                path.display()
            )));
        };
        object.entry("active").or_insert(Value::Null);
        object
            .entry("accounts")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        Ok(data)
    }

    fn save(&self, data: &Value) -> Result<(), freehand_providers::oauth::AuthError> {
        let _ = std::fs::create_dir_all(&self.root);
        let path = self.auth_path();
        // Sealed like the CLI `Store` (`secrets::protect_for_save`): with FREEHAND_ENCRYPT_AUTH=1 a new token is
        // sealed (and a sealed file is never downgraded to plaintext) — F75.
        let mut stored = data.clone();
        freehand_core::secrets::protect_for_save(&mut stored, Some(&path))
            .map_err(freehand_providers::oauth::AuthError::new)?;
        let text = freehand_session::store::py_dumps_indent_ascii(&stored);
        freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
            .map_err(freehand_providers::oauth::AuthError::from)?;
        private_permissions(&path);
        Ok(())
    }

    fn lock(&self, timeout_ms: u64) -> Result<freehand_core::lock::Guard, freehand_providers::oauth::AuthError> {
        let _ = std::fs::create_dir_all(&self.root);
        freehand_core::lock::acquire_path(&self.lock_path(), timeout_ms)
            .map_err(freehand_providers::oauth::AuthError::from)
    }
}

/// `Hub.sign_in` (`server.Hub.sign_in`): start the ChatGPT browser sign-in through the shared OAuth module and
/// return its state (with `url` as soon as the flow has an authorize address, waited for up to 20 s like
/// upstream's `ready.wait(20)`). The page opens the URL and polls `GET /api/settings` until `signin.done`.
pub fn sign_in(hub: &Arc<Hub>) -> Value {
    let state = SignInState {
        url: None,
        error: None,
        done: Some(false),
        code: None,
        service: None,
    };
    hub.set_signin(state);
    let worker_hub = Arc::clone(hub);
    let (url_tx, url_rx) = std::sync::mpsc::channel::<String>();
    let url_slot = std::sync::Mutex::new(Some(url_tx));
    let spawned = std::thread::Builder::new()
        .name("freehand-signin".to_string())
        .spawn(move || {
            let store = ServerAuthStore::new(&worker_hub.freehand_home());
            let open_browser = |url: &str| {
                // Publish the address before waking the waiting request, so its snapshot always carries it.
                let mut current = worker_hub.signin_snapshot();
                current.url = Some(url.to_string());
                worker_hub.set_signin(current);
                if let Ok(mut slot) = url_slot.lock() {
                    if let Some(sender) = slot.take() {
                        let _ = sender.send(url.to_string());
                    }
                }
            };
            let notify = |_text: &str| {};
            let mut deps = freehand_providers::oauth::Deps::real();
            deps.open_browser = Some(&open_browser);
            deps.notify = &notify;
            let outcome = freehand_providers::oauth::login(&store, &deps);
            let mut state = worker_hub.signin_snapshot();
            match outcome {
                Ok(_) => {
                    state.done = Some(true);
                    state.error = None;
                }
                Err(error) => {
                    state.done = Some(false);
                    state.error = Some(error.to_string());
                }
            }
            worker_hub.set_signin(state);
        });
    if spawned.is_err() {
        let mut failed = hub.signin_snapshot();
        failed.done = Some(false);
        failed.error = Some("Could not start the ChatGPT sign-in.".to_string());
        hub.set_signin(failed);
        return hub.signin_snapshot().as_json();
    }
    // Ready when the address exists, the flow failed early (the sender is dropped), or 20 s have passed.
    let _ = url_rx.recv_timeout(Duration::from_secs(20));
    hub.signin_snapshot().as_json()
}

/// `session.set_default_provider` → `connections.switch_provider` (`session.set_default_provider`, `connections.py:...`):
/// write the provider with its preset keys, as the active connection profile.
fn set_default_provider(hub: &Hub, name: &str, extra: &Map<String, Value>) -> Result<(), RouteError> {
    let Some(path) = hub.settings_path.clone() else {
        return Ok(());
    };
    let data = control::read_settings(Some(&path))?;
    let mut config = Map::new();
    config.insert("provider".into(), json!(name));
    for (key, value) in extra {
        if !value.is_null() {
            config.insert(key.clone(), value.clone());
        }
    }
    let updated = switch_provider(data, &config);
    control::write_settings(&path, &updated)
}

/// `connections.switch_provider`: reuse the profile with the same identity, else add one, then activate it.
fn switch_provider(mut data: Map<String, Value>, config: &Map<String, Value>) -> Map<String, Value> {
    materialize(&mut data);
    let wanted = identity(config);
    let existing = data.get("connections").and_then(Value::as_object).and_then(|profiles| {
        profiles.iter().find_map(|(cid, profile)| {
            let found = profile.get("config").and_then(Value::as_object)?;
            (identity(found) == wanted).then(|| cid.clone())
        })
    });
    let cid = match existing {
        Some(cid) => cid,
        None => {
            let cid = random_id();
            if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
                profiles.insert(cid.clone(), json!({ "name": label(config), "config": config }));
            }
            cid
        }
    };
    activate(&mut data, &cid);
    data
}

/// `connections.materialize` (`connections.py:...`): the profile structure exists on an explicit write only.
fn materialize(data: &mut Map<String, Value>) {
    if !data.get("connections").map(Value::is_object).unwrap_or(false) {
        data.insert("connections".into(), json!({}));
    }
    let active = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string);
    let known = active
        .as_deref()
        .map(|cid| {
            data.get("connections")
                .and_then(Value::as_object)
                .map(|profiles| profiles.contains_key(cid))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if !known {
        let taken = data
            .get("connections")
            .and_then(Value::as_object)
            .map(|profiles| profiles.contains_key("current"))
            .unwrap_or(false);
        let cid = if taken { random_id() } else { "current".to_string() };
        let config = config_of(data);
        let name = label(&config);
        if let Some(profiles) = data.get_mut("connections").and_then(Value::as_object_mut) {
            profiles.insert(cid.clone(), json!({ "name": name, "config": config }));
        }
        data.insert("active_connection".into(), json!(cid));
    }
    sync_connection(data);
}

/// `connections.activate` (`connections.py:...`): drop the old connection's keys, take the profile's, and point at it.
fn activate(data: &mut Map<String, Value>, cid: &str) {
    sync_connection(data);
    let profile = data
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(cid))
        .and_then(|profile| profile.get("config"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in CONNECTION_SETTINGS {
        data.remove(key);
    }
    for (key, value) in profile {
        data.insert(key, value);
    }
    data.entry("provider").or_insert(json!(RESPONSES));
    data.insert("active_connection".into(), json!(cid));
}

/// `session.sync_connection`: keep the active profile in step with the top-level keys.
fn sync_connection(data: &mut Map<String, Value>) {
    let Some(cid) = data
        .get("active_connection")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let config = config_of(data);
    if let Some(profile) = data
        .get_mut("connections")
        .and_then(Value::as_object_mut)
        .and_then(|profiles| profiles.get_mut(&cid))
        .and_then(Value::as_object_mut)
    {
        profile.insert("config".into(), Value::Object(config));
    }
}

/// `connections.config_of` (`connections.py:...`): the connection-shaped keys as they stand.
fn config_of(data: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = data.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    out
}

/// `connections.identity` (`connections.py:...`): what makes two configs "the same service".
fn identity(config: &Map<String, Value>) -> Vec<String> {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES)
        .to_string();
    let Some((default_base, _default_env)) = provider(&name) else {
        // Upstream raises for a provider it does not know; the profile is then simply its own identity.
        return vec![name];
    };
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto")
        .to_string();
    if mode == "auto" && (name != RESPONSES || base != default_base.trim_end_matches('/')) {
        mode = "api_key".to_string();
    }
    let env = freehand_session::presets::key_env(config, &name).unwrap_or_default();
    let gateway = config
        .get("gateway")
        .filter(|value| truthy(Some(value)))
        .map(Value::to_string)
        .unwrap_or_else(|| "None".to_string());
    vec![name, base, env, mode, gateway]
}

/// `connections.label` (`connections.identity`): the service's own label where its address and key match a
/// preset. Upstream compares `identity(config)[:3]` — provider, address and key variable, *not* the auth mode —
/// so an OpenAI profile that says `auth: "api_key"` is still named "OpenAI".
fn label(config: &Map<String, Value>) -> String {
    if truthy(config.get("gateway")) {
        return "Gateway".to_string();
    }
    let provider_name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    if provider_name == "copilot" {
        return "GitHub Copilot".to_string();
    }
    let (default_base, _default_env) = provider(provider_name).unwrap_or(("", ""));
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/');
    let env = freehand_session::presets::key_env(config, provider_name).unwrap_or_default();
    for spec in all_services() {
        let own = spec.api_base.unwrap_or(default_base).trim_end_matches('/');
        if spec.provider == provider_name && spec.api_key_env == Some(env.as_str()) && api_base_matches(own, base) {
            return spec.label.to_string();
        }
    }
    "Current connection".to_string()
}

/// `session.service_of`: a preset address may leave `{region}`, `{resource}` or `{project}`
/// for the person to fill, so compare the fixed parts and accept any single path segment in their place.
fn api_base_matches(pattern: &str, base: &str) -> bool {
    if !pattern.contains('{') {
        return pattern == base;
    }
    let mut rest = pattern;
    let mut tail = base;
    while let Some(start) = rest.find('{') {
        let (prefix, after) = rest.split_at(start);
        if !tail.starts_with(prefix) {
            return false;
        }
        tail = &tail[prefix.len()..];
        let Some(end) = after.find('}') else {
            return false;
        };
        let after_brace = &after[end + 1..];
        let Some(next) = after_brace.find('{') else {
            return tail.ends_with(after_brace)
                && tail.len() > after_brace.len()
                && !tail[..tail.len() - after_brace.len()].contains('/');
        };
        let suffix = &after_brace[..next];
        if !tail.starts_with(suffix) {
            return false;
        }
        tail = &tail[suffix.len()..];
        rest = after_brace;
    }
    tail == rest
}

/// `uuid.uuid4().hex[:12]`, the id `connections.py` gives a new profile.
fn random_id() -> String {
    let bytes: [u8; 6] = rand::random();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// ----------------------------------------------------------------------------------------------------------------------
// Models (GET /api/models and GET /api/sessions/{sid}/models)

/// `ui.models_now`, cut to the cache behind it: the slugs of `$FREEHAND_HOME/models.json`, which
/// is what `session.refresh_models` and `session.sync_catalog` write.
///
/// **Difference from the source**: no provider request — the public catalogue is the source of the list, and the
/// sync runs on a blocking thread (once per minute at most) because `reqwest::blocking` panics in a runtime. When
/// the cache is missing and the sync fails, `freehand_workbench::catalog::fallback_slugs` answers with the models
/// this build can price, so a fresh install is never left with a 502.
pub(crate) async fn models_now(hub: &Hub, settings: &Map<String, Value>) -> Vec<String> {
    // Per-home single-flight (X D9): only one catalogue sync runs per FreeHand home; a request that arrives while a
    // sync is in flight reads that home's cache instead of piling another blocking task onto the pool. The lock is
    // keyed by home because several homes (tests, two profiles) may be served by one process.
    static SYNCS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, std::sync::Arc<std::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    let home = hub.freehand_home();
    let settings = settings.clone();
    let table = SYNCS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let home_lock = {
        let mut guard = table.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::sync::Arc::clone(
            guard
                .entry(home.clone())
                .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(()))),
        )
    };
    let handle = blocking::run(move || {
        let Ok(_guard) = home_lock.try_lock() else {
            let cached = freehand_workbench::catalog::read_cache(&home);
            if cached.is_empty() {
                return Ok::<_, RouteError>(freehand_workbench::catalog::fallback_slugs());
            }
            return Ok(cached.keys().cloned().collect());
        };
        Ok::<_, RouteError>(freehand_workbench::catalog::ensure_slugs(&home, &settings))
    });
    // The first paint cannot wait for a network catalogue: the shell asks for this route while it draws and gives up
    // after 20s. Give the sync a short budget; on timeout the reply uses the built-in fallback list.
    match tokio::time::timeout(Duration::from_secs(6), handle).await {
        Ok(Ok(models)) => models,
        _ => freehand_workbench::catalog::fallback_slugs(),
    }
}

/// `ui._fetch_models`'s OpenAI-compatible branch through `auth.list_models`
/// (`auth.list_models`): `GET {api_base}/models`, the standard `{"data": [{"id": …}]}` list (a plan
/// sign-in answers `{"models": [{"slug", "visibility"}]}` instead).
///
/// Only the Chat branch performs a request; the other providers keep the catalogue fallback (the recorded
/// difference). `None` means "could not be asked", so the caller falls back exactly as it did before.
/// The Chat branch of `auth.list_models` (`ui.list_models`): `GET {api_base}/models`, the standard
/// `{"data": [{"id": …}]}` list (a plan sign-in answers `{"models": [{"slug", "visibility"}]}` instead). The failure
/// is classified like `connections.discovery_error`, so the page shows the sentence and
/// code upstream would: 401/403/404/405/408/504 keep their own `DiscoveryFailure::from_status` arms, an unreachable
/// service is `network`, a timeout is `timeout`, and anything else is `unknown`.
/// A UUID for OpenCode's routing header. Discovery has no session of its own; any UUID routes one request.
fn opencode_session_id() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

/// Whether a model-discovery request may be sent to `host`.
///
/// The address comes from `config.json` (`api_base`), and the request carries the stored API key. A profile aimed at a
/// cloud metadata endpoint would therefore be a way to have this process fetch an internal address *with credentials*
/// attached, so the target is refused before anything leaves the process:
///
/// * **Allowed**: loopback and private addresses — a local gateway (LM Studio, Ollama, LiteLLM on the LAN) is a normal
///   way to use this build, and the profile is written by the person using it;
/// * **Refused**: link-local (which is where every cloud metadata service lives), unspecified, multicast and
///   broadcast, plus the well-known metadata host names — their DNS answers are not trusted either.
///
/// Host names are resolved here so an answer pointing at a link-local address is caught even when the name looks
/// ordinary. A name that cannot be resolved is left to the request itself: it cannot reach anything, and the caller's
/// existing `network` failure is the truthful answer (`https://chat.invalid/v1` in the acceptance test).
#[cfg(test)]
fn discovery_address_allowed(host: &str, port: Option<u16>) -> bool {
    !matches!(discovery_decision(host, port), Err(()))
}

/// Resolve `host` once and decide (X D3):
///
/// * `Err(())` — definitely refused (empty/metadata host, or any answer on a disallowed address);
/// * `Ok(Some((name, addr)))` — allowed, and the caller pins `addr` for `name` so the HTTP client never resolves
///   the name a second time (DNS rebinding);
/// * `Ok(None)` — the name does not resolve right now. Nothing can be reached, so the request itself produces the
///   truthful `network` failure upstream reports (acceptance exercises `https://chat.invalid/v1`).
fn discovery_decision(host: &str, port: Option<u16>) -> Result<Option<(String, std::net::SocketAddr)>, ()> {
    const METADATA_HOSTS: [&str; 4] = ["metadata.google.internal", "metadata.goog", "instance-data", "metadata"];
    let name = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if name.is_empty() || METADATA_HOSTS.contains(&name.as_str()) {
        return Err(());
    }
    let Ok(iter) = (name.as_str(), port.unwrap_or(443)).to_socket_addrs() else {
        return Ok(None);
    };
    let addresses: Vec<std::net::SocketAddr> = iter.collect();
    if addresses.is_empty() || !addresses.iter().all(|address| discovery_ip_allowed(address.ip())) {
        return Err(());
    }
    Ok(Some((name, addresses[0])))
}

/// The one HTTP client every keyed model-discovery call uses.
///
/// The request target comes from `api_base`, which the authenticated settings page can write, and the request
/// carries a stored credential. Refuse non-http(s) schemes and link-local/metadata addresses, pin the validated DNS
/// answer for hostnames, and never follow a redirect (a public endpoint must not be able to bounce the credential to
/// a host this guard never saw). All discovery branches — OpenAI-compatible, Anthropic, ChatGPT Plan — must come
/// through here.
fn guarded_discovery_client(
    base: &str,
    timeout: std::time::Duration,
) -> Result<reqwest::blocking::Client, DiscoveryFailure> {
    let Ok(parsed) = reqwest::Url::parse(base) else {
        return Err(DiscoveryFailure::blocked());
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DiscoveryFailure::blocked());
    }
    let host = parsed.host_str().unwrap_or_default().to_string();
    let pinned = match discovery_decision(&host, parsed.port_or_known_default()) {
        Ok(pinned) => pinned,
        Err(()) => return Err(DiscoveryFailure::blocked()),
    };
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none());
    if let Some((resolved_host, address)) = pinned {
        if host.parse::<IpAddr>().is_err() {
            builder = builder.resolve(&resolved_host, address);
        }
    }
    builder.build().map_err(|_| DiscoveryFailure::network())
}

/// The address half of [`discovery_address_allowed`]: link-local (IPv4 `169.254.0.0/16`, IPv6 `fe80::/10`), the AWS
/// IMDS IPv6 address (`fd00:ec2::254`), unspecified, multicast and broadcast are not services to ask.
fn discovery_ip_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !(v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast()),
        IpAddr::V6(v6) => {
            // An IPv4-mapped address must pass the IPv4 rules: `::ffff:169.254.169.254` was allowed before (X D3).
            if let Some(v4) = v6.to_ipv4_mapped() {
                return discovery_ip_allowed(IpAddr::V4(v4));
            }
            let segments = v6.segments();
            let link_local = segments[0] & 0xffc0 == 0xfe80;
            let imds_v6 = segments == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254];
            let six_to_four = segments[0] == 0x2002;
            let teredo = segments[0] == 0x2001 && segments[1] == 0x0000;
            !(link_local || imds_v6 || six_to_four || teredo || v6.is_unspecified() || v6.is_multicast())
        }
    }
}

pub(crate) fn discover_openai_compatible_models(
    config: &Map<String, Value>,
    auth_json: &Path,
) -> Result<Vec<String>, DiscoveryFailure> {
    let Some(base) = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    else {
        return Err(DiscoveryFailure::unknown());
    };
    let env = config.get("api_key_env").and_then(Value::as_str).unwrap_or_default();
    let mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");

    let key = if mode == "none" {
        None
    } else {
        control::auth_api_key_for(env, auth_json)
    };
    // This request carries the stored API key and is aimed by a value the page writes into `config.json`.
    let client = guarded_discovery_client(base, std::time::Duration::from_secs(5))?;
    let mut request = client.get(format!("{}/models", base.trim_end_matches('/')));
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    // OpenCode routes by session on every request, discovery included; without the header `/models` answers
    // `400 MissingSessionID` and a brand-new session looks broken before its first message.
    if base.to_ascii_lowercase().contains("opencode.ai") {
        request = request.header("x-opencode-session", opencode_session_id());
    }
    let response = match request.send() {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return Err(DiscoveryFailure::timeout()),
        Err(_) => return Err(DiscoveryFailure::network()),
    };
    let status = response.status();
    if !status.is_success() {
        return Err(DiscoveryFailure::from_status(status.as_u16()));
    }
    let data: Value = match response.json() {
        Ok(data) => data,
        Err(_) => return Err(DiscoveryFailure::unknown()),
    };
    if let Some(list) = data.get("models").and_then(Value::as_array) {
        let models: Vec<String> = list
            .iter()
            .filter(|item| {
                let visibility = item.get("visibility").and_then(Value::as_str).unwrap_or("list");
                visibility == "list"
            })
            .filter_map(|item| item.get("slug").and_then(Value::as_str))
            .filter(|slug| !slug.is_empty())
            .map(str::to_string)
            .collect();
        return Ok(models);
    }
    let Some(list) = data.get("data").and_then(Value::as_array) else {
        return Err(DiscoveryFailure::unknown());
    };
    Ok(list
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .filter(|slug| !slug.is_empty())
        .map(str::to_string)
        .collect())
}

/// `auth._Callback.close`'s margin: refresh this close to expiry so no request starts with a token about to lapse.
const REFRESH_MARGIN_S: f64 = 300.0;

/// `auth.auth_base()`: the sign-in host, overridable for a test or an internal proxy.
fn auth_base() -> String {
    std::env::var("FREEHAND_AUTH_BASE")
        .unwrap_or_else(|_| "https://auth.openai.com".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// The active ChatGPT plan's access token (`Store.access_token`, `auth.Store.access_token`).
///
/// A stored token inside the margin is used as-is; otherwise the refresh grant is posted to
/// `{auth_base}/api/accounts/oauth/token` with the account's own `client_id`, and the rotated pair is written back
/// atomically so the next process sees it. A terminal refusal becomes a credentials failure telling the person to
/// sign in again, which is the only fix.
fn plan_access_token(auth_json: &Path) -> Result<String, DiscoveryFailure> {
    let signed_out = || DiscoveryFailure::credentials("not signed in with ChatGPT; run `freehand login`".to_string());
    // Hold `auth.lock` across the read, the network refresh and the write-back: the CLI `Store` and another request
    // may rotate the same refresh token meanwhile (F42).
    let lock_path = auth_json.with_file_name("auth.lock");
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _guard = freehand_core::lock::acquire_path(&lock_path, 10_000)
        .map_err(|_| DiscoveryFailure::credentials("the credential file is busy; try again".to_string()))?;
    let text = std::fs::read_to_string(auth_json).map_err(|_| signed_out())?;
    let mut data: Value = serde_json::from_str(&text).map_err(|_| signed_out())?;
    freehand_core::secrets::reveal_document(&mut data);
    if freehand_core::secrets::has_unrevealed_secrets(&data) {
        return Err(DiscoveryFailure::credentials(
            "the stored ChatGPT credential is DPAPI-sealed and cannot be unsealed by this user; run `freehand login` again"
                .to_string(),
        ));
    }
    let active = data.get("active").and_then(Value::as_str).unwrap_or("").to_string();
    let Some(account) = data.get("accounts").and_then(|accounts| accounts.get(&active)).cloned() else {
        return Err(signed_out());
    };
    let refresh = account
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let access = account
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if refresh.is_empty() || access.is_empty() {
        return Err(signed_out());
    }
    let expires = account.get("expires_at").and_then(Value::as_f64).unwrap_or(0.0);
    if expires - REFRESH_MARGIN_S > now_secs() {
        return Ok(access);
    }
    let client_id = account
        .get("client_id")
        .and_then(Value::as_str)
        .unwrap_or("dynamic_agent_client")
        .to_string();
    // The refresh token is just as sensitive as a model-discovery key: no redirects or link-local targets here either.
    let auth_base_url = auth_base();
    let client = guarded_discovery_client(&auth_base_url, std::time::Duration::from_secs(5))?;
    let response = client
        .post(format!("{auth_base_url}/api/accounts/oauth/token"))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id.as_str()),
            ("refresh_token", refresh.as_str()),
            ("resource", "https://api.openai.com/v1"),
        ])
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                DiscoveryFailure::timeout()
            } else {
                DiscoveryFailure::network()
            }
        })?;
    if !response.status().is_success() {
        return Err(DiscoveryFailure::credentials(
            "the ChatGPT sign-in is no longer valid; run `freehand login`".to_string(),
        ));
    }
    let token: Value = response.json().map_err(|_| DiscoveryFailure::unknown())?;
    let fresh = token
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let rotated = token
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expires_in = token.get("expires_in").and_then(Value::as_f64).unwrap_or(0.0);
    if fresh.is_empty() || rotated.is_empty() {
        return Err(DiscoveryFailure::unknown());
    }
    if let Some(account) = data
        .get_mut("accounts")
        .and_then(|accounts| accounts.get_mut(&active))
        .and_then(Value::as_object_mut)
    {
        account.insert("access_token".into(), Value::String(fresh.clone()));
        account.insert("refresh_token".into(), Value::String(rotated));
        account.insert("expires_at".into(), json!(now_secs() + expires_in));
        if let Some(id_token) = token.get("id_token").filter(|value| value.is_string()) {
            account.insert("id_token".into(), id_token.clone());
        }
    }
    // Atomic and durable write (`auth.Store._write_private`, `freehand_core::fsutil`): a half-written credential is worse than
    // an old one, and a *zero-length* one is worse still — `auth.json` is shared with the CLI, so the temporary name
    // is unique.
    let mut stored = data;
    freehand_core::secrets::protect_for_save(&mut stored, Some(auth_json)).map_err(DiscoveryFailure::credentials)?;
    if let Ok(bytes) = serde_json::to_vec_pretty(&stored) {
        let _ = freehand_core::fsutil::write_atomic_unique(auth_json, &bytes);
    }
    Ok(fresh)
}

/// A ChatGPT plan's model list: `GET {base}/models` with the plan token, `models[].slug` filtered by visibility
/// (`auth.list_models`). Separate from the API-key path because the token has to be refreshed first.
pub(crate) fn discover_plan_models(
    config: &Map<String, Value>,
    auth_json: &Path,
) -> Result<Vec<String>, DiscoveryFailure> {
    let token = plan_access_token(auth_json)?;
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("https://api.openai.com/v1");
    // Same target guard as the API-key branches: no redirects, no link-local/metadata address, DNS answer pinned.
    let client = guarded_discovery_client(base, std::time::Duration::from_secs(5))?;
    let response = client
        .get(format!("{}/models", base.trim_end_matches('/')))
        .bearer_auth(token)
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                DiscoveryFailure::timeout()
            } else {
                DiscoveryFailure::network()
            }
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(DiscoveryFailure::from_status(status.as_u16()));
    }
    let data: Value = response.json().map_err(|_| DiscoveryFailure::unknown())?;
    if let Some(list) = data.get("models").and_then(Value::as_array) {
        return Ok(list
            .iter()
            .filter(|item| item.get("visibility").and_then(Value::as_str).unwrap_or("list") == "list")
            .filter_map(|item| item.get("slug").and_then(Value::as_str))
            .filter(|slug| !slug.is_empty())
            .map(str::to_string)
            .collect());
    }
    Ok(data
        .get("data")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .filter(|slug| !slug.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default())
}

/// `auth.list_models`'s Anthropic branch (`session.refresh_models`): `GET {base}/v1/models?limit=1000` with `x-api-key` and
/// the Messages API version. Same failure mapping as the OpenAI-compatible call.
pub(crate) fn discover_anthropic_models(
    config: &Map<String, Value>,
    auth_json: &Path,
) -> Result<Vec<String>, DiscoveryFailure> {
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("https://api.anthropic.com");
    let env = config.get("api_key_env").and_then(Value::as_str).unwrap_or_default();
    let Some(key) = control::auth_api_key_for(env, auth_json) else {
        return Err(DiscoveryFailure::credentials(format!(
            "No Anthropic API key: `freehand login anthropic` saves one (or set ${env})."
        )));
    };
    let client = guarded_discovery_client(base, std::time::Duration::from_secs(5))?;
    let response = match client
        .get(format!("{}/v1/models?limit=1000", base.trim_end_matches('/')))
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .send()
    {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return Err(DiscoveryFailure::timeout()),
        Err(_) => return Err(DiscoveryFailure::network()),
    };
    let status = response.status();
    if !status.is_success() {
        return Err(DiscoveryFailure::from_status(status.as_u16()));
    }
    let data: Value = match response.json() {
        Ok(data) => data,
        Err(_) => return Err(DiscoveryFailure::unknown()),
    };
    let Some(list) = data.get("data").and_then(Value::as_array) else {
        return Err(DiscoveryFailure::unknown());
    };
    Ok(list
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .filter(|slug| !slug.is_empty())
        .map(str::to_string)
        .collect())
}

/// [`discover_openai_compatible_models`] on a blocking thread (`reqwest::blocking` cannot run on the reactor).
async fn chat_discovery(hub: &Hub, config: &Map<String, Value>) -> Option<Vec<String>> {
    let config = config.clone();
    let auth_json = hub.auth_json.clone().unwrap_or_else(freehand_session::paths::auth_json);
    let handle = blocking::run(move || Ok::<_, RouteError>(discover_openai_compatible_models(&config, &auth_json)));
    // The page asks `/api/models` while it draws. A service that does not answer at all must not hold that reply
    // open: the same 6s budget `models_now` uses, then the catalogue fallback answers. Without it a slow or
    // unreachable `api_base` made the first paint wait for the client's whole timeout (observed: 20s+ under load).
    match tokio::time::timeout(Duration::from_secs(6), handle).await {
        Ok(Ok(Ok(models))) => Some(models),
        _ => None,
    }
}

/// `connections.saved_models(cfg)` (`connections.saved_models`): the model list saved for the connection a config
/// names, only while the profile still describes the same service.
pub(crate) fn saved_models(config: &Map<String, Value>, settings: &Map<String, Value>) -> Option<Vec<String>> {
    let cid = config.get("connection_id").and_then(Value::as_str)?;
    let profile = settings.get("connections")?.as_object()?.get(cid)?.as_object()?;
    let models = profile.get("models")?.as_array()?;
    if models.is_empty()
        || !models
            .iter()
            .all(|model| model.as_str().map(|text| !text.is_empty()).unwrap_or(false))
    {
        return None;
    }
    let profile_config = profile.get("config")?.as_object()?;
    if config.get("gateway") != profile_config.get("gateway") {
        return None;
    }
    if !truthy(config.get("gateway")) && identity(config) != identity(profile_config) {
        return None;
    }
    Some(models.iter().filter_map(Value::as_str).map(str::to_string).collect())
}

/// `connections.picker_config(cid, cwd)` (`connections.picker_config`): the config a new session would get were *cid*
/// active. The active connection's gateway and overrides must not leak into it.
pub(crate) fn picker_config(
    cid: &str,
    cwd: &Path,
    settings: &Map<String, Value>,
    home: &Path,
) -> Result<Map<String, Value>, RouteError> {
    let mut data = settings.clone();
    materialize(&mut data);
    let Some(profile) = data
        .get("connections")
        .and_then(Value::as_object)
        .and_then(|profiles| profiles.get(cid))
        .and_then(Value::as_object)
    else {
        // `connections.picker_config` raises `workbench.require(..., 404)`, and `server.Handler.body` replies with
        // `WorkbenchError`'s own code — "workbench", not "error".
        return Err(RouteError::api_with(
            StatusCode::NOT_FOUND,
            "Connection not found.",
            "workbench",
            Value::Null,
        ));
    };
    let profile_config = profile
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let name = profile_config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    let mut overrides = Map::new();
    overrides.insert("provider".into(), json!(name));
    let cache = freehand_session::models::models_cache_under(home);
    let mut config = freehand_session::config::new_config_with(cwd, true, Some(&overrides), &data, &cache);
    for key in CONNECTION_SETTINGS
        .iter()
        .copied()
        .chain(["accounts", "model_defaults", "connection_id"])
    {
        config.remove(key);
    }
    let (default_base, default_env) = provider(name).unwrap_or(("", ""));
    config.insert("provider".into(), json!(name));
    config.insert("api_base".into(), json!(default_base));
    config.insert("api_key_env".into(), json!(default_env));
    config.insert("auth".into(), json!("auto"));
    config.insert("gateway".into(), Value::Null);
    for (key, value) in &profile_config {
        config.insert(key.clone(), value.clone());
    }
    if !config.contains_key("model") {
        config.insert("model".into(), freehand_session::presets::default_model(name));
    }
    if let Some(gateway) = profile_config.get("gateway").and_then(Value::as_object) {
        let model = config
            .get("model")
            .map(|value| control::py_str_or_empty(Some(value)))
            .unwrap_or_default();
        config.extend(gateway_route(&model, gateway));
    }
    // Last, once address and gateway are settled (0.1.5 `session.new_config` step 15).
    let env = freehand_session::presets::key_env(&config, name);
    config.insert("api_key_env".into(), env.map(Value::String).unwrap_or(Value::Null));
    config.insert("connection_id".into(), json!(cid));
    Ok(config)
}

/// `session.gateway_route`: the API a model name picks through one gateway, and its address.
/// The session crate keeps this rule for `new_config`; a picker config needs it for a connection that is not active.
fn gateway_route(model: &str, gateway: &Map<String, Value>) -> Map<String, Value> {
    let base = gateway
        .get("api_base")
        .map(|value| control::py_str_or_empty(Some(value)))
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    let mut route = Map::new();
    route.insert(
        "api_key_env".into(),
        gateway.get("api_key_env").cloned().unwrap_or(Value::Null),
    );
    route.insert("auth".into(), json!("api_key"));
    route.insert(
        "accounts".into(),
        gateway.get("accounts").cloned().unwrap_or(Value::Null),
    );
    if model.contains("claude-") {
        let named = gateway
            .get("anthropic_api_base")
            .filter(|value| truthy(Some(value)))
            .cloned();
        let api_base = named.unwrap_or_else(|| {
            json!(match base.strip_suffix("/v1") {
                Some(stripped) => stripped.to_string(),
                None => base.clone(),
            })
        });
        let mut out = Map::new();
        out.insert("provider".into(), json!(ANTHROPIC));
        out.extend(route);
        out.insert("api_base".into(), api_base);
        return out;
    }
    if model.contains("gemini-") {
        let mut out = Map::new();
        out.insert("provider".into(), json!(CHAT));
        out.insert("api_base".into(), json!(base));
        out.extend(route);
        return out;
    }
    let mut out = Map::new();
    out.insert("provider".into(), json!(RESPONSES));
    out.insert("api_base".into(), json!(base));
    out.extend(route);
    out
}

/// A discovery failure, classified exactly like `connections.discovery_error`: the code
/// names the category, the message is the source's fixed sentence for it.
#[derive(Debug, Clone)]
pub(crate) struct DiscoveryFailure {
    pub code: &'static str,
    pub message: String,
}

impl DiscoveryFailure {
    fn credentials(message: impl Into<String>) -> Self {
        DiscoveryFailure {
            code: "credentials",
            message: message.into(),
        }
    }

    /// `discovery_error` for an HTTP status (`connections.discovery_error`): 401/403/404/405/408/504 have their own
    /// sentences, every other status is `http`. The Chat discovery request really reaches this, so a rejected key
    /// shows `unauthorized` and a missing endpoint `unsupported` rather than a blanket `network`.
    pub(crate) fn from_status(status: u16) -> Self {
        match status {
            401 => DiscoveryFailure {
                code: "unauthorized",
                message: "Authentication failed (HTTP 401). Check the API key or sign in again.".to_string(),
            },
            403 => DiscoveryFailure {
                code: "forbidden",
                message: "Access denied (HTTP 403). Check this credential's permissions.".to_string(),
            },
            404 | 405 => DiscoveryFailure {
                code: "unsupported",
                message: format!(
                    "Model list endpoint not found or unsupported (HTTP {status}). Check the address; a model ID \
                     can still be entered manually."
                ),
            },
            408 | 504 => DiscoveryFailure::timeout(),
            status => DiscoveryFailure {
                code: "http",
                message: format!("The service could not list models (HTTP {status}). Try again later."),
            },
        }
    }

    pub(crate) fn timeout() -> Self {
        DiscoveryFailure {
            code: "timeout",
            message: "Connection check timed out. Try again later.".to_string(),
        }
    }

    pub(crate) fn network() -> Self {
        DiscoveryFailure {
            code: "network",
            message: "Could not reach the service. Check the address, network and TLS certificates.".to_string(),
        }
    }

    /// The configured address is not somewhere a discovery request may go (see [`discovery_address_allowed`]).
    pub(crate) fn blocked() -> Self {
        DiscoveryFailure {
            code: "network",
            message: "This address is not allowed for model discovery. Use the service's public https address, or \
                      enter a model ID manually."
                .to_string(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn signin() -> Self {
        DiscoveryFailure {
            code: "signin",
            message: "Could not refresh the sign-in. Check the network or sign in again.".to_string(),
        }
    }

    pub(crate) fn unknown() -> Self {
        DiscoveryFailure {
            code: "unknown",
            message: "Could not load models. This service may not support model discovery; \
                      a model ID can still be entered manually."
                .to_string(),
        }
    }

    pub(crate) fn into_route_error(self) -> RouteError {
        RouteError::api_with(
            StatusCode::BAD_GATEWAY,
            self.message,
            &format!("discovery_{}", self.code),
            Value::Null,
        )
    }
}

/// `ui.models_reply`: the four keys the page's model picker reads.
///
/// *discovery* is true for an open session: upstream then discovers from that session's own service, so the local
/// prerequisites are checked and an unreachable service becomes a 502 with `connections.discovery_error`'s code and
/// sentence. For a session that has not started yet (`GET /api/models`) the public catalogue is the list, as this
/// port has always answered.
pub(crate) async fn models_reply(
    hub: &Hub,
    config: &Map<String, Value>,
    settings: &Map<String, Value>,
    discovery: bool,
) -> Result<Value, RouteError> {
    // `ui._fetch_models`: Vertex AI lists no models of its own, and the answer (the sign-in
    // problem, or the "enter a model ID" guidance) comes before any request, so an unauthenticated list attempt is
    // never sent. This holds for both the session picker and the not-yet-started session's list.
    if config
        .get("auth")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode == "google")
    {
        return Err(DiscoveryFailure::credentials(google_problem().unwrap_or_else(|| {
            "Vertex AI does not list its models here; enter a model ID, like google/gemini-4-neon or \
             claude-opus-5-5."
                .to_string()
        }))
        .into_route_error());
    }
    let models: Vec<String> = match saved_models(config, settings) {
        Some(saved) => saved,
        None if discovery => match local_discovery(hub, config).await {
            Ok(models) => models,
            Err(failure) => return Err(failure.into_route_error()),
        },
        // `ui.offered_models`: without a saved list upstream asks the service itself
        // (`models_now` → `list_models` → `_fetch_models`). An OpenAI-compatible base is asked here; when that
        // fails (or the provider is one this build cannot ask) the catalogue is still the fallback.
        None => {
            let name = config
                .get("provider")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .unwrap_or(RESPONSES);
            let discovered = if name == CHAT {
                chat_discovery(hub, config).await
            } else {
                None
            };
            match discovered {
                Some(models) => models,
                None => models_now(hub, settings).await,
            }
        }
    };
    let cache = freehand_session::models::models_cache_under(&hub.freehand_home());
    // The per-model `model_efforts_with` re-cleaned the whole `efforts` cache for every model; on a synced catalogue
    // (thousands of models) that made this route take tens of seconds. `model_efforts_for` hoists the shared tables.
    let efforts = freehand_session::models::model_efforts_for(config, &models, &cache);
    Ok(json!({
        "models": models,
        "current": config.get("model").cloned().unwrap_or(Value::Null),
        "models_scope": control::models_scope(config),
        "efforts": efforts,
    }))
}

/// The branches of `ui._fetch_models` that decide whether the *service itself* can be asked for
/// its list. This build performs no per-service request, so a config that would need one answers the 502 whose code
/// `connections.discovery_error` would have given; a config that cannot list any models falls back to the catalogue.
async fn local_discovery(hub: &Hub, config: &Map<String, Value>) -> Result<Vec<String>, DiscoveryFailure> {
    let settings = control::load_settings(hub.settings_path.as_deref());
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES);
    let env = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(match name {
            RESPONSES => RESPONSES_API_KEY_ENV,
            ANTHROPIC => ANTHROPIC_API_KEY_ENV,
            _ => "",
        });
    let mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto");
    // `ui.Renderer.failure`: Copilot's list comes from the official runtime, before the gateway and Google branches.
    // `connections.discovery_error` has no category for a `CopilotError`, so any failure is its fixed "unknown"
    // sentence; the status the successful answer carries is remembered like the CLI's `models` does.
    if name == COPILOT {
        let home = hub.freehand_home();
        // Any failure here — the copilot module's own error or a join error — becomes the fixed "unknown" sentence
        // below, so the detail this map builds never reaches the wire.
        let answer = blocking::run(move || {
            let result = freehand_core::copilot::invoke(&home, "models", None, COPILOT_TIMEOUT)
                .map_err(|_error| reply::unexpected_error("CopilotError: models"))?;
            if let Some(status) = result.get("status").and_then(Value::as_object) {
                freehand_core::copilot::remember(&home, status);
            }
            Ok(result)
        })
        .await;
        let result = match answer {
            Ok(result) => result,
            Err(_) => return Err(DiscoveryFailure::unknown()),
        };
        return Ok(result
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|model| model.get("slug").and_then(Value::as_str).map(str::to_string))
            .collect());
    }
    if truthy(config.get("gateway")) {
        // A gateway's list comes from the gateway (`auth.list_models`), exactly like Chat.
        let auth_json = hub.auth_json.clone().unwrap_or_else(freehand_session::paths::auth_json);
        let config = config.clone();
        let handle = blocking::run(move || Ok::<_, RouteError>(discover_openai_compatible_models(&config, &auth_json)));
        return match tokio::time::timeout(Duration::from_secs(6), handle).await {
            Ok(Ok(Ok(models))) if !models.is_empty() => Ok(models),
            Ok(Ok(Ok(_))) => Err(DiscoveryFailure::unknown()),
            Ok(Ok(Err(failure))) => Err(failure),
            Ok(Err(_)) => Err(DiscoveryFailure::unknown()),
            Err(_) => Err(DiscoveryFailure::timeout()),
        };
    }
    if mode == "google" {
        // `_fetch_models` (`ui._fetch_models`): Vertex lists no models here. The sign-in problem is the sentence when
        // there is none; with a sign-in, the guidance to type a model ID is.
        return Err(DiscoveryFailure::credentials(google_problem().unwrap_or_else(|| {
            "Vertex AI does not list its models here; enter a model ID, like google/gemini-4-neon or \
                 claude-opus-5-5."
                .to_string()
        })));
    }
    let auth_json = hub.auth_json.clone().unwrap_or_else(freehand_session::paths::auth_json);
    let official = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(RESPONSES_API_BASE)
        .trim_end_matches('/')
        == RESPONSES_API_BASE.trim_end_matches('/');
    let key = if mode == "none" {
        None
    } else {
        control::auth_api_key_for(env, &auth_json)
    };
    // A ChatGPT plan signs with the account token, not an API key (`plan_signs`), so the list is fetched with that.
    if name == RESPONSES && official && plan_signs(config, &AuthStore::new(hub)) {
        let auth_json = hub.auth_json.clone().unwrap_or_else(freehand_session::paths::auth_json);
        let config = config.clone();
        let handle = blocking::run(move || Ok::<_, RouteError>(discover_plan_models(&config, &auth_json)));
        return match tokio::time::timeout(Duration::from_secs(6), handle).await {
            Ok(Ok(Ok(models))) if !models.is_empty() => Ok(models),
            Ok(Ok(Ok(_))) => Err(DiscoveryFailure::unknown()),
            Ok(Ok(Err(failure))) => Err(failure),
            Ok(Err(_)) => Err(DiscoveryFailure::unknown()),
            Err(_) => Err(DiscoveryFailure::timeout()),
        };
    }

    if name == ANTHROPIC {
        let config = config.clone();
        let auth_json = auth_json.clone();
        let handle = blocking::run(move || Ok::<_, RouteError>(discover_anthropic_models(&config, &auth_json)));
        return match tokio::time::timeout(Duration::from_secs(6), handle).await {
            Ok(Ok(Ok(models))) if !models.is_empty() => Ok(models),
            Ok(Ok(Ok(_))) => Err(DiscoveryFailure::unknown()),
            Ok(Ok(Err(failure))) => Err(failure),
            Ok(Err(_)) => Err(DiscoveryFailure::unknown()),
            Err(_) => Err(DiscoveryFailure::timeout()),
        };
    }
    let can_list = key.is_some() || name == CHAT || mode == "none";
    if can_list {
        // `ui._fetch_models`: the Chat branch really asks the service (`auth.list_models`) and
        // returns what it lists; a failure is the network 502 the page shows. This used to answer a blanket 502
        // here — "this build performs no per-service request" — which left the model picker of every new Chat
        // conversation empty even though the catalogue route (`GET /api/models`) listed models fine.
        if name == CHAT {
            let config = config.clone();
            let auth_json = auth_json.clone();
            let handle =
                blocking::run(move || Ok::<_, RouteError>(discover_openai_compatible_models(&config, &auth_json)));
            return match tokio::time::timeout(Duration::from_secs(6), handle).await {
                Ok(Ok(Ok(models))) if !models.is_empty() => Ok(models),
                Ok(Ok(Ok(_))) => Err(DiscoveryFailure::unknown()),
                Ok(Ok(Err(failure))) => Err(failure),
                Ok(Err(_)) => Err(DiscoveryFailure::unknown()),
                Err(_) => Err(DiscoveryFailure::timeout()),
            };
        }
        return Err(DiscoveryFailure::network());
    }
    // Upstream returns an empty list here; the page is more useful with the installation's catalogue, which is the
    // recorded difference this port already makes for `GET /api/models`.
    Ok(models_now(hub, &settings).await)
}

// ----------------------------------------------------------------------------------------------------------------------
// Small shared helpers

/// `hub.location(query)` for a GET: `no_project=1` or the query's `cwd`.
fn query_location(hub: &Hub, uri: &Uri) -> Result<Option<PathBuf>, RouteError> {
    let query = crate::server::query_first(uri);
    let mut data = Map::new();
    if let Some(cwd) = query.get("cwd") {
        data.insert("cwd".into(), Value::String(cwd.clone()));
    }
    let no_project = query.get("no_project").map(String::as_str) == Some("1");
    control::location(hub, no_project, &data)
}

/// `hub.location(data)` for a POST (`server.Hub.location`): `no_project` is `True` or the string `"1"`.
fn body_location(hub: &Hub, data: &Map<String, Value>) -> Result<Option<PathBuf>, RouteError> {
    let no_project = match data.get("no_project") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "1",
        Some(Value::Number(number)) => number.as_i64() == Some(1),
        _ => false,
    };
    control::location(hub, no_project, data)
}

/// The key set of `server.PAGE_COMMANDS`, with `progress_updates`/`next_question` accepting a real boolean only.
fn settings_key_allowed(key: &str, value: &Value) -> bool {
    let Some((_, choices)) = SETTINGS.iter().find(|(name, _)| *name == key) else {
        return false;
    };
    if value.is_null() {
        return true;
    }
    // `context_prompt` is free text, not a fixed set or a switch (`docs/07` 253). Bound it so a paste cannot
    // turn every request's context into megabytes.
    if key == "context_prompt" {
        return value.as_str().is_some_and(|text| text.len() <= 8192);
    }
    if choices.is_empty() {
        // `type(value) is not bool` (`server.Handler.get`): `"true"` and `1` are refused, `True` is not.
        return value.is_boolean();
    }
    value.as_str().map(|text| choices.contains(&text)).unwrap_or(false)
}

fn refuse(status: StatusCode, message: impl Into<String>) -> RouteError {
    RouteError::api(status, message)
}

fn py_str_of_value(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => if *flag { "True" } else { "False" }.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// auth.json (`runtime/auth.py`'s `Store`, cut to the three reads these routes make)

/// `auth.Store` over the hub's FreeHand home: `active`/`accounts`/`api_keys` in `auth.json`.
struct AuthStore {
    path: PathBuf,
}

impl AuthStore {
    fn new(hub: &Hub) -> Self {
        AuthStore {
            path: freehand_session::paths::auth_json_under(&hub.freehand_home()),
        }
    }

    /// `auth.Store._locked()`: the same `auth.lock` the CLI `Store` takes, held across every read-modify-write
    /// of `auth.json` so a refresh or key save cannot overwrite another writer's rotated tokens (F42).
    fn lock(&self) -> Result<freehand_core::lock::Guard, RouteError> {
        let lock_path = self.path.with_file_name("auth.lock");
        if let Some(parent) = lock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        freehand_core::lock::acquire_path(&lock_path, 10_000).map_err(|error| {
            RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} cannot be locked ({error}).", self.path.display()),
            )
        })
    }

    /// `Store.load` (`auth.Store.load`): a missing file is an empty document; one that is not an object is an error,
    /// because carrying on would overwrite credentials it could not read.
    fn load(&self) -> Result<Map<String, Value>, RouteError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => {
                return Err(RouteError::api(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{} cannot be read ({error}).", self.path.display()),
                ))
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(mut value @ Value::Object(_)) => {
                freehand_core::secrets::reveal_document(&mut value);
                if freehand_core::secrets::has_unrevealed_secrets(&value) {
                    return Err(RouteError::api(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!(
                            "{} contains a DPAPI-sealed credential that this Windows user cannot unseal; sign in again",
                            self.path.display()
                        ),
                    ));
                }
                Ok(value.as_object().cloned().unwrap_or_default())
            }
            Ok(_) => Err(RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} must hold a JSON object ({{...}}).", self.path.display()),
            )),
            Err(error) => Err(RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} is not valid JSON ({error}).", self.path.display()),
            )),
        }
    }

    /// `Store.active()` (`auth.Store.active`): the record the `active` subject points at.
    fn active(&self) -> Option<Value> {
        let data = self.load().ok()?;
        let subject = data.get("active").and_then(Value::as_str)?;
        data.get("accounts")
            .and_then(Value::as_object)
            .and_then(|accounts| accounts.get(subject))
            .cloned()
    }

    /// `Store.has_login()` (`auth.Store.has_login`): a refresh token *and* the plan scope.
    fn has_login(&self) -> bool {
        self.active()
            .map(|account| truthy(account.get("refresh_token")) && truthy(account.get("plan_usage")))
            .unwrap_or(false)
    }

    /// `Store.api_keys()` (`auth.Store.api_keys`): one per environment-variable name, empty strings dropped.
    fn api_keys(&self) -> BTreeMap<String, String> {
        self.load()
            .ok()
            .and_then(|data| data.get("api_keys").and_then(Value::as_object).cloned())
            .map(|keys| {
                keys.into_iter()
                    .filter_map(|(name, value)| {
                        value
                            .as_str()
                            .filter(|key| !key.is_empty())
                            .map(|key| (name, key.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `Store.set_api_key(name, value)` (`auth.py:...`): save or remove one key, keeping the rest of the file.
    ///
    /// 0.1.5 (`connections.mutate`) requires a named variable: a key saved under `""` can never be read back, and
    /// the person is told what to do instead of losing it silently.
    fn set_api_key(&self, name: &str, value: Option<&str>) -> Result<(), RouteError> {
        let _guard = self.lock()?;
        if name.trim().is_empty() {
            return Err(RouteError::api(
                StatusCode::BAD_REQUEST,
                "Name the environment variable that holds the key for this address.",
            ));
        }
        let mut data = self.load()?;
        let mut keys = data
            .get("api_keys")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        match value {
            Some(key) => {
                keys.insert(name.to_string(), json!(key));
            }
            None => {
                keys.remove(name);
            }
        }
        data.insert("api_keys".into(), Value::Object(keys));
        self.save(&data)
    }

    /// `Store.save` (`auth.Store.save`): a private atomic write, so an interrupted save keeps the old tokens.
    fn save(&self, data: &Map<String, Value>) -> Result<(), RouteError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                RouteError::api(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{} cannot be read ({error}).", self.path.display()),
                )
            })?;
        }
        let mut stored = Value::Object(data.clone());
        freehand_core::secrets::protect_for_save(&mut stored, Some(&self.path)).map_err(|error| {
            RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{}: {error}", self.path.display()),
            )
        })?;
        let text = serde_json::to_string_pretty(&stored)
            .map(|text| text + "\n")
            .map_err(|error| {
                RouteError::api(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{} cannot be written ({error}).", self.path.display()),
                )
            })?;
        // Unique temporary + fsync (`freehand_core::fsutil`): the CLI writes the same file.
        freehand_core::fsutil::write_atomic_unique(&self.path, text.as_bytes()).map_err(|error| {
            RouteError::api(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("{} cannot be written ({error}).", self.path.display()),
            )
        })?;
        // `auth.Store._write_private`: only this user reads the credential file (F75).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
        let failure = discover_openai_compatible_models(&discover_config(port), Path::new("none.json"))
            .expect_err("a 401 must fail");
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
            let failure =
                discover_openai_compatible_models(config.as_object().expect("object"), Path::new("none.json"))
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
}
