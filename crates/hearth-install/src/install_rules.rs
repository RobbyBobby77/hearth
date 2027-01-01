use crate::{InstallError, InstallPlan, PlannedFile, extras, paths, simple};
use hearth_core::install_rules::{Framework, InstallRule, InstallRules, RuleMatch, StripFolders};
use hearth_core::{DeployTarget, GameDef};
use std::collections::{HashMap, HashSet};
use std::path::Path;

fn component(name: &str) -> Result<(), InstallError> {
    if paths::relative(name)?.as_str() != name || name.contains('/') {
        return Err(InstallError::UnsafePath(name.into()));
    }
    Ok(())
}

fn directory(name: &str) -> Result<String, InstallError> {
    let relative = paths::relative_or_empty(name)?;
    if relative != name && name != "." {
        return Err(InstallError::UnsafePath(name.into()));
    }
    Ok(relative)
}

pub(crate) fn plan(root: &Path, game: &GameDef) -> Result<Option<InstallPlan>, InstallError> {
    plan_files(&paths::files(root)?, game)
}

// A missing sidecar makes an IoStore package unusable. Group before
// flattening so files from different archive folders cannot complete a set.
fn valid_unreal_sets(files: &[PlannedFile], io_store: bool, logic: bool) -> bool {
    let mut sets = HashMap::<String, u8>::new();
    for file in files {
        let Some((stem, ext)) = file.dst.rsplit_once('.') else { continue };
        let bit = match ext.to_ascii_lowercase().as_str() {
            "pak" => 1,
            "ucas" if io_store => 2,
            "utoc" if io_store => 4,
            "ucas" | "utoc" => return false,
            _ => continue,
        };
        // Blueprint packages need a separate loader and location.
        if stem.split('/').any(|part| part.eq_ignore_ascii_case("LogicMods"))
            && (!logic || !parent_and_name(stem).0.rsplit('/').next().is_some_and(|s| s.eq_ignore_ascii_case("LogicMods")))
        {
            return false;
        }
        *sets.entry(stem.to_lowercase()).or_default() |= bit;
    }
    sets.values().all(|mask| matches!(mask, 1 | 7))
}

pub(crate) fn plan_files(files: &[PlannedFile], game: &GameDef) -> Result<Option<InstallPlan>, InstallError> {
    if game.support == hearth_core::GameSupport::Community && files.iter().any(|file| {
        let name = file.dst.to_ascii_lowercase();
        let leaf = name.rsplit('/').next().unwrap_or_default();
        name.ends_with(".exe") || matches!(leaf, "winhttp.dll" | "doorstop.dll" | "bepinex.dll" | "bepinex.core.dll" | "melonloader.dll")
    }) {
        return Ok(None);
    }
    let rules = &game.install_rules;
    let mod_dir = directory(&game.mod_dir)?;
    let mut files = files.to_vec();
    if game.support == hearth_core::GameSupport::Community {
        drop_extras(rules, &mut files);
    }
    let logic = game.support == hearth_core::GameSupport::Community
        && rules.rules.iter().any(|r| r.framework == Some(Framework::UE4SS));
    let extras = Extras::of(rules, &files);
    unwrap(rules, &extras, &mut files);
    let mut prepared = Vec::new();
    let mut names = HashSet::new();
    for target in &rules.mod_types {
        if target.name.is_empty() || !names.insert(&target.name) {
            return Ok(None);
        }
        directory(&target.location.path)?;
    }
    for rule in &rules.rules {
        if let RuleMatch::UnrealPak { io_store } = rule.matcher
            && !valid_unreal_sets(&files, io_store, logic)
        {
            return Ok(None);
        }
        if let Some(name) = rule.matcher.name() {
            component(name)?;
        }
        if let StripFolders::UpTo(folder) | StripFolders::Through(folder) = &rule.strip {
            component(folder)?;
        }
        let location = rules
            .location(&rule.target)
            .ok_or_else(|| InstallError::UnsafePath("unknown mod type".into()))?;
        let mut prefix = directory(&location.path)?;
        if location.base == DeployTarget::ModDir && !mod_dir.is_empty() {
            prefix = if prefix.is_empty() {
                mod_dir.clone()
            } else {
                paths::join(&mod_dir, &prefix)
            };
        }
        let markers = if let RuleMatch::MarkerFile(name) = &rule.matcher {
            files
                .iter()
                .filter_map(|file| {
                    let (parent, basename) = parent_and_name(&file.dst);
                    basename.eq_ignore_ascii_case(name).then_some(parent)
                })
                .collect()
        } else {
            Vec::new()
        };
        prepared.push((rule, prefix, markers));
    }
    prepared.sort_by_key(|(rule, _, _)| rule.priority);

    if game.support == hearth_core::GameSupport::Community
        && let Some(layout) = package::recognize(rules, &files)
    {
        return Ok(layout);
    }
    let mut plugin_root = None;
    let mut installed = Vec::new();
    let mut destinations = HashSet::new();
    for mut file in files.iter().cloned() {
        // Even a mod loader's own package has these beside the loader.
        if extras.package && extras.skip(&file.dst) {
            continue;
        }
        let mut winner = None;
        for (rule, prefix, markers) in &prepared {
            if winner
                .as_ref()
                .is_some_and(|(priority, _)| rule.priority > *priority)
            {
                break;
            }
            let (_, name) = parent_and_name(&file.dst);
            let mut marker_parent = None;
            let matches = match &rule.matcher {
                RuleMatch::UnrealPak { .. } => matches!(
                    simple::extension(name).to_ascii_lowercase().as_str(),
                    "pak" | "ucas" | "utoc"
                ),
                RuleMatch::PluginDll => {
                    let under_target = file.dst.get(..prefix.len())
                        .is_some_and(|dir| dir.eq_ignore_ascii_case(prefix))
                        && file.dst.as_bytes().get(prefix.len()) == Some(&b'/');
                    if !under_target || !simple::extension(name).eq_ignore_ascii_case("dll") {
                        continue;
                    }
                    // Bundles can include both versions as alternatives.
                    if plugin_root.replace(prefix).is_some_and(|old| old != prefix) {
                        return Ok(None);
                    }
                    true
                }
                RuleMatch::Extension(ext) => simple::extension(name).eq_ignore_ascii_case(ext),
                RuleMatch::TopFolder(folder) | RuleMatch::UnwrappedFolder(folder) => {
                    in_folder(&file.dst, folder)
                }
                RuleMatch::Rest => !extras.skip(&file.dst),
                RuleMatch::FileName(expected) => name.eq_ignore_ascii_case(expected),
                RuleMatch::MarkerFile(_) => {
                    let mut candidates =
                        markers.iter().filter_map(|parent| below(&file.dst, parent));
                    marker_parent = candidates.next();
                    if candidates.next().is_some() {
                        return Ok(None);
                    }
                    marker_parent.is_some()
                }
            };
            if !matches {
                continue;
            }
            let relative = match &rule.strip {
                StripFolders::None => Some(file.dst.as_str()),
                StripFolders::FileParent => Some(name),
                StripFolders::MarkerParent => marker_parent,
                StripFolders::UpTo(folder) => at_folder(&file.dst, folder).map(|(at, _)| at),
                StripFolders::Through(folder) => {
                    at_folder(&file.dst, folder).map(|(_, below)| below)
                }
            };
            let Some(relative) = relative else {
                return Ok(None);
            };
            // UE4SS shares control files such as mods.txt across all mods.
            // Only install files inside a named mod, never those controls.
            if rule.framework == Some(Framework::UE4SS) && !relative.contains('/') {
                return Ok(None);
            }
            let destination = if matches!(rule.matcher, RuleMatch::UnrealPak { .. })
                && file.dst.split('/').any(|s| s.eq_ignore_ascii_case("LogicMods"))
            {
                let paks = prefix.strip_suffix("/~mods").unwrap_or(prefix);
                paths::join(&paths::join(paks, "LogicMods"), relative)
            } else {
                paths::join(prefix, relative)
            };
            if let Some((_, previous)) = &winner {
                if previous != &destination {
                    return Ok(None);
                }
            } else {
                winner = Some((rule.priority, destination));
            }
        }
        let Some((_, destination)) = winner else {
            // Only skip conventional top-level docs. An unmatched payload must be
            // visible in the picker instead of disappearing from the install.
            if extras.skip(&file.dst) {
                continue;
            }
            return Ok(None);
        };
        if !destinations.insert(destination.to_lowercase()) {
            return Ok(None);
        }
        file.dst = destination;
        installed.push(file);
    }
    Ok(finish(installed, destinations))
}

mod package;

fn finish(installed: Vec<PlannedFile>, destinations: HashSet<String>) -> Option<InstallPlan> {
    if installed.is_empty()
        || destinations.iter().any(|destination| {
            destination
                .match_indices('/')
                .any(|(offset, _)| destinations.contains(&destination[..offset]))
        })
    {
        return None;
    }
    // A single staging tree can hold both root-relative and mod-dir-relative
    // rules once every destination has been resolved relative to the game.
    Some(InstallPlan {
        files: installed,
        target: DeployTarget::GameRoot,
    })
}

/// Leaves out what describes a Community package, beside the mod and in the
/// folders around all of it. The rules name only the files they install, so
/// everything else would need a choice. Paths stay as they are.
fn drop_extras(rules: &InstallRules, files: &mut Vec<PlannedFile>) {
    let unreal = |rule: &InstallRule| matches!(rule.matcher, RuleMatch::UnrealPak { .. });
    if rules.rules.iter().any(unreal) {
        // A PAK can't read loose files. A script mod can, in its own folder.
        files.retain(|file| in_folder(&file.dst, "Mods") || !extras::describes(&file.dst));
        return;
    }
    // Thunderstore adds both of these to every package.
    let thunderstore = ["manifest.json", "icon.png"];
    let mut top = 0;
    loop {
        let named = |file: &PlannedFile, name: &str| file.dst[top..].eq_ignore_ascii_case(name);
        if thunderstore
            .iter()
            .all(|name| files.iter().any(|file| named(file, name)))
        {
            files.retain(|file| !thunderstore.iter().any(|name| named(file, name)));
        }
        extras::drop_loose(files, top);
        match extras::only_folder(files, top) {
            Some(folder) if !mod_folder(rules, folder) => top += folder.len() + 1,
            _ => return,
        }
    }
}

/// True for a folder on the way to where the rules install mods.
fn mod_folder(rules: &InstallRules, folder: &str) -> bool {
    rules
        .rules
        .iter()
        .filter_map(|rule| rules.location(&rule.target))
        .any(|location| {
            location
                .path
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(folder))
        })
}

/// Top-level files that describe an archive and aren't part of the mod.
struct Extras {
    /// `manifest.json` and `icon.png` side by side are a Thunderstore package's
    /// own files. Only mod loaders' rules that take every file need this.
    package: bool,
}

impl Extras {
    fn of(rules: &InstallRules, files: &[PlannedFile]) -> Self {
        let has = |name: &str| files.iter().any(|file| file.dst.eq_ignore_ascii_case(name));
        let for_loader = rules
            .rules
            .iter()
            .any(|rule| rule.matcher == RuleMatch::Rest && rule.framework.is_some());
        Self {
            package: for_loader && has("manifest.json") && has("icon.png"),
        }
    }

    fn skip(&self, path: &str) -> bool {
        documentation(path)
            || (self.package
                && ["manifest.json", "icon.png"].iter().any(|name| path.eq_ignore_ascii_case(name)))
    }
}

/// Drops a folder that holds the whole archive when a folder the rules look
/// for sits right inside it. A folder they look for is never the wrapper.
fn unwrap(rules: &InstallRules, extras: &Extras, files: &mut [PlannedFile]) {
    let Some(wrapper) = wrapper(files, extras).map(str::to_owned) else {
        return;
    };
    let mut folders = rules.rules.iter().filter_map(|rule| match &rule.matcher {
        RuleMatch::UnwrappedFolder(folder) => Some(folder.as_str()),
        _ => None,
    });
    let is_wrapper = |folder: &str| folder.eq_ignore_ascii_case(&wrapper);
    if folders.clone().any(is_wrapper)
        || !folders.any(|folder| {
            files.iter().filter_map(|file| below(&file.dst, &wrapper)).any(|path| in_folder(path, folder))
        })
    {
        return;
    }
    for file in files {
        if let Some(path) = below(&file.dst, &wrapper).map(str::to_owned) {
            file.dst = path;
        }
    }
}

fn wrapper<'a>(files: &'a [PlannedFile], extras: &Extras) -> Option<&'a str> {
    let mut found = None;
    for file in files.iter().filter(|file| !extras.skip(&file.dst)) {
        let (top, _) = file.dst.split_once('/')?;
        if found.is_some_and(|seen| seen != top) {
            return None;
        }
        found = Some(top);
    }
    found
}

fn in_folder(path: &str, folder: &str) -> bool {
    path.split_once('/').is_some_and(|(first, _)| first.eq_ignore_ascii_case(folder))
}

fn documentation(path: &str) -> bool {
    if path.contains('/') {
        return false;
    }
    let filename = path.to_ascii_lowercase();
    let stem = filename.split('.').next().unwrap_or(&filename);
    matches!(stem, "readme" | "license" | "licence" | "changelog")
        && (stem == filename || simple::documentation(&filename))
}

fn parent_and_name(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn below<'a>(path: &'a str, parent: &str) -> Option<&'a str> {
    if parent.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(parent)?.strip_prefix('/')
    }
}

fn at_folder<'a>(path: &'a str, folder: &str) -> Option<(&'a str, &'a str)> {
    let mut matching = std::iter::once(path)
        .chain(
            path.match_indices('/')
                .map(|(offset, _)| &path[offset + 1..]),
        )
        .filter_map(|rest| {
            let (first, below) = rest.split_once('/')?;
            first.eq_ignore_ascii_case(folder).then_some((rest, below))
        });
    let result = matching.next()?;
    matching.next().is_none().then_some(result)
}
