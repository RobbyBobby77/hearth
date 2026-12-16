use crate::ctx::{ActiveGame, AppCtx};
use crate::dto::PluginView;
use crate::error::{CmdError, CmdResult};
use hearth_bg3::{Inventory, LoadOrder};
use hearth_health::{Fix, Issue, Severity};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const MANAGED_IDS: &str = "baldursgate3.managed-modules";

pub(crate) fn directory(active: &ActiveGame) -> CmdResult<PathBuf> {
    hearth_games::game_external_mods(&active.def, &active.install.path, active.install.store)?
        .ok_or_else(|| CmdError::user("Couldn't find the Baldur’s Gate 3 Mods folder. Check that Windows has a Local AppData folder for your account."))
}

fn profile(directory: &Path) -> PathBuf {
    directory.parent()
        .map(|root| hearth_games::game_path(root, "PlayerProfiles/Public/modsettings.lsx"))
        .unwrap_or_else(|| directory.with_file_name("PlayerProfiles").join("Public/modsettings.lsx"))
}

pub(crate) fn sync(ctx: &AppCtx, directory: &Path, names: &HashSet<String>) -> CmdResult<()> {
    let inventory = Inventory::scan(directory)?;
    let current = inventory.modules_for_files(names);
    let previous = ctx.store().get_setting(MANAGED_IDS)?.unwrap_or_default();
    // An updated package keeps its UUID, so the set can stay the same while
    // its version and MD5 change. Sync refreshes those for managed modules.
    if previous != current || !current.is_empty() {
        let path = profile(directory);
        let mut order = LoadOrder::read(&path)?;
        if order.sync(&inventory, &previous, &current) {
            order.save(&path)?;
        }
        ctx.store().set_setting(MANAGED_IDS, &current)?;
    }
    Ok(())
}

pub(crate) fn load(active: &ActiveGame) -> CmdResult<Vec<PluginView>> {
    let directory = directory(active)?;
    let order = LoadOrder::read(&profile(&directory))?;
    let inventory = Inventory::scan(&directory)?;
    Ok(views(&inventory, &order))
}

pub(crate) fn edit(
    active: &ActiveGame,
    operation: impl FnOnce(&mut LoadOrder, &Inventory) -> Result<(), hearth_bg3::Error>,
) -> CmdResult<Vec<PluginView>> {
    let directory = directory(active)?;
    let path = profile(&directory);
    let inventory = Inventory::scan(&directory)?;
    let mut order = LoadOrder::read(&path)?;
    operation(&mut order, &inventory)?;
    order.save(&path)?;
    Ok(views(&inventory, &order))
}

fn views(inventory: &Inventory, order: &LoadOrder) -> Vec<PluginView> {
    let mut index = 0;
    inventory.entries(order).into_iter().map(|entry| {
        let load_index = if entry.active && !entry.locked {
            index += 1;
            Some(index.to_string())
        } else {
            None
        };
        PluginView {
            key: Some(entry.key),
            name: entry.name,
            active: entry.active,
            is_master: false,
            is_light: false,
            is_medium: false,
            masters: Vec::new(),
            missing_masters: entry.missing_dependencies,
            locked: entry.locked,
            load_index,
            group: None,
            overrides: Vec::new(),
            unreadable: false,
        }
    }).collect()
}

pub(crate) fn check(active: &ActiveGame) -> CmdResult<Vec<Issue>> {
    let directory = directory(active)?;
    let order = LoadOrder::read(&profile(&directory))?;
    let inventory = Inventory::scan(&directory)?;
    let extender = active.install.path.join("bin/DWrite.dll").is_file();
    Ok(inventory.problems(&order, extender).into_iter().map(|problem| {
        // https://www.nexusmods.com/baldursgate3/mods/2172
        let (title, fix) = match problem.code {
            "bg3-extender-missing" => ("Script Extender is needed", Some(Fix::OpenNexusMod {
                domain: "baldursgate3".into(),
                mod_id: 2172,
                name: "Baldur’s Gate 3 Script Extender".into(),
            })),
            "bg3-duplicate-module" => ("Two packages provide the same mod", None),
            "bg3-missing-dependency" => ("A mod is missing a requirement", None),
            _ => ("A mod package couldn't be read", None),
        };
        Issue {
            code: problem.code.into(),
            severity: Severity::Warning,
            title: title.into(),
            detail: problem.detail,
            mod_id: None,
            plugin: Some(problem.file),
            fix,
            shared: None,
        }
    }).collect())
}
