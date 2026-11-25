//! Route each file independently so Gamebryo and Unreal assets can share an archive.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use hearth_core::{DeployTarget, oblivion_remastered as obr};

use crate::simple::extension;
use crate::{InstallError, InstallPlan, PlannedFile, paths, red_engine};

pub(crate) fn plan(root: &Path) -> Result<Option<InstallPlan>, InstallError> {
    route(paths::files(root)?, false, None)
}

pub(crate) fn manual_plan(base: &Path, root: &Path) -> Result<InstallPlan, InstallError> {
    let prefix = root.strip_prefix(base).unwrap_or(Path::new(""));
    let prefix = prefix.to_string_lossy().replace('\\', "/");
    let files = paths::files(root)?;
    route(files, true, Some(&prefix))?.ok_or_else(|| InstallError::UnsafePath(root.into()))
}

pub(crate) fn route_fomod(plan: InstallPlan) -> Result<InstallPlan, InstallError> {
    route(plan.files, true, None)?.ok_or_else(|| InstallError::UnsafePath("FOMOD".into()))
}

fn route(
    files: Vec<PlannedFile>,
    fallback_to_data: bool,
    prefix: Option<&str>,
) -> Result<Option<InstallPlan>, InstallError> {
    let full_path = |path: &str| paths::join(prefix.unwrap_or_default(), path);
    let framework = files.iter().any(|file| {
        file.dst
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("UE4SS.dll"))
    });
    let obse = files.iter().any(|file| {
        file.dst
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("obse64_loader.exe"))
    });
    let ue_mods: HashSet<String> = files
        .iter()
        .filter_map(|file| {
            let path = full_path(&file.dst).to_ascii_lowercase();
            let (root, entry) = path.rsplit_once('/')?;
            let (folder, kind) = root.rsplit_once('/')?;
            matches!(
                (kind, entry),
                ("scripts", "main.lua") | ("dlls", "main.dll")
            )
            .then(|| folder.to_owned())
        })
        .collect();
    let mut destinations = HashSet::new();
    let mut routed = Vec::new();
    for mut file in files {
        let path = full_path(&file.dst);
        let name = path.rsplit('/').next().unwrap_or(&path);
        let lower_name = name.to_ascii_lowercase();
        // An archive must never replace the game's active list or the
        // manager's order file. Likewise, UE4SS mod packages often include
        // their author's global settings; only framework distributions ship them.
        if matches!(lower_name.as_str(), "plugins.txt" | "loadorder.txt")
            || (!framework && matches!(lower_name.as_str(), "mods.txt" | "mods.json"))
            || (obse && path.split('/').any(|part| part.eq_ignore_ascii_case("src")))
        {
            continue;
        }
        let dst = match destination(&path, framework, &ue_mods).or_else(|| {
            (extension(&lower_name) == "json" && magic_loader_config(&file.src))
                .then(|| format!("{}/MagicLoader/{name}", obr::DATA))
        }) {
            Some(dst) => dst,
            None if !fallback_to_data && red_engine::is_top_level_extra(name) => continue,
            None if fallback_to_data => paths::join(obr::DATA, &file.dst),
            None => return Ok(None),
        };
        let dst = paths::relative(&dst)?;
        if !destinations.insert(dst.to_lowercase()) {
            return if fallback_to_data {
                Err(InstallError::DuplicateDestination(dst))
            } else {
                Ok(None)
            };
        }
        file.dst = dst;
        routed.push(file);
    }
    if routed.is_empty()
        || destinations.iter().any(|dst| {
            dst.match_indices('/')
                .any(|(end, _)| destinations.contains(&dst[..end]))
        })
    {
        return Ok(None);
    }
    routed.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Some(InstallPlan {
        files: routed,
        target: DeployTarget::GameRoot,
    }))
}

fn destination(path: &str, framework: bool, ue_mods: &HashSet<String>) -> Option<String> {
    let parts: Vec<_> = path.split('/').collect();
    let (name, parent) = parts.split_last()?;
    let lower = name.to_ascii_lowercase();
    let ext = extension(&lower);
    let at = |needle: &str| {
        parent
            .iter()
            .position(|part| part.eq_ignore_ascii_case(needle))
    };

    // These formats belong to the top level of the Gamebryo Data directory.
    // The UE5 container triplet must share its basename and directory.
    // https://github.com/Nexus-Mods/game-oblivionremastered/blob/main/src/common.ts
    match ext {
        "esp" | "esm" | "esl" | "bsa" => return Some(paths::join(obr::DATA, name)),
        "pak" | "ucas" | "utoc" | "sig" => {
            for (folder, destination) in [("logicmods", "LogicMods"), ("~mods", "~mods")] {
                if let Some(i) = at(folder) {
                    return Some(format!(
                        "{}/{destination}/{}",
                        obr::PAKS,
                        parts[i + 1..].join("/")
                    ));
                }
            }
            return Some(format!("{}/~mods/{name}", obr::PAKS));
        }
        _ => {}
    }

    // https://github.com/ianpatt/obse64/blob/master/obse64/PluginManager.cpp
    if let Some(i) = at("obse").or_else(|| {
        at("obse64")
            .filter(|&i| parts[i + 1].eq_ignore_ascii_case("plugins") || lower == "obse.ini")
    }) {
        return Some(format!("{}/OBSE/{}", obr::WIN64, parts[i + 1..].join("/")));
    }
    if (ext == "exe" || ext == "dll") && lower.starts_with("obse64_") {
        return Some(paths::join(obr::WIN64, name));
    }

    // https://www.nexusmods.com/oblivionremastered/articles/266
    if let Some(i) = at("magicloader") {
        if ext == "json" && (i + 1 == parent.len() || at("data").is_some()) {
            return Some(format!(
                "{}/MagicLoader/{}",
                obr::DATA,
                parts[i + 1..].join("/")
            ));
        }
        if at("data").is_none() {
            return Some(format!("MagicLoader/{}", parts[i + 1..].join("/")));
        }
    }
    // Folder components below an explicit Data root are ordinary assets,
    // even if a mod author named one of them Mods or ue4ss.
    if let Some(i) = at("data").or_else(|| at("obvdata")) {
        return Some(format!("{}/{}", obr::DATA, parts[i + 1..].join("/")));
    }

    // https://www.nexusmods.com/oblivionremastered/mods/32?tab=docs
    if lower == "dwmapi.dll" && (framework || at("win64").is_some() || at("wingdk").is_some()) {
        return Some(paths::join(obr::WIN64, name));
    }
    if let Some(i) = at("ue4ss") {
        return Some(format!("{}/ue4ss/{}", obr::WIN64, parts[i + 1..].join("/")));
    }
    if let Some(i) = at("mods").filter(|i| parent.len() > i + 1 || framework) {
        return Some(format!(
            "{}/ue4ss/Mods/{}",
            obr::WIN64,
            parts[i + 1..].join("/")
        ));
    }
    if framework && matches!(lower.as_str(), "ue4ss.dll" | "ue4ss-settings.ini") {
        return Some(format!("{}/ue4ss/{name}", obr::WIN64));
    }
    for (i, _) in parent.iter().enumerate() {
        let relative = parts[..=i].join("/").to_ascii_lowercase();
        if ue_mods.contains(&relative) {
            return Some(format!(
                "{}/ue4ss/Mods/{}",
                obr::WIN64,
                parts[i..].join("/")
            ));
        }
    }

    if let Some(i) = at("movies") {
        return Some(format!(
            "OblivionRemastered/Content/Movies/{}",
            parts[i + 1..].join("/")
        ));
    }
    if let Some(i) = at("gamesettings") {
        return Some(format!(
            "{}/GameSettings/{}",
            obr::WIN64,
            parts[i + 1..].join("/")
        ));
    }
    if let Some(i) = parent.iter().position(|part| {
        matches!(
            part.to_ascii_lowercase().as_str(),
            "meshes"
                | "textures"
                | "sound"
                | "music"
                | "video"
                | "menus"
                | "shaders"
                | "strings"
                | "syncmap"
        )
    }) {
        return Some(format!("{}/{}", obr::DATA, parts[i..].join("/")));
    }
    if ext == "lua" && lower != "main.lua" {
        let stem = name.rsplit_once('.')?.0;
        return Some(format!("{}/ue4ss/Mods/{stem}/Scripts/main.lua", obr::WIN64));
    }
    None
}

fn magic_loader_config(path: &Path) -> bool {
    // The documented schema uses these distinctive keys for loose configs.
    // Packaged Data/MagicLoader files can also use any other schema field.
    // https://www.nexusmods.com/oblivionremastered/articles/270
    const MAX_CONFIG: u64 = 4 * 1024 * 1024;
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file.take(MAX_CONFIG + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_CONFIG
    {
        return false;
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    value
        .get("NewCells")
        .is_some_and(serde_json::Value::is_array)
        || value
            .get("CellMap")
            .is_some_and(serde_json::Value::is_object)
        || value
            .get("NewStrings")
            .is_some_and(serde_json::Value::is_object)
        || value
            .get("Localization")
            .is_some_and(serde_json::Value::is_array)
        || value
            .get("RequiresActivePlugin")
            .is_some_and(serde_json::Value::is_array)
}

pub(crate) fn stage_ue4ss_markers(root: &Path, plan: &InstallPlan) -> Result<(), InstallError> {
    if plan.target != DeployTarget::GameRoot {
        return Ok(());
    }
    let prefix = format!("{}/ue4ss/mods/", obr::WIN64).to_ascii_lowercase();
    let mut mods = HashSet::new();
    for file in &plan.files {
        let lower = file.dst.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix(&prefix)
            && let Some((name, "scripts/main.lua" | "dlls/main.dll")) = rest.split_once('/')
        {
            mods.insert(&file.dst[..prefix.len() + name.len()]);
        }
    }
    // UE4SS supports a per-mod enabled.txt (independent of the global list).
    // https://github.com/UE4SS-RE/RE-UE4SS/blob/main/UE4SS/src/UE4SSProgram.cpp
    if plan.files.iter().any(|file| {
        file.dst
            .eq_ignore_ascii_case(&format!("{}/ue4ss/UE4SS.dll", obr::WIN64))
    }) {
        return Ok(());
    }
    for folder in mods {
        let folder = root.join(folder);
        if paths::child(&folder, "enabled.txt")?.is_none() {
            let marker = folder.join("enabled.txt");
            fs::File::create_new(&marker).map_err(|error| InstallError::io(&marker, error))?;
        }
    }
    Ok(())
}
