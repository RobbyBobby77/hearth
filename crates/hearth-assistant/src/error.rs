//! Errors from assistant providers. [`AssistantError::user_message`] is the
//! only text meant for the app. It never repeats what a provider sent back,
//! because that can hold parts of the key or the chat.

use crate::Preset;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AssistantError {
    #[error("the API key was rejected")]
    Unauthorized,
    #[error("the account has no credit left")]
    NoCredit,
    #[error("the API key isn't allowed to use this")]
    NoAccess,
    #[error("the API key isn't tied to a workspace")]
    KeyNeedsWorkspace,
    #[error("the model wasn't found")]
    ModelNotFound,
    #[error("the model can't use tools")]
    ToolsUnsupported,
    #[error("the chat is too long for the model")]
    TooLong,
    #[error("the model needs more memory than this PC has")]
    NotEnoughMemory,
    #[error("the server address can't be used")]
    InvalidEndpoint,
    #[error("too many requests")]
    RateLimited {
        /// How long the provider asked us to wait. `None` when it didn't say,
        /// which usually means a spending limit rather than a busy moment.
        retry_after_secs: Option<u64>,
    },
    #[error("the provider is having trouble")]
    Overloaded,
    #[error("the provider can't be reached")]
    Network,
    #[error("the answer ended early")]
    Incomplete,
    #[error("the request was rejected with status {status}")]
    Rejected { status: u16 },
}

impl AssistantError {
    /// What to tell the player, and what they can do about it.
    pub fn user_message(&self, preset: Preset) -> String {
        let name = preset.label();
        match self {
            Self::Unauthorized if preset.local() => {
                format!("{name} refused the request. Check that it's set to accept requests without a key.")
            }
            Self::Unauthorized => format!("{} didn't accept your API key. Check it in Ask Firefellow's settings.", capitalized(name)),
            Self::NoCredit => format!("Your {name} account is out of credit. Add credit on its billing page, then try again."),
            Self::NoAccess => format!("Your {name} key isn't allowed to use this model. Pick another model in Ask Firefellow's settings."),
            Self::KeyNeedsWorkspace => {
                format!("This {name} key isn't tied to one workspace, so Firefellow can't use it. Create a new key, choose a workspace for it, and paste that one.")
            }
            Self::ModelNotFound if preset == Preset::Ollama => {
                "Ollama doesn't have that model. Pick another one in Ask Firefellow's settings, or download it in Ollama first.".into()
            }
            Self::ModelNotFound => format!("{} doesn't offer that model. Pick another one in Ask Firefellow's settings.", capitalized(name)),
            Self::ToolsUnsupported => "This model can't use Firefellow's tools. Pick another one in Ask Firefellow's settings.".into(),
            Self::TooLong if preset.local() => {
                format!("This chat no longer fits the model. Start a new chat, or raise the context length in {name}. 32K works well.")
            }
            Self::TooLong => "This chat is too long for the model. Start a new chat.".into(),
            Self::NotEnoughMemory => "This model needs more memory than your PC has free. Pick a smaller one in Ask Firefellow's settings.".into(),
            Self::InvalidEndpoint => {
                "That address doesn't work. Enter the server's base URL, such as https://example.com/v1 or http://localhost:8080/v1. Plain http only works for this PC.".into()
            }
            Self::RateLimited { retry_after_secs: None } => {
                format!("{} is limiting your requests. Wait a moment, or check the usage limits on your account.", capitalized(name))
            }
            Self::RateLimited { .. } => format!("{} is limiting your requests right now. Wait a moment and try again.", capitalized(name)),
            Self::Overloaded => format!("{} is having trouble right now. Try again in a little while.", capitalized(name)),
            Self::Network if preset.local() => format!("Firefellow can't reach {name}. Make sure it's running on this PC, then try again."),
            Self::Network => format!("Firefellow can't reach {name}. Check your internet connection and try again."),
            Self::Incomplete => "The answer stopped before it was finished. Try again.".into(),
            Self::Rejected { .. } => format!("{} couldn't answer that. Try again, or start a new chat.", capitalized(name)),
        }
    }
}

/// "your AI server" starts sentences as "Your AI server".
fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// Turns a failed response into an error. `body` is only read, never kept.
pub(crate) fn classify(status: u16, retry_after_secs: Option<u64>, body: &str) -> AssistantError {
    let details = Details::read(body);
    if status == 402 || details.out_of_credit() {
        return AssistantError::NoCredit;
    }
    if details.out_of_memory() {
        return AssistantError::NotEnoughMemory;
    }
    match status {
        400 | 401 | 403 if details.lacks_workspace() => AssistantError::KeyNeedsWorkspace,
        401 => AssistantError::Unauthorized,
        // Google answers a bad key with 400.
        400 | 403 if details.bad_key() => AssistantError::Unauthorized,
        403 => AssistantError::NoAccess,
        413 => AssistantError::TooLong,
        429 => AssistantError::RateLimited { retry_after_secs },
        400 | 404 | 422 if details.lacks_tools() => AssistantError::ToolsUnsupported,
        400 | 422 if details.too_long() => AssistantError::TooLong,
        404 => AssistantError::ModelNotFound,
        400 | 422 if details.unknown_model() => AssistantError::ModelNotFound,
        500..=599 => AssistantError::Overloaded,
        status => AssistantError::Rejected { status },
    }
}

/// The same check for an error that arrives inside a stream that started well.
pub(crate) fn classify_event(error: &Value) -> AssistantError {
    let code = error["code"].as_str().or_else(|| error["type"].as_str()).unwrap_or_default();
    let status = match code {
        "authentication_error" | "invalid_api_key" => 401,
        "permission_error" => 403,
        "rate_limit_error" | "rate_limit_exceeded" => 429,
        "api_error" | "overloaded_error" | "server_error" | "timeout_error" => 503,
        _ => error["code"]
            .as_u64()
            .and_then(|code| u16::try_from(code).ok())
            .unwrap_or(400),
    };
    classify(status, None, &serde_json::json!({ "error": error }).to_string())
}

/// The lowercase code and message from whichever error shape the provider uses.
struct Details {
    code: String,
    message: String,
}

impl Details {
    fn read(body: &str) -> Self {
        let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        // Google wraps the error in a list.
        let value = value.get(0).unwrap_or(&value);
        let error = value.get("error").unwrap_or(value);
        let text = |value: &Value| value.as_str().unwrap_or_default().to_lowercase();
        Self {
            code: format!("{} {}", text(&error["code"]), text(&error["type"])),
            message: match error {
                Value::String(message) => message.to_lowercase(),
                Value::Object(_) => text(&error["message"]),
                _ => body.to_lowercase(),
            },
        }
    }

    fn says(&self, phrases: &[&str]) -> bool {
        phrases.iter().any(|phrase| self.message.contains(phrase))
    }

    fn bad_key(&self) -> bool {
        self.says(&["api key not valid", "pass a valid api key", "invalid api key", "incorrect api key"])
    }

    /// Claude keys can cover a whole organization. Those need a header that
    /// names a workspace, which Hearth has no way to know.
    fn lacks_workspace(&self) -> bool {
        self.says(&["not scoped to a workspace"])
    }

    fn out_of_credit(&self) -> bool {
        ["insufficient_quota", "billing_error", "insufficient_balance", "insufficient_credits"]
            .iter()
            .any(|code| self.code.contains(code))
            || self.says(&["credit balance is too low", "insufficient credits", "insufficient balance"])
    }

    fn out_of_memory(&self) -> bool {
        self.says(&["requires more system memory", "more memory than is available"])
    }

    fn lacks_tools(&self) -> bool {
        (self.says(&["tools", "tool use", "tool calling", "function calling", "function_calling"])
            && self.says(&["not support", "unsupported", "not available", "not enabled", "not compatible", "not allowed"]))
            || self.says(&["no endpoints found that support the requested parameters"])
    }

    fn too_long(&self) -> bool {
        self.code.contains("context_length_exceeded")
            || self.says(&[
                "prompt is too long",
                "maximum context length",
                "context window",
                "context length",
                "context size",
                "too many tokens",
            ])
    }

    fn unknown_model(&self) -> bool {
        self.code.contains("model_not_found")
            || (self.says(&["model"]) && self.says(&["not found", "does not exist", "not a valid model", "unknown model", "invalid model"]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(message: &str) -> String {
        json!({ "error": { "message": message } }).to_string()
    }

    #[test]
    fn statuses_become_the_problem_a_player_can_fix() {
        let cases = [
            (401, body("invalid x-api-key"), AssistantError::Unauthorized),
            (400, json!([{ "error": { "code": 400, "message": "API key not valid. Please pass a valid API key." } }]).to_string(), AssistantError::Unauthorized),
            (400, json!({ "error": { "code": 400, "message": "Please pass a valid API key", "status": "INVALID_ARGUMENT" } }).to_string(), AssistantError::Unauthorized),
            (400, body("This API key is not scoped to a workspace, so this request must include the anthropic-workspace-id header."), AssistantError::KeyNeedsWorkspace),
            (402, String::new(), AssistantError::NoCredit),
            (400, body("Your credit balance is too low to access the API."), AssistantError::NoCredit),
            (429, json!({ "error": { "code": "insufficient_quota", "message": "Quota." } }).to_string(), AssistantError::NoCredit),
            (403, body("free models are only available from within OpenCode"), AssistantError::NoAccess),
            (404, body("model \"missing\" not found, try pulling it first"), AssistantError::ModelNotFound),
            (400, json!({ "error": { "code": "model_not_found", "message": "Gone." } }).to_string(), AssistantError::ModelNotFound),
            (400, body("registry.example/tiny does not support tools"), AssistantError::ToolsUnsupported),
            (404, body("No endpoints found that support tool use, tools not available"), AssistantError::ToolsUnsupported),
            (400, json!({ "error": { "code": "context_length_exceeded", "message": "Long." } }).to_string(), AssistantError::TooLong),
            (400, body("prompt is too long: 210000 tokens > 200000 maximum"), AssistantError::TooLong),
            (413, String::new(), AssistantError::TooLong),
            (500, body("model requires more system memory (21.0 GiB) than is available"), AssistantError::NotEnoughMemory),
            (500, String::new(), AssistantError::Overloaded),
            (529, body("Overloaded"), AssistantError::Overloaded),
            (400, body("messages.2: unexpected value"), AssistantError::Rejected { status: 400 }),
            (418, "<html>teapot</html>".into(), AssistantError::Rejected { status: 418 }),
        ];
        for (status, body, expected) in cases {
            assert_eq!(classify(status, None, &body), expected, "{status} {body}");
        }
        assert_eq!(
            classify(429, Some(4), &body("slow down")),
            AssistantError::RateLimited { retry_after_secs: Some(4) }
        );
        // Ollama and a few gateways send the error as plain text.
        assert_eq!(
            classify(400, None, &json!({ "error": "tiny does not support tools" }).to_string()),
            AssistantError::ToolsUnsupported
        );
    }

    #[test]
    fn stream_errors_use_the_same_rules() {
        for (error, expected) in [
            (json!({ "type": "overloaded_error", "message": "Overloaded" }), AssistantError::Overloaded),
            (json!({ "type": "authentication_error" }), AssistantError::Unauthorized),
            (json!({ "code": "rate_limit_exceeded" }), AssistantError::RateLimited { retry_after_secs: None }),
            (json!({ "code": 502, "message": "Provider error" }), AssistantError::Overloaded),
            (json!({ "code": "server_error" }), AssistantError::Overloaded),
            (json!({ "code": "context_length_exceeded" }), AssistantError::TooLong),
            (json!({ "message": "odd" }), AssistantError::Rejected { status: 400 }),
        ] {
            assert_eq!(classify_event(&error), expected, "{error}");
        }
    }

    #[test]
    fn messages_are_plain_and_never_repeat_the_provider() {
        let errors = [
            AssistantError::Unauthorized,
            AssistantError::NoCredit,
            AssistantError::NoAccess,
            AssistantError::KeyNeedsWorkspace,
            AssistantError::ModelNotFound,
            AssistantError::ToolsUnsupported,
            AssistantError::TooLong,
            AssistantError::NotEnoughMemory,
            AssistantError::InvalidEndpoint,
            AssistantError::RateLimited { retry_after_secs: None },
            AssistantError::RateLimited { retry_after_secs: Some(3) },
            AssistantError::Overloaded,
            AssistantError::Network,
            AssistantError::Incomplete,
            AssistantError::Rejected { status: 418 },
        ];
        for preset in Preset::ALL {
            for error in &errors {
                let message = error.user_message(preset);
                assert!(message.ends_with('.'), "{message}");
                assert!(message.starts_with(|first: char| first.is_uppercase()), "{message}");
                assert!(!message.contains("418"), "{message}");
            }
        }
        assert_eq!(
            AssistantError::Network.user_message(Preset::Ollama),
            "Firefellow can't reach Ollama. Make sure it's running on this PC, then try again."
        );
        assert!(AssistantError::Overloaded.user_message(Preset::Custom).starts_with("Your AI server"));
    }
}
