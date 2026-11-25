//! Nexus Mods account: API key storage (Windows Credential Manager) and the
//! shared API client.

use crate::ctx::{Ctx, lock};
use crate::dto::{AppStateView, NexusUserView};
use crate::error::{CmdError, CmdResult};
use crate::games::{NEXUS_USER_KEY, build_state};
use hearth_nexus::{NexusClient, NexusError};
use std::sync::Mutex;
use tauri::State;

const KEYRING_SERVICE: &str = "Hearth Mod Manager";
const KEYRING_USER: &str = "nexus-api-key";

#[derive(Default)]
pub struct NexusState {
    client: Mutex<Option<NexusClient>>,
}

/// Test hooks (never set in normal use): `HEARTH_NEXUS_API_BASE` points the
/// client at a fake Nexus server; `HEARTH_KEYRING_SERVICE` keeps test keys out
/// of the user's real credential entry.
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

pub(crate) fn credential_service() -> String {
    env_override("HEARTH_KEYRING_SERVICE").unwrap_or_else(|| KEYRING_SERVICE.to_string())
}

fn keyring() -> Result<keyring::Entry, CmdError> {
    keyring::Entry::new(&credential_service(), KEYRING_USER)
        .map_err(|e| CmdError::user(format!("Couldn't open Windows Credential Manager: {e}")))
}

pub(crate) fn saved_key() -> Option<String> {
    keyring().ok()?.get_password().ok()
}

/// Turns API errors into messages a user can act on.
pub fn friendly(e: NexusError) -> CmdError {
    CmdError::user(match e {
        NexusError::Unauthorized => {
            "Nexus Mods didn't accept your API key. Reconnect your account in Settings.".to_string()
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

impl NexusState {
    /// The signed-in client, or a friendly error telling the user to connect.
    pub fn client(&self) -> CmdResult<NexusClient> {
        lock(&self.client)
            .clone()
            .ok_or_else(|| CmdError::user("Connect your Nexus Mods account in Settings first."))
    }


    /// Makes the saved client available before the UI can resume a download.
    pub fn load_saved_client(&self) {
        let key = match keyring().and_then(|e| e.get_password().map_err(|e| CmdError::user(e.to_string()))) {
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
            Err(NexusError::Unauthorized) => {
                // Key revoked on the site: forget it so the UI asks again.
                *lock(&self.client) = None;
                let _ = ctx.store().delete_setting(NEXUS_USER_KEY);
                ctx.toast("error", "Nexus Mods sign-in expired", Some("Reconnect your account in Settings.".into()));
                ctx.emit("state-changed", build_state(ctx).ok());
            }
            // Offline: keep the cached user and key; requests will retry later.
            Err(e) => tracing::warn!(error = %e, "couldn't refresh Nexus account"),
        }
    }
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
pub async fn nexus_set_api_key(ctx: State<'_, Ctx>, nexus: State<'_, NexusState>, key: String) -> CmdResult<AppStateView> {
    connect(&ctx, &nexus, key).await
}

/// Reads the API key the user just copied on Nexus Mods. Only runs when the
/// user clicks "Paste & connect"; Hearth never watches the clipboard.
#[tauri::command]
pub async fn nexus_connect_from_clipboard(ctx: State<'_, Ctx>, nexus: State<'_, NexusState>) -> CmdResult<AppStateView> {
    let text = arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .map_err(|_| CmdError::user("The clipboard is empty. Click Copy next to your Personal API Key first."))?;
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
        NexusError::Unauthorized => CmdError::user("That API key isn't valid. Copy it again from your Nexus Mods account page."),
        other => friendly(other),
    })?;
    keyring()?
        .set_password(&key)
        .map_err(|e| CmdError::user(format!("Couldn't save the key securely: {e}")))?;
    ctx.store().set_setting(NEXUS_USER_KEY, &user_view(&user))?;
    *lock(&nexus.client) = Some(client);
    crate::categories::kick(ctx.clone());
    build_state(ctx)
}

#[tauri::command]
pub fn nexus_logout(ctx: State<'_, Ctx>, nexus: State<'_, NexusState>) -> CmdResult<AppStateView> {
    if let Ok(entry) = keyring() {
        let _ = entry.delete_credential();
    }
    ctx.store().delete_setting(NEXUS_USER_KEY)?;
    *lock(&nexus.client) = None;
    build_state(&ctx)
}
