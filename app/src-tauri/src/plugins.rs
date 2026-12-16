//! Plugin (load order) commands for Bethesda games.

use crate::ctx::{ActiveGame, AppCtx, Ctx, blocking};
use crate::dto::PluginView;
use crate::error::{CmdError, CmdResult};
use hearth_core::GameFamily;
use hearth_plugins::{PluginEntry, PluginManager};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tauri::State;

pub fn manager(_ctx: &AppCtx, active: &ActiveGame) -> CmdResult<PluginManager> {
    if !active.def.family.uses_bethesda_plugins() {
        return Err(CmdError::user("This game doesn't use a plugin load order."));
    }
    if active.def.family == GameFamily::OblivionRemastered {
        return Ok(PluginManager::new(&active.def, &active.install.path)?);
    }
    hearth_games::local_app_data_dir(&active.def, active.install.store)
        .ok_or_else(|| CmdError::user("Couldn't find this game's settings folder."))?;
    let local = hearth_games::game_local_data(&active.def, &active.install.path, active.install.store)?
        .ok_or_else(|| CmdError::user("LOCALAPPDATA isn't set."))?;
    let manager = PluginManager::with_local_app_data(
        &active.def,
        &active.install.path,
        &local,
    )?;
    #[cfg(target_os = "linux")]
    let manager = {
        let mut manager = manager;
        manager.use_proton_data_directory(hearth_games::game_path(
            &active.install.path,
            &active.def.mod_dir,
        ));
        manager
    };
    Ok(manager)
}

/// Must run under deploy_lock, so the ownership record and the files stay in
/// sync even when a deployment has just activated a new plugin. If the list
/// on disk still belongs to another profile, the active profile's list is
/// put in place first.
pub(crate) fn mutate<T>(
    ctx: &AppCtx,
    active: &ActiveGame,
    operation: impl FnOnce(&mut PluginManager) -> CmdResult<T>,
) -> CmdResult<T> {
    edit(ctx, active, |pm| {
        crate::plugin_profiles::claim(ctx, active, pm, None)?;
        operation(pm)
    })
}

/// Like [`mutate`], for an operation that puts the profile's list in place
/// itself. Afterwards the list is remembered for the active profile.
pub(crate) fn edit<T>(
    ctx: &AppCtx,
    active: &ActiveGame,
    operation: impl FnOnce(&mut PluginManager) -> CmdResult<T>,
) -> CmdResult<T> {
    let mut pm = manager(ctx, active)?;
    let backups = ctx.paths.backups(&active.def.id);
    let result = if pm.uses_timestamps() && backups.is_dir() {
        hearth_deploy::record_plugin_timestamps(
            &active.install.path,
            std::path::Path::new(&active.def.mod_dir),
            &backups,
            || operation(&mut pm),
        )??
    } else {
        operation(&mut pm)?
    };
    crate::plugin_profiles::record(ctx, active, &mut pm);
    Ok(result)
}

/// The game refuses some orders. Says which rule a refused order breaks,
/// without the library's wording.
fn order_error(error: hearth_plugins::PluginError) -> CmdError {
    use hearth_plugins::LoadOrderError;
    match &error {
        hearth_plugins::PluginError::LoadOrder(LoadOrderError::NonMasterBeforeMaster { master, non_master }) => {
            CmdError::user(format!("{non_master} has to load after master files like {master}."))
        }
        hearth_plugins::PluginError::LoadOrder(LoadOrderError::UnrepresentedHoist { plugin, master }) => {
            CmdError::user(format!("{master} needs {plugin}, so {plugin} has to load first."))
        }
        hearth_plugins::PluginError::LoadOrder(LoadOrderError::InvalidEarlyLoadingPluginPosition { name, .. })
        | hearth_plugins::PluginError::RequiredPlugin(name) => {
            CmdError::user(format!("{name} is part of the game and keeps its place."))
        }
        hearth_plugins::PluginError::LoadOrder(LoadOrderError::InvalidBlueprintPluginPosition { name, .. }) => {
            CmdError::user(format!("{name} is a blueprint plugin and has to load last."))
        }
        _ => error.into(),
    }
}

/// Adds load indices for full, light and medium plugins.
fn views(entries: Vec<PluginEntry>) -> Vec<PluginView> {
    let (mut full, mut light, mut medium) = (0u32, 0u32, 0u32);
    entries
        .into_iter()
        .map(|p| {
            let load_index = if !p.active {
                None
            } else if p.is_light {
                light += 1;
                Some(format!("FE:{:03X}", light - 1))
            } else if p.is_medium {
                medium += 1;
                Some(format!("FD:{:02X}", medium - 1))
            } else {
                full += 1;
                Some(format!("{:02X}", full - 1))
            };
            PluginView {
                key: None,
                name: p.name,
                active: p.active,
                is_master: p.is_master,
                is_light: p.is_light,
                is_medium: p.is_medium,
                masters: p.masters,
                missing_masters: p.missing_masters,
                locked: p.locked,
                load_index,
                group: None,
                overrides: Vec::new(),
                unreadable: p.unreadable,
            }
        })
        .collect()
}

pub(crate) async fn with_mutation<T, F>(ctx: Ctx, f: F) -> CmdResult<T>
where
    F: FnOnce(&mut PluginManager) -> CmdResult<T> + Send + 'static,
    T: Send + 'static,
{
    let active = ctx.active()?;
    with_game_mutation(ctx, active, f).await
}

pub(crate) async fn with_game_mutation<T, F>(ctx: Ctx, active: ActiveGame, f: F) -> CmdResult<T>
where
    F: FnOnce(&mut PluginManager) -> CmdResult<T> + Send + 'static,
    T: Send + 'static,
{
    let _guard = ctx.deploy_lock.lock().await;
    let ctx = ctx.clone();
    blocking(move || mutate(&ctx, &active, f)).await
}

/// Load order for the active game. Games without one return an error.
pub async fn load(ctx: Ctx) -> CmdResult<Vec<PluginView>> {
    let active = ctx.active()?;
    load_for(ctx, active).await
}

pub(crate) async fn load_for(ctx: Ctx, active: ActiveGame) -> CmdResult<Vec<PluginView>> {
    if active.def.family == GameFamily::BaldursGate3 {
        return blocking(move || crate::baldurs_gate_3::load(&active)).await;
    }
    if active.def.family == GameFamily::RedEngine {
        let ctx = ctx.clone();
        return blocking(move || crate::cyberpunk::list(&ctx, &active)).await;
    }
    if active.def.family == GameFamily::KingdomCome {
        let ctx = ctx.clone();
        return blocking(move || crate::kingdom_come::list(&ctx, &active)).await;
    }
    if active.def.family == GameFamily::EldenRing {
        let ctx = ctx.clone();
        return blocking(move || crate::elden_ring::list(&ctx, &active)).await;
    }
    if active.def.family == GameFamily::HogwartsLegacy {
        let ctx = ctx.clone();
        return blocking(move || crate::hogwarts::list(&ctx, &active)).await;
    }
    blocking(move || Ok(views(manager(&ctx, &active)?.load()?))).await
}

#[tauri::command]
pub async fn list_plugins(ctx: State<'_, Ctx>) -> CmdResult<Vec<PluginView>> {
    load(ctx.inner().clone()).await
}

#[tauri::command]
pub async fn set_plugin_active(
    ctx: State<'_, Ctx>,
    name: String,
    active: bool,
) -> CmdResult<Vec<PluginView>> {
    let game = ctx.active()?;
    if game.def.family == GameFamily::RedEngine {
        let _ = (name, active);
        return Err(CmdError::user(
            "Enable or disable the mod. Cyberpunk archives don't switch on one by one.",
        ));
    }
    if game.def.family == GameFamily::KingdomCome {
        let _ = (name, active);
        return Err(CmdError::user(
            "Enable or disable the mod. Kingdom Come mods don't switch on one by one.",
        ));
    }
    if game.def.family == GameFamily::EldenRing {
        let _ = (name, active);
        return Err(CmdError::user(
            "Enable or disable the mod. Elden Ring mods don't switch on one by one.",
        ));
    }
    if game.def.family == GameFamily::HogwartsLegacy {
        let _ = (name, active);
        return Err(CmdError::user(
            "Enable or disable the mod. Hogwarts Legacy mods don't switch on one by one.",
        ));
    }
    if game.def.family == GameFamily::BaldursGate3 {
        let _guard = ctx.deploy_lock.lock().await;
        let entries = blocking(move || {
            crate::baldurs_gate_3::edit(&game, |order, inventory| {
                order.set_active(inventory, &name, active)
            })
        })
        .await?;
        crate::health::check_setup(ctx.inner()).await;
        return Ok(entries);
    }
    let (ctx2, profile) = (ctx.inner().clone(), game.profile);
    with_mutation(ctx.inner().clone(), move |pm| {
        pm.set_active(&name, active)?;
        // The player decided; a deploy no longer retries switching it on.
        crate::deploy::forget_pending_activation(&ctx2.store(), profile, &name)?;
        Ok(views(pm.load()?))
    })
    .await
}

#[tauri::command]
pub async fn set_plugin_order(
    ctx: State<'_, Ctx>,
    names: Vec<String>,
) -> CmdResult<Vec<PluginView>> {
    let game = ctx.active()?;
    if game.def.family == GameFamily::RedEngine {
        let _guard = ctx.deploy_lock.lock().await;
        let ctx = ctx.inner().clone();
        blocking({
            let ctx = ctx.clone();
            let game = game.clone();
            move || crate::cyberpunk::store_user_order(&ctx, &game, &names)
        })
        .await?;
        crate::deploy::run_locked(&ctx, &game, None).await?;
        return blocking(move || crate::cyberpunk::list(&ctx, &game)).await;
    }
    if game.def.family == GameFamily::KingdomCome {
        let _guard = ctx.deploy_lock.lock().await;
        let ctx = ctx.inner().clone();
        blocking({
            let ctx = ctx.clone();
            let game = game.clone();
            move || crate::kingdom_come::store_user_order(&ctx, &game, &names)
        })
        .await?;
        crate::deploy::run_locked(&ctx, &game, None).await?;
        return blocking(move || crate::kingdom_come::list(&ctx, &game)).await;
    }
    if game.def.family == GameFamily::EldenRing {
        let _guard = ctx.deploy_lock.lock().await;
        let ctx = ctx.inner().clone();
        blocking({
            let ctx = ctx.clone();
            let game = game.clone();
            move || crate::elden_ring::store_user_order(&ctx, &game, &names)
        })
        .await?;
        crate::deploy::run_locked(&ctx, &game, None).await?;
        return blocking(move || crate::elden_ring::list(&ctx, &game)).await;
    }
    if game.def.family == GameFamily::HogwartsLegacy {
        let _guard = ctx.deploy_lock.lock().await;
        let ctx = ctx.inner().clone();
        blocking({
            let ctx = ctx.clone();
            let game = game.clone();
            move || crate::hogwarts::store_user_order(&ctx, &game, &names)
        })
        .await?;
        crate::deploy::run_locked(&ctx, &game, None).await?;
        return blocking(move || crate::hogwarts::list(&ctx, &game)).await;
    }
    if game.def.family == GameFamily::BaldursGate3 {
        let _guard = ctx.deploy_lock.lock().await;
        return blocking(move || {
            crate::baldurs_gate_3::edit(&game, |order, inventory| {
                order.set_order(inventory, &names)
            })
        })
        .await;
    }
    with_mutation(ctx.inner().clone(), move |pm| {
        pm.set_order(&names).map_err(order_error)?;
        Ok(views(pm.load()?))
    })
    .await
}

const MASTERLIST_BRANCHES: &[&str] = &["v0.29", "v0.28", "v0.27", "v0.26", "master"];
const MASTERLIST_MAX_AGE: Duration = Duration::from_secs(3 * 24 * 3600);

/// Downloads (or reuses a recent copy of) LOOT's community masterlist.
async fn masterlist(ctx: &AppCtx, game: &str) -> Option<PathBuf> {
    let path = ctx
        .paths
        .root
        .join("loot")
        .join(game)
        .join("masterlist.yaml");
    let fresh = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < MASTERLIST_MAX_AGE);
    if fresh {
        return Some(path);
    }
    if crate::fixture::refuses_network("LOOT masterlist") {
        return path.exists().then_some(path);
    }
    let client = reqwest::Client::builder()
        .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()
        .ok()?;
    for branch in MASTERLIST_BRANCHES {
        let repository = match game {
            "enderalse" => "enderal",
            // LOOT shares the masterlist between the original and remastered games.
            // https://github.com/loot/loot/blob/master/src/gui/state/game/game_settings.cpp
            "oblivionremastered" => "oblivion",
            _ => game,
        };
        let url =
            format!("https://raw.githubusercontent.com/loot/{repository}/{branch}/masterlist.yaml");
        let Ok(resp) = client.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = resp.bytes().await else {
            continue;
        };
        match replace_file(&path, &body) {
            Ok(()) => {
                tracing::info!(%url, "updated LOOT masterlist");
                return Some(path);
            }
            Err(error) => tracing::warn!(%error, "couldn't save the LOOT masterlist"),
        }
    }
    // Offline: an old copy beats none.
    path.exists().then_some(path)
}

/// Writes `body` to a temporary file next to `path` and renames it over
/// `path`. A crash mid-write leaves the old file (or none), never a torn one
/// whose fresh timestamp would stop the next download for days.
fn replace_file(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("the file has no folder"))?;
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(body)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[tauri::command]
pub async fn sort_plugins(ctx: State<'_, Ctx>) -> CmdResult<Vec<PluginView>> {
    sort(ctx.inner().clone()).await
}

/// Sorts the load order with LOOT (masterlist when available).
pub async fn sort(ctx: Ctx) -> CmdResult<Vec<PluginView>> {
    let active = ctx.active()?;
    sort_for(ctx, active).await
}

pub async fn sort_for(ctx: Ctx, active: ActiveGame) -> CmdResult<Vec<PluginView>> {
    if active.def.family == GameFamily::RedEngine {
        return Err(CmdError::user(
            "Drag Cyberpunk archives on the Load order page. The first one to load wins.",
        ));
    }
    if active.def.family == GameFamily::KingdomCome {
        return Err(CmdError::user(
            "Drag mods on the Load order page. The last one to load wins.",
        ));
    }
    if active.def.family == GameFamily::EldenRing {
        return Err(CmdError::user(
            "Drag mods on the Load order page. The first one to load wins.",
        ));
    }
    if active.def.family == GameFamily::HogwartsLegacy {
        return Err(CmdError::user(
            "Drag mods on the Load order page. The last one to load wins.",
        ));
    }
    let list = masterlist(&ctx, &active.def.id.to_string()).await;
    with_game_mutation(ctx, active, move |pm| {
        match pm.sort(list.as_deref()) {
            Ok(_) => {}
            // A masterlist written for another LOOT version can fail to parse;
            // sorting by plugin data alone is still far better than nothing.
            Err(e) if list.is_some() => {
                tracing::warn!(error = %e, "sort with masterlist failed; retrying without");
                pm.sort(None)?;
            }
            Err(e) => return Err(e.into()),
        }
        Ok(views(pm.load()?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_file_swaps_the_whole_file_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loot").join("skyrimse").join("masterlist.yaml");
        replace_file(&path, b"first version, longer than the second").unwrap();
        replace_file(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["masterlist.yaml"]);
    }
}
