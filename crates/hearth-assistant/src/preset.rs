//! Where Ask Hearth can send a chat, and the request format each place needs.

use crate::AssistantError;
use reqwest::Url;
use serde::{Deserialize, Serialize};

/// The request format a model speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wire {
    /// Anthropic Messages. Claude, and a few other models on OpenCode.
    Messages,
    /// OpenAI Responses. Current GPT models only call tools here.
    Responses,
    /// OpenAI Chat Completions. Nearly everything else copies this one.
    ChatCompletions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Anthropic,
    OpenAi,
    OpenCode,
    Ollama,
    #[serde(rename = "ollama-cloud")]
    OllamaCloud,
    Gemini,
    OpenRouter,
    LmStudio,
    Custom,
}

impl Preset {
    pub const ALL: [Self; 9] = [
        Self::Anthropic,
        Self::OpenAi,
        Self::OpenCode,
        Self::Ollama,
        Self::OllamaCloud,
        Self::Gemini,
        Self::OpenRouter,
        Self::LmStudio,
        Self::Custom,
    ];

    /// Also the name used for the setting and the keyring entry.
    pub fn id(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::OpenCode => "opencode",
            Self::Ollama => "ollama",
            Self::OllamaCloud => "ollama-cloud",
            Self::Gemini => "gemini",
            Self::OpenRouter => "openrouter",
            Self::LmStudio => "lmstudio",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Claude",
            Self::OpenAi => "OpenAI",
            Self::OpenCode => "OpenCode",
            Self::Ollama => "Ollama",
            Self::OllamaCloud => "Ollama Cloud",
            Self::Gemini => "Google Gemini",
            Self::OpenRouter => "OpenRouter",
            Self::LmStudio => "LM Studio",
            Self::Custom => "your AI server",
        }
    }

    /// The address requests start from. A custom server has none until the
    /// player enters it.
    pub fn base(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("https://api.anthropic.com/v1"),
            Self::OpenAi => Some("https://api.openai.com/v1"),
            Self::OpenCode => Some("https://opencode.ai/inference"),
            Self::Ollama => Some("http://localhost:11434/v1"),
            Self::OllamaCloud => Some("https://ollama.com"),
            Self::Gemini => Some("https://generativelanguage.googleapis.com/v1beta/openai"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Self::LmStudio => Some("http://localhost:1234/v1"),
            Self::Custom => None,
        }
    }

    /// Runs on this PC, so there's no key and no proxy.
    pub fn local(self) -> bool {
        matches!(self, Self::Ollama | Self::LmStudio)
    }

    pub fn requires_key(self) -> bool {
        !self.local() && self != Self::Custom
    }

    /// The format for a model the provider's own list didn't describe.
    pub fn wire_for(self, model: &str) -> Wire {
        match self {
            Self::Anthropic => Wire::Messages,
            Self::OpenAi => Wire::Responses,
            // https://opencode.ai/docs/console/api/inference
            Self::OpenCode if model.starts_with("claude-") => Wire::Messages,
            Self::OpenCode if model.starts_with("gpt-") => Wire::Responses,
            _ => Wire::ChatCompletions,
        }
    }

    /// Path of the chat endpoint below the base address.
    pub(crate) fn chat_path(self, wire: Wire) -> &'static str {
        match (self, wire) {
            (Self::OpenCode, Wire::Messages) => "anthropic/v1/messages",
            (Self::OpenCode, Wire::Responses) => "openai/v1/responses",
            (Self::OpenCode, Wire::ChatCompletions) => "openai/v1/chat/completions",
            (Self::OllamaCloud, _) => "v1/chat/completions",
            (_, Wire::Messages) => "messages",
            (_, Wire::Responses) => "responses",
            (_, Wire::ChatCompletions) => "chat/completions",
        }
    }

    /// Path of the model list below the base address.
    pub(crate) fn models_path(self) -> &'static str {
        match self {
            Self::OpenCode => "v1/models",
            Self::OllamaCloud => "api/tags",
            _ => "models",
        }
    }

    /// Checks a pasted key before it goes anywhere, so a key for one company
    /// is never sent to another.
    pub fn check_key(self, key: &str) -> Result<(), KeyProblem> {
        let key = key.trim();
        if key.starts_with("sk-ant-oat") {
            return Err(KeyProblem::Subscription);
        }
        if let Some(owner) = key_owner(key)
            && owner != self
            && self != Self::Custom
        {
            return Err(KeyProblem::Belongs(owner));
        }
        let usable = (8..=1024).contains(&key.len())
            && key.bytes().all(|byte| byte.is_ascii_graphic())
            && !key.contains("://");
        if !usable || (self == Self::Anthropic && !key.starts_with("sk-ant-")) {
            return Err(KeyProblem::Unusable);
        }
        Ok(())
    }
}

/// Providers whose keys start in a way no other provider's do.
fn key_owner(key: &str) -> Option<Preset> {
    [
        ("sk-ant-", Preset::Anthropic),
        ("sk-or-", Preset::OpenRouter),
        ("oc_sk_", Preset::OpenCode),
        ("AIza", Preset::Gemini),
    ]
    .into_iter()
    .find_map(|(prefix, owner)| key.starts_with(prefix).then_some(owner))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyProblem {
    /// A Claude subscription sign-in, which only Anthropic's own apps may use.
    Subscription,
    Belongs(Preset),
    Unusable,
}

impl KeyProblem {
    pub fn user_message(self, preset: Preset) -> String {
        match self {
            Self::Subscription => "That's a Claude subscription sign-in, not an API key. Create an API key in the Claude Console and paste that.".into(),
            Self::Belongs(owner) => format!("That looks like a key for {}. Switch to {} above, or paste a key for {}.", owner.label(), owner.label(), preset.label()),
            Self::Unusable => format!("That doesn't look like a key for {}. Copy the whole key and paste it again.", preset.label()),
        }
    }
}

/// Accepts HTTPS addresses, and plain HTTP only for this PC.
pub fn compatible_base(base: &str) -> Result<Url, AssistantError> {
    let url = Url::parse(base.trim()).map_err(|_| AssistantError::InvalidEndpoint)?;
    let host = url.host_str().unwrap_or_default();
    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if host.is_empty()
        || !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AssistantError::InvalidEndpoint);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_never_repeat() {
        for preset in Preset::ALL {
            let saved = serde_json::to_value(preset).unwrap();
            assert_eq!(saved, preset.id());
            assert_eq!(serde_json::from_value::<Preset>(saved).unwrap(), preset);
        }
        let mut ids = Preset::ALL.map(Preset::id).to_vec();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Preset::ALL.len());
    }

    #[test]
    fn built_in_addresses_pass_the_same_check_as_custom_ones() {
        for preset in Preset::ALL {
            if let Some(base) = preset.base() {
                assert!(compatible_base(base).is_ok(), "{}", preset.label());
                assert_eq!(base.starts_with("https://"), !preset.local(), "{}", preset.label());
            }
        }
    }

    #[test]
    fn a_key_for_one_company_is_never_sent_to_another() {
        let claude = "sk-ant-api03-fixture-key-0123456789";
        assert_eq!(Preset::Anthropic.check_key(claude), Ok(()));
        assert_eq!(Preset::OpenAi.check_key(claude), Err(KeyProblem::Belongs(Preset::Anthropic)));
        assert_eq!(Preset::Anthropic.check_key("sk-proj-fixture-key"), Err(KeyProblem::Unusable));
        assert_eq!(Preset::OpenAi.check_key("sk-proj-fixture-key"), Ok(()));
        assert_eq!(Preset::OpenAi.check_key("sk-or-v1-fixture-key"), Err(KeyProblem::Belongs(Preset::OpenRouter)));
        assert_eq!(Preset::OpenRouter.check_key("sk-or-v1-fixture-key"), Ok(()));
        assert_eq!(Preset::OpenAi.check_key("oc_sk_fixture_key"), Err(KeyProblem::Belongs(Preset::OpenCode)));
        assert_eq!(Preset::OpenCode.check_key("oc_sk_fixture_key"), Ok(()));
        // Someone's own gateway can take any key.
        assert_eq!(Preset::Custom.check_key(claude), Ok(()));
        assert!(
            KeyProblem::Belongs(Preset::OpenRouter)
                .user_message(Preset::OpenAi)
                .contains("Switch to OpenRouter")
        );
    }

    #[test]
    fn keys_that_cannot_work_are_caught_before_sending() {
        for preset in Preset::ALL {
            for bad in ["", "short", "has a space in it", "https://example.com/keys", "kéy-with-accents"] {
                assert_eq!(preset.check_key(bad), Err(KeyProblem::Unusable), "{} {bad}", preset.label());
            }
        }
        // Claude subscriptions belong to Anthropic's own apps.
        assert_eq!(
            Preset::Anthropic.check_key("sk-ant-oat01-fixture-0123456789"),
            Err(KeyProblem::Subscription)
        );
        assert_eq!(
            Preset::Custom.check_key("sk-ant-oat01-fixture-0123456789"),
            Err(KeyProblem::Subscription)
        );
    }

    #[test]
    fn custom_addresses_reject_embedded_secrets_and_plain_http_elsewhere() {
        for url in [
            "https://user:password@example.com/v1",
            "https://example.com/v1?key=secret",
            "https://example.com/v1#secret",
            "http://example.com/v1",
            "ftp://example.com/v1",
            "example.com/v1",
            "",
        ] {
            assert_eq!(compatible_base(url), Err(AssistantError::InvalidEndpoint), "{url}");
        }
        for url in ["https://example.com/v1", "http://[::1]:1234/v1", "http://127.0.0.1:8080/v1", "http://localhost:1234"] {
            assert!(compatible_base(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn a_typed_model_name_still_gets_a_format_that_works() {
        assert_eq!(Preset::OpenAi.wire_for("gpt-6.2-sol"), Wire::Responses);
        assert_eq!(Preset::Anthropic.wire_for("claude-opus-5-6"), Wire::Messages);
        assert_eq!(Preset::OpenCode.wire_for("claude-opus-5-6"), Wire::Messages);
        assert_eq!(Preset::OpenCode.wire_for("gpt-6.2-sol"), Wire::Responses);
        assert_eq!(Preset::OpenCode.wire_for("glm-5.3"), Wire::ChatCompletions);
        assert_eq!(Preset::Ollama.wire_for("gpt-oss:20b"), Wire::ChatCompletions);
    }
}
