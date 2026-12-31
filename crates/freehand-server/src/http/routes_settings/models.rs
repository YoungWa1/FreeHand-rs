use freehand_core::keys as k;

use super::*;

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
pub(crate) fn opencode_session_id() -> String {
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
pub(crate) fn discovery_address_allowed(host: &str, port: Option<u16>) -> bool {
    !matches!(discovery_decision(host, port), Err(()))
}

/// Resolve `host` once and decide (X D3):
///
/// * `Err(())` — definitely refused (empty/metadata host, or any answer on a disallowed address);
/// * `Ok(Some((name, addr)))` — allowed, and the caller pins `addr` for `name` so the HTTP client never resolves
///   the name a second time (DNS rebinding);
/// * `Ok(None)` — the name does not resolve right now. Nothing can be reached, so the request itself produces the
///   truthful `network` failure upstream reports (acceptance exercises `https://chat.invalid/v1`).
pub(crate) fn discovery_decision(host: &str, port: Option<u16>) -> Result<Option<(String, std::net::SocketAddr)>, ()> {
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
pub(crate) fn guarded_discovery_client(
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
pub(crate) fn discovery_ip_allowed(ip: IpAddr) -> bool {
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
    let env = config.get(k::API_KEY_ENV).and_then(Value::as_str).unwrap_or_default();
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
pub(crate) const REFRESH_MARGIN_S: f64 = 300.0;

/// `auth.auth_base()`: the sign-in host, overridable for a test or an internal proxy.
pub(crate) fn auth_base() -> String {
    std::env::var("FREEHAND_AUTH_BASE")
        .unwrap_or_else(|_| "https://auth.openai.com".to_string())
        .trim_end_matches('/')
        .to_string()
}

pub(crate) fn now_secs() -> f64 {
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
pub(crate) fn plan_access_token(auth_json: &Path) -> Result<String, DiscoveryFailure> {
    let signed_out = || DiscoveryFailure::credentials("not signed in with ChatGPT; run `freehand login`".to_string());
    // Hold `auth.lock` across the read, the network refresh and the write-back: the CLI `Store` and another request
    // may rotate the same refresh token meanwhile (F42).
    let lock_path = auth_json.with_file_name("auth.lock");
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _guard = freehand_core::lock::acquire_path(&lock_path, 10_000)
        .map_err(|_| DiscoveryFailure::credentials("the credential file is busy; try again".to_string()))?;
    let text = freehand_core::fsutil::read_text(auth_json).map_err(|_| signed_out())?;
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
    let env = config.get(k::API_KEY_ENV).and_then(Value::as_str).unwrap_or_default();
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
pub(crate) async fn chat_discovery(hub: &Hub, config: &Map<String, Value>) -> Option<Vec<String>> {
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
    let cid = config.get(k::CONNECTION_ID).and_then(Value::as_str)?;
    let profile = settings.get(k::CONNECTIONS)?.as_object()?.get(cid)?.as_object()?;
    let models = profile.get("models")?.as_array()?;
    if models.is_empty()
        || !models
            .iter()
            .all(|model| model.as_str().map(|text| !text.is_empty()).unwrap_or(false))
    {
        return None;
    }
    let profile_config = profile.get("config")?.as_object()?;
    if config.get(k::GATEWAY) != profile_config.get("gateway") {
        return None;
    }
    if !truthy(config.get(k::GATEWAY)) && identity(config) != identity(profile_config) {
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
pub(crate) fn gateway_route(model: &str, gateway: &Map<String, Value>) -> Map<String, Value> {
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
    pub(crate) fn credentials(message: impl Into<String>) -> Self {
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
        "current": config.get(k::MODEL).cloned().unwrap_or(Value::Null),
        "models_scope": control::models_scope(config),
        "efforts": efforts,
    }))
}

/// The branches of `ui._fetch_models` that decide whether the *service itself* can be asked for
/// its list. This build performs no per-service request, so a config that would need one answers the 502 whose code
/// `connections.discovery_error` would have given; a config that cannot list any models falls back to the catalogue.
pub(crate) async fn local_discovery(hub: &Hub, config: &Map<String, Value>) -> Result<Vec<String>, DiscoveryFailure> {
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
    if truthy(config.get(k::GATEWAY)) {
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
