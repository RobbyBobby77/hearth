//! Kingdom Come: Deliverance II mod load order.
//!
//! `Mods/mod_order.txt` is a whitelist. The last line wins when two paks
//! contain the same path. Hearth writes that file from the profile's mod
//! priority (higher priority last) and from a dragged order. Workshop ids and
//! local folders Hearth did not deploy stay in the file so the whitelist does
//! not hide them. See the prior-art note in `ARCHITECTURE.md`.

use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::{ArchiveOverrideView, PluginView};
use crate::error::{CmdError, CmdResult};
use hearth_core::store::Store;
use hearth_core::{DeployTarget, GameId, ModId, ModRecord, ProfileId};
use hearth_core::kcd;
use hearth_deploy::{GeneratedFile, Manifest};
use hearth_health::{ArchiveOverride, Issue};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

const EXTERNAL: &str = "Not from a Firefellow mod";
const WORKSHOP: &str = "Steam Workshop";
const STEAM_APP: &str = "1771300";

pub fn setting_key(profile: ProfileId) -> String {
    format!("kingdom_come.mod_order.{profile}")
}

#[derive(Clone)]
struct Row {
    id: String,
    group: String,
    dir: Option<PathBuf>,
}

struct Staged {
    name: String,
    staging_dir: PathBuf,
    enabled: bool,
}

fn staged_mods(
    store: &Store, game: &GameId, profile: ProfileId, excluded: &HashSet<ModId>, replacement: Option<&ModRecord>,
) -> CmdResult<Vec<Staged>> {
    let mods = crate::deploy::mods_by_id(store, game, replacement)?;
    let mut rows = store.profile_mods(profile)?;
    rows.sort_by_key(|row| row.priority);
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let item = mods.get(&row.mod_id)?;
            item.staging_dir.is_dir().then(|| Staged {
                name: item.name.clone(),
                staging_dir: item.staging_dir.clone(),
                enabled: row.enabled && !excluded.contains(&row.mod_id),
            })
        })
        .collect())
}

fn previous_manifest(ctx: &AppCtx, active: &ActiveGame) -> Option<Manifest> {
    let path = ctx.paths.deploy_manifests().join(format!("{}.json", active.def.id));
    Manifest::load(&path).ok()
}

fn owned_folders(previous: Option<&Manifest>) -> HashSet<String> {
    let mut owned = HashSet::new();
    let Some(manifest) = previous else { return owned };
    for file in manifest.files() {
        if file.target != DeployTarget::GameRoot {
            continue;
        }
        let mut parts = file.rel_path.components();
        let Some(Component::Normal(top)) = parts.next() else { continue };
        if !top.eq_ignore_ascii_case("Mods") {
            continue;
        }
        let Some(Component::Normal(folder)) = parts.next() else { continue };
        if parts.next().is_none() {
            continue;
        }
        if let Some(name) = folder.to_str() {
            owned.insert(name.to_ascii_lowercase());
        }
    }
    owned
}

fn is_mod_order(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Normal(dir)) = parts.next() else { return false };
    let Some(Component::Normal(file)) = parts.next() else { return false };
    parts.next().is_none() && dir.eq_ignore_ascii_case("Mods") && file.eq_ignore_ascii_case("mod_order.txt")
}

/// True when the previous deploy still owns `Mods/mod_order.txt`. A player
/// edit marks the slot protected, and `files()` then omits it.
fn hearth_owns_unedited_order(previous: Option<&Manifest>) -> bool {
    let Some(manifest) = previous else { return false };
    manifest.files().any(|file| file.target == DeployTarget::GameRoot && is_mod_order(&file.rel_path))
        && !manifest.preserved().any(is_mod_order)
}

fn find_manifests(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 || out.len() >= 200 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            find_manifests(&entry.path(), out, depth + 1);
        } else if entry.file_name().to_string_lossy().eq_ignore_ascii_case("mod.manifest") {
            out.push(entry.path());
        }
    }
}

fn mods_in(dir: &Path, group: &str) -> Vec<Row> {
    let mut manifests = Vec::new();
    find_manifests(dir, &mut manifests, 0);
    manifests.sort();
    let mut rows = Vec::new();
    for manifest in manifests {
        let folder = manifest.parent().and_then(|path| path.file_name()).and_then(|name| name.to_str()).unwrap_or("");
        let info = kcd::read_manifest(&manifest);
        let id = info.as_ref().map(|info| info.id.clone()).filter(|id| !id.is_empty()).or_else(|| {
            let id = kcd::sanitize_mod_id(folder);
            (!id.is_empty() && id != "mods" && id != "data").then_some(id)
        });
        let Some(id) = id else { continue };
        let title = info.map(|info| info.name).filter(|name| !name.is_empty()).unwrap_or_else(|| folder.to_string());
        rows.push(Row {
            id,
            group: if group.is_empty() { title } else { group.to_string() },
            dir: manifest.parent().map(Path::to_path_buf),
        });
    }
    rows.sort_by(|left, right| left.id.cmp(&right.id));
    rows
}

fn has_user_cfg(dir: &Path) -> bool {
    let mut pending = vec![(dir.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = pending.pop() {
        if depth > 6 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                pending.push((entry.path(), depth + 1));
            } else if entry.file_name().to_string_lossy().eq_ignore_ascii_case("user.cfg") {
                return true;
            }
        }
    }
    false
}

fn workshop_dir(install: &Path) -> Option<PathBuf> {
    let parent = install.parent()?;
    if !parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("common")) {
        return None;
    }
    Some(parent.parent()?.join("workshop").join("content").join(STEAM_APP))
}

fn push_last(order: &mut Vec<String>, id: &str) {
    order.retain(|existing| existing != id);
    order.push(id.to_string());
}

struct Arranged {
    rows: Vec<Row>,
    staged: Vec<Staged>,
}

fn arrange(
    ctx: &AppCtx, active: &ActiveGame, excluded: &HashSet<ModId>, replacement: Option<&ModRecord>,
) -> CmdResult<Arranged> {
    let staged = staged_mods(&ctx.store(), &active.def.id, active.profile, excluded, replacement)?;
    let saved = ctx.store().get_setting::<Vec<String>>(&setting_key(active.profile))?;
    Ok(arrange_staged(&active.install.path, staged, previous_manifest(ctx, active).as_ref(), saved.as_deref()))
}

fn arrange_staged(install: &Path, staged: Vec<Staged>, previous: Option<&Manifest>, saved: Option<&[String]>) -> Arranged {
    let owned = owned_folders(previous);
    let mut by_id: HashMap<String, Row> = HashMap::new();
    let mut present = Vec::new();

    if let Some(root) = workshop_dir(install)
        && root.is_dir()
        && let Ok(entries) = std::fs::read_dir(&root)
    {
        let mut rows = Vec::new();
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && !kind.is_symlink() {
                rows.extend(mods_in(&entry.path(), WORKSHOP));
            }
        }
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        for row in rows {
            push_last(&mut present, &row.id);
            by_id.entry(row.id.clone()).or_insert(row);
        }
    }

    let mods_dir = install.join("Mods");
    if mods_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(&mods_dir)
    {
        let mut rows = Vec::new();
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if !kind.is_dir() || kind.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if owned.contains(&name) {
                continue;
            }
            rows.extend(mods_in(&entry.path(), EXTERNAL));
        }
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        for row in rows {
            push_last(&mut present, &row.id);
            by_id.entry(row.id.clone()).or_insert(row);
        }
    }

    let mut disabled = Vec::new();
    let mut managed = Vec::new();
    for item in &staged {
        let found = mods_in(&item.staging_dir, &item.name);
        if item.enabled {
            for row in found {
                if !managed.iter().any(|id| id == &row.id) {
                    managed.push(row.id.clone());
                }
                push_last(&mut present, &row.id);
                by_id.insert(row.id.clone(), row);
            }
        } else {
            disabled.extend(found.into_iter().map(|row| row.id));
        }
    }

    let on_disk = std::fs::read_to_string(install.join("Mods").join("mod_order.txt")).unwrap_or_default();
    let ids = kcd::merge_load_order(
        saved,
        &on_disk,
        hearth_owns_unedited_order(previous),
        &present,
        &managed,
        &disabled,
    );
    let rows = ids
        .into_iter()
        .map(|id| by_id.remove(&id).unwrap_or(Row { id: id.clone(), group: EXTERNAL.into(), dir: None }))
        .collect();
    Arranged { rows, staged }
}

fn label<'a>(rows: &'a [Row], id: &'a str) -> &'a str {
    rows.iter().find(|row| row.id == id).map(|row| row.group.as_str()).unwrap_or(id)
}

pub(crate) fn list(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<PluginView>> {
    let arranged = arrange(ctx, active, &HashSet::new(), None)?;
    let loaded: Vec<(String, BTreeMap<String, u64>, bool)> = arranged
        .rows
        .iter()
        .map(|row| {
            let (paths, unreadable) = row.dir.as_deref().map(hearth_health::read_pak_paths).unwrap_or_default();
            (row.id.clone(), paths, unreadable)
        })
        .collect();
    let refs: Vec<(&str, &BTreeMap<String, u64>)> = loaded.iter().map(|(id, paths, _)| (id.as_str(), paths)).collect();
    let pairs = hearth_health::pak_pairs(&refs);
    Ok(arranged
        .rows
        .iter()
        .zip(&loaded)
        .enumerate()
        .map(|(index, (row, (_, _, unreadable)))| PluginView {
            key: Some(row.id.clone()),
            name: row.id.clone(),
            active: true,
            is_master: false,
            is_light: false,
            is_medium: false,
            masters: Vec::new(),
            missing_masters: Vec::new(),
            locked: false,
            load_index: Some((index + 1).to_string()),
            group: Some(row.group.clone()),
            overrides: pairs
                .iter()
                .filter(|pair| pair.winner == row.id)
                .map(|pair| ArchiveOverrideView { name: label(&arranged.rows, &pair.loser).to_string(), count: pair.files })
                .collect(),
            unreadable: *unreadable,
        })
        .collect())
}

pub(crate) fn store_user_order(ctx: &AppCtx, active: &ActiveGame, names: &[String]) -> CmdResult<()> {
    let arranged = arrange(ctx, active, &HashSet::new(), None)?;
    let mut have: Vec<_> = arranged.rows.iter().map(|row| row.id.clone()).collect();
    let want: Vec<String> = names.iter().map(|name| kcd::sanitize_mod_id(name)).filter(|id| !id.is_empty()).collect();
    let mut want_sorted = want.clone();
    have.sort();
    want_sorted.sort();
    if have != want_sorted {
        return Err(CmdError::user("The mod list changed. Refresh and try again."));
    }
    ctx.store().set_setting(&setting_key(active.profile), &want)?;
    Ok(())
}

/// `Mods/mod_order.txt` for this deploy. Omitted when no managed mod has an
/// id, so a `user.cfg`-only mod does not take over a file the player wrote.
pub(crate) fn order_file(
    ctx: &AppCtx,
    active: &ActiveGame,
    dir: &Path,
    excluded: &HashSet<ModId>,
    replacement: Option<&ModRecord>,
) -> CmdResult<Option<GeneratedFile>> {
    let arranged = arrange(ctx, active, excluded, replacement)?;
    let Some(text) = order_text(&arranged) else { return Ok(None) };
    std::fs::create_dir_all(dir)?;
    let source = dir.join("mod_order.txt");
    // Drop our directory entry first. Rewriting a hardlinked source would
    // change the copy already in the game folder.
    if source.exists() {
        std::fs::remove_file(&source)?;
    }
    std::fs::write(&source, text.as_bytes())?;
    Ok(Some(GeneratedFile {
        rel_path: PathBuf::from("Mods/mod_order.txt"),
        target: DeployTarget::GameRoot,
        source,
    }))
}

fn order_text(arranged: &Arranged) -> Option<String> {
    let managed = arranged.staged.iter().filter(|item| item.enabled).any(|item| !mods_in(&item.staging_dir, &item.name).is_empty());
    if !managed {
        return None;
    }
    let ids: Vec<String> = arranged.rows.iter().map(|row| row.id.clone()).collect();
    kcd::order_text(&ids)
}

pub(crate) fn setup_issues(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<Issue>> {
    let arranged = arrange(ctx, active, &HashSet::new(), None)?;
    let mut ids: HashMap<String, Vec<String>> = HashMap::new();
    let mut cfg_names = Vec::new();
    for item in arranged.staged.iter().filter(|item| item.enabled) {
        let mut seen = HashSet::new();
        for row in mods_in(&item.staging_dir, &item.name) {
            if seen.insert(row.id.clone()) {
                ids.entry(row.id).or_default().push(item.name.clone());
            }
        }
        if has_user_cfg(&item.staging_dir) {
            cfg_names.push(item.name.clone());
        }
    }
    let groups: Vec<(String, Vec<String>)> = ids.into_iter().collect();
    let mut issues = hearth_health::duplicate_mod_id_issues(&groups);
    let loaded: Vec<(String, BTreeMap<String, u64>)> = arranged
        .rows
        .iter()
        .map(|row| {
            let paths = row.dir.as_deref().map(hearth_health::read_pak_paths).map(|(paths, _)| paths).unwrap_or_default();
            (row.id.clone(), paths)
        })
        .collect();
    let refs: Vec<(&str, _)> = loaded.iter().map(|(id, paths)| (id.as_str(), paths)).collect();
    let named: Vec<ArchiveOverride> = hearth_health::pak_pairs(&refs)
        .into_iter()
        .map(|pair| ArchiveOverride {
            winner: label(&arranged.rows, &pair.winner).to_string(),
            loser: label(&arranged.rows, &pair.loser).to_string(),
            files: pair.files,
        })
        .collect();
    issues.extend(hearth_health::pak_override_issues(&named));
    let cfg: Vec<&str> = cfg_names.iter().map(String::as_str).collect();
    issues.extend(hearth_health::user_cfg_issues(&cfg));
    Ok(issues)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::store::NewMod;
    use hearth_core::ProfileMod;

    fn stage(dir: &Path, id: &str) {
        let folder = dir.join("Mods").join("example");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("mod.manifest"),
            format!("<?xml version=\"1.0\"?><kcd_mod><info><name>Example</name><modid>{id}</modid></info></kcd_mod>"),
        )
        .unwrap();
    }

    #[test]
    fn an_update_writes_the_new_versions_mod_id() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("Game");
        std::fs::create_dir_all(&install).unwrap();
        let (old_dir, new_dir) = (temp.path().join("old"), temp.path().join("new"));
        stage(&old_dir, "example_v1");
        stage(&new_dir, "example_v2");
        let game = GameId::new("kingdomcomedeliverance2");
        let store = Store::open_in_memory().unwrap();
        let profile = store.create_profile(&game, "Default").unwrap().id;
        let old = store.insert_mod(&NewMod {
            game: game.clone(),
            name: "Example".into(),
            version: Some("1.0".into()),
            author: None,
            source: None,
            staging_dir: old_dir,
            target: DeployTarget::GameRoot,
            installed_at: 1,
            category_id: None,
        }).unwrap();
        store.set_profile_mod(&ProfileMod { profile, mod_id: old.id, enabled: true, priority: 0 }).unwrap();
        // The update deploys before the database has the new version.
        let new = ModRecord { staging_dir: new_dir, version: Some("2.0".into()), ..old };

        let text = |replacement: Option<&ModRecord>| {
            let staged = staged_mods(&store, &game, profile, &HashSet::new(), replacement).unwrap();
            order_text(&arrange_staged(&install, staged, None, None)).unwrap()
        };
        assert_eq!(text(None), "example_v1");
        assert_eq!(text(Some(&new)), "example_v2");
    }
}
