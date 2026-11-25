//! Nexus Mods account: API key and OAuth token storage (Windows Credential
//! Manager) and the shared API client.
//!
//! OAuth is off until `HEARTH_NEXUS_CLIENT_ID` is compiled in. Debug builds can
//! also set that variable for tests. Without a client id, only the personal
//! API key is read or deleted.

use crate::ctx::{Ctx, lock};
use crate::dto::{AppStateView, NexusUserView};
use crate::error::{CmdError, CmdResult};
use crate::games::{NEXUS_USER_KEY, build_state};
use hearth_nexus::oauth::{self, LoginInProgress, OAuthTokens};
use hearth_nexus::{NEXUS_API_BASE, NexusClient, NexusError};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{Manager, State};
use tauri_plugin_opener::OpenerExt;

const KEYRING_SERVICE: &str = "Hearth Mod Manager";
const KEYRING_USER: &str = "nexus-api-key";
const KEYRING_OAUTH_USER: &str = "nexus-oauth";

pub struct NexusState {
    client: Mutex<Option<NexusClient>>,
    login: Mutex<Option<LoginInProgress>>,
    reauth_sent: AtomicBool,
}

impl Default for NexusState {
    fn default() -> Self {
        Self {
            client: Mutex::new(None),
            login: Mutex::new(None),
            reauth_sent: AtomicBool::new(false),
        }
    }
}

/// Optional overrides for development and tests.
fn env_override(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn new_client(key: String) -> NexusClient {
    if let Some(base) = env_override("HEARTH_NEXUS_API_BASE") {
        match NexusClient::with_base_url(key.clone(), "Hearth", env!("CARGO_PKG_VERSION"), &base) {
            Ok(c) => return c,
            Err(e) => tracing::warn!(error = %e, "bad HEARTH_NEXUS_API_BASE; using the real API"),
        }
    }
    NexusClient::new(key, "Hearth", env!("CARGO_PKG_VERSION"))
}

fn new_oauth_client(tokens: OAuthTokens) -> Result<NexusClient, NexusError> {
    let Some(client_id) = oauth::configured_client_id() else {
        return Err(NexusError::OAuth(
            "Nexus Mods login is not configured".into(),
        ));
    };
    let base = env_override("HEARTH_NEXUS_API_BASE").unwrap_or_else(|| NEXUS_API_BASE.to_string());
    let client = NexusClient::with_oauth_base(
        tokens,
        &client_id,
        "Hearth",
        env!("CARGO_PKG_VERSION"),
        &base,
        &oauth::configured_issuer(),
    )?;
    client.set_token_sink(|updated| {
        if let Err(error) = save_oauth_tokens(&updated) {
            tracing::warn!(error = %error, "couldn't store the refreshed nexus login");
        }
    });
    Ok(client)
}

fn credential_service() -> String {
    env_override("HEARTH_KEYRING_SERVICE").unwrap_or_else(|| KEYRING_SERVICE.to_string())
}

pub(crate) fn credential_entry(user: &str) -> keyring::Result<keyring::Entry> {
    #[cfg(debug_assertions)]
    if let Some(fixture) = env_override("HEARTH_E2E_FIXTURE") {
        let path = std::path::Path::new(&fixture).join(format!("{user}.test-secret"));
        return Ok(keyring::Entry::new_with_credential(Box::new(FixtureCredential(path))));
    }
    keyring::Entry::new(&credential_service(), user)
}

/// Persist synthetic credentials across desktop test restarts inside the fixture.
#[cfg(debug_assertions)]
struct FixtureCredential(std::path::PathBuf);

#[cfg(debug_assertions)]
impl keyring::credential::CredentialApi for FixtureCredential {
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        std::fs::write(&self.0, secret).map_err(fixture_credential_error)
    }

    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        std::fs::read(&self.0).map_err(fixture_credential_error)
    }

    fn delete_credential(&self) -> keyring::Result<()> {
        std::fs::remove_file(&self.0).map_err(fixture_credential_error)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(debug_assertions)]
fn fixture_credential_error(error: std::io::Error) -> keyring::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        keyring::Error::NoEntry
    } else {
        keyring::Error::PlatformFailure(Box::new(error))
    }
}

fn keyring() -> Result<keyring::Entry, CmdError> {
    credential_entry(KEYRING_USER)
        .map_err(|e| CmdError::user(format!("Couldn't open Windows Credential Manager: {e}")))
}

fn oauth_entry() -> Result<keyring::Entry, CmdError> {
    credential_entry(KEYRING_OAUTH_USER)
        .map_err(|e| CmdError::user(format!("Couldn't open Windows Credential Manager: {e}")))
}

pub(crate) fn saved_key() -> Option<String> {
    keyring().ok()?.get_password().ok()
}

fn saved_oauth_tokens() -> Option<OAuthTokens> {
    let raw = oauth_entry().ok()?.get_password().ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_oauth_tokens(tokens: &OAuthTokens) -> Result<(), CmdError> {
    let json = serde_json::to_string(tokens)
        .map_err(|_| CmdError::user("Couldn't store the Nexus Mods login.".to_string()))?;
    oauth_entry()?
        .set_password(&json)
        .map_err(|e| CmdError::user(format!("Couldn't save the Nexus Mods login: {e}")))
}

fn delete_oauth_tokens() {
    if let Ok(entry) = oauth_entry() {
        let _ = entry.delete_credential();
    }
}

/// Access token, refresh token, and the stored JSON, for problem-report redaction.
pub(crate) fn saved_oauth_secrets() -> Vec<String> {
    let mut secrets = Vec::new();
    if let Ok(raw) = oauth_entry().and_then(|entry| {
        entry
            .get_password()
            .map_err(|e| CmdError::user(e.to_string()))
    }) {
        if raw.chars().count() >= 8 {
            secrets.push(raw.clone());
        }
        if let Ok(tokens) = serde_json::from_str::<OAuthTokens>(&raw) {
            if tokens.access_token.chars().count() >= 8 {
                secrets.push(tokens.access_token);
            }
            if tokens.refresh_token.chars().count() >= 8 {
                secrets.push(tokens.refresh_token);
            }
        }
    }
    secrets
}

/// Turns API errors into messages a user can act on.
pub fn friendly(e: NexusError) -> CmdError {
    CmdError::user(match e {
        NexusError::Unauthorized => {
            "Nexus Mods didn't accept your API key. Reconnect your account in Settings.".to_string()
        }
        NexusError::SessionExpired => {
            "Nexus Mods signed you out. Log in again to keep downloading.".to_string()
        }
        NexusError::PremiumRequired => "This download needs a click on the Nexus Mods page \
            (free accounts can't download directly). Use \"Mod Manager Download\" on the file's page."
            .to_string(),
        NexusError::RateLimited => {
            "Nexus Mods is limiting requests right now. Wait a few minutes and try again.".to_string()
        }
        NexusError::NotFound(_) => "Nexus Mods couldn't find that file. It may have been removed.".to_string(),
        other => format!("Nexus Mods request failed: {other}"),
    })
}

/// Same as [`friendly`], and signs the user out when the refresh token is dead.
pub fn map_nexus(ctx: &crate::ctx::AppCtx, error: NexusError) -> CmdError {
    if matches!(error, NexusError::SessionExpired) {
        ctx.app.state::<NexusState>().expire_oauth_session(ctx);
    }
    friendly(error)
}

impl NexusState {
    /// The signed-in client, or a friendly error telling the user to connect.
    pub fn client(&self) -> CmdResult<NexusClient> {
        lock(&self.client)
            .clone()
            .ok_or_else(|| CmdError::user("Connect your Nexus Mods account in Settings first."))
    }

    /// Makes the saved client available before the UI can resume a download.
    pub fn load_saved_client(&self) {
        if oauth::configured_client_id().is_some()
            && let Some(raw) = oauth_entry()
                .ok()
                .and_then(|entry| entry.get_password().ok())
        {
            match serde_json::from_str::<OAuthTokens>(&raw) {
                Ok(tokens) => match new_oauth_client(tokens) {
                    Ok(client) => {
                        *lock(&self.client) = Some(client);
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(error = %error, "saved nexus oauth session could not be restored")
                    }
                },
                Err(_) => {
                    tracing::warn!("saved nexus oauth session was not usable");
                    delete_oauth_tokens();
                }
            }
        }
        let key = match keyring()
            .and_then(|e| e.get_password().map_err(|e| CmdError::user(e.to_string())))
        {
            Ok(k) if !k.trim().is_empty() => k,
            _ => return,
        };
        *lock(&self.client) = Some(new_client(key));
    }

    pub async fn refresh_saved_user(&self, ctx: &Ctx) {
        let Ok(client) = self.client() else { return };
        match client.validate().await {
            Ok(user) => {
                let _ = ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user));
                ctx.emit("state-changed", build_state(ctx).ok());
            }
            Err(NexusError::SessionExpired) => self.expire_oauth_session(ctx),
            Err(NexusError::Unauthorized) => {
                // Key revoked on the site: forget it so the UI asks again.
                // OAuth tokens are a separate credential and stay put.
                *lock(&self.client) = None;
                let _ = ctx.store().delete_setting(NEXUS_USER_KEY);
                ctx.toast(
                    "error",
                    "Nexus Mods sign-in expired",
                    Some("Reconnect your account in Settings.".into()),
                );
                ctx.emit("state-changed", build_state(ctx).ok());
            }
            // Offline: keep the cached user and key; requests will retry later.
            Err(e) => tracing::warn!(error = %e, "couldn't refresh Nexus account"),
        }
    }

    /// Clears an OAuth session whose refresh token was rejected.
    ///
    /// The personal API key is left alone. Revocation is skipped because the
    /// grant is already dead. Repeated calls while the prompt is up do nothing.
    pub fn expire_oauth_session(&self, ctx: &crate::ctx::AppCtx) {
        if self.reauth_sent.swap(true, Ordering::AcqRel) {
            return;
        }
        *lock(&self.client) = None;
        delete_oauth_tokens();
        let _ = ctx.store().delete_setting(NEXUS_USER_KEY);
        ctx.toast(
            "error",
            "Nexus Mods signed you out",
            Some("The login could not be refreshed. Log in again to keep downloading.".into()),
        );
        ctx.emit("nexus-reauth", ());
        ctx.emit("state-changed", build_state(ctx).ok());
    }
}

/// Refreshes an OAuth access token in the background once a minute.
pub fn spawn_oauth_refresh(ctx: Ctx) {
    if oauth::configured_client_id().is_none() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let nexus = ctx.app.state::<NexusState>();
            let Some(client) = lock(&nexus.client).clone() else {
                continue;
            };
            match client.refresh_oauth_if_needed().await {
                Ok(_) => {}
                Err(NexusError::SessionExpired) => nexus.expire_oauth_session(&ctx),
                Err(error) => tracing::warn!(error = %error, "nexus oauth refresh failed"),
            }
        }
    });
}

fn user_view(u: &hearth_nexus::User) -> NexusUserView {
    NexusUserView {
        name: u.name.clone(),
        user_id: u.user_id,
        is_premium: u.is_premium,
        avatar: None,
        profile_url: Some(u.profile_url.clone()).filter(|s| !s.is_empty()),
    }
}

/// Whether the signed-in account can download without site clicks.
pub fn is_premium(ctx: &Ctx) -> bool {
    ctx.store()
        .get_setting::<NexusUserView>(NEXUS_USER_KEY)
        .ok()
        .flatten()
        .is_some_and(|u| u.is_premium)
}

#[tauri::command]
pub async fn nexus_set_api_key(
    ctx: State<'_, Ctx>,
    nexus: State<'_, NexusState>,
    key: String,
) -> CmdResult<AppStateView> {
    connect(&ctx, &nexus, key).await
}

/// Reads the API key the user just copied on Nexus Mods. Only runs when the
/// user clicks "Paste & connect"; Hearth never watches the clipboard.
#[tauri::command]
pub async fn nexus_connect_from_clipboard(
    ctx: State<'_, Ctx>,
    nexus: State<'_, NexusState>,
) -> CmdResult<AppStateView> {
    let text = arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .map_err(|_| {
            CmdError::user(
                "The clipboard is empty. Click Copy next to your Personal API Key first.",
            )
        })?;
    let key = text.trim().to_string();
    // A key is one long token. Anything else (a sentence, a URL, a short
    // password) isn't sent anywhere.
    let plausible = (20..=1024).contains(&key.len())
        && !key.chars().any(char::is_whitespace)
        && !key.contains("://");
    if !plausible {
        return Err(CmdError::user(
            "That doesn't look like an API key. Click Copy next to your Personal API Key on the page, then try again.",
        ));
    }
    connect(&ctx, &nexus, key).await
}

async fn connect(ctx: &Ctx, nexus: &NexusState, key: String) -> CmdResult<AppStateView> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err(CmdError::user("Paste your API key first."));
    }
    let client = new_client(key.clone());
    let user = client.validate().await.map_err(|e| match e {
        NexusError::Unauthorized => CmdError::user(
            "That API key isn't valid. Copy it again from your Nexus Mods account page.",
        ),
        other => friendly(other),
    })?;
    if oauth::configured_client_id().is_some() {
        revoke_saved_oauth(nexus).await;
        delete_oauth_tokens();
    }
    keyring()?
        .set_password(&key)
        .map_err(|e| CmdError::user(format!("Couldn't save the key securely: {e}")))?;
    ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user))?;
    *lock(&nexus.client) = Some(client);
    nexus.reauth_sent.store(false, Ordering::Release);
    crate::categories::kick(ctx.clone());
    build_state(ctx)
}

#[tauri::command]
pub async fn nexus_logout(
    ctx: State<'_, Ctx>,
    nexus: State<'_, NexusState>,
) -> CmdResult<AppStateView> {
    if let Some(login) = lock(&nexus.login).take() {
        login.cancel();
    }
    if oauth::configured_client_id().is_some() {
        revoke_saved_oauth(&nexus).await;
        delete_oauth_tokens();
    }
    if let Ok(entry) = keyring() {
        let _ = entry.delete_credential();
    }
    ctx.store().delete_setting(NEXUS_USER_KEY)?;
    *lock(&nexus.client) = None;
    build_state(&ctx)
}

#[tauri::command]
pub async fn nexus_oauth_login(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    nexus: State<'_, NexusState>,
) -> CmdResult<AppStateView> {
    let Some(client_id) = oauth::configured_client_id() else {
        return Err(CmdError::user(
            "Nexus Mods login isn't available in this build.",
        ));
    };
    if lock(&nexus.login).is_some() {
        return Err(CmdError::user(
            "A Nexus Mods sign-in is already open in your browser.",
        ));
    }
    let open_browser = oauth::open_browser();
    let issuer = oauth::configured_issuer();
    // The mock issuer accepts any callback port, so e2e logins can overlap.
    let port = if !open_browser && issuer != oauth::ISSUER {
        0
    } else {
        oauth::REDIRECT_PORT
    };
    let (progress, wait) = oauth::begin(oauth::LoginParams {
        client_id,
        issuer,
        port,
        timeout: oauth::LOGIN_TIMEOUT,
    })
    .await
    .map_err(login_error)?;
    #[cfg(debug_assertions)]
    ctx.emit("nexus-oauth-url", progress.authorize_url().to_owned());
    if open_browser {
        let url = progress.authorize_url().to_owned();
        if app.opener().open_url(url, None::<&str>).is_err() {
            progress.cancel();
            tracing::warn!("couldn't open the browser for nexus login");
            return Err(CmdError::user(
                "Hearth couldn't open your browser. Try again, or use an API key instead.",
            ));
        }
    }
    *lock(&nexus.login) = Some(progress);
    let result = wait.await;
    *lock(&nexus.login) = None;
    match result {
        Ok(tokens) => finish_oauth_login(&ctx, &nexus, tokens).await,
        Err(NexusError::LoginCancelled) => build_state(&ctx),
        Err(error) => Err(login_error(error)),
    }
}

#[tauri::command]
pub fn nexus_oauth_cancel(nexus: State<'_, NexusState>) {
    if let Some(login) = lock(&nexus.login).as_ref() {
        login.cancel();
    }
}

async fn finish_oauth_login(
    ctx: &Ctx,
    nexus: &NexusState,
    tokens: OAuthTokens,
) -> CmdResult<AppStateView> {
    let client = match new_oauth_client(tokens) {
        Ok(client) => client,
        Err(error) => return Err(friendly(error)),
    };
    let user = match client.validate().await {
        Ok(user) => user,
        Err(NexusError::SessionExpired) => {
            delete_oauth_tokens();
            return Err(CmdError::user(
                "Nexus Mods didn't finish signing you in. Try again.",
            ));
        }
        Err(error) => {
            delete_oauth_tokens();
            return Err(friendly(error));
        }
    };
    if let Some(latest) = client.oauth_tokens().await {
        save_oauth_tokens(&latest)?;
    }
    if let Ok(entry) = keyring() {
        let _ = entry.delete_credential();
    }
    ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user))?;
    *lock(&nexus.client) = Some(client);
    nexus.reauth_sent.store(false, Ordering::Release);
    build_state(ctx)
}

async fn revoke_saved_oauth(nexus: &NexusState) {
    let client = if let Some(client) = lock(&nexus.client).clone() {
        Some(client)
    } else {
        saved_oauth_tokens().and_then(|tokens| new_oauth_client(tokens).ok())
    };
    let Some(client) = client else { return };
    match tokio::time::timeout(Duration::from_secs(10), client.revoke_oauth()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(error = %error, "couldn't revoke the nexus oauth token"),
        Err(_) => tracing::warn!("nexus oauth revocation timed out"),
    }
}

fn login_error(error: NexusError) -> CmdError {
    match error {
        NexusError::CallbackBusy => CmdError::user(format!(
            "Port {} is already in use, so Hearth can't finish signing in. Close the other program using it and try again.",
            oauth::REDIRECT_PORT
        )),
        NexusError::LoginTimeout => {
            CmdError::user("Nexus Mods sign-in timed out. Try again when you're ready.")
        }
        NexusError::LoginCancelled => CmdError::user("Nexus Mods sign-in was cancelled."),
        other => friendly(other),
    }
}
