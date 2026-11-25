//! Errors from the Anthropic API. [`AssistantError::user_message`] is the only
//! text that should be shown in the app. It never includes response bodies.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantError {
    Unauthorized,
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
        match self {
            Self::Unauthorized => {
                "Your Anthropic API key was rejected. Check it in Settings.".into()
            }
            Self::RateLimited { .. } => {
                "Anthropic is limiting requests right now. Wait a moment and try again.".into()
            }
            Self::Overloaded => {
                "Anthropic is having trouble right now. Try again in a little while.".into()
            }
            Self::Network => "Can't reach Anthropic. Check your internet connection.".into(),
            Self::Incomplete => "Claude's response ended before it was complete. Try again.".into(),
            Self::Rejected { .. } => "Something went wrong while asking Claude. Try again.".into(),
        }
    }
}

impl fmt::Display for AssistantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for AssistantError {}
