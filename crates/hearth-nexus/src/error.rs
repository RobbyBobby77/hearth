use serde::Deserialize;

/// Failures from the Nexus API, nxm links, SSO, or protocol registration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NexusError {
    /// HTTP 401. The API key was missing or rejected.
    #[error("nexus api key was rejected")]
    Unauthorized,
    /// HTTP 403 on an endpoint other than a keyless download-link request.
    #[error("nexus api refused the request{}", Self::suffix(.0))]
    Forbidden(String),
    /// HTTP 403 on `download_link` when no nxm key was supplied.
    ///
    /// Free accounts can only download through an `nxm://` link that carries
    /// `key` and `expires`. Premium accounts can request links directly.
    #[error(
        "a Nexus Mods premium membership is required to request download links without an nxm key"
    )]
    PremiumRequired,
    /// HTTP 404.
    #[error("not found{}", Self::suffix(.0))]
    NotFound(String),
    /// HTTP 429, or a request Hearth held back because the account's
    /// allowance is spent. `retry_at` is the Unix time requests can start
    /// again, when known. A background copy of the client also gets this,
    /// with no `retry_at`, when it would dig into the reserve.
    #[error("nexus rate limit reached")]
    RateLimited { retry_at: Option<u64> },
    /// Any other non-success HTTP status.
    #[error("nexus api returned {status}{}", Self::suffix(.message))]
    Status { status: u16, message: String },
    /// DNS, TLS, timeout, or a dropped connection.
    #[error("network error talking to Nexus Mods: {0}")]
    Network(String),
    /// The response body was not the JSON shape this client understands.
    #[error("could not decode nexus response: {0}")]
    Decode(String),
    /// GraphQL answered HTTP 200 with an `errors` array and no usable data.
    ///
    /// Messages that say the record was not found, or that the key may not see
    /// it, are [`NexusError::NotFound`] and [`NexusError::Forbidden`] instead.
    #[error("nexus graphql error: {}", join_graphql(.messages))]
    Graphql { messages: Vec<String> },
    /// Caller input that never left the machine (empty id, bad header).
    #[error("invalid request: {0}")]
    Invalid(String),
    /// The string is not an `nxm://` mod-file link.
    #[error("invalid nxm url: {0}")]
    InvalidNxm(String),
    /// Recognized `nxm://` form this crate does not act on (collections, oauth, premium).
    #[error("unsupported nxm link: {0}")]
    Unsupported(String),
    /// Websocket sign-in failed or was closed before an API key arrived.
    #[error("nexus sign-in failed: {0}")]
    Sso(String),
    /// The OAuth refresh token was rejected. The app should sign the user out
    /// and ask them to log in again.
    #[error("nexus sign-in expired")]
    SessionExpired,
    /// The user signed out while this request or refresh was under way.
    /// Unlike [`NexusError::SessionExpired`], nothing should ask them to log in.
    #[error("signed out of nexus mods")]
    SignedOut,
    /// The user cancelled the browser login, or the waiting task was dropped.
    #[error("nexus login was cancelled")]
    LoginCancelled,
    /// The browser did not return to the loopback listener in time.
    #[error("nexus login timed out")]
    LoginTimeout,
    /// `127.0.0.1` callback port is already taken.
    #[error("nexus login callback port is in use")]
    CallbackBusy,
    /// Browser login failed before a usable token existed.
    #[error("nexus login failed: {0}")]
    OAuth(String),
    /// Writing `HKCU\\Software\\Classes\\nxm` failed, or the OS is not Windows.
    #[error("could not register the nxm protocol handler: {0}")]
    Registry(String),
}

impl NexusError {
    fn suffix(detail: &str) -> String {
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    }
}

impl From<NexusError> for hearth_core::Error {
    fn from(err: NexusError) -> Self {
        hearth_core::Error::Other(err.to_string())
    }
}

#[derive(Debug, Deserialize)]
struct ApiBody {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

pub(crate) fn join_graphql(messages: &[String]) -> String {
    messages.join("; ")
}

pub(crate) fn message_from_body(body: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<ApiBody>(body) {
        if let Some(message) = parsed.message.filter(|m| !m.is_empty()) {
            return message;
        }
        if let Some(message) = parsed.error.filter(|m| !m.is_empty()) {
            return message;
        }
    }
    let trimmed = body.trim();
    if trimmed.chars().count() > 300 {
        let end = trimmed
            .char_indices()
            .nth(300)
            .map(|(i, _)| i)
            .unwrap_or(trimmed.len());
        format!("{}…", &trimmed[..end])
    } else {
        trimmed.to_string()
    }
}
