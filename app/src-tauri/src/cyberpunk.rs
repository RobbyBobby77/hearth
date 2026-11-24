//! Cyberpunk 2077 archive load order.
//!
//! The page lists `archive/pc/mod/*.archive` in the order the game loads them.
//! A saved order lives in the profile settings. Deployment writes
//! `modlist.txt` only when that order is not already ASCII. See the prior-art
//! note in `ARCHITECTURE.md`.

use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::{ArchiveOverrideView, PluginView};
use crate::error::{CmdError, CmdResult};
use hearth_core::{ModId, ProfileId};
use hearth_deploy::{DeployMod, GeneratedFile, Manifest};
use hearth_health::Issue;
use hearth_redarchive::{ArchiveEntry, resolve_order};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

const EXTERNAL: &str = "Not from a Hearth mod";

pub fn setting_key(profile: ProfileId) -> String {
    format!("red_engine.archive_order.{profile}")
}

#[derive(Clone)]
struct Present {
    name: String,
    owner: String,
    path: PathBuf,
}

/// Archives the next deploy will leave in `archive/pc/mod`, winners last.
fn present_archives(mods: &[DeployMod], game_root: &Path, previous: Option<&Manifest>) -> Vec<Present> {
    let mut by_name: HashMap<String, Present> = HashMap::new();
    for item in mods {
        let dir = item.staging_dir.join("archive").join("pc").join("mod");
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            if !is_archive(&name) || !entry.path().is_file() {
                continue;
            }
            by_name.insert(name.to_lowercase(), Present { name, owner: item.name.clone(), path: entry.path() });
        }
    }
    let owned = owned_archives(previous);
    let dir = game_root.join("archive").join("pc").join("mod");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            let key = name.to_lowercase();
            if !is_archive(&name) || by_name.contains_key(&key) || owned.contains(&key) || !entry.path().is_file() {
                continue;
            }
            by_name.insert(key, Present { name, owner: EXTERNAL.into(), path: entry.path() });
        }
    }
    let mut archives: Vec<_> = by_name.into_values().collect();
    archives.sort_by(|left, right| left.name.cmp(&right.name));
    archives
}

fn owned_archives(previous: Option<&Manifest>) -> HashSet<String> {
    previous
        .into_iter()
        .flat_map(Manifest::files)
        .filter_map(|file| archive_file_name(&file.rel_path))
        .map(|name| name.to_lowercase())
        .collect()
}

fn archive_file_name(rel: &Path) -> Option<&str> {
    let parts: Vec<_> = rel.components().collect();
    if parts.len() != 4 {
        return None;
    }
    let normal = |component: &Component, expected: &str| matches!(component, Component::Normal(text) if text.eq_ignore_ascii_case(expected));
    if normal(&parts[0], "archive") && normal(&parts[1], "pc") && normal(&parts[2], "mod") {
        rel.file_name().and_then(|name| name.to_str()).filter(|name| is_archive(name))
    } else {
        None
    }
}

fn is_archive(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("archive"))
}

fn saved_order(ctx: &AppCtx, profile: ProfileId) -> CmdResult<Option<Vec<String>>> {
    Ok(ctx.store().get_setting(&setting_key(profile))?)
}

fn explicit_order(ctx: &AppCtx, profile: ProfileId, game_root: &Path) -> CmdResult<Option<Vec<String>>> {
    if let Some(saved) = saved_order(ctx, profile)? {
        return Ok(Some(saved));
    }
    let path = game_root.join("archive").join("pc").join("mod").join("modlist.txt");
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(hearth_redarchive::parse_modlist(&text))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Ok(None),
    }
}

struct Ordered {
    archives: Vec<Present>,
}

fn ordered(ctx: &AppCtx, active: &ActiveGame, mods: &[DeployMod], previous: Option<&Manifest>) -> CmdResult<Ordered> {
    let archives = present_archives(mods, &active.install.path, previous);
    let names: Vec<String> = archives.iter().map(|archive| archive.name.clone()).collect();
    let persisted = saved_order(ctx, active.profile)?;
    let explicit = if persisted.is_some() {
        persisted.clone()
    } else {
        explicit_order(ctx, active.profile, &active.install.path)?
    };
    let order = resolve_order(explicit.as_deref(), &names);
    let by_name: HashMap<_, _> = archives.into_iter().map(|archive| (archive.name.to_lowercase(), archive)).collect();
    let archives = order
        .iter()
        .filter_map(|name| by_name.get(&name.to_lowercase()).cloned())
        .collect();
    Ok(Ordered { archives })
}

fn enabled_mods(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<DeployMod>> {
    let store = ctx.store();
    let mods: HashMap<ModId, _> = store.mods_for_game(&active.def.id)?.into_iter().map(|item| (item.id, item)).collect();
    let mut rows = store.profile_mods(active.profile)?;
    rows.sort_by_key(|row| row.priority);
    Ok(rows
        .into_iter()
        .filter(|row| row.enabled)
        .filter_map(|row| mods.get(&row.mod_id))
        .filter(|item| item.staging_dir.is_dir())
        .map(|item| DeployMod {
            id: item.id,
            name: item.name.clone(),
            staging_dir: item.staging_dir.clone(),
            target: item.target,
        })
        .collect())
}

fn load_manifest(ctx: &AppCtx, active: &ActiveGame) -> Option<Manifest> {
    let path = ctx.paths.deploy_manifests().join(format!("{}.json", active.def.id));
    Manifest::load(&path).ok()
}

pub(crate) fn list(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<PluginView>> {
    let mods = enabled_mods(ctx, active)?;
    let previous = load_manifest(ctx, active);
    let ordered = ordered(ctx, active, &mods, previous.as_ref())?;
    let entries = read_entries(&ordered.archives);
    let overrides = hearth_redarchive::archive_overrides(&entries);
    Ok(ordered
        .archives
        .iter()
        .zip(entries)
        .zip(overrides)
        .enumerate()
        .map(|(index, ((archive, entry), wins))| PluginView {
            key: Some(archive.name.clone()),
            name: archive.name.clone(),
            active: true,
            is_master: false,
            is_light: false,
            is_medium: false,
            masters: Vec::new(),
            missing_masters: Vec::new(),
            locked: false,
            load_index: Some((index + 1).to_string()),
            group: Some(archive.owner.clone()),
            overrides: wins
                .into_iter()
                .map(|row| ArchiveOverrideView { name: row.owner, count: row.count })
                .collect(),
            unreadable: entry.hashes.is_empty() && !readable(&archive.path),
        })
        .collect())
}

fn readable(path: &Path) -> bool {
    hearth_redarchive::read_archive(path).is_ok()
}

fn read_entries(archives: &[Present]) -> Vec<ArchiveEntry> {
    archives
        .iter()
        .map(|archive| ArchiveEntry {
            name: archive.name.clone(),
            owner: archive.owner.clone(),
            hashes: hearth_redarchive::read_archive(&archive.path).unwrap_or_default(),
        })
        .collect()
}

/// Saves a dragged order. ASCII order deletes the setting so the next deploy
/// removes `modlist.txt`.
pub(crate) fn store_user_order(ctx: &AppCtx, active: &ActiveGame, names: &[String]) -> CmdResult<()> {
    let mods = enabled_mods(ctx, active)?;
    let previous = load_manifest(ctx, active);
    let present = present_archives(&mods, &active.install.path, previous.as_ref());
    let mut have: Vec<_> = present.iter().map(|archive| archive.name.clone()).collect();
    let mut want = names.to_vec();
    have.sort();
    want.sort();
    if have != want {
        return Err(CmdError::user("The archive list changed. Refresh and try again."));
    }
    let key = setting_key(active.profile);
    let store = ctx.store();
    if hearth_redarchive::is_default_order(names) {
        store.delete_setting(&key)?;
    } else {
        store.set_setting(&key, &names)?;
    }
    Ok(())
}

/// A collection's archive list. Missing names are filled in on deploy.
pub(crate) fn store_explicit_order(ctx: &AppCtx, profile: ProfileId, names: &[String]) -> CmdResult<()> {
    ctx.store().set_setting(&setting_key(profile), &names)?;
    Ok(())
}

/// The `modlist.txt` to deploy, when a saved order is not the ASCII default.
pub(crate) fn modlist_file(
    ctx: &AppCtx,
    profile: ProfileId,
    game_root: &Path,
    dir: &Path,
    mods: &[DeployMod],
    previous: Option<&Manifest>,
) -> CmdResult<Option<GeneratedFile>> {
    let Some(saved) = saved_order(ctx, profile)? else {
        return Ok(None);
    };
    let archives = present_archives(mods, game_root, previous);
    let names: Vec<String> = archives.iter().map(|archive| archive.name.clone()).collect();
    let order = resolve_order(Some(&saved), &names);
    let Some(text) = hearth_redarchive::modlist_text(&order) else {
        return Ok(None);
    };
    std::fs::create_dir_all(dir)?;
    let source = dir.join("modlist.txt");
    // Drop our directory entry first. Rewriting a hardlinked source would
    // change the copy already in the game folder.
    if source.exists() {
        std::fs::remove_file(&source)?;
    }
    std::fs::write(&source, text.as_bytes())?;
    Ok(Some(GeneratedFile {
        rel_path: PathBuf::from("archive/pc/mod/modlist.txt"),
        target: hearth_core::DeployTarget::ModDir,
        source,
    }))
}

pub(crate) fn override_issues(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<Issue>> {
    let mods = enabled_mods(ctx, active)?;
    let previous = load_manifest(ctx, active);
    let ordered = ordered(ctx, active, &mods, previous.as_ref())?;
    let pairs = hearth_redarchive::mod_overrides(&read_entries(&ordered.archives))
        .into_iter()
        .map(|pair| hearth_health::ArchiveOverride {
            winner: pair.winner,
            loser: pair.loser,
            files: pair.count,
        })
        .collect::<Vec<_>>();
    Ok(hearth_health::archive_override_issues(&pairs))
}
