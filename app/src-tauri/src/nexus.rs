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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    /// Held while the account changes (sign-in, sign-out, a new API key, a
    /// background check updating the cached user), so those changes happen
    /// one at a time and each sees what the previous one did.
    account: tokio::sync::Mutex<()>,
    /// Bumped by sign-out and by each new login. A browser login that started
    /// under an older value finished too late and must not sign anyone in.
    generation: AtomicU64,
}

impl Default for NexusState {
    fn default() -> Self {
        Self {
            client: Mutex::new(None),
            login: Mutex::new(None),
            reauth_sent: AtomicBool::new(false),
            account: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
        }
    }
}

/// Optional overrides for development and tests. Debug builds only, like
/// everything that reads them.
#[cfg(debug_assertions)]
fn env_override(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// A test server for the Nexus API. Debug builds only: a release build always
/// talks to `api.nexusmods.com`, so nothing in the environment can redirect
/// the user's saved key or token somewhere else.
fn api_base_override() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        env_override("HEARTH_NEXUS_API_BASE")
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn new_client(key: String) -> NexusClient {
    if let Some(base) = api_base_override() {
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
    let base = api_base_override().unwrap_or_else(|| NEXUS_API_BASE.to_string());
    let client = NexusClient::with_oauth_base(
        tokens,
        &client_id,
        "Hearth",
        env!("CARGO_PKG_VERSION"),
        &base,
        &oauth::configured_issuer(),
    )?;
    Ok(client)
}

/// Saves refreshed tokens. Only the login that is the current account gets
/// this: one still being checked, or one being revoked, must never overwrite
/// the saved login.
fn attach_token_sink(client: &NexusClient) {
    client.set_token_sink(|updated| {
        if let Err(error) = save_oauth_tokens(&updated) {
            tracing::warn!(error = %error, "couldn't store the refreshed nexus login");
        }
    });
}

/// The credential store entry name. Tests use their own (debug builds only).
fn credential_service() -> String {
    #[cfg(debug_assertions)]
    if let Some(service) = env_override("HEARTH_KEYRING_SERVICE") {
        return service;
    }
    KEYRING_SERVICE.to_string()
}

/// Where saved logins live, for messages.
pub(crate) const CREDENTIAL_STORE: &str = if cfg!(windows) {
    "Windows Credential Manager"
} else {
    "your system keyring"
};

/// Removes a saved credential. Already gone counts as success.
fn delete_credential(entry: Result<keyring::Entry, CmdError>) -> Result<(), String> {
    match entry.map_err(|e| e.to_string())?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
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

fn save_replacement_key(
    key: &str,
    entry: impl Fn() -> Result<keyring::Entry, CmdError>,
) -> Result<(), CmdError> {
    let result = entry().and_then(|entry| {
        entry
            .set_password(key)
            .map_err(|error| CmdError::user(format!("Couldn't save the key securely: {error}")))
    });
    result.map_err(|error| failed_key_replacement(error, entry()))
}

fn failed_key_replacement(error: CmdError, entry: Result<keyring::Entry, CmdError>) -> CmdError {
    match delete_credential(entry) {
        Ok(()) => error,
        Err(cleanup) => CmdError::user(format!(
            "{error}. Firefellow also couldn't remove your saved Nexus Mods key from {CREDENTIAL_STORE} ({cleanup}). Remove the \"{KEYRING_SERVICE}\" entries there before reconnecting."
        )),
    }
}

fn clear_previous_oauth(
    oauth: Result<keyring::Entry, CmdError>,
    key: impl FnOnce() -> Result<keyring::Entry, CmdError>,
) -> Result<(), CmdError> {
    let Err(error) = delete_credential(oauth) else {
        return Ok(());
    };
    // If OAuth could not be removed, the new key cannot become the current
    // credential on restart. Still clear the previous API key.
    let mut message = format!(
        "Firefellow couldn't remove your previous Nexus Mods OAuth login from {CREDENTIAL_STORE} ({error})."
    );
    if let Err(error) = delete_credential(key()) {
        message.push_str(&format!(" Firefellow also couldn't remove your saved Nexus Mods key ({error})."));
    }
    message.push_str(&format!(" Remove the \"{KEYRING_SERVICE}\" entries there, then connect again."));
    Err(CmdError::user(message))
}

/// Deletes the saved API key after Nexus rejected it. An OAuth login is a
/// separate credential and is never touched here. Runs under the account lock.
fn forget_rejected_key(client: &NexusClient, entry: impl FnOnce() -> Result<keyring::Entry, CmdError>) {
    if !client.uses_api_key() {
        return;
    }
    if let Err(error) = delete_credential(entry()) {
        tracing::warn!(%error, "couldn't remove the rejected nexus api key");
    }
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
    if let Err(error) = delete_credential(oauth_entry()) {
        tracing::warn!(%error, "couldn't remove the saved nexus login");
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
    if let NexusError::RateLimited { retry_at } = e {
        return limit_error(retry_at);
    }
    CmdError::user(match e {
        NexusError::Unauthorized => {
            "Nexus Mods didn't accept your API key. Reconnect your account in Settings.".to_string()
        }
        NexusError::SessionExpired => {
            "Nexus Mods signed you out. Log in again to keep downloading.".to_string()
        }
        NexusError::SignedOut => {
            "You signed out of Nexus Mods. Connect your account in Settings to keep downloading."
                .to_string()
        }
        NexusError::PremiumRequired => "This download needs a click on the Nexus Mods page \
            (free accounts can't download directly). Use \"Mod Manager Download\" on the file's page."
            .to_string(),
        NexusError::NotFound(_) => "Nexus Mods couldn't find that file. It may have been removed.".to_string(),
        other => format!("Nexus Mods request failed: {other}"),
    })
}

/// How many times one download waits out Nexus Mods' request limit before
/// Hearth stops and leaves the rest for later.
pub(crate) const LIMIT_WAITS: usize = 3;

/// The error for a request Nexus Mods' request limit held back.
pub(crate) fn limit_error(retry_at: Option<u64>) -> CmdError {
    CmdError::RateLimited {
        message: rate_limited(retry_at, unix_now()),
        retry_at,
    }
}

/// What to tell the user when Nexus Mods' request limit stops a request.
pub(crate) fn rate_limited(retry_at: Option<u64>, now: u64) -> String {
    match retry_at.filter(|&at| at > now) {
        Some(at) => format!(
            "Your Nexus Mods account has used up its requests for now. Try again {}.",
            wait_phrase(at - now)
        ),
        None => "Nexus Mods is limiting requests right now. Wait a few minutes and try again.".to_string(),
    }
}

/// "in about 12 minutes", rounded up so it's never too soon.
pub(crate) fn wait_phrase(seconds: u64) -> String {
    match seconds.div_ceil(60) {
        0 | 1 => "in about a minute".to_string(),
        minutes if minutes >= 60 => "in about an hour".to_string(),
        minutes => format!("in about {minutes} minutes"),
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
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
                        attach_token_sink(&client);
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

    /// While Nexus Mods' request limit holds requests back: when they can
    /// start again.
    pub fn paused_until(&self) -> Option<u64> {
        lock(&self.client).as_ref()?.paused_until()
    }

    /// True while some login is live. What Hearth shows as signed in follows
    /// this, not only the cached user, so a failed cleanup can't show a ghost.
    pub fn has_client(&self) -> bool {
        lock(&self.client).is_some()
    }

    /// True while `client` is still the signed-in account.
    fn is_current(&self, client: &NexusClient) -> bool {
        lock(&self.client)
            .as_ref()
            .is_some_and(|current| current.same_session(client))
    }

    pub async fn refresh_saved_user(&self, ctx: &Ctx) {
        let Ok(client) = self.client() else { return };
        let result = client.validate().await;
        // Only the account that was asked may update what Hearth shows.
        let _account = self.account.lock().await;
        if !self.is_current(&client) {
            return;
        }
        match result {
            Ok(user) => {
                let _ = ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user));
                ctx.emit("state-changed", build_state(ctx).ok());
            }
            Err(NexusError::SessionExpired) => self.expire_locked(ctx).await,
            Err(NexusError::Unauthorized) => {
                // Key revoked on the site: forget it so the UI asks again.
                // OAuth tokens are a separate credential and stay put.
                if let Some(client) = lock(&self.client).take() {
                    // Without this the same rejected key is tried on every launch.
                    forget_rejected_key(&client, keyring);
                    // Stops copies held by background work, too.
                    tauri::async_runtime::spawn(async move { client.end_session().await });
                }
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
    /// Runs in the background under the account lock, so it never interleaves
    /// with a sign-in, sign-out or key change. Callers can be anywhere,
    /// including sync code holding other locks.
    pub fn expire_oauth_session(&self, ctx: &crate::ctx::AppCtx) {
        let ctx: Ctx = ctx.app.state::<Ctx>().inner().clone();
        tauri::async_runtime::spawn(async move {
            let nexus = ctx.app.state::<NexusState>();
            let _account = nexus.account.lock().await;
            nexus.expire_locked(&ctx).await;
        });
    }

    /// [`Self::expire_oauth_session`] for a caller already holding `account`.
    ///
    /// Acts only when the current login is the one that expired: an error
    /// from an older login, or from one the user already signed out of, never
    /// signs out the account that replaced it. The personal API key is left
    /// alone. Revocation is skipped because the grant is already dead.
    /// Repeated calls while the prompt is up do nothing.
    async fn expire_locked(&self, ctx: &crate::ctx::AppCtx) {
        let expired = {
            let current = lock(&self.client);
            match current.as_ref() {
                Some(client) if client.login_expired() => client.clone(),
                _ => return,
            }
        };
        if self.reauth_sent.swap(true, Ordering::AcqRel) {
            return;
        }
        // Let a refresh still running on this login finish and drop its
        // token sink, so nothing writes its tokens after they're deleted.
        expired.end_session().await;
        {
            let mut current = lock(&self.client);
            if current.as_ref().is_some_and(|c| c.same_session(&expired)) {
                *current = None;
            }
        }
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

/// The signed-in account's Nexus Mods user id.
pub fn account_id(ctx: &Ctx) -> Option<u64> {
    ctx.store()
        .get_setting::<NexusUserView>(NEXUS_USER_KEY)
        .ok()
        .flatten()
        .map(|u| u.user_id)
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
    let text = crate::fixture::clipboard_text()
        .unwrap_or_else(|| arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok())
        .ok_or_else(|| {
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
    // A sign-out or another login while the key is checked wins over it.
    let generation = nexus.generation.load(Ordering::Acquire);
    let client = new_client(key.clone());
    let user = client.validate().await.map_err(|e| match e {
        NexusError::Unauthorized => CmdError::user(
            "That API key isn't valid. Copy it again from your Nexus Mods account page.",
        ),
        other => friendly(other),
    })?;
    let _account = nexus.account.lock().await;
    if nexus.generation.load(Ordering::Acquire) != generation {
        client.end_session().await;
        return Err(CmdError::user(
            "Your Nexus Mods account changed while Firefellow was checking the key. Paste it again if you still want to use it.",
        ));
    }
    // A browser login still finishing would otherwise replace this key.
    nexus.generation.fetch_add(1, Ordering::AcqRel);
    if let Some(login) = lock(&nexus.login).take() {
        login.cancel();
    }
    // The key replaces the previous login, OAuth included: end it so nothing
    // refreshes or saves it again, then remove its saved tokens.
    let previous = lock(&nexus.client).take();
    end_and_revoke(previous.as_ref()).await;
    // From here the in-memory login is gone. Report any failure to clear
    // a saved login that startup could still restore.
    if let Err(error) = clear_previous_oauth(oauth_entry(), keyring) {
        client.end_session().await;
        show_signed_out(ctx);
        return Err(error);
    }
    if let Err(error) = save_replacement_key(&key, keyring) {
        client.end_session().await;
        show_signed_out(ctx);
        return Err(error);
    }
    // Its own statement: the store guard must not live across an await.
    let saved = ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user));
    if let Err(error) = saved {
        let error = failed_key_replacement(error.into(), keyring());
        client.end_session().await;
        show_signed_out(ctx);
        return Err(error);
    }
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
    // One account change at a time: a login can't commit halfway through this.
    let _account = nexus.account.lock().await;
    // A browser login that finishes after this point must not sign in.
    nexus.generation.fetch_add(1, Ordering::AcqRel);
    if let Some(login) = lock(&nexus.login).take() {
        login.cancel();
    }
    // Nothing new starts with this client once it's out of the state.
    let client = lock(&nexus.client).take();
    // End the session before deleting anything, so a refresh that is
    // finishing right now can't write the tokens back afterwards, and copies
    // held by background work stop too.
    end_and_revoke(client.as_ref()).await;
    // Both entries go, whatever this build supports: an earlier build may
    // have saved an OAuth login that a later one would restore.
    let mut failures = Vec::new();
    for entry in [oauth_entry(), keyring()] {
        if let Err(error) = delete_credential(entry) {
            failures.push(error);
        }
    }
    ctx.store().delete_setting(NEXUS_USER_KEY)?;
    if failures.is_empty() {
        return build_state(&ctx);
    }
    tracing::warn!(errors = ?failures, "couldn't remove saved nexus credentials");
    // Signed out in Hearth, but the saved login is still on disk: say so.
    ctx.emit("state-changed", build_state(&ctx).ok());
    Err(CmdError::user(format!(
        "Firefellow signed you out, but couldn't remove your saved Nexus Mods login from {CREDENTIAL_STORE} ({}). Remove the \"{KEYRING_SERVICE}\" entries there by hand.",
        failures.join("; ")
    )))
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
    // Sign-out or another login bumps this; then this one mustn't commit.
    let generation = nexus.generation.load(Ordering::Acquire);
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
                "Firefellow couldn't open your browser. Try again, or use an API key instead.",
            ));
        }
    }
    *lock(&nexus.login) = Some(progress);
    let result = wait.await;
    *lock(&nexus.login) = None;
    match result {
        Ok(tokens) => finish_oauth_login(&ctx, &nexus, tokens, generation).await,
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
    generation: u64,
) -> CmdResult<AppStateView> {
    // Nothing is saved until the commit below, so a failure here leaves any
    // existing login exactly as it was.
    let client = match new_oauth_client(tokens) {
        Ok(client) => client,
        Err(error) => return Err(friendly(error)),
    };
    let user = match client.validate().await {
        Ok(user) => user,
        Err(NexusError::SessionExpired) => {
            return Err(CmdError::user(
                "Nexus Mods didn't finish signing you in. Try again.",
            ));
        }
        Err(error) => return Err(friendly(error)),
    };
    let _account = nexus.account.lock().await;
    if nexus.generation.load(Ordering::Acquire) != generation {
        // The user signed out or connected a key while this login finished.
        tracing::info!("discarding a nexus login that finished after sign-out");
        end_and_revoke(Some(&client)).await;
        return build_state(ctx);
    }
    nexus.generation.fetch_add(1, Ordering::AcqRel);
    // This login replaces the previous one, whatever it was.
    // New tokens aren't saved yet, so a revoke of "what's saved" targets the old login.
    let previous = lock(&nexus.client).take();
    end_and_revoke(previous.as_ref()).await;
    // From here the previous login is gone. Any failure leaves Hearth
    // cleanly signed out and revokes the new grant.
    if let Some(latest) = client.oauth_tokens().await
        && let Err(error) = save_oauth_tokens(&latest)
    {
        end_and_revoke(Some(&client)).await;
        show_signed_out(ctx);
        return Err(error);
    }
    if let Err(error) = delete_credential(keyring()) {
        // If the OAuth login later expires, startup would fall back to this
        // old key and quietly reconnect it, maybe as another account.
        let _ = delete_credential(oauth_entry());
        end_and_revoke(Some(&client)).await;
        show_signed_out(ctx);
        return Err(CmdError::user(format!(
            "Firefellow couldn't remove your previous Nexus Mods API key from {CREDENTIAL_STORE} ({error}). Remove the \"{KEYRING_SERVICE}\" entries there, then log in again."
        )));
    }
    // Its own statement: the store guard must not live across an await.
    let saved = ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user));
    if let Err(error) = saved {
        let _ = delete_credential(oauth_entry());
        end_and_revoke(Some(&client)).await;
        show_signed_out(ctx);
        return Err(error.into());
    }
    // Refreshed tokens are saved only for the login that is now current.
    attach_token_sink(&client);
    *lock(&nexus.client) = Some(client);
    nexus.reauth_sent.store(false, Ordering::Release);
    build_state(ctx)
}

/// After a failed account change nothing is signed in: make what Hearth shows
/// match, and tell the UI.
fn show_signed_out(ctx: &Ctx) {
    let _ = ctx.store().delete_setting(NEXUS_USER_KEY);
    ctx.emit("state-changed", build_state(ctx).ok());
}

/// Ends a login for every copy of its client, then revokes an OAuth grant at
/// Nexus: the live one, or the saved one when the live login was an API key.
async fn end_and_revoke(live: Option<&NexusClient>) {
    let ended = match live {
        Some(client) => client.end_session().await,
        None => None,
    };
    if oauth::configured_client_id().is_none() {
        return;
    }
    let (client, tokens) = match (live, ended) {
        (Some(client), Some(tokens)) => (client.clone(), tokens),
        // Signed in with an API key, or not loaded: revoke what's saved.
        _ => {
            let Some(tokens) = saved_oauth_tokens() else { return };
            let Ok(client) = new_oauth_client(tokens.clone()) else { return };
            (client, tokens)
        }
    };
    match tokio::time::timeout(Duration::from_secs(10), client.revoke_oauth_tokens(&tokens)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(error = %error, "couldn't revoke the nexus oauth token"),
        Err(_) => tracing::warn!("nexus oauth revocation timed out"),
    }
}

fn login_error(error: NexusError) -> CmdError {
    match error {
        NexusError::CallbackBusy => CmdError::user(format!(
            "Port {} is already in use, so Firefellow can't finish signing in. Close the other program using it and try again.",
            oauth::REDIRECT_PORT
        )),
        NexusError::LoginTimeout => {
            CmdError::user("Nexus Mods sign-in timed out. Try again when you're ready.")
        }
        NexusError::LoginCancelled => CmdError::user("Nexus Mods sign-in was cancelled."),
        other => friendly(other),
    }
}


#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    struct FailingSave(FixtureCredential);

    impl keyring::credential::CredentialApi for FailingSave {
        fn set_secret(&self, _: &[u8]) -> keyring::Result<()> {
            Err(keyring::Error::Invalid("test".into(), "save failed".into()))
        }

        fn get_secret(&self) -> keyring::Result<Vec<u8>> {
            self.0.get_secret()
        }

        fn delete_credential(&self) -> keyring::Result<()> {
            self.0.delete_credential()
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn a_spent_request_limit_says_when_to_try_again() {
        let now = 1_000_000;
        assert_eq!(
            rate_limited(Some(now + 12 * 60), now),
            "Your Nexus Mods account has used up its requests for now. Try again in about 12 minutes."
        );
        assert!(rate_limited(Some(now + 61), now).ends_with("in about 2 minutes."));
        assert!(rate_limited(Some(now + 30), now).ends_with("in about a minute."));
        assert!(rate_limited(Some(now + 3600), now).ends_with("in about an hour."));
        // Callers can tell the limit apart from other failures, and when it ends.
        assert!(matches!(
            friendly(NexusError::RateLimited { retry_at: Some(now) }),
            CmdError::RateLimited { retry_at: Some(at), .. } if at == now
        ));
        // No time, or one already past: the general advice.
        for retry_at in [None, Some(now), Some(now - 5)] {
            assert_eq!(
                rate_limited(retry_at, now),
                "Nexus Mods is limiting requests right now. Wait a few minutes and try again."
            );
        }
    }

    #[test]
    fn failed_key_replacement_removes_the_previous_saved_key() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("nexus-key.test-secret");
        let fixture = || keyring::Entry::new_with_credential(Box::new(FixtureCredential(path.clone())));
        fixture().set_password("synthetic-old-key").unwrap();

        let error = save_replacement_key("synthetic-replacement", || {
            Ok(keyring::Entry::new_with_credential(Box::new(FailingSave(
                FixtureCredential(path.clone()),
            ))))
        })
        .unwrap_err();
        assert!(error.to_string().contains("Couldn't save the key securely"));
        assert!(matches!(fixture().get_password(), Err(keyring::Error::NoEntry)));
    }

    #[test]
    fn failed_oauth_cleanup_still_clears_the_key_and_reports_both_errors() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("api-key.test-secret");
        let fixture = || keyring::Entry::new_with_credential(Box::new(FixtureCredential(path.clone())));
        fixture().set_password("synthetic-old-key").unwrap();

        let bad_oauth = || Err(CmdError::user("OAuth cleanup fixture error"));
        let error = clear_previous_oauth(bad_oauth(), || Ok(fixture())).unwrap_err();
        assert!(error.to_string().contains("OAuth cleanup fixture error"));
        assert!(matches!(fixture().get_password(), Err(keyring::Error::NoEntry)));

        let error = clear_previous_oauth(bad_oauth(), || {
            Err(CmdError::user("API key cleanup fixture error"))
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("OAuth cleanup fixture error"));
        assert!(error.contains("API key cleanup fixture error"));
    }

    #[test]
    fn a_rejected_api_key_is_deleted_but_an_oauth_login_is_kept() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("api-key.test-secret");
        let fixture = || keyring::Entry::new_with_credential(Box::new(FixtureCredential(path.clone())));
        fixture().set_password("synthetic-rejected-key").unwrap();
        // An unreachable base: nothing here makes a request.
        let key_client = NexusClient::with_base_url("synthetic-rejected-key".into(), "Hearth", "0.0.0", "http://127.0.0.1:9").unwrap();
        forget_rejected_key(&key_client, || Ok(fixture()));
        assert!(matches!(fixture().get_password(), Err(keyring::Error::NoEntry)));

        // A rejected OAuth login leaves the saved credential alone.
        fixture().set_password("synthetic-saved-key").unwrap();
        let tokens = OAuthTokens {
            access_token: "synthetic-access".into(),
            refresh_token: "synthetic-refresh".into(),
            expires_at: 0,
        };
        let oauth_client = NexusClient::with_oauth_base(
            tokens, "synthetic-client", "Hearth", "0.0.0", "http://127.0.0.1:9", "http://127.0.0.1:9",
        )
        .unwrap();
        forget_rejected_key(&oauth_client, || Ok(fixture()));
        assert_eq!(fixture().get_password().unwrap(), "synthetic-saved-key");

        // Already gone and a failing store are both handled without a panic.
        fixture().delete_credential().unwrap();
        forget_rejected_key(&key_client, || Ok(fixture()));
        forget_rejected_key(&key_client, || Err(CmdError::user("store fixture error")));
    }

    #[test]
    fn failed_key_replacement_also_reports_failed_cleanup() {
        let scratch = tempfile::tempdir().unwrap();
        // A directory at the fixture credential path refuses both file operations.
        let error = save_replacement_key("synthetic-replacement", || {
            Ok(keyring::Entry::new_with_credential(Box::new(FixtureCredential(
                scratch.path().to_owned(),
            ))))
        })
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("Couldn't save the key securely"));
        assert!(message.contains("couldn't remove your saved Nexus Mods key"));
    }
}
