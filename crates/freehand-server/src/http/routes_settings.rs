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
use crate::control::{self, RouteError};
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::hub::{Hub, SignInState};
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::net::{IpAddr, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
// The one service table (`session.SERVICES`). `credentials()`, `preset()`, `current_service()` and the workbench's
// connections panel all read it, so a 0.1.3 service is added in one place.
use freehand_core::py::py_str_opt as py_str;
use freehand_core::py::py_str_or_empty_opt as py_str_or_empty;
pub(crate) use freehand_core::py::truthy_opt as truthy;
use freehand_core::{keys as k, py::py_repr};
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
pub const SETTINGS: [(&str, &[&str]); 7] = [
    ("show_thinking", &["titles", "full", "off"]),
    ("web_theme", &["system", "light", "dark"]),
    ("notify", &["bell", "system", "off"]),
    ("progress_updates", &[]),
    ("request_user_input", &[]),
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
    let value = match control::clean_text_setting(&key, data.get("value").cloned().unwrap_or(Value::Null)) {
        Ok(value) => value,
        Err(message) => return Err(refuse(StatusCode::BAD_REQUEST, message)),
    };
    if key != "custom_context" && !settings_key_allowed(&key, &value) {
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
            control::edit_settings(&path, |kept| {
                kept.remove(&key);
            })
        } else {
            control::save_setting(&path, &key, value)
        };
        written?;
        if control::CONVERSATION_DEFAULTS.iter().any(|(name, _)| *name == key) {
            hub.refresh_conversation_settings();
        }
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
    values.insert(
        "custom_context".to_string(),
        settings.get("custom_context").cloned().unwrap_or(Value::Null),
    );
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
        "model": config.get(k::MODEL).cloned().unwrap_or(Value::Null),
        "current": current_service(&settings, &store),
        "gateway": truthy(settings.get(k::GATEWAY)),
        "api_base": settings.get(k::API_BASE).cloned().unwrap_or(Value::Null),
        "connection_name": connection_name(&settings),
        "connection_credential": credential(&settings, &store, &hub.freehand_home()),
        // 0.2.1 (`server.Hub.settings`): the page saves these conversation preferences to the user settings.
        "global_conversation_settings": true,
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
    if truthy(settings.get(k::GATEWAY)) {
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
    let Some(active) = settings.get(k::ACTIVE_CONNECTION).and_then(Value::as_str) else {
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
    if let Some(gateway) = settings.get(k::GATEWAY).and_then(Value::as_object) {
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

/// Owner-only ACL/permissions for credentials and the home directory: Unix `0600`, Windows `icacls` to the
/// current user (plus SYSTEM/Administrators with `(OI)(CI)` on the parent). The CLI uses the same helper
/// (`freehand_core::fsutil::restrict_owner`, `docs/30` IT-10).
fn private_permissions(path: &Path) {
    freehand_core::fsutil::restrict_owner(path, false);
    if let Some(parent) = path.parent() {
        if parent.is_dir() {
            freehand_core::fsutil::restrict_owner(parent, true);
        }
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
    let mut config = Map::new();
    config.insert("provider".into(), json!(name));
    for (key, value) in extra {
        if !value.is_null() {
            config.insert(key.clone(), value.clone());
        }
    }
    control::edit_settings(&path, |data| {
        let previous = std::mem::take(data);
        *data = switch_provider(previous, &config);
    })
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
    if truthy(config.get(k::GATEWAY)) {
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

mod models;
pub(crate) use models::*;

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

mod auth_store;
pub(crate) use auth_store::*;

#[cfg(test)]
mod tests;
