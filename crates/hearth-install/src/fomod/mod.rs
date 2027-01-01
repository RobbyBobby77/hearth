//! FOMOD XML model, wizard state, and installation planning.

mod resolve;
mod xml;

pub use resolve::{
    default_selections, module_dependencies_met, plugin_type, resolve, validate, visible_steps,
};
pub use xml::parse;

pub fn resolve_for_game(
    cfg: &ModuleConfig,
    base: &std::path::Path,
    selections: &Selections,
    env: &FomodEnv,
    game: &hearth_core::GameDef,
) -> Result<crate::InstallPlan, crate::InstallError> {
    use hearth_core::GameFamily;

    let plan = resolve(cfg, base, selections, env)?;
    // These installers interpret the selected destinations as a game layout.
    // Their mod directories are the game root, so raw FOMOD paths bypass that routing.
    let routed = match game.family {
        GameFamily::OblivionRemastered => return crate::oblivion_remastered::route_fomod(plan),
        GameFamily::EldenRing => crate::elden_ring::plan_files(&plan.files),
        GameFamily::HogwartsLegacy => crate::hogwarts::plan_files(&plan.files),
        GameFamily::Generic if game.support == hearth_core::GameSupport::Community => {
            crate::install_rules::plan_files(&plan.files, game)
        }
        GameFamily::Generic if crate::packages::supported(game.id.as_str()) => {
            crate::packages::plan_files(game.id.as_str(), &plan.files)
        }
        GameFamily::ReEngine => crate::monster_hunter::plan_files(&plan.files, ""),
        GameFamily::KingdomCome => crate::kingdom_come::plan_fomod(&plan.files, &base.join(".hearth-kcd")),
        _ => return Ok(plan),
    }?;
    routed.ok_or(crate::InstallError::UnsupportedFomodLayout)
}

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleConfig {
    pub module_name: String,
    pub module_name_position: TitlePosition,
    pub module_name_colour: String,
    pub module_image: Option<ModuleImage>,
    pub info: Option<ModuleInfo>,
    pub module_dependencies: Option<Dependencies>,
    pub required_install_files: Vec<FileRule>,
    /// Steps, groups, and plugins are stored in display order. Indices refer to these vectors.
    pub steps: Vec<Step>,
    pub conditional_file_installs: Vec<ConditionalFiles>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitlePosition {
    #[default]
    Left,
    Right,
    RightOfImage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleImage {
    pub path: Option<String>,
    pub show_image: bool,
    pub show_fade: bool,
    pub height: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleInfo {
    pub name: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    pub website: Option<String>,
    pub id: Option<String>,
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub visible: Option<Dependencies>,
    pub groups: Vec<Group>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub kind: GroupType,
    pub plugins: Vec<Plugin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupType {
    SelectExactlyOne,
    SelectAtMostOne,
    SelectAtLeastOne,
    SelectAll,
    SelectAny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    pub name: String,
    pub description: String,
    pub image: Option<String>,
    pub files: Vec<FileRule>,
    pub condition_flags: Vec<ConditionFlag>,
    pub type_descriptor: TypeDescriptor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConditionFlag {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeDescriptor {
    pub default_type: PluginType,
    /// The first matching pattern overrides the default.
    pub patterns: Vec<TypePattern>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginType {
    Required,
    #[default]
    Optional,
    Recommended,
    NotUsable,
    CouldBeUsable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypePattern {
    pub dependencies: Dependencies,
    pub plugin_type: PluginType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConditionalFiles {
    pub dependencies: Dependencies,
    pub files: Vec<FileRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRule {
    pub kind: FileKind,
    pub source: String,
    pub destination: Option<String>,
    pub priority: i64,
    pub always_install: bool,
    pub install_if_usable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    File,
    Folder,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependencies {
    pub operator: Operator,
    pub conditions: Vec<Dependency>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operator {
    #[default]
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Dependency {
    File { file: String, state: FileState },
    Flag { flag: String, value: String },
    Game { version: String },
    Fomm { version: String },
    ScriptExtender { extender: String, version: String },
    Composite { dependencies: Dependencies },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileState {
    Active,
    Inactive,
    Missing,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FomodEnv {
    pub installed_files: HashSet<String>,
    pub active_plugins: HashSet<String>,
    /// The game executable's file version. `None` when it can't be read;
    /// game version conditions then compare against version 0.
    pub game_version: Option<String>,
    /// The script extender loader's file version. `None` when the extender
    /// isn't installed or its version can't be read. Unlike Vortex, an unknown
    /// version satisfies extender conditions: the loader's version resource
    /// isn't confirmed for every extender and can't be read on Linux, so
    /// failing them would hide options from players who have the extender.
    pub script_extender_version: Option<String>,
}

/// A map of step indices to group indices to sets of plugin indices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Selections(pub BTreeMap<usize, BTreeMap<usize, BTreeSet<usize>>>);

impl Selections {
    pub fn group(&self, step: usize, group: usize) -> Option<&BTreeSet<usize>> {
        self.0.get(&step)?.get(&group)
    }

    pub fn set(&mut self, step: usize, group: usize, plugins: impl IntoIterator<Item = usize>) {
        self.0
            .entry(step)
            .or_default()
            .insert(group, plugins.into_iter().collect());
    }
}
