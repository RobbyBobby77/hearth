//! Cyberpunk mods deploy at the game root, using the same ModDir target as
//! FOMOD and manual plans because Cyberpunk's GameDef has an empty mod_dir.

use std::collections::HashSet;
use std::path::Path;

use hearth_core::DeployTarget;

use crate::simple::{documentation, extension};
use crate::{Analysis, InstallError, InstallPlan, paths};

const CET_MODS: &str = "bin/x64/plugins/cyber_engine_tweaks/mods";

pub(crate) fn root_directory(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "archive" | "bin" | "engine" | "mods" | "r6" | "red4ext"
    )
}

pub(crate) fn is_top_level_extra(name: &str) -> bool {
    !name.contains('/')
        && (documentation(name)
            || matches!(
                extension(&name.to_ascii_lowercase()),
                "bmp" | "gif" | "jpeg" | "jpg" | "png" | "svg" | "webp"
            )
            || matches!(
                name.to_ascii_lowercase().as_str(),
                "readme" | "license" | "changelog"
            ))
}

pub(crate) fn analyze(extracted: &Path, root: &Path) -> Result<Analysis, InstallError> {
    let mut files = paths::files(root)?;
    let folder = (root != extracted)
        .then(|| root.file_name().and_then(|name| name.to_str()))
        .flatten();
    let is_cet_folder = folder.is_some()
        && files
            .iter()
            .any(|file| file.dst.eq_ignore_ascii_case("init.lua"));
    if !is_cet_folder {
        files.retain(|file| !is_top_level_extra(&file.dst));
    }
    let names: HashSet<_> = files.iter().map(|file| file.dst.to_lowercase()).collect();
    let loose_folder = folder.filter(|_| {
        let kind = |path: &str| {
            if path.contains('/') {
                return None;
            }
            loose_directory(extension(path))
        };
        let first = names.iter().next().and_then(|path| kind(path));
        first.is_some() && names.iter().all(|path| kind(path) == first)
    });
    let mut destinations = HashSet::new();
    let mut unresolved = files.is_empty();
    for file in &mut files {
        if let Some(dst) = destination(&file.dst, folder, loose_folder, &names)
            .and_then(|dst| paths::relative(&dst).ok())
        {
            unresolved |= !destinations.insert(dst.to_lowercase());
            file.dst = dst;
        } else {
            unresolved = true;
        }
    }
    // A rewritten file must not occupy a directory used by another entry.
    if unresolved
        || destinations.iter().any(|dst| {
            dst.match_indices('/')
                .any(|(end, _)| destinations.contains(&dst[..end]))
        })
    {
        return Ok(Analysis::NeedsManual {
            tree: paths::files(extracted)?
                .into_iter()
                .map(|file| file.dst)
                .collect(),
        });
    }
    files.sort_by(|left, right| left.dst.cmp(&right.dst));
    Ok(Analysis::Simple {
        plan: InstallPlan {
            files,
            target: DeployTarget::ModDir,
        },
    })
}

fn destination(
    path: &str,
    folder: Option<&str>,
    loose_folder: Option<&str>,
    names: &HashSet<String>,
) -> Option<String> {
    let lower = path.to_lowercase();
    if rooted(&lower, names) {
        return Some(path.into());
    }
    if let Some((top, _)) = path.split_once('/')
        && root_directory(top)
    {
        // An incomplete game-root layout can describe an alternate install
        // option. Keep it for manual review instead of reclassifying its files.
        return None;
    }

    // A CET mod is the whole directory rooted at init.lua, including its
    // assets and settings. See Vortex's installer.cet.ts and the Using Mods wiki.
    if let Some(start) = path
        .match_indices('/')
        .map(|(index, _)| index)
        .find(|&index| names.contains(&format!("{}/init.lua", path[..index].to_lowercase())))
    {
        let mod_folder = path[..start].rsplit('/').next()?;
        return Some(format!("{CET_MODS}/{mod_folder}/{}", &path[start + 1..]));
    }

    // Wiki folder table and Vortex's archive, redscript, RED4ext, TweakXL
    // and ASI installers. Explicit paths take precedence over loose-file rules.
    // https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-users/users-modding-cyberpunk-2077
    // https://github.com/E1337Kat/cyberpunk2077_ext_redux/tree/main/src
    let file_name = path.rsplit('/').next()?;
    let ext = extension(&lower);
    match ext {
        "archive" | "xl" => return Some(format!("archive/pc/mod/{file_name}")),
        "asi" => return Some(format!("bin/x64/plugins/{file_name}")),
        // A known loader DLL without its canonical location is ambiguous with
        // other uses of the same proxy DLL name.
        "dll"
            if matches!(
                file_name.to_ascii_lowercase().as_str(),
                "winmm.dll" | "version.dll" | "d3d11.dll" | "powrprof.dll" | "red4ext.dll"
            ) =>
        {
            return None;
        }
        _ => {}
    }
    let Some(prefix) = loose_directory(ext) else {
        return folder
            .filter(|_| names.contains("init.lua"))
            .map(|name| format!("{CET_MODS}/{name}/{path}"));
    };
    if path.contains('/') {
        return Some(format!("{prefix}/{path}"));
    }
    let name = loose_folder.or_else(|| Path::new(file_name).file_stem()?.to_str())?;
    Some(format!("{prefix}/{name}/{path}"))
}

fn loose_directory(ext: &str) -> Option<&'static str> {
    match ext {
        "dll" => Some("red4ext/plugins"),
        "reds" => Some("r6/scripts"),
        "yaml" | "yml" | "tweak" => Some("r6/tweaks"),
        _ => None,
    }
}

fn rooted(path: &str, names: &HashSet<String>) -> bool {
    // Core packages also use engine/tools and r6/config for redscript,
    // r6/cache for Input Loader, and red4ext/RED4ext.dll for RED4ext.
    // https://github.com/E1337Kat/cyberpunk2077_ext_redux/blob/main/src/installers.layouts.ts
    const ROOTED: &[&str] = &[
        "archive/pc/mod/",
        "bin/x64/",
        "engine/config/",
        "engine/tools/",
        "r6/cache/",
        "r6/config/",
        "r6/scripts/",
        "r6/tweaks/",
        "red4ext/plugins/",
    ];
    if matches!(
        path,
        "red4ext/red4ext.dll" | "red4ext/license.txt" | "red4ext/third_party_licenses.txt"
    ) || ROOTED.iter().any(|prefix| path.starts_with(prefix))
    {
        return true;
    }
    // Everything in a subfolder of r6/ is laid out for the game root: besides
    // the folders above, mods ship r6/input (Input Loader key bindings),
    // r6/storages (Codeware saved settings), r6/audioware (Audioware sounds)
    // and more as frameworks add them. Nothing else uses an r6 folder.
    if path
        .strip_prefix("r6/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(dir, file)| !dir.is_empty() && !file.is_empty())
    {
        return true;
    }
    // REDmod's info.json identifies one package. A sibling in mods/ must
    // have its own descriptor before we count it as rooted.
    path.strip_prefix("mods/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(name, _)| names.contains(&format!("mods/{name}/info.json")))
}
