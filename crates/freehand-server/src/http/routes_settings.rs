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
use crate::hub::Hub;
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

/// `copilot.INSTALL`: the provider name, as `providers.COPILOT`.
pub(crate) const COPILOT: &str = "copilot";
/// `copilot.invoke`'s default (`copilot.INSTALL`): the long operations' idle budget.
const COPILOT_TIMEOUT: Duration = Duration::from_secs(300);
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
            let text = match freehand_core::fsutil::read_text(&file) {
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

mod connections;
use connections::*;
mod models;
pub(crate) use models::*;
mod signin;
pub use signin::sign_in;
use signin::sign_in_copilot;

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
