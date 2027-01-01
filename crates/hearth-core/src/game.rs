use serde::{Deserialize, Serialize};
use std::fmt;

/// Hearth's own id for a game, e.g. `"skyrimse"`. Not the Nexus domain and not
/// a store id, even where the strings coincide.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameId(pub String);

impl GameId {
    pub fn new(s: impl Into<String>) -> Self {
        GameId(s.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Engine family; decides which installer heuristics, plugin handling and
/// load-order rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameFamily {
    /// Creation Engine games with plugins.txt (Skyrim SE/AE, Fallout 4, ...).
    Bethesda,
    /// Oblivion's Gamebryo plugins alongside Unreal Engine mods.
    OblivionRemastered,
    /// Cyberpunk 2077 with game-root-relative mod layouts.
    RedEngine,
    /// Baldur's Gate 3 packages and the Public profile's load order.
    BaldursGate3,
    /// The Sims 4 reads packages and scripts from a Documents folder.
    #[serde(rename = "sims4")]
    Sims4,
    /// Kingdom Come: Deliverance II. Each mod is `Mods/<modid>` and
    /// `Mods/mod_order.txt` is a whitelist. The last line wins.
    KingdomCome,
    /// RE Engine games whose mods land in the game folder. Monster Hunter
    /// Wilds is the first: REFramework, a `natives/` tree, and `.pak` files.
    /// This is not CDPR's `RedEngine`.
    ReEngine,
    /// Elden Ring. Mod Engine 2 reads `Game/modengine2/config_eldenring.toml`.
    /// The first enabled mod wins. Seamless Co-op stays in the `Game` folder.
    EldenRing,
    /// Hogwarts Legacy. Pak order is a Vortex-style prefix on
    /// `Phoenix/Content/Paks/~mods/<id>` (the last folder wins). Lua mods are
    /// listed in `Phoenix/Binaries/Win64/Mods/Mods.txt`.
    HogwartsLegacy,
    /// Uses the generic installer unless the game ID selects its own rules.
    Generic,
}

impl GameFamily {
    pub fn uses_bethesda_plugins(self) -> bool {
        matches!(self, Self::Bethesda | Self::OblivionRemastered)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameSupport {
    #[default]
    Full,
    Basic,
    /// A reviewed definition that uses one of the built-in layouts.
    Community,
    /// Has its own rules, but still needs testing with the real game. Players
    /// see "Beta", because "Experimental" marks games set up with Ask Hearth.
    Beta,
}

/// Where a game install was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameStore {
    Steam,
    Gog,
    Epic,
    Xbox,
    Manual,
}

/// Store identifiers used to locate an install.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreIds {
    pub steam: Vec<u32>,
    pub gog: Vec<String>,
    pub epic: Vec<String>,
    pub xbox: Vec<String>,
}

/// Static description of a supported game. Data-driven so adding a game means
/// adding a definition, not code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDef {
    pub id: GameId,
    pub name: String,
    /// Nexus Mods domain slug, e.g. `"skyrimspecialedition"`.
    pub nexus_domain: String,
    pub family: GameFamily,
    #[serde(default)]
    pub support: GameSupport,
    pub store_ids: StoreIds,
    /// Executable relative to the install root, used to verify a candidate path.
    pub executable: String,
    /// Additional install-relative files or directories that must exist.
    #[serde(default)]
    pub required_files: Vec<String>,
    /// Directory mods deploy into, relative to the install root (`"Data"` for
    /// Bethesda games, `""` for the root itself).
    pub mod_dir: String,
    #[serde(default)]
    pub install_rules: crate::install_rules::InstallRules,
    /// Optional script-extender loader relative to the install root
    /// (e.g. `"skse64_loader.exe"`); launched instead of `executable` if present.
    pub script_extender: Option<String>,
    /// Folder name under `%LOCALAPPDATA%` holding plugins.txt (Bethesda only),
    /// e.g. `"Skyrim Special Edition"`.
    pub local_app_data_dir: Option<String>,
    /// Folder name under `Documents\My Games` holding INIs and saves.
    pub my_games_dir: Option<String>,
}
