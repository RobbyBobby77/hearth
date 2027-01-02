//! Per-profile INI files and the save-game list.
//!
//! INI swaps go through [`hearth_games::ProfileFiles`]. Saves are read from the
//! folder the active profile's game actually uses. Nothing here deletes a file
//! permanently: removal goes to the Recycle Bin.

use crate::ctx::{ActiveGame, AppCtx, Ctx, blocking, lock};
use crate::dto::{AppStateView, IniFileView, IniTextView, SaveGapView, SaveView};
use crate::error::{CmdError, CmdResult};
use crate::games;
use hearth_core::{GameId, GameStore, Profile};
use hearth_games::ProfileFiles;
use hearth_saves::{KnownPlugin, PluginGapKind, SaveKind, plugin_report};
use std::path::{Path, PathBuf};
use tauri::State;

fn open_files(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Option<ProfileFiles>> {
    if !hearth_games::manages_inis(active.def.id.as_str()) {
        return Ok(None);
    }
    let Some(files) = ProfileFiles::open(
        active.def.id.as_str(),
        xbox_config(active),
        settings_dir(ctx, &active.def.id),
        my_games_folder(active)?,
        active.install.path.clone(),
    ) else {
        return Ok(None);
    };
    Ok(Some(files.with_deploy_owner(deploy_owner(ctx, &active.def.id))))
}

/// Which game-folder paths belong to a deployed mod. A manifest that exists
/// but can't be read owns everything, so Hearth never writes over a mod file.
fn deploy_owner(ctx: &AppCtx, game: &GameId) -> impl Fn(&Path) -> bool + Send + Sync + 'static {
    let path = ctx.paths.deploy_manifests().join(format!("{game}.json"));
    let manifest = path.is_file().then(|| {
        hearth_deploy::Manifest::load(&path)
            .map_err(|error| tracing::warn!(%error, "couldn't read the deploy manifest; game-folder INIs stay as they are"))
            .ok()
    });
    move |relative| match &manifest {
        None => false,
        Some(Some(manifest)) => manifest.owns(relative),
        Some(None) => true,
    }
}

fn xbox_config(active: &ActiveGame) -> bool {
    xbox_install(&active.def.id, active.install.store, &active.install.path)
}

/// Whether an install needs the Xbox app's settings layout. Oblivion
/// Remastered reads its INIs from `WinGDK`, and Starfield keeps its saves in
/// the Xbox app's own storage, so it has no per-profile save folder.
pub fn xbox_install(game: &GameId, store: GameStore, path: &Path) -> bool {
    match game.as_str() {
        "oblivionremastered" => hearth_core::oblivion_remastered::is_xbox(path),
        "starfield" => store == GameStore::Xbox,
        _ => false,
    }
}

fn settings_dir(ctx: &AppCtx, game: &GameId) -> PathBuf {
    ctx.paths.root.join("game-settings").join(game.as_str())
}

pub fn local_save_dir(ctx: &AppCtx, game: &GameId, profile: i64) -> PathBuf {
    ctx.paths.root.join("saves").join(game.as_str()).join(profile.to_string())
}

/// Documents\My Games\<game>. Oblivion Remastered keeps its INIs and saves
/// under `Saved/` there, like other Unreal games, not in the install.
fn my_games_folder(active: &ActiveGame) -> CmdResult<PathBuf> {
    if hearth_games::my_games_dir(&active.def, active.install.store).is_none() {
        return Err(CmdError::user("This game has no settings folder."));
    }
    // On Linux this is the game's own Documents inside its Proton prefix.
    hearth_games::game_my_games(&active.def, &active.install.path, active.install.store)
        .map_err(|error| CmdError::user(error.to_string()))?
        .ok_or_else(|| CmdError::user("Couldn't find the Documents folder."))
}

/// Make the live INI files match `profile`: swap copies when that profile asked
/// for its own settings, and point `SLocalSavePath` at its save folder.
pub fn sync_profile(ctx: &AppCtx, game: &GameId, profile_id: i64) -> CmdResult<()> {
    let active = ctx.active_for(game)?;
    let profiles = ctx.store().profiles(game)?;
    let profile = profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| CmdError::user("That profile doesn't exist."))?;
    apply_profile(ctx, &active, profile, &profiles)
}

fn apply_profile(ctx: &AppCtx, active: &ActiveGame, profile: &Profile, profiles: &[Profile]) -> CmdResult<()> {
    let Some(files) = open_files(ctx, active)? else {
        return Ok(());
    };
    ensure_game_closed(active)?;
    apply_profile_files(ctx, active, &files, profile, profiles, None)
}

fn apply_profile_files(
    ctx: &AppCtx,
    active: &ActiveGame,
    files: &ProfileFiles,
    profile: &Profile,
    profiles: &[Profile],
    discarded_owner: Option<i64>,
) -> CmdResult<()> {
    let game = &active.def.id;
    // Also where an install without per-profile save folders takes back an
    // override that an earlier build wrote.
    files.prepare_local_saves(profile.id, profile.separate_inis)?;
    if let Some(owner) = discarded_owner {
        files.replace_owner(owner, profile.separate_inis.then_some(profile.id))?;
    } else if profile.separate_inis {
        files.engage(profile.id)?;
    } else {
        files.disarm()?;
    }
    if !files.allows_local_saves() {
        return Ok(());
    }
    if !profile.separate_inis {
        let shown = files.saves_directory(profile.id, false, None);
        let root = ctx.paths.root.join("saves").join(game.as_str());
        if shown.starts_with(&root)
            && let Some(owner) = profiles.iter().find(|other| shown.starts_with(local_save_dir(ctx, game, other.id)))
            && (owner.id != profile.id || !profile.local_saves)
        {
            files.hide_local_save(owner.id)?;
        }
    }
    if profile.local_saves {
        let dir = local_save_dir(ctx, game, profile.id);
        std::fs::create_dir_all(&dir).map_err(|error| CmdError::user(error.to_string()))?;
        files.set_local_saves(profile.id, profile.separate_inis, true, &dir)?;
    }
    Ok(())
}

pub fn copy_profile_files(ctx: &AppCtx, active: &ActiveGame, source: i64, copy: &Profile) -> CmdResult<()> {
    if let Some(files) = open_files(ctx, active)? {
        ensure_game_closed(active)?;
        let game = &active.def.id;
        let from = local_save_dir(ctx, game, source);
        let to = copy.local_saves.then(|| local_save_dir(ctx, game, copy.id));
        if let Err(error) = files.copy_profile(source, copy.id, &from, to.as_deref()) {
            if let Err(cleanup) = files.remove_profile(copy.id) {
                tracing::warn!(%cleanup, profile = copy.id, "could not clean up copied INIs");
            }
            return Err(error.into());
        }
    }
    Ok(())
}

pub fn prepare_profile_delete(
    ctx: &AppCtx,
    active: &ActiveGame,
    removed: i64,
    next: &Profile,
    profiles: &[Profile],
) -> CmdResult<Option<ProfileFiles>> {
    let files = open_files(ctx, active)?;
    if let Some(files) = &files {
        ensure_game_closed(active)?;
        let owner = files.recover_owner()?;
        if active.profile == removed || owner == Some(removed) {
            apply_profile_files(ctx, active, files, next, profiles, owner.filter(|id| *id == removed))?;
        }
    }
    Ok(files)
}

pub fn ensure_game_closed(active: &ActiveGame) -> CmdResult<()> {
    if !hearth_games::manages_inis(active.def.id.as_str()) {
        return Ok(());
    }
    match hearth_games::game_is_running(&active.def) {
        Ok(false) => Ok(()),
        Ok(true) => Err(CmdError::user(format!("Close {} before changing game settings or profiles.", active.def.name))),
        Err(error) => {
            tracing::warn!(%error, "could not check for a running game");
            Err(CmdError::user(format!("Couldn't check whether {} is running.", active.def.name)))
        }
    }
}

fn require_files(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<ProfileFiles> {
    open_files(ctx, active)?.ok_or_else(|| CmdError::user("This game doesn't have game settings Firefellow can edit."))
}

fn saves_dir(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<PathBuf> {
    let files = require_files(ctx, active)?;
    let profile = ctx
        .store()
        .profiles(&active.def.id)?
        .into_iter()
        .find(|profile| profile.id == active.profile);
    let separate = profile.as_ref().is_some_and(|profile| profile.separate_inis);
    // A profile can keep the flag from a build that offered the toggle here.
    let local = files.allows_local_saves() && profile.as_ref().is_some_and(|profile| profile.local_saves);
    let override_dir = local.then(|| local_save_dir(ctx, &active.def.id, active.profile));
    Ok(files.saves_directory(active.profile, separate, override_dir.as_deref()))
}

fn kind_for(active: &ActiveGame) -> CmdResult<SaveKind> {
    SaveKind::for_game(active.def.id.as_str()).ok_or_else(|| CmdError::user("This game doesn't have a save list."))
}

fn known_plugins(ctx: &AppCtx, active: &ActiveGame) -> Vec<KnownPlugin> {
    let mut known = Vec::new();
    if let Ok(mut manager) = crate::plugins::manager(ctx, active)
        && let Ok(entries) = manager.load()
    {
        known.extend(entries.into_iter().map(|entry| KnownPlugin {
            name: entry.name,
            enabled: entry.active,
            mod_id: None,
        }));
    }
    if known.is_empty() {
        for name in plugin_names(&active.install.path.join(&active.def.mod_dir)) {
            known.push(KnownPlugin { name, enabled: true, mod_id: None });
        }
    }
    let Ok(mods) = ctx.store().mods_for_game(&active.def.id) else {
        return known;
    };
    let rows = ctx.store().profile_mods(active.profile).unwrap_or_default();
    for record in mods {
        let enabled = rows.iter().any(|row| row.mod_id == record.id && row.enabled);
        for name in plugin_names(&record.staging_dir) {
            if let Some(existing) = known.iter_mut().find(|plugin| plugin.name.eq_ignore_ascii_case(&name)) {
                if existing.mod_id.is_none() {
                    existing.mod_id = Some(record.id);
                }
            } else {
                known.push(KnownPlugin { name, enabled, mod_id: Some(record.id) });
            }
        }
    }
    known
}

fn plugin_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in walkdir::WalkDir::new(dir).follow_links(false).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".esm") || lower.ends_with(".esp") || lower.ends_with(".esl") {
            names.push(name.to_string());
        }
    }
    names
}

fn save_views(ctx: &AppCtx, active: &ActiveGame, dir: &Path) -> CmdResult<Vec<SaveView>> {
    let kind = kind_for(active)?;
    let known = known_plugins(ctx, active);
    let listed = lock(&ctx.saves).list(kind, dir);
    Ok(listed
        .into_iter()
        .map(|save| {
            // An unreadable save already says so in its note.
            let (gaps, summary) = if save.summary.readable && kind.lists_plugins() {
                plugin_report(save.summary.plugins.as_deref(), &known)
            } else {
                (Vec::new(), None)
            };
            SaveView {
                path: save.path.display().to_string(),
                file_name: save.summary.file_name,
                character: save.summary.character,
                level: save.summary.level,
                location: save.summary.location,
                play_time: save.summary.play_time,
                saved_at: save.summary.saved_at,
                thumbnail: save.summary.thumbnail_png.as_deref().map(png_data_url),
                readable: save.summary.readable,
                note: save.summary.note,
                summary,
                gaps: gaps
                    .into_iter()
                    .map(|gap| SaveGapView {
                        name: gap.name,
                        kind: match gap.kind {
                            PluginGapKind::Missing => "missing".into(),
                            PluginGapKind::Disabled => "disabled".into(),
                        },
                        mod_id: gap.mod_id,
                    })
                    .collect(),
            }
        })
        .collect())
}

pub(crate) fn latest_warning(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Option<String>> {
    let Some(kind) = SaveKind::for_game(active.def.id.as_str()).filter(|k| k.lists_plugins()) else {
        return Ok(None);
    };
    let dir = {
        let _files = lock(&ctx.profile_files_lock);
        saves_dir(ctx, active)?
    };
    let Some(save) = hearth_saves::latest(kind, &dir).map_err(|_| CmdError::user("Could not read the latest save."))? else {
        return Ok(None);
    };
    let Some(names) = save.plugins else {
        return Ok(Some("Firefellow couldn't check the plugins in the most recently modified save. Review it in Saves.".into()));
    };
    // Only deployed, active plugins can satisfy a save. An enabled staging
    // folder alone is insufficient after a purge or a failed deployment.
    let entries = crate::plugins::manager(ctx, active)?.load()?;
    let missing: Vec<_> = names.iter().filter(|name| {
        !entries.iter().any(|p| p.active && p.name.eq_ignore_ascii_case(name))
    }).collect();
    if missing.is_empty() { return Ok(None) }
    let examples = missing.iter().take(3).map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
    let more = if missing.len() > 3 { format!(" and {} more", missing.len() - 3) } else { String::new() };
    Ok(Some(format!("The most recently modified save needs plugins that aren't active here: {examples}{more}. Check Saves before loading it.")))
}

#[tauri::command]
pub async fn save_warning(ctx: State<'_, Ctx>) -> CmdResult<Option<String>> {
    let ctx = ctx.inner().clone();
    blocking(move || latest_warning(&ctx, &ctx.active()?)).await
}

fn active_save_views(ctx: &AppCtx) -> CmdResult<Vec<SaveView>> {
    let (active, dir) = {
        let _files = lock(&ctx.profile_files_lock);
        let active = ctx.active()?;
        let dir = saves_dir(ctx, &active)?;
        (active, dir)
    };
    save_views(ctx, &active, &dir)
}

fn png_data_url(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("data:image/png;base64,");
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let value = (u32::from(bytes[index]) << 16) | (u32::from(bytes[index + 1]) << 8) | u32::from(bytes[index + 2]);
        for shift in [18, 12, 6, 0] {
            out.push(TABLE[((value >> shift) & 63) as usize] as char);
        }
        index += 3;
    }
    if index < bytes.len() {
        let first = u32::from(bytes[index]);
        let second = if index + 1 < bytes.len() { u32::from(bytes[index + 1]) } else { 0 };
        let value = (first << 16) | (second << 8);
        out.push(TABLE[((value >> 18) & 63) as usize] as char);
        out.push(TABLE[((value >> 12) & 63) as usize] as char);
        if index + 1 < bytes.len() {
            out.push(TABLE[((value >> 6) & 63) as usize] as char);
            out.push('=');
        } else {
            out.push('=');
            out.push('=');
        }
    }
    out
}

fn mods_with_plugins(ctx: &AppCtx, active: &ActiveGame, names: &[String]) -> Vec<i64> {
    let Ok(mods) = ctx.store().mods_for_game(&active.def.id) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for record in mods {
        let staged = plugin_names(&record.staging_dir);
        let hit = names.iter().any(|name| staged.iter().any(|staged| staged.eq_ignore_ascii_case(name)));
        if hit {
            ids.push(record.id);
        }
    }
    ids
}

#[tauri::command]
pub async fn list_saves(ctx: State<'_, Ctx>) -> CmdResult<Vec<SaveView>> {
    let ctx = ctx.inner().clone();
    blocking(move || active_save_views(&ctx)).await
}

#[tauri::command]
pub async fn enable_save_plugins(ctx: State<'_, Ctx>, names: Vec<String>) -> CmdResult<Vec<SaveView>> {
    let active = ctx.active()?;
    let mod_ids = mods_with_plugins(&ctx, &active, &names);
    if mod_ids.is_empty() {
        return Err(CmdError::user("Those mods aren't installed."));
    }
    {
        let store = ctx.store();
        for mut row in store.profile_mods(active.profile)? {
            if mod_ids.contains(&row.mod_id) && !row.enabled {
                row.enabled = true;
                store.set_profile_mod(&row)?;
            }
        }
    }
    let pending = names.clone();
    if let Err(error) = crate::plugins::with_mutation(ctx.inner().clone(), move |manager| {
        for name in &pending {
            if let Err(error) = manager.set_active(name, true) {
                tracing::info!(%error, plugin = %name, "plugin will be activated when it is deployed");
            }
        }
        Ok(())
    })
    .await
    {
        tracing::info!(%error, "save plugins stay off until the next deploy");
    }
    let ctx = ctx.inner().clone();
    blocking(move || active_save_views(&ctx)).await
}

/// Moves a save and its co-save to the Recycle Bin. Returns a note when the
/// save moved but its co-save stayed in the saves folder.
#[tauri::command]
pub async fn delete_save(ctx: State<'_, Ctx>, path: String, confirm: bool) -> CmdResult<Option<String>> {
    let ctx = ctx.inner().clone();
    blocking(move || {
        let _files = lock(&ctx.profile_files_lock);
        let active = ctx.active()?;
        let kind = kind_for(&active)?;
        let dir = saves_dir(&ctx, &active)?;
        let recycled = hearth_saves::recycle_save(dir.as_path(), Path::new(&path), kind, confirm, crate::recycle_bin::recycle)
            .map_err(|error| CmdError::user(error.to_string()))?;
        Ok(recycled.co_save_left.as_ref().map(co_save_note))
    })
    .await
}

fn co_save_note(left: &hearth_saves::CoSaveLeft) -> String {
    let name = left.path.file_name().unwrap_or_default().to_string_lossy();
    format!("{name} couldn't be moved ({}), so it's still in the saves folder. Delete it there if you don't need it.", left.source)
}

#[tauri::command]
pub async fn backup_save(ctx: State<'_, Ctx>, path: String) -> CmdResult<Vec<String>> {
    let ctx = ctx.inner().clone();
    blocking(move || {
        let _files = lock(&ctx.profile_files_lock);
        let active = ctx.active()?;
        let kind = kind_for(&active)?;
        let dir = saves_dir(&ctx, &active)?;
        let dest = ctx.paths.backups(&active.def.id).join("saves");
        let now = time::OffsetDateTime::now_utc();
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let written = hearth_saves::backup_save(dir.as_path(), Path::new(&path), &dest, kind, &stamp)
            .map_err(|error| CmdError::user(error.to_string()))?;
        Ok(written.iter().map(|path| path.display().to_string()).collect())
    })
    .await
}

// These commands are async because they read profile files and wait for
// `profile_files_lock`. A sync Tauri command runs on the main thread, where
// that would freeze the window.
#[tauri::command]
pub async fn list_game_inis(ctx: State<'_, Ctx>, game: String) -> CmdResult<Vec<IniFileView>> {
    let ctx = ctx.inner().clone();
    blocking(move || list_game_inis_blocking(ctx, game)).await
}

fn list_game_inis_blocking(ctx: Ctx, game: String) -> CmdResult<Vec<IniFileView>> {
    let active = ctx.active_for(&GameId::new(game))?;
    let files = require_files(&ctx, &active)?;
    Ok(files
        .listings()
        .into_iter()
        .map(|file| IniFileView { storage: file.storage, name: file.name })
        .collect())
}

#[tauri::command]
pub async fn read_game_ini(ctx: State<'_, Ctx>, game: String, storage: String) -> CmdResult<IniTextView> {
    let ctx = ctx.inner().clone();
    blocking(move || read_game_ini_blocking(ctx, game, storage)).await
}

fn read_game_ini_blocking(ctx: Ctx, game: String, storage: String) -> CmdResult<IniTextView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active_for(&GameId::new(game))?;
    ensure_game_closed(&active)?;
    let files = require_files(&ctx, &active)?;
    let separate = ctx
        .store()
        .profiles(&active.def.id)?
        .into_iter()
        .find(|profile| profile.id == active.profile)
        .is_some_and(|profile| profile.separate_inis);
    let ini = files.read_ini(active.profile, separate, &storage)?;
    Ok(IniTextView { text: ini.text, revision: ini.revision })
}

/// Saves the editor's text. `revision` is the one `read_game_ini` (or the
/// previous save) returned; the new one comes back for the next save.
#[tauri::command]
pub async fn write_game_ini(ctx: State<'_, Ctx>, game: String, storage: String, revision: String, text: String) -> CmdResult<String> {
    let ctx = ctx.inner().clone();
    blocking(move || write_game_ini_blocking(ctx, game, storage, revision, text)).await
}

fn write_game_ini_blocking(ctx: Ctx, game: String, storage: String, revision: String, text: String) -> CmdResult<String> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active_for(&GameId::new(game))?;
    ensure_game_closed(&active)?;
    let files = require_files(&ctx, &active)?;
    let separate = ctx
        .store()
        .profiles(&active.def.id)?
        .into_iter()
        .find(|profile| profile.id == active.profile)
        .is_some_and(|profile| profile.separate_inis);
    Ok(files.write_ini(active.profile, separate, &storage, &revision, &text)?)
}

#[tauri::command]
pub async fn set_profile_separate_inis(ctx: State<'_, Ctx>, enabled: bool) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    blocking(move || set_profile_separate_inis_blocking(ctx, enabled)).await
}

fn set_profile_separate_inis_blocking(ctx: Ctx, enabled: bool) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    let profiles = ctx.store().profiles(&active.def.id)?;
    let mut profile = profiles.iter().find(|profile| profile.id == active.profile)
        .cloned().ok_or_else(|| CmdError::user("That profile doesn't exist."))?;
    profile.separate_inis = enabled;
    require_files(&ctx, &active)?;
    apply_profile(&ctx, &active, &profile, &profiles)?;
    ctx.store().set_profile_separate_inis(active.profile, enabled)?;
    games::build_state(&ctx)
}

#[tauri::command]
pub async fn set_profile_local_saves(ctx: State<'_, Ctx>, enabled: bool) -> CmdResult<AppStateView> {
    let ctx = ctx.inner().clone();
    blocking(move || set_profile_local_saves_blocking(ctx, enabled)).await
}

fn set_profile_local_saves_blocking(ctx: Ctx, enabled: bool) -> CmdResult<AppStateView> {
    let _files = lock(&ctx.profile_files_lock);
    let active = ctx.active()?;
    ensure_game_closed(&active)?;
    let files = require_files(&ctx, &active)?;
    if enabled && !files.allows_local_saves() {
        return Err(CmdError::user("This game keeps its saves in one folder."));
    }
    let profiles = ctx.store().profiles(&active.def.id)?;
    let mut profile = profiles.iter().find(|profile| profile.id == active.profile)
        .cloned().ok_or_else(|| CmdError::user("That profile doesn't exist."))?;
    profile.local_saves = enabled;
    if !enabled && files.allows_local_saves() {
        let dir = local_save_dir(&ctx, &active.def.id, active.profile);
        files.set_local_saves(active.profile, profile.separate_inis, false, &dir)?;
    }
    apply_profile(&ctx, &active, &profile, &profiles)?;
    ctx.store().set_profile_local_saves(active.profile, enabled)?;
    games::build_state(&ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_co_save_note_names_the_file_not_its_folder() {
        let left = hearth_saves::CoSaveLeft {
            path: PathBuf::from("home").join("casey").join("Saves").join("Quick.skse"),
            source: std::io::Error::other("the file is open in another program"),
        };
        let note = co_save_note(&left);
        assert!(note.starts_with("Quick.skse couldn't be moved (the file is open in another program)"), "{note}");
        assert!(!note.contains("casey"), "{note}");
    }
}
