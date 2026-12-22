//! Data sent to the UI. Mirrors `app/src/lib/api.ts` exactly (camelCase JSON);
//! change both together.

use hearth_core::{CategoryKind, DeployTarget, GameFamily, GameStore, GameSupport};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedInstallView {
    pub path: String,
    pub store: GameStore,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub id: i64,
    pub name: String,
    /// How many mods this profile turns on.
    pub enabled_mods: u64,
    /// This profile keeps its own copies of the game's INI files.
    pub separate_settings: bool,
    /// This profile's saves live in Hearth's data folder.
    pub local_saves: bool,
    /// Where this profile's own saves remain after the profile is deleted.
    pub local_save_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameView {
    pub id: String,
    pub name: String,
    pub nexus_domain: String,
    pub family: GameFamily,
    pub support: GameSupport,
    /// Set up on this PC with Ask Hearth, not one of Hearth's own games.
    pub custom: bool,
    pub managed: bool,
    pub path: Option<String>,
    pub store: Option<GameStore>,
    pub detected: Vec<DetectedInstallView>,
    pub profiles: Vec<ProfileView>,
    pub active_profile: Option<i64>,
    pub has_script_extender: bool,
    /// "Remove all mods from game folder" ran and nothing has deployed since.
    pub mods_removed: bool,
    pub script_extender_name: Option<String>,
    pub staging_dir: Option<String>,
    /// For artwork (Steam's public header image); `None` when not sold on Steam.
    pub steam_app_id: Option<u32>,
    /// Bethesda games (and Oblivion Remastered) can keep per-profile INI files.
    pub manages_inis: bool,
    /// The same games, except Oblivion Remastered, can keep per-profile saves.
    pub manages_local_saves: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IniFileView {
    pub storage: String,
    pub name: String,
}

/// An INI's text and the revision that `write_game_ini` must send back.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IniTextView {
    pub text: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveGapView {
    pub name: String,
    /// `missing` or `disabled`.
    pub kind: String,
    pub mod_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveView {
    pub path: String,
    pub file_name: String,
    pub character: Option<String>,
    pub level: Option<u32>,
    pub location: Option<String>,
    pub play_time: Option<String>,
    pub saved_at: Option<i64>,
    pub thumbnail: Option<String>,
    pub readable: bool,
    pub note: Option<String>,
    pub gaps: Vec<SaveGapView>,
    /// Plain sentence such as "This save needs 3 mods you don't have enabled",
    /// or one saying the save's mod list couldn't be read (then `gaps` is empty).
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameOverview {
    pub id: String,
    pub store: GameStore,
    pub mod_count: u64,
    pub enabled_count: u64,
    pub active_profile_name: Option<String>,
    /// Seconds since the Unix epoch.
    pub last_deployed_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NexusUserView {
    pub name: String,
    pub user_id: u64,
    pub is_premium: bool,
    pub avatar: Option<String>,
    pub profile_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateView {
    pub version: String,
    pub games: Vec<GameView>,
    pub active_game: Option<String>,
    pub nexus: Option<NexusUserView>,
    /// True when this build has a Nexus OAuth client id. The API-key flow is unchanged when false.
    pub nexus_oauth: bool,
    pub nxm_registered: bool,
    pub linux: bool,
    /// The player lets Hearth check Nexus Mods without being asked.
    pub automatic_checks: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NexusLinkView {
    pub domain: String,
    pub mod_id: u64,
    pub file_id: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModView {
    pub id: i64,
    /// The game the mod belongs to. An install can finish after the player
    /// switched to another game.
    pub game: hearth_core::GameId,
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub enabled: bool,
    pub priority: i64,
    pub target: DeployTarget,
    pub installed_at: i64,
    pub nexus: Option<NexusLinkView>,
    pub file_count: u64,
    pub size_bytes: u64,
    pub overwrites: u64,
    pub overwritten_by: u64,
    pub category_id: Option<i64>,
    pub category_name: String,
    /// True while a Nexus mod is still waiting for the rate-limited lookup.
    /// The name is Uncategorized until that lookup lands.
    pub category_pending: bool,
}

/// The files one mod shares with another enabled mod, from the last plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModConflictGroup {
    pub other_id: i64,
    pub other_name: String,
    /// True when this mod's copy is the one deployed (it sits lower in the list).
    pub wins: bool,
    /// Every shared file with this mod, even past the listed ones.
    pub total: u64,
    /// The first few shared files, as deployed, relative to the game folder
    /// (or the game's Mods folder for mods deployed there).
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryView {
    pub id: i64,
    pub name: String,
    pub kind: CategoryKind,
    pub nexus_id: Option<u64>,
    pub renamed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftModView {
    pub id: i64,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub enabled: bool,
    pub priority: i64,
    pub category_name: String,
    /// `nexus`, `bundle`, or `missing`.
    pub source: String,
    pub nexus_mod_id: Option<u64>,
    pub nexus_file_id: Option<u64>,
    pub archive_name: Option<String>,
    pub has_fomod: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftPluginView {
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionDraftView {
    pub mods: Vec<DraftModView>,
    pub plugins: Vec<DraftPluginView>,
    /// False when this game has no load order Hearth can read.
    pub plugins_known: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedModView {
    pub mod_id: i64,
    pub optional: bool,
    pub instructions: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthoredExportView {
    pub revision: u64,
    pub path: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthoredCollectionView {
    pub id: i64,
    pub name: String,
    pub author: String,
    pub summary: String,
    pub version: String,
    pub revision: u64,
    pub image_path: Option<String>,
    pub exports: Vec<AuthoredExportView>,
    pub mods: Vec<SavedModView>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveModsResult {
    pub removed: Vec<i64>,
    pub failures: Vec<RemoveModFailure>,
    pub deployment: Option<DeploySummary>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveModFailure {
    pub mod_id: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModUpdateView {
    pub mod_id: i64,
    pub game: hearth_core::GameId,
    pub file_id: u64,
    pub version: Option<String>,
    pub collection: Option<CollectionUpdateView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionUpdateView {
    pub name: String,
    pub tested_version: Option<String>,
}

/// A collection with mods installed in the active game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledCollectionView {
    /// The Nexus slug, or `name:<name>` for records that never had one.
    pub key: String,
    pub slug: Option<String>,
    pub name: String,
    pub revision: Option<u64>,
    /// From the last update check. `None` until one ran, and for local files.
    pub latest_revision: Option<u64>,
    pub update_available: bool,
    /// An install of this collection (an update) is running now.
    pub installing: bool,
    /// Has a page on Nexus Mods (not opened from a file).
    pub on_nexus: bool,
    pub mod_ids: Vec<i64>,
    /// Of `mod_ids`, how many are on in the current profile.
    pub enabled: usize,
    /// Entries of the last finished install that aren't installed now.
    /// `None` when no install record is left to compare with.
    pub missing: Option<usize>,
    /// What "Remove collection" uninstalls, and what it keeps and why.
    pub remove: Vec<i64>,
    pub keep: Vec<KeptModView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptModView {
    pub mod_id: i64,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserGuide {
    pub kind: &'static str,
    pub session: String,
    pub index: usize,
    pub count: usize,
    pub mod_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveOverrideView {
    pub name: String,
    pub count: u64,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub name: String,
    pub active: bool,
    pub is_master: bool,
    pub is_light: bool,
    pub is_medium: bool,
    pub masters: Vec<String>,
    pub missing_masters: Vec<String>,
    pub locked: bool,
    pub load_index: Option<String>,
    /// Cyberpunk: the mod that shipped this archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Cyberpunk: later mods whose resources this archive wins.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<ArchiveOverrideView>,
    /// Cyberpunk: the file is listed, but its table could not be read.
    #[serde(skip_serializing_if = "is_false")]
    pub unreadable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadStateView {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadView {
    pub id: u64,
    pub name: String,
    pub state: DownloadStateView,
    pub received: u64,
    pub total: Option<u64>,
    pub speed: u64,
    pub error: Option<String>,
    pub path: Option<String>,
    pub nexus: Option<NexusLinkView>,
    pub installed: bool,
    pub mod_update: bool,
    /// The game it will install into ("A or B" when Hearth had to guess).
    pub game: Option<String>,
    /// The mod's name on Nexus Mods, when known; `name` is the archive's.
    pub mod_name: Option<String>,
    /// Left unfinished when Hearth last closed; Retry starts it over.
    pub interrupted: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploySummary {
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    pub copied: u64,
    pub conflicts: u64,
    pub duration_ms: u64,
    pub preserved: Vec<String>,
    /// Plugins this deploy couldn't switch on. The next deploy tries again.
    pub plugin_failures: Vec<PluginFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFailure {
    pub name: String,
    /// Plain-language cause and what to do next.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportItem {
    pub name: String,
    pub summary: String,
}

/// What the preview dialog shows before the zip is written.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportPreview {
    pub items: Vec<ReportItem>,
    pub text: String,
    /// Folder the save dialog opens in. Not written into the report.
    pub default_directory: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSaved {
    pub path: String,
    pub directory: String,
}

// ---- FOMOD -------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionStateView {
    Required,
    Optional,
    Recommended,
    NotUsable,
    CouldBeUsable,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKindView {
    ExactlyOne,
    AtMostOne,
    AtLeastOne,
    All,
    Any,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodOptionView {
    pub name: String,
    pub description: String,
    pub image: Option<String>,
    pub state: OptionStateView,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodGroupView {
    pub name: String,
    pub kind: GroupKindView,
    pub options: Vec<FomodOptionView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodStepView {
    pub name: String,
    pub groups: Vec<FomodGroupView>,
}

/// `selections[step][group]` = chosen option indices (dense arrays).
pub type SelectionsView = Vec<Vec<Vec<usize>>>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodView {
    pub session: String,
    pub mod_name: String,
    pub image: Option<String>,
    pub steps: Vec<FomodStepView>,
    pub visible_steps: Vec<usize>,
    pub selections: SelectionsView,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum InstallOutcome {
    Installed {
        r#mod: ModView,
    },
    Fomod {
        fomod: FomodView,
    },
    NeedsRoot {
        session: String,
        name: String,
        tree: Vec<String>,
    },
    /// The mod is already installed; the player picks what to do.
    Duplicate {
        session: String,
        name: String,
        version: Option<String>,
        existing: DuplicateModView,
        /// The name a new copy would get.
        copy: String,
    },
}

/// The installed mod a new install would duplicate.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateModView {
    pub id: i64,
    pub name: String,
    pub version: Option<String>,
}

// ---- Collections -------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CollectionSourceKindView {
    Nexus,
    Bundle,
    Browse,
    Direct,
    Manual,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionModView {
    pub key: String,
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub optional: bool,
    pub source: CollectionSourceKindView,
    pub size_bytes: Option<u64>,
    pub phase: u32,
    pub instructions: Option<String>,
    pub already_installed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionPreview {
    pub slug: String,
    pub revision: u64,
    pub name: String,
    pub author: String,
    pub summary: String,
    pub image: Option<String>,
    pub game_id: String,
    pub game_name: String,
    pub adult: bool,
    pub total_bytes: u64,
    pub mods: Vec<CollectionModView>,
    pub can_auto_download: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollectionItemState {
    Pending,
    WaitingUser,
    Downloading,
    Installing,
    Installed,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionItemProgress {
    pub key: String,
    pub name: String,
    pub state: CollectionItemState,
    pub received: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
    pub url: Option<String>,
    /// The archive is waiting for the player to pick its mod folder.
    pub needs_root: bool,
    /// Waits for a "Slow download" click on its Nexus Mods page (free
    /// accounts). Other waiting items come from outside Nexus Mods.
    pub needs_click: bool,
}

/// A waiting install whose archive needs the player to pick the mod folder.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootChoiceView {
    pub session: String,
    pub name: String,
    pub tree: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollectionStage {
    Paused,
    Downloading,
    Deploying,
    Ordering,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionProgress {
    pub session: String,
    pub name: String,
    pub phase: u32,
    pub phases: u32,
    pub stage: CollectionStage,
    pub error: Option<String>,
    pub items: Vec<CollectionItemProgress>,
    /// While Nexus Mods' request limit holds the collection's downloads back:
    /// the Unix time they continue.
    pub limited_until: Option<u64>,
}
