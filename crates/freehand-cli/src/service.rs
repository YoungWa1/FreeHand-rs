//! The built-in service presets behind `freehand login <service>` and `freehand check <service>`.
//!
//! Ported from `session.service_settings` (`SERVICES`, `PLACES`), `session.service_settings` (`service_places`, `place_problem`,
//! `service_settings`). The data lives here, in the CLI crate, because `freehand-session` does not carry it yet
//! (the shared `presets.rs` move is the session workstream's task); the values are still upstream's, byte for byte,
//! and a test pins the two that an `--api-base` is built from.
//!
//! The address a preset leaves open (`{region}`, `{resource}`, `{project}`) is filled in at sign-in, and every value
//! is checked against a pattern first, so that no typed value can move the address to another host.

// `k::` 只在下面的测试模块里用。
#[cfg(test)]
use freehand_core::keys as k;

use std::collections::BTreeMap;

/// One preset: what `login <name>` saves and what a session pointed at the service gets in `config.json`.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub label: &'static str,
    /// `"openai-responses"`, `"openai-chat"` or `"anthropic"` (`providers.RESPONSES`/`CHAT`/`ANTHROPIC`).
    pub provider: &'static str,
    pub api_key_env: Option<&'static str>,
    pub api_base: Option<&'static str>,
    /// The starting model; for `azure`/`azure-claude` it is only the name offered for the deployment.
    pub model: Option<&'static str>,
    /// The `--region` default when `AWS_REGION`/`AWS_DEFAULT_REGION` say nothing.
    pub region: Option<&'static str>,
    /// `"google"` for the two Vertex services: signed by the person's Google Cloud sign-in, not a key.
    pub auth: Option<&'static str>,
    /// Azure names a model by the deployment the person made of it, so the name is asked for.
    pub deployment: bool,
}

const fn key(
    label: &'static str,
    provider: &'static str,
    api_key_env: &'static str,
    api_base: &'static str,
    model: &'static str,
) -> Preset {
    Preset {
        label,
        provider,
        api_key_env: Some(api_key_env),
        api_base: Some(api_base),
        model: Some(model),
        region: None,
        auth: None,
        deployment: false,
    }
}

/// `session.SERVICES`: the built-in presets, in declaration order. The two "your own provider"
/// entries (`openai`, `anthropic`) keep their provider's own address, so they carry nothing but the key variable.
pub fn preset(name: &str) -> Option<Preset> {
    let found = match name {
        "openai" => Preset {
            label: "OpenAI",
            provider: "openai-responses",
            api_key_env: Some("OPENAI_API_KEY"),
            api_base: None,
            model: None,
            region: None,
            auth: None,
            deployment: false,
        },
        "anthropic" => Preset {
            label: "Anthropic",
            provider: "anthropic",
            api_key_env: Some("ANTHROPIC_API_KEY"),
            api_base: None,
            model: None,
            region: None,
            auth: None,
            deployment: false,
        },
        "openrouter" => key(
            "OpenRouter",
            "openai-chat",
            "OPENROUTER_API_KEY",
            "https://openrouter.ai/api/v1",
            "anthropic/claude-opus-5.5",
        ),
        "aimlapi" => key(
            "AI/ML API",
            "openai-chat",
            "AIMLAPI_API_KEY",
            "https://api.aimlapi.com/v1",
            "anthropic/claude-opus-5.5",
        ),
        "gemini" => key(
            "Google Gemini",
            "openai-chat",
            "GEMINI_API_KEY",
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-4-neon",
        ),
        "deepseek" => key(
            "DeepSeek",
            "openai-chat",
            "DEEPSEEK_API_KEY",
            "https://api.deepseek.com/v1",
            "deepseek-v4-pro",
        ),
        "kimi" => key(
            "Moonshot Kimi",
            "openai-chat",
            "MOONSHOT_API_KEY",
            "https://api.moonshot.ai/v1",
            "kimi-k3.1-pro",
        ),
        "kimi-cn" => key(
            "Moonshot Kimi (CN)",
            "openai-chat",
            "MOONSHOT_API_KEY",
            "https://api.moonshot.cn/v1",
            "kimi-k3.1-pro",
        ),
        "qwen" => key(
            "Alibaba Qwen",
            "openai-chat",
            "DASHSCOPE_API_KEY",
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            "qwen3.8-max",
        ),
        "qwen-cn" => key(
            "Alibaba Qwen (CN)",
            "openai-chat",
            "DASHSCOPE_API_KEY",
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen3.8-max",
        ),
        "zai" => key(
            "Z.ai GLM",
            "openai-chat",
            "ZAI_API_KEY",
            "https://api.z.ai/api/paas/v4",
            "glm-5.3",
        ),
        "zhipu" => key(
            "Zhipu GLM (CN)",
            "openai-chat",
            "ZHIPU_API_KEY",
            "https://open.bigmodel.cn/api/paas/v4",
            "glm-5.3",
        ),
        "minimax" => key(
            "MiniMax",
            "openai-chat",
            "MINIMAX_API_KEY",
            "https://api.minimax.io/v1",
            "MiniMax-M3",
        ),
        "minimax-cn" => key(
            "MiniMax (CN)",
            "openai-chat",
            "MINIMAX_API_KEY",
            "https://api.minimax.cn/v1",
            "MiniMax-M3",
        ),
        "xai" => key("xAI", "openai-chat", "XAI_API_KEY", "https://api.x.ai/v1", "grok-4.7"),
        "groq" => key(
            "Groq",
            "openai-chat",
            "GROQ_API_KEY",
            "https://api.groq.com/openai/v1",
            "openai/gpt-oss-120b",
        ),
        "mistral" => key(
            "Mistral",
            "openai-chat",
            "MISTRAL_API_KEY",
            "https://api.mistral.ai/v1",
            "mistral-large-4",
        ),
        "bedrock" => Preset {
            label: "Amazon Bedrock",
            provider: "anthropic",
            api_key_env: Some("AWS_BEARER_TOKEN_BEDROCK"),
            api_base: Some("https://bedrock-runtime.{region}.amazonaws.com/anthropic"),
            model: Some("global.anthropic.claude-opus-5-5"),
            region: Some("us-east-1"),
            auth: None,
            deployment: false,
        },
        "bedrock-openai" => Preset {
            label: "Bedrock (OpenAI API)",
            provider: "openai-chat",
            api_key_env: Some("AWS_BEARER_TOKEN_BEDROCK"),
            api_base: Some("https://bedrock-runtime.{region}.amazonaws.com/openai/v1"),
            model: Some("openai.gpt-oss-120b-1:0"),
            region: Some("us-east-1"),
            auth: None,
            deployment: false,
        },
        "azure" => Preset {
            label: "Azure OpenAI",
            provider: "openai-responses",
            api_key_env: Some("AZURE_OPENAI_API_KEY"),
            api_base: Some("https://{resource}.openai.azure.com/openai/v1"),
            model: Some("gpt-6.1-sol"),
            region: None,
            auth: None,
            deployment: true,
        },
        "azure-claude" => Preset {
            label: "Azure Foundry Claude",
            provider: "anthropic",
            api_key_env: Some("ANTHROPIC_FOUNDRY_API_KEY"),
            api_base: Some("https://{resource}.services.ai.azure.com/anthropic"),
            model: Some("claude-opus-5-5"),
            region: None,
            auth: None,
            deployment: true,
        },
        "vertex" => Preset {
            label: "Google Vertex AI",
            provider: "openai-chat",
            api_key_env: None,
            api_base: Some(
                "https://aiplatform.googleapis.com/v1/projects/{project}/locations/global/endpoints/openapi",
            ),
            model: Some("google/gemini-4-neon"),
            region: None,
            auth: Some("google"),
            deployment: false,
        },
        "vertex-claude" => Preset {
            label: "Vertex AI Claude",
            provider: "anthropic",
            api_key_env: None,
            api_base: Some("https://aiplatform.googleapis.com/v1/projects/{project}/locations/global"),
            model: Some("claude-opus-5-5"),
            region: None,
            auth: Some("google"),
            deployment: false,
        },
        _ => return None,
    };
    Some(found)
}

/// `GOOGLE_SERVICES` (`cli.GOOGLE_SERVICES`).
pub fn google_services() -> [(&'static str, &'static str); 2] {
    [("vertex", "Google Vertex AI"), ("vertex-claude", "Vertex AI Claude")]
}

/// One open place in a preset's address (`PLACES`, `session.PLACES`): the pattern a value must match, and how the
/// person is told what it is.
pub struct Place {
    pub name: &'static str,
    pub what: &'static str,
}

pub const PLACES: [Place; 3] = [
    Place {
        name: "region",
        what: "a region name like us-east-1",
    },
    Place {
        name: "resource",
        what: "a resource name like my-resource",
    },
    Place {
        name: "project",
        what: "a Google Cloud project ID like my-project",
    },
];

/// How a place is described under its prompt (`ui.Interactive.ask_places`).
#[allow(dead_code)] // the picker renders the name today; the description is part of the ported table
pub fn place_what(place: &str) -> &'static str {
    PLACES
        .iter()
        .find(|known| known.name == place)
        .map(|known| known.what)
        .unwrap_or("")
}

/// The pattern for one place, as a hand-written matcher (`re.fullmatch`, `session.PLACES`).
fn place_matches(place: &str, value: &str) -> bool {
    match place {
        "region" => {
            // `[a-z]{2}(?:-[a-z]+)+-\d{1,2}`
            let mut parts = value.split('-');
            let (Some(first), Some(last)) = (parts.next(), value.rsplit('-').next()) else {
                return false;
            };
            if first.len() != 2 || !first.chars().all(|ch| ch.is_ascii_lowercase()) {
                return false;
            }
            let digits = last;
            if digits.is_empty() || digits.len() > 2 || !digits.chars().all(|ch| ch.is_ascii_digit()) {
                return false;
            }
            let middle: Vec<&str> = value.split('-').collect();
            if middle.len() < 3 {
                return false;
            }
            middle[1..middle.len() - 1]
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_lowercase()))
        }
        "resource" => {
            // `[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?`
            let chars: Vec<char> = value.chars().collect();
            if chars.is_empty() || chars.len() > 64 {
                return false;
            }
            let ok = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit();
            if !ok(chars[0]) || !ok(chars[chars.len() - 1]) {
                return false;
            }
            chars.iter().all(|ch| ok(*ch) || *ch == '-')
        }
        "project" => {
            // `[a-z][a-z0-9-]{4,28}[a-z0-9]`
            let chars: Vec<char> = value.chars().collect();
            if chars.len() < 6 || chars.len() > 30 {
                return false;
            }
            if !chars[0].is_ascii_lowercase()
                || !(chars[chars.len() - 1].is_ascii_lowercase() || chars[chars.len() - 1].is_ascii_digit())
            {
                return false;
            }
            chars
                .iter()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-')
        }
        _ => false,
    }
}

/// `service_places` (`session.service_places`): each open place, with the value offered first: a region or project from the
/// variable the vendor's own tools read, else the preset's. Nothing for a resource, whose name only the person knows.
pub fn service_places(service: &str) -> BTreeMap<String, String> {
    let mut places = BTreeMap::new();
    let Some(preset) = preset(service) else {
        return places;
    };
    let Some(base) = preset.api_base else {
        return places;
    };
    for place in place_names(base) {
        let names: &[&str] = match place.as_str() {
            "region" => &["AWS_REGION", "AWS_DEFAULT_REGION"],
            "project" => &["GOOGLE_CLOUD_PROJECT", "CLOUDSDK_CORE_PROJECT", "GCLOUD_PROJECT"],
            _ => &[],
        };
        let mut value = String::new();
        for name in names {
            let found = std::env::var(name).unwrap_or_default().trim().to_string();
            if place_matches(&place, &found) {
                value = found;
                break;
            }
        }
        if value.is_empty() {
            value = match place.as_str() {
                "region" => preset.region.unwrap_or_default().to_string(),
                _ => String::new(),
            };
        }
        places.insert(place, value);
    }
    places
}

/// The `{place}` names in an address template, in order (`re.findall(r"\{(\w+)\}", ...)`).
fn place_names(base: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = base;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            break;
        };
        let name = &after[..close];
        if !name.is_empty()
            && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            && !names.iter().any(|known| known == name)
        {
            names.push(name.to_string());
        }
        rest = &after[close + 1..];
    }
    names
}

/// `place_problem` (`session.place_problem`): what is wrong with *value* for an address's *place*, in the person's words.
pub fn place_problem(place: &str, value: &str) -> Option<String> {
    let what = PLACES.iter().find(|known| known.name == place)?.what;
    if value.is_empty() {
        return Some(format!("Enter {what}."));
    }
    if place_matches(place, value) {
        None
    } else {
        Some(format!("{} is not {what}.", python_repr(value)))
    }
}

/// `service_settings` (`session.service_settings`): what a key service sets besides its provider: its address with the
/// places filled in, the key variable, its model, its auth mode. Empty for the two that are the provider itself;
/// `Err` when a place is missing or malformed.
pub fn service_settings(
    service: &str,
    places: Option<&BTreeMap<String, String>>,
    model: Option<&str>,
) -> Result<BTreeMap<String, String>, String> {
    let Some(preset) = preset(service) else {
        return Ok(BTreeMap::new());
    };
    let Some(base) = preset.api_base else {
        return Ok(BTreeMap::new());
    };
    let mut base = base.to_string();
    for (place, offered) in service_places(service) {
        let value = places
            .and_then(|places| places.get(&place))
            .cloned()
            .filter(|value| !value.is_empty())
            .unwrap_or(offered)
            .trim()
            .to_string();
        if let Some(problem) = place_problem(&place, &value) {
            return Err(problem);
        }
        base = base.replace(&format!("{{{place}}}"), &value);
    }
    let mut out = BTreeMap::new();
    out.insert("api_base".to_string(), base);
    if let Some(env) = preset.api_key_env {
        out.insert("api_key_env".to_string(), env.to_string());
    }
    if let Some(auth) = preset.auth {
        out.insert("auth".to_string(), auth.to_string());
    }
    if let Some(model) = model.filter(|model| !model.is_empty()) {
        out.insert("model".to_string(), model.to_string());
    } else if let Some(default) = preset.model {
        out.insert("model".to_string(), default.to_string());
    }
    Ok(out)
}

/// The provider a service is reached by (`created` for the default provider decision).
pub fn provider_of(service: &str) -> Option<&'static str> {
    preset(service).map(|preset| preset.provider)
}

/// Whether a login link from the runtime may be handed to the desktop browser: `https://`, or plain `http://` only
/// on this machine's loopback address (`127.0.0.1` / `[::1]`), with no whitespace, control character, backslash,
/// fragment or user information. The link is printed either way; only opening it is refused (`auth.rs`).
pub fn is_openable_url(url: &str) -> bool {
    if url.is_empty()
        || url
            .chars()
            .any(|ch| ch <= ' ' || ch == '\u{7f}' || ch == '\\' || ch == '#')
    {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    let (https, rest) = if let Some(rest) = lower.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = lower.strip_prefix("http://") {
        (false, rest)
    } else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if https {
        return true;
    }
    let (host, port) = match authority.rfind(']') {
        Some(close) => {
            let after = &authority[close + 1..];
            if !after.is_empty() && !after.starts_with(':') {
                return false;
            }
            (&authority[..=close], after.strip_prefix(':'))
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    (host == "127.0.0.1" || host == "[::1]")
        && port.is_none_or(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `repr` for the message `place_problem` builds: the same spelling the CLI uses for the task-taken-twice sentence.
fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    format!("{quote}{text}{quote}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_loopback_http_links_are_openable() {
        assert!(is_openable_url("https://github.com/login/device"));
        assert!(is_openable_url("https://example.com/oauth?client_id=a&state=b"));
        // Plain http is only ever this machine's loopback address.
        assert!(is_openable_url("http://127.0.0.1:8080/callback"));
        assert!(is_openable_url("http://[::1]:9000/x"));
        for refused in [
            "http://example.com/login/device",
            "http://127.0.0.1.example.com/x",
            "http://user@127.0.0.1/x",
            "http://[::1]evil/x",
            "https://user:pass@example.com/x",
            "file:///C:/Windows/System32/cmd.exe",
            "javascript:alert(1)",
            "ms-msdt:/id",
            "ftp://example.com/x",
            "https://example.com/a b",
            "https://example.com/mcp#frag",
            "https://",
            "https:///x",
            "",
        ] {
            assert!(!is_openable_url(refused), "{refused} must not be opened");
        }
    }

    #[test]
    fn the_two_bedrock_addresses_are_upstreams() {
        let bedrock = preset("bedrock").unwrap();
        assert_eq!(
            bedrock.api_base,
            Some("https://bedrock-runtime.{region}.amazonaws.com/anthropic")
        );
        assert_eq!(bedrock.region, Some("us-east-1"));
        let azure = preset("azure").unwrap();
        assert!(azure.deployment);
        assert_eq!(azure.api_base, Some("https://{resource}.openai.azure.com/openai/v1"));
        assert_eq!(preset("vertex").unwrap().auth, Some("google"));
        assert!(preset("nope").is_none());
    }

    #[test]
    fn place_patterns_match_upstreams_regexes() {
        assert!(place_matches("region", "us-east-1"));
        assert!(place_matches("region", "ap-southeast-2"));
        assert!(!place_matches("region", "us-east"));
        assert!(!place_matches("region", "US-EAST-1"));
        assert!(place_matches("resource", "my-resource"));
        assert!(!place_matches("resource", "-bad"));
        assert!(place_matches("project", "my-project"));
        assert!(!place_matches("project", "mypro")); // five characters, one short of the pattern
        assert!(!place_matches("project", "My-Project"));
        assert!(!place_matches("project", "abc"));
    }

    #[test]
    fn problems_are_upstreams_sentences() {
        assert_eq!(
            place_problem("region", "").as_deref(),
            Some("Enter a region name like us-east-1.")
        );
        assert_eq!(
            place_problem("region", "nope").as_deref(),
            Some("'nope' is not a region name like us-east-1.")
        );
        assert_eq!(place_problem("region", "us-east-1"), None);
    }

    #[test]
    fn settings_fill_the_places_and_keep_the_auth_mode() {
        let places = BTreeMap::from([("region".to_string(), "eu-west-1".to_string())]);
        let settings = service_settings("bedrock", Some(&places), None).unwrap();
        assert_eq!(
            settings.get(k::API_BASE).map(String::as_str),
            Some("https://bedrock-runtime.eu-west-1.amazonaws.com/anthropic")
        );
        assert_eq!(
            settings.get(k::API_KEY_ENV).map(String::as_str),
            Some("AWS_BEARER_TOKEN_BEDROCK")
        );
        assert_eq!(
            settings.get(k::MODEL).map(String::as_str),
            Some("global.anthropic.claude-opus-5-5")
        );
        assert_eq!(service_settings("openai", None, None).unwrap().len(), 0);
        let vertex = service_settings(
            "vertex",
            Some(&BTreeMap::from([("project".to_string(), "my-project".to_string())])),
            Some("google/gemini-4-neon"),
        )
        .unwrap();
        assert_eq!(vertex.get("auth").map(String::as_str), Some("google"));
        assert!(vertex.get("api_base").unwrap().contains("/projects/my-project/"));
        assert!(service_settings("azure", None, None).is_err());
    }
}
