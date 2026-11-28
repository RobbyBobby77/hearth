use crate::game::GameId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type ModId = i64;
pub type ProfileId = i64;

/// Where a mod came from on Nexus Mods, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NexusRef {
    pub domain: String,
    pub mod_id: u64,
    pub file_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ModSource {
    Nexus(NexusRef),
    /// Installed from a local archive.
    Archive { path: PathBuf },
}

/// Which directory a mod's staged files deploy into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployTarget {
    /// The game's `mod_dir` (e.g. `Data`).
    ModDir,
    /// The game install root (script extenders, ENB, DLL loaders).
    GameRoot,
}

/// An installed mod. Its files live in `staging_dir`, laid out relative to its
/// deploy target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRecord {
    pub id: ModId,
    pub game: GameId,
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub source: Option<ModSource>,
    pub staging_dir: PathBuf,
    pub target: DeployTarget,
    /// Unix seconds.
    pub installed_at: i64,
    /// Assigned category. `None` means a Nexus mod is still waiting for the
    /// gentle category backfill. Local mods are given Uncategorized on insert.
    pub category_id: Option<crate::categories::CategoryId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub game: GameId,
    pub name: String,
    /// When set, this profile keeps its own copies of the game's INI files.
    #[serde(default)]
    pub separate_inis: bool,
    /// When set, this profile's saves live in Hearth's data folder.
    #[serde(default)]
    pub local_saves: bool,
}

/// A mod's state inside one profile. Higher `priority` wins file conflicts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileMod {
    pub profile: ProfileId,
    pub mod_id: ModId,
    pub enabled: bool,
    pub priority: i64,
}

/// Records which mod provides a file after conflict resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictWinner {
    /// Path relative to the deploy target, forward slashes, lower-cased.
    pub path: String,
    pub winner: ModId,
    pub losers: Vec<ModId>,
}
