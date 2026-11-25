//! Installed mods within the active profile.

use crate::ctx::{AppCtx, ConflictStats, Ctx, ModStats, blocking, lock};
use crate::dto::{ModView, NexusLinkView};
use crate::error::{CmdError, CmdResult};
use hearth_core::{Category, CategoryKind, ModId, ModRecord, ModSource, ProfileId, ProfileMod, UNCATEGORIZED_NAME};
use rayon::prelude::*;
use std::collections::HashMap;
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

#[tauri::command]
pub fn set_mod_enabled(ctx: State<'_, Ctx>, mod_id: ModId, enabled: bool) -> CmdResult<()> {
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

/// Which mods were on before "Disable all", per profile, so "Restore" turns
/// exactly those back on (not mods the user had deliberately left off).
fn disabled_snapshot_key(profile: hearth_core::ProfileId) -> String {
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
pub fn reorder_mods(ctx: State<'_, Ctx>, order: Vec<ModId>) -> CmdResult<()> {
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

/// Removes a mod: purge-safe because the UI redeploys right after, and the
/// deployer only removes files it can prove are still its own links.
#[tauri::command]
pub async fn remove_mod(ctx: State<'_, Ctx>, mod_id: ModId) -> CmdResult<()> {
    let ctx = ctx.inner().clone();
    let _guard = ctx.deploy_lock.lock().await;
    let active = ctx.active()?;
    let m = ctx.store().mod_by_id(mod_id)?.ok_or_else(|| CmdError::user("Mod not found."))?;
    if m.game != active.def.id {
        return Err(CmdError::user("That mod belongs to another game."));
    }
    // Disable everywhere and redeploy first so nothing in the game folder still
    // links into the staging folder we're about to delete.
    {
        let store = ctx.store();
        for p in store.profiles(&m.game)? {
            if let Some(mut row) = store.profile_mods(p.id)?.into_iter().find(|r| r.mod_id == mod_id) {
                row.enabled = false;
                store.set_profile_mod(&row)?;
            }
        }
    }
    crate::deploy::run_locked(&ctx, &active, None).await?;
    ctx.store().delete_mod(mod_id)?;
    lock(&ctx.stats).remove(&mod_id);
    lock(&ctx.conflicts).remove(&mod_id);
    crate::health::forget_mod(&ctx, mod_id);
    let dir = m.staging_dir.clone();
    let root = active.staging_root.clone();
    blocking(move || {
        // Only ever delete inside this game's staging root.
        if dir.starts_with(&root) && dir != root && dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn open_mod_folder(ctx: State<'_, Ctx>, mod_id: ModId) -> CmdResult<()> {
    let m = ctx.store().mod_by_id(mod_id)?.ok_or_else(|| CmdError::user("Mod not found."))?;
    ctx.app
        .opener()
        .open_path(m.staging_dir.display().to_string(), None::<&str>)
        .map_err(|e| CmdError::user(e.to_string()))
}
