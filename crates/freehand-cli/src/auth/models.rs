//! Model discovery (`auth.list_models`, `cli.cmd_models` and `cli.cmd_check`).

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Model discovery (`auth.list_models`, `cli.cmd_models` and `cli.cmd_check`)

/// One model a credential may use: the slug the API takes, and the name to show when it differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelEntry {
    pub slug: String,
    pub name: String,
}

/// Why a model list could not be fetched, in the categories `connections.discovery_error` maps to fixed sentences
/// (`connections.discovery_error`): a numeric status, a timeout, a network failure, or "this service has no list".
#[derive(Debug, Clone)]
pub struct ListError {
    pub status: Option<u16>,
    pub timeout: bool,
    pub network: bool,
    /// A message for the sentence categories that keep one (credentials, sign-in); empty otherwise.
    pub detail: String,
}

impl ListError {
    pub fn unknown(detail: impl Into<String>) -> Self {
        ListError {
            status: None,
            timeout: false,
            network: false,
            detail: detail.into(),
        }
    }
}

/// `connections.discovery_error`'s sentence for this error.
pub fn discovery_message(error: &ListError) -> String {
    if let Some(status) = error.status {
        return match status {
            401 => "Authentication failed (HTTP 401). Check the API key or sign in again.".to_string(),
            403 => "Access denied (HTTP 403). Check this credential's permissions.".to_string(),
            404 | 405 => format!(
                "Model list endpoint not found or unsupported (HTTP {status}). Check the address; a model ID can \
                 still be entered manually."
            ),
            408 | 504 => "Connection check timed out. Try again later.".to_string(),
            other => format!("The service could not list models (HTTP {other}). Try again later."),
        };
    }
    if error.timeout {
        return "Connection check timed out. Try again later.".to_string();
    }
    if error.network {
        return "Could not reach the service. Check the address, network and TLS certificates.".to_string();
    }
    if !error.detail.is_empty() {
        return error.detail.clone();
    }
    "Could not load models. This service may not support model discovery; a model ID can still be entered manually."
        .to_string()
}

/// `auth.list_models`: the models this credential may use, in the server's order. The ChatGPT plan
/// answers `{"models": [...]}` (slug/display_name/visibility), an API key the standard `{"data": [{"id": ...}]}`.
///
/// The HTTP client is built per call because a discovery list must never hang a command: upstream's default timeout is
/// five seconds, and the CLI passes that everywhere it is not deliberately longer.
pub fn list_models(token: &str, api_base: &str, provider: &str) -> Result<Vec<ModelEntry>, ListError> {
    list_models_with_timeout(token, api_base, provider, 5.0)
}

/// [`list_models`] with the timeout named, which `check` does not shorten and the desktop app may raise.
///
/// The request runs on its own thread: `reqwest::blocking` builds (and drops) a Tokio runtime, and dropping one from
/// inside this binary's `#[tokio::main]` context panics. A plain thread has no runtime to conflict with, and a model
/// list is a short, self-contained call.
pub fn list_models_with_timeout(
    token: &str,
    api_base: &str,
    provider: &str,
    timeout: f64,
) -> Result<Vec<ModelEntry>, ListError> {
    let url = models_url(api_base, provider);
    let token = token.to_string();
    let provider = provider.to_string();

    std::thread::spawn(move || request_models(&url, &token, &provider, timeout))
        .join()
        .unwrap_or_else(|_| Err(ListError::unknown("")))
}

/// The page a model list is fetched from.
///
/// * OpenAI-compatible services: `auth.list_models`'s `GET {api_base}/models`, which is also what
///   the Bedrock Chat route's `/openai/v1` base and Azure's `/openai/v1` base would answer if they listed one.
/// * Anthropic, including Bedrock's and Foundry's `/anthropic` bases: upstream refreshes its list through the SDK's
///   `client.models.list(limit=1000)` (`session.refresh_models`, `anthropic/resources/models.py:172`), which posts
///   `GET {base}/v1/models?limit=1000` with `x-api-key` and `anthropic-version`. The search is the one upstream's
///   address arithmetic produces, so the first real endpoint for each service is the one asked.
pub fn models_url(api_base: &str, provider: &str) -> String {
    let base = api_base.trim_end_matches('/');
    if provider == freehand_providers::ANTHROPIC {
        format!("{base}/v1/models?limit=1000")
    } else {
        format!("{base}/models")
    }
}

/// The blocking half of [`list_models_with_timeout`].
/// 按超时复用的普通 blocking HTTP client（IT-11，2026-12-24）：模型列表请求共享连接池与 TLS 会话。
fn cached_plain_http_client(timeout: std::time::Duration) -> Result<reqwest::blocking::Client, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<u64, reqwest::blocking::Client>>> = OnceLock::new();
    let key = timeout.as_millis().min(u128::from(u64::MAX)) as u64;
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(client) = map.get(&key) {
            return Ok(client.clone());
        }
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|error| error.to_string())?;
    if let Ok(mut map) = cache.lock() {
        map.insert(key, client.clone());
    }
    Ok(client)
}

fn request_models(url: &str, token: &str, provider: &str, timeout: f64) -> Result<Vec<ModelEntry>, ListError> {
    if url.trim_end_matches('/') == "/models" {
        return Err(ListError::unknown(""));
    }
    let client =
        cached_plain_http_client(std::time::Duration::from_secs_f64(timeout.max(0.001))).map_err(ListError::unknown)?;
    let mut request = client.get(url).header("Accept", "application/json");
    if provider == freehand_providers::ANTHROPIC {
        request = request
            .header("x-api-key", token)
            .header("anthropic-version", "2023-06-01");
    } else {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = match request.send() {
        Ok(response) => response,
        Err(error) => {
            return Err(ListError {
                status: None,
                timeout: error.is_timeout(),
                network: error.is_connect() || error.is_request(),
                detail: String::new(),
            })
        }
    };
    let status = response.status();
    if !status.is_success() {
        return Err(ListError {
            status: Some(status.as_u16()),
            timeout: false,
            network: false,
            detail: String::new(),
        });
    }
    let body = response.text().map_err(|_| ListError::unknown(""))?;
    let data: Value = serde_json::from_str(&body).map_err(|_| ListError::unknown(""))?;
    if let Some(models) = data.get("models").and_then(Value::as_array) {
        return Ok(models
            .iter()
            .filter(|model| {
                model
                    .get("visibility")
                    .and_then(Value::as_str)
                    .map(|visibility| visibility == "list")
                    .unwrap_or(true)
            })
            .filter_map(|model| {
                let slug = model.get("slug").and_then(Value::as_str)?.to_string();
                if slug.is_empty() {
                    return None;
                }
                let name = model
                    .get("display_name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&slug)
                    .to_string();
                Some(ModelEntry { slug, name })
            })
            .collect());
    }
    let models = data.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(models
        .iter()
        .filter_map(|model| {
            let slug = model.get("id").and_then(Value::as_str)?.to_string();
            if slug.is_empty() {
                return None;
            }
            Some(ModelEntry {
                slug: slug.clone(),
                name: slug,
            })
        })
        .collect())
}
