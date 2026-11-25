//! Errors from assistant providers. [`AssistantError::user_message`] is the only
//! text that should be shown in the app. It never includes response bodies.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantError {
    Unauthorized,
    ToolsUnsupported,
    InvalidEndpoint,
    /// How long the last `retry-after` asked us to wait, in seconds.
    RateLimited {
        retry_after_secs: u64,
    },
    Overloaded,
    Network,
    Incomplete,
    /// The server rejected the request. The status is for logs, not the UI.
    Rejected {
        status: u16,
    },
}

impl AssistantError {
    pub fn user_message(&self) -> String {
        self.user_message_for("Anthropic", "Claude")
    }

    pub fn user_message_for(&self, provider: &str, assistant: &str) -> String {
        match self {
            Self::ToolsUnsupported => "This model can't use Hearth's tools, pick another".into(),
            Self::InvalidEndpoint => "Enter an HTTPS base URL or an HTTP loopback URL without credentials, a query, or a fragment.".into(),
            Self::Unauthorized => format!("Your {provider} API key was rejected. Check it in Settings."),
            Self::RateLimited { .. } => format!("{provider} is limiting requests right now. Wait a moment and try again."),
            Self::Overloaded => format!("{provider} is having trouble right now. Try again in a little while."),
            Self::Network if provider == "Anthropic" => "Can't reach Anthropic. Check your internet connection.".into(),
            Self::Network => format!("Can't reach {provider}. Check your connection and provider settings."),
            Self::Incomplete => format!("{assistant}'s response ended before it was complete. Try again."),
            Self::Rejected { .. } => format!("Something went wrong while asking {assistant}. Try again."),
        }
    }
}

impl fmt::Display for AssistantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for AssistantError {}
