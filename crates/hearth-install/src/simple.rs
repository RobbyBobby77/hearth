use crate::{Analysis, InstallError, InstallPlan, elden_ring, fomod, hogwarts, kingdom_come, monster_hunter, oblivion_remastered, paths, red_engine};
use hearth_core::{DeployTarget, GameDef, GameFamily, GameSupport};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Decides how to install an extracted archive. Archives with nothing to
/// install fail here with a message for the player, instead of reaching a
/// folder picker that can't help: no files, only documents, or only
/// another archive.
pub fn analyze(extracted: &Path, game: &GameDef) -> Result<Analysis, InstallError> {
    let analysis = analyze_layout(extracted, game)?;
    if !matches!(analysis, Analysis::Fomod { .. }) {
        check_contents(extracted)?;
    }
    Ok(analysis)
}

fn check_contents(extracted: &Path) -> Result<(), InstallError> {
    let files = paths::files(extracted)?;
    let Some(first) = files.first() else {
        return Err(InstallError::EmptyArchive);
    };
    let name = |file: &crate::PlannedFile| {
        file.dst.rsplit('/').next().unwrap_or(&file.dst).to_owned()
    };
    let mut content = files.iter().filter(|file| !documentation(&file.dst));
    match (content.next(), content.next()) {
        (None, _) => Err(InstallError::OnlyDocuments { example: name(first) }),
        (Some(file), None)
            if matches!(extension(&file.dst.to_ascii_lowercase()), "zip" | "7z" | "rar") =>
        {
            Err(InstallError::NestedArchive { name: name(file) })
        }
        _ => Ok(()),
    }
}

/// Planning every folder of a huge tree would be slow. Past this many, the
/// player picks a folder and the picker reports a folder with nothing in it.
const MAX_FOLDERS_TO_TRY: usize = 64;

/// True when picking some folder of a [`Analysis::NeedsManual`] tree gives
/// the game files to install. When none does, the folder picker can't help.
pub fn has_installable_folder(extracted: &Path, tree: &[String], game: &GameDef) -> bool {
    let mut folders = std::collections::BTreeSet::from([""]);
    for file in tree {
        for (index, _) in file.match_indices('/') {
            folders.insert(&file[..index]);
        }
    }
    folders.len() > MAX_FOLDERS_TO_TRY
        || folders.iter().any(|folder| {
            try_plan_from_root(extracted, Path::new(folder), game)
                .is_ok_and(|plan| !plan.files.is_empty())
        })
}

fn analyze_layout(extracted: &Path, game: &GameDef) -> Result<Analysis, InstallError> {
    let extracted = canonical(extracted)?;
    if let Some(plan) = game_specific_plan(&extracted, game) {
        return if let Some(plan) = plan? {
            Ok(Analysis::Simple { plan })
        } else {
            manual(&extracted)
        };
    }
    if game.family == GameFamily::KingdomCome {
        // FOMOD still wins. Vortex skips its KCD2 installers when ModuleConfig
        // is present; doing this inside game_specific_plan would hide it,
        // because that helper turns "no plan" into a manual install.
        let (dirs, _) = contents(&extracted)?;
        if let Some(base) = fomod_base(&extracted, &dirs)? {
            return Ok(Analysis::Fomod {
                config: fomod::parse(&base)?,
                base,
            });
        }
        return kingdom_come::analyze(&extracted);
    }
    if game.family == GameFamily::ReEngine {
        // FOMOD still wins. Vortex skips its Wilds installers when
        // ModuleConfig is present. Doing this inside game_specific_plan
        // would hide that installer.
        let (dirs, _) = contents(&extracted)?;
        if let Some(base) = fomod_base(&extracted, &dirs)? {
            return Ok(Analysis::Fomod {
                config: fomod::parse(&base)?,
                base,
            });
        }
        return monster_hunter::analyze(&extracted);
    }
    if game.family == GameFamily::EldenRing {
        // FOMOD still wins. Doing this inside game_specific_plan would hide
        // that installer, because that helper turns "no plan" into a manual install.
        let (dirs, _) = contents(&extracted)?;
        if let Some(base) = fomod_base(&extracted, &dirs)? {
            return Ok(Analysis::Fomod {
                config: fomod::parse(&base)?,
                base,
            });
        }
        return elden_ring::analyze(&extracted);
    }
    if game.family == GameFamily::HogwartsLegacy {
        // FOMOD still wins. Doing this inside game_specific_plan would hide
        // that installer, because that helper turns "no plan" into a manual install.
        let (dirs, _) = contents(&extracted)?;
        if let Some(base) = fomod_base(&extracted, &dirs)? {
            return Ok(Analysis::Fomod {
                config: fomod::parse(&base)?,
                base,
            });
        }
        return hogwarts::analyze(&extracted);
    }
    let mut candidate = extracted.clone();
    loop {
        let (dirs, names) = contents(&candidate)?;
        if let Some(base) = fomod_base(&candidate, &dirs)? {
            return Ok(Analysis::Fomod {
                config: fomod::parse(&base)?,
                base,
            });
        }
        if game.family == GameFamily::OblivionRemastered {
            return match oblivion_remastered::plan(&extracted)? {
                Some(plan) => Ok(Analysis::Simple { plan }),
                None => manual(&extracted),
            };
        }
        if game.family == GameFamily::RedEngine {
            if let [wrapper] = dirs.as_slice()
                && !red_engine::root_directory(basename(wrapper))
                && names
                    .iter()
                    .all(|name| red_engine::is_top_level_extra(name))
            {
                candidate = wrapper.clone();
                continue;
            }
            return red_engine::analyze(&extracted, &candidate);
        }
        if crate::packages::supported(game.id.as_str()) {
            return match crate::packages::plan(game.id.as_str(), &extracted)? {
                Some(plan) => Ok(Analysis::Simple { plan }),
                None => manual(&extracted),
            };
        }
        if game.family == GameFamily::Generic {
            if !game.install_rules.rules.is_empty() || !game.install_rules.mod_types.is_empty() {
                return match crate::install_rules::plan(&extracted, game)? {
                    Some(plan) => Ok(Analysis::Simple { plan }),
                    None => manual(&extracted),
                };
            }
            return analyze_plan(&extracted, &extracted, game);
        }
        if names
            .iter()
            .any(|name| data_file(name) || root_file(name, game))
            || dirs.iter().any(|path| {
                let name = basename(path).to_ascii_lowercase();
                name.eq_ignore_ascii_case(&game.mod_dir)
                    || data_directory(&name)
                    || name == "enbseries"
            })
        {
            return analyze_plan(&extracted, &candidate, game);
        }
        // A README or other text documentation can sit next to the wrapper.
        if dirs.len() != 1 || names.iter().any(|name| !documentation(name)) {
            break;
        }
        candidate = dirs[0].clone();
    }
    manual(&extracted)
}

fn game_specific_plan(
    root: &Path,
    game: &GameDef,
) -> Option<Result<Option<InstallPlan>, InstallError>> {
    let plan = match game.id.as_str() {
        "baldursgate3" => crate::baldurs_gate_3::plan,
        "stardewvalley" => crate::generic::stardew,
        "witcher3" => crate::generic::witcher,
        "thesims4" => crate::sims4::plan,
        _ => return None,
    };
    Some(plan(root))
}

fn manual(extracted: &Path) -> Result<Analysis, InstallError> {
    let tree = paths::files(extracted)?
        .into_iter()
        .map(|file| file.dst)
        .collect();
    Ok(Analysis::NeedsManual { tree })
}

fn analyze_plan(extracted: &Path, root: &Path, game: &GameDef) -> Result<Analysis, InstallError> {
    let plan = build_plan(root, game)?;
    if let [file] = plan.files.as_slice()
        && matches!(
            extension(&file.dst.to_ascii_lowercase()),
            "zip" | "7z" | "rar"
        )
        && let Ok(relative) = file.src.strip_prefix(extracted)
    {
        return Ok(Analysis::NeedsManual {
            tree: vec![relative.to_string_lossy().replace('\\', "/")],
        });
    }
    Ok(Analysis::Simple { plan })
}

/// Plans the chosen directory, accepting an absolute root or a path relative
/// to the extraction directory. An inaccessible or out-of-tree root yields
/// an empty plan because the public manual-planning contract is infallible.
pub fn plan_from_root(extracted: &Path, root: &Path, game: &GameDef) -> InstallPlan {
    try_plan_from_root(extracted, root, game).unwrap_or_else(|_| InstallPlan {
        files: Vec::new(),
        target: DeployTarget::ModDir,
    })
}

/// Plans the chosen directory and reports errors to interactive callers.
pub fn try_plan_from_root(extracted: &Path, root: &Path, game: &GameDef) -> Result<InstallPlan, InstallError> {
    let base = canonical(extracted)?;
    let chosen = if root.is_absolute() {
        canonical(root)?
    } else {
        let text = root
            .to_str()
            .ok_or_else(|| InstallError::UnsafePath(root.into()))?;
        let relative = paths::relative_or_empty(text)?;
        paths::find(&base, &relative)?
    };
    if !chosen.starts_with(&base) {
        return Err(InstallError::UnsafePath(chosen));
    }
    if game.family == GameFamily::OblivionRemastered {
        return oblivion_remastered::manual_plan(&base, &chosen);
    }
    build_plan(&chosen, game)
}

fn canonical(path: &Path) -> Result<PathBuf, InstallError> {
    fs::canonicalize(path).map_err(|e| InstallError::io(path, e))
}

fn fomod_base(dir: &Path, children: &[PathBuf]) -> Result<Option<PathBuf>, InstallError> {
    for base in std::iter::once(dir).chain(children.iter().map(PathBuf::as_path)) {
        let Some(folder) = paths::child(base, "fomod")?.filter(|path| path.is_dir()) else {
            continue;
        };
        if paths::child(&folder, "moduleconfig.xml")?.is_some_and(|path| path.is_file())
            || paths::child(&folder, "script.cs")?.is_some_and(|path| path.is_file())
        {
            return Ok(Some(base.to_path_buf()));
        }
    }
    Ok(None)
}

pub(crate) fn has_fomod(root: &Path) -> Result<bool, InstallError> {
    let (dirs, _) = contents(root)?;
    Ok(fomod_base(root, &dirs)?.is_some())
}

fn contents(root: &Path) -> Result<(Vec<PathBuf>, Vec<String>), InstallError> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in paths::entries(root)? {
        let path = entry.path();
        let name = basename(&path);
        if paths::is_junk(name) {
            continue;
        }
        let metadata = fs::symlink_metadata(&path).map_err(|e| InstallError::io(&path, e))?;
        if paths::is_link(&metadata) {
            continue;
        }
        if metadata.is_dir() {
            dirs.push(path);
        } else if metadata.is_file() {
            files.push(name.to_ascii_lowercase());
        }
    }
    Ok((dirs, files))
}

fn build_plan(root: &Path, game: &GameDef) -> Result<InstallPlan, InstallError> {
    if let Some(plan) = game_specific_plan(root, game) {
        return Ok(plan?.unwrap_or(InstallPlan {
            files: Vec::new(),
            target: DeployTarget::ModDir,
        }));
    }
    if game.support == GameSupport::Community {
        return Ok(crate::install_rules::plan(root, game)?.unwrap_or(InstallPlan {
            files: Vec::new(),
            target: DeployTarget::GameRoot,
        }));
    }
    if crate::packages::supported(game.id.as_str()) {
        return Ok(crate::packages::plan(game.id.as_str(), root)?.unwrap_or(InstallPlan {
            files: Vec::new(),
            target: DeployTarget::GameRoot,
        }));
    }
    if game.family == GameFamily::KingdomCome {
        return kingdom_come::plan(root);
    }
    if game.family == GameFamily::ReEngine {
        return monster_hunter::plan(root);
    }
    if game.family == GameFamily::EldenRing {
        return elden_ring::plan(root);
    }
    if game.family == GameFamily::HogwartsLegacy {
        return hogwarts::plan(root);
    }
    let mut files = paths::files(root)?;
    let mut target = DeployTarget::ModDir;
    if game.support == GameSupport::Basic && !game.mod_dir.is_empty() && game.mod_dir != "." {
        let prefix = format!("{}/", game.mod_dir.to_ascii_lowercase());
        // Some archives include the deploy folder itself, such as GameData/.
        // Strip it when it contains the whole payload, preserving mod subfolders.
        if files.iter().any(|file| file.dst.to_ascii_lowercase().starts_with(&prefix))
            && files.iter().all(|file| {
                file.dst.to_ascii_lowercase().starts_with(&prefix)
                    || !file.dst.contains('/') && documentation(&file.dst)
            })
        {
            for file in &mut files {
                if file.dst.to_ascii_lowercase().starts_with(&prefix) {
                    file.dst.drain(..prefix.len());
                }
            }
        }
    }
    if game.family == GameFamily::RedEngine {
        files.retain(|file| !red_engine::is_top_level_extra(&file.dst));
    }
    if game.family == GameFamily::Bethesda {
        let data = if game.mod_dir.is_empty() {
            "Data"
        } else {
            &game.mod_dir
        };
        let is_data_root = basename(root).eq_ignore_ascii_case(data);
        let has_root_files = files.iter().any(|file| {
            let dst = file.dst.to_ascii_lowercase();
            dst.split_once('/')
                .map_or_else(|| root_file(&dst, game), |(dir, _)| dir == "enbseries")
        });
        let data_folder = paths::child(root, data)?.filter(|path| path.is_dir());
        if !is_data_root && data_folder.is_some() {
            // An explicit Data tree takes precedence if rewriting a loose
            // entry would give it the same destination.
            files.sort_by_key(|file| {
                !file
                    .dst
                    .split_once('/')
                    .is_some_and(|(top, _)| top.eq_ignore_ascii_case(data))
            });
        }
        if !is_data_root && has_root_files {
            target = DeployTarget::GameRoot;
            for file in &mut files {
                let (top, rest) = file.dst.split_once('/').unwrap_or((&file.dst, ""));
                if top.eq_ignore_ascii_case(data) && !rest.is_empty() {
                    file.dst = paths::join(data, rest);
                } else if (rest.is_empty() && data_file(top))
                    || data_directory(&top.to_ascii_lowercase())
                {
                    file.dst = paths::join(data, &file.dst);
                }
            }
        } else if !is_data_root && data_folder.is_some() {
            files.retain_mut(|file| {
                if let Some((top, rest)) = file.dst.split_once('/') {
                    if top.eq_ignore_ascii_case(data) {
                        file.dst = rest.to_owned();
                        return true;
                    }
                    return data_directory(&top.to_ascii_lowercase());
                }
                documentation(&file.dst) || data_file(&file.dst)
            });
        }
    }
    let mut destinations = HashSet::new();
    files.retain(|file| destinations.insert(file.dst.to_lowercase()));
    files.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(InstallPlan { files, target })
}

fn basename(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

pub(crate) fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

pub(crate) fn documentation(name: &str) -> bool {
    matches!(
        extension(&name.to_ascii_lowercase()),
        "txt" | "md" | "rtf" | "pdf"
    )
}

fn data_file(name: &str) -> bool {
    matches!(
        extension(&name.to_ascii_lowercase()),
        "esp" | "esm" | "esl" | "bsa" | "ba2"
    )
}

fn data_directory(name: &str) -> bool {
    matches!(
        name,
        "meshes"
            | "textures"
            | "scripts"
            | "interface"
            | "sound"
            | "music"
            | "skse"
            | "f4se"
            | "obse"
            | "nvse"
            | "fose"
            | "sfse"
            | "geometries"
            | "strings"
            | "seq"
            | "video"
            | "shaders"
            | "materials"
            | "lodsettings"
            | "grass"
            | "terrain"
            | "source"
            | "mcm"
            | "calientetools"
            | "f4se_plugins"
            | "scriptdragon"
    )
}

fn root_file(name: &str, game: &GameDef) -> bool {
    let name = name.to_ascii_lowercase();
    extension(&name) == "dll"
        || name.ends_with("_loader.exe")
        || (extension(&name) == "exe"
            && ["skse", "f4se", "obse", "nvse", "fose", "sfse"]
                .iter()
                .any(|prefix| name.starts_with(prefix)))
        || matches!(name.as_str(), "enbseries.ini" | "enblocal.ini")
        || game
            .script_extender
            .as_deref()
            .is_some_and(|loader| name.eq_ignore_ascii_case(loader))
}
