//! Hogwarts Legacy pak prefixes and UE4SS Mods.txt.
//!
//! The game does not read an order file for `~mods`. Hearth installs each pak
//! mod at `Phoenix/Content/Paks/~mods/<id>/` and, after conflicts are decided,
//! renames that folder to `<prefix>-<id>` using Vortex's prefix. The last
//! prefix wins. Lua folders are written to `Mods.txt` in the same dragged
//! order. `Keybinds` stays last. See `ARCHITECTURE.md`.

use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::{ArchiveOverrideView, PluginView};
use crate::error::{CmdError, CmdResult};
use hearth_core::hogwarts::{self, ModsTxtLine};
use hearth_core::{DeployTarget, ModId, ModRecord, ProfileId};
use hearth_deploy::GeneratedFile;
use hearth_health::{ArchiveOverride, Issue};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MODS_MARKER: &str = "phoenix/content/paks/~mods/";
const WIN64_MODS: &str = "Phoenix/Binaries/Win64/Mods/Mods.txt";
const UE4SS_MODS: &str = "Phoenix/Binaries/Win64/ue4ss/Mods/Mods.txt";

pub fn setting_key(profile: ProfileId) -> String {
    format!("hogwarts_legacy.mod_order.{profile}")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pak,
    Lua,
}

struct Row {
    id: String,
    group: String,
    kind: Kind,
    files: BTreeSet<String>,
    lua_ids: Vec<String>,
}

struct Staged {
    name: String,
    enabled: bool,
    framework: bool,
    ue4ss_lua: bool,
    paks: Vec<(String, BTreeSet<String>)>,
    lua: Vec<String>,
    staging_dir: PathBuf,
}

struct Arranged {
    rows: Vec<Row>,
    staged: Vec<Staged>,
    managed_lua: Vec<String>,
}

pub(crate) fn list(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<PluginView>> {
    let arranged = arrange(ctx, active, &HashSet::new(), None)?;
    let named = named_pairs(&arranged.rows);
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
            overrides: named
                .iter()
                .filter(|pair| pair.winner == row.group && row.kind == Kind::Pak)
                .map(|pair| ArchiveOverrideView { name: pair.loser.clone(), count: pair.files })
                .collect(),
            unreadable: false,
        })
        .collect())
}

pub(crate) fn store_user_order(ctx: &AppCtx, active: &ActiveGame, names: &[String]) -> CmdResult<()> {
    let arranged = arrange(ctx, active, &HashSet::new(), None)?;
    let mut have: Vec<_> = arranged.rows.iter().map(|row| row.id.to_ascii_lowercase()).collect();
    let mut want: Vec<_> = names.iter().map(|name| name.to_ascii_lowercase()).collect();
    have.sort();
    want.sort();
    if have != want {
        return Err(CmdError::user("The mod list changed. Refresh and try again."));
    }
    let saved: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    ctx.store().set_setting(&setting_key(active.profile), &saved)?;
    Ok(())
}

pub(crate) struct DeployOrder {
    pub prefixes: HashMap<String, String>,
    pub generated: Vec<GeneratedFile>,
}

/// Pak folders and Mods.txt share the same snapshot of enabled mods.
pub(crate) fn deploy_order(
    ctx: &AppCtx,
    active: &ActiveGame,
    dir: &Path,
    excluded: &HashSet<ModId>,
    replacement: Option<&ModRecord>,
) -> CmdResult<DeployOrder> {
    let arranged = arrange(ctx, active, excluded, replacement)?;
    let prefixes = prefix_map(&arranged.rows);
    let enabled = lua_sequence(&arranged.rows);
    // Without enabled Lua mods, a framework's own copy becomes the file again.
    if enabled.is_empty() {
        return Ok(DeployOrder { prefixes, generated: Vec::new() });
    }
    let existing = existing_lines(active, &arranged.staged);
    let text = hogwarts::mods_txt(&existing, &arranged.managed_lua, &enabled);
    let mut generated = vec![write_generated(dir, "Mods.txt", WIN64_MODS, &text)?];
    if arranged.staged.iter().any(|item| item.enabled && item.ue4ss_lua) {
        generated.push(write_generated(dir, "ue4ss-Mods.txt", UE4SS_MODS, &text)?);
    }
    Ok(DeployOrder { prefixes, generated })
}

/// The `~mods` folder prefixes a deploy would use, without writing anything.
pub(crate) fn pak_prefixes(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<HashMap<String, String>> {
    Ok(prefix_map(&arrange(ctx, active, &HashSet::new(), None)?.rows))
}

pub(crate) fn setup_issues(ctx: &AppCtx, active: &ActiveGame) -> CmdResult<Vec<Issue>> {
    let arranged = arrange(ctx, active, &HashSet::new(), None)?;
    Ok(hearth_health::hogwarts_pak_override_issues(&named_pairs(&arranged.rows)))
}

fn named_pairs(rows: &[Row]) -> Vec<ArchiveOverride> {
    let pak: Vec<_> = rows.iter().filter(|row| row.kind == Kind::Pak).collect();
    let refs: Vec<(&str, &BTreeSet<String>)> = pak.iter().map(|row| (row.id.as_str(), &row.files)).collect();
    let pairs = hearth_health::file_override_pairs(&refs);
    pairs
        .into_iter()
        .map(|pair| ArchiveOverride {
            winner: label(rows, &pair.winner),
            loser: label(rows, &pair.loser),
            files: pair.files,
        })
        .collect()
}

fn label(rows: &[Row], id: &str) -> String {
    rows.iter()
        .find(|row| row.id == id)
        .map(|row| row.group.clone())
        .unwrap_or_else(|| id.to_string())
}

fn prefix_map(rows: &[Row]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut index = 0usize;
    for row in rows {
        if row.kind != Kind::Pak {
            continue;
        }
        map.insert(row.id.to_ascii_lowercase(), hogwarts::prefix_from_index(index));
        index += 1;
    }
    map
}

fn lua_sequence(rows: &[Row]) -> Vec<String> {
    let mut out = Vec::new();
    for row in rows {
        match row.kind {
            Kind::Lua => push_unique(&mut out, &row.id),
            Kind::Pak => {
                for id in &row.lua_ids {
                    push_unique(&mut out, id);
                }
            }
        }
    }
    out
}

fn arrange(
    ctx: &AppCtx, active: &ActiveGame, excluded: &HashSet<ModId>, replacement: Option<&ModRecord>,
) -> CmdResult<Arranged> {
    let staged = staged_mods(ctx, active, excluded, replacement)?;
    let mut managed_lua = Vec::new();
    let mut present = Vec::new();
    let mut pending = Vec::new();
    for item in &staged {
        if item.framework {
            continue;
        }
        for id in &item.lua {
            push_unique(&mut managed_lua, id);
        }
        if !item.enabled {
            continue;
        }
        if !item.paks.is_empty() {
            let mut lua_left = item.lua.clone();
            for (offset, (id, files)) in item.paks.iter().enumerate() {
                pending.push(Row {
                    id: id.clone(),
                    group: item.name.clone(),
                    kind: Kind::Pak,
                    files: files.clone(),
                    lua_ids: if offset == 0 { std::mem::take(&mut lua_left) } else { Vec::new() },
                });
                push_unique(&mut present, id);
            }
        } else {
            for id in &item.lua {
                pending.push(Row {
                    id: id.clone(),
                    group: item.name.clone(),
                    kind: Kind::Lua,
                    files: BTreeSet::new(),
                    lua_ids: Vec::new(),
                });
                push_unique(&mut present, id);
            }
        }
    }
    let saved = ctx.store().get_setting::<Vec<String>>(&setting_key(active.profile))?;
    let order = hogwarts::resolve_order(saved.as_deref().unwrap_or(&[]), &present);
    let mut by_id: HashMap<String, Row> = HashMap::new();
    for row in pending {
        by_id.entry(row.id.to_ascii_lowercase()).or_insert(row);
    }
    let rows = order
        .into_iter()
        .filter_map(|id| by_id.remove(&id.to_ascii_lowercase()))
        .collect();
    Ok(Arranged { rows, staged, managed_lua })
}

fn staged_mods(
    ctx: &AppCtx, active: &ActiveGame, excluded: &HashSet<ModId>, replacement: Option<&ModRecord>,
) -> CmdResult<Vec<Staged>> {
    let store = ctx.store();
    let mods = crate::deploy::mods_by_id(&store, &active.def.id, replacement)?;
    let mut rows = store.profile_mods(active.profile)?;
    rows.sort_by_key(|row| (row.priority, row.mod_id));
    let mut staged = Vec::new();
    for row in rows {
        let Some(item) = mods.get(&row.mod_id) else { continue };
        if !item.staging_dir.is_dir() {
            continue;
        }
        let rels = rel_files(&item.staging_dir);
        let framework = is_framework(&rels);
        let (paks, lua, ue4ss_lua) = if framework {
            (pak_folders(&rels), Vec::new(), false)
        } else {
            let lua = lua_folders(&rels);
            let ue4ss_lua = rels.iter().any(|rel| is_lua_script(rel) && has_component(rel, "ue4ss"));
            (pak_folders(&rels), lua, ue4ss_lua)
        };
        staged.push(Staged {
            name: item.name.clone(),
            enabled: row.enabled && !excluded.contains(&row.mod_id),
            framework,
            ue4ss_lua,
            paks,
            lua,
            staging_dir: item.staging_dir.clone(),
        });
    }
    Ok(staged)
}

fn existing_lines(active: &ActiveGame, staged: &[Staged]) -> Vec<ModsTxtLine> {
    let mut text = String::new();
    for item in staged.iter().filter(|item| item.enabled && item.framework) {
        if let Some(path) = find_named(&item.staging_dir, "mods.txt")
            && let Ok(body) = std::fs::read_to_string(path)
        {
            text.push_str(&body);
            text.push('\n');
        }
    }
    for rel in [WIN64_MODS, UE4SS_MODS] {
        if let Ok(body) = std::fs::read_to_string(hearth_games::game_path(&active.install.path, rel)) {
            text.push_str(&body);
            text.push('\n');
        }
    }
    hogwarts::parse_mods_txt(&text)
}

fn write_generated(dir: &Path, name: &str, rel: &str, text: &str) -> CmdResult<GeneratedFile> {
    std::fs::create_dir_all(dir)?;
    let source = dir.join(name);
    if source.exists() {
        std::fs::remove_file(&source)?;
    }
    std::fs::write(&source, text.as_bytes())?;
    Ok(GeneratedFile {
        rel_path: PathBuf::from(rel),
        target: DeployTarget::GameRoot,
        source,
    })
}

fn pak_folders(rels: &[String]) -> Vec<(String, BTreeSet<String>)> {
    let mut folders: HashMap<String, BTreeSet<String>> = HashMap::new();
    for rel in rels {
        let Some((id, inside)) = pak_entry(rel) else { continue };
        if !counts_as_override(&inside) {
            continue;
        }
        folders.entry(id).or_default().insert(inside);
    }
    let mut out: Vec<_> = folders.into_iter().collect();
    out.sort_by(|left, right| left.0.cmp(&right.0));
    out
}

fn lua_folders(rels: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for rel in rels {
        if let Some(id) = lua_entry(rel) {
            push_unique(&mut out, &id);
        }
    }
    out.sort_by_key(|left| left.to_ascii_lowercase());
    out
}

fn pak_entry(rel: &str) -> Option<(String, String)> {
    let forward = rel.replace('\\', "/");
    let lower = forward.to_ascii_lowercase();
    let rest = lower.strip_prefix(MODS_MARKER).map(|_| &forward[MODS_MARKER.len()..])?;
    let (folder, inside) = rest.split_once('/')?;
    if inside.is_empty() {
        return None;
    }
    let id = hogwarts::sanitize_mod_id(folder);
    if id.is_empty() { None } else { Some((id, inside.to_ascii_lowercase())) }
}

fn lua_entry(rel: &str) -> Option<String> {
    if !is_lua_script(rel) {
        return None;
    }
    let parts: Vec<&str> = rel.split(['/', '\\']).filter(|part| !part.is_empty()).collect();
    let scripts = parts.len().checked_sub(2)?;
    if scripts < 2 || !parts[scripts].eq_ignore_ascii_case("scripts") {
        return None;
    }
    if !parts[scripts - 2].eq_ignore_ascii_case("mods") {
        return None;
    }
    let id = parts[scripts - 1];
    if id.eq_ignore_ascii_case("Shared") || id.eq_ignore_ascii_case("Keybinds") || hogwarts::is_reserved(id) {
        return None;
    }
    Some(id.to_string())
}

fn is_lua_script(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    lower.ends_with("/scripts/main.lua")
}

fn is_framework(rels: &[String]) -> bool {
    rels.iter().any(|rel| {
        let name = file_name(rel);
        name.eq_ignore_ascii_case("dwmapi.dll") || name.eq_ignore_ascii_case("UE4SS.dll")
    })
}

fn counts_as_override(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    !matches!(ext, "ini" | "cfg" | "json" | "xml" | "txt" | "md" | "png" | "jpg" | "jpeg")
}

fn has_component(rel: &str, name: &str) -> bool {
    rel.split(['/', '\\']).any(|part| part.eq_ignore_ascii_case(name))
}

fn file_name(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel)
}

fn push_unique(out: &mut Vec<String>, id: &str) {
    if !out.iter().any(|item| item.eq_ignore_ascii_case(id)) {
        out.push(id.to_string());
    }
}

fn find_named(root: &Path, name: &str) -> Option<PathBuf> {
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = pending.pop() {
        if depth > 8 {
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
            } else if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
                return Some(entry.path());
            }
        }
    }
    None
}

fn rel_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 10 {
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
