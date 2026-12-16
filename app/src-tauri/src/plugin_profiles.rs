//! Each profile keeps its own Bethesda plugin order and on/off choices.
//!
//! The game has one `plugins.txt`, shared by every profile. Hearth remembers
//! each profile's list in the settings (`plugins.profile.<id>`), in load
//! order and including plugins that aren't deployed right now, so a plugin
//! the player switched off stays off when its mod comes back. It also notes
//! which profile the list on disk belongs to (`plugins.live_profile.<game>`).
//! While that is the active profile, the list on disk is the truth (edits made
//! in the game or another tool are kept). When another profile takes over,
//! the next plugin change, normally the deploy that follows the switch, writes
//! that profile's order and choices. All of it runs under `deploy_lock`, and
//! the list is only written through `hearth-plugins`.
//!
//! Reference: Vortex keeps load order per profile
//! (`vortex/src/renderer/src/extensions/gamebryo_plugin_management`).

use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::PluginFailure;
use crate::error::{CmdError, CmdResult};
use hearth_core::store::Store;
use hearth_core::{GameId, ProfileId};
use hearth_plugins::{PluginEntry, PluginManager};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PluginChoice {
    pub name: String,
    pub active: bool,
}

/// Settings key for a profile's remembered plugin list.
pub(crate) fn state_key(profile: ProfileId) -> String {
    format!("plugins.profile.{profile}")
}

fn owner_key(game: &GameId) -> String {
    format!("plugins.live_profile.{game}")
}

fn key(name: &str) -> String {
    name.to_lowercase()
}

/// Whether the list on disk is `profile`'s. Before Hearth has noted an
/// owner, it belongs to whichever profile is active.
pub(crate) fn owns(store: &Store, game: &GameId, profile: ProfileId) -> CmdResult<bool> {
    Ok(store
        .get_setting::<ProfileId>(&owner_key(game))?
        .is_none_or(|owner| owner == profile))
}

/// The live list in its order, with remembered plugins that are missing now
/// kept after the plugin they followed.
pub(crate) fn merge(remembered: &[PluginChoice], live: &[PluginChoice]) -> Vec<PluginChoice> {
    let present: HashSet<String> = live.iter().map(|choice| key(&choice.name)).collect();
    let mut leading = Vec::new();
    let mut following: HashMap<String, Vec<PluginChoice>> = HashMap::new();
    let mut anchor: Option<String> = None;
    let mut seen = HashSet::new();
    for choice in remembered {
        let name = key(&choice.name);
        if !seen.insert(name.clone()) {
            continue;
        }
        if present.contains(&name) {
            anchor = Some(name);
        } else if let Some(anchor) = &anchor {
            following.entry(anchor.clone()).or_default().push(choice.clone());
        } else {
            leading.push(choice.clone());
        }
    }
    let mut merged = leading;
    let mut emitted = HashSet::new();
    for choice in live {
        let name = key(&choice.name);
        if !emitted.insert(name.clone()) {
            continue;
        }
        merged.push(choice.clone());
        merged.extend(following.remove(&name).unwrap_or_default());
    }
    merged
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    /// Plugins to move into their current slots in this order; empty keeps the order.
    pub order: Vec<String>,
    pub deactivate: Vec<String>,
    pub activate: Vec<String>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.order.is_empty() && self.deactivate.is_empty() && self.activate.is_empty()
    }
}

/// What to change so the live list matches the profile. `owned`: the list on
/// disk is already this profile's, so only `added` plugins (newly deployed)
/// take their remembered place and state. Otherwise every remembered plugin
/// does. A plugin the profile has never seen keeps its state, unless it was
/// just deployed: then it is switched on. `retry` plugins are switched on.
/// Names in `added` and `retry` are lowercase.
pub(crate) fn plan(
    live: &[PluginEntry],
    remembered: &[PluginChoice],
    owned: bool,
    added: &HashSet<String>,
    retry: &HashSet<String>,
) -> Changes {
    let base = if owned {
        let kept: Vec<_> = live
            .iter()
            .filter(|plugin| !added.contains(&key(&plugin.name)))
            .map(|plugin| PluginChoice { name: plugin.name.clone(), active: plugin.active })
            .collect();
        merge(remembered, &kept)
    } else {
        remembered.to_vec()
    };
    let wanted: HashMap<String, bool> = base
        .iter()
        .map(|choice| (key(&choice.name), choice.active))
        .collect();
    let movable: HashMap<String, &PluginEntry> = live
        .iter()
        .filter(|plugin| !plugin.locked)
        .map(|plugin| (key(&plugin.name), plugin))
        .collect();
    let mut seen = HashSet::new();
    let order: Vec<String> = base
        .iter()
        .filter_map(|choice| movable.get(&key(&choice.name)))
        .filter(|plugin| seen.insert(key(&plugin.name)))
        .map(|plugin| plugin.name.clone())
        .collect();
    let current: Vec<String> = live
        .iter()
        .filter(|plugin| seen.contains(&key(&plugin.name)) && movable.contains_key(&key(&plugin.name)))
        .map(|plugin| plugin.name.clone())
        .collect();
    let mut changes = Changes {
        order: if order == current { Vec::new() } else { order },
        ..Changes::default()
    };
    for plugin in live.iter().filter(|plugin| !plugin.locked) {
        let name = key(&plugin.name);
        let active = if retry.contains(&name) {
            true
        } else if let Some(&active) = wanted.get(&name) {
            active
        } else {
            plugin.active || added.contains(&name)
        };
        if active && !plugin.active {
            changes.activate.push(plugin.name.clone());
        } else if !active && plugin.active {
            changes.deactivate.push(plugin.name.clone());
        }
    }
    changes
}

/// A deploy's plugins: the ones it just added and every one now deployed,
/// lowercase.
pub(crate) struct Deployed<'a> {
    pub added: &'a HashSet<String>,
    pub present: &'a HashSet<String>,
}

/// Makes the live list the active profile's (see [`plan`]). With `deployed`,
/// also switches on new plugins and retries earlier failures, and the
/// failures become the profile's retry list. The caller holds `deploy_lock`.
pub(crate) fn claim(
    ctx: &AppCtx,
    active: &ActiveGame,
    pm: &mut PluginManager,
    deployed: Option<Deployed<'_>>,
) -> CmdResult<Vec<PluginFailure>> {
    let retry_key = crate::deploy::pending_activation_key(active.profile);
    let (owned, remembered, retry) = {
        let store = ctx.store();
        (
            owns(&store, &active.def.id, active.profile)?,
            store.get_setting::<Vec<PluginChoice>>(&state_key(active.profile))?.unwrap_or_default(),
            store.get_setting::<Vec<String>>(&retry_key)?.unwrap_or_default(),
        )
    };
    let none = HashSet::new();
    let (added, retrying) = match &deployed {
        Some(deployed) => (
            deployed.added,
            retry.iter().map(|name| key(name)).filter(|name| deployed.present.contains(name)).collect(),
        ),
        None => (&none, HashSet::new()),
    };
    let failures = if owned && added.is_empty() && retrying.is_empty() {
        Vec::new()
    } else {
        let changes = plan(&pm.load()?, &remembered, owned, added, &retrying);
        if changes.is_empty() {
            Vec::new()
        } else {
            match pm.apply(&changes.order, &changes.deactivate, &changes.activate) {
                Ok(failed) => failed
                    .into_iter()
                    .map(|(name, error)| PluginFailure {
                        name,
                        reason: crate::deploy::activation_reason(&CmdError::from(error)),
                    })
                    .collect(),
                Err(error) => {
                    let reason = crate::deploy::activation_reason(&CmdError::from(error));
                    changes
                        .activate
                        .into_iter()
                        .map(|name| PluginFailure { name, reason: reason.clone() })
                        .collect()
                }
            }
        }
    };
    // A deploy decides the whole retry list; other changes only add to it.
    let mut pending: Vec<String> = if deployed.is_some() { Vec::new() } else { retry.clone() };
    for failure in &failures {
        if !pending.iter().any(|name| name.eq_ignore_ascii_case(&failure.name)) {
            pending.push(failure.name.clone());
        }
    }
    if pending != retry {
        let store = ctx.store();
        if pending.is_empty() {
            store.delete_setting(&retry_key)?
        } else {
            store.set_setting(&retry_key, &pending)?
        }
    }
    Ok(failures)
}

/// Remembers `live` as `profile`'s list and notes that the list on disk is
/// its. Plugins waiting for a retry are remembered as on.
pub(crate) fn remember(store: &Store, game: &GameId, profile: ProfileId, live: &[PluginEntry]) -> CmdResult<()> {
    let pending: HashSet<String> = store
        .get_setting::<Vec<String>>(&crate::deploy::pending_activation_key(profile))?
        .unwrap_or_default()
        .iter()
        .map(|name| key(name))
        .collect();
    let live: Vec<PluginChoice> = live
        .iter()
        .map(|plugin| PluginChoice {
            name: plugin.name.clone(),
            active: plugin.active || pending.contains(&key(&plugin.name)),
        })
        .collect();
    let remembered: Vec<PluginChoice> = store.get_setting(&state_key(profile))?.unwrap_or_default();
    let merged = merge(&remembered, &live);
    if merged != remembered {
        store.set_setting(&state_key(profile), &merged)?;
    }
    if store.get_setting::<ProfileId>(&owner_key(game))? != Some(profile) {
        store.set_setting(&owner_key(game), &profile)?;
    }
    Ok(())
}

/// Remembers the live list for the active profile after a change.
pub(crate) fn record(ctx: &AppCtx, active: &ActiveGame, pm: &mut PluginManager) {
    let result = pm
        .load()
        .map_err(CmdError::from)
        .and_then(|live| remember(&ctx.store(), &active.def.id, active.profile, &live));
    if let Err(error) = result {
        tracing::warn!(%error, "couldn't remember the profile's plugin list");
    }
}

/// Before another profile takes over, remembers the list on disk for the
/// profile it belongs to, including changes made outside Hearth. The caller
/// holds `deploy_lock`.
pub(crate) fn capture(ctx: &AppCtx, active: &ActiveGame) {
    if !active.def.family.uses_bethesda_plugins() {
        return;
    }
    let result = (|| -> CmdResult<()> {
        let owner = {
            let store = ctx.store();
            let owner = store
                .get_setting::<ProfileId>(&owner_key(&active.def.id))?
                .unwrap_or(active.profile);
            if !store.profiles(&active.def.id)?.iter().any(|profile| profile.id == owner) {
                return Ok(());
            }
            owner
        };
        let live = crate::plugins::manager(ctx, active)?.load()?;
        remember(&ctx.store(), &active.def.id, owner, &live)
    })();
    if let Err(error) = result {
        tracing::warn!(%error, "couldn't remember the plugin list before changing profiles");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, active: bool) -> PluginEntry {
        PluginEntry {
            name: name.into(),
            active,
            is_master: name.ends_with(".esm"),
            is_light: false,
            is_medium: false,
            masters: Vec::new(),
            missing_masters: Vec::new(),
            locked: name == "Skyrim.esm",
            unreadable: false,
        }
    }

    fn choice(name: &str, active: bool) -> PluginChoice {
        PluginChoice { name: name.into(), active }
    }

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| key(name)).collect()
    }

    #[test]
    fn merge_keeps_missing_plugins_after_the_one_they_followed() {
        let remembered = [
            choice("Gone First.esp", false),
            choice("Skyrim.esm", true),
            choice("Lighting.esp", false),
            choice("Armor.esp", true),
            choice("lighting.ESP", true),
        ];
        let live = [choice("Skyrim.esm", true), choice("Armor.esp", false), choice("New.esp", true)];
        assert_eq!(
            merge(&remembered, &live),
            [
                choice("Gone First.esp", false),
                choice("Skyrim.esm", true),
                choice("Lighting.esp", false),
                choice("Armor.esp", false),
                choice("New.esp", true),
            ]
        );
    }

    #[test]
    fn a_plugin_switched_off_stays_off_when_its_mod_comes_back() {
        // Lighting.esp was off when its mod left; the deploy brings it back.
        let remembered = [choice("Skyrim.esm", true), choice("Lighting.esp", false), choice("Armor.esp", true)];
        let live = [entry("Skyrim.esm", true), entry("Armor.esp", true), entry("Lighting.esp", false)];
        let changes = plan(&live, &remembered, true, &set(&["Lighting.esp"]), &HashSet::new());
        assert_eq!(
            changes,
            Changes { order: vec!["Lighting.esp".into(), "Armor.esp".into()], ..Changes::default() }
        );
        // An old plugins.txt line had it on: it goes off again.
        let live = [entry("Skyrim.esm", true), entry("Lighting.esp", true), entry("Armor.esp", true)];
        let changes = plan(&live, &remembered, true, &set(&["Lighting.esp"]), &HashSet::new());
        assert_eq!(changes.deactivate, ["Lighting.esp"]);
        assert!(changes.activate.is_empty() && changes.order.is_empty());
    }

    #[test]
    fn new_plugins_switch_on_and_the_rest_of_the_live_list_is_kept() {
        // The player reordered and switched plugins outside Hearth.
        let remembered = [choice("Skyrim.esm", true), choice("A.esp", true), choice("B.esp", false)];
        let live = [entry("Skyrim.esm", true), entry("B.esp", true), entry("A.esp", false), entry("New.esp", false)];
        let changes = plan(&live, &remembered, true, &set(&["New.esp"]), &HashSet::new());
        assert_eq!(changes, Changes { activate: vec!["New.esp".into()], ..Changes::default() });
        // Nothing new: nothing to do.
        assert_eq!(plan(&live, &remembered, true, &HashSet::new(), &HashSet::new()), Changes::default());
    }

    #[test]
    fn switching_profiles_applies_the_remembered_order_and_choices() {
        let remembered = [
            choice("Skyrim.esm", true),
            choice("Core.esm", true),
            choice("Lighting.esp", true),
            choice("Armor.esp", true),
            choice("Wrapped.esp", false),
        ];
        let live = [
            entry("Skyrim.esm", true),
            entry("Core.esm", true),
            entry("Armor.esp", true),
            entry("Lighting.esp", false),
            entry("Wrapped.esp", true),
            entry("Unknown.esp", false),
            entry("Fresh.esp", false),
        ];
        let changes = plan(&live, &remembered, false, &set(&["Fresh.esp"]), &HashSet::new());
        assert_eq!(changes.order, ["Core.esm", "Lighting.esp", "Armor.esp", "Wrapped.esp"]);
        assert_eq!(changes.activate, ["Lighting.esp", "Fresh.esp"]);
        assert_eq!(changes.deactivate, ["Wrapped.esp"]);
    }

    #[test]
    fn a_profile_with_no_remembered_list_keeps_the_live_one() {
        let live = [entry("Skyrim.esm", true), entry("Armor.esp", true), entry("Off.esp", false)];
        assert_eq!(plan(&live, &[], false, &HashSet::new(), &HashSet::new()), Changes::default());
    }

    #[test]
    fn retries_switch_on_even_when_remembered_off() {
        let remembered = [choice("Skyrim.esm", true), choice("Armor.esp", false)];
        let live = [entry("Skyrim.esm", true), entry("Armor.esp", false)];
        let changes = plan(&live, &remembered, true, &HashSet::new(), &set(&["armor.esp"]));
        assert_eq!(changes.activate, ["Armor.esp"]);
    }

    #[test]
    fn remember_marks_the_owner_and_keeps_pending_plugins_on() {
        let store = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        store.set_setting(&state_key(3), &vec![choice("Skyrim.esm", true), choice("Gone.esp", false)]).unwrap();
        store.set_setting(&crate::deploy::pending_activation_key(3), &vec!["armor.esp".to_owned()]).unwrap();
        assert!(owns(&store, &game, 3).unwrap() && owns(&store, &game, 4).unwrap());
        remember(&store, &game, 3, &[entry("Skyrim.esm", true), entry("Armor.esp", false)]).unwrap();
        assert_eq!(
            store.get_setting::<Vec<PluginChoice>>(&state_key(3)).unwrap().unwrap(),
            [choice("Skyrim.esm", true), choice("Gone.esp", false), choice("Armor.esp", true)]
        );
        assert!(owns(&store, &game, 3).unwrap() && !owns(&store, &game, 4).unwrap());
    }
}
