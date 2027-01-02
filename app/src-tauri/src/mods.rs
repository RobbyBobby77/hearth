//! Installed mods within the active profile.

use crate::ctx::{AppCtx, ConflictStats, Ctx, ModStats, SharedFile, blocking, lock};
use crate::dto::{ModConflictGroup, ModView, NexusLinkView, RemoveModFailure, RemoveModsResult};
use crate::error::{CmdError, CmdResult};
use hearth_core::store::Store;
use hearth_core::{
    Category, CategoryKind, GameId, ModId, ModRecord, ModSource, ProfileId, ProfileMod,
    UNCATEGORIZED_NAME,
};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

/// Counts files and bytes under a staging folder.
pub fn measure(dir: &Path) -> ModStats {
    let mut s = ModStats::default();
    for entry in walkdir::WalkDir::new(dir).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_file() {
            s.files += 1;
            s.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    s
}

/// Makes sure every mod of the game has a row in `profile`; mods installed
/// while another profile was active join at the bottom, disabled.
fn ensure_profile_rows(ctx: &AppCtx, profile: ProfileId, mods: &[ModRecord]) -> CmdResult<Vec<ProfileMod>> {
    let store = ctx.store();
    let mut rows = store.profile_mods(profile)?;
    let mut next = store.next_priority(profile)?;
    for m in mods {
        if !rows.iter().any(|r| r.mod_id == m.id) {
            let row = ProfileMod { profile, mod_id: m.id, enabled: false, priority: next };
            store.set_profile_mod(&row)?;
            rows.push(row);
            next += 1;
        }
    }
    Ok(rows)
}

pub fn view(
    m: &ModRecord,
    row: &ProfileMod,
    stats: ModStats,
    conflicts: ConflictStats,
    categories: &[Category],
) -> ModView {
    let (category_id, category_name, category_pending) = category_fields(m, categories);
    ModView {
        id: m.id,
        game: m.game.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        author: m.author.clone(),
        enabled: row.enabled,
        priority: row.priority,
        target: m.target,
        installed_at: m.installed_at,
        nexus: match &m.source {
            Some(ModSource::Nexus(n)) => Some(NexusLinkView {
                domain: n.domain.clone(),
                mod_id: n.mod_id,
                file_id: n.file_id,
            }),
            _ => None,
        },
        file_count: stats.files,
        size_bytes: stats.bytes,
        overwrites: conflicts.overwrites,
        overwritten_by: conflicts.overwritten_by,
        category_id,
        category_name,
        category_pending,
    }
}

fn category_fields(m: &ModRecord, categories: &[Category]) -> (Option<i64>, String, bool) {
    if let Some(id) = m.category_id {
        let name = categories
            .iter()
            .find(|category| category.id == id)
            .map(|category| category.name.clone())
            .unwrap_or_else(|| UNCATEGORIZED_NAME.to_string());
        return (Some(id), name, false);
    }
    let fallback = categories.iter().find(|category| category.kind == CategoryKind::Uncategorized);
    (
        fallback.map(|category| category.id),
        fallback.map(|category| category.name.clone()).unwrap_or_else(|| UNCATEGORIZED_NAME.to_string()),
        true,
    )
}

#[tauri::command]
pub async fn list_mods(ctx: State<'_, Ctx>) -> CmdResult<Vec<ModView>> {
    let ctx = ctx.inner().clone();
    let active = match ctx.active() {
        Ok(a) => a,
        Err(_) => return Ok(Vec::new()),
    };
    let mods = ctx.store().mods_for_game(&active.def.id)?;
    let rows = ensure_profile_rows(&ctx, active.profile, &mods)?;

    // Measure any mods we haven't seen yet, in parallel, off the async runtime.
    let missing: Vec<(ModId, std::path::PathBuf)> = {
        let stats = lock(&ctx.stats);
        mods.iter()
            .filter(|m| !stats.contains_key(&m.id))
            .map(|m| (m.id, m.staging_dir.clone()))
            .collect()
    };
    if !missing.is_empty() {
        let measured: Vec<(ModId, ModStats)> =
            blocking(move || Ok(missing.par_iter().map(|(id, dir)| (*id, measure(dir))).collect())).await?;
        lock(&ctx.stats).extend(measured);
    }

    let categories = ctx.store().categories(&active.def.id)?;
    let by_id: HashMap<ModId, &ModRecord> = mods.iter().map(|m| (m.id, m)).collect();
    let stats = lock(&ctx.stats);
    let conflicts = lock(&ctx.conflicts);
    let mut out: Vec<ModView> = rows
        .iter()
        .filter_map(|row| {
            let m = by_id.get(&row.mod_id)?;
            Some(view(
                m,
                row,
                stats.get(&m.id).copied().unwrap_or_default(),
                conflicts.get(&m.id).copied().unwrap_or_default(),
                &categories,
            ))
        })
        .collect();
    out.sort_by_key(|m| m.priority);
    Ok(out)
}

// Mod choices change under `deploy_lock`, so a deploy never plans from a
// half-changed profile.
#[tauri::command]
pub async fn set_mod_enabled(ctx: State<'_, Ctx>, mod_id: ModId, enabled: bool) -> CmdResult<()> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let store = ctx.store();
    let mut row = store
        .profile_mods(active.profile)?
        .into_iter()
        .find(|r| r.mod_id == mod_id)
        .ok_or_else(|| CmdError::user("That mod isn't in this profile."))?;
    row.enabled = enabled;
    store.set_profile_mod(&row)?;
    Ok(())
}

#[tauri::command]
pub async fn set_mods_enabled(ctx: State<'_, Ctx>, mod_ids: Vec<ModId>, enabled: bool) -> CmdResult<usize> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    Ok(ctx.store().set_profile_enabled(active.profile, &mod_ids, enabled)?)
}

/// Which mods were on before "Disable all", per profile, so "Restore" turns
/// exactly those back on (not mods the user had deliberately left off).
pub(crate) fn disabled_snapshot_key(profile: hearth_core::ProfileId) -> String {
    format!("disabled_snapshot:{profile}")
}

/// Turns every mod in the active profile off and remembers which were on.
/// Returns how many mods were turned off.
#[tauri::command]
pub fn disable_all_mods(ctx: State<'_, Ctx>) -> CmdResult<usize> {
    let active = ctx.active()?;
    let mut store = ctx.store();
    let on: Vec<ModId> = store
        .profile_mods(active.profile)?
        .into_iter()
        .filter(|row| row.enabled)
        .map(|row| row.mod_id)
        .collect();
    if on.is_empty() {
        return Err(CmdError::user("All mods are already off."));
    }
    let key = disabled_snapshot_key(active.profile);
    // Keep the first snapshot: after "Disable all", turning a mod on to test
    // and disabling all again should still restore the original set.
    let mut snapshot: Vec<ModId> = store.get_setting(&key)?.unwrap_or_default();
    if snapshot.is_empty() {
        snapshot = on.clone();
    }
    store.set_setting(&key, &snapshot)?;
    Ok(store.set_profile_enabled(active.profile, &on, false)?)
}

/// Turns back on exactly the mods that were on before "Disable all".
/// Returns how many mods were turned on.
#[tauri::command]
pub fn restore_disabled_mods(ctx: State<'_, Ctx>) -> CmdResult<usize> {
    let active = ctx.active()?;
    let mut store = ctx.store();
    let key = disabled_snapshot_key(active.profile);
    let snapshot: Vec<ModId> = store
        .get_setting(&key)?
        .ok_or_else(|| CmdError::user("There's nothing to restore."))?;
    let changed = store.set_profile_enabled(active.profile, &snapshot, true)?;
    store.delete_setting(&key)?;
    Ok(changed)
}

/// How many mods "Restore" would turn back on, if there is a snapshot.
#[tauri::command]
pub fn disabled_snapshot(ctx: State<'_, Ctx>) -> CmdResult<Option<usize>> {
    let active = ctx.active()?;
    let store = ctx.store();
    let Some(snapshot) = store.get_setting::<Vec<ModId>>(&disabled_snapshot_key(active.profile))? else {
        return Ok(None);
    };
    let present: std::collections::HashSet<ModId> =
        store.profile_mods(active.profile)?.into_iter().map(|row| row.mod_id).collect();
    Ok(Some(snapshot.iter().filter(|id| present.contains(id)).count()))
}

#[tauri::command]
pub async fn reorder_mods(ctx: State<'_, Ctx>, order: Vec<ModId>) -> CmdResult<()> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let mut store = ctx.store();
    let known: Vec<ModId> = store.profile_mods(active.profile)?.iter().map(|r| r.mod_id).collect();
    if order.len() != known.len() || !known.iter().all(|id| order.contains(id)) {
        return Err(CmdError::user("The mod list changed. Refresh and try again."));
    }
    store.reorder_profile(active.profile, &order)?;
    Ok(())
}

#[tauri::command]
pub fn rename_mod(ctx: State<'_, Ctx>, mod_id: ModId, name: String) -> CmdResult<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CmdError::user("Name can't be empty."));
    }
    let store = ctx.store();
    let mut m = store.mod_by_id(mod_id)?.ok_or_else(|| CmdError::user("Mod not found."))?;
    m.name = name.to_string();
    store.update_mod(&m)?;
    Ok(())
}

fn mods_to_remove(store: &Store, game: &GameId, ids: Vec<ModId>, result: &mut RemoveModsResult) -> Vec<ModRecord> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(*id))
        .filter_map(|mod_id| {
            let reason = match store.mod_by_id(mod_id) {
                Ok(Some(m)) if &m.game == game => return Some(m),
                Ok(Some(_)) => "That mod belongs to another game.".into(),
                Ok(None) => "Mod not found.".into(),
                Err(error) => error.to_string(),
            };
            result.failures.push(RemoveModFailure { mod_id, reason });
            None
        })
        .collect()
}

fn delete_staging_dir(dir: &Path, root: &Path) -> CmdResult<()> {
    // Installations use a dedicated child of the staging root for each mod.
    if dir.file_name().is_none() || dir.parent() != Some(root) {
        return Err(CmdError::user("The mod folder is outside Firefellow's staging folders."));
    }
    match dir.symlink_metadata() {
        Ok(meta) => {
            // Compare where the folder really is: Windows drops a trailing space
            // or dot from a folder name, so an older record can differ from the
            // folder on disk by exactly that.
            let real = dir.canonicalize()?;
            if !meta.is_dir() || real.parent() != Some(root.canonicalize()?.as_path()) {
                return Err(CmdError::user("The mod folder is no longer a Firefellow staging folder."));
            }
            std::fs::remove_dir_all(&real)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_mod(ctx: State<'_, Ctx>, mod_id: ModId) -> CmdResult<()> {
    let result = remove_mod_batch(ctx.inner(), vec![mod_id]).await?;
    if let Some(failure) = result.failures.into_iter().next() {
        return Err(CmdError::user(failure.reason));
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_mods(ctx: State<'_, Ctx>, mod_ids: Vec<ModId>) -> CmdResult<RemoveModsResult> {
    remove_mod_batch(ctx.inner(), mod_ids).await
}

pub(crate) async fn remove_mod_batch(ctx: &Ctx, mod_ids: Vec<ModId>) -> CmdResult<RemoveModsResult> {
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let mut result = RemoveModsResult::default();
    let mods = mods_to_remove(&ctx.store(), &active.def.id, mod_ids, &mut result);
    if mods.is_empty() {
        return Ok(result);
    }

    // Reconcile the game folder once using Hearth's ownership manifest before
    // touching staging. Deleting each record also removes its rows in all profiles.
    let ids = mods.iter().map(|m| m.id).collect();
    match crate::deploy::run_locked_excluding(ctx, &active, ids).await {
        Ok(summary) => result.deployment = Some(summary),
        Err(error) => {
            let reason = format!("Firefellow couldn't update the game folder. {error}");
            result.failures.extend(mods.iter().map(|m| RemoveModFailure {
                mod_id: m.id,
                reason: reason.clone(),
            }));
            return Ok(result);
        }
    }

    let worker = ctx.clone();
    let result = blocking(move || {
        let mut disabled = Vec::new();
        for m in mods {
            let mod_id = m.id;
            match delete_staging_dir(&m.staging_dir, &active.staging_root) {
                Ok(()) => result.removed.push(mod_id),
                Err(error) => {
                    disabled.push(mod_id);
                    result.failures.push(RemoveModFailure {
                        mod_id,
                        reason: format!("Couldn't delete the staged files. {error}"),
                    });
                }
            }
        }
        if let Err(error) = worker.store().finish_mod_removal(active.profile, &result.removed, &disabled) {
            let reason = format!("Firefellow couldn't update the mod list. {error}");
            result.failures.extend(result.removed.drain(..).map(|mod_id| RemoveModFailure {
                mod_id,
                reason: reason.clone(),
            }));
        }
        Ok(result)
    })
    .await?;
    for id in &result.removed {
        lock(&ctx.stats).remove(id);
        lock(&ctx.conflicts).remove(id);
        crate::health::forget_mod(ctx, *id);
    }
    let worker = ctx.clone();
    tauri::async_runtime::spawn(async move { crate::health::check_setup(&worker).await });
    Ok(result)
}

/// How many files each conflict group lists; the rest is only counted.
const CONFLICT_FILES_SHOWN: usize = 20;

/// Groups `id`'s shared files by the other mod, in list order. A file this mod
/// wins is listed under every mod it beats. A file it loses is listed under
/// the mod whose copy is deployed. Mods missing from `mods` are left out.
fn conflict_groups<'a>(
    id: ModId,
    files: impl Iterator<Item = &'a SharedFile>,
    mods: &HashMap<ModId, (String, i64)>,
    shown: usize,
) -> Vec<ModConflictGroup> {
    let mut groups: HashMap<(ModId, bool), Vec<&str>> = HashMap::new();
    for file in files {
        if file.winner == id {
            for loser in &file.losers {
                groups.entry((*loser, true)).or_default().push(&file.path);
            }
        } else if file.losers.contains(&id) {
            groups.entry((file.winner, false)).or_default().push(&file.path);
        }
    }
    let mut out: Vec<(i64, ModConflictGroup)> = groups
        .into_iter()
        .filter_map(|((other, wins), mut paths)| {
            let (name, priority) = mods.get(&other)?;
            paths.sort_by_cached_key(|path| path.to_lowercase());
            Some((*priority, ModConflictGroup {
                other_id: other,
                other_name: name.clone(),
                wins,
                total: paths.len() as u64,
                files: paths.into_iter().take(shown).map(str::to_owned).collect(),
            }))
        })
        .collect();
    out.sort_by_key(|(priority, group)| (*priority, group.other_id, group.wins));
    out.into_iter().map(|(_, group)| group).collect()
}

/// The files `mod_id` shares with other enabled mods and who wins each, from
/// the last deployment plan. Reads nothing from the game folder.
#[tauri::command]
pub async fn mod_conflicts(ctx: State<'_, Ctx>, mod_id: ModId) -> CmdResult<Vec<ModConflictGroup>> {
    let active = ctx.active()?;
    let mods = ctx.store().mods_for_game(&active.def.id)?;
    let priorities: HashMap<ModId, i64> =
        ctx.store().profile_mods(active.profile)?.into_iter().map(|row| (row.mod_id, row.priority)).collect();
    let mods: HashMap<ModId, (String, i64)> = mods
        .into_iter()
        .map(|m| {
            let priority = priorities.get(&m.id).copied().unwrap_or(i64::MAX);
            (m.id, (m.name, priority))
        })
        .collect();
    let conflicts = lock(&ctx.conflicts);
    Ok(conflict_groups(mod_id, conflicts.files_for(mod_id), &mods, CONFLICT_FILES_SHOWN))
}

#[tauri::command]
pub fn open_mod_folder(ctx: State<'_, Ctx>, mod_id: ModId) -> CmdResult<()> {
    let m = ctx.store().mod_by_id(mod_id)?.ok_or_else(|| CmdError::user("Mod not found."))?;
    ctx.app
        .opener()
        .open_path(m.staging_dir.display().to_string(), None::<&str>)
        .map_err(|e| CmdError::user(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{DeployTarget, store::NewMod};

    fn shared(path: &str, winner: ModId, losers: &[ModId]) -> SharedFile {
        SharedFile { path: path.into(), winner, losers: losers.to_vec() }
    }

    #[test]
    fn conflict_details_group_by_other_mod_in_list_order() {
        // Armor (1) is top, Retexture (2) middle, Patch (3) bottom: lower wins.
        let mods: HashMap<ModId, (String, i64)> =
            [(1, ("Armor", 0)), (2, ("Retexture", 1)), (3, ("Patch", 2))]
                .into_iter()
                .map(|(id, (name, priority))| (id, (name.to_string(), priority)))
                .collect();
        let mut conflicts = crate::ctx::Conflicts::default();
        conflicts.add(shared("Data/textures/iron.dds", 3, &[1, 2]));
        for i in (0..25).rev() {
            conflicts.add(shared(&format!("Data/meshes/m{i:02}.nif"), 2, &[1]));
        }
        conflicts.add(shared("Data/other.esp", 3, &[9]));
        assert_eq!(conflicts.get(&1).unwrap().overwritten_by, 26);
        assert_eq!(conflicts.get(&3).unwrap().overwrites, 2);

        let armor = conflict_groups(1, conflicts.files_for(1), &mods, 3);
        assert_eq!(armor, [
            ModConflictGroup {
                other_id: 2,
                other_name: "Retexture".into(),
                wins: false,
                total: 25,
                files: vec!["Data/meshes/m00.nif".into(), "Data/meshes/m01.nif".into(), "Data/meshes/m02.nif".into()],
            },
            ModConflictGroup {
                other_id: 3,
                other_name: "Patch".into(),
                wins: false,
                total: 1,
                files: vec!["Data/textures/iron.dds".into()],
            },
        ]);

        // The winner lists the file under every mod it beats; a mod that is
        // no longer installed (9) is left out.
        let patch = conflict_groups(3, conflicts.files_for(3), &mods, 3);
        assert_eq!(patch.iter().map(|g| (g.other_id, g.wins, g.total)).collect::<Vec<_>>(), [(1, true, 1), (2, true, 1)]);

        let retexture = conflict_groups(2, conflicts.files_for(2), &mods, 3);
        assert_eq!(retexture.iter().map(|g| (g.other_id, g.wins, g.total)).collect::<Vec<_>>(), [(1, true, 25), (3, false, 1)]);

        conflicts.remove(&3);
        assert!(conflict_groups(1, conflicts.files_for(1), &mods, 3).iter().all(|g| g.other_id == 2));
        conflicts.clear();
        assert!(conflicts.get(&1).is_none() && conflicts.files_for(1).next().is_none());
    }

    #[test]
    fn bulk_removal_reports_unknown_and_other_game_ids_once() {
        let store = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let install = |game: GameId| {
            store.insert_mod(&NewMod {
                game,
                name: "Example Mod".into(),
                version: None,
                author: None,
                source: None,
                staging_dir: "mods/example".into(),
                target: DeployTarget::ModDir,
                installed_at: 1,
                category_id: None,
            }).unwrap().id
        };
        let first = install(game.clone());
        let second = install(game.clone());
        let foreign = install(GameId::new("fallout4"));
        let mut result = RemoveModsResult::default();
        let mods = mods_to_remove(&store, &game, vec![first, -1, foreign, second, first, -1], &mut result);
        assert_eq!(mods.iter().map(|m| m.id).collect::<Vec<_>>(), [first, second]);
        assert_eq!(result.failures.len(), 2);
        assert_eq!(result.failures[0].mod_id, -1);
        assert_eq!(result.failures[0].reason, "Mod not found.");
        assert_eq!(result.failures[1].mod_id, foreign);
        assert_eq!(result.failures[1].reason, "That mod belongs to another game.");
    }

    #[cfg(windows)]
    #[test]
    fn staging_cleanup_finds_a_folder_recorded_with_a_trailing_space() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("staging");
        let real = root.join("Weapons Pack -");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("mod.archive"), "x").unwrap();
        // The record kept the space that Windows dropped when creating the folder.
        delete_staging_dir(&root.join("Weapons Pack - "), &root).unwrap();
        assert!(!real.exists());
        assert!(root.exists());
    }

    #[test]
    fn staging_cleanup_is_retryable_and_stays_inside_the_staging_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("staging");
        let stage = root.join("mod");
        let game = temp.path().join("game");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::create_dir(&game).unwrap();
        std::fs::write(game.join("original.txt"), "original").unwrap();

        assert!(delete_staging_dir(&game, &root).is_err());
        assert!(delete_staging_dir(&root, &root).is_err());
        delete_staging_dir(&stage, &root).unwrap();
        delete_staging_dir(&stage, &root).unwrap();
        assert!(!stage.exists());
        assert_eq!(std::fs::read_to_string(game.join("original.txt")).unwrap(), "original");
    }
}
