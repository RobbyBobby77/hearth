//! Bethesda plugin metadata, activation, load order, and LOOT sorting.

use hearth_core::{GameDef, GameFamily};
use libloot::{Game, GameType};
use loadorder::{GameId, GameSettings, WritableLoadOrder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use unicase::UniCase;

/// libloadorder's error, so callers can say which load-order rule an order breaks.
pub use loadorder::Error as LoadOrderError;

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("unsupported plugin game: {0}")]
    UnsupportedGame(String),
    #[error("no local application data folder is configured for {0}")]
    NoLocalDirectory(String),
    #[error("LOCALAPPDATA is unset")]
    NoLocalAppData,
    #[cfg(target_os = "linux")]
    #[error("The Proton game's Local AppData path is required.")]
    NoProtonLocalAppData,
    #[cfg(target_os = "linux")]
    #[error("Couldn't open the Proton plugin list at {path}: {source}")]
    ProtonPluginList {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("plugin is not installed: {0}")]
    UnknownPlugin(String),
    #[error("{0} is part of the game and must stay enabled")]
    RequiredPlugin(String),
    #[error("plugin appears more than once in the requested order: {0}")]
    DuplicatePlugin(String),
    #[error(transparent)]
    LoadOrder(#[from] loadorder::Error),
    #[error("LOOT {action}: {message}")]
    Loot {
        action: &'static str,
        message: String,
    },
}

impl PluginError {
    /// Switching a plugin on would pass the game's active-plugin limit.
    pub fn is_plugin_limit(&self) -> bool {
        matches!(self, Self::LoadOrder(loadorder::Error::TooManyActivePlugins { .. }))
    }

    /// A load-order file couldn't be read or written, for example a
    /// read-only `plugins.txt` or one another program has open.
    pub fn is_file_access(&self) -> bool {
        match self {
            Self::LoadOrder(loadorder::Error::IoError(..)) => true,
            #[cfg(target_os = "linux")]
            Self::ProtonPluginList { .. } => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginEntry {
    pub name: String,
    pub active: bool,
    pub is_master: bool,
    pub is_light: bool,
    pub is_medium: bool,
    pub masters: Vec<String>,
    /// Missing files, plus disabled masters required by an active plugin.
    pub missing_masters: Vec<String>,
    pub locked: bool,
    /// The header couldn't be read, so the flags and masters are unknown.
    #[serde(default)]
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortResult {
    pub order: Vec<String>,
}

pub struct PluginManager {
    game: GameType,
    enderal: bool,
    install: PathBuf,
    local: PathBuf,
    settings: GameSettings,
}

impl PluginManager {
    pub fn uses_timestamps(&self) -> bool {
        self.settings.load_order_method() == loadorder::LoadOrderMethod::Timestamp
    }

    pub fn new(game: &GameDef, install: &Path) -> Result<Self, PluginError> {
        game_type(game)?;
        if game.family == GameFamily::OblivionRemastered {
            // libloadorder and libloot resolve both lists inside the game Data
            // directory. This game has no per-user load-order directory.
            // https://github.com/Ortham/libloadorder/blob/18.8.2/src/game_settings.rs
            return Self::with_local_app_data(game, install, Path::new(""));
        }
        #[cfg(target_os = "linux")]
        return Err(PluginError::NoProtonLocalAppData);
        #[cfg(not(target_os = "linux"))]
        {
            let folder = game
                .local_app_data_dir
                .as_deref()
                .filter(|folder| !folder.is_empty())
                .ok_or_else(|| PluginError::NoLocalDirectory(game.id.to_string()))?;
            let root = std::env::var_os("LOCALAPPDATA")
                .filter(|value| !value.is_empty())
                .ok_or(PluginError::NoLocalAppData)?;
            Self::with_local_app_data(game, install, &PathBuf::from(root).join(folder))
        }
    }

    /// Use the exact per-game LocalAppData folder (the parent of plugins.txt).
    pub fn with_local_app_data(
        game: &GameDef,
        install: &Path,
        local: &Path,
    ) -> Result<Self, PluginError> {
        let enderal = game.id.as_str() == "enderalse";
        let (id, game) = game_type(game)?;
        let settings = GameSettings::with_local_path(id, install, local)?;
        #[cfg(target_os = "linux")]
        if matches!(id, GameId::SkyrimSE | GameId::Fallout4) {
            let path = settings.active_plugins_file();
            normalize_proton_plugin_list(path)
                .map_err(|source| PluginError::ProtonPluginList { path: path.clone(), source })?;
        }
        Ok(Self {
            game,
            enderal,
            install: install.to_path_buf(),
            local: local.to_path_buf(),
            settings,
        })
    }

    pub fn load(&mut self) -> Result<Vec<PluginEntry>, PluginError> {
        let order = self.read_order()?;
        let settings = order.game_settings();
        let names = order.plugin_names();
        let installed: HashSet<_> = names.iter().copied().map(UniCase::new).collect();
        let active: HashSet<_> = order
            .active_plugin_names()
            .into_iter()
            .map(UniCase::new)
            .collect();
        Ok(names
            .into_iter()
            .map(|name| self.entry(settings, name, &installed, &active))
            .collect())
    }

    /// Never fails: one damaged or locked file shouldn't hide the whole list.
    fn entry(
        &self,
        settings: &GameSettings,
        name: &str,
        installed: &HashSet<UniCase<&str>>,
        active: &HashSet<UniCase<&str>>,
    ) -> PluginEntry {
        let is_active = active.contains(&UniCase::new(name));
        let path = unghosted_or_ghosted(settings.plugin_path(name));
        let mut plugin = esplugin::Plugin::new(settings.id().to_esplugin_id(), &path);
        let (masters, unreadable) = match plugin
            .parse_file(esplugin::ParseOptions::header_only())
            .and_then(|()| plugin.masters())
        {
            Ok(masters) => (masters, false),
            Err(error) => {
                tracing::warn!(plugin = name, %error, "couldn't read a plugin header");
                (Vec::new(), true)
            }
        };
        let missing_masters = masters
            .iter()
            .filter(|master| {
                let name = UniCase::new(master.as_str());
                !installed.contains(&name) || (is_active && !active.contains(&name))
            })
            .cloned()
            .collect();
        PluginEntry {
            name: name.to_owned(),
            active: is_active,
            is_master: plugin.is_master_file(),
            is_light: plugin.is_light_plugin(),
            is_medium: plugin.is_medium_plugin(),
            masters,
            missing_masters,
            // Starfield removes Blueprint entries from plugins.txt.
            // https://github.com/loot/loot/issues/2198
            locked: settings.is_implicitly_active(name)
                || self.required(name)
                || (settings.id() == GameId::Starfield
                    && (plugin.is_blueprint_plugin()
                        || name.to_ascii_lowercase().starts_with("blueprintships-"))),
            unreadable,
        }
    }

    /// Scan the physical Data directory when its spelling differs from the
    /// game path built into libloadorder.
    #[cfg(target_os = "linux")]
    pub fn use_proton_data_directory(&mut self, data: PathBuf) {
        if data != self.settings.plugins_directory() {
            let mut paths = self.settings.additional_plugins_directories().to_vec();
            paths.insert(0, data);
            self.settings.set_additional_plugins_directories(paths);
        }
    }

    /// Reorder the given plugins within their current slots. Omitted plugins
    /// keep their positions and activation state.
    pub fn set_order(&mut self, names: &[String]) -> Result<(), PluginError> {
        let mut order = self.read_order()?;
        let names = self.slotted(order.as_ref(), names)?;
        save_order(order.as_mut(), &names)
    }

    /// The whole load order with `names` moved into their current slots, in
    /// the order given.
    fn slotted(
        &self,
        order: &(dyn WritableLoadOrder + Send + Sync),
        names: &[String],
    ) -> Result<Vec<String>, PluginError> {
        let mut indices = Vec::with_capacity(names.len());
        let mut selected = HashSet::with_capacity(names.len());
        for name in names {
            let index = order
                .index_of(name)
                .ok_or_else(|| PluginError::UnknownPlugin(name.clone()))?;
            if !selected.insert(index) {
                return Err(PluginError::DuplicatePlugin(name.clone()));
            }
            indices.push(index);
        }
        let current = order.plugin_names();
        let mut requested = indices.into_iter().map(|index| current[index]);
        let names: Vec<_> = current
            .iter()
            .enumerate()
            .map(|(index, &name)| {
                let name = if selected.contains(&index) {
                    requested.next().unwrap_or(name)
                } else {
                    name
                };
                name.to_owned()
            })
            .collect();
        if let Some(name) = names
            .iter()
            .skip(1)
            .find(|name| self.is_remaster_base(name))
        {
            return Err(PluginError::RequiredPlugin(name.clone()));
        }
        Ok(names)
    }

    /// Applies a remembered plugin list in one write: `order` as in
    /// [`Self::set_order`], then switches plugins off and on. An order the
    /// game would refuse is skipped and a plugin that can't be switched on
    /// (the plugin limit) is returned, so one bad entry doesn't block the
    /// rest. Only a failed read or write of the list is an error.
    pub fn apply(
        &mut self,
        order: &[String],
        deactivate: &[String],
        activate: &[String],
    ) -> Result<Vec<(String, PluginError)>, PluginError> {
        let mut list = self.read_order()?;
        let before: Vec<(String, bool)> = list
            .plugin_names()
            .into_iter()
            .map(|name| (name.to_owned(), list.is_active(name)))
            .collect();
        if !order.is_empty() {
            let reordered = self.slotted(list.as_ref(), order).and_then(|names| {
                let names: Vec<_> = names.iter().map(String::as_str).collect();
                Ok(list.set_load_order(&names)?)
            });
            if let Err(error) = reordered {
                tracing::warn!(%error, "kept the current plugin order");
            }
        }
        for name in deactivate {
            if self.required(name) {
                continue;
            }
            if let Err(error) = list.deactivate(name) {
                tracing::warn!(plugin = %name, %error, "couldn't switch a plugin off");
            }
        }
        let mut failures = Vec::new();
        for name in activate {
            if let Err(error) = list.activate(name) {
                failures.push((name.clone(), PluginError::from(error)));
            }
        }
        let after: Vec<(String, bool)> = list
            .plugin_names()
            .into_iter()
            .map(|name| (name.to_owned(), list.is_active(name)))
            .collect();
        if after != before {
            list.save()?;
        }
        Ok(failures)
    }

    pub fn set_active(&mut self, name: &str, active: bool) -> Result<(), PluginError> {
        if self.required(name) && !active {
            return Err(PluginError::RequiredPlugin(name.to_owned()));
        }
        let mut order = self.read_order()?;
        if active {
            order.activate(name)?;
        } else {
            order.deactivate(name)?;
        }
        Ok(order.save()?)
    }

    pub fn sort(&mut self, masterlist: Option<&Path>) -> Result<SortResult, PluginError> {
        let mut order = self.read_order()?;
        let names = order.plugin_names();
        let paths: Vec<_> = names
            .iter()
            .map(|name| order.game_settings().plugin_path(name))
            .collect();
        let mut loot = Game::with_local_path(self.game, &self.install, &self.local)
            .map_err(|error| loot_error("opening game", error))?;
        #[cfg(target_os = "linux")]
        if !self.settings.additional_plugins_directories().is_empty() {
            loot.set_additional_data_paths(self.settings.additional_plugins_directories().to_vec())
                .map_err(|error| loot_error("setting data paths", error))?;
        }
        if let Some(masterlist) = masterlist {
            loot.database()
                .write()
                .map_err(|error| loot_error("locking metadata", error))?
                .load_masterlist(masterlist)
                .map_err(|error| loot_error("loading masterlist", error))?;
        }
        loot.load_current_load_order_state()
            .map_err(|error| loot_error("loading current order", error))?;
        let paths: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
        loot.load_plugins(&paths)
            .map_err(|error| loot_error("loading plugins", error))?;
        let mut sorted = loot
            .sort_plugins(&names)
            .map_err(|error| loot_error("sorting plugins", error))?;
        if let Some(index) = sorted.iter().position(|name| self.is_remaster_base(name)) {
            sorted[..=index].rotate_right(1);
        }
        if names.iter().copied().ne(sorted.iter().map(String::as_str)) {
            save_order(order.as_mut(), &sorted)?;
        }
        Ok(SortResult { order: sorted })
    }

    fn read_order(&self) -> Result<Box<dyn WritableLoadOrder + Send + Sync>, PluginError> {
        let mut settings = self.settings.clone();
        settings.refresh_implicitly_active_plugins()?;
        let mut order = settings.into_load_order();
        order.load()?;
        // The list is honored literally. The main master has to load first
        // for the game to start a new game or load a save.
        // https://github.com/loot/loot/issues/2084
        if self.game == GameType::OblivionRemastered
            && let Some(index) = order.index_of("Oblivion.esm")
        {
            if index != 0 {
                order.set_plugin_index("Oblivion.esm", 0)?;
            }
            if !order.is_active("Oblivion.esm") {
                order.activate("Oblivion.esm")?;
            }
        }
        if self.enderal {
            // The launcher and MO2 keep these bundled plugins enabled.
            // https://github.com/ModOrganizer2/modorganizer-game_bethesda/blob/master/src/games/enderalse/enderalsegameplugins.cpp
            for name in ENDERAL_PRIMARY {
                if order.index_of(name).is_some() && !order.is_active(name) {
                    order.activate(name)?;
                }
            }
        }
        Ok(order)
    }

    fn is_remaster_base(&self, name: &str) -> bool {
        self.game == GameType::OblivionRemastered && name.eq_ignore_ascii_case("Oblivion.esm")
    }

    fn required(&self, name: &str) -> bool {
        self.is_remaster_base(name) || self.enderal && is_enderal_primary(name)
    }

    /// Rewrites the on-disk lists after managed plugins were removed, so they
    /// no longer name files that are gone (as Vortex does). Libloadorder
    /// drops missing files when reading the current order.
    pub fn prune_removed(&mut self, names: &[String]) -> Result<(), PluginError> {
        if !self.settings.active_plugins_file().is_file() || names.is_empty() {
            return Ok(());
        }
        let mut order = self.read_order()?;
        if names.iter().any(|name| order.index_of(name).is_none()) {
            order.save()?;
        }
        Ok(())
    }
}

/// Wrye Bash ghosts inactive plugins as `X.esp.ghost`, which libloadorder
/// lists as `X.esp`. Its `plugin_path` resolves the suffix only in additional
/// plugin directories, so resolve it here for the main one. Read-only: the
/// file is never renamed.
fn unghosted_or_ghosted(path: PathBuf) -> PathBuf {
    if path.exists() {
        return path;
    }
    let mut ghosted = path.clone().into_os_string();
    ghosted.push(".ghost");
    let ghosted = PathBuf::from(ghosted);
    if ghosted.exists() { ghosted } else { path }
}

const ENDERAL_PRIMARY: &[&str] = &["Enderal - Forgotten Stories.esm", "SkyUI_SE.esp"];

fn is_enderal_primary(name: &str) -> bool {
    ENDERAL_PRIMARY
        .iter()
        .any(|plugin| name.eq_ignore_ascii_case(plugin))
}

fn save_order(order: &mut dyn WritableLoadOrder, names: &[String]) -> Result<(), PluginError> {
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    order.set_load_order(&names)?;
    Ok(order.save()?)
}

#[cfg(target_os = "linux")]
fn normalize_proton_plugin_list(path: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use std::io::{Error, ErrorKind};

    let directory = path.parent().expect("plugin path has a parent");
    let expected = path.file_name().expect("plugin path has a file name");
    let entries = match directory.read_dir() {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut existing = None;
    for entry in entries {
        let name = entry?.file_name();
        if name.eq_ignore_ascii_case(expected) && existing.replace(name).is_some() {
            return Err(Error::new(ErrorKind::AlreadyExists, "Multiple plugin lists differ only by case."));
        }
    }
    if let Some(name) = existing
        && name != expected
        && !path.exists()
    {
        // libloadorder 18.8 and LOOT both use Plugins.txt. Move an existing
        // case variant without replacing a list created by the game meanwhile.
        let old = directory.join(name);
        match renameat_with(CWD, &old, CWD, path, RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(rustix::io::Errno::NOENT) if path.is_file() && !old.exists() => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn game_type(game: &GameDef) -> Result<(GameId, GameType), PluginError> {
    match game.id.as_str() {
        "skyrimse" => Ok((GameId::SkyrimSE, GameType::SkyrimSE)),
        "enderalse" => Ok((GameId::SkyrimSE, GameType::SkyrimSE)),
        "fallout4" => Ok((GameId::Fallout4, GameType::Fallout4)),
        "skyrimvr" => Ok((GameId::SkyrimVR, GameType::SkyrimVR)),
        "fallout4vr" => Ok((GameId::Fallout4VR, GameType::Fallout4VR)),
        "falloutnv" => Ok((GameId::FalloutNV, GameType::FalloutNV)),
        // libloadorder uses file timestamps for Fallout 3. Its plugins.txt
        // controls activation, and neither the game nor esplugin uses ESLs.
        "fallout3" => Ok((GameId::Fallout3, GameType::Fallout3)),
        "oblivion" => Ok((GameId::Oblivion, GameType::Oblivion)),
        "oblivionremastered" => Ok((GameId::OblivionRemastered, GameType::OblivionRemastered)),
        "starfield" => Ok((GameId::Starfield, GameType::Starfield)),
        "skyrim" => Ok((GameId::Skyrim, GameType::Skyrim)),
        id => Err(PluginError::UnsupportedGame(id.to_owned())),
    }
}

fn loot_error(action: &'static str, error: impl std::fmt::Display) -> PluginError {
    PluginError::Loot {
        action,
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests;
