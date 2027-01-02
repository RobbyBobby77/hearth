//! What the assistant can see and change in the game that's open in Hearth.

use super::chat::Card;
use super::host::{Action, Host, fit, shorten};
use crate::ctx::{ActiveGame, Conflicts, blocking, lock};
use crate::error::CmdError;
use hearth_core::{GameFamily, GameStore, ModId, ModRecord, ProfileMod};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use tauri::Manager;

const MODS: usize = 400;
const PLUGINS: usize = 300;
const ISSUES: usize = 80;
const FILES: usize = 200;
/// How many entries of a mod's folder to look at before giving up on a count.
const WALKED: usize = 8_000;
const NAMES: usize = 12;
const SHARED_FILES: usize = 8;
const LOG_LINES: usize = 80;
const LOG_TAIL: u64 = 256 * 1024;
/// A tool's answer is cut at 24,000 bytes. Lists stop before that.
const LIST_BYTES: usize = 18_000;

pub(super) fn open(host: &Host) -> Result<&ActiveGame, String> {
    host.active
        .as_ref()
        .ok_or_else(|| "No game is open in Firefellow. The player can add or open one on the Games page.".to_owned())
}

pub(super) fn plain(error: impl Into<CmdError>) -> String {
    error.into().to_string()
}

// ---- looking ---------------------------------------------------------------

/// A few facts for the start of a chat, so simple questions need no tools.
pub(super) fn snapshot(host: &Host) -> String {
    let intro = "(Snapshot from Firefellow, not a question. It goes stale. Use tools for anything current.)";
    let Ok(active) = open(host) else {
        return format!("{intro}\nNo game is open in Firefellow.");
    };
    let (mods, enabled) = host.ctx.store().mod_counts(&active.def.id, Some(active.profile)).unwrap_or_default();
    format!(
        "{intro}\nGame: {}\nProfile: {}\nMods: {mods} ({enabled} enabled)\nOpen health issues: {}",
        active.def.name,
        profile_name(host, active),
        issues(host, active).len()
    )
}

fn profile_name(host: &Host, active: &ActiveGame) -> String {
    let profiles = host.ctx.store().profiles(&active.def.id).unwrap_or_default();
    profiles.into_iter().find(|profile| profile.id == active.profile).map_or_else(|| "Default".into(), |profile| profile.name)
}

fn issues(host: &Host, active: &ActiveGame) -> Vec<crate::health::IssueView> {
    crate::health::issue_views(&host.ctx.app.state::<crate::health::Health>(), Some(&active.def.id))
}

fn family(family: GameFamily) -> &'static str {
    match family {
        GameFamily::Bethesda => "Bethesda plugins (esp, esm, esl)",
        GameFamily::OblivionRemastered => "Oblivion Remastered plugins (esp, esm) and Unreal mods",
        GameFamily::BaldursGate3 => "Baldur's Gate 3 pak load order",
        GameFamily::RedEngine => "Cyberpunk archive load order, first one wins",
        GameFamily::Sims4 => "packages and scripts, no load order",
        GameFamily::KingdomCome => "Kingdom Come mod order, last one wins",
        GameFamily::ReEngine => "RE Engine: Fluffy-style mods and pak patches, no load order",
        GameFamily::EldenRing => "Mod Engine 2 order, first one wins",
        GameFamily::HogwartsLegacy => "Hogwarts Legacy pak order, last one wins",
        GameFamily::Generic => "mods go into the game folder, no load order",
    }
}

pub(super) fn store_name(store: GameStore) -> &'static str {
    match store {
        GameStore::Steam => "Steam",
        GameStore::Gog => "GOG",
        GameStore::Epic => "Epic Games",
        GameStore::Xbox => "Xbox",
        GameStore::Manual => "a folder the player picked",
    }
}

pub(super) fn get_setup(host: &Host) -> Result<Value, String> {
    let active = open(host)?;
    let (mods, enabled) = host.ctx.store().mod_counts(&active.def.id, Some(active.profile)).map_err(plain)?;
    let mut setup = json!({
        "game": active.def.name,
        "profile": profile_name(host, active),
        "store": store_name(active.install.store),
        "kind": family(active.def.family),
        "script_extender": active.def.script_extender,
        "mods": mods,
        "enabled": enabled,
        "health_issues": issues(host, active).len(),
    });
    if hearth_games::is_custom(&active.def.id) {
        setup["support"] = json!("experimental: set up on this PC with Ask Firefellow");
        setup["program"] = json!(active.def.executable);
        setup["mods_go_in"] = json!(super::setup::mods_go_in(&active.def));
    }
    Ok(setup)
}

/// The profile's mods in priority order, lowest first.
fn ordered(host: &Host, active: &ActiveGame) -> Result<Vec<(ProfileMod, ModRecord)>, String> {
    let store = host.ctx.store();
    let mut mods: HashMap<ModId, ModRecord> =
        store.mods_for_game(&active.def.id).map_err(plain)?.into_iter().map(|record| (record.id, record)).collect();
    let mut rows = store.profile_mods(active.profile).map_err(plain)?;
    rows.sort_by_key(|row| row.priority);
    Ok(rows.into_iter().filter_map(|row| Some((row.clone(), mods.remove(&row.mod_id)?))).collect())
}

fn names(mods: &[(ProfileMod, ModRecord)]) -> HashMap<ModId, &str> {
    mods.iter().map(|(row, record)| (row.mod_id, record.name.as_str())).collect()
}

/// The mods that ship some of the same files as `id`.
fn conflicting(id: ModId, conflicts: &Conflicts, names: &HashMap<ModId, &str>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for file in conflicts.files_for(id) {
        for other in std::iter::once(&file.winner).chain(&file.losers).filter(|other| **other != id) {
            if let Some(name) = names.get(other)
                && !found.iter().any(|known| known == name)
            {
                found.push((*name).to_owned());
            }
        }
        if found.len() >= NAMES {
            break;
        }
    }
    found.truncate(NAMES);
    found
}

pub(super) fn list_mods(host: &Host, wanted: &str) -> Result<Value, String> {
    let mods = ordered(host, open(host)?)?;
    let conflicts = lock(&host.ctx.conflicts);
    Ok(mods_view(&mods, &conflicts, wanted))
}

fn mods_view(mods: &[(ProfileMod, ModRecord)], conflicts: &Conflicts, wanted: &str) -> Value {
    let names = names(mods);
    let wanted = wanted.trim().to_lowercase();
    let matching: Vec<_> = mods.iter().enumerate().filter(|(_, (_, record))| record.name.to_lowercase().contains(&wanted)).collect();
    let rows = matching.iter().take(MODS).map(|(index, (row, record))| {
        let mut view = json!({ "id": record.id, "name": record.name, "enabled": row.enabled, "priority": index });
        if let Some(version) = &record.version {
            view["version"] = json!(version);
        }
        if let Some(count) = conflicts.get(&record.id) {
            view["overwrites"] = json!(count.overwrites);
            view["overwritten_by"] = json!(count.overwritten_by);
            view["conflicts_with"] = json!(conflicting(record.id, conflicts, &names));
        }
        view
    });
    let (list, _) = fit(rows, LIST_BYTES);
    json!({ "count": mods.len(), "matching": matching.len(), "truncated": list.len() < matching.len(), "mods": list })
}

/// One mod of the open profile, and its place in the priority order.
fn find_mod(mods: Vec<(ProfileMod, ModRecord)>, id: ModId) -> Result<(usize, ProfileMod, ModRecord), String> {
    mods.into_iter()
        .enumerate()
        .find(|(_, (row, _))| row.mod_id == id)
        .map(|(index, (row, record))| (index, row, record))
        .ok_or_else(|| "The open profile has no mod with that id. Use list_mods to see the ids.".to_owned())
}

pub(super) async fn mod_details(host: &Host, id: ModId) -> Result<Value, String> {
    let mods = ordered(host, open(host)?)?;
    let (conflict_names, shared, count) = {
        let names = names(&mods);
        let name = |id: &ModId| names.get(id).map_or("another mod", |name| *name);
        let conflicts = lock(&host.ctx.conflicts);
        let shared: Vec<Value> = conflicts
            .files_for(id)
            .take(SHARED_FILES)
            .map(|file| json!({ "path": file.path, "winner": name(&file.winner), "losers": file.losers.iter().take(4).map(name).collect::<Vec<_>>() }))
            .collect();
        (conflicting(id, &conflicts, &names), shared, conflicts.get(&id).copied().unwrap_or_default())
    };
    let (priority, row, record) = find_mod(mods, id)?;
    let folder = record.staging_dir.clone();
    let (files, more) = blocking(move || Ok(files_in(&folder))).await.map_err(plain)?;
    let (files, cut) = fit(files.into_iter().map(Value::from), LIST_BYTES / 2);
    Ok(json!({
        "id": record.id,
        "name": record.name,
        "version": record.version,
        "author": record.author,
        "enabled": row.enabled,
        "priority": priority,
        "overwrites": count.overwrites,
        "overwritten_by": count.overwritten_by,
        "conflicts_with": conflict_names,
        "conflict_files": shared,
        "files": files,
        "files_truncated": more || cut > 0,
    }))
}

/// Some of a mod's files, and whether there are more.
fn files_in(folder: &Path) -> (Vec<String>, bool) {
    let mut files = Vec::new();
    for (walked, entry) in walkdir::WalkDir::new(folder).follow_links(false).max_depth(12).into_iter().flatten().enumerate() {
        if walked >= WALKED || files.len() >= FILES {
            return (files, true);
        }
        if entry.file_type().is_file()
            && let Ok(inside) = entry.path().strip_prefix(folder)
        {
            files.push(inside.to_string_lossy().replace('\\', "/"));
        }
    }
    (files, false)
}

pub(super) async fn list_plugins(host: &Host) -> Result<Value, String> {
    let active = open(host)?;
    if matches!(active.def.family, GameFamily::Generic | GameFamily::Sims4 | GameFamily::ReEngine) {
        return Ok(json!({ "plugins": [], "note": "This game has no load order." }));
    }
    let plugins = crate::plugins::load_for(host.ctx.clone(), active.clone()).await.map_err(plain)?;
    let count = plugins.len();
    let rows = plugins.into_iter().take(PLUGINS).map(|plugin| {
        let mut view = json!({ "name": plugin.name, "active": plugin.active });
        if let Some(index) = plugin.load_index {
            view["load_index"] = json!(index);
        }
        if !plugin.masters.is_empty() {
            view["masters"] = json!(plugin.masters.iter().take(NAMES).collect::<Vec<_>>());
        }
        if !plugin.missing_masters.is_empty() {
            view["missing_masters"] = json!(plugin.missing_masters);
        }
        if plugin.locked {
            view["locked"] = json!(true);
        }
        view
    });
    let (list, _) = fit(rows, LIST_BYTES);
    Ok(json!({ "count": count, "truncated": list.len() < count, "plugins": list }))
}

pub(super) fn list_health(host: &Host) -> Result<Value, String> {
    let issues = issues(host, open(host)?);
    let count = issues.len();
    let rows = issues.into_iter().take(ISSUES).map(|issue| {
        json!({
            "id": issue.id,
            "severity": issue.severity,
            "title": shorten(&host.privacy.text(&issue.title), 200),
            "detail": shorten(&host.privacy.text(&issue.detail), 500),
            "mod_id": issue.mod_id,
            "plugin": issue.plugin,
            "fix": issue.fix_label,
        })
    });
    let (list, _) = fit(rows, LIST_BYTES);
    // Readiness contains only built-in loader names, version numbers and switches.
    let readiness = crate::health::readiness(&host.ctx, open(host)?);
    Ok(json!({ "count": count, "truncated": list.len() < count, "issues": list, "readiness": readiness }))
}

pub(super) async fn recent_logs(host: &Host) -> Result<Value, String> {
    let folder = host.ctx.paths.logs();
    let lines = blocking(move || Ok(warnings(&folder))).await.map_err(plain)?;
    // The newest lines matter most, so those are the ones to keep.
    let newest = lines.iter().rev().map(|line| Value::from(shorten(&host.privacy.text(line), 500)));
    let (mut lines, _) = fit(newest, LIST_BYTES);
    lines.reverse();
    Ok(json!({ "lines": lines }))
}

/// The newest warnings and errors from the newest log.
fn warnings(folder: &Path) -> Vec<String> {
    let newest = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| crate::report::is_hearth_log(&entry.file_name().to_string_lossy()))
        .max_by_key(|entry| entry.metadata().and_then(|metadata| metadata.modified()).ok());
    let text = newest.and_then(|entry| crate::report::read_capped(&entry.path(), LOG_TAIL).ok()).unwrap_or_default();
    // Every line starts with the time, then the level.
    let serious = |line: &&str| matches!(line.split_whitespace().nth(1), Some("WARN" | "ERROR"));
    let lines: Vec<String> = text.lines().filter(serious).map(str::to_owned).collect();
    lines[lines.len().saturating_sub(LOG_LINES)..].to_vec()
}

// ---- asking first ----------------------------------------------------------

pub(super) fn ask_set_enabled(host: &Host, id: ModId, enabled: bool) -> Result<(Card, Action), String> {
    let (_, row, record) = find_mod(ordered(host, open(host)?)?, id)?;
    enable_card(&row, &record, enabled)
}

fn enable_card(row: &ProfileMod, record: &ModRecord, enabled: bool) -> Result<(Card, Action), String> {
    if row.enabled == enabled {
        return Err(format!("{} is already {}.", record.name, if enabled { "on" } else { "off" }));
    }
    let verb = if enabled { "Turn on" } else { "Turn off" };
    Ok((Card::new(format!("{verb} {}?", record.name), verb), Action::SetModEnabled { mod_id: record.id, enabled }))
}

pub(super) fn ask_move(host: &Host, id: ModId, to: u64) -> Result<(Card, Action), String> {
    let mods = ordered(host, open(host)?)?;
    let count = mods.len();
    let (from, _, record) = find_mod(mods, id)?;
    move_card(&record, from, to, count)
}

fn move_card(record: &ModRecord, from: usize, to: u64, count: usize) -> Result<(Card, Action), String> {
    let to = usize::try_from(to).ok().filter(|to| *to < count).ok_or_else(|| format!("The highest priority is {}.", count.saturating_sub(1)))?;
    if from == to {
        return Err(format!("{} already has that priority.", record.name));
    }
    let place = |index: usize| format!("{} of {count}", index + 1);
    let mut card = Card::new(format!("Move {}?", record.name), "Move").detail("Position now", place(from)).detail("New position", place(to));
    card.why = Some("When two mods change the same file, the one further down the list wins.".into());
    Ok((card, Action::MoveMod { mod_id: record.id, from, to, count }))
}

pub(super) fn ask_sort(host: &Host) -> Result<(Card, Action), String> {
    let active = open(host)?;
    if active.def.family.uses_bethesda_plugins() {
        return Ok((Card::new("Sort your load order with LOOT?", "Sort"), Action::SortPlugins));
    }
    Err(match active.def.family {
        GameFamily::BaldursGate3 | GameFamily::RedEngine | GameFamily::KingdomCome | GameFamily::EldenRing | GameFamily::HogwartsLegacy => {
            "LOOT can't sort this game. The player can drag mods into order on the Load order page.".into()
        }
        _ => "This game has no load order to sort.".into(),
    })
}

pub(super) fn ask_fix(host: &Host, issue: &str) -> Result<(Card, Action), String> {
    let offered = crate::health::offered_fix(&host.ctx, open(host)?, issue).map_err(plain)?;
    let fix = serde_json::to_value(&offered.fix).map_err(|_| "Firefellow can't offer that fix right now.".to_owned())?;
    let card = Card::new(format!("{}?", offered.label), "Fix it").detail("Problem", offered.title);
    Ok((card, Action::HealthFix { issue: issue.to_owned(), fix }))
}

// ---- after a yes -----------------------------------------------------------

/// The game and profile the player answered for have to be the open ones.
fn still_open(host: &Host, active: &ActiveGame) -> Result<(), String> {
    let now = host.ctx.active().map_err(plain)?;
    if now.def.id == active.def.id && now.profile == active.profile && now.install.path == active.install.path {
        Ok(())
    } else {
        Err("The player opened another game or profile, so nothing was changed.".into())
    }
}

/// Puts a changed mod list in the game folder. The caller holds the deploy lock.
async fn deploy(host: &Host, active: &ActiveGame) -> Result<(), String> {
    host.ctx.emit("mods-changed", ());
    match crate::deploy::run_locked(&host.ctx, active, None).await {
        Ok(_) => Ok(()),
        Err(error) => Err(format!("The mod list was changed, but Firefellow couldn't put the mods in the game folder: {error}")),
    }
}

pub(super) async fn set_enabled(host: &Host, id: ModId, enabled: bool) -> Result<Value, String> {
    let active = open(host)?;
    let _deploying = host.ctx.deploy_lock.lock().await;
    still_open(host, active)?;
    let (_, _, record) = find_mod(ordered(host, active)?, id)?;
    host.ctx.store().set_profile_enabled(active.profile, &[id], enabled).map_err(plain)?;
    deploy(host, active).await?;
    Ok(json!({ "done": true, "mod": record.name, "enabled": enabled }))
}

pub(super) async fn move_mod(host: &Host, id: ModId, from: usize, to: usize, count: usize) -> Result<Value, String> {
    let active = open(host)?;
    let _deploying = host.ctx.deploy_lock.lock().await;
    still_open(host, active)?;
    let mods = ordered(host, active)?;
    let order = moved(&mods.iter().map(|(row, _)| row.mod_id).collect::<Vec<_>>(), id, from, to, count)?;
    host.ctx.store().reorder_profile(active.profile, &order).map_err(plain)?;
    deploy(host, active).await?;
    Ok(json!({ "done": true, "priority": to }))
}

/// The new order, if the list still looks like it did on the card.
fn moved(order: &[ModId], id: ModId, from: usize, to: usize, count: usize) -> Result<Vec<ModId>, String> {
    if order.len() != count || order.get(from) != Some(&id) || to >= count {
        return Err("The mod list changed since the player saw it, so nothing was moved. Look at it again.".into());
    }
    let mut order = order.to_vec();
    order.remove(from);
    order.insert(to, id);
    Ok(order)
}

pub(super) async fn sort(host: &Host) -> Result<Value, String> {
    let active = open(host)?;
    still_open(host, active)?;
    let sorted = crate::plugins::sort_for(host.ctx.clone(), active.clone()).await.map_err(plain)?;
    host.ctx.emit("plugins-changed", ());
    Ok(json!({ "done": true, "plugins": sorted.len() }))
}

pub(super) async fn fix(host: &Host, issue: String, approved: Value) -> Result<Value, String> {
    let active = open(host)?;
    still_open(host, active)?;
    let offered = crate::health::offered_fix(&host.ctx, active, &issue).map_err(plain)?;
    if serde_json::to_value(&offered.fix).ok().as_ref() != Some(&approved) {
        return Err("That problem looks different now, so nothing was changed. Check the health list again.".into());
    }
    crate::health::run_fix(&host.ctx, active, offered.fix).await.map_err(plain)?;
    Ok(json!({ "done": true, "fix": offered.label }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::SharedFile;
    use hearth_core::{DeployTarget, GameId};

    /// Installed mods in priority order. The first one is off.
    fn mods(names: &[&str]) -> Vec<(ProfileMod, ModRecord)> {
        let row = |(index, name): (usize, &&str)| {
            let id = index as ModId + 1;
            let record = ModRecord {
                id,
                game: GameId::new("skyrimse"),
                name: (*name).into(),
                version: (index == 1).then(|| "1.2".into()),
                author: None,
                source: None,
                staging_dir: format!("mods/{id}").into(),
                target: DeployTarget::ModDir,
                installed_at: 0,
                category_id: None,
            };
            (ProfileMod { profile: 1, mod_id: id, enabled: index > 0, priority: index as i64 * 10 }, record)
        };
        names.iter().enumerate().map(row).collect()
    }

    #[test]
    fn the_mod_list_shows_order_and_conflicts() {
        let mods = mods(&["Base Textures", "Better Lanterns", "Better Lamps"]);
        let mut conflicts = Conflicts::default();
        conflicts.add(SharedFile { path: "textures/lamp.dds".into(), winner: 3, losers: vec![1] });
        let view = mods_view(&mods, &conflicts, "");
        assert_eq!((&view["count"], &view["matching"], &view["truncated"]), (&json!(3), &json!(3), &json!(false)));
        assert_eq!(
            view["mods"][0],
            json!({
                "id": 1, "name": "Base Textures", "enabled": false, "priority": 0,
                "overwrites": 0, "overwritten_by": 1, "conflicts_with": ["Better Lamps"],
            })
        );
        assert_eq!(view["mods"][1], json!({ "id": 2, "name": "Better Lanterns", "enabled": true, "priority": 1, "version": "1.2" }));

        // Looking for one mod keeps its place in the whole order.
        let view = mods_view(&mods, &conflicts, " LAMP");
        assert_eq!((&view["count"], &view["matching"]), (&json!(3), &json!(1)));
        assert_eq!((&view["mods"][0]["id"], &view["mods"][0]["priority"]), (&json!(3), &json!(2)));
    }

    #[test]
    fn a_huge_mod_list_is_cut_between_mods() {
        let names: Vec<String> = (0..600).map(|number| format!("A mod with a fairly long name, number {number}")).collect();
        let mods = mods(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let view = mods_view(&mods, &Conflicts::default(), "");
        let listed = view["mods"].as_array().unwrap().len();
        assert!((100..600).contains(&listed), "{listed}");
        assert_eq!((&view["matching"], &view["truncated"]), (&json!(600), &json!(true)));
        assert!(view.to_string().len() < 24_000);
    }

    #[test]
    fn a_card_says_what_changes() {
        let mods = mods(&["Base Textures", "Better Lanterns"]);
        let (row, record) = &mods[0];
        let (card, action) = enable_card(row, record, true).unwrap();
        assert_eq!((card.title.as_str(), card.button.as_str()), ("Turn on Base Textures?", "Turn on"));
        assert_eq!(action, Action::SetModEnabled { mod_id: 1, enabled: true });
        assert_eq!(enable_card(row, record, false).unwrap_err(), "Base Textures is already off.");

        let (card, action) = move_card(record, 0, 1, 2).unwrap();
        let rows: Vec<_> = card.details.iter().map(|row| (row.label.as_str(), row.value.as_str())).collect();
        assert_eq!(rows, [("Position now", "1 of 2"), ("New position", "2 of 2")]);
        assert_eq!(action, Action::MoveMod { mod_id: 1, from: 0, to: 1, count: 2 });
        assert!(move_card(record, 0, 0, 2).unwrap_err().contains("already"));
        assert_eq!(move_card(record, 0, 2, 2).unwrap_err(), "The highest priority is 1.");

        assert_eq!(find_mod(mods.clone(), 2).unwrap().0, 1);
        assert!(find_mod(mods, 3).unwrap_err().contains("list_mods"));
    }

    #[test]
    fn a_move_only_counts_for_the_list_the_player_saw() {
        assert_eq!(moved(&[1, 2, 3, 4], 1, 0, 2, 4).unwrap(), [2, 3, 1, 4]);
        assert_eq!(moved(&[1, 2, 3, 4], 4, 3, 0, 4).unwrap(), [4, 1, 2, 3]);
        for (order, id, from, to, count) in [(vec![1, 2, 3], 1, 0, 2, 4), (vec![2, 1, 3], 1, 0, 2, 3), (vec![1, 2], 1, 0, 2, 2), (vec![], 1, 0, 0, 0)] {
            assert!(moved(&order, id, from, to, count).unwrap_err().contains("nothing was moved"), "{order:?}");
        }
    }

    #[test]
    fn a_mods_files_are_counted_up_to_a_limit() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("textures")).unwrap();
        std::fs::write(folder.path().join("textures/lamp.dds"), b"").unwrap();
        assert_eq!(files_in(folder.path()), (vec!["textures/lamp.dds".to_owned()], false));
        for number in 0..FILES {
            std::fs::write(folder.path().join(format!("{number}.txt")), b"").unwrap();
        }
        let (files, more) = files_in(folder.path());
        assert_eq!((files.len(), more), (FILES, true));
        assert_eq!(files_in(&folder.path().join("missing")), (vec![], false));
    }

    #[test]
    fn only_warnings_from_hearths_own_log_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let line = |level: &str, text: &str| format!("2026-12-21T10:00:00Z {level} hearth: {text}\n");
        let noise = line(" INFO", "started").repeat(200);
        let log = format!("{noise}{}{}{}", line(" WARN", "slow drive"), line(" INFO", "said WARN in passing"), line("ERROR", "disk full"));
        std::fs::write(folder.path().join("hearth.log.2026-12-21"), log).unwrap();
        std::fs::write(folder.path().join("notes.txt"), line("ERROR", "someone else's")).unwrap();
        let found = warnings(folder.path());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].ends_with("slow drive") && found[1].ends_with("disk full"));
        assert!(warnings(&folder.path().join("missing")).is_empty());
    }
}
