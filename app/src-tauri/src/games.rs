//! Games, profiles, launching and app-level state.

use crate::ctx::{AppCtx, Ctx, blocking, lock};
use crate::dto::{
    AppStateView, DetectedInstallView, GameOverview, GameView, NexusUserView, ProfileView,
};
use crate::error::{CmdError, CmdResult};
use hearth_core::bannerlord::ModuleError;
use hearth_core::store::GameInstall;
use hearth_core::{GameDef, GameId, GameStore};
use hearth_games::bannerlord::{self, Lineup};
use std::path::{Path, PathBuf};
use tauri::{Manager, State};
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
    let defs = ctx.games();
    let mut games = Vec::with_capacity(defs.len());
    for def in defs.iter() {
        let install = installs.iter().find(|i| i.game == def.id);
        let profiles = if install.is_some() {
            store.profiles(&def.id)?
        } else {
            Vec::new()
        };
        let has_se = match (install, &def.script_extender) {
            (Some(i), Some(se)) => hearth_games::game_path(&i.path, se).is_file(),
            _ => false,
        };
        let xbox = install.is_some_and(|i| crate::saves::xbox_install(&def.id, i.store, &i.path));
        let manages_local_saves = hearth_games::manages_local_saves(def.id.as_str(), xbox);
        games.push(GameView {
            id: def.id.to_string(),
            name: def.name.clone(),
            nexus_domain: def.nexus_domain.clone(),
            family: def.family,
            support: def.support,
            custom: hearth_games::is_custom(&def.id),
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
                    enabled_mods: store.mod_counts(&def.id, Some(p.id)).map(|(_, on)| on).unwrap_or(0),
                    id: p.id,
                    name: p.name.clone(),
                    separate_settings: p.separate_inis,
                    local_saves: p.local_saves,
                    local_save_path: manages_local_saves
                        .then(|| crate::saves::local_save_dir(ctx, &def.id, p.id).display().to_string()),
                })
                .collect(),
            active_profile: install.and_then(|i| i.active_profile),
            has_script_extender: has_se,
            mods_removed: install.is_some() && crate::deploy::mods_removed(&store, &def.id),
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
            manages_local_saves,
        });
    }
    // Managed games first, then detected, then the rest; stable by name.
    games.sort_by_key(|g| (!g.managed, g.detected.is_empty(), g.name.clone()));
    let active_game = store
        .get_setting::<GameId>("active_game")?
        .filter(|id| installs.iter().any(|i| &i.game == id))
        .map(|id| id.to_string());
    // Shown as signed in only while a login is live, so a cached user left
    // behind by a failed cleanup can't appear connected.
    let live = ctx
        .app
        .try_state::<crate::nexus::NexusState>()
        .is_none_or(|nexus| nexus.has_client());
    let nexus = store
        .get_setting::<NexusUserView>(NEXUS_USER_KEY)?
        .filter(|_| live);
    Ok(AppStateView {
        version: env!("CARGO_PKG_VERSION").into(),
        games,
        active_game,
        nexus,
        nexus_oauth: hearth_nexus::oauth::configured_client_id().is_some(),
        nxm_registered: crate::nxm::is_registered(),
        linux: cfg!(target_os = "linux"),
        automatic_checks: crate::mod_updates::automatic(&store),
    })
}

#[tauri::command]
pub fn app_state(ctx: State<'_, Ctx>) -> CmdResult<AppStateView> {
    build_state(&ctx)
}

#[tauri::command]
pub async fn detect_games(ctx: State<'_, Ctx>) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    let worker = ctx.clone();
    let found = blocking(move || Ok(crate::custom_games::detect(&worker))).await?;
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
            if let Ok(def) = ctx.game_def(&GameId::new(summary.id.as_str())) {
                summary.last_deployed_at = crate::deploy::last_deployed_at(&ctx, &def);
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
#[cfg(not(target_os = "linux"))]
fn volume_root(p: &Path) -> Option<PathBuf> {
    p.ancestors().last().map(Path::to_path_buf)
}

/// Use Hearth's data directory on Linux. On Windows, put staging on the game
/// drive when Hearth's data directory is on a different volume.
fn default_staging(ctx: &AppCtx, game: &GameId, game_path: &Path) -> PathBuf {
    let appdata = ctx.paths.default_staging(game);
    #[cfg(target_os = "linux")]
    {
        let _ = game_path;
        appdata
    }
    #[cfg(not(target_os = "linux"))]
    {
        if hearth_deploy::check_same_volume(&ctx.paths.root, game_path) {
            return appdata;
        }
        match volume_root(game_path) {
            Some(root) if root.exists() => root.join("HearthMods").join(game.as_str()),
            _ => appdata,
        }
    }
}

// Commands that take `profile_files_lock` or copy profile files are async and
// do their work in `blocking`: a sync Tauri command runs on the main thread,
// so waiting for a save backup or copying a save folder would freeze the
// window.
#[tauri::command]
pub async fn manage_game(ctx: State<'_, Ctx>, game: String, path: String) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    let worker = ctx.clone();
    let state = blocking(move || manage_game_blocking(worker, game, path)).await?;
    recheck_health(&ctx);
    Ok(state)
}

/// Health keeps each game's last results. Recheck the game now active, so it
/// shows what its folder and mods look like today.
fn recheck_health(ctx: &Ctx) {
    let c = ctx.clone();
    tauri::async_runtime::spawn(async move { crate::health::check_setup(&c).await });
}

fn manage_game_blocking(ctx: Ctx, game: String, path: String) -> CmdResult<AppStateView> {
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
    #[cfg(target_os = "linux")]
    let store_kind = {
        hearth_games::require_proton(&def, &path)?;
        GameStore::Steam
    };
    #[cfg(not(target_os = "linux"))]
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
    if let Some(problem) = crate::custom_games::folder_conflict(&def, &path, &ctx.store().installs()?, &ctx.games()) {
        return Err(CmdError::user(problem));
    }
    let external_mods = hearth_games::game_external_mods(&def, &path, store_kind)?;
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

#[cfg(not(target_os = "linux"))]
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}

#[tauri::command]
pub async fn set_active_game(ctx: State<'_, Ctx>, game: String) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    let worker = ctx.clone();
    let state = blocking(move || set_active_game_blocking(worker, game)).await?;
    recheck_health(&ctx);
    Ok(state)
}

fn set_active_game_blocking(ctx: Ctx, game: String) -> CmdResult<AppStateView> {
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
pub async fn create_profile(ctx: State<'_, Ctx>, name: String) -> CmdResult<AppStateView> {
    // Held so the plugin list isn't read while a deploy writes it.
    let _guard = ctx.deploy_lock.lock().await;
    let ctx = ctx.inner().clone();
    blocking(move || create_profile_blocking(ctx, name)).await
}

fn create_profile_blocking(ctx: Ctx, name: String) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    ctx.app.state::<crate::collections::Collections>().allow_profile_change(&active.def.id)?;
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
    // The new profile starts with no remembered plugin choices; the deploy
    // that follows removes the old profile's mod plugins from the list.
    crate::plugin_profiles::capture(&ctx, &active);
    {
        let store = ctx.store();
        crate::assistant::expire_approvals(&store)?;
        let mut install = active.install;
        install.active_profile = Some(new_id);
        store.upsert_install(&install)?;
    }
    build_state(&ctx)
}

/// Settings that determine what a copy will deploy and in which order.
fn copied_settings(profile: hearth_core::ProfileId) -> Vec<String> {
    vec![
        crate::plugin_profiles::state_key(profile),
        crate::cyberpunk::setting_key(profile),
        crate::kingdom_come::setting_key(profile),
        crate::elden_ring::setting_key(profile),
        crate::hogwarts::setting_key(profile),
        crate::deploy::pending_activation_key(profile),
        crate::readiness::options_key(profile),
    ]
}

// A restore point and a player's test result belong only to the original profile.
fn deleted_settings(game: &GameId, profile: hearth_core::ProfileId) -> Vec<String> {
    let mut keys = copied_settings(profile);
    keys.push(crate::mods::disabled_snapshot_key(profile));
    keys.push(crate::readiness::report_key(game, profile));
    keys
}

/// A trimmed profile name that no other profile of `game` uses.
fn profile_name(store: &hearth_core::store::Store, game: &GameId, name: &str, except: Option<i64>) -> CmdResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CmdError::user("Profile name can't be empty."));
    }
    if name.chars().count() > 64 {
        return Err(CmdError::user("Profile names can be up to 64 characters."));
    }
    if store.profiles(game)?.iter().any(|p| Some(p.id) != except && p.name.eq_ignore_ascii_case(name)) {
        return Err(CmdError::user("A profile with that name already exists."));
    }
    Ok(name.to_owned())
}

fn owned_profile(store: &hearth_core::store::Store, game: &GameId, profile: i64) -> CmdResult<hearth_core::Profile> {
    store
        .profiles(game)?
        .into_iter()
        .find(|p| p.id == profile)
        .ok_or_else(|| CmdError::user("That profile doesn't exist."))
}

#[tauri::command]
pub async fn rename_profile(ctx: State<'_, Ctx>, profile: i64, name: String) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    blocking(move || rename_profile_blocking(ctx, profile, name)).await
}

fn rename_profile_blocking(ctx: Ctx, profile: i64, name: String) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    {
        let store = ctx.store();
        owned_profile(&store, &active.def.id, profile)?;
        let name = profile_name(&store, &active.def.id, &name, Some(profile))?;
        store.rename_profile(profile, &name)?;
    }
    build_state(&ctx)
}

/// Copies a profile's mod choices, load order and INIs into a new profile.
#[tauri::command]
pub async fn duplicate_profile(ctx: State<'_, Ctx>, profile: i64, name: String) -> CmdResult<AppStateView> {
    let _guard = ctx.deploy_lock.lock().await;
    let ctx = ctx.inner().clone();
    blocking(move || duplicate_profile_blocking(ctx, profile, name)).await
}

fn duplicate_profile_blocking(ctx: Ctx, profile: i64, name: String) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    // The copy takes the source's plugin choices, including edits to the list
    // on disk if the source owns it.
    crate::plugin_profiles::capture(&ctx, &active);
    let copy = {
        let mut store = ctx.store();
        let name = profile_name(&store, &active.def.id, &name, None)?;
        store.duplicate_profile(profile, &active.def.id, &name, copied_settings)?
    };
    if let Err(error) = crate::saves::copy_profile_files(&ctx, &active, profile, &copy) {
        ctx.store().delete_profile(copy.id, &deleted_settings(&active.def.id, copy.id))?;
        return Err(error);
    }
    build_state(&ctx)
}

/// Deletes a profile's mod choices, load order and INIs. The caller redeploys
/// if the active profile changed.
#[tauri::command]
pub async fn delete_profile(ctx: State<'_, Ctx>, profile: i64) -> CmdResult<AppStateView> {
    let _guard = ctx.deploy_lock.lock().await;
    let ctx = ctx.inner().clone();
    blocking(move || delete_profile_blocking(ctx, profile)).await
}

fn delete_profile_blocking(ctx: Ctx, profile: i64) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    ctx.app.state::<crate::collections::Collections>().allow_profile_change(&active.def.id)?;
    let profiles = ctx.store().profiles(&active.def.id)?;
    let index = profiles.iter().position(|p| p.id == profile)
        .ok_or_else(|| CmdError::user("That profile doesn't exist."))?;
    if profiles.len() < 2 {
        return Err(CmdError::user("A game needs at least one profile. Create another one first."));
    }
    let next = if active.profile == profile {
        &profiles[if index > 0 { index - 1 } else { index + 1 }]
    } else {
        profiles.iter().find(|p| p.id == active.profile)
            .ok_or_else(|| CmdError::user("That profile doesn't exist."))?
    };
    let files = crate::saves::prepare_profile_delete(&ctx, &active, profile, next, &profiles)?;
    crate::assistant::expire_approvals(&ctx.store())?;
    if active.profile == profile {
        let mut install = active.install;
        install.active_profile = Some(next.id);
        ctx.store().upsert_install(&install)?;

        // If cleanup fails, leave the old profile available for another delete.
        lock(&ctx.conflicts).clear();
    }
    if let Some(files) = files {
        files.remove_profile(profile)?;
    }
    ctx.store().delete_profile(profile, &deleted_settings(&active.def.id, profile))?;
    lock(&ctx.conflicts).clear();
    build_state(&ctx)
}

#[tauri::command]
pub async fn switch_profile(ctx: State<'_, Ctx>, profile: i64) -> CmdResult<AppStateView> {
    let _guard = ctx.deploy_lock.lock().await;
    let ctx = ctx.inner().clone();
    blocking(move || switch_profile_blocking(ctx, profile)).await
}

fn switch_profile_blocking(ctx: Ctx, profile: i64) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    if profile != active.profile {
        ctx.app.state::<crate::collections::Collections>().allow_profile_change(&active.def.id)?;
    }
    crate::saves::sync_profile(&ctx, &active.def.id, profile)?;
    if profile != active.profile {
        // The deploy that follows puts the new profile's plugin list in place.
        crate::plugin_profiles::capture(&ctx, &active);
    }
    {
        let store = ctx.store();
        if profile != active.profile {
            crate::assistant::expire_approvals(&store)?;
        }
        let mut install = active.install.clone();
        install.active_profile = Some(profile);
        store.upsert_install(&install)?;
    }
    lock(&ctx.conflicts).clear();
    build_state(&ctx)
}

/// What Play would start for Bannerlord. The inner error is the player's to fix.
pub(crate) fn module_lineup(
    app: &AppCtx,
    active: &crate::ctx::ActiveGame,
) -> CmdResult<Result<Lineup, ModuleError>> {
    let input = crate::deploy::deploy_input(app, active, None, &Default::default())?;
    // A purge keeps the profile choices for the next deploy. Only check
    // managed manifests while those modules should be in the game folder.
    let enabled: Vec<_> = if crate::deploy::mods_removed(&app.store(), &active.def.id) {
        Vec::new()
    } else {
        input.mods.iter().map(|m| m.staging_dir.as_path()).collect()
    };
    let all = app.store().mods_for_game(&active.def.id)?;
    let disabled: Vec<_> = all
        .iter()
        .map(|m| m.staging_dir.as_path())
        .filter(|dir| !enabled.contains(dir))
        .collect();
    let launcher = bannerlord::launcher_data();
    Ok(bannerlord::lineup(&active.install.path, &enabled, &disabled, launcher.as_deref()))
}

fn module_order(app: &AppCtx, active: &crate::ctx::ActiveGame) -> CmdResult<Lineup> {
    if active.def.id.as_str() != "mountandblade2bannerlord" {
        return Err(CmdError::user("Switch to Bannerlord and try again."));
    }
    module_lineup(app, active)?.map_err(|e| CmdError::user(e.to_string()))
}

#[tauri::command]
pub async fn bannerlord_order(ctx: State<'_, Ctx>) -> CmdResult<Lineup> {
    let app = ctx.inner().clone();
    let _deploy = app.deploy_lock.lock().await;
    let current = app.clone();
    blocking(move || module_order(&current, &current.active()?)).await
}

#[tauri::command]
pub async fn launch_game(
    ctx: State<'_, Ctx>,
    use_script_extender: bool,
    modules: Option<Vec<String>>,
    expected_game: Option<String>,
) -> CmdResult<()> {
    let app = ctx.inner().clone();
    // Held through the launch, so no deploy starts between recovery and Play.
    let _deploy = app.deploy_lock.lock().await;
    crate::deploy::recover_interrupted(&app, &app.active()?).await?;
    let launcher = app.clone();
    let pid = blocking(move || {
        let app = launcher;
        let _files = lock(&app.profile_files_lock);
        let active = app.active()?;
        if expected_game.as_deref().is_some_and(|expected| expected != active.def.id.as_str()) {
            return Err(CmdError::user("The active game changed. Press Play again."));
        }
        if active.def.id.as_str() == "mountandblade2bannerlord" {
            let current = module_order(&app, &active)?.modules;
            if modules.as_ref() != Some(&current) {
                return Err(CmdError::user("The module order changed. Press Play again to review it."));
            }
            return bannerlord::launch(&active.install.path, &current)
                .map_err(|e| CmdError::user(e.to_string()));
        }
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
    #[cfg(not(target_os = "linux"))]
    tracing::info!(pid, "game launched");
    #[cfg(target_os = "linux")]
    tracing::info!(launcher_pid = pid, "launch requested through Steam");
    Ok(())
}

#[tauri::command]
pub fn open_url(ctx: State<'_, Ctx>, url: String) -> CmdResult<()> {
    let parsed = url::Url::parse(&url).map_err(|_| CmdError::user("Invalid link."))?;
    let parsed = crate::browser::secure_link(&parsed)
        .ok_or_else(|| CmdError::user("Only web pages can be opened in your browser."))?;
    ctx.app
        .opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| CmdError::user(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readiness::{Options, options_key, report_key};
    use hearth_core::store::Store;

    #[test]
    fn profile_copy_preserves_unreal_choices_but_has_its_own_report() {
        let mut store = Store::open_in_memory().unwrap();
        let game = GameId::new("clairobscurexpedition33");
        let source = store.create_profile(&game, "Source").unwrap().id;
        let options = Options { order_paks: true, activate_scripts: true };
        store.set_setting(&options_key(source), &options).unwrap();
        store.set_setting(&report_key(&game, source), &true).unwrap();

        let copy = store.duplicate_profile(source, &game, "Copy", copied_settings).unwrap().id;
        let copied = store.get_setting::<Options>(&options_key(copy)).unwrap().unwrap();
        assert!(copied.order_paks && copied.activate_scripts);
        assert_eq!(store.get_setting::<bool>(&report_key(&game, copy)).unwrap(), None);

        store.set_setting(&report_key(&game, copy), &false).unwrap();
        store.delete_profile(copy, &deleted_settings(&game, copy)).unwrap();
        assert!(store.get_setting::<Options>(&options_key(copy)).unwrap().is_none());
        assert_eq!(store.get_setting::<bool>(&report_key(&game, copy)).unwrap(), None);
        assert_eq!(store.get_setting::<bool>(&report_key(&game, source)).unwrap(), Some(true));
        assert!(store.get_setting::<Options>(&options_key(source)).unwrap().is_some());
    }
}
