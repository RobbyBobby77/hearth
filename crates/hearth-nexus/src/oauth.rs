//! Nexus Mods OAuth 2.0 authorization-code login with PKCE (S256).
//!
//! Prior art, not copied wholesale:
//! - Amethyst Mod Manager (GPL-3.0), `src/Nexus/nexus_oauth.py`: PKCE, a
//!   loopback callback, the token and revocation endpoints, and refreshing
//!   before the access token expires. Hearth does not use Amethyst's client
//!   id, client secret, or port 7890.
//! - OpenID discovery, <https://users.nexusmods.com/.well-known/openid-configuration>:
//!   `authorization_endpoint`, `token_endpoint`, `revocation_endpoint`,
//!   `code_challenge_methods_supported` includes `S256`, and
//!   `scopes_supported` includes `openid` and `public`.
//! - <https://modding.wiki/en/api/oauth2-guide>: a public client sends PKCE
//!   instead of a client secret, the redirect is a fixed loopback URI such as
//!   `http://127.0.0.1:8089/callback`, and both the v1 and v2 APIs take
//!   `Authorization: Bearer` (personal API keys still use `apikey`).
//!
//! Nexus matches the registered redirect URI exactly, including the port, so
//! the listener uses [`REDIRECT_PORT`] rather than an ephemeral port. RFC 8252
//! would allow any loopback port; the published guide and Amethyst both pin one.

use crate::error::NexusError;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Issuer from the OpenID discovery document.
pub const ISSUER: &str = "https://users.nexusmods.com";

/// Fixed loopback port in the redirect URI sent to Nexus for registration.
pub const REDIRECT_PORT: u16 = 47391;

/// Path of the loopback callback. The listener ignores every other path.
pub const REDIRECT_PATH: &str = "/callback";

/// Exact redirect URI to register with Nexus Mods.
pub const REDIRECT_URI: &str = "http://127.0.0.1:47391/callback";

/// `openid` for the identity claims in the discovery document, `public` for
/// API access. Specialized scopes such as `mod_file:quarantine` are not
/// requested. `profile` is not in `scopes_supported`.
pub const SCOPES: &str = "openid public";

/// How long the browser login waits for the redirect.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Refresh when the access token has this many seconds or fewer left.
pub(crate) const REFRESH_WITHIN_SECS: i64 = 300;

const SUCCESS_HTML: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Firefellow</title></head>\
<body style=\"margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#1c1410;color:#f4efe8;font-family:Segoe UI,sans-serif;text-align:center\">\
<main><h1 style=\"font-size:22px;font-weight:600;margin:0 0 8px\">Signed in</h1>\
<p style=\"margin:0;color:#c8b8a4\">You can close this tab and return to Firefellow.</p></main></body></html>";

const FAILURE_HTML: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Firefellow</title></head>\
<body style=\"margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#1c1410;color:#f4efe8;font-family:Segoe UI,sans-serif;text-align:center\">\
<main><h1 style=\"font-size:22px;font-weight:600;margin:0 0 8px\">Sign-in didn't finish</h1>\
<p style=\"margin:0;color:#c8b8a4\">You can close this tab and return to Firefellow.</p></main></body></html>";

/// Access and refresh tokens. Debug output never includes the token strings.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds when the access token expires.
    pub expires_at: i64,
}

impl std::fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Browser login that another task can cancel.
pub struct LoginInProgress {
    pub authorize_url: String,
    cancel: tokio::sync::watch::Sender<bool>,
}

impl LoginInProgress {
    pub fn authorize_url(&self) -> &str {
        &self.authorize_url
    }

    /// Stops the listener. The waiting task returns [`NexusError::LoginCancelled`].
    pub fn cancel(&self) {
        let _ = self.cancel.send(true);
    }
}

/// Future from [`begin`] that resolves with tokens, or a login error.
pub struct LoginWait {
    inner: Pin<Box<dyn Future<Output = Result<OAuthTokens, NexusError>> + Send>>,
}

impl Future for LoginWait {
    type Output = Result<OAuthTokens, NexusError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().inner.as_mut().poll(cx)
    }
}

pub struct LoginParams {
    pub client_id: String,
    pub issuer: String,
    pub port: u16,
    pub timeout: Duration,
}

/// Client id compiled in with `HEARTH_NEXUS_CLIENT_ID`, if Nexus has issued one.
///
/// Debug builds also honor the `HEARTH_NEXUS_CLIENT_ID` environment variable so
/// tests can turn the feature on without another app's id. Release builds
/// ignore that variable.
pub fn configured_client_id() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Some(value) = nonempty_env("HEARTH_NEXUS_CLIENT_ID") {
        return Some(value);
    }
    option_env!("HEARTH_NEXUS_CLIENT_ID")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// `https://users.nexusmods.com`, or `HEARTH_NEXUS_OAUTH_ISSUER` in debug builds.
pub fn configured_issuer() -> String {
    #[cfg(debug_assertions)]
    if let Some(value) = nonempty_env("HEARTH_NEXUS_OAUTH_ISSUER") {
        return value.trim_end_matches('/').to_owned();
    }
    ISSUER.to_owned()
}

/// Debug builds skip the system browser when `HEARTH_NEXUS_OAUTH_NO_BROWSER=1`.
pub fn open_browser() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("HEARTH_NEXUS_OAUTH_NO_BROWSER")
            .ok()
            .as_deref()
            != Some("1")
    }
    #[cfg(not(debug_assertions))]
    {
        true
    }
}

#[cfg(debug_assertions)]
fn nonempty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// S256 challenge from RFC 7636: BASE64URL(SHA256(verifier)) without padding.
pub(crate) fn code_challenge_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64url(&digest)
}

fn code_verifier() -> Result<String, NexusError> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| NexusError::OAuth("the system random source failed".into()))?;
    Ok(base64url(&bytes))
}

fn random_state() -> Result<String, NexusError> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| NexusError::OAuth("the system random source failed".into()))?;
    Ok(base64url(&bytes))
}

fn base64url(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        let chunk =
            ((data[index] as u32) << 16) | ((data[index + 1] as u32) << 8) | data[index + 2] as u32;
        out.push(TABLE[((chunk >> 18) & 63) as usize] as char);
        out.push(TABLE[((chunk >> 12) & 63) as usize] as char);
        out.push(TABLE[((chunk >> 6) & 63) as usize] as char);
        out.push(TABLE[(chunk & 63) as usize] as char);
        index += 3;
    }
    if index < data.len() {
        let first = data[index] as u32;
        let second = if index + 1 < data.len() {
            data[index + 1] as u32
        } else {
            0
        };
        let chunk = (first << 16) | (second << 8);
        out.push(TABLE[((chunk >> 18) & 63) as usize] as char);
        out.push(TABLE[((chunk >> 12) & 63) as usize] as char);
        if index + 1 < data.len() {
            out.push(TABLE[((chunk >> 6) & 63) as usize] as char);
        }
    }
    out
}

pub fn authorization_url(
    issuer: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    let pairs = [
        ("client_id", client_id),
        ("response_type", "code"),
        ("redirect_uri", redirect_uri),
        ("scope", SCOPES),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
    ]
    .into_iter()
    .map(|(key, value)| format!("{key}={}", urlencoding::encode(value)))
    .collect::<Vec<_>>()
    .join("&");
    format!("{}/oauth/authorize?{pairs}", issuer.trim_end_matches('/'))
}

pub fn token_url(issuer: &str) -> String {
    format!("{}/oauth/token", issuer.trim_end_matches('/'))
}

pub fn revoke_url(issuer: &str) -> String {
    format!("{}/oauth/revoke", issuer.trim_end_matches('/'))
}

/// Bind the loopback listener, build the authorize URL, and wait in [`LoginWait`].
pub async fn begin(params: LoginParams) -> Result<(LoginInProgress, LoginWait), NexusError> {
    if params.client_id.trim().is_empty() {
        return Err(NexusError::OAuth("client id is empty".into()));
    }
    let verifier = code_verifier()?;
    let state = random_state()?;
    let challenge = code_challenge_s256(&verifier);
    let listener = bind_loopback(params.port).await?;
    let bound = listener
        .local_addr()
        .map_err(|err| NexusError::OAuth(format!("callback socket has no address: {err}")))?;
    if !bound.ip().is_loopback() {
        return Err(NexusError::OAuth(
            "callback listener is not bound to loopback".into(),
        ));
    }
    let redirect_uri = format!("http://127.0.0.1:{}{REDIRECT_PATH}", bound.port());
    let authorize_url = authorization_url(
        &params.issuer,
        params.client_id.trim(),
        &redirect_uri,
        &state,
        &challenge,
    );
    let http = token_client()?;
    let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
    let issuer = params.issuer.trim_end_matches('/').to_owned();
    let client_id = params.client_id.trim().to_owned();
    let timeout = params.timeout;
    let wait = LoginWait {
        inner: Box::pin(async move {
            let code = serve_callback(listener, state, timeout, cancel_rx).await?;
            exchange_code(&http, &issuer, &client_id, &redirect_uri, &code, &verifier).await
        }),
    };
    Ok((
        LoginInProgress {
            authorize_url,
            cancel,
        },
        wait,
    ))
}

pub async fn exchange_code(
    http: &reqwest::Client,
    issuer: &str,
    client_id: &str,
    redirect_uri: &str,
    code: &str,
    verifier: &str,
) -> Result<OAuthTokens, NexusError> {
    tracing::debug!("exchanging nexus oauth code");
    let (status, body) = post_form(
        http,
        &token_url(issuer),
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id),
            ("code_verifier", verifier),
            ("scope", SCOPES),
        ],
    )
    .await?;
    parse_token(status, &body, false, None)
}

pub async fn refresh_tokens(
    http: &reqwest::Client,
    issuer: &str,
    client_id: &str,
    current: &OAuthTokens,
) -> Result<OAuthTokens, NexusError> {
    tracing::debug!("refreshing nexus oauth token");
    let (status, body) = post_form(
        http,
        &token_url(issuer),
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", current.refresh_token.as_str()),
            ("client_id", client_id),
        ],
    )
    .await?;
    parse_token(status, &body, true, Some(current.refresh_token.as_str()))
}

pub async fn revoke_token(
    http: &reqwest::Client,
    issuer: &str,
    client_id: &str,
    token: &str,
    hint: &str,
) -> Result<(), NexusError> {
    tracing::debug!("revoking nexus oauth token");
    let (status, _) = post_form(
        http,
        &revoke_url(issuer),
        &[
            ("token", token),
            ("token_type_hint", hint),
            ("client_id", client_id),
        ],
    )
    .await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(NexusError::OAuth(format!(
            "revocation returned {}",
            status.as_u16()
        )))
    }
}

pub(crate) fn token_client() -> Result<reqwest::Client, NexusError> {
    reqwest::Client::builder()
        .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| NexusError::Network(err.to_string()))
}

async fn post_form(
    http: &reqwest::Client,
    url: &str,
    fields: &[(&str, &str)],
) -> Result<(reqwest::StatusCode, String), NexusError> {
    let response = http
        .post(url)
        .form(fields)
        .send()
        .await
        .map_err(|err| NexusError::Network(err.to_string()))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| NexusError::Network(err.to_string()))?;
    Ok((status, body))
}

#[derive(serde::Deserialize)]
struct TokenBody {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
}

fn parse_token(
    status: reqwest::StatusCode,
    body: &str,
    refresh: bool,
    previous_refresh: Option<&str>,
) -> Result<OAuthTokens, NexusError> {
    if !status.is_success() {
        if refresh && matches!(status.as_u16(), 400 | 401 | 403) {
            return Err(NexusError::SessionExpired);
        }
        return Err(NexusError::OAuth(format!(
            "token request failed ({})",
            status.as_u16()
        )));
    }
    let parsed: TokenBody = serde_json::from_str(body)
        .map_err(|_| NexusError::OAuth("token response was not understood".into()))?;
    if parsed
        .error
        .as_deref()
        .is_some_and(|error| !error.is_empty())
        && parsed.access_token.is_none()
    {
        if refresh {
            return Err(NexusError::SessionExpired);
        }
        return Err(NexusError::OAuth("token request was rejected".into()));
    }
    let access_token = parsed
        .access_token
        .filter(|token| !token.is_empty())
        .ok_or_else(|| NexusError::OAuth("token response had no access token".into()))?;
    let refresh_token = parsed
        .refresh_token
        .filter(|token| !token.is_empty())
        .or_else(|| previous_refresh.map(str::to_owned))
        .ok_or_else(|| NexusError::OAuth("token response had no refresh token".into()))?;
    let expires_in = expires_in_secs(parsed.expires_in);
    Ok(OAuthTokens {
        access_token,
        refresh_token,
        expires_at: unix_now().saturating_add(expires_in),
    })
}

fn expires_in_secs(value: Option<serde_json::Value>) -> i64 {
    let Some(value) = value else {
        return 3600;
    };
    let seconds = match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|value| i64::try_from(value).ok()))
            .unwrap_or(3600),
        serde_json::Value::String(text) => text.parse().unwrap_or(3600),
        _ => 3600,
    };
    seconds.max(0)
}

async fn bind_loopback(port: u16) -> Result<TcpListener, NexusError> {
    TcpListener::bind(("127.0.0.1", port)).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::AddrInUse {
            NexusError::CallbackBusy
        } else {
            NexusError::OAuth(format!("could not listen on 127.0.0.1:{port}: {err}"))
        }
    })
}

async fn serve_callback(
    listener: TcpListener,
    expected_state: String,
    timeout: Duration,
    mut cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<String, NexusError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if *cancel.borrow() {
            return Err(NexusError::LoginCancelled);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(NexusError::LoginTimeout);
        }
        tokio::select! {
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    return Err(NexusError::LoginCancelled);
                }
            }
            incoming = listener.accept() => {
                let Ok((mut stream, peer)) = incoming else {
                    continue;
                };
                if !peer_is_loopback(peer) {
                    continue;
                }
                match handle_callback(&mut stream, &expected_state).await {
                    Hit::Continue => {}
                    Hit::Code(code) => return Ok(code),
                    Hit::Denied => {
                        return Err(NexusError::OAuth(
                            "Nexus Mods did not approve the sign-in".into(),
                        ));
                    }
                }
            }
            _ = tokio::time::sleep(left) => {
                return Err(NexusError::LoginTimeout);
            }
        }
    }
}

fn peer_is_loopback(peer: SocketAddr) -> bool {
    peer.ip().is_loopback()
}

enum Hit {
    Continue,
    Code(String),
    Denied,
}

async fn handle_callback(stream: &mut TcpStream, expected_state: &str) -> Hit {
    let Ok(bytes) = read_headers(stream).await else {
        return Hit::Continue;
    };
    let text = String::from_utf8_lossy(&bytes);
    let Some(target) = request_target(&text) else {
        let _ = write_html(stream, 405, FAILURE_HTML).await;
        return Hit::Continue;
    };
    let (path, query) = split_target(target);
    if path != REDIRECT_PATH {
        let _ = write_html(stream, 404, FAILURE_HTML).await;
        return Hit::Continue;
    }
    let params = query_map(query);
    let state = params.get("state").map(String::as_str).unwrap_or("");
    if state.is_empty() || !secrets_eq(state, expected_state) {
        let _ = write_html(stream, 400, FAILURE_HTML).await;
        return Hit::Continue;
    }
    if params.get("error").is_some_and(|value| !value.is_empty()) {
        let _ = write_html(stream, 200, FAILURE_HTML).await;
        return Hit::Denied;
    }
    let Some(code) = params.get("code").filter(|code| !code.is_empty()) else {
        let _ = write_html(stream, 400, FAILURE_HTML).await;
        return Hit::Continue;
    };
    let _ = write_html(stream, 200, SUCCESS_HTML).await;
    tracing::debug!("nexus oauth callback accepted");
    Hit::Code(code.clone())
}

fn request_target(head: &str) -> Option<&str> {
    let line = head.lines().next()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    if !method.eq_ignore_ascii_case("GET") {
        return None;
    }
    Some(target)
}

fn split_target(target: &str) -> (&str, &str) {
    let path = if let Some((_, rest)) = target.split_once("://") {
        rest.find('/').map(|index| &rest[index..]).unwrap_or("/")
    } else {
        target
    };
    let path = path.split('#').next().unwrap_or(path);
    match path.split_once('?') {
        Some((path, query)) => (path, query),
        None => (path, ""),
    }
}

fn query_map(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let Ok(key) = urlencoding::decode(key) else {
            continue;
        };
        let Ok(value) = urlencoding::decode(value) else {
            continue;
        };
        map.insert(key.into_owned(), value.into_owned());
    }
    map
}

fn secrets_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

async fn read_headers(stream: &mut TcpStream) -> Result<Vec<u8>, ()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if buf.len() > 8192 {
            return Err(());
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(());
        }
        let read = tokio::time::timeout(left, stream.read(&mut chunk))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        if read == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
        if buf.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    if buf.is_empty() { Err(()) } else { Ok(buf) }
}

async fn write_html(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    #[test]
    fn pkce_s256_matches_rfc7636_appendix_b() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            code_challenge_s256(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn generated_verifier_is_32_bytes_and_url_safe() {
        let verifier = code_verifier().unwrap();
        assert!(
            (43..=128).contains(&verifier.len()),
            "32 raw bytes encode to 43 characters, got {}",
            verifier.len()
        );
        assert!(
            verifier
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        );
        assert!(!verifier.contains('='));
        assert_eq!(code_challenge_s256(&verifier).len(), 43);
    }

    #[test]
    fn registration_values_are_fixed() {
        assert_eq!(REDIRECT_PORT, 47391);
        assert_eq!(REDIRECT_URI, "http://127.0.0.1:47391/callback");
        assert_eq!(SCOPES, "openid public");
        let url = authorization_url(
            ISSUER,
            "hearth-app",
            REDIRECT_URI,
            "state-value",
            "challenge-value",
        );
        let params = query_of(&url);
        assert!(url.starts_with("https://users.nexusmods.com/oauth/authorize?"));
        assert_eq!(
            params.get("client_id").map(String::as_str),
            Some("hearth-app")
        );
        assert_eq!(
            params.get("response_type").map(String::as_str),
            Some("code")
        );
        assert_eq!(
            params.get("redirect_uri").map(String::as_str),
            Some(REDIRECT_URI)
        );
        assert_eq!(
            params.get("scope").map(String::as_str),
            Some("openid public")
        );
        assert_eq!(
            params.get("code_challenge").map(String::as_str),
            Some("challenge-value")
        );
        assert_eq!(
            params.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(params.get("state").map(String::as_str), Some("state-value"));
        assert!(!url.contains("client_secret"));
        assert!(!url.to_ascii_lowercase().contains("amethyst"));
        assert!(!url.contains("7890"));
    }

    #[tokio::test]
    async fn listener_binds_loopback_only() {
        let listener = bind_loopback(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_ne!(addr.port(), 0);
    }

    #[tokio::test]
    async fn callback_rejects_bad_and_missing_state_then_accepts_one() {
        let listener = bind_loopback(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected = "expected-state-value-0123456789abcdef";
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let serve = tokio::spawn(serve_callback(
            listener,
            expected.into(),
            Duration::from_secs(5),
            cancel_rx,
        ));
        let http = test_http();
        let bad = http
            .get(format!(
                "http://127.0.0.1:{port}/callback?code=nope&state=wrong-state"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 400);
        let missing = http
            .get(format!("http://127.0.0.1:{port}/callback?code=nope"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), 400);
        let reflected = http
            .get(format!(
                "http://127.0.0.1:{port}/callback?error=%3Cscript%3Ealert(1)%3C/script%3E&state=also-wrong"
            ))
            .send()
            .await
            .unwrap();
        let reflected_body = reflected.text().await.unwrap();
        assert!(!reflected_body.contains("<script>"));
        assert!(reflected_body.contains("You can close this tab and return to Firefellow."));
        let icon = http
            .get(format!("http://127.0.0.1:{port}/favicon.ico"))
            .send()
            .await
            .unwrap();
        assert_eq!(icon.status(), 404);
        let good = http
            .get(format!(
                "http://127.0.0.1:{port}/callback?code=good-code&state={expected}"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(good.status(), 200);
        let page = good.text().await.unwrap();
        assert!(page.contains("You can close this tab and return to Firefellow."));
        let code = serve.await.unwrap().unwrap();
        assert_eq!(code, "good-code");
        let again = http
            .get(format!(
                "http://127.0.0.1:{port}/callback?code=second&state={expected}"
            ))
            .send()
            .await;
        assert!(
            again.is_err(),
            "listener must shut down after one valid callback"
        );
        drop(cancel);
    }

    #[tokio::test]
    async fn callback_times_out_and_can_be_cancelled() {
        let listener = bind_loopback(0).await.unwrap();
        let (_cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let err = serve_callback(
            listener,
            "state".into(),
            Duration::from_millis(150),
            cancel_rx,
        )
        .await
        .unwrap_err();
        assert_eq!(err, NexusError::LoginTimeout);

        let listener = bind_loopback(0).await.unwrap();
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let serve = tokio::spawn(serve_callback(
            listener,
            "state".into(),
            Duration::from_secs(30),
            cancel_rx,
        ));
        cancel.send(true).unwrap();
        let err = serve.await.unwrap().unwrap_err();
        assert_eq!(err, NexusError::LoginCancelled);
    }

    #[tokio::test]
    async fn wiremock_flow_exchanges_refreshes_revokes_and_prompts_on_refresh_failure() {
        let issuer = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(TokenSwitch)
            .mount(&issuer)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/revoke"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&issuer)
            .await;

        let (login, wait) = begin(LoginParams {
            client_id: "hearth-test".into(),
            issuer: issuer.uri(),
            port: 0,
            timeout: Duration::from_secs(5),
        })
        .await
        .unwrap();
        let params = query_of(login.authorize_url());
        assert_eq!(
            params.get("response_type").map(String::as_str),
            Some("code")
        );
        assert_eq!(
            params.get("client_id").map(String::as_str),
            Some("hearth-test")
        );
        assert_eq!(
            params.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(params.get("scope").map(String::as_str), Some(SCOPES));
        let redirect = params.get("redirect_uri").unwrap().clone();
        assert!(redirect.starts_with("http://127.0.0.1:"));
        assert!(redirect.ends_with("/callback"));
        let state = params.get("state").unwrap().clone();
        Mock::given(method("GET"))
            .and(path("/oauth/authorize"))
            .respond_with(ResponseTemplate::new(302).insert_header(
                "location",
                format!("{redirect}?code=auth-code-1&state={state}"),
            ))
            .expect(1)
            .mount(&issuer)
            .await;

        let task = tokio::spawn(wait);
        tokio::task::yield_now().await;
        let http = test_http_follow();
        let page = http.get(login.authorize_url()).send().await.unwrap();
        let html = page.text().await.unwrap();
        assert!(html.contains("You can close this tab and return to Firefellow."));
        let tokens = task.await.unwrap().unwrap();
        assert_eq!(tokens.access_token, "access-token-e2e");
        assert_eq!(tokens.refresh_token, "refresh-token-e2e");

        let posted = issuer.received_requests().await.unwrap();
        let token_post = posted
            .iter()
            .find(|request| request.url.path() == "/oauth/token")
            .unwrap();
        let form = form_map(&String::from_utf8_lossy(&token_post.body));
        assert_eq!(
            form.get("grant_type").map(String::as_str),
            Some("authorization_code")
        );
        assert_eq!(form.get("code").map(String::as_str), Some("auth-code-1"));
        assert_eq!(
            form.get("client_id").map(String::as_str),
            Some("hearth-test")
        );
        assert_eq!(
            form.get("redirect_uri").map(String::as_str),
            Some(redirect.as_str())
        );
        assert!(
            !token_post
                .body
                .windows(13)
                .any(|window| window == b"client_secret")
        );
        let verifier = form.get("code_verifier").unwrap();
        assert!(verifier.len() >= 43);
        assert_eq!(
            &code_challenge_s256(verifier),
            params.get("code_challenge").unwrap()
        );

        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        Mock::given(method("GET"))
            .and(path("/v1/users/validate.json"))
            .respond_with(OnceThen {
                hits: hits.clone(),
                first: ResponseTemplate::new(401)
                    .set_body_json(serde_json::json!({"message": "expired"})),
                then: ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "user_id": 7,
                    "name": "OAuth Tester",
                    "is_premium": false,
                    "profile_url": ""
                })),
            })
            .mount(&api)
            .await;
        let client = crate::NexusClient::with_oauth_base(
            tokens,
            "hearth-test",
            "Hearth",
            "1.2.3",
            &format!("{}/v1", api.uri()),
            &issuer.uri(),
        )
        .unwrap();
        let user = client.validate().await.unwrap();
        assert_eq!(user.name, "OAuth Tester");
        let api_requests = api.received_requests().await.unwrap();
        assert_eq!(api_requests.len(), 2, "one 401 and a single retry");
        assert!(api_requests[0].headers.get("apikey").is_none());
        assert_eq!(
            api_requests[0]
                .headers
                .get("authorization")
                .unwrap()
                .to_str()
                .unwrap(),
            "Bearer access-token-e2e"
        );
        assert_eq!(
            api_requests[1]
                .headers
                .get("authorization")
                .unwrap()
                .to_str()
                .unwrap(),
            "Bearer access-refreshed"
        );
        client.revoke_oauth().await.unwrap();

        Mock::given(method("GET"))
            .and(path("/v1/users/validate.json"))
            .and(header("authorization", "Bearer access-dead"))
            .respond_with(
                ResponseTemplate::new(401).set_body_json(serde_json::json!({"message": "expired"})),
            )
            .with_priority(1)
            .mount(&api)
            .await;
        let expired = crate::NexusClient::with_oauth_base(
            OAuthTokens {
                access_token: "access-dead".into(),
                refresh_token: "refresh-dead".into(),
                expires_at: unix_now() + 3600,
            },
            "hearth-test",
            "Hearth",
            "1.2.3",
            &format!("{}/v1", api.uri()),
            &issuer.uri(),
        )
        .unwrap();
        let err = expired.validate().await.unwrap_err();
        assert_eq!(
            err,
            NexusError::SessionExpired,
            "refresh failure is the logout prompt signal"
        );
        assert!(expired.oauth_needs_login().await);
    }

    #[tokio::test]
    async fn api_key_401_does_not_refresh() {
        let api = MockServer::start().await;
        let issuer = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/users/validate.json"))
            .respond_with(
                ResponseTemplate::new(401).set_body_json(serde_json::json!({"message": "no"})),
            )
            .expect(1)
            .mount(&api)
            .await;
        let client = crate::NexusClient::with_base_url(
            "test-key".into(),
            "Hearth",
            "1.2.3",
            &format!("{}/v1", api.uri()),
        )
        .unwrap();
        assert_eq!(
            client.validate().await.unwrap_err(),
            NexusError::Unauthorized
        );
        assert!(issuer.received_requests().await.unwrap().is_empty());
        assert!(!client.oauth_needs_login().await);
    }

    #[tokio::test]
    async fn background_refresh_runs_only_when_the_token_is_close_to_expiry() {
        let issuer = MockServer::start().await;
        let api = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access-early",
                "refresh_token": "refresh-early",
                "expires_in": 3600,
                "token_type": "Bearer"
            })))
            .expect(1)
            .mount(&issuer)
            .await;
        let client = crate::NexusClient::with_oauth_base(
            OAuthTokens {
                access_token: "access-old".into(),
                refresh_token: "refresh-old".into(),
                expires_at: unix_now() + 3600,
            },
            "hearth-test",
            "Hearth",
            "1",
            &format!("{}/v1", api.uri()),
            &issuer.uri(),
        )
        .unwrap();
        assert!(!client.refresh_oauth_if_needed().await.unwrap());
        let soon = crate::NexusClient::with_oauth_base(
            OAuthTokens {
                access_token: "access-old".into(),
                refresh_token: "refresh-old".into(),
                expires_at: unix_now() + 30,
            },
            "hearth-test",
            "Hearth",
            "1",
            &format!("{}/v1", api.uri()),
            &issuer.uri(),
        )
        .unwrap();
        assert!(soon.refresh_oauth_if_needed().await.unwrap());
        let updated = soon.oauth_tokens().await.unwrap();
        assert_eq!(updated.access_token, "access-early");
        assert_eq!(updated.refresh_token, "refresh-early");
    }

    fn test_http() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    fn test_http_follow() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .unwrap()
    }

    fn query_of(url: &str) -> HashMap<String, String> {
        let query = url.split_once('?').map(|(_, query)| query).unwrap_or("");
        query_map(query)
    }

    fn form_map(body: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for pair in body.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let decode = |text: &str| {
                let spaced = text.replace('+', " ");
                urlencoding::decode(&spaced).unwrap().into_owned()
            };
            map.insert(decode(key), decode(value));
        }
        map
    }

    struct TokenSwitch;

    impl Respond for TokenSwitch {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body = String::from_utf8_lossy(&request.body);
            if body.contains("grant_type=refresh_token")
                && body.contains("refresh_token=refresh-token-e2e")
            {
                return ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "access-refreshed",
                    "refresh_token": "refresh-refreshed",
                    "expires_in": 1800,
                    "token_type": "Bearer"
                }));
            }
            if body.contains("grant_type=refresh_token")
                && body.contains("refresh_token=refresh-dead")
            {
                return ResponseTemplate::new(400)
                    .set_body_json(serde_json::json!({"error": "invalid_grant"}));
            }
            if body.contains("grant_type=authorization_code") && body.contains("code=auth-code-1") {
                return ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "access-token-e2e",
                    "refresh_token": "refresh-token-e2e",
                    "expires_in": 3600,
                    "token_type": "Bearer"
                }));
            }
            ResponseTemplate::new(400)
                .set_body_json(serde_json::json!({"error": "invalid_request"}))
        }
    }

    struct OnceThen {
        hits: std::sync::Arc<AtomicUsize>,
        first: ResponseTemplate,
        then: ResponseTemplate,
    }

    impl Respond for OnceThen {
        fn respond(&self, _request: &Request) -> ResponseTemplate {
            if self.hits.fetch_add(1, Ordering::SeqCst) == 0 {
                self.first.clone()
            } else {
                self.then.clone()
            }
        }
    }
}
