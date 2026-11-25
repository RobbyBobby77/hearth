//! Games, profiles, launching and app-level state.

use crate::ctx::{AppCtx, Ctx, blocking, lock};
use crate::dto::{
    AppStateView, DetectedInstallView, GameOverview, GameView, NexusUserView, ProfileView,
};
use crate::error::{CmdError, CmdResult};
use hearth_core::store::GameInstall;
use hearth_core::{GameDef, GameId, GameStore};
use std::path::{Path, PathBuf};
use tauri::State;
use tauri_plugin_opener::OpenerExt;

pub const NEXUS_USER_KEY: &str = "nexus.user";

/// Display name of a game's script extender, e.g. `skse64_loader.exe` → `SKSE`.
fn extender_name(def: &GameDef) -> Option<String> {
    if def.id.as_str() == "stardewvalley" {
        return Some("SMAPI".into());
    }
    if def.family == hearth_core::GameFamily::OblivionRemastered {
        return Some("OBSE64".into());
    }
    let exe = def.script_extender.as_deref()?;
    let stem = Path::new(exe).file_stem()?.to_string_lossy().to_lowercase();
    let base = stem
        .trim_end_matches("_loader")
        .trim_end_matches("64")
        .to_uppercase();
    Some(match base.as_str() {
        "SKSEVR" => "SKSE VR".into(),
        "F4SEVR" => "F4SE VR".into(),
        _ => base,
    })
}

pub fn build_state(ctx: &AppCtx) -> CmdResult<AppStateView> {
    let store = ctx.store();
    let installs = store.installs()?;
    let detected = lock(&ctx.detected).clone();
    let mut games = Vec::with_capacity(ctx.games.len());
    for def in &ctx.games {
        let install = installs.iter().find(|i| i.game == def.id);
        let profiles = if install.is_some() {
            store.profiles(&def.id)?
        } else {
            Vec::new()
        };
        let has_se = match (install, &def.script_extender) {
            (Some(i), Some(se)) => i.path.join(se).is_file(),
            _ => false,
        };
        games.push(GameView {
            id: def.id.to_string(),
            name: def.name.clone(),
            nexus_domain: def.nexus_domain.clone(),
            family: def.family,
            support: def.support,
            managed: install.is_some(),
            path: install.map(|i| i.path.display().to_string()),
            store: install.map(|i| i.store),
            detected: detected
                .iter()
                .filter(|d| d.game == def.id)
                .map(|d| DetectedInstallView {
                    path: d.path.display().to_string(),
                    store: d.store,
                })
                .collect(),
            profiles: profiles
                .iter()
                .map(|p| ProfileView {
                    id: p.id,
                    name: p.name.clone(),
                    separate_settings: p.separate_inis,
                    local_saves: p.local_saves,
                })
                .collect(),
            active_profile: install.and_then(|i| i.active_profile),
            has_script_extender: has_se,
            script_extender_name: extender_name(def),
            staging_dir: install.map(|i| {
                i.staging_dir
                    .clone()
                    .unwrap_or_else(|| ctx.paths.default_staging(&def.id))
                    .display()
                    .to_string()
            }),
            steam_app_id: def.store_ids.steam.first().copied(),
            manages_inis: hearth_games::manages_inis(def.id.as_str()),
            manages_local_saves: hearth_games::manages_local_saves(def.id.as_str()),
        });
    }
    // Managed games first, then detected, then the rest; stable by name.
    games.sort_by_key(|g| (!g.managed, g.detected.is_empty(), g.name.clone()));
    let active_game = store
        .get_setting::<GameId>("active_game")?
        .filter(|id| installs.iter().any(|i| &i.game == id))
        .map(|id| id.to_string());
    let nexus = store.get_setting::<NexusUserView>(NEXUS_USER_KEY)?;
    Ok(AppStateView {
        version: env!("CARGO_PKG_VERSION").into(),
        games,
        active_game,
        nexus,
        nexus_oauth: hearth_nexus::oauth::configured_client_id().is_some(),
        nxm_registered: crate::nxm::is_registered(),
    })
}

#[tauri::command]
pub fn app_state(ctx: State<'_, Ctx>) -> CmdResult<AppStateView> {
    build_state(&ctx)
}

#[tauri::command]
pub async fn detect_games(ctx: State<'_, Ctx>) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    let defs = ctx.games.clone();
    let found = blocking(move || Ok(hearth_games::detect_installs(&defs))).await?;
    *lock(&ctx.detected) = found;
    build_state(&ctx)
}

#[tauri::command]
pub async fn games_overview(ctx: State<'_, Ctx>) -> CmdResult<Vec<GameOverview>> {
    let ctx = ctx.inner().clone();
    blocking(move || {
        let mut overview = {
            let store = ctx.store();
            store
                .installs()?
                .into_iter()
                .map(|install| {
                    let profiles = store.profiles(&install.game)?;
                    let profile = profiles
                        .iter()
                        .find(|p| Some(p.id) == install.active_profile)
                        .or_else(|| profiles.first());
                    let (mod_count, enabled_count) =
                        store.mod_counts(&install.game, profile.map(|p| p.id))?;
                    Ok(GameOverview {
                        id: install.game.to_string(),
                        store: install.store,
                        mod_count,
                        enabled_count,
                        active_profile_name: profile.map(|p| p.name.clone()),
                        last_deployed_at: None,
                    })
                })
                .collect::<CmdResult<Vec<_>>>()?
        };
        for summary in &mut overview {
            if let Some(def) = ctx.games.iter().find(|def| def.id.as_str() == summary.id) {
                summary.last_deployed_at = crate::deploy::last_deployed_at(&ctx, def);
            }
        }
        Ok(overview)
    })
    .await
}

#[tauri::command]
pub fn open_game_folder(ctx: State<'_, Ctx>, game: String, mods: bool) -> CmdResult<()> {
    let id = GameId::new(game);
    let install = ctx
        .store()
        .install(&id)?
        .ok_or_else(|| CmdError::user("That game isn't managed yet."))?;
    let path = if mods {
        install
            .staging_dir
            .unwrap_or_else(|| ctx.paths.default_staging(&id))
    } else {
        install.path
    };
    if mods && !path.is_dir() {
        return Err(CmdError::user(
            "The mods folder is created when you install a mod.",
        ));
    }
    ctx.app
        .opener()
        .open_path(path.display().to_string(), None::<&str>)
        .map_err(|e| CmdError::user(e.to_string()))
}

/// The drive root of a path (`D:\`), used to keep staging on the game's volume.
fn volume_root(p: &Path) -> Option<PathBuf> {
    p.ancestors().last().map(Path::to_path_buf)
}

/// Hardlink deployment needs staging on the same volume as the game. Default
/// to `%APPDATA%\Hearth\mods\<game>` when that's the case, else `<drive>\HearthMods\<game>`.
fn default_staging(ctx: &AppCtx, game: &GameId, game_path: &Path) -> PathBuf {
    let appdata = ctx.paths.default_staging(game);
    if hearth_deploy::check_same_volume(&ctx.paths.root, game_path) {
        return appdata;
    }
    match volume_root(game_path) {
        Some(root) if root.exists() => root.join("HearthMods").join(game.as_str()),
        _ => appdata,
    }
}

#[tauri::command]
pub fn manage_game(ctx: State<'_, Ctx>, game: String, path: String) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let id = GameId::new(game);
    let def = ctx.game_def(&id)?;
    let mut path = PathBuf::from(path);
    if def.family == hearth_core::GameFamily::OblivionRemastered
        && !hearth_games::verify_install(&def, &path)
        && hearth_games::verify_install(&def, &path.join("Content"))
    {
        path.push("Content");
    }
    if !hearth_games::verify_install(&def, &path) {
        if def.family == hearth_core::GameFamily::OblivionRemastered {
            return Err(CmdError::user(format!(
                "{} wasn't found in that folder. Choose the Steam game folder or the Xbox game folder containing Content.",
                def.name
            )));
        }
        let needed = std::iter::once(&def.executable)
            .chain(def.required_files.iter().filter(|file| *file != &def.executable))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(CmdError::user(format!(
            "{} wasn't found in that folder. Choose the folder that contains {}.",
            def.name, needed
        )));
    }
    let store_kind = lock(&ctx.detected)
        .iter()
        .find(|d| d.game == id && same_path(&d.path, &path))
        .map(|d| d.store)
        .unwrap_or_else(|| {
            if def.family == hearth_core::GameFamily::OblivionRemastered
                && hearth_core::oblivion_remastered::is_xbox(&path)
            {
                GameStore::Xbox
            } else {
                GameStore::Manual
            }
        });
    let external_mods = hearth_games::external_mod_directory(&def);
    let staging = default_staging(&ctx, &id, external_mods.as_deref().unwrap_or(&path));
    {
        let store = ctx.store();
        let existing = store.install(&id)?;
        let profiles = store.profiles(&id)?;
        let profile = match profiles.first() {
            Some(p) => p.id,
            None => store.create_profile(&id, "Default")?.id,
        };
        if store.get_setting::<GameId>("active_game")?.as_ref() != Some(&id)
            || existing.as_ref().is_some_and(|install| install.path != path)
        {
            crate::assistant::expire_approvals(&store)?;
        }
        store.upsert_install(&GameInstall {
            game: id.clone(),
            path,
            store: store_kind,
            staging_dir: existing
                .as_ref()
                .and_then(|e| e.staging_dir.clone())
                .or(Some(staging)),
            active_profile: existing.and_then(|e| e.active_profile).or(Some(profile)),
        })?;
        store.set_setting("active_game", &id)?;
    }
    build_state(&ctx)
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}

#[tauri::command]
pub async fn unmanage_game(ctx: State<'_, Ctx>, game: String) -> CmdResult<AppStateView> {
    let id = GameId::new(game);
    // Remove deployed files first so the game folder is left clean.
    if ctx.active_game_id()?.as_ref() == Some(&id) {
        crate::deploy::purge_all(ctx.inner().clone()).await?;
    }
    {
        let store = ctx.store();
        let selected = store.get_setting::<GameId>("active_game")?.as_ref() == Some(&id);
        if selected {
            crate::assistant::expire_approvals(&store)?;
        }
        store.remove_install(&id)?;
        if selected {
            match store.installs()?.first() {
                Some(other) => store.set_setting("active_game", &other.game)?,
                None => store.delete_setting("active_game")?,
            }
        }
    }
    build_state(&ctx)
}

#[tauri::command]
pub fn set_active_game(ctx: State<'_, Ctx>, game: String) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let id = GameId::new(game);
    if ctx.store().install(&id)?.is_none() {
        return Err(CmdError::user("That game isn't managed yet."));
    }
    {
        let store = ctx.store();
        if store.get_setting::<GameId>("active_game")?.as_ref() != Some(&id) {
            crate::assistant::expire_approvals(&store)?;
            store.set_setting("active_game", &id)?;
        }
    }
    lock(&ctx.conflicts).clear();
    build_state(&ctx)
}

#[tauri::command]
pub fn create_profile(ctx: State<'_, Ctx>, name: String) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    crate::saves::ensure_game_closed(&active)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(CmdError::user("Profile name can't be empty."));
    }
    let new_id = {
        let store = ctx.store();
        if store
            .profiles(&active.def.id)?
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(name))
        {
            return Err(CmdError::user("A profile with that name already exists."));
        }
        let profile = store.create_profile(&active.def.id, name)?;
        // New profiles start with every installed mod present but disabled,
        // in the current profile's order.
        for (i, pm) in store.profile_mods(active.profile)?.iter().enumerate() {
            store.set_profile_mod(&hearth_core::ProfileMod {
                profile: profile.id,
                mod_id: pm.mod_id,
                enabled: false,
                priority: i as i64,
            })?;
        }
        profile.id
    };
    // The new profile does not keep its own settings, so shared INIs come back.
    crate::saves::sync_profile(&ctx, &active.def.id, new_id)?;
    {
        let store = ctx.store();
        let mut install = active.install;
        install.active_profile = Some(new_id);
        crate::assistant::expire_approvals(&store)?;
        store.upsert_install(&install)?;
    }
    build_state(&ctx)
}

#[tauri::command]
pub fn switch_profile(ctx: State<'_, Ctx>, profile: i64) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    crate::saves::sync_profile(&ctx, &active.def.id, profile)?;
    {
        let store = ctx.store();
        let mut install = active.install.clone();
        install.active_profile = Some(profile);
        if active.profile != profile {
            crate::assistant::expire_approvals(&store)?;
        }
        store.upsert_install(&install)?;
    }
    lock(&ctx.conflicts).clear();
    build_state(&ctx)
}

#[tauri::command]
pub async fn launch_game(ctx: State<'_, Ctx>, use_script_extender: bool) -> CmdResult<()> {
    let app = ctx.inner().clone();
    let pid = blocking(move || {
        let _files = lock(&app.profile_files_lock);
        let active = app.active()?;
        // Save the owning profile's INIs back before the game can edit them.
        crate::saves::sync_profile(&app, &active.def.id, active.profile)?;
        hearth_games::launch_for_store(
            &active.def,
            &active.install.path,
            active.install.store,
            use_script_extender,
        )
        .map_err(|e| CmdError::user(e.to_string()))
    })
    .await?;
    tracing::info!(pid, "game launched");
    Ok(())
}

#[tauri::command]
pub fn open_url(ctx: State<'_, Ctx>, url: String) -> CmdResult<()> {
    let parsed = url::Url::parse(&url).map_err(|_| CmdError::user("Invalid link."))?;
    if parsed.scheme() != "https" {
        return Err(CmdError::user("Only https links can be opened."));
    }
    ctx.app
        .opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| CmdError::user(e.to_string()))
}
