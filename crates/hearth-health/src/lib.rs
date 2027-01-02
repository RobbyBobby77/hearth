//! Read-only, plain-language checks for installed mods and deployed setups.

mod elden_ring;
mod extenders;
mod hogwarts;
mod kingdom_come;
mod oblivion_remastered;
mod loaders;
mod re_engine;
mod plugin_header;
mod red_engine;
mod sims4;
mod stardew;
mod starfield;
mod witcher;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, DirEntry};
use std::io;
use std::path::{Path, PathBuf};

use hearth_core::{DeployTarget, GameDef, GameFamily, GameStore, GameSupport, ModId};
use serde::Serialize;
use unicase::UniCase;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub code: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub mod_id: Option<ModId>,
    pub plugin: Option<String>,
    pub fix: Option<Fix>,
    /// Wording for when several mods report this problem and it is shown
    /// once, with the mods listed. `None` keeps `title` and `detail`, which
    /// must then not name the mod.
    pub shared: Option<SharedText>,
}

/// Title and detail for one problem that several mods share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedText {
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Fix {
    EnablePlugin {
        name: String,
    },
    EnableMod {
        mod_id: ModId,
    },
    SortPlugins,
    Redeploy,
    OpenNexusMod {
        domain: String,
        mod_id: u64,
        name: String,
    },
    OpenUrl {
        url: String,
    },
}

#[derive(Debug, Serialize)]
pub struct ModCheck<'a> {
    pub game: &'a GameDef,
    pub store: GameStore,
    pub my_games: Option<&'a Path>,
    pub external_mods: Option<&'a Path>,
    pub game_root: &'a Path,
    pub mod_id: ModId,
    pub mod_name: &'a str,
    pub staging_dir: &'a Path,
    pub target: DeployTarget,
    pub archive_md5: Option<&'a str>,
    pub expected_md5: Option<&'a str>,
    /// Plugins in the game data folder and in enabled mods.
    pub available_plugins: &'a [String],
    /// Other enabled Cyberpunk mods' staging roots, with game-root-relative
    /// files. Use an empty slice when no other enabled mods are available.
    pub other_enabled_staging: &'a [&'a Path],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginState {
    pub name: String,
    pub active: bool,
    pub is_master: bool,
    pub is_light: bool,
    pub is_medium: bool,
    pub masters: Vec<String>,
    pub missing_masters: Vec<String>,
}

/// One enabled mod's archives win `files` resources over another mod's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveOverride {
    pub winner: String,
    pub loser: String,
    pub files: u64,
}

/// Plain-language warnings for Cyberpunk archives that change the same files.
/// The app supplies the pairs; this crate does not read archives.
pub fn archive_override_issues(pairs: &[ArchiveOverride]) -> Vec<Issue> {
    red_engine::archive_override_issues(pairs)
}

pub use elden_ring::mod_file_override_issues;
pub use hogwarts::{file_override_pairs, pak_override_issues as hogwarts_pak_override_issues};
pub use kingdom_come::{
    duplicate_mod_id_issues, pak_override_issues, pak_pairs, read_pak_paths, user_cfg_issues,
};

#[derive(Debug, Serialize)]
pub struct SetupCheck<'a> {
    pub game: &'a GameDef,
    pub game_root: &'a Path,
    pub mod_dir: &'a Path,
    /// Installed plugins in load order, including inactive and base-game plugins.
    pub plugins: &'a [PluginState],
}

impl Issue {
    fn new(code: &str, severity: Severity, title: &str, detail: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity,
            title: title.into(),
            detail: detail.into(),
            mod_id: None,
            plugin: None,
            fix: None,
            shared: None,
        }
    }

    /// Wording for when this problem is shown once for several mods.
    fn shared(mut self, title: impl Into<String>, detail: impl Into<String>) -> Self {
        self.shared = Some(SharedText { title: title.into(), detail: detail.into() });
        self
    }

    fn for_plugin(mut self, name: &str) -> Self {
        self.plugin = Some(name.into());
        self
    }

    fn with_fix(mut self, fix: Fix) -> Self {
        self.fix = Some(fix);
        self
    }
}

fn sorted_issues(mut issues: Vec<Issue>) -> Vec<Issue> {
    issues.sort_unstable_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.plugin.cmp(&b.plugin))
            .then_with(|| a.mod_id.cmp(&b.mod_id))
            .then_with(|| a.detail.cmp(&b.detail))
            .then_with(|| a.fix.cmp(&b.fix))
    });
    issues.dedup();
    issues
}

/// Check the contents of one newly installed mod before it is deployed.
pub fn check_mod(input: &ModCheck<'_>) -> Vec<Issue> {
    if matches!(input.game.support, GameSupport::Basic | GameSupport::Community) {
        return check_imported_frameworks(input);
    }
    let mut issues = Vec::new();

    if let (Some(actual), Some(expected)) = (input.archive_md5, input.expected_md5)
        && !actual.eq_ignore_ascii_case(expected)
    {
        issues.push(Issue::new(
            "download-corrupted",
            Severity::Error,
            "The download looks corrupted",
            "The downloaded file differs from the one the mod site expected, so the mod may fail to install or work. Download it again and reinstall it.",
        ).shared(
            "These downloads look corrupted",
            "The downloaded files differ from the ones the mod site expected, so these mods may fail to install or work. Download them again and reinstall them.",
        ));
    }

    // Limit the contents scan to real files and directories so a staging
    // junction or directory symlink cannot send it outside the mod's tree.
    let mut entries = Vec::new();
    let mut readable = true;
    match fs::read_dir(input.staging_dir) {
        Ok(dir) => {
            for result in dir {
                match result.and_then(StagedEntry::new) {
                    Ok(Some(entry)) => entries.push(entry),
                    Ok(None) => {}
                    Err(_) => readable = false,
                }
            }
        }
        Err(err) => readable = err.kind() == io::ErrorKind::NotFound,
    }

    let mut has_files = entries.iter().any(|entry| !entry.is_dir);
    if !has_files {
        match contains_files(entries.iter().map(|entry| entry.entry.path()).collect()) {
            Ok(found) => has_files = found,
            Err(_) => readable = false,
        }
    }
    if !has_files {
        issues.push(if readable {
            Issue::new(
                "empty-mod", Severity::Error, "This mod has no files",
                "There are no files for the game to load. Reinstall the mod and check that you chose an option that includes files.",
            ).shared(
                "These mods have no files",
                "There are no files for the game to load. Reinstall these mods and check that you chose an option that includes files.",
            )
        } else {
            Issue::new(
                "mod-files-unreadable", Severity::Info, "Couldn’t check the mod files",
                "Firefellow couldn’t read all of the mod’s folders. Check that the staging folder is accessible, then reinstall the mod if needed.",
            )
        });
    }

    if input.target == DeployTarget::ModDir && input.game.family != GameFamily::RedEngine {
        check_packaging(input, &entries, &mut issues);
    }
    loaders::check(input, &mut issues);
    if input.game.family == GameFamily::RedEngine {
        red_engine::check(input, &mut issues);
    }
    if input.game.family == GameFamily::KingdomCome {
        kingdom_come::check_mod(input.staging_dir, &mut issues);
    }
    if input.game.family == GameFamily::ReEngine {
        re_engine::check_mod(input, &mut issues);
    }
    if input.game.family == GameFamily::EldenRing {
        elden_ring::check_mod(input, &mut issues);
    }
    if input.game.family == GameFamily::HogwartsLegacy {
        hogwarts::check_mod(input, &mut issues);
    }
    if input.game.id.as_str() == "stardewvalley" {
        stardew::check_mod(input, &mut issues);
    }
    if input.game.family == GameFamily::Sims4 {
        sims4::check_mod(input, &mut issues);
    }
    if input.game.family == GameFamily::OblivionRemastered {
        oblivion_remastered::check_mod(input, &mut issues);
    }
    if input.game.family == GameFamily::Bethesda {
        let plugins: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.is_dir && is_plugin(&entry.name))
            .collect();
        let available: HashSet<_> = input
            .available_plugins
            .iter()
            .map(String::as_str)
            .chain(plugins.iter().map(|entry| entry.name.as_str()))
            .map(UniCase::new)
            .collect();
        for entry in plugins {
            plugin_header::check(
                input.game,
                &entry.entry.path(),
                &entry.name,
                &available,
                &mut issues,
            );
        }
        extenders::check_mod(input, &mut issues);
        if input.game.id.as_str() == "starfield" {
            issues.extend(starfield::check_mod(input));
        }
    }
    for issue in &mut issues {
        issue.mod_id = Some(input.mod_id);
    }
    sorted_issues(issues)
}

fn check_imported_frameworks(input: &ModCheck<'_>) -> Vec<Issue> {
    let rules = &input.game.install_rules;
    let mut checked = std::collections::HashSet::new();
    let mut issues = Vec::new();
    for (location, framework) in rules.rules.iter().filter_map(|rule| {
        Some((rules.location(&rule.target)?, rule.framework?))
    }) {
        let (name, markers, url) = framework.details();
        let xbox = !input.game.store_ids.xbox.is_empty() && input.game_root.join("gamelaunchhelper.exe").is_file();
        let loader_dir = framework.directory(location, xbox);
        let folder = if loader_dir.is_empty() {
            "the game folder".to_owned()
        } else {
            loader_dir.trim_end_matches('/').to_owned()
        };
        let staged_dir = match (input.target, location.base) {
            (DeployTarget::GameRoot, DeployTarget::ModDir) => input.staging_dir.join(&input.game.mod_dir).join(&location.path),
            (actual, expected) if actual == expected => input.staging_dir.join(&location.path),
            _ => continue,
        };
        let mut staged = vec![staged_dir.clone()];
        if input.game.support == hearth_core::GameSupport::Community {
            use hearth_core::install_rules::Framework;
            if framework == Framework::REFramework {
                staged.push(input.staging_dir.join("reframework/plugins"));
                staged.push(input.staging_dir.join("natives"));
            }
            if framework == Framework::UE4SS
                && let Some(paks) = input.game.required_files.iter().find(|path| path.ends_with("Content/Paks"))
            {
                let logic = input.staging_dir.join(paks).join("LogicMods");
                if contains_files(vec![logic.clone()]).unwrap_or(false)
                    && !input.game_root.join(&loader_dir).join("ue4ss/Mods/BPModLoaderMod/Scripts/main.lua").is_file()
                {
                    issues.push(Issue::new("missing-blueprint-loader", Severity::Warning,
                        "Check the Blueprint loader",
                        "This LogicMods package needs a Blueprint loader. Check the mod instructions and enable BPModLoaderMod in UE4SS if required."));
                }
                staged.push(logic);
            }
        }
        let code = format!("missing-{}", name.to_ascii_lowercase());
        if !checked.insert((code.clone(), staged_dir.clone()))
            || issues.iter().any(|issue: &Issue| issue.code == code)
            || !staged.into_iter().any(|dir| contains_files(vec![dir]).unwrap_or(false))
            || markers.iter().any(|marker| {
                std::iter::once(input.game_root)
                    .chain((input.target == DeployTarget::GameRoot).then_some(input.staging_dir))
                    .any(|root| root.join(&loader_dir).join(marker).is_file())
            })
        {
            continue;
        }
        issues.push(Issue::new(
            &code,
            Severity::Warning,
            &format!("This mod needs {name}"),
            format!("Install {name} in {folder} before playing with this mod."),
        ).shared(
            format!("Mods need {name}"),
            format!("Install {name} in {folder} before playing with these mods."),
        ).with_fix(Fix::OpenUrl { url: url.to_owned() }));
    }
    issues
}

struct StagedEntry {
    entry: DirEntry,
    name: String,
    is_dir: bool,
}

impl StagedEntry {
    fn new(entry: DirEntry) -> io::Result<Option<Self>> {
        let kind = entry.file_type()?;
        if kind.is_file() || (kind.is_dir() && !is_directory_link(&entry)?) {
            return Ok(Some(Self {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: kind.is_dir(),
                entry,
            }));
        }
        Ok(None)
    }

    fn looks_like_payload(&self) -> bool {
        if self.is_dir {
            matches!(
                self.name.to_ascii_lowercase().as_str(),
                "meshes"
                    | "textures"
                    | "scripts"
                    | "interface"
                    | "sound"
                    | "music"
                    | "strings"
                    | "skse"
                    | "f4se"
                    | "nvse"
                    | "materials"
                    | "shaders"
                    | "video"
                    | "grass"
                    | "lodsettings"
                    | "seq"
                    | "facegen"
            )
        } else {
            is_plugin(&self.name) || matches!(extension(&self.name).as_str(), "bsa" | "ba2")
        }
    }
}

#[cfg(windows)]
fn is_directory_link(entry: &DirEntry) -> io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    Ok(entry.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_directory_link(entry: &DirEntry) -> io::Result<bool> {
    Ok(entry.file_type()?.is_symlink())
}

fn contains_files(mut dirs: Vec<PathBuf>) -> io::Result<bool> {
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_file() {
                return Ok(true);
            }
            if kind.is_dir() && !is_directory_link(&entry)? {
                dirs.push(entry.path());
            }
        }
    }
    Ok(false)
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn is_plugin(name: &str) -> bool {
    matches!(extension(name).as_str(), "esp" | "esm" | "esl")
}

fn check_packaging(input: &ModCheck<'_>, entries: &[StagedEntry], issues: &mut Vec<Issue>) {
    if entries
        .iter()
        .any(|entry| entry.is_dir && entry.name.eq_ignore_ascii_case("Data"))
    {
        issues.push(Issue::new(
            "nested-data-folder", Severity::Warning, "This mod has an extra Data folder",
            "The extra Data folder can keep the game from finding the mod’s files. Reinstall the mod and choose the Data folder as the folder to install from.",
        ).shared(
            "These mods have an extra Data folder",
            "The extra Data folder can keep the game from finding the mods’ files. Reinstall each one and choose its Data folder as the folder to install from.",
        ));
        return;
    }
    // A working mod can also ship documentation or alternate versions in
    // subfolders. Treat a folder as a wrapper only without a root payload.
    if input.game.family != GameFamily::Bethesda
        || entries.iter().any(StagedEntry::looks_like_payload)
    {
        return;
    }
    let wrapper = entries
        .iter()
        .filter(|entry| entry.is_dir)
        .filter(|entry| {
            fs::read_dir(entry.entry.path())
                .into_iter()
                .flatten()
                .filter_map(|item| StagedEntry::new(item.ok()?).ok().flatten())
                .any(|child| child.looks_like_payload())
        })
        .map(|entry| entry.name.as_str())
        .min();
    if let Some(wrapper) = wrapper {
        issues.push(Issue::new(
            "nested-mod-files", Severity::Warning, "This mod’s files are one folder too deep",
            format!("The game may miss the mod’s files inside “{wrapper}”. Reinstall the mod and choose “{wrapper}” as the folder to install from."),
        ).shared(
            "These mods’ files are one folder too deep",
            "The game may miss these mods’ files. Reinstall each one and choose the folder that holds its files as the folder to install from.",
        ));
    }
}

fn required_names<'a>(
    names: impl IntoIterator<Item = &'a String>,
) -> BTreeMap<UniCase<&'a str>, &'a str> {
    let mut unique = BTreeMap::new();
    for name in names {
        if !name.is_empty() {
            unique
                .entry(UniCase::new(name.as_str()))
                .or_insert(name.as_str());
        }
    }
    unique
}

fn missing_master_issue(plugin: &str, missing: &[&str], severity: Severity) -> Issue {
    let names = missing.join(", ");
    Issue::new(
        "missing-master", severity,
        &if missing.len() == 1 { format!("{plugin} needs {}", missing[0]) } else { format!("{plugin} is missing {} required files", missing.len()) },
        format!("{plugin} needs {names} to load. Install or enable the mods that provide these files, or disable {plugin}."),
    ).for_plugin(plugin)
}

/// Check active plugins and the script extender after deployment.
pub fn check_setup(input: &SetupCheck<'_>) -> Vec<Issue> {
    if input.game.support == GameSupport::Basic {
        return Vec::new();
    }
    if input.game.id.as_str() == "witcher3" {
        return witcher::check_setup(input.game_root);
    }
    if input.game.family == GameFamily::KingdomCome {
        return kingdom_come::xbox_issues(input.game_root);
    }
    if input.game.family == GameFamily::ReEngine {
        return re_engine::setup_issues(input.game_root);
    }
    if input.game.family == GameFamily::EldenRing {
        return elden_ring::setup_issues(input.game_root);
    }
    if input.game.family == GameFamily::HogwartsLegacy {
        return hogwarts::setup_issues(input.game_root);
    }
    if !input.game.family.uses_bethesda_plugins() {
        return Vec::new();
    }
    let mut issues = Vec::new();
    let mut installed = HashMap::with_capacity(input.plugins.len());
    for (index, plugin) in input.plugins.iter().enumerate() {
        installed
            .entry(UniCase::new(plugin.name.as_str()))
            .or_insert((index, plugin));
    }
    let (mut full, mut light, mut medium) = (0, 0, 0);
    for (index, plugin) in input
        .plugins
        .iter()
        .enumerate()
        .filter(|(_, plugin)| plugin.active)
    {
        if plugin.is_light {
            light += 1;
        } else if plugin.is_medium {
            medium += 1;
        } else {
            full += 1;
        }
        let mut missing = Vec::new();
        let mut late = Vec::new();
        for (key, name) in required_names(plugin.masters.iter().chain(&plugin.missing_masters)) {
            match installed.get(&key) {
                None => missing.push(name),
                // The plugin manager may also list installed but disabled
                // files in missing_masters, so use the installed state here.
                Some((_, master)) if !master.active => issues.push(Issue::new(
                    "inactive-master", Severity::Warning, &format!("{} is turned off but {} needs it", master.name, plugin.name),
                    format!("{} needs {} to load. Enable {} and put it before {} in the load order.",
                        plugin.name, master.name, master.name, plugin.name),
                ).for_plugin(&plugin.name).with_fix(Fix::EnablePlugin { name: master.name.clone() })),
                Some((position, master)) if *position > index => late.push(master.name.as_str()),
                Some(_) => {}
            }
        }
        if !missing.is_empty() {
            issues.push(missing_master_issue(
                &plugin.name,
                &missing,
                Severity::Error,
            ));
        }
        if !late.is_empty() {
            let names = late.join(", ");
            issues.push(Issue::new(
                "master-load-order", Severity::Warning, &format!("{} loads too early", plugin.name),
                format!("{} loads before {names}, which it needs to work. Sort your plugins to move the required files earlier.",
                    plugin.name),
            ).for_plugin(&plugin.name).with_fix(Fix::SortPlugins));
        }
    }

    // The game reserves a full slot for each compact plugin class in use.
    // https://github.com/Ortham/libloadorder/blob/18.8.2/src/load_order/mutable.rs
    let full_limit = 255 - usize::from(light > 0) - usize::from(medium > 0);
    if full > full_limit {
        issues.push(Issue::new(
            "full-plugin-limit", Severity::Error, "Too many full plugins are enabled",
            format!("You have {full} full plugins enabled, and the game can load only {full_limit} including its own files. Turn off at least {} full plugins before playing.", full - full_limit),
        ));
    }
    if light > 4096 {
        issues.push(Issue::new(
            "light-plugin-limit", Severity::Error, "Too many light plugins are enabled",
            format!("You have {light} light plugins enabled, and the game can load only 4,096. Turn off at least {} light plugins before playing.", light - 4096),
        ));
    }
    if medium > 256 {
        issues.push(Issue::new(
            "medium-plugin-limit", Severity::Error, "Too many medium plugins are enabled",
            format!("You have {medium} medium plugins enabled, and the game can load only 256. Turn off at least {} medium plugins before playing.", medium - 256),
        ));
    }
    if input.game.family == GameFamily::OblivionRemastered {
        oblivion_remastered::check_setup(input, &mut issues);
    } else {
        issues.extend(extenders::check_setup(input));
    }
    sorted_issues(issues)
}

#[cfg(test)]
mod tests;
