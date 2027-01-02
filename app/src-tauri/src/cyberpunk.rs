//! Cyberpunk 2077 archive load order.
//!
//! The page lists `archive/pc/mod/*.archive` in the order the game loads them.
//! A saved order lives in the profile settings. Deployment writes
//! `modlist.txt` only when that order is not already ASCII. See the prior-art
//! note in `ARCHITECTURE.md`.

use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::{ArchiveOverrideView, PluginView};
use crate::error::{CmdError, CmdResult};
use hearth_core::ProfileId;
use hearth_deploy::{DeployMod, GeneratedFile, Manifest};
use hearth_health::Issue;
use hearth_redarchive::{ArchiveEntry, resolve_order};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

const MAX_MODLIST_BYTES: u64 = 1024 * 1024;
const MAX_SCAN_HASHES: usize = 2_000_000;
const EXTERNAL: &str = "Not from a Firefellow mod";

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
    let dir = hearth_games::game_path(game_root, "archive/pc/mod");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            let key = name.to_lowercase();
            if !is_archive(&name) || !entry.path().is_file() {
                continue;
            }
            if let Some(archive) = by_name.get_mut(&key) {
                if cfg!(target_os = "linux") {
                    archive.name = name;
                }
                continue;
            }
            if owned.contains(&key) {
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

fn disk_order(game_root: &Path) -> Option<Vec<String>> {
    let path = hearth_games::game_path(game_root, "archive/pc/mod/modlist.txt");
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_MODLIST_BYTES + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_MODLIST_BYTES).then(|| hearth_redarchive::parse_modlist(&text))
}

fn deployed_archives(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<Present>> {
    let previous = load_manifest(ctx, active);
    let names: HashMap<_, _> = ctx.store().mods_for_game(&active.def.id)?
        .into_iter().map(|record| (record.id, record.name)).collect();
    let owners: HashMap<_, _> = previous.iter().flat_map(Manifest::files)
        .filter_map(|file| Some((archive_file_name(&file.rel_path)?.to_lowercase(), names.get(&file.mod_id)?)))
        .collect();
    let root = &active.install.path;
    let mut archives = present_archives(&[], root, None);
    for archive in &mut archives {
        if let Some(name) = owners.get(&archive.name.to_lowercase()) {
            archive.owner = (*name).clone();
        }
    }
    let present: Vec<_> = archives.iter().map(|archive| archive.name.clone()).collect();
    let order = resolve_order(disk_order(root).as_deref(), &present);
    let mut by_name: HashMap<_, _> = archives.into_iter()
        .map(|archive| (archive.name.clone(), archive)).collect();
    Ok(order.iter().filter_map(|name| by_name.remove(name)).collect())
}

fn load_manifest(ctx: &AppCtx, active: &ActiveGame) -> Option<Manifest> {
    let path = ctx.paths.deploy_manifests().join(format!("{}.json", active.def.id));
    Manifest::load(&path).ok()
}

pub(crate) fn list(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<PluginView>> {
    let archives = deployed_archives(ctx, active)?;
    let (entries, unreadable) = read_entries(&archives);
    let overrides = hearth_redarchive::archive_overrides(&entries);
    Ok(archives
        .iter()
        .zip(unreadable)
        .zip(overrides)
        .enumerate()
        .map(|(index, ((archive, unreadable), wins))| PluginView {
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
            unreadable,
        })
        .collect())
}

fn read_entries(archives: &[Present]) -> (Vec<ArchiveEntry>, Vec<bool>) {
    let mut remaining = MAX_SCAN_HASHES;
    archives.iter().map(|archive| {
        let hashes = hearth_redarchive::read_archive_limited(&archive.path, remaining);
        let unreadable = hashes.is_err();
        let hashes = hashes.unwrap_or_default();
        remaining -= hashes.len();
        (ArchiveEntry {
            name: archive.name.clone(),
            owner: archive.owner.clone(),
            hashes,
        }, unreadable)
    }).unzip()
}

/// Saves a dragged order. ASCII order deletes the setting so the next deploy
/// removes `modlist.txt`.
pub(crate) fn store_user_order(ctx: &AppCtx, active: &ActiveGame, names: &[String]) -> CmdResult<()> {
    let present = deployed_archives(ctx, active)?;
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
) -> CmdResult<Option<(GeneratedFile, tempfile::NamedTempFile)>> {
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
    let mut source = tempfile::NamedTempFile::new_in(dir)?;
    source.write_all(text.as_bytes())?;
    let file = GeneratedFile {
        rel_path: PathBuf::from("archive/pc/mod/modlist.txt"),
        target: hearth_core::DeployTarget::ModDir,
        source: source.path().to_path_buf(),
    };
    Ok(Some((file, source)))

}

pub(crate) fn override_issues(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<Issue>> {
    let archives = deployed_archives(ctx, active)?;
    let (entries, _) = read_entries(&archives);
    let pairs = hearth_redarchive::mod_overrides(&entries)
        .into_iter()
        .map(|pair| hearth_health::ArchiveOverride {
            winner: pair.winner,
            loser: pair.loser,
            files: pair.count,
        })
        .collect::<Vec<_>>();
    Ok(hearth_health::archive_override_issues(&pairs))
}
