//! Elden Ring mod load order.
//!
//! Mod Engine 2 reads `Game/modengine2/config_eldenring.toml` and uses the
//! first enabled mod that has a file. Seamless Co-op stays in `Game/` and is
//! listed as `../SeamlessCoop/ersc.dll`. Hearth does not move those files
//! into `mod/`. See the prior-art note in `ARCHITECTURE.md`.

use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::{ArchiveOverrideView, PluginView};
use crate::error::{CmdError, CmdResult};
use hearth_core::elden;
use hearth_core::{DeployTarget, ModId, ModRecord, ProfileId};
use hearth_deploy::{GeneratedFile, Manifest};
use hearth_health::Issue;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const EXTERNAL: &str = "Not from a Firefellow mod";
const SEAMLESS_DLL: &str = "../SeamlessCoop/ersc.dll";
const OLD_SEAMLESS_DLL: &str = "../SeamlessCoop/elden_ring_seamless_coop.dll";

pub fn setting_key(profile: ProfileId) -> String {
    format!("elden_ring.mod_order.{profile}")
}

#[derive(Clone)]
struct Row {
    id: String,
    group: String,
    files: BTreeSet<String>,
}

struct Staged {
    name: String,
    priority: i64,
    rels: Vec<String>,
}

struct Arranged {
    rows: Vec<Row>,
    staged: Vec<Staged>,
}

pub(crate) fn list(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<PluginView>> {
    let arranged = arrange(ctx, active, &HashSet::new(), None, previous_manifest(ctx, active).as_ref())?;
    let loaded: Vec<(String, BTreeSet<String>)> = arranged
        .rows
        .iter()
        .map(|row| (row.id.clone(), row.files.clone()))
        .collect();
    let refs: Vec<(&str, &BTreeSet<String>)> = loaded.iter().map(|(id, files)| (id.as_str(), files)).collect();
    let pairs = file_pairs(&refs);
    Ok(arranged
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| PluginView {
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
                .map(|pair| ArchiveOverrideView {
                    name: label(&arranged.rows, &pair.loser).to_string(),
                    count: pair.files,
                })
                .collect(),
            unreadable: false,
        })
        .collect())
}

pub(crate) fn store_user_order(ctx: &AppCtx, active: &ActiveGame, names: &[String]) -> CmdResult<()> {
    let arranged = arrange(ctx, active, &HashSet::new(), None, previous_manifest(ctx, active).as_ref())?;
    let mut have: Vec<_> = arranged.rows.iter().map(|row| row.id.clone()).collect();
    let want: Vec<String> = names.iter().filter_map(|name| folder_id(name)).collect();
    let mut want_sorted = want.clone();
    have.sort();
    want_sorted.sort();
    if have != want_sorted {
        return Err(CmdError::user("The mod list changed. Refresh and try again."));
    }
    ctx.store().set_setting(&setting_key(active.profile), &want)?;
    Ok(())
}

/// `Game/modengine2/config_eldenring.toml` for this deploy. Omitted when no
/// enabled mod contributes an asset folder, a Seamless dll, or a DLL that
/// belongs in `external_dlls`, so installing Mod Engine 2 itself does not
/// replace a config the player already has.
pub(crate) fn order_file(
    ctx: &AppCtx,
    active: &ActiveGame,
    dir: &Path,
    excluded: &HashSet<ModId>,
    replacement: Option<&ModRecord>,
    previous: Option<&Manifest>,
) -> CmdResult<Option<GeneratedFile>> {
    let arranged = arrange(ctx, active, excluded, replacement, previous)?;
    let dlls = staged_dlls(&arranged.staged);
    let seamless_mod = arranged.staged.iter().any(|item| {
        item.rels.iter().any(|rel| is_seamless_file(rel))
    });
    let hearth_assets = arranged.staged.iter().any(|item| {
        item.rels.iter().any(|rel| mod_asset(rel).is_some())
    });
    if !hearth_assets && dlls.is_empty() && !seamless_mod {
        return Ok(None);
    }
    let seamless = seamless_path(active, &arranged.staged, previous);
    let ids: Vec<String> = arranged.rows.iter().filter(|row| !row.files.is_empty()).map(|row| row.id.clone()).collect();
    let external = merge_dlls(active, previous, &dlls, seamless.as_deref());
    let text = elden::config_text(&ids, &external);
    std::fs::create_dir_all(dir)?;
    let source = dir.join("config_eldenring.toml");
    if source.exists() {
        std::fs::remove_file(&source)?;
    }
    std::fs::write(&source, text.as_bytes())?;
    Ok(Some(GeneratedFile {
        rel_path: PathBuf::from("Game/modengine2/config_eldenring.toml"),
        target: DeployTarget::GameRoot,
        source,
    }))
}

pub(crate) fn setup_issues(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<Issue>> {
    let arranged = arrange(ctx, active, &HashSet::new(), None, previous_manifest(ctx, active).as_ref())?;
    let loaded: Vec<(String, BTreeSet<String>)> = arranged
        .rows
        .iter()
        .map(|row| (label(&arranged.rows, &row.id).to_string(), row.files.clone()))
        .collect();
    let refs: Vec<(&str, &BTreeSet<String>)> = loaded.iter().map(|(id, files)| (id.as_str(), files)).collect();
    let pairs: Vec<hearth_health::ArchiveOverride> = file_pairs(&refs)
        .into_iter()
        .map(|pair| hearth_health::ArchiveOverride {
            winner: pair.winner,
            loser: pair.loser,
            files: pair.files,
        })
        .collect();
    Ok(hearth_health::mod_file_override_issues(&pairs))
}

fn arrange(
    ctx: &AppCtx, active: &ActiveGame, excluded: &HashSet<ModId>, replacement: Option<&ModRecord>,
    previous: Option<&Manifest>,
) -> CmdResult<Arranged> {
    let staged = staged_mods(ctx, active, excluded, replacement)?;
    let (owned_folders, _, _) = owned(previous);
    let mut by_id: HashMap<String, Row> = HashMap::new();
    let mut present = Vec::new();

    let mut entries = Vec::new();
    for item in &staged {
        let mut folders: HashMap<String, BTreeSet<String>> = HashMap::new();
        for rel in &item.rels {
            if let Some((id, inside)) = mod_asset(rel) {
                folders.entry(id).or_default().insert(inside);
            }
        }
        let mut ids: Vec<_> = folders.keys().cloned().collect();
        ids.sort();
        for id in ids {
            entries.push((item.priority, id.clone(), folders.remove(&id).unwrap_or_default(), item.name.clone()));
        }
    }
    entries.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    for (_, id, files, group) in entries {
        if by_id.contains_key(&id) {
            continue;
        }
        present.push(id.clone());
        by_id.insert(id.clone(), Row { id, group, files });
    }

    let mod_root = hearth_games::game_path(&active.install.path, "Game/modengine2/mod");
    if mod_root.is_dir()
        && let Ok(dir) = std::fs::read_dir(&mod_root)
    {
        let mut external = Vec::new();
        for entry in dir.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if !kind.is_dir() || kind.is_symlink() {
                continue;
            }
            let raw = entry.file_name().to_string_lossy().to_string();
            if elden::is_content_dir(&raw) {
                continue;
            }
            let Some(id) = folder_id(&raw) else { continue };
            if owned_folders.contains(&id.to_ascii_lowercase()) || by_id.contains_key(&id) {
                continue;
            }
            let files = files_in(&entry.path());
            if files.is_empty() {
                continue;
            }
            external.push((id, files));
        }
        external.sort_by(|left, right| left.0.cmp(&right.0));
        for (id, files) in external {
            present.push(id.clone());
            by_id.insert(id.clone(), Row { id, group: EXTERNAL.into(), files });
        }
    }

    let explicit = explicit_ids(ctx, active)?;
    let ids = elden::resolve_order(&explicit, &present);
    let rows = ids
        .into_iter()
        .map(|id| by_id.remove(&id).unwrap_or(Row { id: id.clone(), group: EXTERNAL.into(), files: BTreeSet::new() }))
        .collect();
    Ok(Arranged { rows, staged })
}

fn staged_mods(
    ctx: &AppCtx, active: &ActiveGame, excluded: &HashSet<ModId>, replacement: Option<&ModRecord>,
) -> CmdResult<Vec<Staged>> {
    let store = ctx.store();
    let mods = crate::deploy::mods_by_id(&store, &active.def.id, replacement)?;
    let mut rows = store.profile_mods(active.profile)?;
    rows.sort_by_key(|row| std::cmp::Reverse(row.priority));
    Ok(rows
        .into_iter()
        .filter(|row| row.enabled && !excluded.contains(&row.mod_id))
        .filter_map(|row| {
            let item = mods.get(&row.mod_id)?;
            item.staging_dir.is_dir().then(|| Staged {
                name: item.name.clone(),
                rels: rel_files(&item.staging_dir),
                priority: row.priority,
            })
        })
        .collect())
}

fn previous_manifest(ctx: &AppCtx, active: &ActiveGame) -> Option<Manifest> {
    let path = ctx.paths.deploy_manifests().join(format!("{}.json", active.def.id));
    Manifest::load(&path).ok()
}

fn owned(previous: Option<&Manifest>) -> (HashSet<String>, HashSet<String>, bool) {
    let mut folders = HashSet::new();
    let mut dlls = HashSet::new();
    let mut seamless = false;
    let Some(manifest) = previous else { return (folders, dlls, seamless) };
    for file in manifest.files() {
        if file.target != DeployTarget::GameRoot {
            continue;
        }
        let rel = file.rel_path.to_string_lossy().replace('\\', "/");
        let parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
        if parts.len() >= 5
            && parts[0].eq_ignore_ascii_case("Game")
            && parts[1].eq_ignore_ascii_case("modengine2")
            && parts[2].eq_ignore_ascii_case("mod")
        {
            folders.insert(parts[3].to_ascii_lowercase());
        }
        if parts.len() == 3
            && parts[0].eq_ignore_ascii_case("Game")
            && parts[1].eq_ignore_ascii_case("modengine2")
            && parts[2].to_ascii_lowercase().ends_with(".dll")
        {
            dlls.insert(parts[2].to_ascii_lowercase());
        }
        if is_seamless_file(&rel) {
            seamless = true;
        }
    }
    (folders, dlls, seamless)
}

fn explicit_ids(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<String>> {
    if let Some(saved) = ctx.store().get_setting::<Vec<String>>(&setting_key(active.profile))? {
        return Ok(saved);
    }
    let path = hearth_games::game_path(&active.install.path, "Game/modengine2/config_eldenring.toml");
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(elden::parse_mod_ids(&text)),
        Err(_) => Ok(Vec::new()),
    }
}

fn staged_dlls(staged: &[Staged]) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for item in staged {
        if has_launcher(&item.rels) {
            continue;
        }
        for rel in &item.rels {
            let Some(name) = flat_dll(rel) else { continue };
            if seen.insert(name.to_ascii_lowercase()) {
                names.push(name);
            }
        }
    }
    names
}

fn seamless_path(active: &ActiveGame, staged: &[Staged], previous: Option<&Manifest>) -> Option<String> {
    let (_, _, owned_seamless) = owned(previous);
    let mut modern = false;
    let mut older = false;
    for item in staged {
        for rel in &item.rels {
            match seamless_kind(rel) {
                Some(true) => modern = true,
                Some(false) => older = true,
                None => {}
            }
        }
    }
    if !owned_seamless {
        let coop = hearth_games::game_path(&active.install.path, "Game/SeamlessCoop");
        modern |= hearth_games::game_path(&coop, "ersc.dll").is_file();
        older |= hearth_games::game_path(&coop, "elden_ring_seamless_coop.dll").is_file();
    }
    if modern {
        Some(SEAMLESS_DLL.into())
    } else if older {
        Some(OLD_SEAMLESS_DLL.into())
    } else {
        None
    }
}

fn merge_dlls(
    active: &ActiveGame,
    previous: Option<&Manifest>,
    staged_dlls: &[String],
    seamless: Option<&str>,
) -> Vec<String> {
    let (_, owned_dlls, _) = owned(previous);
    let staged_set: HashSet<String> = staged_dlls.iter().map(|name| name.to_ascii_lowercase()).collect();
    let existing = std::fs::read_to_string(hearth_games::game_path(
        &active.install.path,
        "Game/modengine2/config_eldenring.toml",
    ))
    .map(|text| elden::parse_external_dlls(&text))
    .unwrap_or_default();
    let mut keep = Vec::new();
    let mut seen = HashSet::new();
    for dll in existing {
        let file = dll.rsplit(['/', '\\']).next().unwrap_or(&dll).to_ascii_lowercase();
        if is_seamless_ref(&dll) {
            continue;
        }
        if owned_dlls.contains(&file) && !staged_set.contains(&file) {
            continue;
        }
        if seen.insert(dll.to_ascii_lowercase()) {
            keep.push(dll);
        }
    }
    for name in staged_dlls {
        if seen.insert(name.to_ascii_lowercase()) {
            keep.push(name.clone());
        }
    }
    if let Some(path) = seamless
        && seen.insert(path.to_ascii_lowercase())
    {
        keep.push(path.to_string());
    }
    keep
}

fn label<'a>(rows: &'a [Row], id: &'a str) -> &'a str {
    rows.iter().find(|row| row.id == id).map(|row| row.group.as_str()).unwrap_or(id)
}

struct FilePair {
    winner: String,
    loser: String,
    files: u64,
}

/// `ordered` is winner-first. The earlier mod wins a shared path.
fn file_pairs(ordered: &[(&str, &BTreeSet<String>)]) -> Vec<FilePair> {
    let mut owner: HashMap<&str, usize> = HashMap::new();
    let mut counts: HashMap<(usize, usize), u64> = HashMap::new();
    for (index, (_, paths)) in ordered.iter().enumerate() {
        for path in *paths {
            if let Some(previous) = owner.get(path.as_str()) {
                if *previous != index {
                    *counts.entry((*previous, index)).or_insert(0) += 1;
                }
            } else {
                owner.insert(path.as_str(), index);
            }
        }
    }
    let mut pairs: Vec<_> = counts
        .into_iter()
        .map(|((winner, loser), files)| FilePair {
            winner: ordered[winner].0.to_string(),
            loser: ordered[loser].0.to_string(),
            files,
        })
        .filter(|pair| pair.files > 0 && pair.winner != pair.loser)
        .collect();
    pairs.sort_by(|left, right| left.winner.cmp(&right.winner).then(left.loser.cmp(&right.loser)));
    pairs
}

fn folder_id(raw: &str) -> Option<String> {
    let id = elden::sanitize_mod_id(raw);
    if id.is_empty() { None } else { Some(id) }
}

fn mod_asset(rel: &str) -> Option<(String, String)> {
    let rel = rel.replace('\\', "/");
    let mut parts = rel.split('/').filter(|part| !part.is_empty());
    if !parts.next()?.eq_ignore_ascii_case("Game") {
        return None;
    }
    if !parts.next()?.eq_ignore_ascii_case("modengine2") {
        return None;
    }
    if !parts.next()?.eq_ignore_ascii_case("mod") {
        return None;
    }
    let id = folder_id(parts.next()?)?;
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return None;
    }
    Some((id, rest.join("/").to_ascii_lowercase()))
}

fn flat_dll(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let mut parts = rel.split('/').filter(|part| !part.is_empty());
    if !parts.next()?.eq_ignore_ascii_case("Game") {
        return None;
    }
    if !parts.next()?.eq_ignore_ascii_case("modengine2") {
        return None;
    }
    let name = parts.next()?;
    if parts.next().is_some() || !name.to_ascii_lowercase().ends_with(".dll") {
        return None;
    }
    if name.eq_ignore_ascii_case("modengine2.dll") {
        return None;
    }
    Some(name.to_string())
}

fn has_launcher(rels: &[String]) -> bool {
    rels.iter().any(|rel| {
        rel.rsplit(['/', '\\']).next().is_some_and(|name| name.eq_ignore_ascii_case("modengine2_launcher.exe"))
    })
}

/// `Some(true)` is `ersc.dll`. `Some(false)` is the older Seamless DLL.
fn seamless_kind(rel: &str) -> Option<bool> {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    if !lower.contains("seamlesscoop/") {
        return None;
    }
    let name = lower.rsplit('/').next()?;
    if name == "ersc.dll" {
        Some(true)
    } else if name == "elden_ring_seamless_coop.dll" {
        Some(false)
    } else {
        None
    }
}

fn is_seamless_file(rel: &str) -> bool {
    seamless_kind(rel).is_some()
}

fn is_seamless_ref(value: &str) -> bool {
    let value = value.replace('\\', "/");
    value.eq_ignore_ascii_case(SEAMLESS_DLL) || value.eq_ignore_ascii_case(OLD_SEAMLESS_DLL)
}

fn rel_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(root, &entry.path(), depth + 1, out);
        } else if kind.is_file()
            && let Ok(rel) = entry.path().strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn files_in(dir: &Path) -> BTreeSet<String> {
    rel_files(dir).into_iter().map(|rel| rel.to_ascii_lowercase()).collect()
}
