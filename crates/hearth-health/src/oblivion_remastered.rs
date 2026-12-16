use std::collections::HashSet;
use std::path::Path;

use hearth_core::{DeployTarget, GameStore, oblivion_remastered as obr};
use unicase::UniCase;
use walkdir::WalkDir;

use crate::{Fix, Issue, ModCheck, SetupCheck, Severity, extension, is_plugin, plugin_header};

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let xbox = input.store == GameStore::Xbox || obr::is_xbox(input.game_root);
    let binaries = if xbox { obr::WINGDK } else { obr::WIN64 };
    let staged_or_installed = |rel: &str| {
        input.game_root.join(binaries).join(rel).is_file()
            || std::iter::once(input.staging_dir)
                .chain(input.other_enabled_staging.iter().copied())
                .any(|root| root.join(obr::WIN64).join(rel).is_file())
    };
    let bin = format!("{}/", obr::WIN64).to_ascii_lowercase();
    let data = format!("{}/", obr::DATA).to_ascii_lowercase();
    let paks = format!("{}/", obr::PAKS).to_ascii_lowercase();
    let mut obse = false;
    let mut ue4ss = false;
    let mut plugins = Vec::new();
    let mut misplaced = Vec::new();
    for entry in WalkDir::new(input.staging_dir)
        .min_depth(1)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(input.staging_dir) else {
            continue;
        };
        let rel = rel
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ext = extension(&name);
        if let Some(rel) = rel.strip_prefix(&bin) {
            obse |= rel.starts_with("obse/plugins/") && matches!(ext.as_str(), "dll" | "bin");
            ue4ss |= rel.starts_with("ue4ss/mods/") && matches!(ext.as_str(), "lua" | "dll");
        }
        if (input.target == DeployTarget::ModDir && !rel.contains('/')
            || rel
                .strip_prefix(&data)
                .is_some_and(|rest| !rest.contains('/')))
            && is_plugin(&name)
        {
            plugins.push((entry.into_path(), name));
        } else if is_pak(&ext) && !valid_pak_path(&rel, &paks) {
            misplaced.push(rel);
        } else if is_pak(&ext)
            && rel
                .strip_prefix(&paks)
                .is_some_and(|p| p.starts_with("logicmods/"))
        {
            ue4ss = true;
        }
    }
    let available: HashSet<_> = input
        .available_plugins
        .iter()
        .map(String::as_str)
        .chain(plugins.iter().map(|(_, name)| name.as_str()))
        .map(UniCase::new)
        .collect();
    for (path, name) in &plugins {
        plugin_header::check(input.game, path, name, &available, issues);
    }
    issues.extend(misplaced_pak_issue(misplaced, PakSource::Mod));

    // OBSE64 upstream is Steam-only. UE4SS has builds for both stores.
    // https://github.com/ianpatt/obse64#runtime-support
    // https://www.nexusmods.com/oblivionremastered/mods/32?tab=docs
    if obse && xbox {
        issues.push(Issue::new(
            "obse64-unsupported-store", Severity::Warning,
            &format!("{} needs OBSE64", input.mod_name),
            "OBSE64 supports the Steam release. This mod's OBSE64 files cannot load on the Xbox or Game Pass release.",
        ).shared(
            "Mods need OBSE64",
            "OBSE64 supports the Steam release. These mods' OBSE64 files cannot load on the Xbox or Game Pass release.",
        ));
    } else if obse && !staged_or_installed("obse64_loader.exe") {
        issues.push(framework(
            input,
            "missing-obse64",
            "OBSE64",
            282,
            "Install OBSE64 and start the game using the OBSE64 loader to use this mod.",
        ));
    }
    if ue4ss && !staged_or_installed("ue4ss/UE4SS.dll") {
        issues.push(framework(
            input,
            "missing-ue4ss",
            "UE4SS",
            32,
            "Install the UE4SS build for your edition of Oblivion Remastered to use this mod.",
        ));
    }
}

fn framework(input: &ModCheck<'_>, code: &str, name: &str, id: u64, detail: &str) -> Issue {
    Issue::new(
        code,
        Severity::Warning,
        &format!("{} needs {name}", input.mod_name),
        detail,
    )
    .shared(format!("Mods need {name}"), detail.replace("this mod", "these mods"))
    .with_fix(Fix::OpenNexusMod {
        domain: input.game.nexus_domain.clone(),
        mod_id: id,
        name: name.to_owned(),
    })
}

pub(super) fn check_setup(input: &SetupCheck<'_>, issues: &mut Vec<Issue>) {
    let paks = input.game_root.join(obr::PAKS);
    let mut misplaced = Vec::new();
    for (root, depth) in [
        (paks.as_path(), usize::MAX),
        (input.game_root, 1),
        (input.mod_dir, 1),
    ] {
        for entry in WalkDir::new(root)
            .min_depth(1)
            .max_depth(depth)
            .into_iter()
            .filter_entry(|entry| {
                root != paks
                    || entry.depth() != 1
                    || !entry.file_name().to_str().is_some_and(|name| {
                        name.eq_ignore_ascii_case("~mods") || name.eq_ignore_ascii_case("LogicMods")
                    })
            })
            .filter_map(Result::ok)
        {
            let name = entry.file_name().to_string_lossy();
            if entry.file_type().is_file()
                && is_pak(&extension(&name))
                && !(root == paks && entry.depth() == 1 && stock_container(&name))
                && let Ok(rel) = entry.path().strip_prefix(input.game_root)
            {
                misplaced.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    issues.extend(misplaced_pak_issue(misplaced, PakSource::GameFolder));
}

fn is_pak(ext: &str) -> bool {
    matches!(ext, "pak" | "ucas" | "utoc")
}

fn valid_pak_path(rel: &str, paks: &str) -> bool {
    rel.strip_prefix(paks)
        .is_some_and(|rest| rest.starts_with("~mods/") || rest.starts_with("logicmods/"))
}

fn stock_container(name: &str) -> bool {
    // Stock Unreal containers are only exempt in the Paks directory itself.
    // https://mjolnircore.com/docs/notes/update-check
    let lower = name.to_ascii_lowercase();
    let stem = Path::new(&lower)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let Some(chunk) = stem.strip_prefix("pakchunk") else {
        return stem == "global";
    };
    chunk.split_once('-').is_some_and(|(index, platform)| {
        let index = index.strip_suffix("optional").unwrap_or(index);
        !index.is_empty()
            && index.bytes().all(|byte| byte.is_ascii_digit())
            && matches!(platform, "windows" | "wingdk")
    })
}

/// Where misplaced paks were found: the advice differs. Files in the game
/// folder can be moved by hand; a mod's files come back on every deploy, so
/// the mod has to be reinstalled. Hearth offers no one-click move: it only
/// changes the game folder through the deploy engine, and these files are
/// either not Hearth's or would be put back by the next deploy.
#[derive(Clone, Copy)]
enum PakSource {
    Mod,
    GameFolder,
}

fn misplaced_pak_issue(mut paths: Vec<String>, source: PakSource) -> Option<Issue> {
    paths.sort_unstable();
    let first = paths.first()?;
    let one = paths.len() == 1;
    let (files, them) = if one {
        (first.clone(), "it")
    } else {
        (format!("{first} and {} other files", paths.len() - 1), "them")
    };
    let detail = match source {
        PakSource::GameFolder => format!(
            "The game loads mod paks from {MODS_PAKS}, and Blueprint mods from Paks/LogicMods. In the game folder, move {files} into {MODS_PAKS} so the game can find {them}. If a mod installed {them}, reinstall that mod instead."
        ),
        PakSource::Mod => format!(
            "This mod puts {files} outside {MODS_PAKS}, where the game doesn't look. Reinstall the mod and choose the folder that holds its .pak files, or follow the install steps on the mod page."
        ),
    };
    Some(Issue::new(
        "misplaced-unreal-pak",
        Severity::Warning,
        if one {
            "An Unreal mod file is outside the mod folder"
        } else {
            "Unreal mod files are outside the mod folder"
        },
        detail,
    ))
}

const MODS_PAKS: &str = "OblivionRemastered/Content/Paks/~mods";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_misplaced_pak_is_it_and_says_where_to_move_it() {
        let issue = misplaced_pak_issue(vec!["OblivionRemastered/Content/Paks/Misplaced.pak".into()], PakSource::GameFolder).unwrap();
        assert_eq!(issue.title, "An Unreal mod file is outside the mod folder");
        assert!(issue.detail.contains("move OblivionRemastered/Content/Paks/Misplaced.pak into OblivionRemastered/Content/Paks/~mods so the game can find it."), "{}", issue.detail);
        assert!(!issue.detail.contains("them"), "{}", issue.detail);
        assert!(issue.fix.is_none());
    }

    #[test]
    fn several_misplaced_paks_are_them() {
        let issue = misplaced_pak_issue(vec!["b.pak".into(), "a.pak".into()], PakSource::GameFolder).unwrap();
        assert_eq!(issue.title, "Unreal mod files are outside the mod folder");
        assert!(issue.detail.contains("move a.pak and 1 other files into"), "{}", issue.detail);
        assert!(issue.detail.contains("can find them."), "{}", issue.detail);
    }

    #[test]
    fn a_mods_misplaced_pak_asks_for_a_reinstall_not_a_move() {
        let issue = misplaced_pak_issue(vec!["loose.pak".into()], PakSource::Mod).unwrap();
        assert!(issue.detail.contains("Reinstall the mod"), "{}", issue.detail);
        assert!(!issue.detail.contains("move"), "{}", issue.detail);
        assert!(misplaced_pak_issue(Vec::new(), PakSource::Mod).is_none());
    }
}
