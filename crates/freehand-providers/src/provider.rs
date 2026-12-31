//! Which provider an endpoint speaks, and the small registry the runtime resolves it from.
//!
//! Ported from `providers.get()` / `providers.PROVIDERS` / `providers.FORMAT_NAMES` (`providers.FORMAT_NAMES`,
//! `providers.FORMAT_NAMES`). The registry is a table because `config.json` names an API, not a class, and the CLI
//! and the web backend both ask the same question.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::convert::Api;
pub(crate) use freehand_core::py::py_repr;
use freehand_core::py::{py_str, py_str_or_empty, truthy as py_truthy};

/// The four APIs, as a value rather than the `&str` constants the rest of the crate uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Provider {
    #[default]
    Responses,
    Chat,
    Anthropic,
    /// `providers.Copilot`: the official SDK through the out-of-process adapter, shaped
    /// like Chat but with no HTTP request of its own.
    Copilot,
}

impl Provider {
    /// `config.json`'s name for this API.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Responses => crate::RESPONSES,
            Provider::Chat => crate::CHAT,
            Provider::Anthropic => crate::ANTHROPIC,
            Provider::Copilot => crate::COPILOT,
        }
    }

    /// `providers.get(name)` (`providers.get`): the provider `config.json` names, or the upstream
    /// `ValueError` text when it names one this build does not know.
    ///
    /// A missing or empty name is `RESPONSES` — upstream's `PROVIDERS[name or RESPONSES]`, where `or` treats `None`
    /// and `""` alike. The error is the message verbatim, because it is shown to the person who wrote the config:
    /// `unknown provider {name!r}; choose one of {', '.join(PROVIDERS)}`, with `PROVIDERS` in its own insertion order
    /// (`openai-responses, openai-chat, anthropic, copilot`, `providers.RESPONSES`).
    ///
    /// The error is a `String` rather than a [`crate::ModelError`]: this is a configuration mistake, not an API
    /// answer, and giving it an HTTP status would let it be retried like one.
    pub fn get(name: Option<&str>) -> Result<Provider, String> {
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(Provider::Responses);
        };
        match name {
            crate::RESPONSES => Ok(Provider::Responses),
            crate::CHAT => Ok(Provider::Chat),
            crate::ANTHROPIC => Ok(Provider::Anthropic),
            crate::COPILOT => Ok(Provider::Copilot),
            _ => Err(format!(
                "unknown provider {}; choose one of {}",
                py_repr(name),
                PROVIDER_NAMES.join(", ")
            )),
        }
    }

    /// The name from `config.json`, or `None` when this build does not know it.
    ///
    /// The `Option` form of [`Provider::get`] for a caller that has a fallback of its own; `get` is the one to use
    /// when the upstream message is the answer.
    pub fn parse(name: &str) -> Option<Provider> {
        Provider::get(Some(name)).ok()
    }

    /// The endpoint each API posts to, appended to `api_base`.
    ///
    /// The Messages API's path is the SDK's own (`providers.Anthropic.send` builds an `anthropic.Anthropic` client and
    /// `Anthropic.send` calls `client.beta.messages.stream`, which posts `POST {base_url}/v1/messages?beta=true`,
    /// `anthropic/resources/beta/messages/messages.py:1732`). It is spelled here rather than in `api_base` so that
    /// every Messages-API service — Anthropic, Bedrock's `/anthropic` endpoint, Microsoft Foundry's `/anthropic`
    /// endpoint and a gateway's base without `/v1` — gets the same path the SDK builds for upstream.
    ///
    /// Copilot has no endpoint: upstream's `Copilot.send` never builds a URL, and this empty string is what keeps
    /// [`crate::send::request_url`] from inventing one for a caller that asks anyway.
    pub fn endpoint(self) -> &'static str {
        match self {
            Provider::Responses => "/responses",
            Provider::Chat => "/chat/completions",
            Provider::Anthropic => "/v1/messages?beta=true",
            Provider::Copilot => "",
        }
    }

    /// The class attribute `api_base`, used when `config.json` leaves it out (`providers.Copilot`, providers._chat_effort, providers.Chat.from_json,
    /// and `:1514` for Copilot).
    ///
    /// Chat has no default on purpose: a compatible service is named by its base, so [`api_base`] returns empty and
    /// the send layer raises the upstream `400` (`providers.Chat.from_json`).
    pub fn api_base(self) -> &'static str {
        match self {
            Provider::Responses => "https://api.openai.com/v1",
            Provider::Chat => "",
            Provider::Anthropic => "https://api.anthropic.com",
            Provider::Copilot => "https://api.githubcopilot.com",
        }
    }

    /// The class attribute `api_key_env`, the variable `providers.api_key` is asked about when `config.json` names
    /// none (`providers.api_key`, providers.Anthropic.api_base).
    pub fn api_key_env(self) -> &'static str {
        match self {
            Provider::Responses => "OPENAI_API_KEY",
            Provider::Chat => "OPENAI_API_KEY",
            Provider::Anthropic => "ANTHROPIC_API_KEY",
            Provider::Copilot => "COPILOT_GITHUB_TOKEN",
        }
    }

    /// The transcript shape this provider edits (`providers.convert`, `providers.convert`).
    ///
    /// Copilot's editable history is Chat-shaped: upstream routes it through `chat_to_responses` /
    /// `responses_to_chat` on both sides, so a Copilot transcript converts exactly like an `openai-chat` one.
    pub fn transcript_api(self) -> Api {
        match self {
            Provider::Responses => Api::Responses,
            Provider::Chat | Provider::Copilot => Api::Chat,
            Provider::Anthropic => Api::Anthropic,
        }
    }
}

/// `PROVIDERS`'s key order (`providers.PROVIDERS`): the order the `unknown provider …` message lists, and the order
/// [`providers`] itself sorts into anyway (`BTreeMap` sorts these four strings the same way).
const PROVIDER_NAMES: [&str; 4] = [crate::RESPONSES, crate::CHAT, crate::ANTHROPIC, crate::COPILOT];

/// `providers.PROVIDERS`: the API name to its implementation name, as the diagnostics and `/status` print it.
///
/// Upstream maps the name to the class (`providers.PROVIDERS`); the value is that class's `__name__`, which is what
/// `providers.get(name).__class__.__name__` and a `/status` line would print. `Copilot` is a class of its own, so it
/// is listed; `FORMAT_NAMES` is not, because it names transcript formats and Copilot has none of its own.
pub fn providers() -> BTreeMap<&'static str, &'static str> {
    let mut map = BTreeMap::new();
    map.insert(crate::RESPONSES, "Responses");
    map.insert(crate::CHAT, "Chat");
    map.insert(crate::ANTHROPIC, "Anthropic");
    map.insert(crate::COPILOT, "Copilot");
    map
}

/// `providers.FORMAT_NAMES`: the human name of each transcript format, for messages and the settings panel.
///
/// Copied verbatim from `providers.FORMAT_NAMES`; the letter case is part of the text a session prints after `/model`
/// (`agent.Agent.switch_api`).
pub fn format_names() -> BTreeMap<&'static str, &'static str> {
    let mut map = BTreeMap::new();
    map.insert(crate::RESPONSES, "OpenAI Responses");
    map.insert(crate::ANTHROPIC, "Anthropic Messages");
    map.insert(crate::CHAT, "Chat Completions");
    map
}

/// `deployment()` (`providers.deployment`): a gateway prefix with an account becomes
/// `<prefix without its dash>/<model>@<account>`, first match in dict order; everything else goes as it is.
///
/// This is the shared prefix rewrite for the three request builders ([`crate::responses`], [`crate::chat`] and
/// [`crate::anthropic`]). `name` is the model as the provider renders it *before* the rewrite: Anthropic and Chat
/// pass upstream's `str(model or "")` through [`deployment_for`]; Responses renders the model with `str(model)`
/// (`py_str`), so a missing/null model becomes the literal `"None"` there. That rendering is a provider-specific
/// difference kept so existing Responses bodies stay byte-for-byte identical; only the account rewrite is shared.
pub(crate) fn deployment(name: &str, accounts: Option<&Value>) -> String {
    if let Some(accounts) = accounts.and_then(Value::as_object) {
        for (prefix, account) in accounts {
            if prefix.is_empty() || !py_truthy(account) {
                continue;
            }
            if name.starts_with(prefix.as_str()) && name.len() > prefix.len() {
                return format!(
                    "{}/{}@{}",
                    prefix.trim_end_matches('-'),
                    &name[prefix.len()..],
                    py_str(account)
                );
            }
        }
    }
    name.to_string()
}

/// `providers.deployment` with upstream's model rendering `str(model or "")` (Anthropic and Chat).
pub(crate) fn deployment_for(model: Option<&Value>, accounts: Option<&Value>) -> String {
    deployment(&py_str_or_empty(model.unwrap_or(&Value::Null)), accounts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `providers.get` (`providers.RESPONSES`): a missing name is `RESPONSES`, an unknown one is the upstream
    /// `ValueError` text word for word — including the order of the choices and `repr`'s quoting.
    #[test]
    fn get_defaults_to_responses_and_refuses_an_unknown_name_in_upstream_words() {
        // `PROVIDERS[name or RESPONSES]`: `None` and `""` both fall back.
        assert_eq!(Provider::get(None), Ok(Provider::Responses));
        assert_eq!(Provider::get(Some("")), Ok(Provider::Responses));
        // The four names, each exactly.
        assert_eq!(Provider::get(Some("openai-responses")), Ok(Provider::Responses));
        assert_eq!(Provider::get(Some("openai-chat")), Ok(Provider::Chat));
        assert_eq!(Provider::get(Some("anthropic")), Ok(Provider::Anthropic));
        assert_eq!(Provider::get(Some("copilot")), Ok(Provider::Copilot));

        // The message printed by the runtime for `get("bogus")`, verbatim.
        assert_eq!(
            Provider::get(Some("bogus")).unwrap_err(),
            "unknown provider 'bogus'; choose one of openai-responses, openai-chat, anthropic, copilot"
        );
        // Case matters: the runtime's table is keyed by the exact string.
        assert!(Provider::get(Some("Anthropic")).is_err());
        assert!(Provider::get(Some("openai")).is_err());
        // A quote in the name uses Python's double-quote repr (`it's` -> `"it's"`).
        assert_eq!(
            Provider::get(Some("it's")).unwrap_err(),
            "unknown provider \"it's\"; choose one of openai-responses, openai-chat, anthropic, copilot"
        );
    }

    /// The class attributes of `providers.Copilot` (`providers.FORMAT_NAMES`), and its absence from `FORMAT_NAMES`.
    #[test]
    fn copilot_is_the_fourth_provider_with_no_endpoint_of_its_own() {
        let copilot = Provider::Copilot;
        assert_eq!(copilot.name(), "copilot");
        assert_eq!(copilot.api_base(), "https://api.githubcopilot.com");
        assert_eq!(copilot.api_key_env(), "COPILOT_GITHUB_TOKEN");
        // `.rstrip("/")`-ing the class base is idempotent, which is what the `send` validation compares against.
        assert_eq!(
            copilot.api_base().trim_end_matches('/'),
            "https://api.githubcopilot.com"
        );
        // No URL is ever built: upstream's `Copilot.send` hands the body to the SDK adapter instead.
        assert_eq!(copilot.endpoint(), "");
        // `providers.PROVIDERS` has it; `FORMAT_NAMES` (transcript formats) does not.
        assert_eq!(providers().get("copilot").copied(), Some("Copilot"));
        assert_eq!(format_names().get("copilot"), None);
        assert_eq!(providers().len(), 4);
        assert_eq!(format_names().len(), 3);
    }

    /// Copilot's editable transcript is Chat-shaped on both sides of `providers.convert`
    /// (`providers.Copilot`).
    #[test]
    fn copilot_edits_the_chat_transcript_shape() {
        assert_eq!(Provider::Copilot.transcript_api(), Api::Chat);
        assert_eq!(Provider::Chat.transcript_api(), Api::Chat);
        assert_eq!(Provider::Responses.transcript_api(), Api::Responses);
        assert_eq!(Provider::Anthropic.transcript_api(), Api::Anthropic);
    }

    #[test]
    fn parse_is_the_option_form_of_get() {
        assert_eq!(Provider::parse("openai-chat"), Some(Provider::Chat));
        assert_eq!(Provider::parse("bogus"), None);
        // `parse("")` is `get(Some(""))`, which is the default rather than an error.
        assert_eq!(Provider::parse(""), Some(Provider::Responses));
    }

    #[test]
    fn py_repr_picks_the_quote_python_would() {
        assert_eq!(py_repr("bogus"), "'bogus'");
        // A single quote and no double quote: Python switches to `"` so nothing needs escaping.
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("a\"b"), "'a\"b'");
        // Both: single quotes win, and the single quote is escaped.
        assert_eq!(py_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(py_repr("a\\b"), "'a\\\\b'");
    }
}
