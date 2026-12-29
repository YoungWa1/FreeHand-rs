//! The built-in service presets: `session.service_settings` (`DEFAULT_MODELS`, `SERVICES`, `PLACES`) and the two
//! functions that fill an address in at sign-in (`service_places`, `service_settings`, `service_of`).
//!
//! This is the one table the CLI's `login`/`check`, the server's settings route and the workbench's connection
//! editor should all read. It is data, not behaviour: every value below is what upstream 0.1.6 declares, with the
//! `opencode-go` local patch kept (the project is a refactor with Windows/OpenCode requirements, not a blind port).
//!
//! The address a preset leaves open (`{region}`, `{resource}`, `{project}`) is filled in at sign-in, and every
//! value is checked against the pattern in [`PLACES`] first, so that no typed value can move the address to
//! another host. That is the security property `service_settings` protects; do not replace it with a looser
//! "contains" check.

use freehand_core::keys as k;

use regex::Regex;
use serde_json::{Map, Value};

use crate::py::{py_repr, py_str, truthy};

/// `providers.RESPONSES`.
pub const RESPONSES: &str = "openai-responses";
/// `providers.ANTHROPIC` (`providers.RESPONSES`).
pub const ANTHROPIC: &str = "anthropic";
/// `providers.CHAT` (`providers.RESPONSES`).
pub const CHAT: &str = "openai-chat";
/// `providers.COPILOT` (0.1.3; the runtime itself is a later workstream, the model default is data).
pub const COPILOT: &str = "copilot";

/// `session.DEFAULT_MODEL`.
pub const DEFAULT_MODEL: &str = "gpt-6.1-sol";
/// `DEFAULT_MODELS[providers.ANTHROPIC]` (`session.DEFAULT_MODELS`).
pub const DEFAULT_ANTHROPIC_MODEL: &str = "claude-opus-5-5";
/// `session.DEFAULT_CATALOG_URL`.
pub const DEFAULT_CATALOG_URL: &str = "https://models.dev/api.json";

/// `session.DEFAULT_MODELS` (`session.DEFAULT_CATALOG_URL`): the model a new session of each provider gets; Chat has none,
/// Copilot's managed runtime names its own.
pub fn default_models() -> Map<String, Value> {
    let mut models = Map::new();
    models.insert(RESPONSES.to_string(), Value::String(DEFAULT_MODEL.to_string()));
    models.insert(
        ANTHROPIC.to_string(),
        Value::String(DEFAULT_ANTHROPIC_MODEL.to_string()),
    );
    models.insert(CHAT.to_string(), Value::Null);
    models.insert(COPILOT.to_string(), Value::String("auto".to_string()));
    models
}

/// `session.DEFAULT_MODELS.get(provider)`: `None` for a provider the table does not name (upstream returns `None`
/// from the dict, which `new_config` writes as a JSON null).
pub fn default_model(provider: &str) -> Value {
    default_models().get(provider).cloned().unwrap_or(Value::Null)
}

/// `providers.get(provider).api_base` (`providers.Chat`, providers._chat_effort, providers.Chat.from_json, providers.Anthropic.params); empty for Chat, whose address
/// is the service's own, and for an unknown provider.
///
/// Copilot has an address even though nothing is ever sent to it: `providers.Copilot.api_base` is the class attribute
/// `connections.identity` compares a saved connection's address against, and the official SDK path refuses any other
/// (`providers.Copilot.api_base`, providers.Anthropic.params). Emptying it here would make a Copilot profile look like a custom endpoint.
pub fn provider_api_base(provider: &str) -> &'static str {
    match provider {
        RESPONSES => "https://api.openai.com/v1",
        ANTHROPIC => "https://api.anthropic.com",
        COPILOT => "https://api.githubcopilot.com",
        _ => "",
    }
}

/// `providers.key_env(cfg, provider)` (`providers.key_env`, 0.1.5): a named variable wins; the provider's own
/// stands in only when the session still points at the provider's own address. `None` means "name one".
pub fn key_env(config: &Map<String, Value>, provider: &str) -> Option<String> {
    if let Some(named) = config.get(k::API_KEY_ENV).filter(|value| truthy(value)) {
        return Some(py_str(named));
    }
    let own = provider_api_base(provider).trim_end_matches('/');
    if own.is_empty() {
        return None;
    }
    let base = config.get(k::API_BASE).filter(|value| truthy(value)).map(py_str);
    let base = base.as_deref().unwrap_or(own).trim_end_matches('/');
    (base == own)
        .then(|| provider_api_key_env(provider).to_string())
        .filter(|env| !env.is_empty())
}

/// `providers.get(provider).api_key_env` (`providers.Copilot`, providers.key_env); empty for an unknown
/// provider. Copilot's variable is the one its official runtime reads when no SDK sign-in is active.
pub fn provider_api_key_env(provider: &str) -> &'static str {
    match provider {
        RESPONSES | CHAT => "OPENAI_API_KEY",
        ANTHROPIC => "ANTHROPIC_API_KEY",
        COPILOT => "COPILOT_GITHUB_TOKEN",
        _ => "",
    }
}

/// One row of `session.SERVICES`, including the fields only some presets carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    pub id: &'static str,
    pub label: &'static str,
    /// `providers.RESPONSES`, `providers.CHAT` or `providers.ANTHROPIC`.
    pub provider: &'static str,
    /// The variable the key is saved under; absent for the two Google-signed presets.
    pub api_key_env: Option<&'static str>,
    pub api_base: Option<&'static str>,
    /// The starting model; for `azure`/`azure-claude` it is only the name offered for the deployment.
    pub model: Option<&'static str>,
    /// The `--region` default when `AWS_REGION`/`AWS_DEFAULT_REGION` say nothing.
    pub region: Option<&'static str>,
    /// Azure names a model by the deployment the person made of it, so the name is asked for.
    pub deployment: bool,
    /// `"google"` for the two Vertex presets: signed by the person's Google Cloud sign-in, not a key.
    pub auth: Option<&'static str>,
}

/// `session.SERVICES` in declaration order: `openai`, `anthropic`, the OpenAI-compatible services (with the
/// `opencode-go` local patch), then the six 0.1.3 additions (`bedrock`, `bedrock-openai`, `azure`, `azure-claude`,
/// `vertex`, `vertex-claude`). `credentials()`/`service_of()` depend on this order.
pub const SERVICES: [Service; 24] = [
    Service {
        id: "openai",
        label: "OpenAI",
        provider: "openai-responses",
        api_key_env: Some("OPENAI_API_KEY"),
        api_base: None,
        model: None,
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "anthropic",
        label: "Anthropic",
        provider: "anthropic",
        api_key_env: Some("ANTHROPIC_API_KEY"),
        api_base: None,
        model: None,
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "openrouter",
        label: "OpenRouter",
        provider: "openai-chat",
        api_key_env: Some("OPENROUTER_API_KEY"),
        api_base: Some("https://openrouter.ai/api/v1"),
        model: Some("anthropic/claude-opus-5.5"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "aimlapi",
        label: "AI/ML API",
        provider: "openai-chat",
        api_key_env: Some("AIMLAPI_API_KEY"),
        api_base: Some("https://api.aimlapi.com/v1"),
        model: Some("anthropic/claude-opus-5.5"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "gemini",
        label: "Google Gemini",
        provider: "openai-chat",
        api_key_env: Some("GEMINI_API_KEY"),
        api_base: Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        model: Some("gemini-4-neon"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "deepseek",
        label: "DeepSeek",
        provider: "openai-chat",
        api_key_env: Some("DEEPSEEK_API_KEY"),
        api_base: Some("https://api.deepseek.com/v1"),
        model: Some("deepseek-v4-pro"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "opencode-go",
        label: "OpenCode Go",
        provider: "openai-chat",
        api_key_env: Some("OPENCODEGO_API_KEY"),
        api_base: Some("https://opencode.ai/inference/go/openai/v1"),
        model: Some("deepseek-v4.1-flash"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "kimi",
        label: "Moonshot Kimi",
        provider: "openai-chat",
        api_key_env: Some("MOONSHOT_API_KEY"),
        api_base: Some("https://api.moonshot.ai/v1"),
        model: Some("kimi-k3.1-pro"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "kimi-cn",
        label: "Moonshot Kimi (CN)",
        provider: "openai-chat",
        api_key_env: Some("MOONSHOT_API_KEY"),
        api_base: Some("https://api.moonshot.cn/v1"),
        model: Some("kimi-k3.1-pro"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "qwen",
        label: "Alibaba Qwen",
        provider: "openai-chat",
        api_key_env: Some("DASHSCOPE_API_KEY"),
        api_base: Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"),
        model: Some("qwen3.8-max"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "qwen-cn",
        label: "Alibaba Qwen (CN)",
        provider: "openai-chat",
        api_key_env: Some("DASHSCOPE_API_KEY"),
        api_base: Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        model: Some("qwen3.8-max"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "zai",
        label: "Z.ai GLM",
        provider: "openai-chat",
        api_key_env: Some("ZAI_API_KEY"),
        api_base: Some("https://api.z.ai/api/paas/v4"),
        model: Some("glm-5.3"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "zhipu",
        label: "Zhipu GLM (CN)",
        provider: "openai-chat",
        api_key_env: Some("ZHIPU_API_KEY"),
        api_base: Some("https://open.bigmodel.cn/api/paas/v4"),
        model: Some("glm-5.3"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "minimax",
        label: "MiniMax",
        provider: "openai-chat",
        api_key_env: Some("MINIMAX_API_KEY"),
        api_base: Some("https://api.minimax.io/v1"),
        model: Some("MiniMax-M3"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "minimax-cn",
        label: "MiniMax (CN)",
        provider: "openai-chat",
        api_key_env: Some("MINIMAX_API_KEY"),
        api_base: Some("https://api.minimax.cn/v1"),
        model: Some("MiniMax-M3"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "xai",
        label: "xAI",
        provider: "openai-chat",
        api_key_env: Some("XAI_API_KEY"),
        api_base: Some("https://api.x.ai/v1"),
        model: Some("grok-4.7"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "groq",
        label: "Groq",
        provider: "openai-chat",
        api_key_env: Some("GROQ_API_KEY"),
        api_base: Some("https://api.groq.com/openai/v1"),
        model: Some("openai/gpt-oss-120b"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "mistral",
        label: "Mistral",
        provider: "openai-chat",
        api_key_env: Some("MISTRAL_API_KEY"),
        api_base: Some("https://api.mistral.ai/v1"),
        model: Some("mistral-large-4"),
        region: None,
        deployment: false,
        auth: None,
    },
    Service {
        id: "bedrock",
        label: "Amazon Bedrock",
        provider: "anthropic",
        api_key_env: Some("AWS_BEARER_TOKEN_BEDROCK"),
        api_base: Some("https://bedrock-runtime.{region}.amazonaws.com/anthropic"),
        model: Some("global.anthropic.claude-opus-5-5"),
        region: Some("us-east-1"),
        deployment: false,
        auth: None,
    },
    Service {
        id: "bedrock-openai",
        label: "Bedrock (OpenAI API)",
        provider: "openai-chat",
        api_key_env: Some("AWS_BEARER_TOKEN_BEDROCK"),
        api_base: Some("https://bedrock-runtime.{region}.amazonaws.com/openai/v1"),
        model: Some("openai.gpt-oss-120b-1:0"),
        region: Some("us-east-1"),
        deployment: false,
        auth: None,
    },
    Service {
        id: "azure",
        label: "Azure OpenAI",
        provider: "openai-responses",
        api_key_env: Some("AZURE_OPENAI_API_KEY"),
        api_base: Some("https://{resource}.openai.azure.com/openai/v1"),
        model: Some("gpt-6.1-sol"),
        region: None,
        deployment: true,
        auth: None,
    },
    Service {
        id: "azure-claude",
        label: "Azure Foundry Claude",
        provider: "anthropic",
        api_key_env: Some("ANTHROPIC_FOUNDRY_API_KEY"),
        api_base: Some("https://{resource}.services.ai.azure.com/anthropic"),
        model: Some("claude-opus-5-5"),
        region: None,
        deployment: true,
        auth: None,
    },
    Service {
        id: "vertex",
        label: "Google Vertex AI",
        provider: "openai-chat",
        api_key_env: None,
        api_base: Some("https://aiplatform.googleapis.com/v1/projects/{project}/locations/global/endpoints/openapi"),
        model: Some("google/gemini-4-neon"),
        region: None,
        deployment: false,
        auth: Some("google"),
    },
    Service {
        id: "vertex-claude",
        label: "Vertex AI Claude",
        provider: "anthropic",
        api_key_env: None,
        api_base: Some("https://aiplatform.googleapis.com/v1/projects/{project}/locations/global"),
        model: Some("claude-opus-5-5"),
        region: None,
        deployment: false,
        auth: Some("google"),
    },
];

/// `session.SERVICES.get(name)`.
pub fn service(name: &str) -> Option<&'static Service> {
    find_service(name)
}

/// [`service`] under a name that does not collide with the `service` parameter several functions take.
fn find_service(name: &str) -> Option<&'static Service> {
    SERVICES.iter().find(|spec| spec.id == name)
}

/// The provider a preset is reached by (`session.SERVICES[name]["provider"]`), for the login default decision.
pub fn provider_of(service: &str) -> Option<&'static str> {
    find_service(service).map(|spec| spec.provider)
}

/// One open place in a preset's address (`session.PLACES`, `session.PLACES`): the pattern a value must match,
/// and how the person is told what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub name: &'static str,
    /// The Python regex source, so a test can compare it against upstream's compiled pattern.
    pub pattern: &'static str,
    pub what: &'static str,
}

/// `session.PLACES`, in declaration order (which is also the order `service_of` substitutes them).
pub const PLACES: [Place; 3] = [
    Place {
        name: "region",
        pattern: r"[a-z]{2}(?:-[a-z]+)+-\d{1,2}",
        what: "a region name like us-east-1",
    },
    Place {
        name: "resource",
        pattern: r"[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?",
        what: "a resource name like my-resource",
    },
    Place {
        name: "project",
        pattern: r"[a-z][a-z0-9-]{4,28}[a-z0-9]",
        what: "a Google Cloud project ID like my-project",
    },
];

/// The `{place}` names in an address template, in order (`re.findall(r"\{(\w+)\}", api_base)`).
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
            && !names.iter().any(|known: &String| known == name)
        {
            names.push(name.to_string());
        }
        rest = &after[close + 1..];
    }
    names
}

/// `PLACES[place][0].fullmatch(value)` for one place; an unknown place is not a place (upstream would `KeyError`).
pub fn place_matches(place: &str, value: &str) -> bool {
    let Some(spec) = PLACES.iter().find(|known| known.name == place) else {
        return false;
    };
    let Ok(pattern) = Regex::new(&format!(r"\A(?:{})\z", spec.pattern)) else {
        return false;
    };
    pattern.is_match(value)
}

/// `session.service_places`: each open place of *service*'s address, with the value offered
/// first -- a region or a project from the variable the vendor's own tools read, else the preset's. A resource has
/// no such variable: only the person knows its name, so the offered value is empty.
pub fn service_places(service: &str) -> Map<String, Value> {
    service_places_with(service, |name| std::env::var(name).ok())
}

/// [`service_places`] with the environment injected, so a test does not have to mutate the process environment.
pub fn service_places_with<F>(service: &str, getenv: F) -> Map<String, Value>
where
    F: Fn(&str) -> Option<String>,
{
    let mut places = Map::new();
    let Some(spec) = find_service(service) else {
        return places;
    };
    let Some(base) = spec.api_base else {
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
            let found = getenv(name).unwrap_or_default();
            let found = found.trim();
            if place_matches(&place, found) {
                value = found.to_string();
                break;
            }
        }
        if value.is_empty() {
            // `str(preset.get(place) or "")`: only `region` has a preset value.
            value = match place.as_str() {
                "region" => spec.region.unwrap_or_default().to_string(),
                _ => String::new(),
            };
        }
        places.insert(place, Value::String(value));
    }
    places
}

/// `session.place_problem`: what is wrong with *value* for an address's *place*, in the
/// person's words; `None` when nothing is.
pub fn place_problem(place: &str, value: &str) -> Option<String> {
    let spec = PLACES.iter().find(|known| known.name == place)?;
    if value.is_empty() {
        return Some(format!("Enter {}.", spec.what));
    }
    if place_matches(place, value) {
        None
    } else {
        Some(format!("{} is not {}.", py_repr(value), spec.what))
    }
}

/// `session.service_settings`: what a key service sets besides its provider -- its address
/// with the places filled in, the variable its key is saved under, its model (*model*, an Azure deployment's name,
/// else the preset's) and its auth mode. Empty for the two whose provider is the service itself; `Err` carries the
/// `place_problem` sentence when a place is missing or malformed.
///
/// The key order is upstream's: `api_base`, then `api_key_env`/`model`/`auth` in the preset's tuple order, with
/// *model* overwriting the preset's in place (or appended when the preset has none).
pub fn service_settings(
    service: &str,
    places: Option<&Map<String, Value>>,
    model: Option<&str>,
) -> Result<Map<String, Value>, String> {
    let Some(spec) = find_service(service) else {
        return Ok(Map::new());
    };
    let Some(template) = spec.api_base else {
        return Ok(Map::new());
    };
    let mut base = template.to_string();
    for (place, offered) in service_places(service) {
        let value = places
            .and_then(|places| places.get(&place))
            .filter(|value| truthy(value))
            .map(py_str)
            .unwrap_or_else(|| py_str(&offered));
        let value = value.trim().to_string();
        if let Some(problem) = place_problem(&place, &value) {
            return Err(problem);
        }
        base = base.replace(&format!("{{{place}}}"), &value);
    }
    let mut out = Map::new();
    out.insert("api_base".to_string(), Value::String(base));
    for key in ["api_key_env", "model", "auth"] {
        let preset_value = match key {
            "api_key_env" => spec.api_key_env.map(|value| Value::String(value.to_string())),
            "model" => spec.model.map(|value| Value::String(value.to_string())),
            _ => spec.auth.map(|value| Value::String(value.to_string())),
        };
        if let Some(value) = preset_value {
            out.insert(key.to_string(), value);
        }
    }
    if let Some(model) = model.filter(|model| !model.is_empty()) {
        out.insert("model".to_string(), Value::String(model.to_string()));
    }
    Ok(out)
}

/// `session.service_of`: the preset an address belongs to, in whichever region/resource/
/// project it names; `None` for an address of the person's own.
///
/// Upstream escapes the preset's own address and substitutes each `{place}` with the place's *pattern*, then asks
/// for a full match, so a value that could move the host never matches. The same construction is used here; the
/// first matching preset in declaration order wins.
pub fn service_of(provider: &str, api_base: &str) -> Option<&'static str> {
    let base = api_base.trim_end_matches('/');
    for spec in SERVICES.iter() {
        let own = spec
            .api_base
            .unwrap_or_else(|| provider_api_base(spec.provider))
            .trim_end_matches('/');
        let mut pattern = regex::escape(own);
        for place in PLACES.iter() {
            pattern = pattern.replace(&regex::escape(&format!("{{{}}}", place.name)), place.pattern);
        }
        let Ok(regex) = Regex::new(&format!(r"\A(?:{pattern})\z")) else {
            continue;
        };
        if spec.provider == provider && regex.is_match(base) {
            return Some(spec.id);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_addresses_and_key_variables_match_the_provider_classes() {
        // `providers.image_mime`, providers._chat_effort, providers.Chat.from_json, providers.Anthropic.params.
        assert_eq!(provider_api_base(RESPONSES), "https://api.openai.com/v1");
        assert_eq!(provider_api_base(ANTHROPIC), "https://api.anthropic.com");
        assert_eq!(provider_api_base(CHAT), "");
        assert_eq!(provider_api_base(COPILOT), "https://api.githubcopilot.com");
        assert_eq!(provider_api_base("nope"), "");
        assert_eq!(provider_api_key_env(RESPONSES), "OPENAI_API_KEY");
        assert_eq!(provider_api_key_env(CHAT), "OPENAI_API_KEY");
        assert_eq!(provider_api_key_env(ANTHROPIC), "ANTHROPIC_API_KEY");
        assert_eq!(provider_api_key_env(COPILOT), "COPILOT_GITHUB_TOKEN");
        assert_eq!(provider_api_key_env("nope"), "");
        // A Copilot address is never a preset's own open place: no `SERVICES` row means `service_of` cannot name it.
        assert_eq!(service_of(COPILOT, "https://api.githubcopilot.com"), None);
    }

    #[test]
    fn default_models_keep_upstream_order_and_the_copilot_entry() {
        let models = default_models();
        let keys: Vec<&String> = models.keys().collect();
        assert_eq!(keys, ["openai-responses", "anthropic", "openai-chat", "copilot"]);
        assert_eq!(models["openai-responses"], json!("gpt-6.1-sol"));
        assert_eq!(models["anthropic"], json!("claude-opus-5-5"));
        assert_eq!(models["openai-chat"], Value::Null);
        assert_eq!(models["copilot"], json!("auto"));
        assert_eq!(default_model("vertex"), Value::Null);
    }

    #[test]
    fn the_service_table_is_complete_and_in_order() {
        let ids: Vec<&str> = SERVICES.iter().map(|spec| spec.id).collect();
        assert_eq!(ids.len(), 24);
        assert_eq!(ids[0], "openai");
        assert_eq!(ids[3], "aimlapi");
        assert_eq!(ids[4], "gemini");
        assert_eq!(ids[6], "opencode-go");
        assert_eq!(
            &ids[18..],
            [
                "bedrock",
                "bedrock-openai",
                "azure",
                "azure-claude",
                "vertex",
                "vertex-claude"
            ]
        );
        assert_eq!(
            service("opencode-go").unwrap().api_base,
            Some("https://opencode.ai/inference/go/openai/v1")
        );
        assert!(service("azure").unwrap().deployment);
        assert_eq!(service("vertex").unwrap().auth, Some("google"));
        assert_eq!(service("nope"), None);
        assert_eq!(provider_of("bedrock"), Some(ANTHROPIC));
    }

    #[test]
    fn place_patterns_match_upstreams_regexes() {
        assert_eq!(PLACES[0].pattern, r"[a-z]{2}(?:-[a-z]+)+-\d{1,2}");
        assert!(place_matches("region", "us-east-1"));
        assert!(place_matches("region", "ap-southeast-2"));
        assert!(!place_matches("region", "us-east"));
        assert!(!place_matches("region", "US-EAST-1"));
        assert!(place_matches("resource", "a"));
        assert!(place_matches("resource", &"a".repeat(64)));
        assert!(!place_matches("resource", &"a".repeat(65)));
        assert!(!place_matches("resource", "-bad"));
        assert!(place_matches("project", "my-project"));
        assert!(!place_matches("project", "ab"));
        assert!(!place_matches("project", "My-Project"));
        assert!(!place_matches("unknown-place", "x"));
    }

    #[test]
    fn places_come_from_the_vendor_variables_then_the_preset() {
        let env = std::collections::BTreeMap::from([("AWS_REGION", "eu-west-1")]);
        let places = service_places_with("bedrock", |name| env.get(name).map(|value| value.to_string()));
        assert_eq!(places["region"], json!("eu-west-1"));
        let empty = service_places_with("bedrock", |_| None);
        assert_eq!(empty["region"], json!("us-east-1"));
        let invalid = service_places_with("bedrock", |name| match name {
            "AWS_REGION" => Some("not a region".to_string()),
            "AWS_DEFAULT_REGION" => Some("us-west-2".to_string()),
            _ => None,
        });
        assert_eq!(invalid["region"], json!("us-west-2"));
        let azure = service_places_with("azure", |_| None);
        assert_eq!(azure["resource"], json!(""));
        assert!(service_places_with("openai", |_| None).is_empty());
        assert!(service_places_with("nope", |_| None).is_empty());
    }

    /// `session.service_of` for the 0.1.3 hosted services: the region/resource a preset leaves
    /// open is matched by its *place pattern*, so an address that only contains the preset's host in its own host
    /// (or as a path segment) is not that service; the preset's provider must match too (`test_bedrock.test_a_bedrock_connection_is_named_for_its_service_in_any_region_and_only_on_amazons_host`,
    /// `test_azure.test_an_azure_connection_is_named_for_its_service_and_openais_own_address_is_still_openai`).
    #[test]
    fn service_of_matches_the_hosted_services_only_on_their_own_host() {
        assert_eq!(
            service_of(
                ANTHROPIC,
                "https://bedrock-runtime.eu-central-1.amazonaws.com/anthropic"
            ),
            Some("bedrock")
        );
        assert_eq!(
            service_of(
                "openai-chat",
                "https://bedrock-runtime.us-west-2.amazonaws.com/openai/v1"
            ),
            Some("bedrock-openai")
        );
        assert_eq!(
            service_of("openai-responses", "https://contoso-ai.openai.azure.com/openai/v1"),
            Some("azure")
        );
        assert_eq!(
            service_of(ANTHROPIC, "https://contoso-ai.services.ai.azure.com/anthropic"),
            Some("azure-claude")
        );
        for host in [
            "https://bedrock-runtime.eu-central-1.amazonaws.com.evil.com/anthropic",
            "https://evil.com/bedrock-runtime.us-east-1.amazonaws.com/anthropic",
        ] {
            assert_eq!(service_of(ANTHROPIC, host), None, "{host}");
        }
        assert_eq!(
            service_of(
                "openai-responses",
                "https://contoso-ai.openai.azure.com.evil.com/openai/v1"
            ),
            None
        );
        // The address alone does not make the service: the preset's provider has to match.
        assert_eq!(
            service_of(
                "openai-chat",
                "https://bedrock-runtime.us-east-1.amazonaws.com/anthropic"
            ),
            None
        );
    }
}
